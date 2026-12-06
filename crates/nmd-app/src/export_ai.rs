//! HTML / PDF / DOCX 文档导出与 AI SSE 流式请求后台调度。

use std::path::{Path, PathBuf};

use gpui::{App, Entity};
use nmd_ai::{
    ai_continue_cancellable_with, ai_custom_cancellable_with, ai_polish_cancellable_with,
};
use nmd_export::{docx, export, pdf};
use nmd_ui::block_prototype::BlockPrototype;

/// 导出产物：字节 + 需要提示用户的告警（如缺失图片）。
pub(crate) struct ExportOutcome {
    pub bytes: Vec<u8>,
    pub warnings: Vec<String>,
}

impl From<Vec<u8>> for ExportOutcome {
    fn from(bytes: Vec<u8>) -> Self {
        Self {
            bytes,
            warnings: Vec::new(),
        }
    }
}

/// 把告警拼成一句后缀（最多列 3 条，其余以「…」收尾）。
fn warnings_suffix(warnings: &[String]) -> String {
    if warnings.is_empty() {
        return String::new();
    }
    let mut out = String::from(nmd_ui::locale::tr("（", " ("));
    out.push_str(
        &warnings
            .iter()
            .take(3)
            .cloned()
            .collect::<Vec<_>>()
            .join(nmd_ui::locale::tr("；", "; ")),
    );
    if warnings.len() > 3 {
        out.push_str(nmd_ui::locale::tr("；…", "; …"));
    }
    out.push_str(nmd_ui::locale::tr("）", ")"));
    out
}

fn default_export_dir() -> PathBuf {
    nmd_platform::home_dir()
}

/// 导出 HTML：与文档同目录同名 .html（未命名走另存为）。
/// 生成与落盘均在后台执行，不阻塞 UI 主线程。
pub(crate) fn export_html(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    opts: export::HtmlExportOptions,
) {
    let (title, markdown, doc_path) = root.update(cx, |view, _| {
        (
            view.path()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "未命名".into()),
            view.content(),
            view.path().map(|p| p.to_path_buf()),
        )
    });
    let doc_dir = doc_path
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    match doc_path {
        Some(doc) => {
            let mut target = doc;
            target.set_extension("html");
            if target.exists() {
                // 同名导出文件已存在：不静默覆盖，弹保存框由用户确认覆盖或另选位置
                let default_name = file_name_of(&target, "未命名.html");
                let prompt_dir = doc_dir.clone();
                prompt_and_write_export(
                    root,
                    cx,
                    prompt_dir.as_deref(),
                    &default_name,
                    "HTML",
                    move || {
                        Ok(export::markdown_to_html_with_options(
                            &title,
                            &markdown,
                            doc_dir.as_deref(),
                            opts,
                        )
                        .into_bytes()
                        .into())
                    },
                );
            } else {
                root.update(cx, |view, cx| {
                    view.set_note(Some("正在导出 HTML…".into()), cx);
                });
                let root = root.clone();
                cx.spawn(async move |cx| {
                    run_export_and_notify(
                        root,
                        target,
                        "HTML",
                        move || {
                            Ok(export::markdown_to_html_with_options(
                                &title,
                                &markdown,
                                doc_dir.as_deref(),
                                opts,
                            )
                            .into_bytes()
                            .into())
                        },
                        cx,
                    )
                    .await;
                })
                .detach();
            }
        }
        None => prompt_and_write_export(root, cx, None, "未命名.html", "HTML", move || {
            Ok(
                export::markdown_to_html_with_options(&title, &markdown, doc_dir.as_deref(), opts)
                    .into_bytes()
                    .into(),
            )
        }),
    }
}

fn file_name_of(path: &Path, fallback: &'static str) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| fallback.to_string())
}

/// 异步另存导出文件：弹保存框后在后台生成内容并落盘，顶栏展示结果反馈。
fn prompt_and_write_export<F>(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    dir: Option<&Path>,
    default_name: &str,
    label: &'static str,
    generate: F,
) where
    F: FnOnce() -> Result<ExportOutcome, String> + Send + 'static,
{
    let root = root.clone();
    let dir = dir
        .map(Path::to_path_buf)
        .unwrap_or_else(default_export_dir);
    let suggested = default_name.to_string();
    let receiver = cx.prompt_for_new_path(&dir, Some(suggested.as_str()));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(target))) = receiver.await {
            let _ = root.update(cx, |view, cx| {
                view.set_note(Some(format!("正在导出 {label}…")), cx)
            });
            run_export_and_notify(root, target, label, generate, cx).await;
        }
    })
    .detach();
}

/// 后台执行导出生成 + 落盘，完成/失败回主线程更新顶栏提示。
async fn run_export_and_notify<F>(
    root: Entity<BlockPrototype>,
    target: PathBuf,
    label: &'static str,
    generate: F,
    cx: &mut gpui::AsyncApp,
) where
    F: FnOnce() -> Result<ExportOutcome, String> + Send + 'static,
{
    let target_bg = target.clone();
    let result = cx
        .background_executor()
        .spawn(async move {
            generate().and_then(|outcome| {
                std::fs::write(&target_bg, &outcome.bytes).map_err(|e| e.to_string())?;
                Ok(outcome.warnings)
            })
        })
        .await;
    let note = match result {
        Ok(warnings) => format!(
            "{} {}{}",
            nmd_ui::locale::tr("已导出", "Exported"),
            target.display(),
            warnings_suffix(&warnings)
        ),
        Err(err) => {
            eprintln!("导出 {label} 失败：{err}");
            format!(
                "{label} {}：{err}",
                nmd_ui::locale::tr("导出失败", "export failed")
            )
        }
    };
    let _ = root.update(cx, |view, cx| view.set_note(Some(note), cx));
}

/// 导出 PDF：typst 编译（含字体收集，后台线程执行；未命名弹保存框，完成回主线程提示）。
pub(crate) fn export_pdf(root: &Entity<BlockPrototype>, cx: &mut App, opts: pdf::PdfExportOptions) {
    let (markdown, doc_path) = root.update(cx, |view, _| {
        (view.content(), view.path().map(|p| p.to_path_buf()))
    });
    let doc_dir = doc_path
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf));

    if let Some(doc) = doc_path {
        let mut target = doc;
        target.set_extension("pdf");
        if target.exists() {
            // 同名导出文件已存在：不静默覆盖，弹保存框由用户确认覆盖或另选位置
            let default_name = file_name_of(&target, "未命名.pdf");
            let prompt_dir = doc_dir.clone();
            prompt_and_write_export(
                root,
                cx,
                prompt_dir.as_deref(),
                &default_name,
                "PDF",
                move || {
                    pdf::markdown_to_pdf_with_options_report(&markdown, doc_dir.as_deref(), opts)
                        .map(|(bytes, missing)| ExportOutcome {
                            bytes,
                            warnings: missing.iter().map(|u| format!("图片缺失：{u}")).collect(),
                        })
                },
            );
        } else {
            root.update(cx, |view, cx| {
                view.set_note(Some("正在导出 PDF…（首次收集字体会慢几秒）".into()), cx);
            });
            let root_clone = root.clone();
            cx.spawn(async move |cx| {
                run_pdf_compile_and_notify(root_clone, markdown, doc_dir, target, opts, cx).await;
            })
            .detach();
        }
    } else {
        let root_clone = root.clone();
        let dir = default_export_dir();
        let receiver = cx.prompt_for_new_path(&dir, Some("未命名.pdf"));
        cx.spawn(async move |cx| {
            if let Ok(Ok(Some(target))) = receiver.await {
                let _ = root_clone.update(cx, |view, cx| {
                    view.set_note(Some("正在导出 PDF…（首次收集字体会慢几秒）".into()), cx);
                });
                run_pdf_compile_and_notify(root_clone, markdown, doc_dir, target, opts, cx).await;
            }
        })
        .detach();
    }
}

async fn run_pdf_compile_and_notify(
    root: Entity<BlockPrototype>,
    markdown: String,
    doc_dir: Option<PathBuf>,
    target: PathBuf,
    opts: pdf::PdfExportOptions,
    cx: &mut gpui::AsyncApp,
) {
    let target_bg = target.clone();
    let result = cx
        .background_executor()
        .spawn(async move {
            let (bytes, missing) =
                pdf::markdown_to_pdf_with_options_report(&markdown, doc_dir.as_deref(), opts)?;
            std::fs::write(&target_bg, &bytes).map_err(|e| e.to_string())?;
            Ok::<_, String>(
                missing
                    .iter()
                    .map(|u| format!("图片缺失：{u}"))
                    .collect::<Vec<_>>(),
            )
        })
        .await;
    let note = match result {
        Ok(warnings) => format!(
            "{} {}{}",
            nmd_ui::locale::tr("已导出", "Exported"),
            target.display(),
            warnings_suffix(&warnings)
        ),
        Err(err) => {
            eprintln!("导出 PDF 失败：{err}");
            format!("导出 PDF 失败：{err}")
        }
    };
    let _ = root.update(cx, |view, cx| view.set_note(Some(note), cx));
}

/// 导出 DOCX：与文档同目录同名 .docx（未命名走另存为）。
/// 生成与落盘均在后台执行，不阻塞 UI 主线程。
pub(crate) fn export_docx(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (markdown, doc_path) = root.update(cx, |view, _| {
        (view.content(), view.path().map(|p| p.to_path_buf()))
    });
    let doc_dir = doc_path
        .as_ref()
        .and_then(|p| p.parent().map(Path::to_path_buf));
    // generate 闭包按 move 捕获 doc_dir；覆盖确认的保存框需要目录，先克隆留底
    let prompt_dir = doc_dir.clone();
    let generate = move || {
        docx::markdown_to_docx_with_base(&markdown, doc_dir.as_deref())
            .map_err(|e| e.to_string())
            .map(Into::into)
    };
    match doc_path {
        Some(doc) => {
            let mut target = doc;
            target.set_extension("docx");
            if target.exists() {
                // 同名导出文件已存在：不静默覆盖，弹保存框由用户确认覆盖或另选位置
                let default_name = file_name_of(&target, "未命名.docx");
                prompt_and_write_export(
                    root,
                    cx,
                    prompt_dir.as_deref(),
                    &default_name,
                    "DOCX",
                    generate,
                );
            } else {
                root.update(cx, |view, cx| {
                    view.set_note(Some("正在导出 DOCX…".into()), cx);
                });
                let root = root.clone();
                cx.spawn(async move |cx| {
                    run_export_and_notify(root, target, "DOCX", generate, cx).await;
                })
                .detach();
            }
        }
        None => prompt_and_write_export(root, cx, None, "未命名.docx", "DOCX", generate),
    }
}

enum AiStreamMsg {
    Chunk(String),
    Done,
    Err(nmd_ai::AiError),
}

/// 共享 AI 流式请求调度：后台线程拉取 SSE 分片并经 Ghost Text 实时预览（Tab 采纳 / Esc 取消底层请求）。
/// 共享 AI 流式请求调度：后台线程拉取 SSE 分片并经 Ghost Text 实时预览（Tab 采纳 / Esc 取消底层请求）。
/// `orig_selection` 为润色场景的原选区（完成后做词级 diff 差异高亮）。
fn run_ai_stream<F>(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    label: &'static str,
    orig_selection: Option<String>,
    runner: F,
) where
    F: FnOnce(
            &nmd_ai::AiConfig,
            f64,
            &str,
            Option<&std::sync::Arc<std::sync::atomic::AtomicBool>>,
            &mut nmd_ai::provider::ChunkCallback<'_>,
        ) -> Result<String, nmd_ai::AiError>
        + Send
        + 'static,
{
    let (config, temp, custom_sys, cancel, generation) = root.update(cx, |view, cx| {
        let (at, replace_range) = view.ai_target_info();
        view.start_ai_ghost(at, replace_range, orig_selection, cx);
        let ui = view.settings();
        let temp = f64::from(ui.ai_temperature);
        let custom_sys = ui.ai_custom_system.clone();
        let generation = view.ai_generation();
        (
            view.ai_config(),
            temp,
            custom_sys,
            view.ai_cancel_token(),
            generation,
        )
    });

    let (tx, rx) = std::sync::mpsc::channel::<AiStreamMsg>();
    std::thread::spawn(move || {
        let res = runner(&config, temp, &custom_sys, Some(&cancel), &mut |chunk| {
            if !chunk.is_empty() {
                let _ = tx.send(AiStreamMsg::Chunk(chunk.to_string()));
            }
        });
        match res {
            Ok(_) => {
                let _ = tx.send(AiStreamMsg::Done);
            }
            Err(err) => {
                let _ = tx.send(AiStreamMsg::Err(err));
            }
        }
    });

    let root = root.clone();
    cx.spawn(async move |cx| {
        loop {
            let mut batch = String::new();
            let mut finished = false;
            let mut failed: Option<nmd_ai::AiError> = None;

            loop {
                match rx.try_recv() {
                    Ok(AiStreamMsg::Chunk(s)) => batch.push_str(&s),
                    Ok(AiStreamMsg::Done) => {
                        finished = true;
                        break;
                    }
                    Ok(AiStreamMsg::Err(e)) => {
                        failed = Some(e);
                        break;
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        finished = true;
                        break;
                    }
                }
            }

            if !batch.is_empty() {
                // 代号不匹配说明请求已被新请求取代：过期分片不得污染新 Ghost
                let _ = root.update(cx, |view, cx| {
                    if view.ai_generation() == generation {
                        view.append_ai_ghost(&batch, cx);
                    }
                });
            }
            if let Some(err) = failed {
                // 用户取消（Esc）不是失败：只放弃 Ghost，不提示
                let cancelled = err.is_cancelled();
                if !cancelled {
                    eprintln!("{label}失败：{err}");
                }
                // 迟到的错误（新请求已在途）不得取消新请求、不得清新 Ghost：
                // 仅当代号仍匹配当前请求时才触碰视图状态
                let _ = root.update(cx, |view, cx| {
                    if view.ai_generation() == generation {
                        view.discard_ai_ghost(cx);
                        view.set_ai_busy(false, cx);
                        if !cancelled {
                            view.set_note(Some(format!("{label}失败：{err}")), cx);
                        }
                    }
                });
                break;
            }
            if finished {
                let _ = root.update(cx, |view, cx| {
                    if view.ai_generation() == generation {
                        view.finish_ai_ghost(cx);
                    }
                });
                break;
            }
            cx.background_executor()
                .timer(std::time::Duration::from_millis(24))
                .await;
        }
    })
    .detach();
}

/// AI 续写：后台流式接收 SSE 文本，实时以 Ghost Text 呈现在光标处。
pub(crate) fn ai_continue_handler(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    before: String,
    after: String,
) {
    let (limit, max_tokens) = root.update(cx, |view, _| {
        let ui = view.settings();
        (
            nmd_ai::ContextLimit {
                before_chars: ui.ai_context_before as usize,
                after_chars: ui.ai_context_after as usize,
            },
            ui.ai_max_tokens,
        )
    });
    run_ai_stream(
        root,
        cx,
        "AI 续写",
        None,
        move |config, temp, sys, cancel, on_chunk| {
            ai_continue_cancellable_with(
                config, &before, &after, limit, max_tokens, temp, sys, cancel, on_chunk,
            )
        },
    );
}

/// AI 润色：后台流式接收 SSE 文本，实时以 Ghost Text 呈现供替换选区。
pub(crate) fn ai_polish_handler(root: &Entity<BlockPrototype>, cx: &mut App, selected: String) {
    let max_tokens = root.update(cx, |view, _| view.settings().ai_max_tokens);
    run_ai_stream(
        root,
        cx,
        "AI 润色",
        Some(selected.clone()),
        move |config, temp, sys, cancel, on_chunk| {
            ai_polish_cancellable_with(config, &selected, temp, sys, max_tokens, cancel, on_chunk)
        },
    );
}

/// AI 自定义指令模板执行（翻译/精简/全文总结等）。
pub(crate) fn ai_custom_handler(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    instruction: String,
    input: String,
) {
    let max_tokens = root.update(cx, |view, _| view.settings().ai_max_tokens);
    run_ai_stream(
        root,
        cx,
        "AI 处理",
        None,
        move |config, temp, sys, cancel, on_chunk| {
            ai_custom_cancellable_with(
                config,
                &instruction,
                &input,
                temp,
                sys,
                max_tokens,
                cancel,
                on_chunk,
            )
        },
    );
}

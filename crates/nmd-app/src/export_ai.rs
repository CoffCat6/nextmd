//! HTML / PDF / DOCX 文档导出与 AI SSE 流式请求后台调度。

use std::path::{Path, PathBuf};

use gpui::{App, Entity};
use nmd_ai::{
    ai_continue_cancellable_with, ai_custom_cancellable_with, ai_polish_cancellable_with,
};
use nmd_export::{docx, export, pdf};
use nmd_ui::block_prototype::BlockPrototype;

fn default_export_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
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
                        .into_bytes())
                    },
                    cx,
                )
                .await;
            })
            .detach();
        }
        None => prompt_and_write_export(root, cx, "未命名.html", "HTML", move || {
            Ok(export::markdown_to_html_with_options(
                &title,
                &markdown,
                doc_dir.as_deref(),
                opts,
            )
            .into_bytes())
        }),
    }
}

/// 异步另存导出文件：弹保存框后在后台生成内容并落盘，顶栏展示结果反馈。
fn prompt_and_write_export<F>(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    default_name: &'static str,
    label: &'static str,
    generate: F,
) where
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    let root = root.clone();
    let dir = default_export_dir();
    let receiver = cx.prompt_for_new_path(&dir, Some(default_name));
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
    F: FnOnce() -> Result<Vec<u8>, String> + Send + 'static,
{
    let target_bg = target.clone();
    let result = cx
        .background_executor()
        .spawn(async move {
            generate()
                .and_then(|bytes| std::fs::write(&target_bg, &bytes).map_err(|e| e.to_string()))
        })
        .await;
    let note = match result {
        Ok(()) => format!("已导出 {}", target.display()),
        Err(err) => {
            eprintln!("导出 {label} 失败：{err}");
            format!("导出 {label} 失败：{err}")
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
        root.update(cx, |view, cx| {
            view.set_note(Some("正在导出 PDF…".into()), cx);
        });
        let root_clone = root.clone();
        cx.spawn(async move |cx| {
            run_pdf_compile_and_notify(root_clone, markdown, doc_dir, target, opts, cx).await;
        })
        .detach();
    } else {
        let root_clone = root.clone();
        let dir = default_export_dir();
        let receiver = cx.prompt_for_new_path(&dir, Some("未命名.pdf"));
        cx.spawn(async move |cx| {
            if let Ok(Ok(Some(target))) = receiver.await {
                let _ = root_clone.update(cx, |view, cx| {
                    view.set_note(Some("正在导出 PDF…".into()), cx);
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
            let bytes = pdf::markdown_to_pdf_with_options(&markdown, doc_dir.as_deref(), opts)?;
            std::fs::write(&target_bg, &bytes).map_err(|e| e.to_string())
        })
        .await;
    let note = match result {
        Ok(()) => format!("已导出 {}", target.display()),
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
    let generate = move || {
        docx::markdown_to_docx_with_base(&markdown, doc_dir.as_deref())
            .map_err(|e| e.to_string())
    };
    match doc_path {
        Some(doc) => {
            let mut target = doc;
            target.set_extension("docx");
            root.update(cx, |view, cx| {
                view.set_note(Some("正在导出 DOCX…".into()), cx);
            });
            let root = root.clone();
            cx.spawn(async move |cx| {
                run_export_and_notify(root, target, "DOCX", generate, cx).await;
            })
            .detach();
        }
        None => prompt_and_write_export(root, cx, "未命名.docx", "DOCX", generate),
    }
}

enum AiStreamMsg {
    Chunk(String),
    Done,
    Err(nmd_ai::AiError),
}

/// 共享 AI 流式请求调度：后台线程拉取 SSE 分片并经 Ghost Text 实时预览（Tab 采纳 / Esc 取消底层请求）。
fn run_ai_stream<F>(root: &Entity<BlockPrototype>, cx: &mut App, label: &'static str, runner: F)
where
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
    let (config, temp, custom_sys, cancel) = root.update(cx, |view, cx| {
        let (at, replace_range) = view.ai_target_info();
        view.start_ai_ghost(at, replace_range, cx);
        let ui = view.settings();
        let temp = f64::from(ui.ai_temperature);
        let custom_sys = ui.ai_custom_system.clone();
        (view.ai_config(), temp, custom_sys, view.ai_cancel_token())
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
                let _ = root.update(cx, |view, cx| view.append_ai_ghost(&batch, cx));
            }
            if let Some(err) = failed {
                // 用户取消（Esc）不是失败：只放弃 Ghost，不提示
                let cancelled = err.is_cancelled();
                if !cancelled {
                    eprintln!("{label}失败：{err}");
                }
                let _ = root.update(cx, |view, cx| {
                    view.discard_ai_ghost(cx);
                    view.set_ai_busy(false, cx);
                    if !cancelled {
                        view.set_note(Some(format!("{label}失败：{err}")), cx);
                    }
                });
                break;
            }
            if finished {
                let _ = root.update(cx, |view, cx| view.finish_ai_ghost(cx));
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
pub(crate) fn ai_continue_handler(root: &Entity<BlockPrototype>, cx: &mut App, context: String) {
    run_ai_stream(
        root,
        cx,
        "AI 续写",
        move |config, temp, sys, cancel, on_chunk| {
            ai_continue_cancellable_with(config, &context, temp, sys, cancel, on_chunk)
        },
    );
}

/// AI 润色：后台流式接收 SSE 文本，实时以 Ghost Text 呈现供替换选区。
pub(crate) fn ai_polish_handler(root: &Entity<BlockPrototype>, cx: &mut App, selected: String) {
    run_ai_stream(
        root,
        cx,
        "AI 润色",
        move |config, temp, sys, cancel, on_chunk| {
            ai_polish_cancellable_with(config, &selected, temp, sys, cancel, on_chunk)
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
    run_ai_stream(
        root,
        cx,
        "AI 处理",
        move |config, temp, sys, cancel, on_chunk| {
            ai_custom_cancellable_with(config, &instruction, &input, temp, sys, cancel, on_chunk)
        },
    );
}

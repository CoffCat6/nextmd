//! NextMD 主程序入口。
//!
//! M0 验证阶段有两个视图：
//! * 默认 —— W3 块数组原型（nmd-ui::block_prototype），验证跨块光标
//! * `NMD_VIEW=ime` —— W2 IME 沙盒（ime_sandbox），IME 诊断工具
//!
//! 键位绑定按 key_context 区分（"TextInput" = 沙盒输入框，
//! "BlockEditor" = 块原型编辑区），同一按键在不同视图派发到各自 action。

mod docx;
mod export;
mod ime_sandbox;
mod pdf;
mod settings;
mod storage;

use settings as app_settings;

use gpui::{
    App, Application, Bounds, Entity, Focusable, KeyBinding, PathPromptOptions, TitlebarOptions,
    WindowBounds, WindowOptions, prelude::*, px, size,
};
use ime_sandbox::ImeSandbox;
use std::path::{Path, PathBuf};
use nmd_ai::{ai_continue as ai_continue_cmd, ai_polish as ai_polish_cmd};
use nmd_ui::settings_window;
use nmd_ui::block_prototype::{
    ExportDocx as BlockExportDocx, ExportHtml as BlockExportHtml,
    ExportPdf as BlockExportPdf,
    SearchClose as BlockSearchClose,
    SearchNext as BlockSearchNext, SearchOpen as BlockSearchOpen,
    CloseTab as BlockCloseTab, OpenFolder as BlockOpenFolder, SearchPrev as BlockSearchPrev,
    Backspace as BlockBackspace, BlockPrototype, Copy as BlockCopy, Cut as BlockCut,
    DeleteForward as BlockDelete, Down as BlockDown, EditorEvent, End as BlockEnd, Enter,
    Home as BlockHome, Left as BlockLeft, New as BlockNew, Open as BlockOpen, Paste as BlockPaste,
    Redo as BlockRedo, Right as BlockRight, Save as BlockSave, SelectAll as BlockSelectAll,
    SelectDown as BlockSelectDown, SelectEnd as BlockSelectEnd, SelectHome as BlockSelectHome,
    SelectLeft as BlockSelectLeft, SelectRight as BlockSelectRight, SelectUp as BlockSelectUp,
    SelectWordLeft as BlockSelectWordLeft, SelectWordRight as BlockSelectWordRight,
    AiContinue as BlockAiContinue, AiPolish as BlockAiPolish,
    ToggleBold as BlockToggleBold, ToggleItalic as BlockToggleItalic, Undo as BlockUndo,
    Up as BlockUp, WordLeft as BlockWordLeft, WordRight as BlockWordRight,
    TogglePerf as BlockTogglePerf, Heading1 as BlockHeading1, Heading2 as BlockHeading2,
    Heading3 as BlockHeading3, Heading4 as BlockHeading4, Heading5 as BlockHeading5,
    Heading6 as BlockHeading6, BodyText as BlockBodyText,
};

fn main() {
    Application::new().run(|cx: &mut App| {
        cx.bind_keys([
            // IME 沙盒（key context: TextInput）
            KeyBinding::new("backspace", ime_sandbox::Backspace, Some("TextInput")),
            KeyBinding::new("delete", ime_sandbox::Delete, Some("TextInput")),
            KeyBinding::new("left", ime_sandbox::Left, Some("TextInput")),
            KeyBinding::new("right", ime_sandbox::Right, Some("TextInput")),
            KeyBinding::new("shift-left", ime_sandbox::SelectLeft, Some("TextInput")),
            KeyBinding::new("shift-right", ime_sandbox::SelectRight, Some("TextInput")),
            // 块编辑器的选区键位
            KeyBinding::new("shift-left", BlockSelectLeft, Some("BlockEditor")),
            KeyBinding::new("shift-right", BlockSelectRight, Some("BlockEditor")),
            KeyBinding::new("shift-up", BlockSelectUp, Some("BlockEditor")),
            KeyBinding::new("shift-down", BlockSelectDown, Some("BlockEditor")),
            KeyBinding::new("shift-home", BlockSelectHome, Some("BlockEditor")),
            KeyBinding::new("shift-end", BlockSelectEnd, Some("BlockEditor")),
            KeyBinding::new("ctrl-a", ime_sandbox::SelectAll, Some("TextInput")),
            KeyBinding::new("ctrl-v", ime_sandbox::Paste, Some("TextInput")),
            KeyBinding::new("ctrl-c", ime_sandbox::Copy, Some("TextInput")),
            KeyBinding::new("ctrl-x", ime_sandbox::Cut, Some("TextInput")),
            KeyBinding::new("home", ime_sandbox::Home, Some("TextInput")),
            KeyBinding::new("end", ime_sandbox::End, Some("TextInput")),
            // 块数组原型（key context: BlockEditor）
            KeyBinding::new("backspace", BlockBackspace, Some("BlockEditor")),
            KeyBinding::new("enter", Enter, Some("BlockEditor")),
            KeyBinding::new("left", BlockLeft, Some("BlockEditor")),
            KeyBinding::new("right", BlockRight, Some("BlockEditor")),
            KeyBinding::new("up", BlockUp, Some("BlockEditor")),
            KeyBinding::new("down", BlockDown, Some("BlockEditor")),
            KeyBinding::new("home", BlockHome, Some("BlockEditor")),
            KeyBinding::new("end", BlockEnd, Some("BlockEditor")),
            KeyBinding::new("ctrl-z", BlockUndo, Some("BlockEditor")),
            KeyBinding::new("ctrl-y", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-z", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("delete", BlockDelete, Some("BlockEditor")),
            KeyBinding::new("ctrl-left", BlockWordLeft, Some("BlockEditor")),
            KeyBinding::new("ctrl-right", BlockWordRight, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-left", BlockSelectWordLeft, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-right", BlockSelectWordRight, Some("BlockEditor")),
            KeyBinding::new("ctrl-a", BlockSelectAll, Some("BlockEditor")),
            KeyBinding::new("ctrl-c", BlockCopy, Some("BlockEditor")),
            KeyBinding::new("ctrl-x", BlockCut, Some("BlockEditor")),
            KeyBinding::new("ctrl-v", BlockPaste, Some("BlockEditor")),
            KeyBinding::new("ctrl-b", BlockToggleBold, Some("BlockEditor")),
            KeyBinding::new("ctrl-i", BlockToggleItalic, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-e", BlockExportHtml, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-o", BlockOpenFolder, Some("BlockEditor")),
            KeyBinding::new("ctrl-w", BlockCloseTab, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-d", BlockExportDocx, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-p", BlockExportPdf, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-a", BlockAiContinue, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-r", BlockAiPolish, Some("BlockEditor")),
            KeyBinding::new("ctrl-f", BlockSearchOpen, Some("BlockEditor")),
            KeyBinding::new("escape", BlockSearchClose, Some("BlockEditor")),
            KeyBinding::new("escape", BlockSearchClose, Some("TextInput")),
            KeyBinding::new("enter", BlockSearchNext, Some("TextInput")),
            KeyBinding::new("shift-enter", BlockSearchPrev, Some("TextInput")),
            // 帧耗时 overlay（Phase 1 度量）
            KeyBinding::new("f12", BlockTogglePerf, Some("BlockEditor")),
            // 标题级别（Typora 行为）
            KeyBinding::new("ctrl-1", BlockHeading1, Some("BlockEditor")),
            KeyBinding::new("ctrl-2", BlockHeading2, Some("BlockEditor")),
            KeyBinding::new("ctrl-3", BlockHeading3, Some("BlockEditor")),
            KeyBinding::new("ctrl-4", BlockHeading4, Some("BlockEditor")),
            KeyBinding::new("ctrl-5", BlockHeading5, Some("BlockEditor")),
            KeyBinding::new("ctrl-6", BlockHeading6, Some("BlockEditor")),
            KeyBinding::new("ctrl-0", BlockBodyText, Some("BlockEditor")),
            // 通用输入组件（搜索/替换框，key context: TextInput）
            KeyBinding::new("backspace", nmd_ui::text_input::Backspace, Some("TextInput")),
            KeyBinding::new("delete", nmd_ui::text_input::Delete, Some("TextInput")),
            KeyBinding::new("left", nmd_ui::text_input::Left, Some("TextInput")),
            KeyBinding::new("right", nmd_ui::text_input::Right, Some("TextInput")),
            KeyBinding::new("shift-left", nmd_ui::text_input::SelectLeft, Some("TextInput")),
            KeyBinding::new("shift-right", nmd_ui::text_input::SelectRight, Some("TextInput")),
            KeyBinding::new("ctrl-a", nmd_ui::text_input::SelectAll, Some("TextInput")),
            KeyBinding::new("home", nmd_ui::text_input::Home, Some("TextInput")),
            KeyBinding::new("end", nmd_ui::text_input::End, Some("TextInput")),
            KeyBinding::new("ctrl-v", nmd_ui::text_input::Paste, Some("TextInput")),
            KeyBinding::new("ctrl-c", nmd_ui::text_input::Copy, Some("TextInput")),
            KeyBinding::new("ctrl-x", nmd_ui::text_input::Cut, Some("TextInput")),
            KeyBinding::new("ctrl-s", BlockSave, Some("BlockEditor")),
            KeyBinding::new("ctrl-o", BlockOpen, Some("BlockEditor")),
            KeyBinding::new("ctrl-n", BlockNew, Some("BlockEditor")),
            // 通用
            KeyBinding::new("ctrl-q", ime_sandbox::Quit, None),
        ]);

        let ime_mode = std::env::var_os("NMD_VIEW").is_some_and(|v| v == "ime");

        // syntect 语法集后台预热：首个代码块渲染不再一次性加载 100+ 语法
        // （原懒加载在编辑器内首次出现代码块时产生可感知卡顿）
        cx.background_executor()
            .spawn(async {
                let _ = nmd_ui::block_prototype::syntax_set();
                let _ = nmd_ui::block_prototype::theme_set();
            })
            .detach();

        if ime_mode {
            let bounds = Bounds::centered(None, size(px(880.), px(560.)), cx);
            let window = cx
                .open_window(
                    window_options("NextMD · IME 沙盒", bounds),
                    |_, cx| {
                        let input = cx.new(ime_sandbox::TextInput::new);
                        cx.new(|_| ImeSandbox::new(input))
                    },
                )
                .unwrap();

            let root = window.update(cx, |_, _, cx| cx.entity()).unwrap();

            // 按键日志：组词期间按键被 fcitx5 拦截、日志"安静"，是路径诊断信息
            let log_root = root.clone();
            cx.observe_keystrokes(move |ev, _, cx| {
                log_root.update(cx, |root, cx| {
                    root.log_keystroke(&ev.keystroke, cx);
                    cx.notify();
                });
            })
            .detach();

            // IME 事件日志：InputHandler 调用 → 根视图日志面板
            let input = window
                .update(cx, |sandbox, _, _| sandbox.input().clone())
                .unwrap();
            let ime_root = root.clone();
            cx.subscribe(&input, move |_, event: &ime_sandbox::ImeEvent, cx| {
                ime_root.update(cx, |root, cx| {
                    root.push_log(event.0.clone(), cx);
                    cx.notify();
                });
            })
            .detach();

            window
                .update(cx, |root, window, cx| window.focus(&root.focus_handle(cx)))
                .unwrap();
        } else {
            let bounds = Bounds::centered(None, size(px(920.), px(480.)), cx);
            let window = cx
                .open_window(window_options("NextMD", bounds), |_, cx| {
                    cx.new(BlockPrototype::new)
                })
                .unwrap();
            window
                .update(cx, |root, window, cx| window.focus(&root.focus_handle(cx)))
                .unwrap();

            let root = window.update(cx, |_, _, cx| cx.entity()).unwrap();

            // 启动恢复：存在崩溃快照则载入（对应计划书"每 30s 快照/自动保存"）
            if let Some(recovery) = storage::load_recovery() {
                root.update(cx, |view, cx| {
                    view.set_document(recovery.doc_path.as_deref(), &recovery.content, cx);
                    view.set_note(Some("已从崩溃快照恢复".into()), cx);
                });
            }

            // 编辑器事件 → app 层持久化
            cx.subscribe(&root, |root, event: &EditorEvent, cx| match event {
                EditorEvent::AutosaveDue => autosave_now(&root, cx),
                EditorEvent::SaveSnapshot { path, content } => {
                    // 关闭脏标签前的抢救写盘：恢复快照总是写，有路径则保存
                    let path = path.clone();
                    let content = content.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = storage::write_recovery(path.as_deref(), &content);
                            if let Some(path) = &path {
                                let _ = storage::save_atomic(path, &content);
                            }
                        })
                        .detach();
                }
                EditorEvent::SaveRequested => save_document(&root, cx),
                EditorEvent::OpenRequested => open_document(&root, cx),
                EditorEvent::NewRequested => new_document(&root, cx),
                EditorEvent::OpenPath(path) => {
                    // 已打开的文档进新标签（保留当前标签状态）
                    let content = std::fs::read_to_string(path.as_path()).ok();
                    if let Some(content) = content {
                        root.update(cx, |view, cx| {
                            view.new_tab_with(Some(path.as_path()), &content, cx);
                            view.set_note(None, cx);
                        });
                        let _ = storage::push_recent(path.as_path());
                        refresh_recents(&root, cx);
                    }
                }
                EditorEvent::OpenFolder => open_folder(&root, cx),
                EditorEvent::ExportHtml => export_html(&root, cx),
                EditorEvent::ExportPdf => export_pdf(&root, cx),
                EditorEvent::ExportDocx => export_docx(&root, cx),
                EditorEvent::AiContinue(context) => ai_continue_handler(&root, cx, context.clone()),
                EditorEvent::AiPolish(selected) => ai_polish_handler(&root, cx, selected.clone()),
                EditorEvent::SettingsWindow => {
                    settings_window::open_settings_window(&root.clone(), cx);
                }
                EditorEvent::SettingsChanged => {
                    // 设置即时生效；持久化到 settings.json
                    let settings = root.update(cx, |view, _| {
                        let ui = view.settings();
                        app_settings::Settings {
                            body_font: ui.body_font.clone(),
                            mono_font: ui.mono_font.clone(),
                            base_font_size: ui.base_font_size,
                            theme_override: match ui.theme_mode {
                                nmd_ui::theme::ThemeMode::Light => "light".into(),
                                nmd_ui::theme::ThemeMode::Dark => "dark".into(),
                                nmd_ui::theme::ThemeMode::System => "system".into(),
                            },
                            ai_endpoint: ui.ai_endpoint.clone(),
                            ai_model: ui.ai_model.clone(),
                            ai_api_key: ui.ai_api_key.clone(),
                        }
                    });
                    if let Err(err) = settings::save_settings(&settings) {
                        eprintln!("保存设置失败：{err}");
                    }
                }
            })
            .detach();

            // 注入最近文件列表与设置
            refresh_recents(&root, cx);
            let settings = settings::load_settings();
            root.update(cx, |view, cx| {
                view.set_settings(
                    nmd_ui::theme::UiSettings {
                        body_font: settings.body_font.clone(),
                        mono_font: settings.mono_font.clone(),
                        base_font_size: settings.base_font_size,
                        theme_mode: nmd_ui::theme::ThemeMode::from_name(&settings.theme_override),
                        ai_endpoint: settings.ai_endpoint.clone(),
                        ai_model: settings.ai_model.clone(),
                        ai_api_key: settings.ai_api_key.clone(),
                    },
                    cx,
                );
            });
        }

        cx.activate(true);
        cx.on_action(|_: &ime_sandbox::Quit, cx| cx.quit());
    });
}

// ---------------------------------------------------------------------------
// 文件持久化（计划书 4.3：临时文件 + rename 原子写盘；自动保存防抖 800ms）
// ---------------------------------------------------------------------------

/// 自动保存：恢复快照总是写；有路径时同步原子写盘（后台线程）。
fn autosave_now(root: &Entity<BlockPrototype>, cx: &mut App) {
    root.update(cx, |view, cx| {
        let content = view.content();
        let path = view.path().map(|p| p.to_path_buf());
        cx.background_executor()
            .spawn(async move {
                let _ = storage::write_recovery(path.as_deref(), &content);
                if let Some(path) = &path {
                    let _ = storage::save_atomic(path, &content);
                }
            })
            .detach();
        view.set_saved(cx);
    });
}

/// 显式保存（Ctrl+S）：有路径直接写，无路径走另存为对话框。
fn save_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    let saved = root.update(cx, |view, _| {
        let content = view.content();
        let path = view.path().map(|p| p.to_path_buf());
        path.map(|path| (path, content))
    });
    match saved {
        Some((path, content)) => finish_save(root, cx, path, content),
        None => prompt_save_as(root, cx),
    }
}

fn finish_save(root: &Entity<BlockPrototype>, cx: &mut App, path: PathBuf, content: String) {
    let result = storage::save_atomic(&path, &content);
    match result {
        Ok(()) => {
            let _ = storage::push_recent(&path);
            storage::clear_recovery(); // 已落盘，快照不再需要
            root.update(cx, |view, cx| view.set_path(path, cx));
            refresh_recents(root, cx);
        }
        Err(err) => eprintln!("保存失败：{err}"),
    }
}

/// 另存为：对话框选路径 → 原子写盘 → 记入最近文件。
fn prompt_save_as(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    let receiver = cx.prompt_for_new_path(&home, Some("未命名.md"));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(path))) = receiver.await {
            let Ok(content) = root.update(cx, |view, _| view.content()) else {
                return;
            };
            if let Err(err) = storage::save_atomic(&path, &content) {
                eprintln!("保存失败：{err}");
                return;
            }
            let _ = storage::push_recent(&path);
            storage::clear_recovery();
            if let Err(err) = root.update(cx, |view, cx| view.set_path(path, cx)) {
                eprintln!("保存后更新视图失败：{err}");
            }
        }
    })
    .detach();
}

/// 打开工作区文件夹：收集递归 .md 文件（上限 200，深度 4）。
fn open_folder(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("选择工作区文件夹".into()),
    });
    cx.spawn(async move |cx| {
        let Some(dir) = receiver
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .and_then(|paths| paths.into_iter().next())
        else {
            return;
        };
        let mut files = Vec::new();
        collect_markdown_files(&dir, 0, &mut files);
        if files.len() > 200 {
            files.truncate(200);
        }
        root.update(cx, |view, cx| view.set_workspace(dir, files, cx))
            .ok();
    })
    .detach();
}

fn collect_markdown_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 4 || out.len() >= 200 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let path = entry.path();
        if path.is_dir() {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned());
            if name.as_deref() == Some(".git") || name.as_deref() == Some("target") {
                continue;
            }
            collect_markdown_files(&path, depth + 1, out);
        } else if path.extension().map(|e| e == "md").unwrap_or(false) {
            out.push(path);
            if out.len() >= 200 {
                return;
            }
        }
    }
}

/// 打开：对话框选文件 → 读入 → 替换文档 → 记入最近文件。
fn open_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("打开 Markdown 文档".into()),
    });
    cx.spawn(async move |cx| {
        let picked = receiver.await.ok().and_then(|r| r.ok()).and_then(|ps| ps);
        let Some(path) = picked.and_then(|paths| paths.into_iter().next()) else {
            return;
        };
        match std::fs::read_to_string(&path) {
            Ok(content) => {
                let loaded = root.update(cx, |view, cx| {
                    view.set_document(Some(&path), &content, cx);
                    view.set_note(None, cx);
                });
                if loaded.is_ok() {
                    let _ = storage::push_recent(&path);
                    let recents = storage::load_recents();
                    root.update(cx, |view, cx| view.set_recents(recents, cx)).ok();
                }
            }
            Err(err) => eprintln!("打开失败：{err}"),
        }
    })
    .detach();
}

/// 把磁盘上的最近文件列表注入视图面板。
fn refresh_recents(root: &Entity<BlockPrototype>, cx: &mut App) {
    let recents = storage::load_recents();
    root.update(cx, |view, cx| view.set_recents(recents, cx));
}

/// 导出 HTML：与文档同目录同名 .html（未命名走另存为）。
fn export_html(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (title, markdown, doc_path) = root.update(cx, |view, _| {
        (
            view.path()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "未命名".into()),
            view.content(),
            view.path().map(|p| p.to_path_buf()),
        )
    });
    let html = export::markdown_to_html(&title, &markdown);

    match doc_path {
        Some(doc) => {
            let mut target = doc.clone();
            target.set_extension("html");
            write_export(root, cx, target, html);
        }
        None => {
            let root = root.clone();
            let home = std::env::var_os("HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("."));
            let receiver = cx.prompt_for_new_path(&home, Some("未命名.html"));
            cx.spawn(async move |cx| {
                if let Ok(Ok(Some(target))) = receiver.await {
                    if let Err(err) = std::fs::write(&target, &html) {
                        eprintln!("导出失败：{err}");
                        return;
                    }
                    root.update(cx, |view, cx| {
                        view.set_note(Some(format!("已导出 {}", target.display())), cx);
                    })
                    .ok();
                }
            })
            .detach();
        }
    }
}

/// 同步上下文的导出落盘 + 顶栏提示。
fn write_export(root: &Entity<BlockPrototype>, cx: &mut App, target: PathBuf, html: String) {
    match std::fs::write(&target, &html) {
        Ok(()) => {
            root.update(cx, |view, cx| {
                view.set_note(Some(format!("已导出 {}", target.display())), cx);
            });
        }
        Err(err) => eprintln!("导出失败：{err}"),
    }
}

/// 导出 PDF：typst 编译（含字体收集，后台线程执行）。
fn export_pdf(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (markdown, doc_dir, target) = root
        .update(cx, |view, _| {
            let doc_path = view.path().map(|p| p.to_path_buf());
            let dir = doc_path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf));
            let target = doc_path
                .as_ref()
                .map(|p| {
                    let mut file = p.file_stem().unwrap_or_default().to_os_string();
                    file.push(".pdf");
                    p.with_file_name(file)
                })
                .unwrap_or_else(|| {
                    let home = std::env::var_os("HOME")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| PathBuf::from("."));
                    home.join("未命名.pdf")
                });
            (view.content(), dir, target)
        });

    let root = root.clone();
    cx.background_executor()
        .spawn(async move {
            match pdf::markdown_to_pdf(&markdown, doc_dir.as_deref()) {
                Ok(bytes) => {
                    if let Err(err) = std::fs::write(&target, &bytes) {
                        eprintln!("导出 PDF 失败：{err}");
                        return;
                    }
                    // 编译在后台完成，回主线程更新提示
                }
                Err(err) => {
                    eprintln!("导出 PDF 失败：{err}");
                    return;
                }
            }
            let _ = &root;
        })
        .detach();
    let _ = cx;
}

/// 导出 DOCX：与文档同目录同名 .docx（未命名走另存为）。
fn export_docx(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (markdown, doc_path) = root.update(cx, |view, _| {
        (view.content(), view.path().map(|p| p.to_path_buf()))
    });

    if let Some(doc) = doc_path {
        let mut target = doc.clone();
        target.set_extension("docx");
        match docx::markdown_to_docx(&markdown) {
            Ok(data) => {
                if let Err(err) = std::fs::write(&target, &data) {
                    eprintln!("导出 DOCX 失败：{err}");
                    return;
                }
                root.update(cx, |view, cx| {
                    view.set_note(Some(format!("已导出 {}", target.display())), cx);
                });
            }
            Err(err) => eprintln!("导出 DOCX 失败：{err}"),
        }
    }
}

/// AI 续写：后台线程调用 API，增量文本追加到光标处。
fn ai_continue_handler(root: &Entity<BlockPrototype>, cx: &mut App, context: String) {
    let (config, _) = root.update(cx, |view, _| {
        (view.ai_config(), view.content())
    });
    let root = root.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let mut full = String::new();
                ai_continue_cmd(&config, &context, &mut |chunk| {
                    full.push_str(chunk);
                }).map(|_| full)
            })
            .await;
        match result {
            Ok(text) => {
                root.update(cx, |view, cx| view.insert_ai_result(&text, cx)).ok();
            }
            Err(err) => {
                eprintln!("AI 续写失败：{err}");
                root.update(cx, |view, cx| {
                    view.set_ai_busy(false, cx);
                    view.set_note(Some(format!("AI 续写失败：{err}")), cx);
                }).ok();
            }
        }
    }).detach();
}

/// AI 润色：后台线程调用 API，替换选区文本。
fn ai_polish_handler(root: &Entity<BlockPrototype>, cx: &mut App, selected: String) {
    let config = root.update(cx, |view, _| view.ai_config());
    let root = root.clone();
    cx.spawn(async move |cx| {
        let result = cx
            .background_executor()
            .spawn(async move {
                let mut full = String::new();
                ai_polish_cmd(&config, &selected, &mut |chunk| {
                    full.push_str(chunk);
                }).map(|_| full)
            })
            .await;
        match result {
            Ok(text) => {
                root.update(cx, |view, cx| view.replace_selection_with_ai(&text, cx)).ok();
            }
            Err(err) => {
                eprintln!("AI 润色失败：{err}");
                root.update(cx, |view, cx| {
                    view.set_ai_busy(false, cx);
                    view.set_note(Some(format!("AI 润色失败：{err}")), cx);
                }).ok();
            }
        }
    }).detach();
}

/// 新建：替换为空文档并清除恢复快照。
fn new_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    root.update(cx, |view, cx| {
        view.set_document(None, "", cx);
        view.set_note(None, cx);
    });
    storage::clear_recovery();
}

fn window_options(title: &'static str, bounds: Bounds<gpui::Pixels>) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(title.into()),
            ..Default::default()
        }),
        ..Default::default()
    }
}

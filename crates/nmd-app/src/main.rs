//! NextMD 主程序入口。
//!
//! M0 验证阶段有两个视图：
//! * 默认 —— W3 块数组原型（nmd-ui::block_prototype），验证跨块光标
//! * `NMD_VIEW=ime` —— W2 IME 沙盒（ime_sandbox），IME 诊断工具
//!
//! 键位绑定按 key_context 区分（"TextInput" = 沙盒输入框，
//! "BlockEditor" = 块原型编辑区），同一按键在不同视图派发到各自 action。

mod export_ai;
mod file_ops;
mod ime_sandbox;
mod settings;
mod single_instance;
mod storage;
mod watcher;

use export_ai::{
    ai_continue_handler, ai_custom_handler, ai_polish_handler, export_docx, export_html, export_pdf,
};
use file_ops::{
    autosave_now, new_document, open_document, open_folder, open_paths_async, open_wiki_link,
    open_workspace_dir, persist_session_sync, prompt_save_as, refresh_recents,
    reload_active_document, restore_session_async, save_document, start_workspace_and_file_watcher,
};
use nmd_export::{export, pdf};
use settings as app_settings;

use gpui::{
    App, Application, Bounds, Focusable, KeyBinding, TitlebarOptions, WindowBounds, WindowOptions,
    prelude::*, px, size,
};
use ime_sandbox::ImeSandbox;
use nmd_ui::block_prototype::{
    AiContinue as BlockAiContinue, AiCustomOpen as BlockAiCustomOpen, AiPolish as BlockAiPolish,
    Backspace as BlockBackspace, BlockPrototype, BodyText as BlockBodyText,
    CloseTab as BlockCloseTab, CommandPalette as BlockCommandPalette, Copy as BlockCopy,
    Cut as BlockCut, DeleteForward as BlockDelete, Down as BlockDown,
    DuplicateLine as BlockDuplicateLine, EditorEvent, End as BlockEnd, Enter,
    ExportDocx as BlockExportDocx, ExportHtml as BlockExportHtml, ExportPdf as BlockExportPdf,
    Heading1 as BlockHeading1, Heading2 as BlockHeading2, Heading3 as BlockHeading3,
    Heading4 as BlockHeading4, Heading5 as BlockHeading5, Heading6 as BlockHeading6,
    Home as BlockHome, Indent as BlockIndent, InsertCodeBlock as BlockInsertCodeBlock,
    InsertLink as BlockInsertLink, Left as BlockLeft, MoveLineDown as BlockMoveLineDown,
    MoveLineUp as BlockMoveLineUp, New as BlockNew, NextTab as BlockNextTab, Open as BlockOpen,
    OpenFolder as BlockOpenFolder, OpenSettings as BlockOpenSettings, Outdent as BlockOutdent,
    PageDown as BlockPageDown, PageUp as BlockPageUp, Paste as BlockPaste, PrevTab as BlockPrevTab,
    QuickOpen as BlockQuickOpen, Redo as BlockRedo, Right as BlockRight, Save as BlockSave,
    SaveAs as BlockSaveAs, SearchClose as BlockSearchClose, SearchNext as BlockSearchNext,
    SearchOpen as BlockSearchOpen, SearchPrev as BlockSearchPrev, SelectAll as BlockSelectAll,
    SelectDown as BlockSelectDown, SelectEnd as BlockSelectEnd, SelectHome as BlockSelectHome,
    SelectLeft as BlockSelectLeft, SelectPageDown as BlockSelectPageDown,
    SelectPageUp as BlockSelectPageUp, SelectRight as BlockSelectRight, SelectUp as BlockSelectUp,
    SelectWordLeft as BlockSelectWordLeft, SelectWordRight as BlockSelectWordRight,
    ToggleBold as BlockToggleBold, ToggleBulletList as BlockToggleBulletList,
    ToggleHighlight as BlockToggleHighlight, ToggleInlineCode as BlockToggleInlineCode,
    ToggleItalic as BlockToggleItalic, ToggleOrderedList as BlockToggleOrderedList,
    TogglePerf as BlockTogglePerf, TogglePreview as BlockTogglePreview,
    ToggleQuote as BlockToggleQuote, ToggleSidebar as BlockToggleSidebar,
    ToggleSourceMode as BlockToggleSourceMode, ToggleStrikethrough as BlockToggleStrikethrough,
    ToggleTaskList as BlockToggleTaskList, Undo as BlockUndo, Up as BlockUp,
    WordLeft as BlockWordLeft, WordRight as BlockWordRight,
    WorkspaceSearchOpen as BlockWorkspaceSearchOpen,
};
use nmd_ui::settings_window;
use std::path::PathBuf;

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
            KeyBinding::new("pageup", BlockPageUp, Some("BlockEditor")),
            KeyBinding::new("pagedown", BlockPageDown, Some("BlockEditor")),
            KeyBinding::new("shift-pageup", BlockSelectPageUp, Some("BlockEditor")),
            KeyBinding::new("shift-pagedown", BlockSelectPageDown, Some("BlockEditor")),
            KeyBinding::new("platform-a", ime_sandbox::SelectAll, Some("TextInput")),
            KeyBinding::new("platform-v", ime_sandbox::Paste, Some("TextInput")),
            KeyBinding::new("platform-c", ime_sandbox::Copy, Some("TextInput")),
            KeyBinding::new("platform-x", ime_sandbox::Cut, Some("TextInput")),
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
            KeyBinding::new("platform-z", BlockUndo, Some("BlockEditor")),
            KeyBinding::new("platform-y", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("platform-shift-z", BlockRedo, Some("BlockEditor")),
            KeyBinding::new("delete", BlockDelete, Some("BlockEditor")),
            KeyBinding::new("platform-left", BlockWordLeft, Some("BlockEditor")),
            KeyBinding::new("platform-right", BlockWordRight, Some("BlockEditor")),
            KeyBinding::new(
                "platform-shift-left",
                BlockSelectWordLeft,
                Some("BlockEditor"),
            ),
            KeyBinding::new(
                "platform-shift-right",
                BlockSelectWordRight,
                Some("BlockEditor"),
            ),
            KeyBinding::new("platform-a", BlockSelectAll, Some("BlockEditor")),
            KeyBinding::new("platform-c", BlockCopy, Some("BlockEditor")),
            KeyBinding::new("platform-x", BlockCut, Some("BlockEditor")),
            KeyBinding::new("platform-v", BlockPaste, Some("BlockEditor")),
            KeyBinding::new("platform-b", BlockToggleBold, Some("BlockEditor")),
            KeyBinding::new("platform-i", BlockToggleItalic, Some("BlockEditor")),
            KeyBinding::new("platform-`", BlockToggleInlineCode, Some("BlockEditor")),
            KeyBinding::new(
                "platform-shift-x",
                BlockToggleStrikethrough,
                Some("BlockEditor"),
            ),
            KeyBinding::new(
                "platform-shift-h",
                BlockToggleHighlight,
                Some("BlockEditor"),
            ),
            KeyBinding::new("platform-l", BlockInsertLink, Some("BlockEditor")),
            KeyBinding::new(
                "platform-shift-c",
                BlockInsertCodeBlock,
                Some("BlockEditor"),
            ),
            KeyBinding::new(
                "platform-shift-8",
                BlockToggleBulletList,
                Some("BlockEditor"),
            ),
            KeyBinding::new(
                "platform-shift-7",
                BlockToggleOrderedList,
                Some("BlockEditor"),
            ),
            KeyBinding::new("platform-shift-9", BlockToggleTaskList, Some("BlockEditor")),
            KeyBinding::new("platform-shift-q", BlockToggleQuote, Some("BlockEditor")),
            KeyBinding::new("alt-up", BlockMoveLineUp, Some("BlockEditor")),
            KeyBinding::new("alt-down", BlockMoveLineDown, Some("BlockEditor")),
            KeyBinding::new("platform-d", BlockDuplicateLine, Some("BlockEditor")),
            KeyBinding::new("platform-shift-e", BlockExportHtml, None),
            KeyBinding::new("platform-shift-o", BlockOpenFolder, None),
            KeyBinding::new("platform-w", BlockCloseTab, None),
            KeyBinding::new("platform-tab", BlockNextTab, None),
            KeyBinding::new("platform-shift-tab", BlockPrevTab, None),
            KeyBinding::new("platform-k", BlockQuickOpen, None),
            KeyBinding::new("f1", BlockCommandPalette, None),
            KeyBinding::new("platform-shift-space", BlockCommandPalette, None),
            KeyBinding::new("platform-shift-d", BlockExportDocx, None),
            KeyBinding::new("platform-shift-p", BlockExportPdf, None),
            KeyBinding::new("platform-p", BlockTogglePreview, None),
            KeyBinding::new("platform-e", BlockToggleSourceMode, None),
            KeyBinding::new("platform-\\", BlockToggleSidebar, None),
            KeyBinding::new("platform-shift-l", BlockToggleSidebar, None),
            KeyBinding::new("platform-,", BlockOpenSettings, None),
            KeyBinding::new("platform-j", BlockAiContinue, Some("BlockEditor")),
            KeyBinding::new("platform-shift-j", BlockAiPolish, Some("BlockEditor")),
            KeyBinding::new("platform-shift-i", BlockAiCustomOpen, None),
            KeyBinding::new("platform-shift-a", BlockAiContinue, Some("BlockEditor")),
            KeyBinding::new("platform-shift-r", BlockAiPolish, Some("BlockEditor")),
            KeyBinding::new("platform-f", BlockSearchOpen, None),
            KeyBinding::new("platform-shift-f", BlockWorkspaceSearchOpen, None),
            KeyBinding::new("escape", BlockSearchClose, Some("BlockEditor")),
            KeyBinding::new("escape", BlockSearchClose, Some("TextInput")),
            KeyBinding::new("enter", BlockSearchNext, Some("TextInput")),
            KeyBinding::new("shift-enter", BlockSearchPrev, Some("TextInput")),
            // 帧耗时 overlay（Phase 1 度量）
            KeyBinding::new("f12", BlockTogglePerf, Some("BlockEditor")),
            // 标题级别（Typora 行为）
            KeyBinding::new("platform-1", BlockHeading1, Some("BlockEditor")),
            KeyBinding::new("platform-2", BlockHeading2, Some("BlockEditor")),
            KeyBinding::new("platform-3", BlockHeading3, Some("BlockEditor")),
            KeyBinding::new("platform-4", BlockHeading4, Some("BlockEditor")),
            KeyBinding::new("platform-5", BlockHeading5, Some("BlockEditor")),
            KeyBinding::new("platform-6", BlockHeading6, Some("BlockEditor")),
            KeyBinding::new("platform-0", BlockBodyText, Some("BlockEditor")),
            // 列表/代码缩进（Tab / Shift+Tab）
            KeyBinding::new("tab", BlockIndent, Some("BlockEditor")),
            KeyBinding::new("shift-tab", BlockOutdent, Some("BlockEditor")),
            // 通用输入组件（搜索/替换框，key context: TextInput）
            KeyBinding::new(
                "backspace",
                nmd_ui::text_input::Backspace,
                Some("TextInput"),
            ),
            KeyBinding::new("delete", nmd_ui::text_input::Delete, Some("TextInput")),
            KeyBinding::new("left", nmd_ui::text_input::Left, Some("TextInput")),
            KeyBinding::new("right", nmd_ui::text_input::Right, Some("TextInput")),
            KeyBinding::new(
                "shift-left",
                nmd_ui::text_input::SelectLeft,
                Some("TextInput"),
            ),
            KeyBinding::new(
                "shift-right",
                nmd_ui::text_input::SelectRight,
                Some("TextInput"),
            ),
            KeyBinding::new(
                "platform-a",
                nmd_ui::text_input::SelectAll,
                Some("TextInput"),
            ),
            KeyBinding::new("home", nmd_ui::text_input::Home, Some("TextInput")),
            KeyBinding::new("end", nmd_ui::text_input::End, Some("TextInput")),
            KeyBinding::new("platform-v", nmd_ui::text_input::Paste, Some("TextInput")),
            KeyBinding::new("platform-c", nmd_ui::text_input::Copy, Some("TextInput")),
            KeyBinding::new("platform-x", nmd_ui::text_input::Cut, Some("TextInput")),
            KeyBinding::new("tab", nmd_ui::text_input::TabNext, Some("TextInput")),
            KeyBinding::new("platform-s", BlockSave, None),
            KeyBinding::new("platform-shift-s", BlockSaveAs, None),
            KeyBinding::new("platform-o", BlockOpen, None),
            KeyBinding::new("platform-n", BlockNew, None),
            // 通用
            KeyBinding::new("platform-q", ime_sandbox::Quit, None),
        ]);

        let ime_mode = std::env::var_os("NMD_VIEW").is_some_and(|v| v == "ime");

        // 文件监听信号源（跨平台适配 D8）：notify 不可用时轮询兜底
        watcher::init();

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
                .open_window(window_options("NextMD · IME 沙盒", bounds), |_, cx| {
                    let input = cx.new(ime_sandbox::TextInput::new);
                    cx.new(|_| ImeSandbox::new(input))
                })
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
            // 单实例（跨平台适配 D9）：已有实例在运行时只弹提示窗
            if !single_instance::acquire() {
                open_already_running_window(cx);
                return;
            }
            let startup_settings = settings::load_settings();
            let saved_session = if startup_settings.restore_session {
                storage::load_session()
            } else {
                None
            };
            let bounds = match saved_session.as_ref() {
                Some(s) => {
                    let (w, h, origin) = s.sanitized_window_geometry();
                    match origin {
                        Some((x, y)) => Bounds::new(gpui::point(px(x), px(y)), size(px(w), px(h))),
                        None => Bounds::centered(None, size(px(w), px(h)), cx),
                    }
                }
                None => Bounds::centered(None, size(px(960.), px(600.)), cx),
            };
            let window = cx
                .open_window(window_options("NextMD", bounds), |_, cx| {
                    cx.new(BlockPrototype::new)
                })
                .unwrap();
            let root = window.update(cx, |_, _, cx| cx.entity()).unwrap();
            let win_handle = window;
            window
                .update(cx, |view, win, cx| {
                    win.focus(&view.focus_handle(cx));
                    let close_root = root.clone();
                    win.on_window_should_close(cx, move |win, cx| {
                        let allowed =
                            close_root.update(cx, |view, cx| view.request_window_close(cx));
                        if allowed {
                            persist_session_sync(&close_root, Some(win.window_bounds()), cx);
                        }
                        allowed
                    });
                })
                .unwrap();

            // 命令行参数处理（支持从终端直接打开单文件或文件夹，如 `nextmd doc.md` 或 `nextmd .`）
            let cli_target = std::env::args().nth(1).and_then(|arg| {
                if arg.starts_with('-') {
                    None
                } else {
                    let p = PathBuf::from(arg);
                    p.exists().then_some(p)
                }
            });

            if let Some(target) = cli_target {
                if target.is_dir() {
                    open_workspace_dir(&root, target, cx);
                } else if target.is_file() {
                    open_paths_async(&root, vec![target], false, cx);
                }
            } else if let Some(recovery) = storage::load_recovery() {
                // 启动恢复检查：若磁盘内容与快照一致，说明是正常退出或已保存，静默清理快照
                let is_real_crash = if let Some(path) = &recovery.doc_path {
                    match std::fs::read_to_string(path) {
                        // 快照存的是内存 LF 形态：比对前先把磁盘内容归一，
                        // 否则 CRLF 文件每次启动都会误报"已从崩溃快照恢复"
                        Ok(disk_content) => {
                            nmd_core::normalize_to_lf(&disk_content) != recovery.content
                        }
                        Err(_) => true,
                    }
                } else {
                    !recovery.content.trim().is_empty()
                };

                if is_real_crash {
                    if let Some(session) = saved_session {
                        restore_session_async(&root, session, Some(recovery), cx);
                    } else {
                        root.update(cx, |view, cx| {
                            view.set_document(recovery.doc_path.as_deref(), &recovery.content, cx);
                            view.set_note(Some("已从崩溃快照恢复".into()), cx);
                        });
                    }
                } else {
                    storage::clear_recovery();
                    if let Some(session) = saved_session {
                        restore_session_async(&root, session, None, cx);
                    } else if let Some(path) = &recovery.doc_path
                        && let Ok(disk_content) = std::fs::read_to_string(path)
                    {
                        root.update(cx, |view, cx| {
                            view.set_document(Some(path), &disk_content, cx);
                        });
                    }
                }
            } else if let Some(session) = saved_session {
                restore_session_async(&root, session, None, cx);
            }

            // 编辑器事件 → app 层持久化
            cx.subscribe(&root, move |root, event: &EditorEvent, cx| match event {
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
                EditorEvent::SaveAsRequested => prompt_save_as(&root, cx),
                EditorEvent::OpenRequested => open_document(&root, cx),
                EditorEvent::NewRequested => new_document(&root, cx),
                EditorEvent::OpenPath(path) => {
                    // 已打开的文档进新标签（保留当前标签状态，后台异步读盘避免大文件阻塞 UI）
                    open_paths_async(&root, vec![path.clone()], true, cx);
                }
                EditorEvent::OpenUrl(url) => {
                    if let Some(target) = url.strip_prefix("wiki:") {
                        open_wiki_link(&root, target, cx);
                    } else {
                        cx.open_url(url);
                    }
                }
                EditorEvent::ReloadRequested => {
                    reload_active_document(&root, cx);
                }
                EditorEvent::SaveAndCloseWindow(items) => {
                    let items = items.clone();
                    let wb = win_handle.update(cx, |_, win, _| win.window_bounds()).ok();
                    persist_session_sync(&root, wb, cx);
                    cx.spawn(async move |cx| {
                        cx.background_executor()
                            .spawn(async move {
                                for (path, content) in items {
                                    let _ = storage::save_atomic(&path, &content);
                                }
                            })
                            .await;
                        storage::clear_recovery();
                        let _ = win_handle.update(cx, |_, win, _| win.remove_window());
                    })
                    .detach();
                }
                EditorEvent::CloseWindow => {
                    let wb = win_handle.update(cx, |_, win, _| win.window_bounds()).ok();
                    persist_session_sync(&root, wb, cx);
                    storage::clear_recovery();
                    cx.spawn(async move |cx| {
                        let _ = win_handle.update(cx, |_, win, _| win.remove_window());
                    })
                    .detach();
                }
                EditorEvent::OpenDirPath(dir) => open_workspace_dir(&root, dir.clone(), cx),
                EditorEvent::ClearRecents => {
                    storage::clear_recents();
                    refresh_recents(&root, cx);
                }
                EditorEvent::OpenFolder => open_folder(&root, cx),
                EditorEvent::ExportHtml => {
                    export_html(&root, cx, export::HtmlExportOptions::default())
                }
                EditorEvent::ExportHtmlCustom {
                    include_toc,
                    light_only,
                } => export_html(
                    &root,
                    cx,
                    export::HtmlExportOptions {
                        include_toc: *include_toc,
                        light_only: *light_only,
                    },
                ),
                EditorEvent::ExportPdf => export_pdf(&root, cx, pdf::PdfExportOptions::default()),
                EditorEvent::ExportPdfCustom {
                    paper,
                    margin_cm,
                    font_pt,
                    page_numbers,
                } => export_pdf(
                    &root,
                    cx,
                    pdf::PdfExportOptions {
                        paper,
                        margin_cm: *margin_cm,
                        font_pt: *font_pt,
                        page_numbers: *page_numbers,
                    },
                ),
                EditorEvent::ExportDocx => export_docx(&root, cx),
                EditorEvent::AiContinue(context) => ai_continue_handler(&root, cx, context.clone()),
                EditorEvent::AiPolish(selected) => ai_polish_handler(&root, cx, selected.clone()),
                EditorEvent::AiCustom { instruction, input } => {
                    ai_custom_handler(&root, cx, instruction.clone(), input.clone())
                }
                EditorEvent::SettingsWindow => {
                    settings_window::open_settings_window(&root.clone(), cx);
                }
                EditorEvent::SettingsChanged => {
                    // 设置即时生效；持久化到 settings.json
                    let settings = root.update(cx, |view, _| {
                        app_settings::Settings::from_ui(view.settings())
                    });
                    if let Err(err) = settings::save_settings(&settings) {
                        eprintln!("保存设置失败：{err}");
                    }
                }
            })
            .detach();

            // 注入最近文件列表与设置，并启动后台文件与工作区变更监测
            start_workspace_and_file_watcher(&root, win_handle, cx);
            refresh_recents(&root, cx);
            root.update(cx, |view, cx| {
                view.set_settings(startup_settings.to_ui(), cx);
                view.set_math_renderer(std::sync::Arc::new(|latex, dark, size, inline| {
                    let (bgra, w, h) = if inline {
                        pdf::render_inline_math_bgra(latex, dark, size)?
                    } else {
                        pdf::render_math_block_bgra(latex, dark, size)?
                    };
                    let rgba = image::RgbaImage::from_raw(w, h, bgra)?;
                    let frame = image::Frame::new(rgba);
                    Some((
                        std::sync::Arc::new(gpui::RenderImage::new(smallvec::smallvec![frame])),
                        w,
                        h,
                    ))
                }));
            });

            let quit_root = root.clone();
            let quit_win = win_handle;
            cx.on_action(move |_: &ime_sandbox::Quit, cx| {
                let allowed = quit_root.update(cx, |view, cx| view.request_window_close(cx));
                if allowed {
                    let wb = quit_win.update(cx, |_, win, _| win.window_bounds()).ok();
                    persist_session_sync(&quit_root, wb, cx);
                    cx.quit();
                }
            });
        }

        cx.activate(true);
        if ime_mode {
            cx.on_action(|_: &ime_sandbox::Quit, cx| cx.quit());
        }
    });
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

/// 已有实例在运行：仅显示一个提示窗口（跨平台适配 D9）。
fn open_already_running_window(cx: &mut App) {
    struct AlreadyRunning;
    impl gpui::Render for AlreadyRunning {
        fn render(
            &mut self,
            _window: &mut gpui::Window,
            _cx: &mut gpui::Context<Self>,
        ) -> impl gpui::IntoElement {
            gpui::div()
                .flex()
                .size_full()
                .items_center()
                .justify_center()
                .bg(gpui::rgb(0x1e1e2e))
                .text_color(gpui::rgb(0xcdd6f4))
                .text_size(px(15.))
                .child("NextMD 已在运行——请使用已打开的窗口")
        }
    }
    let bounds = Bounds::centered(None, size(px(420.), px(150.)), cx);
    let _ = cx.open_window(window_options("NextMD", bounds), |_, cx| {
        cx.new(|_| AlreadyRunning)
    });
}

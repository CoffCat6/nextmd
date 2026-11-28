//! NextMD 主程序入口。
//!
//! M0 验证阶段有两个视图：
//! * 默认 —— W3 块数组原型（nmd-ui::block_prototype），验证跨块光标
//! * `NMD_VIEW=ime` —— W2 IME 沙盒（ime_sandbox），IME 诊断工具
//!
//! 键位绑定按 key_context 区分（"TextInput" = 沙盒输入框，
//! "BlockEditor" = 块原型编辑区），同一按键在不同视图派发到各自 action。

mod ime_sandbox;
mod settings;
mod storage;

use nmd_export::{docx, export, pdf};
use settings as app_settings;

use gpui::{
    App, Application, Bounds, Entity, Focusable, KeyBinding, PathPromptOptions, TitlebarOptions,
    WindowBounds, WindowOptions, prelude::*, px, size,
};
use ime_sandbox::ImeSandbox;
use nmd_ai::{
    ai_continue_cancellable_with, ai_custom_cancellable_with, ai_polish_cancellable_with,
};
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
    SelectWordLeft as BlockSelectWordLeft, SelectWordRight as BlockSelectWordRight, SidebarTab,
    ToggleBold as BlockToggleBold, ToggleBulletList as BlockToggleBulletList,
    ToggleHighlight as BlockToggleHighlight, ToggleInlineCode as BlockToggleInlineCode,
    ToggleItalic as BlockToggleItalic, ToggleOrderedList as BlockToggleOrderedList,
    TogglePerf as BlockTogglePerf, TogglePreview as BlockTogglePreview,
    ToggleQuote as BlockToggleQuote, ToggleSidebar as BlockToggleSidebar,
    ToggleSourceMode as BlockToggleSourceMode, ToggleStrikethrough as BlockToggleStrikethrough,
    ToggleTaskList as BlockToggleTaskList, UiSessionSnapshot, UiSessionTab, Undo as BlockUndo,
    Up as BlockUp, WordLeft as BlockWordLeft, WordRight as BlockWordRight,
    WorkspaceSearchOpen as BlockWorkspaceSearchOpen,
};
use nmd_ui::settings_window;
use std::path::{Path, PathBuf};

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
            KeyBinding::new(
                "ctrl-shift-right",
                BlockSelectWordRight,
                Some("BlockEditor"),
            ),
            KeyBinding::new("ctrl-a", BlockSelectAll, Some("BlockEditor")),
            KeyBinding::new("ctrl-c", BlockCopy, Some("BlockEditor")),
            KeyBinding::new("ctrl-x", BlockCut, Some("BlockEditor")),
            KeyBinding::new("ctrl-v", BlockPaste, Some("BlockEditor")),
            KeyBinding::new("ctrl-b", BlockToggleBold, Some("BlockEditor")),
            KeyBinding::new("ctrl-i", BlockToggleItalic, Some("BlockEditor")),
            KeyBinding::new("ctrl-`", BlockToggleInlineCode, Some("BlockEditor")),
            KeyBinding::new(
                "ctrl-shift-x",
                BlockToggleStrikethrough,
                Some("BlockEditor"),
            ),
            KeyBinding::new("ctrl-shift-h", BlockToggleHighlight, Some("BlockEditor")),
            KeyBinding::new("ctrl-l", BlockInsertLink, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-c", BlockInsertCodeBlock, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-8", BlockToggleBulletList, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-7", BlockToggleOrderedList, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-9", BlockToggleTaskList, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-q", BlockToggleQuote, Some("BlockEditor")),
            KeyBinding::new("alt-up", BlockMoveLineUp, Some("BlockEditor")),
            KeyBinding::new("alt-down", BlockMoveLineDown, Some("BlockEditor")),
            KeyBinding::new("ctrl-d", BlockDuplicateLine, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-e", BlockExportHtml, None),
            KeyBinding::new("ctrl-shift-o", BlockOpenFolder, None),
            KeyBinding::new("ctrl-w", BlockCloseTab, None),
            KeyBinding::new("ctrl-tab", BlockNextTab, None),
            KeyBinding::new("ctrl-shift-tab", BlockPrevTab, None),
            KeyBinding::new("ctrl-k", BlockQuickOpen, None),
            KeyBinding::new("f1", BlockCommandPalette, None),
            KeyBinding::new("ctrl-shift-space", BlockCommandPalette, None),
            KeyBinding::new("ctrl-shift-d", BlockExportDocx, None),
            KeyBinding::new("ctrl-shift-p", BlockExportPdf, None),
            KeyBinding::new("ctrl-p", BlockTogglePreview, None),
            KeyBinding::new("ctrl-e", BlockToggleSourceMode, None),
            KeyBinding::new("ctrl-\\", BlockToggleSidebar, None),
            KeyBinding::new("ctrl-shift-l", BlockToggleSidebar, None),
            KeyBinding::new("ctrl-,", BlockOpenSettings, None),
            KeyBinding::new("ctrl-j", BlockAiContinue, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-j", BlockAiPolish, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-i", BlockAiCustomOpen, None),
            KeyBinding::new("ctrl-shift-a", BlockAiContinue, Some("BlockEditor")),
            KeyBinding::new("ctrl-shift-r", BlockAiPolish, Some("BlockEditor")),
            KeyBinding::new("ctrl-f", BlockSearchOpen, None),
            KeyBinding::new("ctrl-shift-f", BlockWorkspaceSearchOpen, None),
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
            KeyBinding::new("ctrl-a", nmd_ui::text_input::SelectAll, Some("TextInput")),
            KeyBinding::new("home", nmd_ui::text_input::Home, Some("TextInput")),
            KeyBinding::new("end", nmd_ui::text_input::End, Some("TextInput")),
            KeyBinding::new("ctrl-v", nmd_ui::text_input::Paste, Some("TextInput")),
            KeyBinding::new("ctrl-c", nmd_ui::text_input::Copy, Some("TextInput")),
            KeyBinding::new("ctrl-x", nmd_ui::text_input::Cut, Some("TextInput")),
            KeyBinding::new("tab", nmd_ui::text_input::TabNext, Some("TextInput")),
            KeyBinding::new("ctrl-s", BlockSave, None),
            KeyBinding::new("ctrl-shift-s", BlockSaveAs, None),
            KeyBinding::new("ctrl-o", BlockOpen, None),
            KeyBinding::new("ctrl-n", BlockNew, None),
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
                        Ok(disk_content) => disk_content != recovery.content,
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

// ---------------------------------------------------------------------------
// 文件持久化（计划书 4.3：临时文件 + rename 原子写盘；自动保存防抖 800ms）
// ---------------------------------------------------------------------------

/// 自动保存：恢复快照总是写；有路径时同步原子写盘（后台线程完成写盘后回刷修改时间）。
fn autosave_now(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (content, path) = root.update(cx, |view, cx| {
        let content = view.content();
        let path = view.path().map(|p| p.to_path_buf());
        view.set_saved(cx);
        (content, path)
    });
    let root = root.clone();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .spawn(async move {
                let _ = storage::write_recovery(path.as_deref(), &content);
                if let Some(path) = &path {
                    let _ = storage::save_atomic(path, &content);
                }
            })
            .await;
        let _ = root.update(cx, |view, _| view.refresh_disk_mtime());
    })
    .detach();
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
    let migrated = storage::migrate_temp_assets(&path, &content);
    let result = storage::save_atomic(&path, &migrated);
    match result {
        Ok(()) => {
            let _ = storage::push_recent(&path);
            storage::clear_recovery(); // 已落盘，快照不再需要
            root.update(cx, |view, cx| {
                view.apply_saved_migration(path, &migrated, cx);
                view.set_note(None, cx);
            });
            refresh_recents(root, cx);
        }
        Err(err) => {
            eprintln!("保存失败：{err}");
            root.update(cx, |view, cx| {
                view.set_note(Some(format!("保存失败：{err}")), cx);
            });
        }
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
            let migrated = storage::migrate_temp_assets(&path, &content);
            if let Err(err) = storage::save_atomic(&path, &migrated) {
                eprintln!("保存失败：{err}");
                let _ = root.update(cx, |view, cx| {
                    view.set_note(Some(format!("保存失败：{err}")), cx);
                });
                return;
            }
            let _ = storage::push_recent(&path);
            storage::clear_recovery();
            if let Err(err) = root.update(cx, |view, cx| {
                view.apply_saved_migration(path, &migrated, cx);
                view.set_note(None, cx);
            }) {
                eprintln!("保存后更新视图失败：{err}");
            }
            let recents = storage::load_recents();
            let _ = root.update(cx, |view, cx| view.set_recents(recents, cx));
        }
    })
    .detach();
}

/// 打开工作区文件夹：后台递归收集所有 Markdown 文件并更新侧栏。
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
        let dir_bg = dir.clone();
        let files = cx
            .background_executor()
            .spawn(async move {
                let mut files = Vec::new();
                collect_markdown_files(&dir_bg, 0, &mut files);
                files.sort();
                files
            })
            .await;
        root.update(cx, |view, cx| view.set_workspace(dir, files, cx))
            .ok();
    })
    .detach();
}

fn open_workspace_dir(root: &Entity<BlockPrototype>, dir: PathBuf, cx: &mut App) {
    let root = root.clone();
    cx.spawn(async move |cx| {
        let dir_bg = dir.clone();
        let files = cx
            .background_executor()
            .spawn(async move {
                let mut files = Vec::new();
                collect_markdown_files(&dir_bg, 0, &mut files);
                files.sort();
                files
            })
            .await;
        let _ = root.update(cx, |view, cx| view.set_workspace(dir, files, cx));
    })
    .detach();
}

fn collect_markdown_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    // 解除原 200 文件截断；保留深度 10 与 5000 上限防异常符号链接循环拖慢扫描
    if depth > 10 || out.len() >= 5000 {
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
            if let Some(name) = name.as_deref()
                && (name.starts_with('.')
                    || name == "target"
                    || name == "node_modules"
                    || name == "dist"
                    || name == "build")
            {
                continue;
            }
            collect_markdown_files(&path, depth + 1, out);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str())
            && matches!(ext, "md" | "markdown" | "mdown" | "mdx")
        {
            out.push(path);
            if out.len() >= 5000 {
                return;
            }
        }
    }
}

/// 异步读取一个或多个本地文件并载入编辑器（避免大文件读写阻塞主线程）。
fn open_paths_async(
    root: &Entity<BlockPrototype>,
    paths: Vec<PathBuf>,
    as_new_tab: bool,
    cx: &mut App,
) {
    if paths.is_empty() {
        return;
    }
    let root = root.clone();
    root.update(cx, |view, cx| view.set_note(Some("正在打开…".into()), cx));
    cx.spawn(async move |cx| {
        let results = cx
            .background_executor()
            .spawn(async move {
                paths
                    .into_iter()
                    .map(|p| {
                        let content = std::fs::read_to_string(&p);
                        (p, content)
                    })
                    .collect::<Vec<_>>()
            })
            .await;
        for (idx, (path, res)) in results.into_iter().enumerate() {
            match res {
                Ok(content) => {
                    let loaded = root.update(cx, |view, cx| {
                        if as_new_tab || idx > 0 {
                            view.new_tab_with(Some(&path), &content, cx);
                        } else {
                            view.set_document(Some(&path), &content, cx);
                        }
                        view.set_note(None, cx);
                    });
                    if loaded.is_ok() {
                        let _ = storage::push_recent(&path);
                    }
                }
                Err(err) => {
                    eprintln!("打开失败：{err}");
                    let _ = root.update(cx, |view, cx| {
                        view.set_note(Some(format!("打开失败：{err}")), cx);
                    });
                }
            }
        }
        let recents = storage::load_recents();
        let _ = root.update(cx, |view, cx| view.set_recents(recents, cx));
    })
    .detach();
}

/// 异步重载当前已被外部修改的文件内容。
fn reload_active_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    let Some(path) = root.update(cx, |view, _| view.path().map(|p| p.to_path_buf())) else {
        return;
    };
    let root = root.clone();
    cx.spawn(async move |cx| {
        let p_bg = path.clone();
        let res = cx
            .background_executor()
            .spawn(async move { std::fs::read_to_string(&p_bg) })
            .await;
        match res {
            Ok(content) => {
                let _ = root.update(cx, |view, cx| {
                    view.reload_current_from_disk(&path, &content, cx);
                });
            }
            Err(err) => {
                let _ = root.update(cx, |view, cx| {
                    view.set_note(Some(format!("重载失败：{err}")), cx);
                });
            }
        }
    })
    .detach();
}

/// 打开 Wiki 双链（`[[笔记名]]`）：按当前目录 → 工作区文件 → 最近文件顺序匹配 `.md`。
fn open_wiki_link(root: &Entity<BlockPrototype>, target: &str, cx: &mut App) {
    let raw = target.trim();
    if raw.is_empty() {
        return;
    }
    let with_ext = if raw.ends_with(".md") || raw.ends_with(".markdown") {
        raw.to_string()
    } else {
        format!("{raw}.md")
    };
    let normalized = with_ext.replace('\\', "/");
    let raw_lower = raw.to_lowercase();
    let with_ext_lower = normalized.to_lowercase();

    let found = root.update(cx, |view, _| {
        if let Some(cur_dir) = view.path().and_then(|p| p.parent()) {
            let candidate = cur_dir.join(&with_ext);
            if candidate.is_file() {
                return Some(candidate);
            }
            let direct = cur_dir.join(raw);
            if direct.is_file() {
                return Some(direct);
            }
        }
        for list in [view.workspace_files(), view.recents()] {
            if let Some(hit) = list.iter().find(|p| {
                let s = p.to_string_lossy().replace('\\', "/").to_lowercase();
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                let stem = p
                    .file_stem()
                    .map(|n| n.to_string_lossy().to_lowercase())
                    .unwrap_or_default();
                s.ends_with(&with_ext_lower) || name == with_ext_lower || stem == raw_lower
            }) {
                return Some(hit.clone());
            }
        }
        None
    });

    if let Some(path) = found {
        open_paths_async(root, vec![path], true, cx);
    } else if !raw.contains("..") {
        // 目标笔记不存在时，自动在当前文档目录或工作区根目录创建并打开
        let base_dir = root.update(cx, |view, _| {
            view.path()
                .and_then(|p| p.parent().map(Path::to_path_buf))
                .or_else(|| view.workspace_dir_path().map(Path::to_path_buf))
        });
        if let Some(dir) = base_dir {
            let rel = normalized.trim_start_matches('/');
            let new_path = dir.join(rel);
            let title = Path::new(raw)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| raw.to_string());
            let initial = format!("# {title}\n\n");
            let write_ok = new_path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .is_ok()
                && storage::save_atomic(&new_path, &initial).is_ok();
            if write_ok {
                let _ = storage::push_recent(&new_path);
                let recents = storage::load_recents();
                let opened = new_path.clone();
                root.update(cx, |view, cx| {
                    view.new_tab_with(Some(&opened), &initial, cx);
                    view.set_recents(recents, cx);
                    view.set_note(Some(format!("已创建双链笔记：[[{raw}]]")), cx);
                });
                return;
            }
        }
        root.update(cx, |view, cx| {
            view.set_note(Some(format!("未找到双链笔记：[[{raw}]]")), cx);
        });
    } else {
        root.update(cx, |view, cx| {
            view.set_note(Some(format!("无效的双链路径：[[{raw}]]")), cx);
        });
    }
}

/// 定时监测当前文件修改时间与工作区目录变化（根 mtime 变化立即重扫，其余降频至 15s），并增量快照会话状态。
fn start_workspace_and_file_watcher(
    root: &Entity<BlockPrototype>,
    win_handle: gpui::WindowHandle<BlockPrototype>,
    cx: &mut App,
) {
    let root = root.clone();
    cx.spawn(async move |cx| {
        let mut last_saved_session: Option<storage::SessionState> = None;
        let mut last_ws_dir: Option<PathBuf> = None;
        let mut last_ws_root_mtime: Option<std::time::SystemTime> = None;
        let mut ticks_since_ws_scan: u32 = 0;

        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1500))
                .await;
            let Ok((active_path, recorded_mtime, already_flagged, ws_dir, ui_snap)) =
                root.update(cx, |view, _| {
                    (
                        view.path().map(Path::to_path_buf),
                        view.disk_mtime(),
                        view.external_modified(),
                        view.workspace_dir_path().map(Path::to_path_buf),
                        view.export_session(),
                    )
                })
            else {
                break;
            };
            let wb = win_handle.update(cx, |_, win, _| win.window_bounds()).ok();
            let session_now = build_session_state(ui_snap, wb);
            if last_saved_session.as_ref() != Some(&session_now) {
                let to_write = session_now.clone();
                cx.background_executor()
                    .spawn(async move {
                        let _ = storage::save_session(&to_write);
                    })
                    .detach();
                last_saved_session = Some(session_now);
            }
            if active_path.is_none() && ws_dir.is_none() {
                continue;
            }

            let ws_changed = ws_dir != last_ws_dir;
            if ws_changed {
                last_ws_dir = ws_dir.clone();
                last_ws_root_mtime = None;
                ticks_since_ws_scan = 0;
            } else {
                ticks_since_ws_scan = ticks_since_ws_scan.saturating_add(1);
            }
            let force_periodic_scan = ticks_since_ws_scan >= 10; // ~15s 兜底刷新子目录变更

            let check_path = active_path.clone();
            let check_dir = ws_dir.clone();
            let prev_root_mtime = last_ws_root_mtime;
            let (disk_mtime, new_root_mtime, ws_files) = cx
                .background_executor()
                .spawn(async move {
                    let mtime = if !already_flagged {
                        check_path
                            .as_deref()
                            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
                    } else {
                        None
                    };
                    let root_mtime = check_dir
                        .as_deref()
                        .and_then(|dir| std::fs::metadata(dir).ok()?.modified().ok());
                    let should_scan = check_dir.is_some()
                        && (ws_changed || force_periodic_scan || root_mtime != prev_root_mtime);
                    let files = if should_scan {
                        check_dir.as_deref().map(|dir| {
                            let mut out = Vec::new();
                            collect_markdown_files(dir, 0, &mut out);
                            out.sort();
                            out
                        })
                    } else {
                        None
                    };
                    (mtime, root_mtime, files)
                })
                .await;
            if ws_files.is_some() {
                last_ws_root_mtime = new_root_mtime;
                ticks_since_ws_scan = 0;
            }
            let _ = root.update(cx, |view, cx| {
                if !already_flagged
                    && view.path() == active_path.as_deref()
                    && let (Some(old_t), Some(new_t)) = (recorded_mtime, disk_mtime)
                    && new_t != old_t
                {
                    view.set_external_modified(true, cx);
                }
                if view.workspace_dir_path() == ws_dir.as_deref()
                    && let Some(files) = ws_files
                {
                    view.update_workspace_files(files, cx);
                }
            });
        }
    })
    .detach();
}

/// 打开：对话框选文件（支持多选） → 异步读入标签页 → 记入最近文件。
fn open_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: true,
        prompt: Some("打开 Markdown 文档".into()),
    });
    cx.spawn(async move |cx| {
        let picked = receiver.await.ok().and_then(|r| r.ok()).flatten();
        let Some(paths) = picked else {
            return;
        };
        let _ = cx.update(|cx| open_paths_async(&root, paths, true, cx));
    })
    .detach();
}

/// 把磁盘上的最近文件列表注入视图面板。
fn refresh_recents(root: &Entity<BlockPrototype>, cx: &mut App) {
    let recents = storage::load_recents();
    root.update(cx, |view, cx| view.set_recents(recents, cx));
}

fn default_export_dir() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 导出 HTML：与文档同目录同名 .html（未命名走另存为）。
fn export_html(root: &Entity<BlockPrototype>, cx: &mut App, opts: export::HtmlExportOptions) {
    let (title, markdown, doc_path) = root.update(cx, |view, _| {
        (
            view.path()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "未命名".into()),
            view.content(),
            view.path().map(|p| p.to_path_buf()),
        )
    });
    let image_base = doc_path.as_deref().and_then(|p| p.parent());
    let html = export::markdown_to_html_with_options(&title, &markdown, image_base, opts);

    match doc_path {
        Some(doc) => {
            let mut target = doc;
            target.set_extension("html");
            write_export(root, cx, target, html.as_bytes(), "HTML");
        }
        None => {
            prompt_and_write_export(root, cx, "未命名.html", html.into_bytes(), "HTML");
        }
    }
}

/// 异步另存导出文件并在顶栏展示结果反馈。
fn prompt_and_write_export(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    default_name: &'static str,
    bytes: Vec<u8>,
    label: &'static str,
) {
    let root = root.clone();
    let dir = default_export_dir();
    let receiver = cx.prompt_for_new_path(&dir, Some(default_name));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(target))) = receiver.await {
            let note = match std::fs::write(&target, &bytes) {
                Ok(()) => format!("已导出 {}", target.display()),
                Err(err) => {
                    eprintln!("导出 {label} 失败：{err}");
                    format!("导出 {label} 失败：{err}")
                }
            };
            let _ = root.update(cx, |view, cx| view.set_note(Some(note), cx));
        }
    })
    .detach();
}

/// 同步上下文的导出落盘 + 顶栏提示。
fn write_export(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    target: PathBuf,
    bytes: &[u8],
    label: &str,
) {
    let note = match std::fs::write(&target, bytes) {
        Ok(()) => format!("已导出 {}", target.display()),
        Err(err) => {
            eprintln!("导出 {label} 失败：{err}");
            format!("导出 {label} 失败：{err}")
        }
    };
    root.update(cx, |view, cx| view.set_note(Some(note), cx));
}

/// 导出 PDF：typst 编译（含字体收集，后台线程执行；未命名弹保存框，完成回主线程提示）。
fn export_pdf(root: &Entity<BlockPrototype>, cx: &mut App, opts: pdf::PdfExportOptions) {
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
fn export_docx(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (markdown, doc_path) = root.update(cx, |view, _| {
        (view.content(), view.path().map(|p| p.to_path_buf()))
    });

    let image_base = doc_path.as_deref().and_then(|p| p.parent());
    match docx::markdown_to_docx_with_base(&markdown, image_base) {
        Ok(data) => match doc_path {
            Some(doc) => {
                let mut target = doc;
                target.set_extension("docx");
                write_export(root, cx, target, &data, "DOCX");
            }
            None => prompt_and_write_export(root, cx, "未命名.docx", data, "DOCX"),
        },
        Err(err) => {
            eprintln!("导出 DOCX 失败：{err}");
            root.update(cx, |view, cx| {
                view.set_note(Some(format!("导出 DOCX 失败：{err}")), cx);
            });
        }
    }
}

enum AiStreamMsg {
    Chunk(String),
    Done,
    Err(String),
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
                let _ = tx.send(AiStreamMsg::Err(err.to_string()));
            }
        }
    });

    let root = root.clone();
    cx.spawn(async move |cx| {
        loop {
            let mut batch = String::new();
            let mut finished = false;
            let mut failed: Option<String> = None;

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
                if err != "已取消" {
                    eprintln!("{label}失败：{err}");
                }
                let _ = root.update(cx, |view, cx| {
                    view.discard_ai_ghost(cx);
                    view.set_ai_busy(false, cx);
                    if err != "已取消" {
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
fn ai_continue_handler(root: &Entity<BlockPrototype>, cx: &mut App, context: String) {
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
fn ai_polish_handler(root: &Entity<BlockPrototype>, cx: &mut App, selected: String) {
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
fn ai_custom_handler(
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

/// 新建：替换为空文档并清除恢复快照。
fn new_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    root.update(cx, |view, cx| {
        view.set_document(None, "", cx);
        view.set_note(None, cx);
    });
    storage::clear_recovery();
}

fn build_session_state(
    snap: UiSessionSnapshot,
    win_bounds: Option<WindowBounds>,
) -> storage::SessionState {
    let (window_width, window_height, window_x, window_y) = match win_bounds {
        Some(
            WindowBounds::Windowed(b) | WindowBounds::Maximized(b) | WindowBounds::Fullscreen(b),
        ) => (
            f32::from(b.size.width),
            f32::from(b.size.height),
            Some(f32::from(b.origin.x)),
            Some(f32::from(b.origin.y)),
        ),
        None => (960.0, 600.0, None, None),
    };
    storage::SessionState {
        tabs: snap
            .tabs
            .into_iter()
            .map(|t| {
                let keep_draft = t.dirty || (t.path.is_none() && !t.content.is_empty());
                storage::SessionTab {
                    path: t.path,
                    cursor: t.cursor,
                    scroll_y: t.scroll_y,
                    draft: keep_draft.then_some(t.content),
                }
            })
            .collect(),
        active_tab: snap.active_tab,
        workspace_dir: snap.workspace_dir,
        sidebar_open: snap.sidebar_open,
        sidebar_tab: match snap.sidebar_tab {
            SidebarTab::Files => "files".to_string(),
            SidebarTab::Search => "search".to_string(),
            SidebarTab::Outline => "outline".to_string(),
        },
        preview_mode: snap.preview_mode,
        expanded_folders: snap.expanded_folders,
        window_width,
        window_height,
        window_x,
        window_y,
    }
}

fn persist_session_sync(
    root: &Entity<BlockPrototype>,
    win_bounds: Option<WindowBounds>,
    cx: &mut App,
) {
    let snap = root.update(cx, |view, _| view.export_session());
    let state = build_session_state(snap, win_bounds);
    if let Err(err) = storage::save_session(&state) {
        eprintln!("保存会话状态失败：{err}");
    }
}

/// 异步恢复上次会话（工作区文件树、标签列表与崩溃快照融合，不阻塞启动主线程）。
fn restore_session_async(
    root: &Entity<BlockPrototype>,
    session: storage::SessionState,
    crash_recovery: Option<storage::Recovery>,
    cx: &mut App,
) {
    let root = root.clone();
    cx.spawn(async move |cx| {
        let prepared = cx
            .background_executor()
            .spawn(async move {
                let ws_files = match &session.workspace_dir {
                    Some(dir) if dir.is_dir() => {
                        let mut out = Vec::new();
                        collect_markdown_files(dir, 0, &mut out);
                        out.sort();
                        out
                    }
                    _ => Vec::new(),
                };
                let mut ui_tabs: Vec<UiSessionTab> = Vec::new();
                let mut active_tab = session.active_tab;
                for (i, tab) in session.tabs.iter().enumerate() {
                    let loaded = match (&tab.draft, &tab.path) {
                        (Some(draft), p) => Some((p.clone(), draft.clone(), true)),
                        (None, Some(path)) => std::fs::read_to_string(path)
                            .ok()
                            .map(|c| (Some(path.clone()), c, false)),
                        (None, None) => None,
                    };
                    if let Some((path, content, dirty)) = loaded {
                        ui_tabs.push(UiSessionTab {
                            path,
                            content,
                            cursor: tab.cursor,
                            scroll_y: tab.scroll_y,
                            dirty,
                        });
                    } else if i < active_tab && active_tab > 0 {
                        active_tab -= 1;
                    }
                }
                let ui_snap = UiSessionSnapshot {
                    tabs: ui_tabs,
                    active_tab,
                    workspace_dir: session.workspace_dir,
                    sidebar_open: session.sidebar_open,
                    sidebar_tab: match session.sidebar_tab.as_str() {
                        "outline" => SidebarTab::Outline,
                        "search" => SidebarTab::Search,
                        _ => SidebarTab::Files,
                    },
                    preview_mode: session.preview_mode,
                    expanded_folders: session.expanded_folders,
                };
                (ui_snap, ws_files)
            })
            .await;
        let (ui_snap, ws_files) = prepared;
        let _ = root.update(cx, |view, cx| {
            view.restore_session(ui_snap, ws_files, cx);
            if let Some(recovery) = crash_recovery {
                view.new_tab_with(recovery.doc_path.as_deref(), &recovery.content, cx);
                view.set_note(Some("已从崩溃快照恢复".into()), cx);
            }
        });
    })
    .detach();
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

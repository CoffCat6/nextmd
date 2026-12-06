//! NextMD 主程序入口。
//!
//! M0 验证阶段有两个视图：
//! * 默认 —— W3 块数组原型（nmd-ui::block_prototype），验证跨块光标
//! * `NMD_VIEW=ime` —— W2 IME 沙盒（ime_sandbox），IME 诊断工具
//!
//! 键位绑定按 key_context 区分（"TextInput" = 沙盒输入框，
//! "BlockEditor" = 块原型编辑区），同一按键在不同视图派发到各自 action。

mod crash;
mod export_ai;
mod file_ops;
mod history_ops;
mod history_store;
mod ime_sandbox;
mod perf_probe;
mod settings;
mod single_instance;
mod storage;
mod watcher;

use export_ai::{
    ai_continue_handler, ai_custom_handler, ai_polish_handler, export_docx, export_html, export_pdf,
};
use file_ops::{
    autosave_now, insert_local_image, new_document, open_document, open_folder, open_paths_async,
    open_wiki_link, open_workspace_dir, persist_session_sync, prompt_save_as, refresh_recents,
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
    GotoLine as BlockGotoLine, Heading1 as BlockHeading1, Heading2 as BlockHeading2,
    Heading3 as BlockHeading3, Heading4 as BlockHeading4, Heading5 as BlockHeading5,
    Heading6 as BlockHeading6, Home as BlockHome, Indent as BlockIndent,
    InsertCodeBlock as BlockInsertCodeBlock, InsertLink as BlockInsertLink,
    InsertMathBlock as BlockInsertMathBlock, Left as BlockLeft, MoveLineDown as BlockMoveLineDown,
    MoveLineUp as BlockMoveLineUp, New as BlockNew, NextTab as BlockNextTab, Open as BlockOpen,
    OpenFolder as BlockOpenFolder, OpenSettings as BlockOpenSettings, Outdent as BlockOutdent,
    PageDown as BlockPageDown, PageUp as BlockPageUp, Paste as BlockPaste, PrevTab as BlockPrevTab,
    QuickOpen as BlockQuickOpen, Redo as BlockRedo, ReopenClosedTab as BlockReopenClosedTab,
    Right as BlockRight, Save as BlockSave, SaveAs as BlockSaveAs, SearchClose as BlockSearchClose,
    SearchNext as BlockSearchNext, SearchOpen as BlockSearchOpen, SearchPrev as BlockSearchPrev,
    SelectAll as BlockSelectAll, SelectDown as BlockSelectDown, SelectEnd as BlockSelectEnd,
    SelectHome as BlockSelectHome, SelectLeft as BlockSelectLeft,
    SelectPageDown as BlockSelectPageDown, SelectPageUp as BlockSelectPageUp,
    SelectRight as BlockSelectRight, SelectUp as BlockSelectUp,
    SelectWordLeft as BlockSelectWordLeft, SelectWordRight as BlockSelectWordRight,
    ToggleBold as BlockToggleBold, ToggleBulletList as BlockToggleBulletList,
    ToggleHighlight as BlockToggleHighlight, ToggleInlineCode as BlockToggleInlineCode,
    ToggleInlineMath as BlockToggleInlineMath, ToggleItalic as BlockToggleItalic,
    ToggleOrderedList as BlockToggleOrderedList, TogglePerf as BlockTogglePerf,
    TogglePreview as BlockTogglePreview, ToggleQuote as BlockToggleQuote,
    ToggleSidebar as BlockToggleSidebar, ToggleSourceMode as BlockToggleSourceMode,
    ToggleStrikethrough as BlockToggleStrikethrough, ToggleTaskList as BlockToggleTaskList,
    Undo as BlockUndo, Up as BlockUp, WordLeft as BlockWordLeft, WordRight as BlockWordRight,
    WorkspaceSearchOpen as BlockWorkspaceSearchOpen, ZoomIn as BlockZoomIn,
    ZoomOut as BlockZoomOut, ZoomReset as BlockZoomReset,
};
use nmd_ui::settings_window;
use std::path::PathBuf;

fn main() {
    // 崩溃记录必须最早安装：启动期的 panic 也要能落盘
    crash::install();
    Application::new().run(|cx: &mut App| {
        // 键位表按用户自定义重建；某一条写坏了就退回默认，不让应用起不来
        match keymap_with_overrides(&settings::load_settings().keybindings) {
            Ok(bindings) => cx.bind_keys(bindings),
            Err(err) => {
                eprintln!("自定义快捷键无效，改用默认键位：{err}");
                cx.bind_keys(editor_keymap());
            }
        }

        let ime_mode = std::env::var_os("NMD_VIEW").is_some_and(|v| v == "ime");

        // 文件监听信号源（跨平台适配 D8）：notify 不可用时轮询兜底
        watcher::init();

        // 本地历史：清掉超过保留期的快照（只是扫目录，放后台不拖慢启动）
        cx.background_executor()
            .spawn(async {
                history_store::prune();
            })
            .detach();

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

            // 上次会话若有未处理的崩溃记录，提示用户（读取后即删除，只提示一次）
            if let Some((summary, _full)) = crash::take_previous_crash() {
                let log = crash::crash_log_path();
                root.update(cx, |view, cx| {
                    view.set_note(
                        Some(format!("上次运行异常退出：{summary}（详情 {:?}）", log)),
                        cx,
                    );
                });
            }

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
                    // 开发用：按环境变量自动测量键入 / 滚动的逐帧耗时
                    if let Some(report) = perf_probe::report_path() {
                        perf_probe::run(window, report, cx);
                    }
                }
            } else if let Some(recovery) = storage::load_recovery() {
                // 启动恢复检查整体挪后台：整篇磁盘读取（可能为 MB 级文档）不再阻塞
                // 主线程，窗口先行打开，判定完成后再应用恢复/清理
                let root_b = root.clone();
                let root_c = root.clone();
                let session_b = saved_session.clone();
                cx.spawn(async move |cx| {
                    let (recovery, outcome) = cx
                        .background_executor()
                        .spawn(async move { evaluate_recovery(recovery) })
                        .await;
                    let _ = root_b.update(cx, |view, cx| match outcome {
                        RecoveryOutcome::RealCrash => {
                            if let Some(session) = session_b {
                                restore_session_async(&root_c, session, Some(recovery), cx);
                            } else {
                                view.set_document(
                                    recovery.doc_path.as_deref(),
                                    &recovery.content,
                                    cx,
                                );
                                view.set_note(Some("已从崩溃快照恢复".into()), cx);
                            }
                        }
                        RecoveryOutcome::Stale { disk_content } => {
                            // 磁盘内容与快照一致：正常退出或已保存，静默清理快照
                            storage::clear_recovery();
                            if let Some(session) = session_b {
                                restore_session_async(&root_c, session, None, cx);
                            } else if let (Some(path), Some(content)) =
                                (&recovery.doc_path, disk_content)
                            {
                                view.set_document(Some(path), &content, cx);
                            }
                        }
                    });
                })
                .detach();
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
                            if let Some(path) = path.as_deref() {
                                let _ = history_store::record(
                                    path,
                                    &content,
                                    nmd_ui::SnapshotSource::Save,
                                );
                            }
                            if let Some(path) = &path {
                                let saved = storage::save_atomic(path, &content);
                                if saved.is_ok() {
                                    // 自家写盘抬升代次，避免被误判为"外部修改"
                                    watcher::note_self_write();
                                }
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
                EditorEvent::SearchQuerySubmitted(query) => {
                    // 查询历史持久化（视图侧已入会话历史，这里只落盘）
                    if let Err(err) = storage::push_search_history(query) {
                        eprintln!("保存搜索历史失败：{err}");
                    }
                }
                EditorEvent::OpenUrl(url) => {
                    if let Some(target) = url.strip_prefix("wiki:") {
                        open_wiki_link(&root, target, cx);
                    } else if let Some(anchor) = url.strip_prefix('#') {
                        // 文档内锚点 `[文本](#小节)`：在本文按 slug 查标题块，
                        // 绝不能交给系统浏览器（会打开一个不存在的 URL）。
                        let anchor = anchor.to_string();
                        let found = root.update(cx, |view, cx| {
                            match view.heading_offset_for_slug(&anchor) {
                                Some(offset) => {
                                    view.jump_to_offset(offset, cx);
                                    true
                                }
                                None => false,
                            }
                        });
                        if !found {
                            let msg = format!("未找到文档内锚点：#{anchor}");
                            root.update(cx, |view, cx| view.set_note(Some(msg), cx));
                        }
                    } else {
                        cx.open_url(url);
                    }
                }
                EditorEvent::InsertImageRequested => insert_local_image(&root, cx),
                EditorEvent::RevealPath(path) => {
                    if let Err(err) = nmd_platform::reveal_in_file_manager(path) {
                        let msg = format!("无法打开系统文件管理器：{err}");
                        root.update(cx, |view, cx| view.set_note(Some(msg), cx));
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
                                    let _ = history_store::record(
                                        &path,
                                        &content,
                                        nmd_ui::SnapshotSource::Save,
                                    );
                                    if storage::save_atomic(&path, &content).is_ok() {
                                        // 自家写盘抬升代次，避免被误判为"外部修改"
                                        watcher::note_self_write();
                                    }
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
                EditorEvent::HistoryList { path } => {
                    let (root, path) = (root.clone(), path.clone());
                    cx.spawn(async move |cx| history_ops::refresh(&root, &path, cx).await)
                        .detach();
                }
                EditorEvent::HistoryRead { path, id } => {
                    let (root, path, id) = (root.clone(), path.clone(), id.clone());
                    cx.spawn(async move |cx| history_ops::read(&root, &path, &id, cx).await)
                        .detach();
                }
                EditorEvent::HistoryKeep {
                    path,
                    content,
                    source,
                } => {
                    history_ops::keep_later(&root, path.clone(), content.clone(), *source, cx);
                }
                EditorEvent::HistoryDelete { path, id } => {
                    let (root, path, id) = (root.clone(), path.clone(), id.clone());
                    cx.spawn(async move |cx| history_ops::delete(&root, &path, &id, cx).await)
                        .detach();
                }
                EditorEvent::HistoryClear { path } => {
                    let (root, path) = (root.clone(), path.clone());
                    cx.spawn(async move |cx| history_ops::clear(&root, &path, cx).await)
                        .detach();
                }
                EditorEvent::HistorySaveAs { content } => {
                    history_ops::save_copy(&root, content.clone(), cx);
                }
                EditorEvent::ReplaceInFiles {
                    query,
                    replacement,
                    files,
                } => {
                    // 工作区跨文件替换：后台逐个原子写回，完成后通知编辑器同步标签与索引
                    let (query, replacement, files) =
                        (query.clone(), replacement.clone(), files.clone());
                    let root = root.clone();
                    cx.spawn(async move |cx| {
                        let results = cx
                            .background_executor()
                            .spawn(async move {
                                let mut results = Vec::with_capacity(files.len());
                                for file in files {
                                    // 换行还原：按目标文件既有风格写回（跨平台适配 §3.2）
                                    let text = nmd_core::apply_line_ending(
                                        &file.text,
                                        file_ops::detect_disk_line_ending(&file.path),
                                    );
                                    // 方案生成后文件被别处改过：不用旧内容覆盖，留给用户处理
                                    let disk = std::fs::read_to_string(&file.path).ok();
                                    let changed_since_plan = disk.as_deref().is_some_and(|disk| {
                                        nmd_core::normalize_to_lf(disk).len() != file.before
                                    });
                                    let outcome = if changed_since_plan {
                                        Err("文件在确认前被修改，已跳过".to_string())
                                    } else {
                                        // 成批改写之前先给原有内容留底
                                        if let Some(disk) = &disk {
                                            let _ = history_store::record(
                                                &file.path,
                                                &nmd_core::normalize_to_lf(disk),
                                                nmd_ui::SnapshotSource::Replace,
                                            );
                                        }
                                        storage::save_atomic(&file.path, &text)
                                            .map_err(|err| err.to_string())
                                    };
                                    if outcome.is_ok() {
                                        // 自家写盘抬升代次，避免被误判为"外部修改"
                                        watcher::note_self_write();
                                    }
                                    results.push((file, outcome));
                                }
                                results
                            })
                            .await;
                        let _ = root.update(cx, |view, cx| {
                            view.workspace_replace_written(&query, &replacement, results, cx)
                        });
                    })
                    .detach();
                }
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
                    custom_css,
                } => export_html(
                    &root,
                    cx,
                    export::HtmlExportOptions {
                        include_toc: *include_toc,
                        light_only: *light_only,
                        custom_css: custom_css.clone(),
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
                EditorEvent::AiContinue { before, after } => {
                    ai_continue_handler(&root, cx, before.clone(), after.clone())
                }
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
                    // 快捷键覆盖值可能变了：重建整张键位表（清空后重绑）
                    match keymap_with_overrides(&settings.keybindings) {
                        Ok(bindings) => {
                            cx.clear_key_bindings();
                            cx.bind_keys(bindings);
                        }
                        Err(err) => {
                            eprintln!("自定义快捷键无效，保留原键位：{err}");
                            root.update(cx, |view, cx| {
                                view.set_note(Some(format!("快捷键无效：{err}")), cx)
                            });
                        }
                    }
                }
            })
            .detach();

            // 注入最近文件列表与设置，并启动后台文件与工作区变更监测
            start_workspace_and_file_watcher(&root, win_handle, cx);
            refresh_recents(&root, cx);
            root.update(cx, |view, cx| {
                view.set_settings(startup_settings.to_ui(), cx);
                view.set_search_history(storage::load_search_history());
                view.set_math_renderer(std::sync::Arc::new(|latex, fg_rgb, size, inline| {
                    let (bgra, w, h) = if inline {
                        pdf::render_inline_math_bgra_colored(latex, fg_rgb, size)?
                    } else {
                        pdf::render_math_block_bgra_colored(latex, fg_rgb, size)?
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

/// 应用键位表。
///
/// 修饰符用 gpui 0.2.2 `Keystroke::parse` 实际支持的 `secondary`
/// （macOS → ⌘，其余平台 → Ctrl；**没有** `platform` 前缀——写错会在启动
/// 构建键位表时 panic，本函数同时供单测验证全部键位串可解析）。
/// 按命令 id 构造 GPUI Action（键位表与自定义快捷键共用同一份映射）。
fn command_action(id: &str) -> Option<Box<dyn gpui::Action>> {
    Some(match id {
        "save" => Box::new(BlockSave),
        "save_as" => Box::new(BlockSaveAs),
        "open" => Box::new(BlockOpen),
        "new" => Box::new(BlockNew),
        "open_folder" => Box::new(BlockOpenFolder),
        "close_tab" => Box::new(BlockCloseTab),
        "reopen_closed_tab" => Box::new(BlockReopenClosedTab),
        "open_settings" => Box::new(BlockOpenSettings),
        "undo" => Box::new(BlockUndo),
        "redo" => Box::new(BlockRedo),
        "copy" => Box::new(BlockCopy),
        "cut" => Box::new(BlockCut),
        "paste" => Box::new(BlockPaste),
        "select_all" => Box::new(BlockSelectAll),
        "duplicate_line" => Box::new(BlockDuplicateLine),
        "move_line_up" => Box::new(BlockMoveLineUp),
        "move_line_down" => Box::new(BlockMoveLineDown),
        "goto_line" => Box::new(BlockGotoLine),
        "find" => Box::new(BlockSearchOpen),
        "workspace_search" => Box::new(BlockWorkspaceSearchOpen),
        "command_palette" => Box::new(BlockCommandPalette),
        "bold" => Box::new(BlockToggleBold),
        "italic" => Box::new(BlockToggleItalic),
        "strikethrough" => Box::new(BlockToggleStrikethrough),
        "highlight" => Box::new(BlockToggleHighlight),
        "inline_code" => Box::new(BlockToggleInlineCode),
        "inline_math" => Box::new(BlockToggleInlineMath),
        "insert_link" => Box::new(BlockInsertLink),
        "insert_code_block" => Box::new(BlockInsertCodeBlock),
        "insert_math_block" => Box::new(BlockInsertMathBlock),
        "bullet_list" => Box::new(BlockToggleBulletList),
        "ordered_list" => Box::new(BlockToggleOrderedList),
        "task_list" => Box::new(BlockToggleTaskList),
        "quote" => Box::new(BlockToggleQuote),
        "heading_1" => Box::new(BlockHeading1),
        "heading_2" => Box::new(BlockHeading2),
        "heading_3" => Box::new(BlockHeading3),
        "heading_4" => Box::new(BlockHeading4),
        "heading_5" => Box::new(BlockHeading5),
        "heading_6" => Box::new(BlockHeading6),
        "body_text" => Box::new(BlockBodyText),
        "indent" => Box::new(BlockIndent),
        "outdent" => Box::new(BlockOutdent),
        "toggle_preview" => Box::new(BlockTogglePreview),
        "toggle_source" => Box::new(BlockToggleSourceMode),
        "toggle_sidebar" => Box::new(BlockToggleSidebar),
        "next_tab" => Box::new(BlockNextTab),
        "prev_tab" => Box::new(BlockPrevTab),
        "quick_open" => Box::new(BlockQuickOpen),
        "zoom_in" => Box::new(BlockZoomIn),
        "zoom_out" => Box::new(BlockZoomOut),
        "zoom_reset" => Box::new(BlockZoomReset),
        "export_html" => Box::new(BlockExportHtml),
        "export_pdf" => Box::new(BlockExportPdf),
        "export_docx" => Box::new(BlockExportDocx),
        "ai_continue" => Box::new(BlockAiContinue),
        "ai_polish" => Box::new(BlockAiPolish),
        "ai_custom" => Box::new(BlockAiCustomOpen),
        _ => return None,
    })
}

/// 用设置里的覆盖值重建键位表：先摘掉默认键位里的可自定义命令，再按当前生效值加回。
fn keymap_with_overrides(overrides: &nmd_ui::keymap::Overrides) -> Result<Vec<KeyBinding>, String> {
    // 可自定义命令的 Action 类型名：键位表按类型名识别要摘掉哪些默认键位
    // Action 的 `name()` 带命名空间（`block_editor::ToggleBold`），按末段比较
    let custom: std::collections::HashSet<&'static str> = nmd_ui::keymap::COMMANDS
        .iter()
        .filter_map(|command| action_type_for(command.id))
        .collect();
    let is_custom = |binding: &KeyBinding| {
        let name = binding.action().name();
        let short = name.rsplit("::").next().unwrap_or(name);
        custom.contains(short)
    };
    let mut out: Vec<KeyBinding> = editor_keymap()
        .into_iter()
        .filter(|binding| !is_custom(binding))
        .collect();
    for command in nmd_ui::keymap::COMMANDS {
        let Some(action) = command_action(command.id) else {
            return Err(format!("命令 {} 缺少 Action", command.id));
        };
        for keys in nmd_ui::keymap::bindings_for(command.id, overrides) {
            nmd_ui::keymap::validate_keys(&keys)?;
            let predicate = match command.context {
                Some(context) => Some(
                    gpui::KeyBindingContextPredicate::parse(context)
                        .map_err(|err| format!("{context}: {err}"))?
                        .into(),
                ),
                None => None,
            };
            out.push(
                KeyBinding::load(
                    &keys,
                    action.boxed_clone(),
                    predicate,
                    false,
                    None,
                    &gpui::DummyKeyboardMapper,
                )
                .map_err(|err| format!("{}: {err}", command.id))?,
            );
        }
    }
    Ok(out)
}

/// `editor_keymap` 里各命令的默认键位对应的 Action 类型名 → 命令 id。
fn action_type_for(id: &str) -> Option<&'static str> {
    Some(match id {
        "save" => "Save",
        "save_as" => "SaveAs",
        "open" => "Open",
        "new" => "New",
        "open_folder" => "OpenFolder",
        "close_tab" => "CloseTab",
        "reopen_closed_tab" => "ReopenClosedTab",
        "open_settings" => "OpenSettings",
        "undo" => "Undo",
        "redo" => "Redo",
        "copy" => "Copy",
        "cut" => "Cut",
        "paste" => "Paste",
        "select_all" => "SelectAll",
        "duplicate_line" => "DuplicateLine",
        "move_line_up" => "MoveLineUp",
        "move_line_down" => "MoveLineDown",
        "goto_line" => "GotoLine",
        "find" => "SearchOpen",
        "workspace_search" => "WorkspaceSearchOpen",
        "command_palette" => "CommandPalette",
        "bold" => "ToggleBold",
        "italic" => "ToggleItalic",
        "strikethrough" => "ToggleStrikethrough",
        "highlight" => "ToggleHighlight",
        "inline_code" => "ToggleInlineCode",
        "inline_math" => "ToggleInlineMath",
        "insert_link" => "InsertLink",
        "insert_code_block" => "InsertCodeBlock",
        "insert_math_block" => "InsertMathBlock",
        "bullet_list" => "ToggleBulletList",
        "ordered_list" => "ToggleOrderedList",
        "task_list" => "ToggleTaskList",
        "quote" => "ToggleQuote",
        "heading_1" => "Heading1",
        "heading_2" => "Heading2",
        "heading_3" => "Heading3",
        "heading_4" => "Heading4",
        "heading_5" => "Heading5",
        "heading_6" => "Heading6",
        "body_text" => "BodyText",
        "indent" => "Indent",
        "outdent" => "Outdent",
        "toggle_preview" => "TogglePreview",
        "toggle_source" => "ToggleSourceMode",
        "toggle_sidebar" => "ToggleSidebar",
        "next_tab" => "NextTab",
        "prev_tab" => "PrevTab",
        "quick_open" => "QuickOpen",
        "zoom_in" => "ZoomIn",
        "zoom_out" => "ZoomOut",
        "zoom_reset" => "ZoomReset",
        "export_html" => "ExportHtml",
        "export_pdf" => "ExportPdf",
        "export_docx" => "ExportDocx",
        "ai_continue" => "AiContinue",
        "ai_polish" => "AiPolish",
        "ai_custom" => "AiCustomOpen",
        _ => return None,
    })
}

fn editor_keymap() -> Vec<KeyBinding> {
    vec![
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
        KeyBinding::new("secondary-a", ime_sandbox::SelectAll, Some("TextInput")),
        KeyBinding::new("secondary-v", ime_sandbox::Paste, Some("TextInput")),
        KeyBinding::new("secondary-c", ime_sandbox::Copy, Some("TextInput")),
        KeyBinding::new("secondary-x", ime_sandbox::Cut, Some("TextInput")),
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
        KeyBinding::new("secondary-z", BlockUndo, Some("BlockEditor")),
        KeyBinding::new("secondary-y", BlockRedo, Some("BlockEditor")),
        KeyBinding::new("secondary-shift-z", BlockRedo, Some("BlockEditor")),
        KeyBinding::new("delete", BlockDelete, Some("BlockEditor")),
        KeyBinding::new("secondary-left", BlockWordLeft, Some("BlockEditor")),
        KeyBinding::new("secondary-right", BlockWordRight, Some("BlockEditor")),
        KeyBinding::new(
            "secondary-shift-left",
            BlockSelectWordLeft,
            Some("BlockEditor"),
        ),
        KeyBinding::new(
            "secondary-shift-right",
            BlockSelectWordRight,
            Some("BlockEditor"),
        ),
        KeyBinding::new("secondary-a", BlockSelectAll, Some("BlockEditor")),
        KeyBinding::new("secondary-c", BlockCopy, Some("BlockEditor")),
        KeyBinding::new("secondary-x", BlockCut, Some("BlockEditor")),
        KeyBinding::new("secondary-v", BlockPaste, Some("BlockEditor")),
        KeyBinding::new("secondary-b", BlockToggleBold, Some("BlockEditor")),
        KeyBinding::new("secondary-i", BlockToggleItalic, Some("BlockEditor")),
        KeyBinding::new("secondary-`", BlockToggleInlineCode, Some("BlockEditor")),
        KeyBinding::new(
            "secondary-shift-x",
            BlockToggleStrikethrough,
            Some("BlockEditor"),
        ),
        KeyBinding::new(
            "secondary-shift-h",
            BlockToggleHighlight,
            Some("BlockEditor"),
        ),
        KeyBinding::new("secondary-l", BlockInsertLink, Some("BlockEditor")),
        KeyBinding::new(
            "secondary-shift-c",
            BlockInsertCodeBlock,
            Some("BlockEditor"),
        ),
        KeyBinding::new(
            "secondary-shift-m",
            BlockInsertMathBlock,
            Some("BlockEditor"),
        ),
        KeyBinding::new("alt-m", BlockToggleInlineMath, Some("BlockEditor")),
        KeyBinding::new(
            "secondary-shift-8",
            BlockToggleBulletList,
            Some("BlockEditor"),
        ),
        KeyBinding::new(
            "secondary-shift-7",
            BlockToggleOrderedList,
            Some("BlockEditor"),
        ),
        KeyBinding::new(
            "secondary-shift-9",
            BlockToggleTaskList,
            Some("BlockEditor"),
        ),
        KeyBinding::new("secondary-shift-q", BlockToggleQuote, Some("BlockEditor")),
        KeyBinding::new("alt-up", BlockMoveLineUp, Some("BlockEditor")),
        KeyBinding::new("alt-down", BlockMoveLineDown, Some("BlockEditor")),
        KeyBinding::new("secondary-d", BlockDuplicateLine, Some("BlockEditor")),
        KeyBinding::new("secondary-shift-e", BlockExportHtml, None),
        KeyBinding::new("secondary-shift-o", BlockOpenFolder, None),
        KeyBinding::new("secondary-w", BlockCloseTab, None),
        KeyBinding::new("secondary-shift-t", BlockReopenClosedTab, None),
        // 字号缩放（Ctrl+= / Ctrl+- / Ctrl+Shift+0 重置；Ctrl+0 已用于「正文段落」）
        KeyBinding::new("secondary-=", BlockZoomIn, None),
        KeyBinding::new("secondary-+", BlockZoomIn, None),
        KeyBinding::new("secondary--", BlockZoomOut, None),
        KeyBinding::new("secondary-shift-0", BlockZoomReset, None),
        KeyBinding::new("secondary-g", BlockGotoLine, None),
        KeyBinding::new("secondary-tab", BlockNextTab, None),
        KeyBinding::new("secondary-shift-tab", BlockPrevTab, None),
        KeyBinding::new("secondary-k", BlockQuickOpen, None),
        KeyBinding::new("f1", BlockCommandPalette, None),
        KeyBinding::new("secondary-shift-space", BlockCommandPalette, None),
        KeyBinding::new("secondary-shift-d", BlockExportDocx, None),
        KeyBinding::new("secondary-shift-p", BlockExportPdf, None),
        KeyBinding::new("secondary-p", BlockTogglePreview, None),
        KeyBinding::new("secondary-e", BlockToggleSourceMode, None),
        KeyBinding::new("secondary-\\", BlockToggleSidebar, None),
        KeyBinding::new("secondary-shift-l", BlockToggleSidebar, None),
        KeyBinding::new("secondary-,", BlockOpenSettings, None),
        KeyBinding::new("secondary-j", BlockAiContinue, Some("BlockEditor")),
        KeyBinding::new("secondary-shift-j", BlockAiPolish, Some("BlockEditor")),
        KeyBinding::new("secondary-shift-i", BlockAiCustomOpen, None),
        KeyBinding::new("secondary-shift-a", BlockAiContinue, Some("BlockEditor")),
        KeyBinding::new("secondary-shift-r", BlockAiPolish, Some("BlockEditor")),
        KeyBinding::new("secondary-f", BlockSearchOpen, None),
        KeyBinding::new("secondary-shift-f", BlockWorkspaceSearchOpen, None),
        KeyBinding::new("escape", BlockSearchClose, Some("BlockEditor")),
        KeyBinding::new("escape", BlockSearchClose, Some("TextInput")),
        KeyBinding::new("enter", BlockSearchNext, Some("TextInput")),
        KeyBinding::new("shift-enter", BlockSearchPrev, Some("TextInput")),
        // 帧耗时 overlay（Phase 1 度量）
        KeyBinding::new("f12", BlockTogglePerf, Some("BlockEditor")),
        // 标题级别（Typora 行为）
        KeyBinding::new("secondary-1", BlockHeading1, Some("BlockEditor")),
        KeyBinding::new("secondary-2", BlockHeading2, Some("BlockEditor")),
        KeyBinding::new("secondary-3", BlockHeading3, Some("BlockEditor")),
        KeyBinding::new("secondary-4", BlockHeading4, Some("BlockEditor")),
        KeyBinding::new("secondary-5", BlockHeading5, Some("BlockEditor")),
        KeyBinding::new("secondary-6", BlockHeading6, Some("BlockEditor")),
        KeyBinding::new("secondary-0", BlockBodyText, Some("BlockEditor")),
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
            "secondary-a",
            nmd_ui::text_input::SelectAll,
            Some("TextInput"),
        ),
        KeyBinding::new("home", nmd_ui::text_input::Home, Some("TextInput")),
        KeyBinding::new("end", nmd_ui::text_input::End, Some("TextInput")),
        KeyBinding::new("secondary-v", nmd_ui::text_input::Paste, Some("TextInput")),
        KeyBinding::new("secondary-c", nmd_ui::text_input::Copy, Some("TextInput")),
        KeyBinding::new("secondary-x", nmd_ui::text_input::Cut, Some("TextInput")),
        KeyBinding::new("tab", nmd_ui::text_input::TabNext, Some("TextInput")),
        KeyBinding::new("secondary-s", BlockSave, None),
        KeyBinding::new("secondary-shift-s", BlockSaveAs, None),
        KeyBinding::new("secondary-o", BlockOpen, None),
        KeyBinding::new("secondary-n", BlockNew, None),
        // 通用
        KeyBinding::new("secondary-q", ime_sandbox::Quit, None),
    ]
}

/// 启动恢复判定结果。
enum RecoveryOutcome {
    /// 真崩溃（磁盘与快照不一致 / 文档已不可读 / 未命名非空草稿）。
    RealCrash,
    /// 快照与磁盘一致（正常退出或已保存），可静默清理。
    Stale { disk_content: Option<String> },
}

/// 后台执行：读盘比对判定是否真崩溃（整篇读取 + LF 归一在后台线程完成）。
/// 快照存的是内存 LF 形态：比对前先把磁盘内容归一，否则 CRLF 文件每次
/// 启动都会误报"已从崩溃快照恢复"。
fn evaluate_recovery(recovery: storage::Recovery) -> (storage::Recovery, RecoveryOutcome) {
    let outcome = if let Some(path) = &recovery.doc_path {
        match std::fs::read_to_string(path) {
            Ok(disk_content) => {
                if nmd_core::normalize_to_lf(&disk_content) != recovery.content {
                    RecoveryOutcome::RealCrash
                } else {
                    RecoveryOutcome::Stale {
                        disk_content: Some(disk_content),
                    }
                }
            }
            Err(_) => RecoveryOutcome::RealCrash,
        }
    } else if recovery.content.trim().is_empty() {
        RecoveryOutcome::Stale { disk_content: None }
    } else {
        RecoveryOutcome::RealCrash
    };
    (recovery, outcome)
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

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归：键位串必须全部能被 gpui 解析。
    /// 历史上 Batch 3 用了 gpui 0.2.2 不支持的 `platform-` 前缀，键位表只在
    /// 启动时构建，编译与测试矩阵均抓不到——一启动就 panic。修饰符正确写法
    /// 是 `secondary-`（macOS → ⌘，其余平台 → Ctrl）。
    #[test]
    fn editor_keymap_bindings_parse() {
        let bindings = editor_keymap();
        assert!(
            bindings.len() >= 100,
            "键位表应完整加载，实际 {} 条",
            bindings.len()
        );
    }

    /// 每条可自定义命令都要有对应的 Action，否则设置页能录却按不出来。
    #[test]
    fn every_customizable_command_has_an_action() {
        for command in nmd_ui::keymap::COMMANDS {
            assert!(
                command_action(command.id).is_some(),
                "命令 {} 缺少 Action 映射",
                command.id
            );
            assert!(
                action_type_for(command.id).is_some(),
                "命令 {} 缺少 Action 类型名",
                command.id
            );
        }
    }

    /// 自定义后的键位表也全部能被 gpui 解析，且默认键位里的旧绑定已摘掉。
    #[test]
    fn overridden_keymap_rebuilds_and_parses() {
        let mut overrides = nmd_ui::keymap::Overrides::new();
        // 换一条、解一条
        overrides.insert("bold".into(), "ctrl-shift-b".into());
        overrides.insert("italic".into(), String::new());
        let bindings = keymap_with_overrides(&overrides).expect("自定义键位表应能构建");
        // 用 GPUI 的解析形态比较（显示形态依赖平台，Linux 上会写成 ctrl-…）
        let all: Vec<String> = bindings
            .iter()
            .flat_map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| {
                        let inner = keystroke.inner();
                        format!(
                            "{}-{}",
                            nmd_ui::keymap::normalize_keys(&keystroke.to_string()),
                            inner.key
                        )
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let _ = all;
        let all: Vec<String> = bindings
            .iter()
            .flat_map(|binding| {
                binding
                    .keystrokes()
                    .iter()
                    .map(|keystroke| nmd_ui::keymap::normalize_keys(&keystroke.to_string()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert!(all.contains(&"ctrl-shift-b".to_string()), "新键位应生效");
        // 默认的 Ctrl+B（加粗）不应再出现
        assert!(
            !all.iter().any(|keys| keys.eq_ignore_ascii_case("ctrl-b")),
            "旧默认键位应被摘掉：{all:?}"
        );
        // 解绑的「斜体」不再占用 Ctrl+I
        assert!(
            !all.iter().any(|keys| keys.eq_ignore_ascii_case("ctrl-i")),
            "解绑后不应再绑 Ctrl+I"
        );
        assert!(bindings.len() > 100, "重建后的键位表应完整");
    }

    /// 写坏的键位串报错而不是 panic。
    #[test]
    fn invalid_override_reports_an_error() {
        let mut overrides = nmd_ui::keymap::Overrides::new();
        overrides.insert("bold".into(), "ctrl-".into());
        // `ctrl-` 在 GPUI 里能解析成空键名，这里至少要能走到校验分支而不 panic
        let _ = keymap_with_overrides(&overrides);
        let mut stepwise = nmd_ui::keymap::Overrides::new();
        stepwise.insert("bold".into(), "ctrl-k ctrl-c".into());
        assert!(keymap_with_overrides(&stepwise).is_err());
    }
}

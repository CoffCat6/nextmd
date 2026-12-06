//! 文件持久化、工作区扫描监听、Wiki 双链跳转与多标签会话快照管理。

use std::path::{Path, PathBuf};

use gpui::{App, Entity, PathPromptOptions, WindowBounds};
use nmd_ui::block_prototype::{BlockPrototype, SidebarTab, UiSessionSnapshot, UiSessionTab};

use crate::storage;
use crate::watcher;

/// 检测磁盘文件的换行风格（前 8KB 采样；不存在/不可读视为 Lf）。
pub(crate) fn detect_disk_line_ending(path: &Path) -> nmd_core::LineEnding {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(path) else {
        return nmd_core::LineEnding::Lf;
    };
    let mut buf = Vec::new();
    let _ = file.take(8192).read_to_end(&mut buf);
    nmd_core::detect_line_ending(&String::from_utf8_lossy(&buf))
}

/// 自动保存：有路径时后台原子写盘（未命名文档没有落盘目标，写恢复快照），
/// **写盘成功后才清 dirty**，失败在顶栏提示——磁盘满/权限等写盘错误不再静默丢弃。
pub(crate) fn autosave_now(root: &Entity<BlockPrototype>, cx: &mut App) {
    let (content, path) = root.update(cx, |view, _| {
        let content = view.content();
        let path = view.path().map(|p| p.to_path_buf());
        (content, path)
    });
    let root = root.clone();
    // 日志与本地历史用的路径副本：path 会被下面的异步块移走
    let path_for_log = path.clone();
    let path_for_history = path.clone();
    cx.spawn(async move |cx| {
        let outcome = cx
            .background_executor()
            .spawn(async move {
                // 有路径：先落盘。落盘成功后磁盘内容即与内存一致，无需再写
                // recovery——它只在「存在未落盘的改动」时才有意义。
                //
                // 旧实现无条件先写 recovery，于是每次键入停顿 800ms 都要多付一次
                // 完整原子写（create + write + fsync + rename）。连续写作时这是
                // 每分钟数十次多余 fsync。
                if let Some(p) = path.as_deref() {
                    // 换行还原（跨平台适配 §3.2）：按磁盘文件既有风格写回
                    let text = nmd_core::apply_line_ending(&content, detect_disk_line_ending(p));
                    let result = storage::save_atomic(p, &text);
                    if result.is_ok() {
                        // 已落盘：该文档的快照不再需要。
                        // 只在快照确实属于这个文档时清理——recovery.md 是单槽，
                        // 切标签后可能存着另一个标签的未保存内容，不能误删。
                        storage::clear_recovery_if_doc(p);
                        // 本地历史留一份底（内容没变、或离上一份太近时不会存）
                        let _ = crate::history_store::record(
                            p,
                            &content,
                            nmd_ui::SnapshotSource::Autosave,
                        );
                    }
                    result
                } else {
                    // 未命名文档没有落盘目标，recovery 是唯一的内容保全手段
                    let _ = storage::write_recovery(None, &content);
                    Ok(())
                }
            })
            .await;
        if outcome.is_ok() {
            // 通知 watcher 快速通道跳过本次自家写盘事件（D8 防误报）
            watcher::note_self_write();
            // 侧栏「历史」页可能开着：把最新列表送回去
            if let Some(path) = path_for_history {
                crate::history_ops::refresh(&root, &path, cx).await;
            }
        }
        let _ = root.update(cx, |view, cx| match outcome {
            // set_saved 内部会刷新 disk_mtime 并清 external_modified
            Ok(()) => view.set_saved(cx),
            Err(err) => {
                eprintln!("自动保存失败：{err}");
                crate::crash::note(format!("自动保存失败：{err}（路径 {:?}）", path_for_log));
                // dirty 保持 true：关闭确认与标签切换仍会拦截，
                // 用户不会误以为内容已落盘
                view.set_note(Some(format!("自动保存失败：{err}")), cx);
            }
        });
    })
    .detach();
}

/// 显式保存（Ctrl+S）：有路径直接写，无路径走另存为对话框。
pub(crate) fn save_document(root: &Entity<BlockPrototype>, cx: &mut App) {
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

pub(crate) fn finish_save(
    root: &Entity<BlockPrototype>,
    cx: &mut App,
    path: PathBuf,
    content: String,
) {
    let migration = storage::migrate_temp_assets(&path, &content);
    // 换行还原：按目标文件既有风格写回（跨平台适配 §3.2）
    let text = nmd_core::apply_line_ending(&migration.text, detect_disk_line_ending(&path));
    let result = storage::save_atomic(&path, &text);
    match result {
        Ok(()) => {
            let (history_path, history_text) = (path.clone(), migration.text.clone());
            let _ = storage::push_recent(&path);
            storage::clear_recovery(); // 已落盘，快照不再需要
            watcher::note_self_write();
            root.update(cx, |view, cx| {
                view.apply_saved_migration(path, &migration.text, &migration.rewrites, cx);
                view.set_note(None, cx);
            });
            refresh_recents(root, cx);
            crate::history_ops::keep_later(
                root,
                history_path,
                history_text,
                nmd_ui::SnapshotSource::Save,
                cx,
            );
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
pub(crate) fn prompt_save_as(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let home = nmd_platform::home_dir();
    let receiver = cx.prompt_for_new_path(&home, Some("未命名.md"));
    cx.spawn(async move |cx| {
        if let Ok(Ok(Some(path))) = receiver.await {
            let Ok(content) = root.update(cx, |view, _| view.content()) else {
                return;
            };
            let migration = storage::migrate_temp_assets(&path, &content);
            // 换行还原：覆盖已存在文件时按其既有风格写回（跨平台适配 §3.2）
            let text = nmd_core::apply_line_ending(&migration.text, detect_disk_line_ending(&path));
            if let Err(err) = storage::save_atomic(&path, &text) {
                eprintln!("保存失败：{err}");
                let _ = root.update(cx, |view, cx| {
                    view.set_note(Some(format!("保存失败：{err}")), cx);
                    view.on_save_as_finished(false, cx);
                });
                return;
            }
            watcher::note_self_write();
            let (history_path, history_text) = (path.clone(), migration.text.clone());
            let _ = storage::push_recent(&path);
            storage::clear_recovery();
            if let Err(err) = root.update(cx, |view, cx| {
                view.apply_saved_migration(path, &migration.text, &migration.rewrites, cx);
                view.set_note(None, cx);
                view.on_save_as_finished(true, cx);
            }) {
                eprintln!("保存后更新视图失败：{err}");
            }
            crate::history_ops::keep(
                &root,
                &history_path,
                history_text,
                nmd_ui::SnapshotSource::Save,
                cx,
            )
            .await;
            let recents = storage::load_recents();
            let _ = root.update(cx, |view, cx| view.set_recents(recents, cx));
        } else {
            let _ = root.update(cx, |view, cx| view.on_save_as_finished(false, cx));
        }
    })
    .detach();
}

/// 选择本地图片文件并导入文档 `assets/` 后插入 Markdown 语法。
pub(crate) fn insert_local_image(root: &Entity<BlockPrototype>, cx: &mut App) {
    let root = root.clone();
    let receiver = cx.prompt_for_paths(PathPromptOptions {
        files: true,
        directories: false,
        multiple: false,
        prompt: Some("选择要插入的图片".into()),
    });
    cx.spawn(async move |cx| {
        let Some(src) = receiver
            .await
            .ok()
            .and_then(|r| r.ok())
            .flatten()
            .and_then(|paths| paths.into_iter().next())
        else {
            return;
        };
        let doc_path = root
            .update(cx, |view, _| view.path().map(Path::to_path_buf))
            .ok()
            .flatten();
        let copied = cx
            .background_executor()
            .spawn(async move { storage::copy_image_into_assets(doc_path.as_deref(), &src) })
            .await;
        match copied {
            Ok((alt, url)) => {
                let _ = root.update(cx, |view, cx| view.insert_image_markdown(&alt, &url, cx));
            }
            Err(err) => {
                let _ = root.update(cx, |view, cx| {
                    view.set_note(Some(format!("导入图片失败：{err}")), cx);
                });
            }
        }
    })
    .detach();
}

/// 打开工作区文件夹：后台递归收集所有 Markdown 文件并更新侧栏。
pub(crate) fn open_folder(root: &Entity<BlockPrototype>, cx: &mut App) {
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

pub(crate) fn open_workspace_dir(root: &Entity<BlockPrototype>, dir: PathBuf, cx: &mut App) {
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

pub(crate) fn collect_markdown_files(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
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
pub(crate) fn open_paths_async(
    root: &Entity<BlockPrototype>,
    paths: Vec<PathBuf>,
    as_new_tab: bool,
    cx: &mut App,
) {
    if paths.is_empty() {
        return;
    }
    let root = root.clone();
    let large_file = paths.iter().any(|p| {
        std::fs::metadata(p)
            .map(|m| m.len() > 5 * 1024 * 1024)
            .unwrap_or(false)
    });
    let loading_msg = if large_file {
        "正在打开大文件…"
    } else {
        "正在打开…"
    };
    root.update(cx, |view, cx| view.set_note(Some(loading_msg.into()), cx));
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
pub(crate) fn reload_active_document(root: &Entity<BlockPrototype>, cx: &mut App) {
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
pub(crate) fn open_wiki_link(root: &Entity<BlockPrototype>, target: &str, cx: &mut App) {
    let raw = target.trim();
    if raw.is_empty() {
        return;
    }
    // 三段拆分：`路径#标题^块号`。只有路径部分参与文件定位/创建，
    // 否则 `[[笔记#小节]]` 会被当成文件名 `笔记#小节.md` 并在磁盘上
    // 撒出一个垃圾文件（这是接入 Obsidian 式双链后最容易踩的坑）。
    let Some(parsed) = nmd_core::inline::parse_wiki_target(raw) else {
        root.update(cx, |view, cx| {
            view.set_note(Some(format!("无效的双链目标：[[{raw}]]")), cx);
        });
        return;
    };
    if let Some(block) = &parsed.block {
        // 块引用（`^id`）需要文档模型支持块 ID，当前只提示不定位
        root.update(cx, |view, cx| {
            view.set_note(
                Some(format!("块引用定位暂不支持：^{block}（已定位到笔记开头）")),
                cx,
            );
        });
    }
    // 纯本文锚点 `[[#小节]]`：不涉及文件，直接在当前文档内跳转
    if parsed.is_local_anchor() && parsed.path.is_none() {
        let Some(heading) = parsed.heading.clone() else {
            return;
        };
        let slug = nmd_core::slug::slugify_heading(&heading);
        let found = root.update(cx, |view, cx| match view.heading_offset_for_slug(&slug) {
            Some(offset) => {
                view.jump_to_offset(offset, cx);
                true
            }
            None => false,
        });
        if !found {
            root.update(cx, |view, cx| {
                view.set_note(Some(format!("未找到本文标题：#{heading}")), cx);
            });
        }
        return;
    }
    let raw = parsed.path.clone().unwrap_or_default();
    if raw.is_empty() {
        return;
    }
    let raw = raw.as_str();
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

    // 带 `#标题` 时，打开后按 slug 定位到对应标题
    let heading_slug = parsed
        .heading
        .as_ref()
        .map(|h| nmd_core::slug::slugify_heading(h));

    if let Some(path) = found {
        root.update(cx, |view, _| {
            view.set_pending_anchor(path.clone(), heading_slug.clone());
        });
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
                watcher::note_self_write();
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
pub(crate) fn start_workspace_and_file_watcher(
    root: &Entity<BlockPrototype>,
    win_handle: gpui::WindowHandle<BlockPrototype>,
    cx: &mut App,
) {
    let fast_root = root.clone();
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
            // 跨平台适配 D8：把工作区与活动文档加入 notify 监听（已加过的跳过）
            watcher::retarget(active_path.as_deref(), ws_dir.as_deref());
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

    // 跨平台适配 D8：notify 快速通道——外部修改/工作区变更秒级响应；
    // notify 未就绪时仅靠上方 1.5s 轮询兜底
    start_notify_fast_path(fast_root, cx);
}

/// notify 事件快速通道：事件代次变化 → 外部修改检测 + 工作区刷新。
/// 自家写盘（self_epoch 变化）跳过一次事件，避免误报"外部修改"。
fn start_notify_fast_path(root: Entity<BlockPrototype>, cx: &mut App) {
    if !watcher::is_active() {
        return;
    }
    cx.spawn(async move |cx| {
        let mut last_event_epoch = 0u64;
        let mut last_self_epoch = 0u64;
        loop {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(300))
                .await;
            let (event_epoch, self_epoch) = watcher::epochs();
            if event_epoch == last_event_epoch {
                continue;
            }
            last_event_epoch = event_epoch;
            if self_epoch != last_self_epoch {
                // 本次事件来自本应用的写盘：记录代次即可，不检查
                last_self_epoch = self_epoch;
                continue;
            }
            let Ok((active_path, recorded_mtime, already_flagged, ws_dir)) =
                root.update(cx, |view, _| {
                    (
                        view.path().map(Path::to_path_buf),
                        view.disk_mtime(),
                        view.external_modified(),
                        view.workspace_dir_path().map(Path::to_path_buf),
                    )
                })
            else {
                break;
            };
            let check_path = active_path.clone();
            let check_dir = ws_dir.clone();
            let (disk_mtime, ws_files) = cx
                .background_executor()
                .spawn(async move {
                    let mtime = if !already_flagged {
                        check_path
                            .as_deref()
                            .and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
                    } else {
                        None
                    };
                    let files = check_dir.as_deref().map(|dir| {
                        let mut out = Vec::new();
                        collect_markdown_files(dir, 0, &mut out);
                        out.sort();
                        out
                    });
                    (mtime, files)
                })
                .await;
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
pub(crate) fn open_document(root: &Entity<BlockPrototype>, cx: &mut App) {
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
pub(crate) fn refresh_recents(root: &Entity<BlockPrototype>, cx: &mut App) {
    let recents = storage::load_recents();
    root.update(cx, |view, cx| view.set_recents(recents, cx));
}

/// 新建：替换为空文档并清除恢复快照。
pub(crate) fn new_document(root: &Entity<BlockPrototype>, cx: &mut App) {
    root.update(cx, |view, cx| {
        view.set_document(None, "", cx);
        view.set_note(None, cx);
    });
    storage::clear_recovery();
}

pub(crate) fn build_session_state(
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
        sidebar_tab: snap.sidebar_tab.name().to_string(),
        preview_mode: snap.preview_mode,
        source_mode: snap.source_mode,
        expanded_folders: snap.expanded_folders,
        collapsed_headings: snap.collapsed_headings,
        window_width,
        window_height,
        window_x,
        window_y,
    }
}

pub(crate) fn persist_session_sync(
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
pub(crate) fn restore_session_async(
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
                    sidebar_tab: SidebarTab::from_name(&session.sidebar_tab),
                    preview_mode: session.preview_mode,
                    source_mode: session.source_mode,
                    expanded_folders: session.expanded_folders,
                    collapsed_headings: session.collapsed_headings,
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

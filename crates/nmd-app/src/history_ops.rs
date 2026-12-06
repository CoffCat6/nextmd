//! 本地历史与编辑器之间的衔接：读写磁盘都在后台线程，结果再送回编辑器。
//! 存储本身见 `history_store`。

use std::path::{Path, PathBuf};

use gpui::{App, AsyncApp, Entity};
use nmd_ui::{BlockPrototype, SnapshotSource};

use crate::{file_ops, history_store, storage};

/// 给一份内容留底；真的存下来之后把最新列表送回编辑器
/// （侧栏「历史」页开着时立刻能看到）。
pub(crate) async fn keep(
    root: &Entity<BlockPrototype>,
    path: &Path,
    content: String,
    source: SnapshotSource,
    cx: &mut AsyncApp,
) {
    let stored = cx
        .background_executor()
        .spawn({
            let path = path.to_path_buf();
            async move { history_store::record(&path, &content, source) }
        })
        .await;
    if stored {
        refresh(root, path, cx).await;
    }
}

/// [`keep`] 的同步入口：调用方立即返回。
pub(crate) fn keep_later(
    root: &Entity<BlockPrototype>,
    path: PathBuf,
    content: String,
    source: SnapshotSource,
    cx: &mut App,
) {
    let root = root.clone();
    cx.spawn(async move |cx| keep(&root, &path, content, source, cx).await)
        .detach();
}

/// 重新读出某个文档的历史列表送到编辑器。
pub(crate) async fn refresh(root: &Entity<BlockPrototype>, path: &Path, cx: &mut AsyncApp) {
    let entries = cx
        .background_executor()
        .spawn({
            let path = path.to_path_buf();
            async move { history_store::list(&path) }
        })
        .await;
    let _ = root.update(cx, |view, cx| view.set_history_entries(path, entries, cx));
}

/// 读出一份历史全文，送到编辑器的侧栏里预览。
pub(crate) async fn read(root: &Entity<BlockPrototype>, path: &Path, id: &str, cx: &mut AsyncApp) {
    let content = cx
        .background_executor()
        .spawn({
            let (path, id) = (path.to_path_buf(), id.to_string());
            async move { history_store::read(&path, &id) }
        })
        .await;
    if let Some(content) = content {
        let _ = root.update(cx, |view, cx| view.show_history_version(id, content, cx));
    }
}

pub(crate) async fn delete(
    root: &Entity<BlockPrototype>,
    path: &Path,
    id: &str,
    cx: &mut AsyncApp,
) {
    cx.background_executor()
        .spawn({
            let (path, id) = (path.to_path_buf(), id.to_string());
            async move {
                let _ = history_store::delete(&path, &id);
            }
        })
        .await;
    refresh(root, path, cx).await;
}

pub(crate) async fn clear(root: &Entity<BlockPrototype>, path: &Path, cx: &mut AsyncApp) {
    cx.background_executor()
        .spawn({
            let path = path.to_path_buf();
            async move {
                let _ = history_store::clear(&path);
            }
        })
        .await;
    refresh(root, path, cx).await;
}

/// 把一份历史全文另存为文件（正文里的临时图片一并迁到目标目录的 `assets/`）。
pub(crate) fn save_copy(root: &Entity<BlockPrototype>, content: String, cx: &mut App) {
    let root = root.clone();
    let home = nmd_platform::home_dir();
    let receiver = cx.prompt_for_new_path(&home, Some("历史版本.md"));
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(path))) = receiver.await else {
            return;
        };
        let saved = cx
            .background_executor()
            .spawn(async move {
                let migration = storage::migrate_temp_assets(&path, &content);
                let text = nmd_core::apply_line_ending(
                    &migration.text,
                    file_ops::detect_disk_line_ending(&path),
                );
                storage::save_atomic(&path, &text)
            })
            .await;
        let note = match saved {
            Ok(()) => Some("历史版本已另存".to_string()),
            Err(err) => Some(format!("另存失败：{err}")),
        };
        let _ = root.update(cx, |view, cx| view.set_note(note, cx));
    })
    .detach();
}

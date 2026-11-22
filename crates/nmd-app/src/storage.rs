//! 文件持久化（计划书 4.1/4.3：自动保存与崩溃恢复属 app 层）。
//!
//! * **原子写盘**：写同目录临时文件 → fsync → rename 覆盖，任何一步
//!   失败都不会破坏原文档
//! * **崩溃恢复快照**：自动保存时同步写快照（首行 = 原文档路径，可为
//!   空），启动时若存在即恢复；显式保存成功后清除
//! * **最近文件**：每行一个路径，新在前，去重后截断到 10 条
//!
//! 公开函数作用于用户缓存目录（`$XDG_CACHE_HOME/nextmd`）；`*_in`
//! 变体接受显式目录供测试使用。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 自动保存的恢复快照文件名。
const RECOVERY_FILE: &str = "recovery.md";
/// 最近文件列表文件名。
const RECENTS_FILE: &str = "recent.md";
/// 最近文件条目上限。
const RECENTS_CAP: usize = 10;

// ---------------------------------------------------------------------------
// 原子写盘
// ---------------------------------------------------------------------------

/// 原子写盘：临时文件 → fsync → rename。
pub fn save_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nextmd".into());
    let tmp = parent.join(format!(".{stem}.nextmd-tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

// ---------------------------------------------------------------------------
// 崩溃恢复快照
// ---------------------------------------------------------------------------

/// 一份恢复快照。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    /// 快照对应的原文档路径（未命名文档为 None）。
    pub doc_path: Option<PathBuf>,
    pub content: String,
}

/// 用户缓存目录。
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home().join(".cache"));
    base.join("nextmd")
}

/// 写崩溃恢复快照。
pub fn write_recovery(doc_path: Option<&Path>, content: &str) -> std::io::Result<()> {
    write_recovery_in(&cache_dir(), doc_path, content)
}

/// 读取崩溃恢复快照；不存在时返回 None。
pub fn load_recovery() -> Option<Recovery> {
    load_recovery_in(&cache_dir())
}

/// 清除崩溃恢复快照（显式保存成功 / 新建文档后调用）。
pub fn clear_recovery() {
    clear_recovery_in(&cache_dir());
}

fn write_recovery_in(dir: &Path, doc_path: Option<&Path>, content: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let meta = doc_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!("{RECOVERY_FILE}.tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        writeln!(file, "{meta}")?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
    }
    fs::rename(&tmp, dir.join(RECOVERY_FILE))
}

fn load_recovery_in(dir: &Path) -> Option<Recovery> {
    let text = fs::read_to_string(dir.join(RECOVERY_FILE)).ok()?;
    let (meta, content) = text.split_once('\n')?;
    let doc_path = if meta.is_empty() {
        None
    } else {
        Some(PathBuf::from(meta))
    };
    Some(Recovery {
        doc_path,
        content: content.to_string(),
    })
}

fn clear_recovery_in(dir: &Path) {
    let _ = fs::remove_file(dir.join(RECOVERY_FILE));
}

// ---------------------------------------------------------------------------
// 最近文件
// ---------------------------------------------------------------------------

/// 记录一次打开/保存（去重置顶，截断到上限）。
pub fn push_recent(path: &Path) -> std::io::Result<()> {
    push_recent_in(&cache_dir(), path)
}

/// 读取最近文件列表（新在前）。W12 接入最近文件 UI 后消费。
#[allow(dead_code)]
pub fn load_recents() -> Vec<PathBuf> {
    load_recents_in(&cache_dir())
}

fn push_recent_in(dir: &Path, path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut recents = load_recents_in(dir);
    recents.retain(|p| p != path);
    recents.insert(0, path.to_path_buf());
    recents.truncate(RECENTS_CAP);
    let tmp = dir.join(format!("{RECENTS_FILE}.tmp"));
    {
        let mut file = fs::File::create(&tmp)?;
        for p in &recents {
            writeln!(file, "{}", p.to_string_lossy())?;
        }
        file.sync_all()?;
    }
    fs::rename(&tmp, dir.join(RECENTS_FILE))
}

fn load_recents_in(dir: &Path) -> Vec<PathBuf> {
    fs::read_to_string(dir.join(RECENTS_FILE))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

fn home() -> PathBuf {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nextmd-storage-test-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn atomic_save_writes_content_and_leaves_no_tmp() {
        let dir = temp_dir("atomic");
        let target = dir.join("笔记.md");
        save_atomic(&target, "# 内容\n\n正文").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "# 内容\n\n正文");
        // 覆盖写 + 无临时文件残留
        save_atomic(&target, "更新后").unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), "更新后");
        let leftovers: Vec<_> = fs::read_dir(&dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().contains("tmp"))
            .collect();
        assert!(leftovers.is_empty(), "临时文件残留：{leftovers:?}");
    }

    #[test]
    fn recovery_roundtrip_with_and_without_path() {
        let dir = temp_dir("recovery");
        write_recovery_in(&dir, Some(Path::new("/home/zy/笔记.md")), "内容甲").unwrap();
        let rec = load_recovery_in(&dir).unwrap();
        assert_eq!(rec.doc_path, Some(PathBuf::from("/home/zy/笔记.md")));
        assert_eq!(rec.content, "内容甲");

        // 未命名文档：meta 行为空
        write_recovery_in(&dir, None, "\n首行为空的内容").unwrap();
        let rec = load_recovery_in(&dir).unwrap();
        assert_eq!(rec.doc_path, None);
        assert_eq!(rec.content, "\n首行为空的内容");

        clear_recovery_in(&dir);
        assert!(load_recovery_in(&dir).is_none());
    }

    #[test]
    fn recovery_missing_returns_none() {
        let dir = temp_dir("recovery-missing");
        assert!(load_recovery_in(&dir).is_none());
    }

    #[test]
    fn recents_dedup_and_cap() {
        let dir = temp_dir("recents");
        for i in 0..12 {
            push_recent_in(&dir, &PathBuf::from(format!("/tmp/文档{i}.md"))).unwrap();
        }
        push_recent_in(&dir, &Path::new("/tmp/文档3.md")).unwrap(); // 去重置顶
        let recents = load_recents_in(&dir);
        assert_eq!(recents.len(), 10);
        assert_eq!(recents[0], PathBuf::from("/tmp/文档3.md"));
        assert_eq!(recents[1], PathBuf::from("/tmp/文档11.md"));
        assert_eq!(recents.last().unwrap(), &PathBuf::from("/tmp/文档2.md"));
    }
}

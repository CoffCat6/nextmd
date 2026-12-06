//! 本地历史：把文档的旧版本留在数据目录里，误改、误替换之后还能找回来。
//!
//! 什么时候留底：每次保存（自动或手动）、跨文件替换写盘之前、放弃内存里的内容
//! 载入外部修改之前、恢复另一个历史版本之前。内容与最新一份相同的不再存；
//! 两次自动保存的留底之间至少间隔 [`AUTOSAVE_SPACING`]。每份文档最多保留
//! [`KEEP_PER_DOC`] 份，超过 [`KEEP_DAYS`] 天的在启动时清理。
//!
//! 快照就是当时的 Markdown 全文，可以直接打开。目录结构：
//! `<数据目录>/history/<文档路径键>/<毫秒时间戳>-<序号>-<来源>-<内容摘要>.md`
//!
//! 公开函数作用于用户数据目录（`$XDG_DATA_HOME/nextmd`）；`*_in` 变体接受显式
//! 目录供测试使用。本模块只做磁盘读写，与编辑器的衔接在 `history_ops`。

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nmd_ui::{HistoryEntry, SnapshotSource};

/// 每份文档最多保留的份数。
pub const KEEP_PER_DOC: usize = 50;
/// 快照最多保留的天数（启动时清理）。
pub const KEEP_DAYS: u64 = 30;
/// 两次自动保存留底之间的最短间隔。
const AUTOSAVE_SPACING: Duration = Duration::from_secs(60);
/// 列表里每份历史的预览长度（字节）。
const PREVIEW_BYTES: usize = 600;
/// 同一毫秒内的第几份：不同文档、不同线程之间也不会重名。
static SEQ: AtomicU64 = AtomicU64::new(0);

/// 本地历史所在的根目录。
fn root() -> PathBuf {
    nmd_platform::data_dir().join("history")
}

/// 给 `content` 留一份底。返回是否真的存了（内容没变、或离上一份自动保存太近时不存）。
pub fn record(path: &Path, content: &str, source: SnapshotSource) -> bool {
    record_in(&root(), path, content, source, SystemTime::now())
}

/// 某个文档的历史，最新在前。
pub fn list(path: &Path) -> Vec<HistoryEntry> {
    list_in(&root(), path)
}

/// 读出一份历史全文。
pub fn read(path: &Path, id: &str) -> Option<String> {
    read_in(&root(), path, id)
}

/// 删除一份历史。
pub fn delete(path: &Path, id: &str) -> bool {
    delete_in(&root(), path, id)
}

/// 清空某个文档的历史，返回删掉的份数。
pub fn clear(path: &Path) -> usize {
    clear_in(&root(), path)
}

/// 删除所有文档里超过 [`KEEP_DAYS`] 天的历史，返回删掉的份数。
pub fn prune() -> usize {
    prune_in(&root(), SystemTime::now())
}

pub fn record_in(
    dir: &Path,
    doc_path: &Path,
    content: &str,
    source: SnapshotSource,
    now: SystemTime,
) -> bool {
    let entries = list_in(dir, doc_path);
    let digest = content_digest(content);
    // 内容与最新一份相同：不重复存
    if entries
        .first()
        .is_some_and(|latest| latest.digest == digest)
    {
        return false;
    }
    // 自动保存很频繁：两份之间至少间隔一阵（内容变了才存，手动保存不受此限）
    if source == SnapshotSource::Autosave
        && let Some(last) = entries
            .iter()
            .find(|entry| entry.source == SnapshotSource::Autosave)
        && now
            .duration_since(last.saved_at)
            .is_ok_and(|gap| gap < AUTOSAVE_SPACING)
    {
        return false;
    }
    let id = format!(
        "{}-{}-{}-{digest}",
        unix_millis(now),
        SEQ.fetch_add(1, Ordering::Relaxed),
        source.file_tag()
    );
    let folder = doc_dir(dir, doc_path);
    if std::fs::create_dir_all(&folder).is_err()
        || crate::storage::save_atomic(&folder.join(format!("{id}.md")), content).is_err()
    {
        return false;
    }
    // 每份文档最多留 KEEP_PER_DOC 份：连同刚存的这份，更早的从这里起删掉
    for stale in entries.iter().skip(KEEP_PER_DOC.saturating_sub(1)) {
        let _ = std::fs::remove_file(folder.join(format!("{}.md", stale.id)));
    }
    true
}

pub fn list_in(dir: &Path, doc_path: &Path) -> Vec<HistoryEntry> {
    let Ok(files) = std::fs::read_dir(doc_dir(dir, doc_path)) else {
        return Vec::new();
    };
    let mut entries: Vec<HistoryEntry> = files
        .flatten()
        .filter_map(|file| parse_entry(&file.path()))
        .collect();
    entries.sort_by(|a, b| (b.saved_at, &b.id).cmp(&(a.saved_at, &a.id)));
    entries.truncate(KEEP_PER_DOC);
    entries
}

pub fn read_in(dir: &Path, doc_path: &Path, id: &str) -> Option<String> {
    if !is_valid_id(id) {
        return None;
    }
    std::fs::read_to_string(doc_dir(dir, doc_path).join(format!("{id}.md"))).ok()
}

pub fn delete_in(dir: &Path, doc_path: &Path, id: &str) -> bool {
    is_valid_id(id) && std::fs::remove_file(doc_dir(dir, doc_path).join(format!("{id}.md"))).is_ok()
}

pub fn clear_in(dir: &Path, doc_path: &Path) -> usize {
    list_in(dir, doc_path)
        .iter()
        .filter(|entry| delete_in(dir, doc_path, &entry.id))
        .count()
}

pub fn prune_in(dir: &Path, now: SystemTime) -> usize {
    let Ok(docs) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0;
    for doc in docs.flatten() {
        let Ok(files) = std::fs::read_dir(doc.path()) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if parse_stamp(&path).is_some_and(|saved_at| {
                now.duration_since(saved_at)
                    .is_ok_and(|age| age > Duration::from_secs(KEEP_DAYS * 24 * 60 * 60))
            }) && std::fs::remove_file(&path).is_ok()
            {
                removed += 1;
            }
        }
    }
    removed
}

/// 文档路径 → 存放它的历史的目录名：路径里各段换成下划线，再接路径的哈希。
/// 目录名是安全的文件名，不同路径（即使化简后同名）也不会落到同一个目录。
fn path_key(path: &Path) -> String {
    let name: String = path
        .to_string_lossy()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(64)
        .collect();
    let mut hasher = DefaultHasher::new();
    path.hash(&mut hasher);
    format!("{name}-{:08x}", hasher.finish() as u32)
}

fn doc_dir(dir: &Path, doc_path: &Path) -> PathBuf {
    dir.join(path_key(doc_path))
}

fn content_digest(content: &str) -> String {
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn unix_millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as u64)
        .unwrap_or(0)
}

/// 条目的名字只能由这些字符组成：它会拼进文件路径，不能带分隔符或 `..`。
fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 96
        && id
            .bytes()
            .all(|b| b.is_ascii_digit() || b.is_ascii_lowercase() || b == b'-')
}

/// 从快照文件名里的时间戳还原留底时刻。
fn parse_stamp(file: &Path) -> Option<SystemTime> {
    let stem = file.file_stem()?.to_str()?;
    let (millis, _) = stem.split_once('-')?;
    Some(UNIX_EPOCH + Duration::from_millis(millis.parse().ok()?))
}

fn parse_entry(file: &Path) -> Option<HistoryEntry> {
    if file.extension()?.to_str()? != "md" {
        return None;
    }
    let id = file.file_stem()?.to_str()?;
    if !is_valid_id(id) {
        return None;
    }
    let mut parts = id.splitn(4, '-');
    let (millis, _seq, tag, digest) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let saved_at = UNIX_EPOCH + Duration::from_millis(millis.parse().ok()?);
    let bytes = std::fs::metadata(file)
        .map(|meta| meta.len() as usize)
        .unwrap_or(0);
    Some(HistoryEntry {
        id: id.to_string(),
        saved_at,
        source: SnapshotSource::from_tag(tag)?,
        bytes,
        preview: read_preview(file),
        when: local_time_label(saved_at),
        digest: digest.to_string(),
    })
}

/// 快照开头的几百个字节（落到字符边界上），给列表当预览。
fn read_preview(file: &Path) -> String {
    let Ok(bytes) = std::fs::read(file) else {
        return String::new();
    };
    let mut end = bytes.len().min(PREVIEW_BYTES);
    while end > 0 && std::str::from_utf8(&bytes[..end]).is_err() {
        end -= 1;
    }
    String::from_utf8_lossy(&bytes[..end]).into_owned()
}

struct LocalTime {
    year: i32,
    month: i32,
    day: i32,
    hour: i32,
    minute: i32,
}

/// 本地时间的「年-月-日 时:分」。std 没有本地时区的换算，借助 libc 的 localtime。
fn local_time_label(at: SystemTime) -> String {
    let secs = at
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_secs() as i64)
        .unwrap_or(0);
    let Some(t) = local_datetime(secs) else {
        return String::new();
    };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute
    )
}

/// 把 Unix 时间戳换成当地日期时间；系统调用失败时返回 `None`。
#[cfg(unix)]
fn local_datetime(secs: i64) -> Option<LocalTime> {
    // SAFETY: localtime_r 只往调用方给出的 tm 里写；传空指针才返回空指针。
    unsafe {
        let stamp: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&stamp, &mut tm).is_null() {
            return None;
        }
        Some(LocalTime {
            year: tm.tm_year as i32 + 1900,
            month: tm.tm_mon as i32 + 1,
            day: tm.tm_mday as i32,
            hour: tm.tm_hour as i32,
            minute: tm.tm_min as i32,
        })
    }
}

/// 把 Unix 时间戳换成当地日期时间；系统调用失败时返回 `None`。
#[cfg(windows)]
fn local_datetime(secs: i64) -> Option<LocalTime> {
    // SAFETY: localtime_s 只往调用方给出的 tm 里写，失败时返回非零。
    unsafe {
        let stamp: libc::time_t = secs as libc::time_t;
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_s(&mut tm, &stamp) != 0 {
            return None;
        }
        Some(LocalTime {
            year: tm.tm_year as i32 + 1900,
            month: tm.tm_mon as i32 + 1,
            day: tm.tm_mday as i32,
            hour: tm.tm_hour as i32,
            minute: tm.tm_min as i32,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nextmd-history-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn at(secs: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(secs)
    }

    const DOC: &str = "/notes/日记.md";

    #[test]
    fn record_keeps_new_content_and_skips_duplicates() {
        let dir = temp_dir("record");
        assert!(record_in(
            &dir,
            Path::new(DOC),
            "第一版\n",
            SnapshotSource::Save,
            at(1_000)
        ));
        // 内容没变：不重复存
        assert!(!record_in(
            &dir,
            Path::new(DOC),
            "第一版\n",
            SnapshotSource::Save,
            at(2_000)
        ));
        assert!(record_in(
            &dir,
            Path::new(DOC),
            "第二版\n",
            SnapshotSource::Autosave,
            at(3_000)
        ));

        let entries = list_in(&dir, Path::new(DOC));
        assert_eq!(entries.len(), 2);
        // 最新在前；字段齐全
        assert_eq!(entries[0].source, SnapshotSource::Autosave);
        assert_eq!(entries[0].bytes, "第二版\n".len());
        assert_eq!(entries[0].preview, "第二版\n");
        assert_eq!(entries[0].saved_at, at(3_000));
        assert_eq!(entries[1].source, SnapshotSource::Save);
        assert_ne!(entries[0].digest, entries[1].digest);
        assert_eq!(entries[0].when.chars().nth(4), Some('-'));
        assert_eq!(entries[0].when.chars().nth(13), Some(':'));
        assert_eq!(
            read_in(&dir, Path::new(DOC), &entries[1].id).as_deref(),
            Some("第一版\n")
        );
    }

    #[test]
    fn autosave_snapshots_are_spaced_out() {
        let dir = temp_dir("spacing");
        assert!(record_in(
            &dir,
            Path::new(DOC),
            "一",
            SnapshotSource::Autosave,
            at(0)
        ));
        // 才过了 10 秒：即使内容变了也不存
        assert!(!record_in(
            &dir,
            Path::new(DOC),
            "二",
            SnapshotSource::Autosave,
            at(10)
        ));
        // 手动保存不受间隔限制
        assert!(record_in(
            &dir,
            Path::new(DOC),
            "二",
            SnapshotSource::Save,
            at(20)
        ));
        // 满一分钟：存
        assert!(record_in(
            &dir,
            Path::new(DOC),
            "三",
            SnapshotSource::Autosave,
            at(61)
        ));
        assert_eq!(list_in(&dir, Path::new(DOC)).len(), 3);
    }

    #[test]
    fn each_document_keeps_at_most_the_limit() {
        let dir = temp_dir("limit");
        let doc = Path::new(DOC);
        for n in 0..(KEEP_PER_DOC + 12) {
            assert!(record_in(
                &dir,
                doc,
                &format!("第 {n} 版"),
                SnapshotSource::Save,
                at(n as u64 + 1)
            ));
        }
        let entries = list_in(&dir, doc);
        assert_eq!(entries.len(), KEEP_PER_DOC);
        // 最旧的几份被淘汰，最新的还在
        assert_eq!(
            read_in(&dir, doc, &entries[0].id).as_deref(),
            Some(format!("第 {} 版", KEEP_PER_DOC + 11).as_str())
        );
        assert_eq!(
            read_in(&dir, doc, &entries[KEEP_PER_DOC - 1].id).as_deref(),
            Some("第 12 版")
        );
        assert_eq!(
            std::fs::read_dir(doc_dir(&dir, doc)).unwrap().count(),
            KEEP_PER_DOC
        );
    }

    #[test]
    fn prune_drops_snapshots_older_than_the_retention() {
        let dir = temp_dir("prune");
        let doc = Path::new(DOC);
        let day = 24 * 60 * 60;
        assert!(record_in(&dir, doc, "旧的", SnapshotSource::Save, at(0)));
        assert!(record_in(
            &dir,
            doc,
            "新的",
            SnapshotSource::Save,
            at(40 * day)
        ));
        assert_eq!(prune_in(&dir, at(40 * day)), 1);
        let entries = list_in(&dir, doc);
        assert_eq!(entries.len(), 1);
        assert_eq!(read_in(&dir, doc, &entries[0].id).as_deref(), Some("新的"));
        // 目录还不存在：无事可做
        assert_eq!(prune_in(&dir.join("不存在"), at(0)), 0);
    }

    #[test]
    fn documents_are_grouped_and_ids_cannot_escape_their_folder() {
        let dir = temp_dir("groups");
        let diary = Path::new("/notes/日记.md");
        let other = Path::new("/notes_日记.md");
        assert!(record_in(&dir, diary, "甲", SnapshotSource::Save, at(1)));
        assert!(record_in(&dir, other, "乙", SnapshotSource::Replace, at(2)));
        // 路径化简后同名，靠哈希后缀分开
        assert_ne!(doc_dir(&dir, diary), doc_dir(&dir, other));
        assert_eq!(
            read_in(&dir, diary, &list_in(&dir, diary)[0].id).as_deref(),
            Some("甲")
        );
        assert_eq!(
            read_in(&dir, other, &list_in(&dir, other)[0].id).as_deref(),
            Some("乙")
        );

        let id = list_in(&dir, diary)[0].id.clone();
        assert!(delete_in(&dir, diary, &id));
        assert!(list_in(&dir, diary).is_empty());
        assert_eq!(list_in(&dir, other).len(), 1, "删一份不应波及别的文档");

        // 带分隔符或 `..` 的名字一律拒绝
        assert!(read_in(&dir, diary, "../../etc/passwd").is_none());
        assert!(!delete_in(&dir, diary, "../../etc/passwd"));
        assert!(read_in(&dir, diary, &format!("{id}/x")).is_none());

        assert_eq!(clear_in(&dir, other), 1);
        assert!(list_in(&dir, other).is_empty());
    }

    #[test]
    fn previews_stop_on_a_character_boundary() {
        let dir = temp_dir("preview");
        let doc = Path::new(DOC);
        // 600 字节落在「汉」的中间：预览不能切出半个字
        let content = format!("a{}", "汉".repeat(PREVIEW_BYTES));
        assert!(record_in(&dir, doc, &content, SnapshotSource::Save, at(1)));
        let preview = &list_in(&dir, doc)[0].preview;
        assert_eq!(preview.len(), 1 + 3 * 199);
        assert_eq!(preview.chars().last(), Some('汉'));
        assert_eq!(
            read_in(&dir, doc, &list_in(&dir, doc)[0].id).as_deref(),
            Some(content.as_str())
        );
    }

    #[test]
    fn failed_writes_are_reported_not_stored() {
        // 用一个普通文件当根目录：建不出子目录，留底失败
        let blocker = temp_dir("blocked").join("blocker");
        std::fs::write(&blocker, b"").unwrap();
        assert!(!record_in(
            &blocker,
            Path::new(DOC),
            "内容",
            SnapshotSource::Save,
            at(1)
        ));
        assert!(list_in(&blocker, Path::new(DOC)).is_empty());
    }
}

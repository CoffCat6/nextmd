//! 工作区全文索引（会话内有效，纯内存）。
//!
//! 动机：`Ctrl+Shift+F` 工作区搜索与反链面板此前**每次触发都全量 `read_to_string`**
//! 工作区里的每个文件——搜一个词就把整个笔记库读一遍。本模块缓存
//! `(路径 → 文本 + 标签 + mtime)`，命中即不再读盘。
//!
//! 设计取舍（与第三批决策一致）：
//! * **不做磁盘持久化**：只在本会话有效；冷启动首次搜索仍是全量读，
//!   但不引入缓存格式版本、脏写、路径失效这些长期负担。
//! * **失效靠 (mtime, size)**：比内容哈希便宜，且对「编辑器保存 / 外部工具改写」
//!   都成立（两者都会改变 mtime）。
//! * **容量上限 + 超限整体清空**：比 LRU 简单得多，最坏情况退化为「重新读」。
//! * 本模块不依赖 GPUI，可在 `nmd-ui` 的单元测试里直接构造。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 索引默认容量上限（字节）。超过则整体清空，退化为重新读盘。
///
/// 取 64 MiB：足以覆盖「几百篇普通笔记」的常见工作区，又不至于把
/// 编辑器的常驻内存翻倍（README 的内存目标是编辑 1MB 文档 < 150MB）。
pub const DEFAULT_CAPACITY_BYTES: usize = 64 * 1024 * 1024;

/// 单个文件的索引条目。
#[derive(Debug, Clone)]
pub struct IndexedFile {
    /// 读盘时的修改时间（`None` 表示文件系统不提供 / 读取失败）。
    pub mtime: Option<SystemTime>,
    /// 读盘时的字节长度（与 mtime 一起做失效判定）。
    pub size: u64,
    /// 规范化后的换行（LF）全文。
    pub text: String,
    /// 行内标签（源码字节偏移 + 名称），由 `nmd_core::parser::scan_tags` 产出。
    pub tags: Vec<(usize, String)>,
}

impl IndexedFile {
    /// 标签名归一化后的去重列表（升序），用于标签面板聚合。
    pub fn normalized_tags(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .tags
            .iter()
            .map(|(_, name)| nmd_core::tags::normalize_tag(name))
            .collect();
        out.sort();
        out.dedup();
        out
    }
}

/// 工作区全文索引。
#[derive(Debug)]
pub struct WorkspaceIndex {
    files: HashMap<PathBuf, IndexedFile>,
    /// 已缓存正文的总字节数（容量控制用）。
    bytes: usize,
    capacity_bytes: usize,
    /// 统计：本会话累计读盘次数（诊断/测试用）。
    reads: u64,
    /// 统计：缓存命中次数。
    hits: u64,
}

impl Default for WorkspaceIndex {
    fn default() -> Self {
        Self::with_capacity(DEFAULT_CAPACITY_BYTES)
    }
}

impl WorkspaceIndex {
    pub fn with_capacity(capacity_bytes: usize) -> Self {
        Self {
            files: HashMap::new(),
            bytes: 0,
            capacity_bytes,
            reads: 0,
            hits: 0,
        }
    }

    pub fn capacity_bytes(&self) -> usize {
        self.capacity_bytes
    }

    pub fn cached_bytes(&self) -> usize {
        self.bytes
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    pub fn read_count(&self) -> u64 {
        self.reads
    }

    pub fn hit_count(&self) -> u64 {
        self.hits
    }

    /// 取文件索引：命中缓存直接返回，否则读盘并写入缓存。
    ///
    /// 文件不存在 / 读失败 / 非 UTF-8 时返回 `None`，并**清除**该路径的旧缓存
    /// （避免把已删除文件的内容一直留着）。
    pub fn get_or_load(&mut self, path: &Path) -> Option<&IndexedFile> {
        let Ok(meta) = std::fs::metadata(path) else {
            // 文件已消失 / 不可访问：清掉旧缓存再返回
            self.remove(path);
            return None;
        };
        let mtime = meta.modified().ok();
        let size = meta.len();

        let fresh = self
            .files
            .get(path)
            .is_some_and(|entry| entry.mtime == mtime && entry.size == size);
        if fresh {
            self.hits += 1;
            return self.files.get(path);
        }

        let raw = match std::fs::read_to_string(path) {
            Ok(s) => s,
            Err(_) => {
                self.remove(path);
                return None;
            }
        };
        self.reads += 1;
        let text = nmd_core::normalize_to_lf(&raw);
        let tags = nmd_core::parser::scan_tags(&text);
        let entry = IndexedFile {
            mtime,
            size,
            text,
            tags,
        };

        // 先按旧条目大小扣减，再插入新条目
        if let Some(old) = self.files.remove(path) {
            self.bytes = self.bytes.saturating_sub(old.text.len());
        }
        self.bytes = self.bytes.saturating_add(entry.text.len());
        self.files.insert(path.to_path_buf(), entry);
        if self.bytes > self.capacity_bytes {
            // 超限：整体清空（保留当前这条，避免「搜一个词读两遍」）
            let keep = self.files.remove(path);
            self.files.clear();
            self.bytes = 0;
            if let Some(entry) = keep {
                self.bytes = entry.text.len();
                self.files.insert(path.to_path_buf(), entry);
            }
        }
        self.files.get(path)
    }

    /// 只读取缓存，不触发读盘（渲染帧内使用）。
    pub fn peek(&self, path: &Path) -> Option<&IndexedFile> {
        self.files.get(path)
    }

    /// 移除单个路径的缓存（文件关闭 / 删除 / 外部修改时调用）。
    pub fn remove(&mut self, path: &Path) {
        if let Some(old) = self.files.remove(path) {
            self.bytes = self.bytes.saturating_sub(old.text.len());
        }
    }

    /// 让指定路径失效但保留条目（下次 `get_or_load` 会重读）。
    pub fn invalidate(&mut self, path: &Path) {
        self.remove(path);
    }

    /// 保留仍属于工作区且仍存在的文件；其余缓存清除。
    ///
    /// `keep` 是当前工作区文件列表（`scan_markdown_files` 的结果）。
    pub fn retain_paths(&mut self, keep: &[PathBuf]) {
        let keep_set: std::collections::HashSet<&Path> =
            keep.iter().map(std::path::PathBuf::as_path).collect();
        let stale: Vec<PathBuf> = self
            .files
            .keys()
            .filter(|p| !keep_set.contains(p.as_path()))
            .cloned()
            .collect();
        for p in stale {
            self.remove(&p);
        }
    }

    /// 清空全部缓存。
    pub fn clear(&mut self) {
        self.files.clear();
        self.bytes = 0;
    }

    /// 聚合标签：`归一化标签 → [(文件路径, 出现次数)]`，按总次数降序、名字升序。
    pub fn tag_index(&self) -> Vec<(String, Vec<(PathBuf, usize)>)> {
        let mut map: HashMap<String, HashMap<PathBuf, usize>> = HashMap::new();
        for (path, entry) in &self.files {
            for (_, name) in &entry.tags {
                let key = nmd_core::tags::normalize_tag(name);
                *map.entry(key).or_default().entry(path.clone()).or_insert(0) += 1;
            }
        }
        let mut out: Vec<(String, Vec<(PathBuf, usize)>)> = map
            .into_iter()
            .map(|(tag, files)| {
                let mut files: Vec<(PathBuf, usize)> = files.into_iter().collect();
                files.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                (tag, files)
            })
            .collect();
        out.sort_by(|a, b| {
            let total_a: usize = a.1.iter().map(|(_, n)| n).sum();
            let total_b: usize = b.1.iter().map(|(_, n)| n).sum();
            total_b.cmp(&total_a).then_with(|| a.0.cmp(&b.0))
        });
        out
    }

    /// 某文件在索引中的标签命中（源码偏移 + 名称），供「跳转到标签」定位。
    pub fn tag_hits(&self, path: &Path) -> &[(usize, String)] {
        self.files
            .get(path)
            .map_or(&[], |entry| entry.tags.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nmd-index-test-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_file(path: &Path, contents: &str) {
        let mut f = std::fs::File::create(path).unwrap();
        f.write_all(contents.as_bytes()).unwrap();
        f.sync_all().unwrap();
    }

    #[test]
    fn second_read_hits_cache() {
        let dir = temp_dir("hit");
        let p = dir.join("a.md");
        write_file(&p, "# 标题\n\n正文 #rust\n");
        let mut idx = WorkspaceIndex::default();
        let first = idx.get_or_load(&p).unwrap().text.clone();
        assert_eq!(idx.read_count(), 1);
        let second = idx.get_or_load(&p).unwrap().text.clone();
        assert_eq!(first, second);
        assert_eq!(idx.read_count(), 1, "未变更时应命中缓存，不再读盘");
        assert_eq!(idx.hit_count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn mtime_or_size_change_invalidates() {
        let dir = temp_dir("invalidate");
        let p = dir.join("b.md");
        write_file(&p, "第一版\n");
        let mut idx = WorkspaceIndex::default();
        assert_eq!(idx.get_or_load(&p).unwrap().text, "第一版\n");
        // 改写并确保 size 变化（即便 mtime 精度不足也能失效）
        write_file(&p, "第二版更长一些\n");
        assert_eq!(idx.get_or_load(&p).unwrap().text, "第二版更长一些\n");
        assert_eq!(idx.read_count(), 2, "内容变化后必须重读");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_is_not_cached() {
        let dir = temp_dir("missing");
        let p = dir.join("nope.md");
        let mut idx = WorkspaceIndex::default();
        assert!(idx.get_or_load(&p).is_none());
        assert!(idx.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn deleted_file_drops_cached_entry() {
        let dir = temp_dir("deleted");
        let p = dir.join("c.md");
        write_file(&p, "内容\n");
        let mut idx = WorkspaceIndex::default();
        assert!(idx.get_or_load(&p).is_some());
        std::fs::remove_file(&p).unwrap();
        assert!(idx.get_or_load(&p).is_none());
        assert!(idx.is_empty(), "文件消失后不得残留缓存");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capacity_overflow_clears_cache() {
        let dir = temp_dir("capacity");
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        write_file(&a, &"x".repeat(80));
        write_file(&b, &"y".repeat(80));
        let mut idx = WorkspaceIndex::with_capacity(100);
        idx.get_or_load(&a).unwrap();
        assert_eq!(idx.len(), 1);
        // 第二条超出容量：整体清空，只保留刚读的这一条
        idx.get_or_load(&b).unwrap();
        assert_eq!(idx.len(), 1, "超限后只保留当前文件");
        assert!(idx.cached_bytes() <= idx.capacity_bytes());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retain_paths_prunes_removed_workspace_files() {
        let dir = temp_dir("retain");
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        write_file(&a, "#a\n");
        write_file(&b, "#b\n");
        let mut idx = WorkspaceIndex::default();
        idx.get_or_load(&a).unwrap();
        idx.get_or_load(&b).unwrap();
        idx.retain_paths(std::slice::from_ref(&a));
        assert!(idx.peek(&a).is_some());
        assert!(idx.peek(&b).is_none(), "不在工作区列表里的条目应被清除");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tag_index_aggregates_and_sorts() {
        let dir = temp_dir("tags");
        let a = dir.join("a.md");
        let b = dir.join("b.md");
        write_file(&a, "#rust #笔记 #rust\n");
        write_file(&b, "#笔记\n");
        let mut idx = WorkspaceIndex::default();
        idx.get_or_load(&a).unwrap();
        idx.get_or_load(&b).unwrap();
        let tags = idx.tag_index();
        assert_eq!(tags[0].0, "rust", "出现次数最多的排最前");
        assert_eq!(tags[0].1.len(), 1);
        assert_eq!(tags[0].1[0].1, 2, "a.md 里出现两次");
        let note = tags.iter().find(|(t, _)| t == "笔记").unwrap();
        assert_eq!(note.1.len(), 2, "两篇文件都含 #笔记");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn crlf_is_normalized_on_read() {
        let dir = temp_dir("crlf");
        let p = dir.join("crlf.md");
        write_file(&p, "# 标题\r\n\r\n正文\r\n");
        let mut idx = WorkspaceIndex::default();
        let text = idx.get_or_load(&p).unwrap().text.clone();
        assert!(!text.contains('\r'), "索引内统一 LF");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

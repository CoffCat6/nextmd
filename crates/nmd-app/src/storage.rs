//! 文件持久化（计划书 4.1/4.3：自动保存与崩溃恢复属 app 层）。
//!
//! * **原子写盘**：写同目录临时文件 → fsync → rename 覆盖，任何一步
//!   失败都不会破坏原文档
//! * **崩溃恢复快照**：单槽 `recovery.md`（首行 = 原文档路径，可为空），
//!   只在「存在未落盘的改动」时写——未命名文档的自动保存、关闭脏标签前抢救；
//!   对应文档落盘后清除，启动时若存在则比对恢复
//! * **最近文件**：每行一个路径，新在前，去重后截断到 10 条
//!
//! 公开函数作用于用户缓存目录（`$XDG_CACHE_HOME/nextmd`）；`*_in`
//! 变体接受显式目录供测试使用。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static TMP_WRITE_SEQ: AtomicU64 = AtomicU64::new(0);

use serde::{Deserialize, Serialize};

/// 自动保存的恢复快照文件名。
const RECOVERY_FILE: &str = "recovery.md";
/// 最近文件列表文件名。
const RECENTS_FILE: &str = "recent.md";
/// 工作区与窗口会话持久化文件名。
const SESSION_FILE: &str = "session.json";
/// 最近文件条目上限。
const RECENTS_CAP: usize = 10;

// ---------------------------------------------------------------------------
// 原子写盘
// ---------------------------------------------------------------------------

/// 原子写盘：临时文件 → fsync → rename 覆盖，任何一步失败都不会破坏原文件。
/// 四处持久化（文档/快照/会话/最近文件）与 settings 均走本入口。
pub fn save_atomic(path: &Path, content: &str) -> std::io::Result<()> {
    atomic_write_bytes(path, content.as_bytes())
}

/// 原子写字节（跨平台适配 D4 收敛点）。
/// Windows 上 rename 可能因杀毒/索引器占用目标句柄而短暂失败，
/// 按方案做退避重试（50/200/800ms ×3）；Unix 保持直接 rename。
pub(crate) fn atomic_write_bytes(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "nextmd".into());
    let seq = TMP_WRITE_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = parent.join(format!(".{stem}.{}.{seq}.nextmd-tmp", std::process::id()));
    let write_res = (|| -> std::io::Result<()> {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    if let Err(err) = rename_over(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(err);
    }
    Ok(())
}

/// rename 覆盖目标；Windows 分支带共享冲突退避重试（方案 §3.1 D4）。
fn rename_over(from: &Path, to: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        let mut last_err = None;
        for delay_ms in [50u64, 200, 800] {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| std::io::Error::other("rename 失败")))
    }
    #[cfg(not(target_os = "windows"))]
    {
        fs::rename(from, to)
    }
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

/// 用户缓存目录（委托 nmd-platform 的平台约定，Linux 为 `$XDG_CACHE_HOME/nextmd`）。
pub fn cache_dir() -> PathBuf {
    nmd_platform::cache_dir()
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

/// 仅当快照属于 `doc_path` 时清除它。
///
/// `recovery.md` 是**单槽**（只存最近一次自动保存的文档）。切到另一个标签后，
/// 槽里可能换成别的文档的未保存内容；此时「当前文档已落盘」不能成为删除理由，
/// 否则会连带丢掉另一个标签的崩溃保护。
pub fn clear_recovery_if_doc(doc_path: &Path) {
    clear_recovery_if_doc_in(&cache_dir(), doc_path);
}

fn clear_recovery_if_doc_in(dir: &Path, doc_path: &Path) {
    let Some(recovery) = load_recovery_in(dir) else {
        return;
    };
    if recovery.doc_path.as_deref() == Some(doc_path) {
        clear_recovery_in(dir);
    }
}

fn write_recovery_in(dir: &Path, doc_path: Option<&Path>, content: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let meta = doc_path
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    atomic_write_bytes(
        &dir.join(RECOVERY_FILE),
        format!("{meta}\n{content}").as_bytes(),
    )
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

/// 读取最近文件列表（新在前）。
pub fn load_recents() -> Vec<PathBuf> {
    load_recents_in(&cache_dir())
}

/// 清空最近文件持久化记录。
pub fn clear_recents() {
    clear_recents_in(&cache_dir());
}

fn clear_recents_in(dir: &Path) {
    let _ = fs::remove_file(dir.join(RECENTS_FILE));
}

// ---------------------------------------------------------------------------
// 搜索历史（查找替换 ↑/↓ 循环，跨会话保留）
// ---------------------------------------------------------------------------

/// 搜索历史文件名（JSON 数组，新在后）。
const SEARCH_HISTORY_FILE: &str = "search_history.json";
/// 搜索历史条目上限。
const SEARCH_HISTORY_CAP: usize = 50;

/// 追加一条查询到搜索历史（去重置顶、截断到上限）。
pub fn push_search_history(query: &str) -> std::io::Result<()> {
    push_search_history_in(&cache_dir(), query)
}

/// 读取搜索历史（旧在前，供 ↑ 循环从最新往回翻）。
pub fn load_search_history() -> Vec<String> {
    load_search_history_in(&cache_dir())
}

fn push_search_history_in(dir: &Path, query: &str) -> std::io::Result<()> {
    let mut history = load_search_history_in(dir);
    history.retain(|q| q != query);
    history.push(query.to_string());
    if history.len() > SEARCH_HISTORY_CAP {
        let drop = history.len() - SEARCH_HISTORY_CAP;
        history.drain(0..drop);
    }
    let json = serde_json::to_string(&history).map_err(|e| std::io::Error::other(e.to_string()))?;
    atomic_write_bytes(&dir.join(SEARCH_HISTORY_FILE), json.as_bytes())
}

fn load_search_history_in(dir: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(dir.join(SEARCH_HISTORY_FILE)) else {
        return Vec::new();
    };
    serde_json::from_str(&text).unwrap_or_default()
}

// ---------------------------------------------------------------------------
// 会话恢复与状态记忆（多标签 + 工作区 + 面板 + 窗口几何）
// ---------------------------------------------------------------------------

/// 会话中单个已打开标签的持久化信息。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct SessionTab {
    pub path: Option<PathBuf>,
    pub cursor: usize,
    pub scroll_y: f32,
    /// 仅当存在未落盘修改或未命名非空内容时保存草稿正文。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub draft: Option<String>,
}

/// 工作区、标签与窗口界面会话快照（原子写入 `$XDG_CACHE_HOME/nextmd/session.json`）。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionState {
    pub tabs: Vec<SessionTab>,
    pub active_tab: usize,
    pub workspace_dir: Option<PathBuf>,
    pub sidebar_open: bool,
    pub sidebar_tab: String,
    pub preview_mode: bool,
    #[serde(default)]
    pub source_mode: bool,
    pub expanded_folders: Vec<PathBuf>,
    #[serde(default)]
    pub collapsed_headings: Vec<usize>,
    pub window_width: f32,
    pub window_height: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_x: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_y: Option<f32>,
}

impl Default for SessionState {
    fn default() -> Self {
        Self {
            tabs: Vec::new(),
            active_tab: 0,
            workspace_dir: None,
            sidebar_open: false,
            sidebar_tab: "files".to_string(),
            preview_mode: false,
            source_mode: false,
            expanded_folders: Vec::new(),
            collapsed_headings: Vec::new(),
            window_width: 960.0,
            window_height: 600.0,
            window_x: None,
            window_y: None,
        }
    }
}

impl SessionState {
    /// 校并返回合法的窗口宽高与可选左上角坐标（防异常分辨率导致窗外不可见）。
    pub fn sanitized_window_geometry(&self) -> (f32, f32, Option<(f32, f32)>) {
        let w = if self.window_width.is_finite() {
            self.window_width.clamp(600.0, 3840.0)
        } else {
            960.0
        };
        let h = if self.window_height.is_finite() {
            self.window_height.clamp(400.0, 2400.0)
        } else {
            600.0
        };
        let origin = match (self.window_x, self.window_y) {
            (Some(x), Some(y))
                if x.is_finite()
                    && y.is_finite()
                    && (-100.0..=7680.0).contains(&x)
                    && (-100.0..=4320.0).contains(&y) =>
            {
                Some((x, y))
            }
            _ => None,
        };
        (w, h, origin)
    }
}

/// 原子保存当前会话到缓存目录。
pub fn save_session(session: &SessionState) -> std::io::Result<()> {
    save_session_in(&cache_dir(), session)
}

/// 读取上次会话快照；缺失或损坏返回 None。
pub fn load_session() -> Option<SessionState> {
    load_session_in(&cache_dir())
}

fn save_session_in(dir: &Path, session: &SessionState) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(session)?;
    atomic_write_bytes(&dir.join(SESSION_FILE), json.as_bytes())
}

fn load_session_in(dir: &Path) -> Option<SessionState> {
    let text = fs::read_to_string(dir.join(SESSION_FILE)).ok()?;
    serde_json::from_str(&text).ok()
}

fn push_recent_in(dir: &Path, path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut recents = load_recents_in(dir);
    let key = nmd_platform::normalize_path_key(path);
    // 大小写不敏感文件系统（Windows/macOS）上同文件不同写法视为同一路径
    recents.retain(|p| nmd_platform::normalize_path_key(p) != key);
    recents.insert(0, path.to_path_buf());
    recents.truncate(RECENTS_CAP);
    let mut payload = String::new();
    for p in &recents {
        payload.push_str(&p.to_string_lossy());
        payload.push('\n');
    }
    atomic_write_bytes(&dir.join(RECENTS_FILE), payload.as_bytes())
}

fn load_recents_in(dir: &Path) -> Vec<PathBuf> {
    fs::read_to_string(dir.join(RECENTS_FILE))
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .collect()
}

// ---------------------------------------------------------------------------
// 临时粘贴图片迁移（首次保存未命名文档时搬迁至 <doc_dir>/assets/）
// ---------------------------------------------------------------------------

/// 将正文里引用自临时目录（`temp_dir()/nextmd-assets/...`）的图片文件迁移到
/// 目标文档同级的 `assets/` 目录，并把正文中的引用重写为相对路径 `assets/<filename>`。
pub fn migrate_temp_assets(doc_path: &Path, content: &str) -> AssetMigration {
    migrate_temp_assets_with_temp_root(&std::env::temp_dir(), doc_path, content)
}

/// 保存时迁移临时图片的结果。
pub struct AssetMigration {
    /// 迁移后的正文。
    pub text: String,
    /// 正文被改写的位置与规则：编辑器据此同步撤销栈与光标
    /// （`nmd_engine::History::remap`），保存一次不必丢掉整条撤销历史。
    pub rewrites: nmd_engine::Rewrites,
}

fn migrate_temp_assets_with_temp_root(
    temp_root: &Path,
    doc_path: &Path,
    content: &str,
) -> AssetMigration {
    let untouched = |text: &str| AssetMigration {
        text: text.to_string(),
        rewrites: nmd_engine::Rewrites::default(),
    };
    let temp_assets_dir = temp_root.join("nextmd-assets");
    let Some(doc_dir) = doc_path.parent() else {
        return untouched(content);
    };
    // Windows 路径分隔符两种写法都可能出现在正文链接里（Path::display
    // 产生 `\`，而 Markdown 惯用 `/`），两种前缀都要匹配（跨平台 Batch 4）
    let temp_str = temp_assets_dir
        .to_string_lossy()
        .trim_end_matches(['/', '\\'])
        .to_string();
    let prefixes = [format!("{temp_str}/"), format!("{temp_str}\\")];
    if !prefixes.iter().any(|p| content.contains(p.as_str())) {
        return untouched(content);
    }

    let target_assets_dir = doc_dir.join("assets");
    let mut out = String::with_capacity(content.len());
    let mut cursor = 0usize;
    // 本次已经迁走的临时文件（文件名 → 目标文件名）：同一张图片在正文里出现多次时，
    // 文件只会被移走一次，后面几处要指向同一个目标
    let mut moved: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut splices = Vec::new();
    let mut pairs: Vec<(String, String)> = Vec::new();

    loop {
        // 取最早出现的前缀匹配（两种分隔符混用时按位置取先者）
        let mut best: Option<(usize, &String)> = None;
        for p in &prefixes {
            if let Some(rel) = content[cursor..].find(p.as_str()) {
                let at = cursor + rel;
                if best.is_none_or(|(known_at, _)| at < known_at) {
                    best = Some((at, p));
                }
            }
        }
        let Some((match_start, prefix)) = best else {
            break;
        };
        out.push_str(&content[cursor..match_start]);
        let after_prefix = match_start + prefix.len();
        let name_end_rel = content[after_prefix..]
            .find(|c: char| {
                matches!(c, ')' | '"' | '\'' | '<' | '>' | '\n' | '\r') || c.is_whitespace()
            })
            .unwrap_or(content.len() - after_prefix);
        let filename = &content[after_prefix..after_prefix + name_end_rel];
        let full_match = &content[match_start..after_prefix + name_end_rel];

        if filename.is_empty() || filename.contains('/') || filename.contains('\\') {
            out.push_str(full_match);
            cursor = after_prefix + name_end_rel;
            continue;
        }

        let dest_name = if let Some(dest_name) = moved.get(filename) {
            dest_name.clone()
        } else {
            let src = temp_assets_dir.join(filename);
            if !src.is_file() {
                out.push_str(full_match);
                cursor = after_prefix + name_end_rel;
                continue;
            }

            if fs::create_dir_all(&target_assets_dir).is_err() {
                out.push_str(full_match);
                cursor = after_prefix + name_end_rel;
                continue;
            }

            let dest_name = pick_unique_asset_name(&target_assets_dir, filename);
            let dest = target_assets_dir.join(&dest_name);
            let moved_ok = fs::rename(&src, &dest).is_ok()
                || (fs::copy(&src, &dest).is_ok() && {
                    let _ = fs::remove_file(&src);
                    true
                });
            if !moved_ok {
                out.push_str(full_match);
                cursor = after_prefix + name_end_rel;
                continue;
            }
            moved.insert(filename.to_string(), dest_name.clone());
            dest_name
        };
        let replacement = format!("assets/{dest_name}");
        out.push_str(&replacement);
        splices.push((match_start, full_match.len(), replacement.len()));
        if !pairs.iter().any(|(old, _)| old == full_match) {
            pairs.push((full_match.to_string(), replacement));
        }
        cursor = after_prefix + name_end_rel;
    }

    out.push_str(&content[cursor..]);
    AssetMigration {
        text: out,
        rewrites: nmd_engine::Rewrites {
            splices,
            pairs,
            // 与上面截取文件名的规则一致：这些字符（或空白、文本结束）标志路径到此为止
            stops: vec![')', '"', '\'', '<', '>'],
        },
    }
}

fn pick_unique_asset_name(dir: &Path, filename: &str) -> String {
    if !dir.join(filename).exists() {
        return filename.to_string();
    }
    let path = Path::new(filename);
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "asset".to_string());
    let ext = path
        .extension()
        .map(|e| format!(".{}", e.to_string_lossy()))
        .unwrap_or_default();
    let mut n = 1usize;
    loop {
        let candidate = format!("{stem}-{n}{ext}");
        if !dir.join(&candidate).exists() {
            return candidate;
        }
        n += 1;
    }
}

/// 将用户选择的本地图片导入当前文档资产目录，返回 `(alt 文本, Markdown 图片 URL)`：
/// - 若图片已位于当前文档目录内，直接返回相对路径；
/// - 有路径文档复制到 `<doc_dir>/assets/` 并返回 `assets/<filename>`；
/// - 未命名文档先复制到 `<temp>/nextmd-assets/`，首次保存时由 `migrate_temp_assets` 自动迁移。
pub fn copy_image_into_assets(
    doc_path: Option<&Path>,
    src: &Path,
) -> std::io::Result<(String, String)> {
    copy_image_into_assets_with_temp_root(&std::env::temp_dir(), doc_path, src)
}

fn copy_image_into_assets_with_temp_root(
    temp_root: &Path,
    doc_path: Option<&Path>,
    src: &Path,
) -> std::io::Result<(String, String)> {
    let alt = src
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "图片".to_string());
    let filename = src
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "image.png".to_string());
    if let Some(doc) = doc_path
        && let Some(doc_dir) = doc.parent()
    {
        if let Ok(rel) = src.strip_prefix(doc_dir) {
            return Ok((alt, rel.to_string_lossy().replace('\\', "/")));
        }
        let target_dir = doc_dir.join("assets");
        fs::create_dir_all(&target_dir)?;
        let dest_name = pick_unique_asset_name(&target_dir, &filename);
        let dest = target_dir.join(&dest_name);
        fs::copy(src, &dest)?;
        return Ok((alt, format!("assets/{dest_name}")));
    }
    let temp_assets = temp_root.join("nextmd-assets");
    fs::create_dir_all(&temp_assets)?;
    let dest_name = pick_unique_asset_name(&temp_assets, &filename);
    let dest = temp_assets.join(&dest_name);
    fs::copy(src, &dest)?;
    Ok((alt, dest.to_string_lossy().into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nextmd-storage-test-{tag}-{}", std::process::id()));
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

    /// 单槽语义：只清除属于该文档的快照，别的文档的快照必须保留。
    ///
    /// 背景：`recovery.md` 是单一槽位，只存最近一次自动保存的文档。切标签后
    /// 槽里可能是另一个标签的未保存内容，此时「当前文档已落盘」不能成为删除
    /// 理由，否则会连带丢掉另一个标签的崩溃保护。
    #[test]
    fn clear_recovery_if_doc_only_removes_matching_snapshot() {
        let dir = std::env::temp_dir().join(format!("nmd-recovery-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let doc_a = Path::new("/tmp/甲.md");
        let doc_b = Path::new("/tmp/乙.md");

        // 快照属于甲：清甲应删掉
        write_recovery_in(&dir, Some(doc_a), "甲的内容").unwrap();
        clear_recovery_if_doc_in(&dir, doc_a);
        assert!(load_recovery_in(&dir).is_none(), "属于甲的快照应被清除");

        // 快照属于乙：清甲不该动它
        write_recovery_in(&dir, Some(doc_b), "乙的内容").unwrap();
        clear_recovery_if_doc_in(&dir, doc_a);
        assert!(
            load_recovery_in(&dir).is_some(),
            "快照属于乙，清甲时不能连带删除"
        );

        // 未命名草稿（doc_path 为 None）：同样不应被「清某个文档」误删
        write_recovery_in(&dir, None, "未命名草稿").unwrap();
        clear_recovery_if_doc_in(&dir, doc_a);
        assert!(load_recovery_in(&dir).is_some(), "未命名草稿不能被误删");

        let _ = fs::remove_dir_all(&dir);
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
        push_recent_in(&dir, Path::new("/tmp/文档3.md")).unwrap(); // 去重置顶
        let recents = load_recents_in(&dir);
        assert_eq!(recents.len(), 10);
        assert_eq!(recents[0], PathBuf::from("/tmp/文档3.md"));
        assert_eq!(recents[1], PathBuf::from("/tmp/文档11.md"));
        assert_eq!(recents.last().unwrap(), &PathBuf::from("/tmp/文档2.md"));
        clear_recents_in(&dir);
        assert!(load_recents_in(&dir).is_empty());
    }

    #[test]
    fn migrate_temp_assets_handles_backslash_separators() {
        // Windows 形态的反斜杠分隔链接也要能匹配迁移（跨平台 Batch 4），
        // 此用例在 Linux 上同样成立：前缀的 `\` 变体按字面匹配
        let root = temp_dir("migrate-bs");
        let temp_assets = root.join("nextmd-assets");
        fs::create_dir_all(&temp_assets).unwrap();
        fs::write(temp_assets.join("paste-9.png"), b"png").unwrap();

        let doc_dir = root.join("notes");
        fs::create_dir_all(&doc_dir).unwrap();
        let doc_path = doc_dir.join("note.md");
        let input = format!("# 标题\n\n![]({}\\paste-9.png)\n", temp_assets.display());

        let migrated = migrate_temp_assets_with_temp_root(&root, &doc_path, &input).text;
        assert_eq!(migrated, "# 标题\n\n![](assets/paste-9.png)\n");
        assert!(
            !temp_assets.join("paste-9.png").exists(),
            "临时图片应当已移走"
        );
    }

    #[test]
    fn migrate_temp_assets_moves_files_and_rewrites_links() {
        let root = temp_dir("migrate");
        let temp_assets = root.join("nextmd-assets");
        fs::create_dir_all(&temp_assets).unwrap();
        let src_img = temp_assets.join("paste-123.png");
        fs::write(&src_img, b"fake-png-bytes").unwrap();

        let doc_dir = root.join("notes");
        fs::create_dir_all(&doc_dir).unwrap();
        let doc_path = doc_dir.join("note.md");
        let input = format!("# 标题\n\n![]({})\n", src_img.display());

        let migrated = migrate_temp_assets_with_temp_root(&root, &doc_path, &input).text;
        assert_eq!(migrated, "# 标题\n\n![](assets/paste-123.png)\n");
        assert!(!src_img.exists(), "临时图片应当已移走");
        assert_eq!(
            fs::read(doc_dir.join("assets").join("paste-123.png")).unwrap(),
            b"fake-png-bytes"
        );
    }

    #[test]
    fn migration_notes_every_rewrite_for_the_undo_stack() {
        let root = temp_dir("migrate-rewrites");
        let temp_assets = root.join("nextmd-assets");
        fs::create_dir_all(&temp_assets).unwrap();
        fs::write(temp_assets.join("paste-1.png"), b"png").unwrap();
        fs::write(temp_assets.join("paste-2.png"), b"png").unwrap();

        let doc_dir = root.join("notes");
        fs::create_dir_all(&doc_dir).unwrap();
        let doc_path = doc_dir.join("note.md");
        // 同一张图出现三次（含反斜杠写法）；`paste-2.pngx` 是另一个文件名，不能被 `paste-2.png` 误中
        let dir = temp_assets.display().to_string();
        let fwd = format!("{dir}/paste-1.png");
        let back = format!("{dir}\\paste-1.png");
        let input = format!("![]({fwd})\n![]({back}) {fwd} ![]({dir}/paste-2.pngx)");
        let migration = migrate_temp_assets_with_temp_root(&root, &doc_path, &input);

        assert_eq!(
            migration.text,
            format!(
                "![](assets/paste-1.png)\n![](assets/paste-1.png) assets/paste-1.png \
                 ![]({dir}/paste-2.pngx)"
            )
        );
        // 改写前的正文按记录下来的规则重写一遍，应当正好得到迁移后的正文
        // （撤销栈同步依赖这一点）
        assert_eq!(migration.rewrites.apply_to(&input), migration.text);
        assert_eq!(migration.rewrites.splices.len(), 3);
        assert_eq!(migration.rewrites.pairs.len(), 2);
        // 光标换算：停在第一处临时路径末尾的光标，改写后仍停在路径末尾
        let caret = "![](".len() + fwd.len();
        assert_eq!(
            migration.rewrites.shift(caret),
            "![](".len() + "assets/paste-1.png".len()
        );
        // 文件只移走一份
        assert!(!temp_assets.join("paste-1.png").exists());
        assert!(doc_dir.join("assets").join("paste-1.png").is_file());
        assert_eq!(
            fs::read_dir(doc_dir.join("assets")).unwrap().count(),
            1,
            "同一张图不应该在 assets/ 里存出多份"
        );
    }

    #[test]
    fn session_roundtrip_and_sanitized_geometry() {
        let dir = temp_dir("session");
        let state = SessionState {
            tabs: vec![
                SessionTab {
                    path: Some(PathBuf::from("/tmp/a.md")),
                    cursor: 42,
                    scroll_y: -120.5,
                    draft: None,
                },
                SessionTab {
                    path: None,
                    cursor: 5,
                    scroll_y: 0.0,
                    draft: Some("未保存笔记".into()),
                },
            ],
            active_tab: 1,
            workspace_dir: Some(PathBuf::from("/tmp/notes")),
            sidebar_open: true,
            sidebar_tab: "outline".into(),
            preview_mode: true,
            source_mode: true,
            expanded_folders: vec![PathBuf::from("/tmp/notes/sub")],
            collapsed_headings: vec![12, 88],
            window_width: 1280.0,
            window_height: 800.0,
            window_x: Some(100.0),
            window_y: Some(60.0),
        };
        save_session_in(&dir, &state).unwrap();
        let loaded = load_session_in(&dir).unwrap();
        assert_eq!(loaded, state);
        assert_eq!(
            loaded.sanitized_window_geometry(),
            (1280.0, 800.0, Some((100.0, 60.0)))
        );

        // 异常数值自动钳位与丢弃越界坐标
        let weird = SessionState {
            window_width: 50.0,
            window_height: f32::NAN,
            window_x: Some(-5000.0),
            window_y: Some(50.0),
            ..Default::default()
        };
        assert_eq!(weird.sanitized_window_geometry(), (600.0, 600.0, None));
    }

    #[test]
    fn copy_image_into_assets_handles_doc_relative_and_temp() {
        let root = temp_dir("copy-img");
        let src = root.join("photo.png");
        fs::write(&src, b"pngdata").unwrap();
        let doc_dir = root.join("notes");
        fs::create_dir_all(&doc_dir).unwrap();
        let doc_path = doc_dir.join("readme.md");

        let (alt, url) =
            copy_image_into_assets_with_temp_root(&root, Some(&doc_path), &src).unwrap();
        assert_eq!(alt, "photo");
        assert_eq!(url, "assets/photo.png");
        assert!(doc_dir.join("assets").join("photo.png").exists());

        // 已位于文档目录内直接复用相对路径
        let inside = doc_dir.join("assets").join("photo.png");
        let (_, rel_url) =
            copy_image_into_assets_with_temp_root(&root, Some(&doc_path), &inside).unwrap();
        assert_eq!(rel_url, "assets/photo.png");

        // 未命名文档落入 temp/nextmd-assets 并可被后续迁移接管
        let (_, tmp_url) = copy_image_into_assets_with_temp_root(&root, None, &src).unwrap();
        assert!(tmp_url.contains("nextmd-assets"));
    }
}

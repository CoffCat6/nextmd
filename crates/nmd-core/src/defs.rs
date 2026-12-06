//! 文档级定义索引：链接引用定义与脚注定义。
//!
//! 为什么需要它：`parse_inline` 是**按块**调用的，而 `[文档][ref]` 的
//! 定义 `[ref]: url` 通常是文档里另一个独立的 `LinkDef` 块。
//! pulldown-cmark 只在「同一次解析的文本里见过定义」时才产出链接事件
//! （实测无定义时 `[^a]` 被拆成 `Text("[") + Text("^a") + Text("]")`），
//! 单块解析永远看不到定义块。因此把「全文有哪些定义」抽成显式索引，
//! 由调用方连同块文本一起交给行内解析器。
//!
//! 索引挂在 `edit_epoch` 上缓存：编辑后首次读取时重建一次（O(块数)），
//! 之后再读都是 O(1)，不进入每帧热路径。

use std::collections::HashMap;
use std::ops::Range;

use crate::block::BlockKind;
use crate::parser;

/// 一条链接引用定义。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkDef {
    /// 目标 URL（`<>` 包裹形式已剥壳）。
    pub dest: String,
    /// 可选的 title（`"..."` / `'...'` / `(...)` 已剥壳）；无则空串。
    pub title: String,
}

/// 文档级定义索引（链接引用 + 脚注）。
#[derive(Debug, Clone, Default)]
pub struct DocDefs {
    /// 归一化 label → 链接定义。
    link_defs: HashMap<String, LinkDef>,
    /// 归一化 label → 脚注定义块的字节区间（含首行 `[^a]:` 前缀）。
    footnote_defs: HashMap<String, Range<usize>>,
    /// 归一化 label → 脚注序号（按正文**首次引用**出现顺序，从 1 开始）。
    footnote_numbers: HashMap<String, u32>,
    /// 归一化 label → 正文首次引用处的字节偏移（回跳目标；无引用则缺省）。
    footnote_first_ref: HashMap<String, usize>,
    /// 脚注 label 按首次引用排序（定义块前缀显示编号用）。
    footnote_order: Vec<String>,
    /// 「影响行内渲染结果的定义集合」指纹。
    ///
    /// 行内渲染只取决于**哪些 label 被定义了**（而非定义内容）：新增一行
    /// `[ref]: url` 会让 `[文档][ref]` 从字面量变成链接，从而改变渲染文本。
    /// 渲染缓存键必须带上它，否则引用块的 revision 未变时会读到过期缓存。
    render_sig: u64,
}

impl DocDefs {
    /// 按块映射与文本读取器重建索引。
    ///
    /// `blocks` 提供块区间与类型，`slice` 取块文本（调用方通常是
    /// `|r| doc.text_slice(r)`）。不依赖 `Document` 本体，便于单测。
    pub fn build(
        blocks: &[crate::document::BlockInfo],
        slice: impl Fn(Range<usize>) -> String,
    ) -> Self {
        let mut this = Self::default();
        for block in blocks {
            match &block.kind {
                BlockKind::LinkDef => {
                    let text = slice(block.start..block.end);
                    let first = text.lines().next().unwrap_or("");
                    let trimmed = first.trim_start_matches([' ', '\t']);
                    let indent = first.len() - trimmed.len();
                    if let Some((label, dest, title)) = parser::parse_link_def(trimmed, indent) {
                        // CommonMark：重复定义以**第一个**为准
                        this.link_defs
                            .entry(label)
                            .or_insert(LinkDef { dest, title });
                    }
                }
                BlockKind::FootnoteDef { .. } => {
                    let text = slice(block.start..block.end);
                    if let Some(label) = parser::footnote_def_label(&text) {
                        let key = parser::normalize_link_label(&label);
                        this.footnote_defs
                            .entry(key)
                            .or_insert(block.start..block.end);
                    }
                }
                _ => {}
            }
        }
        // 正文引用扫描：按块顺序、块内偏移顺序，只记首次出现。
        // 没有脚注定义时下面的循环必然一事无成（无定义的引用不编号），整段跳过——
        // 索引在每次编辑后的第一帧重建，逐块取文本是这里唯一的大头。
        if !this.footnote_defs.is_empty() {
            for block in blocks {
                if matches!(
                    block.kind,
                    BlockKind::FootnoteDef { .. } | BlockKind::CodeBlock { .. }
                ) {
                    continue;
                }
                let text = slice(block.start..block.end);
                for (rel, label) in parser::scan_footnote_refs(&text) {
                    let key = parser::normalize_link_label(&label);
                    if !this.footnote_defs.contains_key(&key) {
                        // 无定义的引用不编号（渲染态保持原文，见 inline 层说明）
                        continue;
                    }
                    let next = this.footnote_numbers.len() as u32 + 1;
                    this.footnote_numbers.entry(key.clone()).or_insert(next);
                    if !this.footnote_first_ref.contains_key(&key) {
                        this.footnote_first_ref
                            .insert(key.clone(), block.start + rel);
                        this.footnote_order.push(key);
                    }
                }
            }
        }
        this.render_sig = this.compute_render_sig();
        this
    }

    /// 计算「影响行内渲染结果」的指纹。
    ///
    /// 由三部分构成，缺一不可：
    /// 1. 已定义的**链接 label 集合**——决定参考式链接能否解析；
    /// 2. 脚注 label 集合与**编号顺序**——决定上标数字内容；
    /// 3. 定义块在文中的**位置**——插入一行定义会平移后续块偏移。
    fn compute_render_sig(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let mut link_labels: Vec<&String> = self.link_defs.keys().collect();
        link_labels.sort();
        for label in link_labels {
            label.hash(&mut hasher);
        }
        for label in &self.footnote_order {
            label.hash(&mut hasher);
            self.footnote_numbers.get(label).hash(&mut hasher);
            self.footnote_defs.get(label).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// 影响行内渲染结果的定义集合指纹（渲染缓存键组成部分）。
    pub fn render_sig(&self) -> u64 {
        self.render_sig
    }

    /// 查链接引用定义（label 已归一）。
    pub fn link_def(&self, label: &str) -> Option<&LinkDef> {
        self.link_defs.get(label)
    }

    pub fn link_defs(&self) -> &HashMap<String, LinkDef> {
        &self.link_defs
    }

    /// 查脚注定义块区间（label 已归一）。
    pub fn footnote_def(&self, label: &str) -> Option<&Range<usize>> {
        self.footnote_defs.get(label)
    }

    pub fn footnote_defs(&self) -> &HashMap<String, Range<usize>> {
        &self.footnote_defs
    }

    /// 脚注序号（1 起；未定义的引用返回 None）。
    pub fn footnote_number(&self, label: &str) -> Option<u32> {
        self.footnote_numbers.get(label).copied()
    }

    /// 正文首次引用偏移（回跳目标）。
    pub fn footnote_first_ref(&self, label: &str) -> Option<usize> {
        self.footnote_first_ref.get(label).copied()
    }

    /// 脚注 label 按首次引用顺序排列（定义块编号显示用）。
    pub fn footnote_order(&self) -> &[String] {
        &self.footnote_order
    }

    pub fn is_empty(&self) -> bool {
        self.link_defs.is_empty() && self.footnote_defs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::Document;

    fn defs_of(md: &str) -> DocDefs {
        let doc = Document::from_markdown(md);
        (*doc.defs()).clone()
    }

    #[test]
    fn collects_link_defs_with_and_without_title() {
        let defs = defs_of("[a]: https://a.example\n\n[b]: <https://b.example> \"B 标题\"\n");
        assert_eq!(defs.link_def("a").unwrap().dest, "https://a.example");
        assert_eq!(defs.link_def("a").unwrap().title, "");
        assert_eq!(defs.link_def("b").unwrap().dest, "https://b.example");
        assert_eq!(defs.link_def("b").unwrap().title, "B 标题");
    }

    #[test]
    fn link_def_labels_are_case_and_space_insensitive() {
        let defs = defs_of("[My  Ref]: https://x.example\n");
        assert!(
            defs.link_def(&parser::normalize_link_label("my ref"))
                .is_some()
        );
        assert!(
            defs.link_def(&parser::normalize_link_label("MY   REF"))
                .is_some()
        );
    }

    #[test]
    fn first_definition_wins() {
        let defs = defs_of("[a]: https://first.example\n\n[a]: https://second.example\n");
        assert_eq!(defs.link_def("a").unwrap().dest, "https://first.example");
    }

    #[test]
    fn footnote_numbers_follow_first_reference_order() {
        let defs = defs_of("先引[^b]再引[^a]。\n\n[^a]: A 的定义\n\n[^b]: B 的定义\n");
        assert_eq!(defs.footnote_number("b"), Some(1));
        assert_eq!(defs.footnote_number("a"), Some(2));
        assert_eq!(defs.footnote_order(), ["b", "a"]);
    }

    #[test]
    fn footnote_defs_map_to_block_ranges() {
        let defs = defs_of("引用[^n]\n\n[^n]: 内容\n续行\n");
        let range = defs.footnote_def("n").expect("定义应被索引");
        assert!(range.end > range.start);
    }

    #[test]
    fn undefined_footnote_is_not_numbered() {
        let defs = defs_of("只有引用[^ghost]\n");
        assert_eq!(defs.footnote_number("ghost"), None);
        assert_eq!(defs.footnote_first_ref("ghost"), None);
    }

    #[test]
    fn footnote_refs_inside_code_blocks_are_ignored() {
        let defs = defs_of("```\n[^a] 不是引用\n```\n\n[^a]: 定义\n");
        assert_eq!(defs.footnote_number("a"), None);
    }

    #[test]
    fn empty_document_has_no_defs() {
        assert!(defs_of("").is_empty());
        assert!(defs_of("普通段落").is_empty());
    }

    #[test]
    fn index_is_rebuilt_after_edit() {
        let mut doc = Document::from_markdown("引用[^a]\n");
        assert_eq!(doc.defs().footnote_number("a"), None, "此时还没有定义");
        // 在末尾追加定义：编辑后索引必须失效重建
        let at = doc.len_bytes();
        doc.insert(at, "\n[^a]: 补充定义\n");
        assert_eq!(doc.defs().footnote_number("a"), Some(1));
        assert!(doc.defs().footnote_def("a").is_some());
    }

    #[test]
    fn same_epoch_returns_cached_arc() {
        let doc = Document::from_markdown("引用[^a]\n\n[^a]: 定义\n");
        let first = doc.defs();
        let second = doc.defs();
        assert!(
            std::sync::Arc::ptr_eq(&first, &second),
            "同一编辑代次内应复用同一份索引快照"
        );
    }

    #[test]
    fn clone_rebuilds_index_lazily() {
        let doc = Document::from_markdown("引用[^a]\n\n[^a]: 定义\n");
        let _ = doc.defs();
        let cloned = doc.clone();
        // 克隆丢弃缓存后仍能重建出等价结果
        assert_eq!(cloned.defs().footnote_number("a"), Some(1));
    }
}

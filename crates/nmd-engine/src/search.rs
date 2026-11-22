//! 查找与替换（M2：文档内全局查找，字节偏移语义与编辑命令一致）。
//!
//! 匹配按字节子串查找（query 为空时无匹配）；替换经事务记录，
//! 撤销/重做与手打一致。全部替换采用"从后往前"策略：先收集匹配，
//! 再倒序替换，避免偏移漂移；单次事务保证一次撤销恢复全文。

use std::ops::Range;

use nmd_core::Document;

use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

/// 全文所有匹配（升序、不重叠）。
pub fn find_all(doc: &Document, query: &str) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let text = doc.to_markdown();
    let mut out = Vec::new();
    let mut cursor = 0;
    while let Some(pos) = text[cursor..].find(query) {
        let start = cursor + pos;
        let end = start + query.len();
        out.push(start..end);
        cursor = end; // 不允许重叠匹配
    }
    out
}

/// 下一个匹配：起点 ≥ offset 的第一个；到文末环绕开头。
/// （导航 UI 把选区设为匹配区间，光标 head=匹配尾，天然跳到下一个。）
pub fn find_next(doc: &Document, offset: usize, query: &str) -> Option<Range<usize>> {
    let all = find_all(doc, query);
    if all.is_empty() {
        return None;
    }
    all.iter()
        .find(|range| range.start >= offset)
        .or_else(|| all.first())
        .cloned()
}

/// 上一个匹配：终点 ≤ offset 的最后一个；到文首环绕末尾。
pub fn find_prev(doc: &Document, offset: usize, query: &str) -> Option<Range<usize>> {
    let all = find_all(doc, query);
    if all.is_empty() {
        return None;
    }
    all.iter()
        .rev()
        .find(|range| range.end <= offset)
        .or_else(|| all.last())
        .cloned()
}

/// 替换当前选区（调用方保证选区为匹配区间），返回是否发生替换。
pub fn replace_current(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    now: std::time::Instant,
) -> bool {
    let range = sel.range();
    if !query.is_empty() && doc.text_slice(range.clone()) == query {
        let removed = doc.delete(range.clone());
        doc.insert(range.start, replacement);
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: range.clone(),
                    text: removed,
                },
                RopeEdit::Insert {
                    at: range.start,
                    text: replacement.to_string(),
                },
            ],
            CommandKind::Input,
            now,
        );
        *sel = Selection::collapsed(range.start + replacement.len());
        true
    } else {
        false
    }
}

/// 全部替换：倒序逐个替换（偏移不漂移），单事务撤销。返回替换次数。
pub fn replace_all(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    now: std::time::Instant,
) -> usize {
    let all = find_all(doc, query);
    if all.is_empty() {
        return 0;
    }
    let count = all.len();
    let first_start = all[0].start;
    let mut edits = Vec::with_capacity(count * 2);
    // 从后往前替换（偏移不漂移）；按应用顺序收集，撤销取逆、重做按序重放
    for range in all.into_iter().rev() {
        let removed = doc.delete(range.clone());
        doc.insert(range.start, replacement);
        edits.push(RopeEdit::Delete {
            range: range.clone(),
            text: removed,
        });
        edits.push(RopeEdit::Insert {
            at: range.start,
            text: replacement.to_string(),
        });
    }
    history.record_batch(edits, CommandKind::Input, now);
    *sel = Selection::collapsed(first_start + replacement.len());
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn find_all_ordered_nonoverlapping() {
        let doc = Document::from_markdown("甲乙甲甲");
        // 甲=3 字节
        assert_eq!(find_all(&doc, "甲"), vec![0..3, 6..9, 9..12]);
        assert_eq!(find_all(&doc, "甲乙"), vec![0..6]);
        assert_eq!(find_all(&doc, ""), Vec::new());
        assert_eq!(find_all(&doc, "丙"), Vec::new());
    }

    #[test]
    fn next_prev_wrap_around() {
        let doc = Document::from_markdown("ab cd ab");
        // ab=0..2, cd=3..5, ab=6..8
        assert_eq!(find_next(&doc, 0, "ab"), Some(0..2)); // 光标在首个匹配前
        assert_eq!(find_next(&doc, 2, "ab"), Some(6..8));
        assert_eq!(find_next(&doc, 8, "ab"), Some(0..2)); // 环绕
        assert_eq!(find_prev(&doc, 8, "ab"), Some(6..8));
        assert_eq!(find_prev(&doc, 2, "ab"), Some(0..2));
        assert_eq!(find_prev(&doc, 0, "ab"), Some(6..8)); // 环绕
        assert_eq!(find_next(&doc, 0, "zz"), None);
    }

    #[test]
    fn replace_current_swaps_and_records() {
        let mut doc = Document::from_markdown("甲乙甲");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 6,
            head: 9, // 第二个"甲"
        };
        assert!(replace_current(&mut doc, &mut sel, &mut hist, "甲", "丙", t(0)));
        assert_eq!(doc.to_markdown(), "甲乙丙");
        assert_eq!(sel, Selection::collapsed(9));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲乙甲");
    }

    #[test]
    fn replace_current_rejects_non_match() {
        let mut doc = Document::from_markdown("甲乙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 3 };
        assert!(!replace_current(&mut doc, &mut sel, &mut hist, "丙", "X", t(0)));
        assert_eq!(doc.to_markdown(), "甲乙");
    }

    #[test]
    fn replace_all_single_undo() {
        let mut doc = Document::from_markdown("- 甲\n- 甲\n正文 甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all(&mut doc, &mut sel, &mut hist, "甲", "乙", t(0));
        assert_eq!(count, 3);
        assert_eq!(doc.to_markdown(), "- 乙\n- 乙\n正文 乙");
        // 光标落在最后一次替换文本之后（首个匹配位置 + 新文本尾）
        assert_eq!(sel, Selection::collapsed(5));
        doc.check_invariants();
        // 一次撤销全部恢复
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "- 甲\n- 甲\n正文 甲");
        // 重做
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), "- 乙\n- 乙\n正文 乙");
        doc.check_invariants();
    }

    #[test]
    fn replace_all_with_empty_replacement_deletes() {
        let mut doc = Document::from_markdown("aXXbXXc");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        assert_eq!(replace_all(&mut doc, &mut sel, &mut hist, "XX", "", t(0)), 2);
        assert_eq!(doc.to_markdown(), "abc");
        doc.check_invariants();
    }
}

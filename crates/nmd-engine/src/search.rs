//! 查找与替换（M2：文档内全局查找，字节偏移语义与编辑命令一致）。
//!
//! 匹配按字节子串查找（query 为空时无匹配）；替换经事务记录，
//! 撤销/重做与手打一致。全部替换采用"从后往前"策略：先收集匹配，
//! 再倒序替换，避免偏移漂移；单次事务保证一次撤销恢复全文。

use std::ops::Range;

use nmd_core::Document;
use regex::RegexBuilder;

use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

/// 查找替换选项（大小写敏感、全字匹配、正则表达式）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub use_regex: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            whole_word: false,
            use_regex: false,
        }
    }
}

fn is_word_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_'
}

fn is_whole_word(text: &str, start: usize, end: usize) -> bool {
    let left_ok = text[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !is_word_char(c));
    let right_ok = text[end..].chars().next().is_none_or(|c| !is_word_char(c));
    left_ok && right_ok
}

/// 校验正则表达式语法是否合法（空串视为合法，供查找栏实时标红提示）。
pub fn is_valid_regex(query: &str) -> bool {
    query.is_empty() || RegexBuilder::new(query).build().is_ok()
}

/// 全文所有匹配（升序、不重叠；默认区分大小写）。
pub fn find_all(doc: &Document, query: &str) -> Vec<Range<usize>> {
    find_all_with_search(doc, query, SearchOptions::default())
}

/// 全文所有匹配（支持大小写敏感开关，UTF-8 安全）。
pub fn find_all_with_options(
    doc: &Document,
    query: &str,
    case_sensitive: bool,
) -> Vec<Range<usize>> {
    find_all_with_search(
        doc,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

/// 全文所有匹配（支持大小写、全字匹配、正则表达式）。
pub fn find_all_with_search(doc: &Document, query: &str, opts: SearchOptions) -> Vec<Range<usize>> {
    if query.is_empty() {
        return Vec::new();
    }
    let text = doc.to_markdown();
    let mut out = Vec::new();
    if opts.use_regex {
        let Ok(re) = RegexBuilder::new(query)
            .case_insensitive(!opts.case_sensitive)
            .build()
        else {
            return out;
        };
        for m in re.find_iter(&text) {
            if m.start() < m.end() && (!opts.whole_word || is_whole_word(&text, m.start(), m.end()))
            {
                out.push(m.start()..m.end());
            }
        }
        return out;
    }

    if opts.case_sensitive {
        let mut cursor = 0;
        while let Some(pos) = text[cursor..].find(query) {
            let start = cursor + pos;
            let end = start + query.len();
            if !opts.whole_word || is_whole_word(&text, start, end) {
                out.push(start..end);
                cursor = end; // 不允许重叠匹配
            } else {
                cursor = start + text[start..].chars().next().map_or(1, char::len_utf8);
            }
        }
        return out;
    }

    let query_lower: Vec<char> = query.chars().flat_map(|c| c.to_lowercase()).collect();
    if query_lower.is_empty() {
        return out;
    }
    let mut skip_until = 0usize;
    for (start, ch) in text.char_indices() {
        if start < skip_until {
            continue;
        }
        // 快速首字符剪枝
        let mut ch_lower = ch.to_lowercase();
        if ch_lower.next() != Some(query_lower[0]) {
            continue;
        }
        // 逐字符比对小写序列并记录实际原串结束字节偏移
        let mut qi = 0usize;
        let mut matched_end = None;
        'outer: for (rel, c) in text[start..].char_indices() {
            for lc in c.to_lowercase() {
                if qi >= query_lower.len() || lc != query_lower[qi] {
                    break 'outer;
                }
                qi += 1;
                if qi == query_lower.len() {
                    matched_end = Some(start + rel + c.len_utf8());
                    break 'outer;
                }
            }
        }
        if let Some(end) = matched_end
            && (!opts.whole_word || is_whole_word(&text, start, end))
        {
            out.push(start..end);
            skip_until = end;
        }
    }
    out
}

/// 下一个匹配：起点 ≥ offset 的第一个；到文末环绕开头。
/// （导航 UI 把选区设为匹配区间，光标 head=匹配尾，天然跳到下一个。）
pub fn find_next(doc: &Document, offset: usize, query: &str) -> Option<Range<usize>> {
    find_next_with_search(doc, offset, query, SearchOptions::default())
}

pub fn find_next_with_options(
    doc: &Document,
    offset: usize,
    query: &str,
    case_sensitive: bool,
) -> Option<Range<usize>> {
    find_next_with_search(
        doc,
        offset,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

pub fn find_next_with_search(
    doc: &Document,
    offset: usize,
    query: &str,
    opts: SearchOptions,
) -> Option<Range<usize>> {
    let all = find_all_with_search(doc, query, opts);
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
    find_prev_with_search(doc, offset, query, SearchOptions::default())
}

pub fn find_prev_with_options(
    doc: &Document,
    offset: usize,
    query: &str,
    case_sensitive: bool,
) -> Option<Range<usize>> {
    find_prev_with_search(
        doc,
        offset,
        query,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
    )
}

pub fn find_prev_with_search(
    doc: &Document,
    offset: usize,
    query: &str,
    opts: SearchOptions,
) -> Option<Range<usize>> {
    let all = find_all_with_search(doc, query, opts);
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
    replace_current_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions::default(),
        now,
    )
}

pub fn replace_current_with_options(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    now: std::time::Instant,
) -> bool {
    replace_current_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
        now,
    )
}

pub fn replace_current_with_search(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    opts: SearchOptions,
    now: std::time::Instant,
) -> bool {
    let range = sel.range();
    if query.is_empty() || range.is_empty() {
        return false;
    }
    let slice = doc.text_slice(range.clone());
    let matches = if opts.use_regex {
        RegexBuilder::new(query)
            .case_insensitive(!opts.case_sensitive)
            .build()
            .ok()
            .and_then(|re| re.find(&slice))
            .is_some_and(|m| m.start() == 0 && m.end() == slice.len())
    } else if opts.case_sensitive {
        slice == query
    } else {
        slice.to_lowercase() == query.to_lowercase()
    };
    let word_ok = !opts.whole_word || is_whole_word(&doc.to_markdown(), range.start, range.end);
    if matches && word_ok {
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
    replace_all_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions::default(),
        now,
    )
}

pub fn replace_all_with_options(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    case_sensitive: bool,
    now: std::time::Instant,
) -> usize {
    replace_all_with_search(
        doc,
        sel,
        history,
        query,
        replacement,
        SearchOptions {
            case_sensitive,
            ..Default::default()
        },
        now,
    )
}

pub fn replace_all_with_search(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    query: &str,
    replacement: &str,
    opts: SearchOptions,
    now: std::time::Instant,
) -> usize {
    let all = find_all_with_search(doc, query, opts);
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
        assert_eq!(find_all(&doc, ""), Vec::<Range<usize>>::new());
        assert_eq!(find_all(&doc, "丙"), Vec::<Range<usize>>::new());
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
        assert!(replace_current(
            &mut doc,
            &mut sel,
            &mut hist,
            "甲",
            "丙",
            t(0)
        ));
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
        assert!(!replace_current(
            &mut doc,
            &mut sel,
            &mut hist,
            "丙",
            "X",
            t(0)
        ));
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
        assert_eq!(
            replace_all(&mut doc, &mut sel, &mut hist, "XX", "", t(0)),
            2
        );
        assert_eq!(doc.to_markdown(), "abc");
        doc.check_invariants();
    }

    #[test]
    fn case_insensitive_search_and_replace() {
        let mut doc = Document::from_markdown("Hello 中文 hello HELLO");
        let hits = find_all_with_options(&doc, "hello", false);
        assert_eq!(hits.len(), 3);
        assert_eq!(doc.text_slice(hits[0].clone()), "Hello");
        assert_eq!(doc.text_slice(hits[1].clone()), "hello");
        assert_eq!(doc.text_slice(hits[2].clone()), "HELLO");

        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        assert_eq!(
            replace_all_with_options(&mut doc, &mut sel, &mut hist, "hello", "Hi", false, t(0)),
            3
        );
        assert_eq!(doc.to_markdown(), "Hi 中文 Hi Hi");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "Hello 中文 hello HELLO");
    }

    #[test]
    fn whole_word_and_regex_search() {
        let mut doc = Document::from_markdown("cat scatter catalog dog1 dog2");
        let whole = find_all_with_search(
            &doc,
            "cat",
            SearchOptions {
                case_sensitive: true,
                whole_word: true,
                use_regex: false,
            },
        );
        assert_eq!(whole, vec![0..3]);

        let regex_hits = find_all_with_search(
            &doc,
            r"dog\d+",
            SearchOptions {
                case_sensitive: true,
                whole_word: false,
                use_regex: true,
            },
        );
        assert_eq!(regex_hits.len(), 2);
        assert_eq!(doc.text_slice(regex_hits[0].clone()), "dog1");
        assert_eq!(doc.text_slice(regex_hits[1].clone()), "dog2");

        // 非法正则不 panic，安全返回空
        let invalid = find_all_with_search(
            &doc,
            "[unclosed",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
        );
        assert!(invalid.is_empty());

        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let count = replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            r"dog\d+",
            "fox",
            SearchOptions {
                use_regex: true,
                ..Default::default()
            },
            t(0),
        );
        assert_eq!(count, 2);
        assert_eq!(doc.to_markdown(), "cat scatter catalog fox fox");
        assert!(is_valid_regex(r"dog\d+"));
        assert!(!is_valid_regex("[unclosed"));
    }
}

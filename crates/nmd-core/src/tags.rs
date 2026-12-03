//! 行内标签 `#tag` 扫描。
//!
//! 规则（对齐 Obsidian，且刻意避开 ATX 标题）：
//! * `#` **前面必须是行首或空白**——`url/#anchor`、`a#b` 不算标签；
//! * `#` 后不能跟空白或 `#`——`# 标题` 是 ATX 标题，不是标签；
//! * 首个标签字符必须是**非 ASCII 数字**的字母/汉字（Obsidian 允许 `#2024` 吗？
//!   不允许；纯数字是 issue 编号的常见写法，识别成标签会污染标签面板）；
//! * 标签体允许字母、数字、`_`、`-`（不含空格、标点、`/`）。
//!
//! 扫描只做**字面**判断，不做块级语义：调用方负责先跳过代码块（见
//! [`crate::parser::scan_tags`]，它按块过滤）。

use std::ops::Range;

/// 单条标签命中：源码字节区间（含 `#`）+ 标签名（不含 `#`，保留原大小写）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagHit {
    pub range: Range<usize>,
    pub name: String,
}

/// 标签名归一化（用于聚合与匹配）：小写 + 去 `#`。
pub fn normalize_tag(name: &str) -> String {
    name.trim_start_matches('#').to_lowercase()
}

/// 判断字符能否作为标签体（字母 / 数字 / `_` / `-`，含 CJK）。
fn is_tag_char(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '-'
}

/// 标签首个字符：不能是 ASCII 数字（避开 `#123` 这类编号）。
fn is_tag_start(ch: char) -> bool {
    ch.is_alphanumeric() && !ch.is_ascii_digit()
}

/// 扫描块文本中的行内 `#tag`（返回源码字节区间与标签名）。
///
/// 跳过行内代码 `` `...` `` 与反斜杠转义，避免把示例代码里的 `#include`
/// 当成标签。
pub fn scan_inline_tags(text: &str) -> Vec<TagHit> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i += 2;
                continue;
            }
            b'`' => {
                in_code = !in_code;
                i += 1;
                continue;
            }
            b'#' if !in_code => {
                // 前置必须是行首或空白
                let prev_ok = i == 0 || {
                    let prev = text[..i].chars().next_back();
                    prev.is_none_or(|c| c.is_whitespace())
                };
                if prev_ok && let Some(rest) = text.get(i + 1..) {
                    let mut end_rel = 0usize;
                    let mut first = None;
                    for (rel, ch) in rest.char_indices() {
                        if rel == 0 {
                            if !is_tag_start(ch) {
                                break;
                            }
                            first = Some(ch);
                            end_rel = rel + ch.len_utf8();
                            continue;
                        }
                        if !is_tag_char(ch) {
                            break;
                        }
                        end_rel = rel + ch.len_utf8();
                    }
                    if first.is_some() && end_rel > 0 {
                        let start = i;
                        let end = i + 1 + end_rel;
                        out.push(TagHit {
                            range: start..end,
                            name: text[i + 1..end].to_string(),
                        });
                        i = end;
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tags(text: &str) -> Vec<String> {
        scan_inline_tags(text).into_iter().map(|h| h.name).collect()
    }

    #[test]
    fn finds_plain_and_cjk_tags() {
        assert_eq!(tags("今天读 #rust 与 #笔记 两篇"), ["rust", "笔记"]);
        assert_eq!(tags("#rust"), ["rust"], "行首也是标签");
    }

    #[test]
    fn atx_heading_is_not_a_tag() {
        // `# 标题` 的 `#` 后是空白 → 标题，不是标签
        assert!(tags("# 一级标题").is_empty());
        assert!(tags("## 二级标题").is_empty());
        assert_eq!(tags("#标签"), ["标签"], "无空格的行首 # 才是标签");
    }

    #[test]
    fn hash_inside_words_and_urls_is_ignored() {
        assert!(tags("https://example.com/page#anchor").is_empty());
        assert!(tags("a#b").is_empty());
        assert!(tags("C# 不是标签").is_empty(), "C# 后面是空格");
    }

    #[test]
    fn numeric_only_is_not_a_tag() {
        assert!(tags("#123 是编号").is_empty());
        // 首字符为数字一律不算：`#123abc` 更可能是编号/issue 引用而非标签，
        // 且 Obsidian 本身也不把数字开头的串当标签。
        assert!(tags("#123abc").is_empty());
    }

    #[test]
    fn hyphen_and_underscore_allowed_but_not_punctuation() {
        assert_eq!(tags("#my-tag #my_tag"), ["my-tag", "my_tag"]);
        assert_eq!(tags("#tag."), ["tag"], "句号截断");
        assert_eq!(tags("#tag，中文"), ["tag"], "全角标点截断");
    }

    #[test]
    fn inline_code_is_skipped() {
        assert!(tags("示例 `#include` 不是标签").is_empty());
        assert_eq!(tags("`code` 后面 #real"), ["real"]);
    }

    #[test]
    fn escaped_hash_is_not_a_tag() {
        assert!(tags("\\#不是标签").is_empty());
    }

    #[test]
    fn ranges_cover_hash_and_name() {
        let text = "前 #tag 后";
        let hit = &scan_inline_tags(text)[0];
        assert_eq!(&text[hit.range.clone()], "#tag");
        assert_eq!(hit.name, "tag");
    }

    #[test]
    fn normalize_tag_is_case_insensitive() {
        assert_eq!(normalize_tag("Rust"), "rust");
        assert_eq!(normalize_tag("#笔记"), "笔记");
    }
}

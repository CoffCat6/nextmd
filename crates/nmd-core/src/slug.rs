//! 标题锚点 slug（GitHub 风格）。
//!
//! 编辑器内的文档锚点跳转（`[文本](#小节)`）与导出层（HTML 的 `id`、
//! PDF 的 typst label）必须产出**完全相同**的 slug，否则同一份文档在
//! 编辑器里能跳、导出后跳不到。因此实现只保留这一份，导出层复用。

/// GitHub 风格标题锚点：小写、空白转连字符、剔除标点（保留 CJK 与字母数字）。
pub fn slugify_heading(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_alphanumeric() {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    if trimmed.is_empty() {
        "section".into()
    } else {
        trimmed
    }
}

/// 为标题序列分配唯一 slug：重复标题依次追加 `-1`、`-2`……
///
/// `slugify_heading` 只做单点转换；同一文档里「概述」「概述」两个标题
/// 会撞车，必须靠本函数消解。编辑器内跳转与导出层都走它，保证一致。
pub fn assign_unique_slug(
    text: &str,
    used: &mut std::collections::HashMap<String, usize>,
) -> String {
    let base = slugify_heading(text);
    let seq = used
        .entry(base.clone())
        .and_modify(|c| *c += 1)
        .or_insert(1);
    if *seq == 1 {
        base
    } else {
        format!("{base}-{}", *seq)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_cjk_headings() {
        assert_eq!(slugify_heading("Hello World"), "hello-world");
        assert_eq!(slugify_heading("  前后空白  "), "前后空白");
        assert_eq!(slugify_heading("小节"), "小节");
        assert_eq!(slugify_heading("中英 mixed 标题"), "中英-mixed-标题");
    }

    #[test]
    fn punctuation_is_dropped_and_spaces_collapse() {
        assert_eq!(slugify_heading("API: 设计 与 实现"), "api-设计-与-实现");
        assert_eq!(slugify_heading("a---b"), "a-b");
        assert_eq!(slugify_heading("-_-_"), "section");
        assert_eq!(slugify_heading(""), "section");
    }

    #[test]
    fn duplicate_headings_get_numeric_suffixes() {
        // 序号语义沿用既有实现：首个不加后缀，其后从 -2 递增
        // （保持已发布 HTML 的锚点 id 稳定，不因重构而漂移）。
        let mut used = std::collections::HashMap::new();
        assert_eq!(assign_unique_slug("概述", &mut used), "概述");
        assert_eq!(assign_unique_slug("概述", &mut used), "概述-2");
        assert_eq!(assign_unique_slug("概述", &mut used), "概述-3");
        assert_eq!(assign_unique_slug("其他", &mut used), "其他");
    }
}

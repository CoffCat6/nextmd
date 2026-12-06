//! §3.3 CommonMark 0.31.2 结构一致性测试。
//!
//! 这层测试的作用是给解析器重构（列表容器聚合、引用递归、缩进代码块）
//! 建立安全网。它不追求"全绿"——本项目在块模型上**有意**偏离 CommonMark，
//! 已冻结的偏差记录在 `spec::data::DEVIATIONS`。
//!
//! 三个约束，任一破坏都会失败：
//! 1. 清单外不允许出现新偏差（防回归）；
//! 2. 清单内的条目如果要删除，说明修好了一类，必须同步类别计数；
//! 3. 通过数只允许上升。

#[path = "spec/data.rs"]
mod spec;

use nmd_core::block::BlockKind;
use nmd_core::parser::parse_blocks;
use pulldown_cmark::{Event, Options, Parser, Tag};
use spec::{CASES, CATEGORY_COUNTS, DEVIATIONS, Deviation};

/// 把块类型映射成用于比对的单字符标签。
///
/// 自研块（LinkDef/Image/MathBlock/Frontmatter/FootnoteDef）保留原名，
/// 因为它们的偏差已单独归入 `Deviation::DesignBlock`。
fn nmd_labels(src: &str) -> Vec<&'static str> {
    parse_blocks(src)
        .into_iter()
        .map(|(_, kind)| match kind {
            BlockKind::Heading { .. } => "H",
            BlockKind::Paragraph => "P",
            BlockKind::ListItem { .. } => "List",
            BlockKind::Quote => "Quote",
            BlockKind::CodeBlock { .. } => "Code",
            BlockKind::Table { .. } => "Table",
            BlockKind::HtmlBlock => "Html",
            BlockKind::FootnoteDef { .. } => "Foot",
            BlockKind::ThematicBreak => "Rule",
            BlockKind::Toc => "Toc",
            BlockKind::MathBlock => "Math",
            BlockKind::LinkDef => "LinkDef",
            BlockKind::Frontmatter => "Frontmatter",
            BlockKind::Image { .. } => "Image",
        })
        .collect()
}

/// pulldown-cmark 的顶层块序列（仅取结构标签，忽略行内事件）。
fn cmark_labels(src: &str) -> Vec<&'static str> {
    let options = Options::ENABLE_TABLES
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES
        | Options::ENABLE_STRIKETHROUGH;
    let mut labels = Vec::new();
    let mut depth = 0usize;
    for event in Parser::new_ext(src, options) {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    let label = match tag {
                        Tag::Heading { .. } => Some("H"),
                        Tag::Paragraph => Some("P"),
                        Tag::List(_) => Some("List"),
                        Tag::BlockQuote(_) => Some("Quote"),
                        Tag::CodeBlock(_) => Some("Code"),
                        Tag::Table(_) => Some("Table"),
                        Tag::HtmlBlock => Some("Html"),
                        Tag::FootnoteDefinition(_) => Some("Foot"),
                        _ => None,
                    };
                    if let Some(label) = label {
                        labels.push(label);
                    }
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Rule if depth == 0 => labels.push("Rule"),
            _ => {}
        }
    }
    labels
}

/// 相邻同类块合并——我们的 `ListItem` 是逐项产出，pulldown 是单个 `List` 容器，
/// 序列比对前必须把这一维差异归一，否则每个列表都会误报。
fn collapse(labels: &[&str]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for label in labels {
        if out.last().map(String::as_str) != Some(label) {
            out.push((*label).to_string());
        }
    }
    out
}

fn frozen_deviation(example: u32) -> Option<Deviation> {
    DEVIATIONS
        .iter()
        .find(|(number, _, _)| *number == example)
        .map(|(_, deviation, _)| *deviation)
}

#[test]
fn spec_conformance() {
    let mut unexpected = Vec::new();
    let mut fixed = Vec::new();
    let mut agreed = 0usize;

    for (example, section, markdown) in CASES {
        let ours = collapse(&nmd_labels(markdown));
        let theirs = collapse(&cmark_labels(markdown));
        if ours == theirs {
            agreed += 1;
            if frozen_deviation(*example).is_some() {
                fixed.push((*example, *section));
            }
            continue;
        }
        if frozen_deviation(*example).is_none() {
            unexpected.push((*example, *section, ours, theirs));
        }
    }

    // 修好了一类：必须删掉清单条目，否则看板永久失真。
    assert!(
        fixed.is_empty(),
        "以下 {} 条已知偏差现在已通过，请从 DEVIATIONS 中删除并下调 CATEGORY_COUNTS：\n{:#?}",
        fixed.len(),
        fixed
    );

    assert!(
        unexpected.is_empty(),
        "出现 {} 条新的结构偏差（共 {} / {} 通过）。\n若是预期内的新增能力差异，请加入 DEVIATIONS；\n否则就是回归，需修复：\n{:#?}",
        unexpected.len(),
        agreed,
        CASES.len(),
        unexpected
    );
}

/// 清单里的类别计数必须与条目一致，避免"删了条目忘了改数"。
#[test]
fn deviation_categories_are_consistent() {
    for (deviation, expected) in CATEGORY_COUNTS {
        let actual = DEVIATIONS.iter().filter(|(_, d, _)| d == deviation).count();
        assert_eq!(
            actual, *expected,
            "{deviation:?} 的清单条目是 {actual} 条，但 CATEGORY_COUNTS 写的是 {expected}",
        );
    }
    let total: usize = DEVIATIONS.len();
    let summed: usize = CATEGORY_COUNTS.iter().map(|(_, n)| n).sum();
    assert_eq!(total, summed, "DEVIATIONS 总数与各类别之和不符");
}

/// 清单内不允许重复用例号（重复会让计数失真）。
#[test]
fn deviation_list_has_no_duplicates() {
    let mut seen = std::collections::HashSet::new();
    for (example, _, _) in DEVIATIONS {
        assert!(
            seen.insert(*example),
            "示例 #{example} 在 DEVIATIONS 中出现了两次"
        );
    }
}

/// 通过率不设死线，但必须能打印出来——重构时用它看趋势。
#[test]
fn spec_pass_rate_report() {
    let agreed = CASES
        .iter()
        .filter(|(_, _, md)| collapse(&nmd_labels(md)) == collapse(&cmark_labels(md)))
        .count();
    println!("CommonMark 结构一致：{agreed} / {}", CASES.len());
    assert_eq!(agreed, CASES.len() - DEVIATIONS.len());
}

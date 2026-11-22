//! 行内解析（计划书 4.4："先按行切块、块内再解析 inline"）。
//!
//! pulldown-cmark 驱动，一次解析产出两份结果：
//! * **源码态跨度**：作用于块源文本（含标记字符），供活动块的
//!   "行内语法辅助色"渲染（`**加粗**` 整体加粗、行内代码等宽等）
//! * **渲染态内容**：剥离块级与行内标记后的文本（保留软换行，行数
//!   与源文本 1:1，供非活动块的渲染态绘制）及其样式跨度
//!
//! v1 范围：粗体/斜体/删除线/行内代码/链接；图片、表格、脚注在
//! P1（计划书 2.1）接入。代码块整体始终源码态，调用方不对其使用
//! 渲染态结果。

use std::ops::Range;

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// 行内样式（渲染态与源码辅助态共用）。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub code: bool,
    pub link: bool,
}

impl InlineStyle {
    fn push_style(&self, extra: InlineStyle) -> InlineStyle {
        InlineStyle {
            bold: self.bold || extra.bold,
            italic: self.italic || extra.italic,
            strike: self.strike || extra.strike,
            code: self.code || extra.code,
            link: self.link || extra.link,
        }
    }
}

const BOLD: InlineStyle = InlineStyle {
    bold: true,
    italic: false,
    strike: false,
    code: false,
    link: false,
};
const ITALIC: InlineStyle = InlineStyle {
    bold: false,
    italic: true,
    strike: false,
    code: false,
    link: false,
};
const STRIKE: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: true,
    code: false,
    link: false,
};
const LINK: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: false,
    link: true,
};
const CODE: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: true,
    link: false,
};

/// 源文本字节区间 + 行内样式。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    pub range: Range<usize>,
    pub style: InlineStyle,
}

/// 渲染态块内容：剥离标记后的文本及其样式跨度（区间相对渲染文本）。
///
/// `source_map[渲染字节]` = 该字节来源的源文本字节偏移（相对块首）。
/// 由 Text/Code 事件的源区间逐字节构造，单调不减——渲染偏移 ↔ 源偏移
/// 双向换算的依据（Phase 2-G3 精确点击与选区高亮）。被剥离的标记字节
/// （如列表 `- `、引用 `> `）不在映射中，其归属行首由调用方按行处理。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RenderedInline {
    pub text: String,
    pub spans: Vec<InlineSpan>,
    pub source_map: Vec<u32>,
}

impl RenderedInline {
    /// 渲染文本按行切分（软换行保留 → 与源行数 1:1）。
    pub fn lines(&self) -> impl Iterator<Item = &str> {
        self.text.split('\n')
    }
}

/// 解析块文本：返回（源码态跨度, 渲染态内容）。
pub fn parse_inline(text: &str) -> (Vec<InlineSpan>, RenderedInline) {
    let mut source_spans = Vec::new();
    let mut rendered = RenderedInline::default();
    let mut stack: Vec<InlineStyle> = vec![InlineStyle::default()];

    for (event, range) in Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS).into_offset_iter() {
        match event {
            Event::Start(tag) => match tag {
                Tag::Strong => {
                    stack.push(stack.last().unwrap().push_style(BOLD));
                    source_spans.push(InlineSpan {
                        range,
                        style: *stack.last().unwrap(),
                    });
                }
                Tag::Emphasis => {
                    stack.push(stack.last().unwrap().push_style(ITALIC));
                    source_spans.push(InlineSpan {
                        range,
                        style: *stack.last().unwrap(),
                    });
                }
                Tag::Strikethrough => {
                    stack.push(stack.last().unwrap().push_style(STRIKE));
                    source_spans.push(InlineSpan {
                        range,
                        style: *stack.last().unwrap(),
                    });
                }
                Tag::Link { .. } => {
                    stack.push(stack.last().unwrap().push_style(LINK));
                    source_spans.push(InlineSpan {
                        range,
                        style: *stack.last().unwrap(),
                    });
                }
                _ => {}
            },
            Event::End(
                TagEnd::Strong | TagEnd::Emphasis | TagEnd::Strikethrough | TagEnd::Link,
            ) => {
                source_spans.push(InlineSpan {
                    range,
                    style: *stack.last().unwrap(),
                });
                if stack.len() > 1 {
                    stack.pop();
                }
            }
            Event::Text(t) => {
                let style = *stack.last().unwrap();
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style,
                });
                push_rendered(&mut rendered, &t, range.start, style);
            }
            Event::Code(t) => {
                let style = stack.last().unwrap().push_style(CODE);
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style,
                });
                push_rendered(&mut rendered, &t, range.start, style);
            }
            Event::SoftBreak | Event::HardBreak => {
                // 换行保留 → 渲染行数与源行数 1:1；映射到源换行位置
                let start = rendered.text.len();
                rendered.text.push('\n');
                rendered.source_map.push(range.start as u32);
                rendered.spans.push(InlineSpan {
                    range: start..rendered.text.len(),
                    style: *stack.last().unwrap(),
                });
            }
            // 块级结构、任务标记、HTML、数学等：行内渲染不直接消费
            _ => {}
        }
    }

    merge_spans(&mut source_spans);
    merge_spans(&mut rendered.spans);
    (source_spans, rendered)
}

/// 排序并合并相邻（无间隙）且同样式的跨度，减少渲染 run 数。
fn merge_spans(spans: &mut Vec<InlineSpan>) {
    spans.sort_by_key(|span| (span.range.start, span.range.end));
    let mut merged: Vec<InlineSpan> = Vec::with_capacity(spans.len());
    for span in spans.drain(..) {
        match merged.last_mut() {
            Some(last)
                if last.range.end >= span.range.start && last.style == span.style =>
            {
                last.range.end = last.range.end.max(span.range.end);
            }
            _ => merged.push(span),
        }
    }
    *spans = merged;
}

impl RenderedInline {
    /// 渲染偏移 → 源偏移（相对块首）。越界时钳到两端。
    pub fn source_offset(&self, rendered_index: usize) -> usize {
        match self.source_map.get(rendered_index) {
            Some(&offset) => offset as usize,
            None if rendered_index >= self.source_map.len() => self
                .source_map
                .last()
                .map_or(0, |&last| last as usize + (rendered_index - self.source_map.len() + 1)),
            None => 0,
        }
    }

    /// 源偏移 → 首个来源不早于它的渲染偏移（源偏移落在被剥离的标记上
    /// 时，取其后首个内容字节；`partition_point` 依赖映射单调性）。
    pub fn rendered_offset(&self, source_index: usize) -> usize {
        self.source_map
            .partition_point(|&src| (src as usize) < source_index)
    }
}

fn push_rendered(
    rendered: &mut RenderedInline,
    text: &str,
    source_start: usize,
    style: InlineStyle,
) {
    let start = rendered.text.len();
    rendered.text.push_str(text);
    for i in 0..text.len() {
        rendered.source_map.push((source_start + i) as u32);
    }
    rendered.spans.push(InlineSpan {
        range: start..rendered.text.len(),
        style,
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spans_over(text: &str) -> Vec<(String, InlineStyle)> {
        let (spans, _) = parse_inline(text);
        spans
            .into_iter()
            .map(|span| (text[span.range.clone()].to_string(), span.style))
            .collect()
    }

    #[test]
    fn plain_paragraph_has_single_span() {
        let spans = spans_over("甲乙丙");
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].0, "甲乙丙");
        assert!(!spans[0].1.bold);
    }

    #[test]
    fn strong_emphasis_strike_code() {
        let spans = spans_over("**加粗** 和 *斜体* 和 ~~删除~~ 和 `代码`");
        let find = |needle: &str| {
            spans
                .iter()
                .find(|(t, _)| t == needle)
                .unwrap_or_else(|| panic!("未找到 {needle}"))
                .1
        };
        assert!(find("**加粗**").bold);
        assert!(find("*斜体*").italic);
        assert!(find("~~删除~~").strike);
        assert!(find("`代码`").code);
    }

    #[test]
    fn nested_styles_accumulate() {
        let spans = spans_over("***粗斜***");
        // Start 事件区间覆盖整个元素，重叠跨度由渲染侧做并集；
        // 内容所在跨度必含粗+斜
        assert!(
            spans
                .iter()
                .any(|(text, style)| text.contains("粗斜") && style.bold && style.italic),
            "spans = {spans:?}"
        );
    }

    #[test]
    fn rendered_strips_markers_but_keeps_lines() {
        let (_, rendered) = parse_inline("甲 **粗**\n乙 *斜*");
        assert_eq!(rendered.text, "甲 粗\n乙 斜");
        // 两行 1:1
        assert_eq!(rendered.lines().count(), 2);
        // "粗" 在渲染文本中是粗体
        let bold_span = rendered
            .spans
            .iter()
            .find(|s| &rendered.text[s.range.clone()] == "粗")
            .unwrap();
        assert!(bold_span.style.bold);
    }

    #[test]
    fn rendered_list_item_content() {
        let (_, rendered) = parse_inline("- 甲项");
        assert_eq!(rendered.text, "甲项");
        let (_, rendered) = parse_inline("- [x] 已办");
        assert_eq!(rendered.text, "已办");
    }

    #[test]
    fn rendered_quote_content() {
        let (_, rendered) = parse_inline("> 引言一\n> 引言二");
        assert_eq!(rendered.text, "引言一\n引言二");
        assert_eq!(rendered.lines().count(), 2);
    }

    #[test]
    fn rendered_heading_content() {
        let (_, rendered) = parse_inline("# 标题文字");
        assert_eq!(rendered.text, "标题文字");
    }

    #[test]
    fn soft_break_preserved() {
        let (_, rendered) = parse_inline("第一行\n第二行");
        assert_eq!(rendered.text.lines().count(), 2);
    }

    #[test]
    fn source_map_roundtrip_and_markers() {
        let (_, rendered) = parse_inline("- 甲**乙**丙");
        // 源字节：-=0 空=1 甲=2..5 **=5..7 乙=7..10 **=10..12 丙=12..15
        // 渲染文本 = "甲乙丙"（9 字节），逐字节映射回源
        assert_eq!(rendered.text, "甲乙丙");
        assert_eq!(rendered.source_map.len(), rendered.text.len());
        assert_eq!(rendered.source_offset(0), 2); // "甲" 跳过 "- "
        assert_eq!(rendered.source_offset(3), 7); // "乙" 首字节
        assert_eq!(rendered.source_offset(6), 12); // "丙" 首字节
        // 源偏移落在被剥离的标记上 → 取其后首个内容字节
        assert_eq!(rendered.rendered_offset(0), 0); // "-" → 甲
        assert_eq!(rendered.rendered_offset(1), 0); // " " → 甲
        assert_eq!(rendered.rendered_offset(2), 0); // 甲 自身
        assert_eq!(rendered.rendered_offset(5), 3); // "**" → 乙
        // 软换行映射：渲染行数与源行数 1:1，换行字节映射到源换行位置
        let (_, rendered) = parse_inline("甲一\n甲二");
        assert_eq!(rendered.source_offset(rendered.text.len() / 2), 6); // '\n' 位置
    }

    #[test]
    fn link_text_keeps_style() {
        let (_, rendered) = parse_inline("[文档](https://example.com)");
        assert_eq!(rendered.text, "文档");
        assert!(rendered.spans.iter().any(|s| s.style.link));
    }
}

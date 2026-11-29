//! 行内解析（计划书 4.4："先按行切块、块内再解析 inline"）。
//!
//! pulldown-cmark 驱动，一次解析产出两份结果：
//! * **源码态跨度**：作用于块源文本（含标记字符），供活动块的
//!   "行内语法辅助色"渲染（`**加粗**` 整体加粗、行内代码等宽等）
//! * **渲染态内容**：剥离块级与行内标记后的文本（保留软换行，行数
//!   与源文本 1:1，供非活动块的渲染态绘制）及其样式跨度
//!
//! 已覆盖：粗体/斜体/删除线/行内代码/高亮（`==..==`）/行内数学/链接与
//! 裸 URL/脚注/Wiki 双链（`[[..]]`）/图片；表格由块级解析处理。代码块
//! 整体始终源码态，调用方不对其使用渲染态结果。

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
    pub highlight: bool,
    pub math: bool,
}

impl InlineStyle {
    fn push_style(&self, extra: InlineStyle) -> InlineStyle {
        InlineStyle {
            bold: self.bold || extra.bold,
            italic: self.italic || extra.italic,
            strike: self.strike || extra.strike,
            code: self.code || extra.code,
            link: self.link || extra.link,
            highlight: self.highlight || extra.highlight,
            math: self.math || extra.math,
        }
    }
}

const BOLD: InlineStyle = InlineStyle {
    bold: true,
    italic: false,
    strike: false,
    code: false,
    link: false,
    highlight: false,
    math: false,
};
const ITALIC: InlineStyle = InlineStyle {
    bold: false,
    italic: true,
    strike: false,
    code: false,
    link: false,
    highlight: false,
    math: false,
};
const STRIKE: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: true,
    code: false,
    link: false,
    highlight: false,
    math: false,
};
const LINK: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: false,
    link: true,
    highlight: false,
    math: false,
};
const CODE: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: true,
    link: false,
    highlight: false,
    math: false,
};
const HIGHLIGHT: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: false,
    link: false,
    highlight: true,
    math: false,
};
const MATH: InlineStyle = InlineStyle {
    bold: false,
    italic: false,
    strike: false,
    code: false,
    link: false,
    highlight: false,
    math: true,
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
    /// 行内公式跨度（区间相对 `text`，对应原始 LaTeX 源码）。
    pub inline_maths: Vec<(Range<usize>, String)>,
    /// 行内图片跨度（区间相对 `text`，当前为 alt 文本占位；UI 用同尺寸
    /// 占位替换后原地绘制图片，与行内公式同一管线）。
    pub inline_images: Vec<(Range<usize>, String)>,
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
    // 行内图片栈：(url, alt 文本在渲染文本中的起始字节)。End(Image) 时收口
    let mut image_stack: Vec<(String, usize)> = Vec::new();

    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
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
                Tag::Image { dest_url, .. } => {
                    // 图片语法整体按链接色高亮；渲染态 alt 文本作为图片未加载时的兜底显示。
                    // 行内图片显示高度受行高约束，尺寸标注（=WxH）不适用于行内，剥离还原纯 url
                    stack.push(stack.last().unwrap().push_style(LINK));
                    source_spans.push(InlineSpan {
                        range: range.clone(),
                        style: *stack.last().unwrap(),
                    });
                    let (clean_url, _) = crate::parser::split_image_size(&dest_url);
                    image_stack.push((clean_url, rendered.text.len()));
                }
                _ => {}
            },
            Event::End(TagEnd::Image) => {
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style: *stack.last().unwrap(),
                });
                if stack.len() > 1 {
                    stack.pop();
                }
                if let Some((url, start)) = image_stack.pop() {
                    let start = start.min(rendered.text.len());
                    let end = rendered.text.len();
                    if end == start {
                        // 空 alt：占一个 NBSP，保证图片有可绘制/可点击的落点
                        let style = *stack.last().unwrap();
                        let nb_start = rendered.text.len();
                        rendered.text.push('\u{00A0}');
                        rendered.source_map.push(range.start as u32);
                        rendered.spans.push(InlineSpan {
                            range: nb_start..rendered.text.len(),
                            style,
                        });
                        rendered
                            .inline_images
                            .push((nb_start..rendered.text.len(), url));
                    } else {
                        rendered.inline_images.push((start..end, url));
                    }
                }
            }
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
                let base_style = *stack.last().unwrap();
                if base_style.link || base_style.code {
                    source_spans.push(InlineSpan {
                        range: range.clone(),
                        style: base_style,
                    });
                    push_rendered(&mut rendered, &t, range.start, base_style);
                } else {
                    emit_text_with_highlights_and_urls(
                        &mut source_spans,
                        &mut rendered,
                        &t,
                        range.start,
                        base_style,
                    );
                }
            }
            Event::FootnoteReference(label) => {
                let style = stack.last().unwrap().push_style(LINK);
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style,
                });
                let display = format!("[^{label}]");
                push_rendered(&mut rendered, &display, range.start, style);
            }
            Event::Code(t) => {
                let style = stack.last().unwrap().push_style(CODE);
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style,
                });
                push_rendered(&mut rendered, &t, range.start, style);
            }
            Event::InlineMath(ref t) | Event::DisplayMath(ref t) => {
                let is_inline = matches!(event, Event::InlineMath(_));
                let style = stack.last().unwrap().push_style(MATH);
                source_spans.push(InlineSpan {
                    range: range.clone(),
                    style,
                });
                let r_start = rendered.text.len();
                push_rendered(&mut rendered, t, range.start, style);
                if is_inline && !t.contains('\n') && !t.trim().is_empty() {
                    rendered
                        .inline_maths
                        .push((r_start..rendered.text.len(), t.to_string()));
                }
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

    // 全块级别叠加 Wiki 双链 `[[目标]]`（跨越 pulldown-cmark 对 `[` 的分段事件），避开已有代码/链接
    for (wiki_range, _) in scan_wiki_links(text) {
        let overlaps_protected = source_spans.iter().any(|s| {
            (s.style.code || s.style.link)
                && s.range.start < wiki_range.end
                && s.range.end > wiki_range.start
        });
        if overlaps_protected {
            continue;
        }
        source_spans.push(InlineSpan {
            range: wiki_range.clone(),
            style: LINK,
        });
        let r_start = rendered.rendered_offset(wiki_range.start);
        let r_end = rendered.rendered_offset(wiki_range.end);
        if r_start < r_end {
            rendered.spans.push(InlineSpan {
                range: r_start..r_end,
                style: LINK,
            });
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
            Some(last) if last.range.end >= span.range.start && last.style == span.style => {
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
            None if rendered_index >= self.source_map.len() => {
                self.source_map.last().map_or(0, |&last| {
                    last as usize + (rendered_index - self.source_map.len() + 1)
                })
            }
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

/// 拆分普通文本中的裸链接 `http(s)://...` 并写入源码与渲染跨度。
fn emit_plain_with_bare_urls(
    source_spans: &mut Vec<InlineSpan>,
    rendered: &mut RenderedInline,
    segment: &str,
    source_offset: usize,
    base_style: InlineStyle,
) {
    if segment.is_empty() {
        return;
    }
    let urls = scan_bare_urls(segment);
    if urls.is_empty() {
        source_spans.push(InlineSpan {
            range: source_offset..source_offset + segment.len(),
            style: base_style,
        });
        push_rendered(rendered, segment, source_offset, base_style);
        return;
    }
    let mut pos = 0usize;
    for url_range in urls {
        if url_range.start > pos {
            source_spans.push(InlineSpan {
                range: source_offset + pos..source_offset + url_range.start,
                style: base_style,
            });
            push_rendered(
                rendered,
                &segment[pos..url_range.start],
                source_offset + pos,
                base_style,
            );
        }
        let link_style = base_style.push_style(LINK);
        source_spans.push(InlineSpan {
            range: source_offset + url_range.start..source_offset + url_range.end,
            style: link_style,
        });
        push_rendered(
            rendered,
            &segment[url_range.clone()],
            source_offset + url_range.start,
            link_style,
        );
        pos = url_range.end;
    }
    if pos < segment.len() {
        source_spans.push(InlineSpan {
            range: source_offset + pos..source_offset + segment.len(),
            style: base_style,
        });
        push_rendered(rendered, &segment[pos..], source_offset + pos, base_style);
    }
}

/// 拆分普通文本中的 `==高亮==` 与裸链接，源码态保留标记着色，渲染态剥离 `==` 并精准映射源偏移。
fn emit_text_with_highlights_and_urls(
    source_spans: &mut Vec<InlineSpan>,
    rendered: &mut RenderedInline,
    text: &str,
    source_offset: usize,
    base_style: InlineStyle,
) {
    let highlights = scan_highlights(text);
    if highlights.is_empty() {
        emit_plain_with_bare_urls(source_spans, rendered, text, source_offset, base_style);
        return;
    }
    let mut pos = 0usize;
    for (full, inner) in highlights {
        if full.start > pos {
            emit_plain_with_bare_urls(
                source_spans,
                rendered,
                &text[pos..full.start],
                source_offset + pos,
                base_style,
            );
        }
        let hl_style = base_style.push_style(HIGHLIGHT);
        source_spans.push(InlineSpan {
            range: source_offset + full.start..source_offset + full.end,
            style: hl_style,
        });
        push_rendered(
            rendered,
            &text[inner.clone()],
            source_offset + inner.start,
            hl_style,
        );
        pos = full.end;
    }
    if pos < text.len() {
        emit_plain_with_bare_urls(
            source_spans,
            rendered,
            &text[pos..],
            source_offset + pos,
            base_style,
        );
    }
}

/// 扫描成对的 `==高亮文本==` 标记（排除空内容、换行与连续三个及以上 `=`），返回 `(含标记总区间, 内部文本区间)`。
fn scan_highlights(text: &str) -> Vec<(Range<usize>, Range<usize>)> {
    let mut out = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i + 4 <= bytes.len() {
        if bytes[i] == b'=' && bytes[i + 1] == b'=' {
            if (i > 0 && bytes[i - 1] == b'=') || bytes.get(i + 2) == Some(&b'=') {
                while i < bytes.len() && bytes[i] == b'=' {
                    i += 1;
                }
                continue;
            }
            let inner_start = i + 2;
            let mut j = inner_start;
            let mut found = None;
            while j + 1 < bytes.len() {
                if bytes[j] == b'\n' || bytes[j] == b'\r' {
                    break;
                }
                if bytes[j] == b'=' && bytes[j + 1] == b'=' {
                    if bytes.get(j + 2) != Some(&b'=') && j > inner_start {
                        found = Some((inner_start..j, j + 2));
                    }
                    break;
                }
                j += 1;
            }
            if let Some((inner, end)) = found {
                out.push((i..end, inner));
                i = end;
                continue;
            }
            i = inner_start;
        } else {
            i += 1;
        }
    }
    out
}

/// 扫描普通文本中的裸露 `http://` / `https://` URL 区间。
fn scan_bare_urls(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(rel) = text[i..]
        .find("http://")
        .or_else(|| text[i..].find("https://"))
    {
        let mut start = i + rel;
        // 两种协议同段出现时取更靠前者
        if let (Some(a), Some(b)) = (text[i..].find("http://"), text[i..].find("https://")) {
            start = i + a.min(b);
        }
        let scheme_len = if text[start..].starts_with("https://") {
            8
        } else {
            7
        };
        let mut end = start + scheme_len;
        while end < text.len() {
            let ch = text[end..].chars().next().unwrap();
            if !ch.is_ascii_graphic() || matches!(ch, '<' | '>' | '"' | '\'' | '`') {
                break;
            }
            end += ch.len_utf8();
        }
        // 剥离尾部常见 ASCII 标点（如句末括号/逗号/句号）
        while end > start + scheme_len {
            let last = text[..end].chars().next_back().unwrap();
            let trim_char = match last {
                '.' | ',' | ';' | ':' | '!' | '?' | ']' => true,
                ')' => {
                    let opens = text[start..end].matches('(').count();
                    let closes = text[start..end].matches(')').count();
                    closes > opens
                }
                _ => false,
            };
            if trim_char {
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        if end > start + scheme_len {
            out.push(start..end);
        }
        i = end.max(start + 1);
    }
    out
}

/// 扫描普通文本中的 Wiki 双链 `[[目标]]` / `[[目标|显示文本]]` 区间与目标名。
pub fn scan_wiki_links(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while let Some(rel) = text[i..].find("[[") {
        let start = i + rel;
        let inner_start = start + 2;
        if let Some(close_rel) = text[inner_start..].find("]]") {
            let inner = &text[inner_start..inner_start + close_rel];
            if !inner.is_empty()
                && !inner.contains('[')
                && !inner.contains('\n')
                && !inner.contains('\r')
            {
                let target = inner.split('|').next().unwrap_or(inner).trim();
                if !target.is_empty() {
                    let end = inner_start + close_rel + 2;
                    out.push((start..end, target.to_string()));
                    i = end;
                    continue;
                }
            }
        }
        i = inner_start;
    }
    out
}

/// 查找块文本中覆盖给定源字节偏移 `byte_offset` 的超链接 URL（支持 Markdown 链接、裸 URL 与 `wiki:` 双链）。
pub fn link_url_at(text: &str, byte_offset: usize) -> Option<String> {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let mut in_link = false;
    let mut protected: Vec<Range<usize>> = Vec::new();
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        match event {
            Event::Start(Tag::Link { dest_url, .. }) => {
                in_link = true;
                protected.push(range.clone());
                if byte_offset >= range.start && byte_offset <= range.end {
                    return Some(dest_url.to_string());
                }
            }
            Event::End(TagEnd::Link) => in_link = false,
            Event::Code(_) | Event::InlineMath(_) | Event::DisplayMath(_) => {
                protected.push(range);
            }
            Event::Text(t) if !in_link => {
                for url_range in scan_bare_urls(&t) {
                    let abs_start = range.start + url_range.start;
                    let abs_end = range.start + url_range.end;
                    if byte_offset >= abs_start && byte_offset <= abs_end {
                        return Some(t[url_range].to_string());
                    }
                }
            }
            _ => {}
        }
    }
    for (wiki_range, target) in scan_wiki_links(text) {
        if protected
            .iter()
            .any(|p| p.start < wiki_range.end && p.end > wiki_range.start)
        {
            continue;
        }
        if byte_offset >= wiki_range.start && byte_offset <= wiki_range.end {
            return Some(format!("wiki:{target}"));
        }
    }
    None
}

/// 查找块文本中覆盖给定源字节偏移 `byte_offset` 的行内数学公式 `(源字节区间, LaTeX 内容)`。
pub fn inline_math_at(text: &str, byte_offset: usize) -> Option<(Range<usize>, String)> {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        if let Event::InlineMath(t) = event
            && byte_offset >= range.start
            && byte_offset <= range.end
        {
            return Some((range, t.to_string()));
        }
    }
    None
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
    fn inline_image_records_range_and_url() {
        // 行内图片：渲染文本保留 alt 作为兜底，区间与 url 记录到 inline_images
        let (_, rendered) = parse_inline("前文 ![截图](assets/pic.png) 后文");
        assert_eq!(rendered.text, "前文 截图 后文");
        assert_eq!(rendered.inline_images.len(), 1);
        let (range, url) = &rendered.inline_images[0];
        assert_eq!(url, "assets/pic.png");
        assert_eq!(&rendered.text[range.clone()], "截图");
        // 区间内字节可映射回源 alt 起点（"!" 之后）
        let mapped = rendered.source_offset(range.start);
        assert!(rendered.text.is_empty() || mapped > 0);
    }

    #[test]
    fn inline_image_empty_alt_uses_nbsp_placeholder() {
        let (_, rendered) = parse_inline("看 ![](x.png) 图");
        assert_eq!(rendered.inline_images.len(), 1);
        let (range, url) = &rendered.inline_images[0];
        assert_eq!(url, "x.png");
        assert_eq!(&rendered.text[range.clone()], "\u{00A0}");
    }

    #[test]
    fn inline_images_and_maths_coexist() {
        let (_, rendered) = parse_inline("![图](a.png) 与 $x^2$ 同段");
        assert_eq!(rendered.inline_images.len(), 1);
        assert_eq!(rendered.inline_maths.len(), 1);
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
        assert_eq!(
            link_url_at("访问 [文档](https://example.com) 获取详情", 8),
            Some("https://example.com".to_string())
        );
        assert_eq!(
            link_url_at("访问 [文档](https://example.com) 获取详情", 0),
            None
        );
    }

    #[test]
    fn inline_math_renders_cleanly() {
        let (src_spans, rendered) = parse_inline("公式 $x^2 + y^2$ 成立");
        assert!(rendered.text.contains("x^2 + y^2"));
        assert!(!rendered.text.contains('$'));
        assert!(src_spans.iter().any(|s| s.style.math));
        assert_eq!(rendered.inline_maths.len(), 1);
        assert_eq!(rendered.inline_maths[0].1, "x^2 + y^2");
        assert_eq!(
            &rendered.text[rendered.inline_maths[0].0.clone()],
            "x^2 + y^2"
        );
        assert_eq!(
            inline_math_at("计算 $x^2 + y^2$ 的值", 9).map(|(_, f)| f),
            Some("x^2 + y^2".to_string())
        );
        assert_eq!(inline_math_at("计算 $x^2 + y^2$ 的值", 0), None);
    }

    #[test]
    fn bare_urls_and_footnotes_are_detected() {
        let line = "参考 https://rust-lang.org/，以及注脚[^note1]。";
        let (src_spans, rendered) = parse_inline(line);
        assert!(
            src_spans
                .iter()
                .any(|s| s.style.link && &line[s.range.clone()] == "https://rust-lang.org/")
        );
        assert!(
            rendered.spans.iter().any(
                |s| s.style.link && &rendered.text[s.range.clone()] == "https://rust-lang.org/"
            )
        );
        assert_eq!(
            link_url_at(line, "参考 https://".len()),
            Some("https://rust-lang.org/".to_string())
        );
        assert!(rendered.text.contains("[^note1]"));
    }

    #[test]
    fn wiki_links_are_styled_and_clickable() {
        let (_, rendered) =
            parse_inline("见[这里](https://a.com)或[[设计笔记]]和[[路径/备忘|别名]]。");
        assert!(rendered.spans.iter().any(|s| s.style.link));
        assert_eq!(
            link_url_at(
                "参考 [[设计笔记]] 和 [[路径/备忘|别名]]",
                "参考 [[".len() + 2
            ),
            Some("wiki:设计笔记".to_string())
        );
        let alias_off = "参考 [[设计笔记]] 和 [[路径/".len();
        assert_eq!(
            link_url_at("参考 [[设计笔记]] 和 [[路径/备忘|别名]]", alias_off),
            Some("wiki:路径/备忘".to_string())
        );
    }

    #[test]
    fn highlight_markup_strips_markers_and_maps_offsets() {
        let src = "普通 ==关键词== 与 `==非高亮代码==`";
        let (src_spans, rendered) = parse_inline(src);
        assert_eq!(rendered.text, "普通 关键词 与 ==非高亮代码==");
        let hl_src = src_spans.iter().find(|s| s.style.highlight).unwrap();
        assert_eq!(&src[hl_src.range.clone()], "==关键词==");
        let hl_ren = rendered.spans.iter().find(|s| s.style.highlight).unwrap();
        assert_eq!(&rendered.text[hl_ren.range.clone()], "关键词");
        assert!(
            !rendered
                .spans
                .iter()
                .any(|s| s.style.code && s.style.highlight)
        );
    }
}

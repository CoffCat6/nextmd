//! 块级 Markdown 解析器（计划书 4.4：先按行切块，行内解析在 M1 后半接入 pulldown-cmark）。
//!
//! 输入全文文本，输出块列表：`(字节区间, BlockKind)`。区间外的文本只有
//! 块与块之间的分隔换行/空行。规则为简化版 CommonMark（P0 范围）：
//!
//! * ATX 标题、围栏代码块（``` / ~~~，含语言信息串）、分割线
//! * 引用（连续 `>` 行合为一块）、列表项（无序/有序/任务，每行一项）
//! * 段落（连续非空、非特殊行合为一块；空行结束段落）
//!
//! 简化项：列表项与引用在块模型里是扁平的——没有 List 容器聚合，`Quote` 是
//! 单个扁平块、不表达嵌套层级（渲染层按每行的 `>` 个数折算深度）；列表缩进
//! 深度由 `ListItem { depth }` 按绝对缩进折算。Setext 标题、HTML 块、
//! 多行列表项与缩进代码块已支持。

use std::ops::Range;

use crate::block::{BlockKind, ImageSize, ListMarker, TableAlignment};

/// 解析全文为块列表。区间按字节计，升序且互不重叠。
pub fn parse_blocks(text: &str) -> Vec<(Range<usize>, BlockKind)> {
    let mut blocks: Vec<(Range<usize>, BlockKind)> = Vec::new();
    let mut open: Option<(usize, BlockKind)> = None;
    let mut open_fence: Option<(char, usize)> = None;
    let mut open_html: Option<HtmlBlockEnd> = None;

    // YAML frontmatter 只在文档最开头生效（Jekyll/Hugo/Obsidian 约定）。
    // 未闭合时**不**认作 frontmatter：退回原行为（`---` → 分割线 + Setext），
    // 避免把整篇文档吞进一个块。
    let mut scan_from = 0usize;
    if let Some(fm_end) = frontmatter_end(text) {
        blocks.push((0..fm_end, BlockKind::Frontmatter));
        if fm_end >= text.len() {
            return blocks;
        }
        scan_from = fm_end + 1;
    }

    let mut line_start = scan_from;
    loop {
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |pos| line_start + pos);
        let line = &text[line_start..line_end];

        // 围栏代码块内：一切行都是内容，只识别匹配的同字符且不少于开启长度的围栏关闭。
        // 注意：缩进代码块（open_fence 为 None）不走这条快速路径——它的续行
        // 要看缩进，遇到非缩进行就要结束。
        if open_fence.is_some()
            && let Some((_, BlockKind::CodeBlock { .. })) = &open
        {
            if is_closing_fence_matching(line, open_fence) {
                close_open(&mut blocks, &mut open, line_end);
                open_fence = None;
            }
            if line_end == text.len() {
                break;
            }
            line_start = line_end + 1;
            continue;
        }

        // 数学公式块内：等待独立 `$$` 关闭行
        if let Some((_, BlockKind::MathBlock)) = &open {
            if is_closing_math(line) {
                close_open(&mut blocks, &mut open, line_end);
            }
            if line_end == text.len() {
                break;
            }
            line_start = line_end + 1;
            continue;
        }

        // HTML 块内（CommonMark type 1–7）
        if let (Some((_, BlockKind::HtmlBlock)), Some(cond)) = (&open, open_html) {
            if cond == HtmlBlockEnd::BlankLine {
                if line.trim_matches([' ', '\t']).is_empty() {
                    close_before(&mut blocks, &mut open, line_start);
                    open_html = None;
                } else {
                    if line_end == text.len() {
                        break;
                    }
                    line_start = line_end + 1;
                    continue;
                }
            } else {
                if html_end_matches_line(line, cond) {
                    close_open(&mut blocks, &mut open, line_end);
                    open_html = None;
                }
                if line_end == text.len() {
                    break;
                }
                line_start = line_end + 1;
                continue;
            }
        }

        // 只裁行首：行尾空白不能参与分类（"- " 是空列表项，不是 "-"）
        let trimmed = line.trim_start_matches([' ', '\t']);
        let indent = line.len() - trimmed.len();
        // 缩进按「列」算而非字符数：Tab 推进到下一个 4 的倍数（CommonMark 语义）。
        let indent_cols = leading_indent_cols(line);
        let can_interrupt_para = !matches!(
            &open,
            Some((_, BlockKind::Paragraph | BlockKind::FootnoteDef { .. }))
        );

        if trimmed.is_empty() {
            // 空行：结束段落等开着的块，自身不产生块。
            // 缩进代码块例外——空行是其内容的一部分，由下面的分支处理。
            if !matches!(&open, Some((_, BlockKind::CodeBlock { info: None }))) {
                close_before(&mut blocks, &mut open, line_start);
            }
        } else if indent >= 4 && matches!(&open, Some((_, BlockKind::FootnoteDef { .. }))) {
            // 脚注定义内的缩进续行归入同一脚注块
        } else if indent_cols >= 4
            && (matches!(&open, Some((_, BlockKind::CodeBlock { info: None })))
                || can_start_indented_code(&open, blocks.last().map(|(_, k)| k)))
        {
            // 缩进代码块：4 列及以上缩进即代码（CommonMark 规则）。
            // 必须排在标题/分割线之前——缩进的 `# foo` 是代码，不是标题。
            // 已开启则继续并入（不重新 close/open，避免块被切成多段）。
            if !matches!(&open, Some((_, BlockKind::CodeBlock { info: None }))) {
                close_before(&mut blocks, &mut open, line_start);
                open = Some((line_start, BlockKind::CodeBlock { info: None }));
            }
        } else if let Some(level) = setext_heading_level(trimmed)
            && matches!(&open, Some((_, BlockKind::Paragraph)))
        {
            // Setext 标题：紧接在段落后的 === / --- 行将整段升级为 H1 / H2
            let (start, _) = open.take().unwrap();
            blocks.push((start..line_end, BlockKind::Heading { level }));
        } else if let Some(level) = heading_level(trimmed) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::Heading { level }));
        } else if is_thematic_break(trimmed) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::ThematicBreak));
        } else if is_single_line_math(trimmed) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::MathBlock));
        } else if is_opening_math(trimmed, indent) {
            close_before(&mut blocks, &mut open, line_start);
            open = Some((line_start, BlockKind::MathBlock));
        } else if let Some((fence_char, fence_len, info)) = parse_fence_open(trimmed, indent) {
            close_before(&mut blocks, &mut open, line_start);
            open_fence = Some((fence_char, fence_len));
            open = Some((
                line_start,
                BlockKind::CodeBlock {
                    info: (!info.is_empty()).then(|| info.to_string()),
                },
            ));
        } else if let Some(end_cond) = parse_html_block_open(trimmed, indent, can_interrupt_para) {
            close_before(&mut blocks, &mut open, line_start);
            if end_cond != HtmlBlockEnd::BlankLine && html_end_matches_line(trimmed, end_cond) {
                blocks.push((line_start..line_end, BlockKind::HtmlBlock));
            } else {
                open_html = Some(end_cond);
                open = Some((line_start, BlockKind::HtmlBlock));
            }
        } else if trimmed.starts_with('|') && is_table_delimiter(trimmed) && line_start > 0 {
            // 表格：前一行是表头（含 |），当前行是分隔行 → 回溯收编全部行
            let header_start = prev_line_start(text, line_start);
            if header_line_is_table(text[header_start..line_start].trim_end_matches('\n')) {
                // 开着的块若只覆盖表头行（表头曾被当段落开启）→ 吸收进表格；
                // 否则在表头之前关闭
                if let Some((start, kind)) = open.take()
                    && start < header_start
                {
                    blocks.push((start..header_start.saturating_sub(1), kind));
                }
                open = None;
                let table_start = header_start;
                let mut table_end = line_end;
                line_start = advance_after_delimiter(text, line_end + 1, &mut table_end);
                blocks.push((
                    table_start..table_end,
                    BlockKind::Table {
                        alignments: parse_alignments(trimmed),
                    },
                ));
                // continue 前需保持 line_start 已推进；下轮循环按新行解析
                if line_start >= text.len() {
                    break;
                }
                continue;
            } else {
                open_paragraph_or_extend(&mut blocks, &mut open, line_start);
                if line_end == text.len() {
                    break;
                }
                line_start = line_end + 1;
                continue;
            }
        } else if trimmed.starts_with('>') {
            match &open {
                Some((_, BlockKind::Quote)) => {}
                _ => {
                    close_before(&mut blocks, &mut open, line_start);
                    open = Some((line_start, BlockKind::Quote));
                }
            }
        } else if let Some((marker, depth, _)) = list_item_prefix(line) {
            close_before(&mut blocks, &mut open, line_start);
            // 列表项是**多行开放块**：后续不构成新块的行（普通文本、缩进续行）
            // 归属于同一项。CommonMark 明确规定 `- foo` + `bar` 与
            // `- foo` + `  bar` 都是同一项的两行（与 Typora 行为一致）。
            open = Some((line_start, BlockKind::ListItem { marker, depth }));
        } else if let Some(label) = parse_footnote_def(trimmed, indent) {
            close_before(&mut blocks, &mut open, line_start);
            open = Some((line_start, BlockKind::FootnoteDef { label }));
        } else if can_interrupt_para && is_link_def(trimmed, indent) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::LinkDef));
        } else if is_toc_marker(trimmed) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::Toc));
        } else if let Some((alt, url, size)) = standalone_image(trimmed) {
            close_before(&mut blocks, &mut open, line_start);
            blocks.push((line_start..line_end, BlockKind::Image { alt, url, size }));
        } else {
            open_paragraph_or_extend(&mut blocks, &mut open, line_start);
        }

        if line_end == text.len() {
            break;
        }
        line_start = line_end + 1;
    }

    close_open(&mut blocks, &mut open, text.len());
    blocks
}

/// 单块分类：给定一段块文本，返回其类型（增量重解析用）。
pub fn block_kind_of(text: &str) -> BlockKind {
    parse_blocks(text)
        .into_iter()
        .next()
        .map(|(_, kind)| kind)
        .unwrap_or(BlockKind::Paragraph)
}

/// 行首缩进的**列数**：空格记 1 列，Tab 推进到下一个 4 的倍数。
pub fn leading_indent_cols(line: &str) -> usize {
    let mut cols = 0usize;
    for ch in line.chars() {
        match ch {
            ' ' => cols += 1,
            '\t' => cols += 4 - (cols % 4),
            _ => break,
        }
    }
    cols
}

/// 缩进代码块能否在当前上下文**开启**。
///
/// 段落与列表项内部的缩进是续行/嵌套，不是代码块；其余情况（文档开头、
/// 空行之后、其他块之后）缩进 4 列即开启代码块。
fn can_start_indented_code(
    open: &Option<(usize, BlockKind)>,
    previous: Option<&BlockKind>,
) -> bool {
    let _ = previous;
    !matches!(
        open,
        Some((
            _,
            BlockKind::Paragraph | BlockKind::ListItem { .. } | BlockKind::FootnoteDef { .. }
        ))
    )
}

/// 关闭在 end 之前开启的块。
fn close_open(
    blocks: &mut Vec<(Range<usize>, BlockKind)>,
    open: &mut Option<(usize, BlockKind)>,
    end: usize,
) {
    if let Some((start, kind)) = open.take() {
        blocks.push((start..end, kind));
    }
}

/// 关闭在当前行行首之前开启的块：块尾 = 前一行换行符之前。
fn close_before(
    blocks: &mut Vec<(Range<usize>, BlockKind)>,
    open: &mut Option<(usize, BlockKind)>,
    line_start: usize,
) {
    close_open(blocks, open, line_start.saturating_sub(1));
}

/// 普通行：延续段落/脚注定义或开启新段落。
fn open_paragraph_or_extend(
    blocks: &mut Vec<(Range<usize>, BlockKind)>,
    open: &mut Option<(usize, BlockKind)>,
    line_start: usize,
) {
    // 段落与脚注定义可跨行延续；列表项同样延续（多行项），
    // 这样 `- 第一行` + `  续行` 不会被拆成两个块。
    // 其余块（含缩进代码块）在此关闭——普通行是段落，不是它们的延续。
    if !matches!(
        &open,
        Some((
            _,
            BlockKind::Paragraph | BlockKind::FootnoteDef { .. } | BlockKind::ListItem { .. }
        ))
    ) {
        close_before(blocks, open, line_start);
        *open = Some((line_start, BlockKind::Paragraph));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HtmlBlockEnd {
    ClosingTag(&'static str),
    Comment,
    ProcessingInstr,
    Declaration,
    Cdata,
    BlankLine,
}

const HTML_TYPE6_TAGS: &[&str] = &[
    "address",
    "article",
    "aside",
    "base",
    "basefont",
    "blockquote",
    "body",
    "caption",
    "center",
    "col",
    "colgroup",
    "dd",
    "details",
    "dialog",
    "dir",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "frame",
    "frameset",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hr",
    "html",
    "iframe",
    "legend",
    "li",
    "link",
    "main",
    "menu",
    "menuitem",
    "nav",
    "noframes",
    "ol",
    "optgroup",
    "option",
    "p",
    "param",
    "search",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "title",
    "tr",
    "track",
    "ul",
];

fn parse_html_block_open(
    trimmed: &str,
    indent: usize,
    can_interrupt_para: bool,
) -> Option<HtmlBlockEnd> {
    if indent > 3 || !trimmed.starts_with('<') {
        return None;
    }
    if trimmed.starts_with("<!--") {
        return Some(HtmlBlockEnd::Comment);
    }
    if trimmed.starts_with("<?") {
        return Some(HtmlBlockEnd::ProcessingInstr);
    }
    if trimmed.starts_with("<![CDATA[") {
        return Some(HtmlBlockEnd::Cdata);
    }
    if trimmed
        .strip_prefix("<!")
        .is_some_and(|r| r.as_bytes().first().is_some_and(u8::is_ascii_uppercase))
    {
        return Some(HtmlBlockEnd::Declaration);
    }

    let after_lt = trimmed[1..].strip_prefix('/').unwrap_or(&trimmed[1..]);
    let name_len = after_lt
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'-')
        .count();
    if name_len == 0 {
        return None;
    }
    let name = &after_lt[..name_len];
    let rest = &after_lt[name_len..];
    let valid_boundary =
        rest.is_empty() || rest.starts_with([' ', '\t', '>']) || rest.starts_with("/>");
    if !valid_boundary {
        return None;
    }

    // Type 1: <pre>/<script>/<style>/<textarea> 开启标签（非闭合标签 `</...>`）
    if !trimmed[1..].starts_with('/') {
        let lower = name.to_ascii_lowercase();
        let closing = match lower.as_str() {
            "pre" => Some("</pre>"),
            "script" => Some("</script>"),
            "style" => Some("</style>"),
            "textarea" => Some("</textarea>"),
            _ => None,
        };
        if let Some(tag) = closing {
            return Some(HtmlBlockEnd::ClosingTag(tag));
        }
    }

    // Type 6: CommonMark 标准块级标签
    if HTML_TYPE6_TAGS.iter().any(|t| t.eq_ignore_ascii_case(name)) {
        return Some(HtmlBlockEnd::BlankLine);
    }

    // Type 7: 独立成行的完整开/闭 HTML 标签（不可打断段落；排除 autolink）
    if can_interrupt_para && name.as_bytes()[0].is_ascii_alphabetic() {
        let line_trimmed = trimmed.trim_end_matches([' ', '\t']);
        if let Some(inside) = line_trimmed
            .strip_prefix('<')
            .and_then(|s| s.strip_suffix('>'))
            && !inside.contains('<')
            && !inside.contains("://")
        {
            return Some(HtmlBlockEnd::BlankLine);
        }
    }
    None
}

fn html_end_matches_line(line: &str, cond: HtmlBlockEnd) -> bool {
    match cond {
        HtmlBlockEnd::ClosingTag(tag) => line.to_ascii_lowercase().contains(tag),
        HtmlBlockEnd::Comment => line.contains("-->"),
        HtmlBlockEnd::ProcessingInstr => line.contains("?>"),
        HtmlBlockEnd::Declaration => line.contains('>'),
        HtmlBlockEnd::Cdata => line.contains("]]>"),
        HtmlBlockEnd::BlankLine => line.trim_matches([' ', '\t']).is_empty(),
    }
}

/// 判断 CommonMark HTML 块是否已在块尾显式闭合（供文档增量重解析用）。
pub fn is_html_block_closed(block_text: &str) -> bool {
    let Some(first) = block_text.split('\n').next() else {
        return true;
    };
    let trimmed = first.trim_start_matches([' ', '\t']);
    let indent = first.len() - trimmed.len();
    let Some(cond) = parse_html_block_open(trimmed, indent, true) else {
        return true;
    };
    match cond {
        HtmlBlockEnd::BlankLine => true,
        _ => block_text
            .split('\n')
            .any(|line| html_end_matches_line(line, cond)),
    }
}

/// YAML frontmatter 的结束位置（闭合行**末字节**，不含其后的换行）。
///
/// 判定（与 Jekyll/Hugo/Obsidian 一致）：
/// * 文档**首个字符**必须是 `-`（前面不允许空行/缩进）；
/// * 首行去掉行尾空白后必须恰好是 `---`；
/// * 向下找到独占一行的 `---` 或 `...`（允许行尾空白）。
///
/// 找不到闭合行返回 `None`——调用方应退回普通解析，不能把全文吞掉。
pub fn frontmatter_end(text: &str) -> Option<usize> {
    let first_end = text.find('\n').unwrap_or(text.len());
    let first = text[..first_end].trim_end_matches([' ', '\t', '\r']);
    if first != "---" {
        return None;
    }
    let mut cursor = if first_end >= text.len() {
        return None;
    } else {
        first_end + 1
    };
    while cursor <= text.len() {
        let line_end = text[cursor..]
            .find('\n')
            .map_or(text.len(), |pos| cursor + pos);
        let line = text[cursor..line_end].trim_end_matches([' ', '\t', '\r']);
        if line == "---" || line == "..." {
            return Some(line_end);
        }
        if line_end >= text.len() {
            return None;
        }
        cursor = line_end + 1;
    }
    None
}

/// 剥掉 frontmatter，返回 `(正文, frontmatter 原文)`。
///
/// 导出层用它把元信息从正文里剔除（HTML/PDF/DOCX 三处各一行），
/// 与块解析共用同一判定，避免「编辑器认、导出不认」的漂移。
pub fn strip_frontmatter(markdown: &str) -> (&str, Option<&str>) {
    match frontmatter_end(markdown) {
        Some(end) => {
            let fm = &markdown[..end];
            let rest = &markdown[(end + 1).min(markdown.len())..];
            (rest, Some(fm))
        }
        None => (markdown, None),
    }
}

/// Footnote 定义头：`[^label]:` 或 `[^label]: 内容`。
fn parse_footnote_def(trimmed: &str, indent: usize) -> Option<String> {
    if indent > 3 {
        return None;
    }
    let rest = trimmed.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    if label.is_empty()
        || label
            .chars()
            .any(|c| c.is_whitespace() || matches!(c, '[' | ']' | '^' | '\\'))
    {
        return None;
    }
    let after = &rest[close + 2..];
    (after.is_empty() || after.starts_with([' ', '\t'])).then(|| label.to_string())
}

/// Link Reference Definition：`[label]: url` 或 `[label]: <url> "title"`。
fn is_link_def(trimmed: &str, indent: usize) -> bool {
    parse_link_def(trimmed, indent).is_some()
}

/// 扫描块文本中的脚注引用 `[^label]`（返回 `(块内字节偏移, label)`）。
///
/// 只做字面扫描，不判断是否有对应定义——定义存在性由 `DocDefs` 判定。
/// 跳过行内代码 `` `...` ``、行内数学 `$...$` 与反斜杠转义，避免把
/// 代码里的 `[^x]` 当成引用。围栏代码块由调用方整块跳过。
pub fn scan_footnote_refs(block_text: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    let bytes = block_text.as_bytes();
    let mut i = 0usize;
    let mut in_code = false;
    let mut in_math = false;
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
            b'$' if !in_code => {
                in_math = !in_math;
                i += 1;
                continue;
            }
            b'[' if !in_code && !in_math => {
                if bytes.get(i + 1) == Some(&b'^')
                    && let Some(rest) = block_text.get(i + 2..)
                    && let Some(close) = rest.find(']')
                {
                    let label = &rest[..close];
                    if !label.is_empty()
                        && !label.contains(['[', ']', '\n', '\r'])
                        && !label.starts_with(' ')
                    {
                        out.push((i, label.to_string()));
                        i += 2 + close + 1;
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

/// 解析链接引用定义 → `(归一化 label, destination, title)`。
///
/// label 按 CommonMark 归一：小写 + 连续空白折叠为单个空格（引用处同样归一，
/// 因此 `[Ref]` 与 `[ref]: url` 能对上）。
pub fn parse_link_def(trimmed: &str, indent: usize) -> Option<(String, String, String)> {
    if indent > 3 || !trimmed.starts_with('[') || trimmed.starts_with("[^") {
        return None;
    }
    let inner = &trimmed[1..];
    let close = inner.find("]:")?;
    let label = &inner[..close];
    if label.trim().is_empty() || label.contains('[') || label.contains(']') {
        return None;
    }
    let after_colon = inner[close + 2..].trim_start_matches([' ', '\t']);
    if after_colon.is_empty() {
        return None;
    }
    let (dest, after_dest) = if let Some(rest) = after_colon.strip_prefix('<') {
        let end = rest.find('>')?;
        if rest[..end].contains('<') {
            return None;
        }
        (&rest[..end], &rest[end + 1..])
    } else {
        let end = after_colon.find([' ', '\t']).unwrap_or(after_colon.len());
        if end == 0 {
            return None;
        }
        (&after_colon[..end], &after_colon[end..])
    };
    let tail = after_dest.trim();
    let title = if tail.is_empty() {
        String::new()
    } else {
        // destination 与 title 之间必须有空白分隔
        if after_dest.len() == after_dest.trim_start_matches([' ', '\t']).len() {
            return None;
        }
        let (open, close_ch) = match tail.chars().next()? {
            '"' => ('"', '"'),
            '\'' => ('\'', '\''),
            '(' => ('(', ')'),
            _ => return None,
        };
        if tail.len() < 2 || !tail.ends_with(close_ch) || !tail.starts_with(open) {
            return None;
        }
        tail[1..tail.len() - 1].to_string()
    };
    Some((normalize_link_label(label), dest.to_string(), title))
}

/// 链接/脚注 label 归一：小写 + 空白折叠（引用处与定义处同一规则）。
pub fn normalize_link_label(label: &str) -> String {
    let mut out = String::with_capacity(label.len());
    let mut last_space = false;
    for ch in label.trim().chars() {
        if ch.is_whitespace() {
            if !last_space {
                out.push(' ');
                last_space = true;
            }
        } else {
            for lc in ch.to_lowercase() {
                out.push(lc);
            }
            last_space = false;
        }
    }
    out
}

/// 扫描文档中的全部行内标签（`#tag`），**跳过代码块 / HTML 块 / 定义块**。
///
/// 返回 `(源码字节偏移, 标签名)`，按出现顺序排列。工作区索引用它建标签面板。
pub fn scan_tags(markdown: &str) -> Vec<(usize, String)> {
    let mut out = Vec::new();
    for (range, kind) in parse_blocks(markdown) {
        // 代码/HTML/链接定义/脚注定义里的 `#` 不是正文标签
        if matches!(
            kind,
            BlockKind::CodeBlock { .. }
                | BlockKind::HtmlBlock
                | BlockKind::LinkDef
                | BlockKind::FootnoteDef { .. }
        ) {
            continue;
        }
        let text = &markdown[range.start..range.end];
        for hit in crate::tags::scan_inline_tags(text) {
            out.push((range.start + hit.range.start, hit.name));
        }
    }
    out
}

/// 脚注定义 → `label`（供文档级定义索引使用；与块解析同一判定）。
pub fn footnote_def_label(block_text: &str) -> Option<String> {
    let first = block_text.lines().next().unwrap_or("");
    let trimmed = first.trim_start_matches([' ', '\t']);
    let indent = first.len() - trimmed.len();
    parse_footnote_def(trimmed, indent)
}

/// GFM 分隔行：只含 |、-、: 与空格，且至少一个分段有 '-'。
fn is_table_delimiter(trimmed: &str) -> bool {
    let segments: Vec<&str> = trimmed
        .split('|')
        .map(|seg| seg.trim())
        .filter(|seg| !seg.is_empty())
        .collect();
    !segments.is_empty()
        && segments.iter().all(|seg| {
            let after_prefix = seg.strip_prefix(':').unwrap_or(seg);
            let body = after_prefix.strip_suffix(':').unwrap_or(after_prefix);
            !body.is_empty() && body.bytes().all(|b| b == b'-')
        })
}

/// 分隔行 → 各列对齐。
fn parse_alignments(trimmed: &str) -> Vec<TableAlignment> {
    trimmed
        .split('|')
        .map(|seg| seg.trim())
        .filter(|seg| !seg.is_empty())
        .map(|seg| match (seg.starts_with(':'), seg.ends_with(':')) {
            (true, true) => TableAlignment::Center,
            (true, false) => TableAlignment::Left,
            (false, true) => TableAlignment::Right,
            (false, false) => TableAlignment::None,
        })
        .collect()
}

/// 前一行行首（line_start 指向当前行首，其前一字符为 '\n'）。
fn prev_line_start(text: &str, line_start: usize) -> usize {
    if line_start == 0 {
        return 0;
    }
    text[..line_start - 1].rfind('\n').map_or(0, |pos| pos + 1)
}

/// 表头行判定：含 '|' 且不是分隔行本身。
fn header_line_is_table(line: &str) -> bool {
    let trimmed = line.trim_start_matches([' ', '\t']);
    trimmed.contains('|') && !is_table_delimiter(trimmed)
}

/// 从分隔行尾推进，收编所有以 '|' 开头的表体行，返回新行首并更新表尾。
fn advance_after_delimiter(text: &str, mut cursor: usize, table_end: &mut usize) -> usize {
    loop {
        if cursor >= text.len() {
            return cursor;
        }
        let line_end = text[cursor..]
            .find('\n')
            .map_or(text.len(), |pos| cursor + pos);
        let line = &text[cursor..line_end];
        if !line.trim_start_matches([' ', '\t']).starts_with('|') {
            return cursor;
        }
        *table_end = line_end;
        if line_end >= text.len() {
            return line_end;
        }
        cursor = line_end + 1;
    }
}

/// 独立图片行：整行恰为 `![alt](url)` 或 `![alt](url =WxH)`。
pub fn standalone_image(trimmed: &str) -> Option<(String, String, Option<ImageSize>)> {
    let rest = trimmed.strip_prefix("![")?;
    let close_alt = rest.find("](")?;
    let alt = &rest[..close_alt];
    let after = &rest[close_alt + 2..];
    let raw_url = after.strip_suffix(')')?.trim();
    // 标准写法 `![替代文字](地址 "标题")`：标题不参与显示与定位，只负责从地址里剔除，
    // 否则整串 `"标题"` 会被当成文件名的一部分、图片加载不出来
    let raw_url = strip_link_title(raw_url);
    let raw_url = unwrap_angle_brackets(raw_url);
    if raw_url.is_empty() {
        return None;
    }
    let (url, size) = split_image_size(&raw_url);
    Some((alt.to_string(), url, size))
}

/// 去掉链接目标末尾可选的标题（`"..."` / `'...'` / `(...)`，与地址之间隔着空白）。
/// 没有标题时原样返回。
pub(crate) fn strip_link_title(raw: &str) -> &str {
    let Some(&last) = raw.as_bytes().last() else {
        return raw;
    };
    let (open, close) = match last {
        b'"' => (b'"', b'"'),
        b'\'' => (b'\'', b'\''),
        b')' => (b'(', b')'),
        _ => return raw,
    };
    // 从后往前找与末尾配对的起始符号；括号标题里的 `)` 要跳过
    let body = &raw[..raw.len() - 1];
    let mut depth = 0usize;
    for (i, c) in body.char_indices().rev() {
        if c as u32 != close as u32 && c as u32 != open as u32 {
            continue;
        }
        if c as u32 == close as u32 {
            if close == open {
                // 同一种引号：被反斜杠转义的不算
                let escaped = body[..i].bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1;
                if escaped {
                    continue;
                }
            } else {
                depth += 1;
                continue;
            }
        }
        if depth > 0 {
            depth -= 1;
            continue;
        }
        let before = &body[..i];
        // 起始符号前面必须先有地址、再隔空白；否则它是地址的一部分
        // （`a(1).png` 里的括号、`"只有地址"` 整串）
        if !before.trim().is_empty() && before.ends_with(char::is_whitespace) {
            return before.trim_end();
        }
        break;
    }
    raw
}

/// `<地址>` 写法：去掉尖括号并还原反斜杠转义（地址里可以有空格）。
/// 括号后面若还有内容（尺寸标注 `=500x300`）接回地址后面；没有尖括号时原样返回。
pub(crate) fn unwrap_angle_brackets(raw: &str) -> String {
    let Some(body) = raw.strip_prefix('<') else {
        return raw.to_string();
    };
    let mut url = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => url.extend(chars.next()),
            '>' => break,
            '<' | '\n' => return raw.to_string(),
            _ => url.push(c),
        }
    }
    url.push_str(chars.as_str());
    url.trim().to_string()
}

/// 定义列表的形状：块内每一行是「术语」还是「定义」。
///
/// 识别 `术语` 后跟若干 `: 定义` 的写法（与 pandoc / pulldown-cmark 的
/// `ENABLE_DEFINITION_LIST` 一致）。要求第一行是术语、后面至少一条定义，
/// 且每一行都是这两类之一——普通段落不会被误判。
pub fn definition_list_shape(text: &str) -> Option<Vec<bool>> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.len() < 2 {
        return None;
    }
    let mut roles = Vec::with_capacity(lines.len());
    let mut definitions = 0usize;
    for (index, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        let is_definition = indent < 4
            && trimmed.starts_with(':')
            && trimmed[1..].starts_with([' ', '\t'])
            && !trimmed[1..].trim().is_empty();
        if is_definition {
            definitions += 1;
            roles.push(false);
        } else if index == 0 && !trimmed.is_empty() {
            // 术语行：不能带缩进（缩进 4 列是代码）
            if line.len() - trimmed.len() >= 4 {
                return None;
            }
            roles.push(true);
        } else if trimmed.is_empty()
            || line.len() - trimmed.len() >= 4
            || trimmed.starts_with('#')
            || trimmed.starts_with('>')
            || trimmed.starts_with('-')
            || trimmed.starts_with('*')
            || trimmed.starts_with('+')
        {
            // 夹了空行、代码、标题、引用或列表：不是一段定义列表
            return None;
        } else {
            // 多行术语：允许术语换行续写
            roles.push(true);
        }
    }
    (definitions > 0 && roles[0]).then_some(roles)
}

/// 单独一行写 `[TOC]`（大小写不限）或 `[目录]` 即为目录块。
pub fn is_toc_marker(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.eq_ignore_ascii_case("[toc]") || trimmed == "[目录]"
}

/// 给图片行改写尺寸标注：在地址后面补上 ` =WxH`（宽高为 `None` 时不写）。
/// `line` 是一整行 `![alt](url ...)`（可带标题与尖括号），返回改写后的整行。
pub fn with_image_size(line: &str, size: ImageSize) -> Option<String> {
    let trimmed_end = line.trim_end();
    let suffix_ws = &line[trimmed_end.len()..];
    let (alt, url, _) = standalone_image(trimmed_end.trim_start())?;
    let indent = &line[..line.len() - line.trim_start().len()];
    // 标注必须带分隔用的 `x`（只给宽是 `=300x`、只给高是 `=x120`），
    // 否则解析时认不出这是尺寸
    let annotation = match (size.width, size.height) {
        (None, None) => String::new(),
        (w, h) => format!(
            "={}x{}",
            w.map(|v| v.to_string()).unwrap_or_default(),
            h.map(|v| v.to_string()).unwrap_or_default()
        ),
    };
    let rewritten = if annotation.is_empty() {
        format!("{indent}![{alt}]({url})")
    } else {
        format!("{indent}![{alt}]({url} {annotation})")
    };
    Some(format!("{rewritten}{suffix_ws}"))
}

/// 解析图片 URL 尾部的尺寸标注（Typora 语法）：`pic.png =500x300` / `=500x` / `=x300`。
/// 返回（清理后的 url, 尺寸）。候选串必须匹配 `数字x数字`（至少一侧有数字且含
/// 分隔 x），避免把 `pic.png?w=500` 这类查询串误判为尺寸。
pub fn split_image_size(url: &str) -> (String, Option<ImageSize>) {
    let trimmed = url.trim_end();
    let Some(eq) = trimmed.rfind('=') else {
        return (url.to_string(), None);
    };
    let candidate = trimmed[eq + 1..].trim();
    let Some((w_str, h_str)) = candidate.split_once('x') else {
        return (url.to_string(), None);
    };
    let (w_str, h_str) = (w_str.trim(), h_str.trim());
    let width = (!w_str.is_empty())
        .then(|| w_str.parse::<u32>().ok())
        .flatten();
    let height = (!h_str.is_empty())
        .then(|| h_str.parse::<u32>().ok())
        .flatten();
    let has_digits = !w_str.is_empty() || !h_str.is_empty();
    if !has_digits || (width.is_none() && height.is_none()) {
        return (url.to_string(), None);
    }
    // '=' 前须为空白（`url =WxH`）或整个 URL 无查询串，才认定是尺寸标注
    let before_eq = &trimmed[..eq];
    let separated = before_eq.ends_with([' ', '\t']);
    if !separated && before_eq.contains('?') {
        return (url.to_string(), None);
    }
    (
        before_eq.trim_end().to_string(),
        Some(ImageSize { width, height }),
    )
}

fn heading_level(trimmed: &str) -> Option<u8> {
    let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &trimmed[hashes..];
    // `#` 后须为行尾或空格（`#标题`、`#######` 均不算标题）
    (rest.is_empty() || rest.starts_with(' ')).then_some(hashes as u8)
}

fn is_thematic_break(trimmed: &str) -> bool {
    let ch = match trimmed.chars().next() {
        Some(c @ ('-' | '*' | '_')) => c,
        _ => return false,
    };
    // 至少 3 个同字符，允许字符间夹杂空格
    let mut count = 0;
    for c in trimmed.chars() {
        if c == ch {
            count += 1;
        } else if c != ' ' && c != '\t' {
            return false;
        }
    }
    count >= 3
}

/// 围栏开启行：返回 `(围栏字符, 连续长度, 语言信息串)`。缩进限 3 空格（CommonMark）。
fn parse_fence_open(trimmed: &str, indent: usize) -> Option<(char, usize, &str)> {
    if indent > 3 {
        return None;
    }
    let fence_char = trimmed.chars().next()?;
    if fence_char != '`' && fence_char != '~' {
        return None;
    }
    let run = trimmed.chars().take_while(|&c| c == fence_char).count();
    if run < 3 {
        return None;
    }
    let info = &trimmed[run..];
    // 信息串不能包含反引号（CommonMark 规则）
    (fence_char == '~' || !info.contains('`')).then_some((fence_char, run, info.trim()))
}

fn is_closing_fence_matching(line: &str, open: Option<(char, usize)>) -> bool {
    let trimmed = line.trim_start_matches(' ');
    let indent = line.len() - trimmed.len();
    if indent > 3 {
        return false;
    }
    let fence_char = match trimmed.chars().next() {
        Some(c @ ('`' | '~')) => c,
        _ => return false,
    };
    let run = trimmed.chars().take_while(|&c| c == fence_char).count();
    if run < 3 || !trimmed[run..].trim().is_empty() {
        return false;
    }
    match open {
        Some((open_char, open_len)) => fence_char == open_char && run >= open_len,
        None => true,
    }
}

/// 行是否为围栏关闭行。
pub fn is_closing_fence(line: &str) -> bool {
    is_closing_fence_matching(line, None)
}

/// 判断围栏代码块全文是否已由匹配的同字符且不少于开启长度的围栏闭合（document 增量重解析用）。
pub fn is_code_block_closed(block_text: &str) -> bool {
    let mut lines = block_text.split('\n');
    let Some(first) = lines.next() else {
        return false;
    };
    let Some(last) = lines.next_back() else {
        return false;
    };
    let trimmed = first.trim_start_matches([' ', '\t']);
    let indent = first.len() - trimmed.len();
    let Some((open_char, open_len, _)) = parse_fence_open(trimmed, indent) else {
        return is_closing_fence(last);
    };
    is_closing_fence_matching(last, Some((open_char, open_len)))
}

/// Setext 标题下划线行：`===+` → H1，`---+` → H2（至少 1 个 `=` 或 `---` 仅在前接段落时生效）。
fn setext_heading_level(trimmed: &str) -> Option<u8> {
    let trimmed = trimmed.trim_end_matches([' ', '\t']);
    if trimmed.is_empty() {
        return None;
    }
    if trimmed.bytes().all(|b| b == b'=') {
        Some(1)
    } else if trimmed.len() >= 3 && trimmed.bytes().all(|b| b == b'-') {
        Some(2)
    } else {
        None
    }
}

fn is_single_line_math(trimmed: &str) -> bool {
    let trimmed = trimmed.trim_end_matches([' ', '\t']);
    trimmed.len() > 4 && trimmed.starts_with("$$") && trimmed.ends_with("$$")
}

fn is_opening_math(trimmed: &str, indent: usize) -> bool {
    indent <= 3 && trimmed.trim_end_matches([' ', '\t']) == "$$"
}

/// 行是否为 `$$` 数学公式块关闭行。
pub fn is_closing_math(line: &str) -> bool {
    line.trim_matches([' ', '\t']) == "$$"
}

/// 识别行首列表项标记，返回（标记, 嵌套深度, 前缀字节数）。
/// 前缀含缩进、标记与其后的单个空格，如 "- "、"  * "、"    1. "、"- [x] "。
pub fn list_item_prefix(line: &str) -> Option<(ListMarker, u8, usize)> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let indent = line.len() - trimmed.len();
    let (marker, consumed) = list_marker(trimmed)?;
    let mut spaces = 0;
    for c in line[..indent].chars() {
        if c == '\t' {
            spaces += 2;
        } else if c == ' ' {
            spaces += 1;
        }
    }
    let depth = ((spaces / 2).min(8)) as u8;
    Some((marker, depth, indent + consumed))
}

/// 将表格行切分为单元格字符串列表，支持转义管道符 `\|`。
pub fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);

    let mut cells = Vec::new();
    let mut current = String::new();
    let mut chars = inner.chars().peekable();

    while let Some(ch) = chars.next() {
        if ch == '\\' {
            if let Some(&next) = chars.peek()
                && next == '|'
            {
                current.push('|');
                chars.next();
                continue;
            }
            current.push('\\');
        } else if ch == '|' {
            cells.push(current.trim().to_string());
            current.clear();
        } else {
            current.push(ch);
        }
    }
    cells.push(current.trim().to_string());
    cells
}

/// 识别列表项标记（不含缩进），返回（标记, 消费的前缀字节数）。
fn list_marker(trimmed: &str) -> Option<(ListMarker, usize)> {
    // 任务列表优先：`- [ ] ` / `- [x] `
    let mut chars = trimmed.chars();
    let bullet = chars.next()?;
    if !matches!(bullet, '-' | '*' | '+') {
        return ordered_marker(trimmed);
    }
    let rest = &trimmed[bullet.len_utf8()..];
    if let Some((checked, consumed)) = task_marker(rest) {
        return Some((
            ListMarker::Task {
                marker: bullet,
                checked,
            },
            bullet.len_utf8() + consumed,
        ));
    }
    // 无序标记后必须有空格（否则是分割线或普通文本）
    rest.starts_with(' ')
        .then(|| (ListMarker::Bullet(bullet), bullet.len_utf8() + 1))
}

/// 任务标记：返回（是否勾选, 消费字节数 = " [x] "）。
fn task_marker(rest: &str) -> Option<(bool, usize)> {
    let rest = rest.strip_prefix(' ')?; // +1
    let rest = rest.strip_prefix('[')?; // +1
    let mut chars = rest.chars();
    let state = chars.next()?; // +1（' ' / 'x' / 'X' 均 1 字节）
    let checked = match state {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let rest = chars.as_str().strip_prefix(']')?; // +1
    rest.starts_with(' ').then_some((checked, 5)) // 空格+[+状态+]+空格
}

fn ordered_marker(trimmed: &str) -> Option<(ListMarker, usize)> {
    let digits: usize = trimmed.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 || digits > 9 {
        return None;
    }
    let number: u32 = trimmed[..digits].parse().ok()?;
    let delimiter = trimmed[digits..].chars().next()?;
    if !matches!(delimiter, '.' | ')') {
        return None;
    }
    if !trimmed[digits + delimiter.len_utf8()..].starts_with(' ') {
        return None;
    }
    Some((
        ListMarker::Ordered { number, delimiter },
        digits + delimiter.len_utf8() + 1,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<BlockKind> {
        parse_blocks(text).into_iter().map(|(_, k)| k).collect()
    }

    /// 编辑后块映射与全文解析一致（增量重解析的正确性前提）
    fn doc_check(text: &str) {
        let doc = crate::Document::from_markdown(text);
        doc.check_invariants();
    }

    #[test]
    fn headings_and_paragraphs() {
        let text = "# 标题一\n\n正文第一行\n正文第二行\n\n## 小节";
        assert_eq!(
            kinds(text),
            vec![
                BlockKind::Heading { level: 1 },
                BlockKind::Paragraph,
                BlockKind::Heading { level: 2 },
            ]
        );
    }

    #[test]
    fn seven_hashes_is_paragraph() {
        assert_eq!(kinds("####### x"), vec![BlockKind::Paragraph]);
        assert_eq!(kinds("#nospace"), vec![BlockKind::Paragraph]);
    }

    #[test]
    fn lists_and_tasks() {
        let text = "- 买菜\n* 散步\n+ 睡觉\n1. 第一\n2) 第二\n- [ ] 待办\n- [x] 完成";
        assert_eq!(
            kinds(text),
            vec![
                BlockKind::list_item(ListMarker::Bullet('-')),
                BlockKind::list_item(ListMarker::Bullet('*')),
                BlockKind::list_item(ListMarker::Bullet('+')),
                BlockKind::list_item(ListMarker::Ordered {
                    number: 1,
                    delimiter: '.'
                }),
                BlockKind::list_item(ListMarker::Ordered {
                    number: 2,
                    delimiter: ')'
                }),
                BlockKind::list_item(ListMarker::Task {
                    marker: '-',
                    checked: false
                }),
                BlockKind::list_item(ListMarker::Task {
                    marker: '-',
                    checked: true
                }),
            ]
        );
    }

    #[test]
    fn list_items_span_multiple_lines() {
        // CommonMark：`- foo` + `bar` 与 `- foo` + `  bar` 都是同一项的两行。
        // 此前每行各成一块，续行被拆成独立段落。
        for text in ["- 第一行\n  续行同项\n- 第二项", "- foo\nbar\n- baz"] {
            let k = kinds(text);
            assert!(
                matches!(k[0], BlockKind::ListItem { .. }),
                "{text:?} 首块应为列表项"
            );
            let blocks = parse_blocks(text);
            let first_text = &text[blocks[0].0.clone()];
            assert!(
                first_text.contains('\n'),
                "{text:?} 首项应吞并续行，实际是单行 {first_text:?}"
            );
            doc_check(text);
        }
    }

    #[test]
    fn block_starting_rules_interrupt_list_items() {
        // 标题 / 分割线 / 引用 / 围栏都必须打断列表项，而不是被吞成续行。
        for (text, expected) in [
            ("- foo\n# bar", BlockKind::Heading { level: 1 }),
            ("- foo\n> bar", BlockKind::Quote),
            ("- foo\n---", BlockKind::ThematicBreak),
            ("- foo\n```\ncode\n```", BlockKind::CodeBlock { info: None }),
        ] {
            let k = kinds(text);
            assert_eq!(k.len(), 2, "{text:?} 应切成两块，实际 {k:?}");
            assert_eq!(k[1], expected, "{text:?} 的第二块类型不对");
            doc_check(text);
        }
    }

    #[test]
    fn blank_line_ends_list_item() {
        // 空行后是不带缩进的普通段落：不能并入上一项。
        let k = kinds("- foo\n\nbar");
        assert_eq!(k.len(), 2);
        assert_eq!(k[1], BlockKind::Paragraph);
        doc_check("- foo\n\nbar");
    }

    #[test]
    fn nested_lists_have_depth() {
        let text = "- 根项 1\n  - 子项 1.1\n    - 孙项 1.1.1\n- 根项 2";
        assert_eq!(
            kinds(text),
            vec![
                BlockKind::ListItem {
                    marker: ListMarker::Bullet('-'),
                    depth: 0,
                },
                BlockKind::ListItem {
                    marker: ListMarker::Bullet('-'),
                    depth: 1,
                },
                BlockKind::ListItem {
                    marker: ListMarker::Bullet('-'),
                    depth: 2,
                },
                BlockKind::ListItem {
                    marker: ListMarker::Bullet('-'),
                    depth: 0,
                },
            ]
        );
        doc_check(text);
    }

    #[test]
    fn quote_groups_consecutive_lines() {
        let text = "> 第一行\n> 第二行\n\n正文";
        let blocks = parse_blocks(text);
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0].1, BlockKind::Quote);
        assert_eq!(&text[blocks[0].0.clone()], "> 第一行\n> 第二行");
    }

    #[test]
    fn fenced_code_block_with_lang() {
        let text = "```rust\nlet a = 1;\nlet b = 2;\n```";
        let blocks = parse_blocks(text);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].1,
            BlockKind::CodeBlock {
                info: Some("rust".into())
            }
        );
        assert_eq!(&text[blocks[0].0.clone()], text);

        // 未闭合围栏延伸到文末
        let text = "前言\n```\n未闭合";
        assert_eq!(
            kinds(text),
            vec![BlockKind::Paragraph, BlockKind::CodeBlock { info: None }]
        );
    }

    #[test]
    fn fence_content_may_contain_hashes_and_blanks() {
        let text = "```\n# 不是标题\n\n空行也是内容\n```";
        assert_eq!(kinds(text), vec![BlockKind::CodeBlock { info: None }]);
    }

    #[test]
    fn thematic_breaks() {
        assert_eq!(kinds("---"), vec![BlockKind::ThematicBreak]);
        assert_eq!(kinds("* * *"), vec![BlockKind::ThematicBreak]);
        assert_eq!(kinds("____"), vec![BlockKind::ThematicBreak]);
        // 两个 '-' 不是分割线，是空段落行？两个 '-' 无空格 → 非列表（无空格）
        assert_eq!(kinds("--"), vec![BlockKind::Paragraph]);
        assert_eq!(
            kinds("- item"),
            vec![BlockKind::list_item(ListMarker::Bullet('-'))]
        );
    }

    #[test]
    fn ranges_are_contiguous_with_separator_gaps() {
        let text = "甲\n\n乙";
        let blocks = parse_blocks(text);
        assert_eq!(blocks[0].0, 0..3); // 甲 = 3 字节
        assert_eq!(blocks[1].0, 5..8); // 两个换行在 3、4
        // 间隙只有换行
        assert_eq!(&text[blocks[0].0.end..blocks[1].0.start], "\n\n");
    }

    #[test]
    fn gfm_tables() {
        let text = "| 名称 | 数量 |\n| --- | :---: |\n| 苹果 | 3 |\n| 梨 | 5 |";
        let blocks = parse_blocks(text);
        assert_eq!(blocks.len(), 1);
        assert_eq!(
            blocks[0].1,
            BlockKind::Table {
                alignments: vec![TableAlignment::None, TableAlignment::Center]
            }
        );
        assert_eq!(&text[blocks[0].0.clone()], text);
        doc_check(text);
    }

    #[test]
    fn table_with_following_paragraph() {
        let text = "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n正文段落";
        assert_eq!(
            kinds(text),
            vec![
                BlockKind::Table {
                    alignments: vec![TableAlignment::None, TableAlignment::None]
                },
                BlockKind::Paragraph,
            ]
        );
        doc_check(text);
    }

    #[test]
    fn pipe_line_without_delimiter_is_paragraph() {
        assert_eq!(kinds("只是 | 一条 | 竖线"), vec![BlockKind::Paragraph]);
        assert_eq!(kinds("| 没有分隔行"), vec![BlockKind::Paragraph]);
    }

    #[test]
    fn standalone_images() {
        let text = "![截图](assets/pic.png)";
        let blocks = parse_blocks(text);
        assert_eq!(
            blocks[0].1,
            BlockKind::Image {
                alt: "截图".into(),
                url: "assets/pic.png".into(),
                size: None,
            }
        );
        // 行内图片不是独立图片块
        assert_eq!(
            kinds("看这张 ![图](x.png) 好看"),
            vec![BlockKind::Paragraph]
        );
        doc_check(text);
    }

    #[test]
    fn toc_marker_is_its_own_block() {
        for text in ["[TOC]", "[toc]", "[目录]", "  [Toc]  "] {
            let blocks = parse_blocks(text);
            assert_eq!(blocks.len(), 1, "{text:?}");
            assert_eq!(blocks[0].1, BlockKind::Toc, "{text:?}");
            doc_check(text);
        }
        // 前后挨着正文也成立（打断段落）；出现在句子中间、列表项里则只是普通文字
        assert_eq!(
            kinds("第一段\n[TOC]\n第二段"),
            vec![BlockKind::Paragraph, BlockKind::Toc, BlockKind::Paragraph]
        );
        assert_eq!(kinds("见 [TOC] 一节"), vec![BlockKind::Paragraph]);
        assert_eq!(
            kinds("- [TOC]"),
            vec![BlockKind::list_item(ListMarker::Bullet('-'))]
        );
        assert_eq!(kinds("[目录项]"), vec![BlockKind::Paragraph]);
    }

    #[test]
    fn definition_lists_are_recognized_shape_wise() {
        assert_eq!(
            definition_list_shape("术语\n: 第一条定义\n: 第二条定义"),
            Some(vec![true, false, false])
        );
        // 多行术语
        assert_eq!(
            definition_list_shape("长术语\n续行\n: 定义"),
            Some(vec![true, true, false])
        );
        // 普通段落、只有定义、夹了空行：都不是
        assert_eq!(definition_list_shape("只是\n两行正文"), None);
        assert_eq!(definition_list_shape(": 只有定义"), None);
        assert_eq!(definition_list_shape("术语\n\n: 定义"), None);
        // 缩进代码里的冒号行不算
        assert_eq!(definition_list_shape("术语\n    : 代码"), None);
        // 列表项不参与
        assert_eq!(definition_list_shape("术语\n- 列表"), None);
    }

    #[test]
    fn standalone_image_ignores_title_and_unwraps_angle_brackets() {
        // 带标题：标题不是文件名的一部分
        let image = standalone_image("![图](assets/pic.png \"截图说明\")").unwrap();
        assert_eq!((image.1.as_str(), image.2), ("assets/pic.png", None));
        assert_eq!(
            standalone_image("![图](assets/pic.png '单引号标题')")
                .unwrap()
                .1,
            "assets/pic.png"
        );
        assert_eq!(
            standalone_image("![图](assets/pic.png (括号标题))")
                .unwrap()
                .1,
            "assets/pic.png"
        );
        // 尖括号里的地址可以有空格，后面还能跟尺寸与标题
        let image = standalone_image("![图](<my pic.png> =500x300 \"标题\")").unwrap();
        assert_eq!(image.1, "my pic.png");
        assert_eq!(image.2.map(|size| size.width), Some(Some(500)));
        // 地址里的括号、转义的括号都不是标题
        assert_eq!(standalone_image("![图](a(1).png)").unwrap().1, "a(1).png");
        assert_eq!(
            standalone_image(r"![图](a\(1\).png)").unwrap().1,
            r"a\(1\).png",
            "不带尖括号时转义保持原样，由路径解析处理"
        );
        assert_eq!(
            standalone_image("![图](my pic.png)").unwrap().1,
            "my pic.png",
            "没有尖括号时地址原样保留"
        );
        // 引号里只有地址（前面没有别的地址）：引号是地址的一部分，不是标题
        assert_eq!(
            standalone_image("![图](\"只有地址\")").unwrap().1,
            "\"只有地址\""
        );
    }

    #[test]
    fn image_size_can_be_rewritten_from_the_drag_handle() {
        let line = "![图](assets/pic.png)";
        assert_eq!(
            with_image_size(
                line,
                ImageSize {
                    width: Some(300),
                    height: Some(200)
                }
            )
            .unwrap(),
            "![图](assets/pic.png =300x200)"
        );
        // 只给宽：不写高度
        assert_eq!(
            with_image_size(
                line,
                ImageSize {
                    width: Some(300),
                    height: None
                }
            )
            .unwrap(),
            "![图](assets/pic.png =300x)"
        );
        // 只给高
        assert_eq!(
            with_image_size(
                line,
                ImageSize {
                    width: None,
                    height: Some(120)
                }
            )
            .unwrap(),
            "![图](assets/pic.png =x120)"
        );
        // 已有标注：整段换掉，而不是叠加
        let annotated = "![图](assets/pic.png =500x300)";
        assert_eq!(
            with_image_size(
                annotated,
                ImageSize {
                    width: Some(80),
                    height: Some(60)
                }
            )
            .unwrap(),
            "![图](assets/pic.png =80x60)"
        );
        // 尺寸清空：回到没有标注的写法
        assert_eq!(
            with_image_size(
                annotated,
                ImageSize {
                    width: None,
                    height: None
                }
            )
            .unwrap(),
            "![图](assets/pic.png)"
        );
        // 标题与缩进保留
        let titled = "  ![图](assets/pic.png \"说明\")";
        assert_eq!(
            with_image_size(
                titled,
                ImageSize {
                    width: Some(200),
                    height: None
                }
            )
            .unwrap(),
            "  ![图](assets/pic.png =200x)"
        );
        // 尺寸标注在标题之前也能解析
        let sized = standalone_image("![图](assets/pic.png =300x200 \"说明\")").unwrap();
        assert_eq!(
            (sized.1.as_str(), sized.2.map(|s| s.width)),
            ("assets/pic.png", Some(Some(300)))
        );
        // 不是独立图片行：不处理
        assert!(
            with_image_size(
                "看 ![图](a.png) 好看",
                ImageSize {
                    width: Some(1),
                    height: None
                }
            )
            .is_none()
        );
    }

    #[test]
    fn image_size_annotation() {
        let text = "![图](assets/pic.png =500x300)";
        let blocks = parse_blocks(text);
        assert_eq!(
            blocks[0].1,
            BlockKind::Image {
                alt: "图".into(),
                url: "assets/pic.png".into(),
                size: Some(ImageSize {
                    width: Some(500),
                    height: Some(300)
                }),
            }
        );
        // 只给宽 / 只给高
        assert_eq!(
            standalone_image("![图](a.png =640x)").unwrap().2,
            Some(ImageSize {
                width: Some(640),
                height: None
            })
        );
        assert_eq!(
            standalone_image("![图](a.png =x480)").unwrap().2,
            Some(ImageSize {
                width: None,
                height: Some(480)
            })
        );
        // 查询串不误判
        assert_eq!(standalone_image("![图](a.png?w=500)").unwrap().2, None);
        assert_eq!(
            standalone_image("![图](a.png?w=500)").unwrap().1,
            "a.png?w=500"
        );
        // 非 url 的 '='（如 base64 串尾）不误判
        assert_eq!(standalone_image("![图](data=x=y)").unwrap().2, None);
    }

    #[test]
    fn list_item_prefix_lengths() {
        assert_eq!(
            list_item_prefix("- 买菜"),
            Some((ListMarker::Bullet('-'), 0, 2))
        );
        assert_eq!(
            list_item_prefix("  - 缩进1"),
            Some((ListMarker::Bullet('-'), 1, 4))
        );
        assert_eq!(
            list_item_prefix("    - 缩进2"),
            Some((ListMarker::Bullet('-'), 2, 6))
        );
        assert_eq!(
            list_item_prefix("1. 第一"),
            Some((
                ListMarker::Ordered {
                    number: 1,
                    delimiter: '.'
                },
                0,
                3
            ))
        );
        assert_eq!(
            list_item_prefix("- [x] 完成"),
            Some((
                ListMarker::Task {
                    marker: '-',
                    checked: true
                },
                0,
                6
            ))
        );
        assert_eq!(list_item_prefix("--"), None);
        assert_eq!(list_item_prefix("正文"), None);
    }

    #[test]
    fn table_cell_splitting_with_escaped_pipe() {
        let line = "| 列一 | 列\\|二含竖线 | 列三 |";
        let cells = split_table_cells(line);
        assert_eq!(cells, vec!["列一", "列|二含竖线", "列三"]);
    }

    #[test]
    fn roundtrip_idempotent() {
        let text = "# 标题\n\n段落一\n段落二\n\n- 项 A\n- 项 B\n\n```\ncode\n```\n\n> 引用\n\n---";
        let blocks = parse_blocks(text);
        // 每个块单独拿出来重新分类，类型不变（增量重解析的正确性前提）
        for (range, kind) in &blocks {
            assert_eq!(&block_kind_of(&text[range.clone()]), kind);
        }
    }

    #[test]
    fn setext_headings_and_math_blocks() {
        let text = "一级标题\n===\n\n二级标题\n---\n\n$$\nE = mc^2\n$$\n\n$$a^2+b^2=c^2$$\n\n---";
        assert_eq!(
            kinds(text),
            vec![
                BlockKind::Heading { level: 1 },
                BlockKind::Heading { level: 2 },
                BlockKind::MathBlock,
                BlockKind::MathBlock,
                BlockKind::ThematicBreak,
            ]
        );
        doc_check(text);
    }

    #[test]
    fn indented_code_blocks() {
        // 4 列缩进即代码；缩进的标题/分割线/HTML 因此不会被误判。
        assert_eq!(
            kinds("    a simple\n      more"),
            vec![BlockKind::CodeBlock { info: None }]
        );
        assert_eq!(
            kinds("    # not a heading"),
            vec![BlockKind::CodeBlock { info: None }]
        );
        assert_eq!(kinds("    ***"), vec![BlockKind::CodeBlock { info: None }]);
        assert_eq!(
            kinds("    <div>"),
            vec![BlockKind::CodeBlock { info: None }]
        );
        // Tab 等价 4 列
        assert_eq!(kinds("\tfoo"), vec![BlockKind::CodeBlock { info: None }]);
        // 空行是代码内容的一部分
        assert_eq!(
            kinds("    foo\n\n    bar"),
            vec![BlockKind::CodeBlock { info: None }]
        );
        doc_check("    foo\n\n    bar");
    }

    #[test]
    fn indented_code_ends_at_unindented_line() {
        assert_eq!(
            kinds("    code\nparagraph"),
            vec![BlockKind::CodeBlock { info: None }, BlockKind::Paragraph]
        );
        // 段落内部的缩进是续行，不是代码块
        assert_eq!(kinds("para\n    still para"), vec![BlockKind::Paragraph]);
        // 列表项内部的缩进是项内容
        assert_eq!(
            kinds("- item\n    content"),
            vec![BlockKind::ListItem {
                marker: ListMarker::Bullet('-'),
                depth: 0,
            }]
        );
        doc_check("- item\n    content");
    }

    #[test]
    fn fenced_code_longer_fence_and_char_mismatch() {
        let nested_md = "````markdown\n```rust\nlet x = 1;\n```\n~~~~\n````\n\n后文";
        assert_eq!(
            kinds(nested_md),
            vec![
                BlockKind::CodeBlock {
                    info: Some("markdown".into())
                },
                BlockKind::Paragraph,
            ]
        );
        doc_check(nested_md);

        let tilde_fence = "~~~~\n~~~\n```\n内容\n~~~~";
        let blocks = parse_blocks(tilde_fence);
        assert_eq!(blocks.len(), 1);
        assert!(is_code_block_closed(tilde_fence));

        // 缩进 >= 4 个空格的围栏既不能开启也不能闭合代码块。
        // 缩进 4 列的那一行本身就是**缩进代码块**（CommonMark 语义，
        // 已用 pulldown 核对：Code(Indented) | P | Code(Fenced)）。
        let indented_fence = "    ```rust\n正文\n\n````\n    ````\n结尾\n````";
        let blocks2 = parse_blocks(indented_fence);
        assert_eq!(
            kinds(indented_fence),
            vec![
                BlockKind::CodeBlock { info: None },
                BlockKind::Paragraph,
                BlockKind::CodeBlock { info: None },
            ]
        );
        assert!(is_code_block_closed(&indented_fence[blocks2[2].0.clone()]));
        assert!(!is_code_block_closed("````\n    ````"));
    }

    #[test]
    fn nested_quotes_and_setext_vs_thematic_break() {
        let quoted = "> 一层引用\n>> 二层引用\n> - 内含列表样式行\n\n正文";
        assert_eq!(kinds(quoted), vec![BlockKind::Quote, BlockKind::Paragraph]);
        doc_check(quoted);

        let setext_mix = "主标题\n===\n\n副标题\n---\n\n段落一\n\n---";
        assert_eq!(
            kinds(setext_mix),
            vec![
                BlockKind::Heading { level: 1 },
                BlockKind::Heading { level: 2 },
                BlockKind::Paragraph,
                BlockKind::ThematicBreak,
            ]
        );
        doc_check(setext_mix);
    }

    #[test]
    fn gfm_table_alignments_and_escaped_pipes() {
        let table =
            "| 左 | 中\\|管道 | 右 | 默认 |\n| :--- | :---: | ---: | --- |\n| a | b\\|c | 12 | d |";
        let blocks = parse_blocks(table);
        assert_eq!(
            blocks[0].1,
            BlockKind::Table {
                alignments: vec![
                    TableAlignment::Left,
                    TableAlignment::Center,
                    TableAlignment::Right,
                    TableAlignment::None,
                ]
            }
        );
        assert_eq!(
            split_table_cells("| 左 | 中\\|管道 | 右 |"),
            vec!["左", "中|管道", "右"]
        );
        doc_check(table);
    }

    #[test]
    fn html_link_def_and_footnote_blocks() {
        let md = "<!-- 注释单行 -->\n\n<div class=\"note\">\n<b>hi</b>\n</div>\n\n段落正文引用 [ref] 与脚注[^fn1]。\n\n[ref]: https://example.com \"示例\"\n\n[^fn1]: 第一行脚注\n    缩进续行\n\n[^fn2]: 第二个脚注";
        assert_eq!(
            kinds(md),
            vec![
                BlockKind::HtmlBlock,
                BlockKind::HtmlBlock,
                BlockKind::Paragraph,
                BlockKind::LinkDef,
                BlockKind::FootnoteDef {
                    label: "fn1".into()
                },
                BlockKind::FootnoteDef {
                    label: "fn2".into()
                },
            ]
        );
        doc_check(md);

        // 段落紧跟 link def 不中断段落；multiline comment 跨越空行闭合
        let inline_case =
            "普通段落\n[not_a_def]: https://example.com\n\n<!-- open\n\nstill comment -->\n\n正文";
        assert_eq!(
            kinds(inline_case),
            vec![
                BlockKind::Paragraph,
                BlockKind::HtmlBlock,
                BlockKind::Paragraph,
            ]
        );
        doc_check(inline_case);
    }

    #[test]
    fn scan_tags_skips_code_and_definition_blocks() {
        let md = "# 标题\n\n正文 #rust 与 #笔记\n\n```bash\n# 不是标签\n# include <x>\n```\n\n[ref]: https://example.com/#frag\n";
        let tags: Vec<String> = scan_tags(md).into_iter().map(|(_, n)| n).collect();
        assert_eq!(tags, ["rust", "笔记"], "代码块/链接定义里的 # 不算");
    }

    #[test]
    fn scan_tags_reports_document_offsets() {
        let md = "# 标题\n\n正文 #rust\n";
        let hits = scan_tags(md);
        assert_eq!(hits.len(), 1);
        assert_eq!(&md[hits[0].0..hits[0].0 + 5], "#rust");
    }

    #[test]
    fn pulldown_cmark_block_consistency() {
        use pulldown_cmark::{Event, Options, Parser, Tag};

        let sample = "\
# 标题一

普通段落文本。

- 列表项 A
- 列表项 B

> 引用内容

```rust
fn main() {}
```

$$
x^2 + y^2 = z^2
$$

| col1 | col2 |
| --- | --- |
| 1 | 2 |

<div>
<span>raw</span>
</div>

[ref]: https://example.com

[^note]: 脚注解释

---
";
        let nmd_kinds = kinds(sample);
        let opts = Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH
            | Options::ENABLE_FOOTNOTES
            | Options::ENABLE_STRIKETHROUGH;
        let mut cmark_tops = Vec::new();
        let mut depth = 0usize;
        for event in Parser::new_ext(sample, opts) {
            match event {
                Event::Start(tag) => {
                    if depth == 0 {
                        match tag {
                            Tag::Heading { level, .. } => {
                                cmark_tops.push(format!("H{}", level as u8));
                            }
                            Tag::Paragraph => cmark_tops.push("P".into()),
                            Tag::List(_) => cmark_tops.push("List".into()),
                            Tag::BlockQuote(_) => cmark_tops.push("Quote".into()),
                            Tag::CodeBlock(_) => cmark_tops.push("Code".into()),
                            Tag::Table(_) => cmark_tops.push("Table".into()),
                            Tag::HtmlBlock => cmark_tops.push("Html".into()),
                            Tag::FootnoteDefinition(_) => cmark_tops.push("Footnote".into()),
                            _ => {}
                        }
                    }
                    depth += 1;
                }
                Event::End(_) => {
                    depth = depth.saturating_sub(1);
                }
                Event::Rule if depth == 0 => cmark_tops.push("Rule".into()),
                _ => {}
            }
        }
        assert!(nmd_kinds.contains(&BlockKind::HtmlBlock));
        assert!(nmd_kinds.contains(&BlockKind::LinkDef));
        assert!(matches!(
            nmd_kinds.iter().find(|k| matches!(k, BlockKind::FootnoteDef { .. })),
            Some(BlockKind::FootnoteDef { label }) if label == "note"
        ));
        assert!(cmark_tops.contains(&"Html".to_string()));
        assert!(cmark_tops.contains(&"Footnote".to_string()));
        assert!(cmark_tops.contains(&"Code".to_string()));
        assert!(cmark_tops.contains(&"Table".to_string()));
        assert!(cmark_tops.contains(&"Rule".to_string()));
        // LinkDef 不应变成多余 Paragraph：pulldown-cmark 只产出普通段落 + wrapped DisplayMath (共 2 个)，不包含 [ref]:
        assert_eq!(cmark_tops.iter().filter(|t| *t == "P").count(), 2);
        assert_eq!(
            nmd_kinds
                .iter()
                .filter(|k| matches!(k, BlockKind::Paragraph))
                .count(),
            1
        );
        doc_check(sample);
    }
}

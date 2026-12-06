//! Markdown → DOCX 导出（使用 `docx-rs` 构建标准 OOXML `.docx` 文档）。
//!
//! 支持：
//! - 标题（H1–H6）与正文、软硬换行、水平分割线
//! - 加粗 / 斜体 / 删除线 / 行内代码 / 行内与块级公式（LaTeX 原文呈现）
//! - 有序 / 无序 / 嵌套列表、GFM 任务列表（`☑` / `☐`）
//! - 引用块、代码块（灰底等宽单元格）
//! - GFM 表格（表头着色加粗 + 单元格文本）
//! - 外部超链接（`HyperlinkType::External`）与本地图片嵌入（转码 PNG 嵌入）

use std::io::Cursor;
use std::path::Path;

use docx_rs::{
    BreakType, Docx, Footnote, Hyperlink, HyperlinkType, Paragraph, Pic, Run, RunFonts, Shading,
    Table, TableCell, TableRow,
};
use image::{GenericImageView, ImageFormat};
use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// 表格内允许嵌入的最大像素宽度（约 5.6 英寸 @ 96 DPI）。
const MAX_IMAGE_PX: u32 = 540;

#[derive(Debug, Clone, Copy)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
    size_half_pt: usize,
    color: Option<&'static str>,
}

impl Default for InlineStyle {
    fn default() -> Self {
        Self {
            bold: false,
            italic: false,
            strike: false,
            size_half_pt: 22, // 11pt 正文
            color: None,
        }
    }
}

enum ParaItem {
    Run(Box<Run>),
    Link(Hyperlink),
}

struct ParaBuilder {
    indent_twips: i32,
    default_style: InlineStyle,
    items: Vec<ParaItem>,
    /// Word 内置段落样式 id（如 "Heading1"）：导航窗格/自动目录/交叉引用依赖它。
    style_id: Option<&'static str>,
}

impl ParaBuilder {
    fn new(indent_twips: i32, default_style: InlineStyle) -> Self {
        Self {
            indent_twips,
            default_style,
            items: Vec::new(),
            style_id: None,
        }
    }

    fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    fn build(self) -> Paragraph {
        let mut p = Paragraph::new();
        if let Some(style_id) = self.style_id {
            p = p.style(style_id);
        }
        if self.indent_twips > 0 {
            p = p.indent(Some(self.indent_twips), None, None, None);
        }
        for item in self.items {
            match item {
                ParaItem::Run(r) => p = p.add_run(*r),
                ParaItem::Link(h) => p = p.add_hyperlink(h),
            }
        }
        p
    }
}

struct ListLevel {
    ordered_next: Option<u64>,
}

struct TableBuilder {
    rows: Vec<Vec<(bool, Vec<Paragraph>)>>,
    current_row: Vec<(bool, Vec<Paragraph>)>,
    current_cell_paras: Vec<Paragraph>,
    in_head: bool,
    in_cell: bool,
}

impl TableBuilder {
    fn new() -> Self {
        Self {
            rows: Vec::new(),
            current_row: Vec::new(),
            current_cell_paras: Vec::new(),
            in_head: false,
            in_cell: false,
        }
    }

    fn into_table(self) -> Table {
        let table_rows = self
            .rows
            .into_iter()
            .map(|row| {
                let cells = row
                    .into_iter()
                    .map(|(is_head, paras)| {
                        let mut cell = TableCell::new();
                        if is_head {
                            cell = cell.shading(Shading::new().fill("F1F5F9"));
                        }
                        if paras.is_empty() {
                            cell = cell.add_paragraph(Paragraph::new());
                        } else {
                            for p in paras {
                                cell = cell.add_paragraph(p);
                            }
                        }
                        cell
                    })
                    .collect();
                TableRow::new(cells)
            })
            .collect();
        Table::new(table_rows)
    }
}

struct DocxExportState<'a> {
    docx: Docx,
    image_base: Option<&'a Path>,
    bold: bool,
    italic: bool,
    strike: bool,
    quote_depth: usize,
    quote_callouts: Vec<Option<crate::CalloutSpec>>,
    callout: crate::CalloutDetector,
    list_stack: Vec<ListLevel>,
    pending_item_prefix: Option<String>,
    pending_indent_twips: i32,
    current_para: Option<ParaBuilder>,
    current_link: Option<(String, Vec<Run>)>,
    current_image: Option<(String, String)>,
    in_code_block: bool,
    /// 当前代码块的语言（`Mermaid` 要换成图）。
    code_lang: String,
    code_buf: String,
    table: Option<TableBuilder>,
    /// 脚注定义（预扫收集）：引用处据此构造 Word 脚注。
    footnote_defs: Vec<(String, String)>,
    /// 当前事件是否在脚注定义块内（正文不再重复渲染定义）。
    footnote_def_depth: usize,
    /// 定义列表的额外缩进（缇）：术语 240，定义再 +240。
    definition_indent: i32,
    /// 文档标题清单 `(级别, 文本)`：`[TOC]` 处据此排出一份可点的目录之外还给出
    /// 层级缩进（Word 的域目录要靠用户手动更新，这里直接排好）。
    headings: Vec<(u8, String)>,
}

impl<'a> DocxExportState<'a> {
    fn new(image_base: Option<&'a Path>) -> Self {
        Self {
            docx: Docx::new(),
            image_base,
            bold: false,
            italic: false,
            strike: false,
            quote_depth: 0,
            quote_callouts: Vec::new(),
            callout: crate::CalloutDetector::default(),
            list_stack: Vec::new(),
            pending_item_prefix: None,
            pending_indent_twips: 0,
            current_para: None,
            current_link: None,
            current_image: None,
            in_code_block: false,
            code_lang: String::new(),
            code_buf: String::new(),
            table: None,
            footnote_defs: Vec::new(),
            footnote_def_depth: 0,
            definition_indent: 0,
            headings: Vec::new(),
        }
    }

    fn effective_indent(&self) -> i32 {
        let depth = self.list_stack.len() + self.quote_depth;
        (depth as i32) * 360 + self.definition_indent
    }

    fn active_style(&self) -> InlineStyle {
        let base = self
            .current_para
            .as_ref()
            .map(|p| p.default_style)
            .unwrap_or_default();
        let table_head = self.table.as_ref().is_some_and(|t| t.in_head);
        InlineStyle {
            bold: base.bold || self.bold || table_head,
            italic: base.italic
                || self.italic
                || (self.quote_depth > 0 && self.list_stack.is_empty()),
            strike: base.strike || self.strike,
            size_half_pt: base.size_half_pt,
            color: if self.quote_depth > 0 && base.color.is_none() {
                Some("475569")
            } else {
                base.color
            },
        }
    }

    fn ensure_para(&mut self) -> &mut ParaBuilder {
        if self.current_para.is_none() {
            let indent = if self.pending_indent_twips > 0 {
                self.pending_indent_twips
            } else {
                self.effective_indent()
            };
            self.pending_indent_twips = 0;
            let mut pb = ParaBuilder::new(indent, InlineStyle::default());
            if self.quote_depth > 0 && self.table.is_none() {
                let bar_color = self
                    .quote_callouts
                    .iter()
                    .rev()
                    .flatten()
                    .next()
                    .map_or("94A3B8", |spec| spec.hex);
                pb.items.push(ParaItem::Run(Box::new(
                    Run::new().add_text("▎ ").size(22).color(bar_color),
                )));
            }
            if let Some(prefix) = self.pending_item_prefix.take() {
                pb.items.push(ParaItem::Run(Box::new(
                    Run::new().add_text(prefix).size(22),
                )));
            }
            self.current_para = Some(pb);
        }
        self.current_para.as_mut().expect("just initialized")
    }

    fn flush_para(&mut self, force_empty: bool) {
        let Some(pb) = self.current_para.take() else {
            return;
        };
        if !force_empty && pb.is_empty() {
            return;
        }
        let built = pb.build();
        if let Some(tbl) = self.table.as_mut()
            && tbl.in_cell
        {
            tbl.current_cell_paras.push(built);
            return;
        }
        self.docx = std::mem::take(&mut self.docx).add_paragraph(built);
    }

    fn push_run(&mut self, run: Run) {
        if let Some((_, runs)) = self.current_link.as_mut() {
            runs.push(run);
            return;
        }
        self.ensure_para().items.push(ParaItem::Run(Box::new(run)));
    }

    fn styled_run(&self, text: &str) -> Run {
        make_run(text, self.active_style())
    }

    /// `[TOC]` 处：把标题清单按层级排成一段段文字。
    fn push_toc(&mut self) {
        self.flush_para(false);
        if self.headings.is_empty() {
            return;
        }
        let headings = std::mem::take(&mut self.headings);
        for (level, text) in &headings {
            let style = InlineStyle {
                size_half_pt: 20,
                ..InlineStyle::default()
            };
            let indent = (*level as i32 - 1) * 240;
            let mut pb = ParaBuilder::new(indent, style);
            pb.items
                .push(ParaItem::Run(Box::new(make_run(text, style))));
            self.current_para = Some(pb);
            self.flush_para(false);
        }
        self.headings = headings;
    }

    fn push_code_block(&mut self, lang: &str) {
        // Mermaid 代码块：换成图片；渲染失败退回灰底代码块，源码不丢
        if nmd_diagram::is_mermaid(lang)
            && let Ok((png, w, h)) = nmd_diagram::render_png(&self.code_buf, false)
        {
            let content = std::mem::take(&mut self.code_buf);
            let _ = content;
            let pic = Pic::new_with_dimensions(png, w, h);
            self.flush_para(false);
            self.docx = std::mem::take(&mut self.docx)
                .add_paragraph(Paragraph::new().add_run(Run::new().add_image(pic)));
            return;
        }
        let content = std::mem::take(&mut self.code_buf);
        let mut cell = TableCell::new().shading(Shading::new().fill("F8FAFC"));
        let lines: Vec<&str> = if content.is_empty() {
            vec![""]
        } else {
            content.trim_end_matches('\n').split('\n').collect()
        };
        for line in lines {
            let run = Run::new()
                .add_text(line)
                .size(19)
                .color("1E293B")
                .fonts(RunFonts::new().ascii("Consolas").east_asia("SimSun"));
            cell = cell.add_paragraph(Paragraph::new().add_run(run));
        }
        let table = Table::new(vec![TableRow::new(vec![cell])]);
        self.docx = std::mem::take(&mut self.docx).add_table(table);
    }

    fn push_image(&mut self, dest_url: &str, alt: &str) {
        if let Some((png_bytes, w, h)) = load_local_image_png(dest_url, self.image_base) {
            let pic = Pic::new_with_dimensions(png_bytes, w, h);
            self.push_run(Run::new().add_image(pic));
        } else {
            let label = if alt.trim().is_empty() {
                format!("[图片: {dest_url}]")
            } else {
                format!("[图片: {alt}]")
            };
            let run = make_run(
                &label,
                InlineStyle {
                    color: Some("64748B"),
                    italic: true,
                    ..InlineStyle::default()
                },
            );
            self.push_run(run);
        }
    }
}

fn make_run(text: &str, style: InlineStyle) -> Run {
    let mut run = Run::new().add_text(text).size(style.size_half_pt);
    if style.bold {
        run = run.bold();
    }
    if style.italic {
        run = run.italic();
    }
    if style.strike {
        run = run.strike();
    }
    if let Some(hex) = style.color {
        run = run.color(hex);
    }
    run
}

fn make_mono_run(text: &str, base: InlineStyle) -> Run {
    let mut run = Run::new()
        .add_text(text)
        .size(base.size_half_pt.saturating_sub(2).max(18))
        .color("9A3412")
        .fonts(RunFonts::new().ascii("Consolas").east_asia("SimSun"));
    if base.bold {
        run = run.bold();
    }
    if base.strike {
        run = run.strike();
    }
    run
}

fn heading_half_pt(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 44,
        HeadingLevel::H2 => 36,
        HeadingLevel::H3 => 30,
        HeadingLevel::H4 => 26,
        HeadingLevel::H5 => 24,
        HeadingLevel::H6 => 22,
    }
}

/// 读取本地图片文件并转换为适合 Word 嵌入的 PNG 字节与像素宽高。
fn load_local_image_png(dest_url: &str, image_base: Option<&Path>) -> Option<(Vec<u8>, u32, u32)> {
    if dest_url.starts_with("http://")
        || dest_url.starts_with("https://")
        || dest_url.starts_with("data:")
    {
        return None;
    }
    let raw_path = Path::new(dest_url);
    let resolved = if raw_path.is_absolute() {
        raw_path.to_path_buf()
    } else {
        image_base?.join(raw_path)
    };
    let bytes = std::fs::read(&resolved).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let (orig_w, orig_h) = img.dimensions();
    if orig_w == 0 || orig_h == 0 {
        return None;
    }
    let (w, h) = if orig_w > MAX_IMAGE_PX {
        let scaled_h = ((orig_h as u64 * MAX_IMAGE_PX as u64) / orig_w as u64).max(1) as u32;
        (MAX_IMAGE_PX, scaled_h)
    } else {
        (orig_w, orig_h)
    };
    // 若原图已是 PNG 且无需缩放，直接复用原字节；否则统一编码为 PNG。
    if bytes.starts_with(&[137, 80, 78, 71, 13, 10, 26, 10]) {
        return Some((bytes, w, h));
    }
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).ok()?;
    Some((out.into_inner(), w, h))
}

/// 将 Markdown 文本转换为 OOXML `.docx` 字节流（纯内存处理，无基础目录用于解析相对图片）。
#[cfg(test)]
pub fn markdown_to_docx(markdown: &str) -> Result<Vec<u8>, String> {
    markdown_to_docx_with_base(markdown, None)
}

/// 预扫脚注定义：`(标签, 纯文本内容)`——脚注引用在正文先于定义出现，
/// 两遍处理以便引用处直接构造完整的 Word 脚注对象。
fn collect_footnote_defs(markdown: &str) -> Vec<(String, String)> {
    let mut opts = Options::empty();
    opts.insert(
        Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH
            | Options::ENABLE_DEFINITION_LIST
            | Options::ENABLE_FOOTNOTES,
    );
    let mut out = Vec::new();
    let mut in_def: Option<String> = None;
    let mut buf = String::new();
    for event in Parser::new_ext(markdown, opts) {
        match event {
            Event::Start(Tag::FootnoteDefinition(name)) => {
                in_def = Some(name.to_string());
                buf.clear();
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                if let Some(label) = in_def.take() {
                    out.push((label, buf.trim().to_string()));
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if in_def.is_some() {
                    buf.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak if in_def.is_some() => buf.push(' '),
            _ => {}
        }
    }
    out
}

/// 预扫标题清单 `(级别, 文本)`：`[TOC]` 处据此排出目录。
fn collect_headings(markdown: &str, opts: Options) -> Vec<(u8, String)> {
    let mut out = Vec::new();
    let mut level: Option<u8> = None;
    let mut buf = String::new();
    for event in Parser::new_ext(markdown, opts) {
        match event {
            Event::Start(Tag::Heading { level: lv, .. }) => {
                level = Some(lv as u8);
                buf.clear();
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(lv) = level.take() {
                    out.push((lv, buf.trim().to_string()));
                }
            }
            Event::Text(t) | Event::Code(t) if level.is_some() => buf.push_str(&t),
            _ => {}
        }
    }
    out
}

/// 将 Markdown 文本转换为 OOXML `.docx` 字节流，支持按 `image_base` 解析相对路径本地图片。
pub fn markdown_to_docx_with_base(
    markdown: &str,
    image_base: Option<&Path>,
) -> Result<Vec<u8>, String> {
    let mut opts = Options::empty();
    opts.insert(
        Options::ENABLE_STRIKETHROUGH
            | Options::ENABLE_TABLES
            | Options::ENABLE_TASKLISTS
            | Options::ENABLE_MATH
            | Options::ENABLE_DEFINITION_LIST
            | Options::ENABLE_FOOTNOTES,
    );

    // frontmatter 是元信息，不进 Word 正文（与 HTML/PDF 一致）
    let (markdown, _frontmatter) = nmd_core::parser::strip_frontmatter(markdown);
    // 单独一行的 `[TOC]` / `[目录]` 换成 sentinel，解析到它时插入标题清单
    let markdown = crate::replace_toc_markers(markdown);
    let parser = Parser::new_ext(&markdown, opts);
    let mut state = DocxExportState::new(image_base);
    state.footnote_defs = collect_footnote_defs(&markdown);
    state.headings = collect_headings(&markdown, opts);

    for event in parser {
        // 脚注定义块整体跳过：内容由引用处的 Word 原生脚注承载，正文不重复渲染
        match event {
            Event::Start(Tag::FootnoteDefinition(_)) => {
                state.footnote_def_depth += 1;
                continue;
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                state.footnote_def_depth = state.footnote_def_depth.saturating_sub(1);
                continue;
            }
            _ if state.footnote_def_depth > 0 => continue,
            Event::FootnoteReference(label) => {
                let content = state
                    .footnote_defs
                    .iter()
                    .find(|(l, _)| l == label.as_ref())
                    .map(|(_, t)| t.clone())
                    .unwrap_or_default();
                let mut footnote = Footnote::new();
                if !content.is_empty() {
                    footnote.add_content(
                        Paragraph::new().add_run(Run::new().add_text(content).size(18)),
                    );
                }
                state.push_run(Run::new().add_footnote_reference(footnote));
                continue;
            }
            _ => {}
        }
        // 目录块：Word 里排成按层级缩进的标题清单
        if let Event::Html(t) | Event::InlineHtml(t) = &event
            && t.trim() == crate::TOC_SENTINEL
        {
            state.push_toc();
            continue;
        }
        match event {
            Event::Start(tag) => {
                if state.callout.awaiting
                    && !matches!(tag, Tag::Paragraph | Tag::BlockQuote(_))
                    && let Some(pending) = state.callout.cancel()
                {
                    let r = state.styled_run(&pending);
                    state.push_run(r);
                }
                match tag {
                    Tag::Heading { level, .. } => {
                        state.flush_para(false);
                        let style = InlineStyle {
                            bold: true,
                            size_half_pt: heading_half_pt(level),
                            ..InlineStyle::default()
                        };
                        let mut pb = ParaBuilder::new(state.effective_indent(), style);
                        // Word 内置标题样式：导航窗格 / 自动目录 / 交叉引用可识别
                        pb.style_id = Some(match level {
                            HeadingLevel::H1 => "Heading1",
                            HeadingLevel::H2 => "Heading2",
                            HeadingLevel::H3 => "Heading3",
                            HeadingLevel::H4 => "Heading4",
                            HeadingLevel::H5 => "Heading5",
                            HeadingLevel::H6 => "Heading6",
                        });
                        state.current_para = Some(pb);
                    }
                    Tag::Paragraph => {
                        state.flush_para(false);
                        state.ensure_para();
                    }
                    // 定义列表：术语加粗、定义缩进，各自成段
                    Tag::DefinitionList => {
                        state.flush_para(false);
                    }
                    Tag::DefinitionListTitle => {
                        state.flush_para(false);
                        state.definition_indent += 240;
                        state.ensure_para();
                        state.bold = true;
                    }
                    Tag::DefinitionListDefinition => {
                        state.flush_para(false);
                        state.definition_indent += 240;
                        state.ensure_para();
                    }
                    Tag::BlockQuote(_) => {
                        state.flush_para(false);
                        state.quote_depth += 1;
                        state.quote_callouts.push(None);
                        state.callout.reset_for_quote();
                    }
                    Tag::CodeBlock(kind) => {
                        if let Some(pending) = state.callout.cancel() {
                            let r = state.styled_run(&pending);
                            state.push_run(r);
                        }
                        state.code_lang = match kind {
                            CodeBlockKind::Fenced(info) => {
                                info.split_whitespace().next().unwrap_or("").to_string()
                            }
                            CodeBlockKind::Indented => String::new(),
                        };
                        state.flush_para(false);
                        state.in_code_block = true;
                        state.code_buf.clear();
                    }
                    Tag::List(start) => {
                        state.flush_para(false);
                        state.list_stack.push(ListLevel {
                            ordered_next: start,
                        });
                    }
                    Tag::Item => {
                        state.flush_para(false);
                        let prefix = match state.list_stack.last_mut() {
                            Some(ListLevel {
                                ordered_next: Some(n),
                            }) => {
                                let label = format!("{n}. ");
                                *n += 1;
                                label
                            }
                            _ => "• ".to_string(),
                        };
                        state.pending_item_prefix = Some(prefix);
                        state.pending_indent_twips = state.effective_indent();
                    }
                    Tag::Table(_) => {
                        state.flush_para(false);
                        state.table = Some(TableBuilder::new());
                    }
                    Tag::TableHead => {
                        if let Some(tbl) = state.table.as_mut() {
                            tbl.in_head = true;
                            tbl.current_row.clear();
                        }
                    }
                    Tag::TableRow => {
                        if let Some(tbl) = state.table.as_mut() {
                            tbl.in_head = false;
                            tbl.current_row.clear();
                        }
                    }
                    Tag::TableCell => {
                        if let Some(tbl) = state.table.as_mut() {
                            tbl.in_cell = true;
                            tbl.current_cell_paras.clear();
                            state.current_para = Some(ParaBuilder::new(0, InlineStyle::default()));
                        }
                    }
                    Tag::Strong => state.bold = true,
                    Tag::Emphasis => state.italic = true,
                    Tag::Strikethrough => state.strike = true,
                    Tag::Link { dest_url, .. } => {
                        state.current_link = Some((dest_url.to_string(), Vec::new()));
                    }
                    Tag::Image { dest_url, .. } => {
                        state.current_image = Some((dest_url.to_string(), String::new()));
                    }
                    _ => {}
                }
            }
            Event::End(tag_end) => match tag_end {
                TagEnd::Heading(_) => state.flush_para(true),
                TagEnd::Paragraph => state.flush_para(false),
                TagEnd::BlockQuote(_) => {
                    if let Some(pending) = state.callout.cancel() {
                        let r = state.styled_run(&pending);
                        state.push_run(r);
                    }
                    state.flush_para(false);
                    state.quote_depth = state.quote_depth.saturating_sub(1);
                    state.quote_callouts.pop();
                }
                TagEnd::CodeBlock => {
                    state.in_code_block = false;
                    let lang = std::mem::take(&mut state.code_lang);
                    state.push_code_block(&lang);
                }
                TagEnd::DefinitionList => {
                    state.flush_para(false);
                    state.definition_indent = 0;
                }
                TagEnd::DefinitionListTitle => {
                    state.flush_para(false);
                    state.bold = false;
                }
                TagEnd::DefinitionListDefinition => {
                    state.flush_para(false);
                    state.definition_indent = state.definition_indent.saturating_sub(240);
                }
                TagEnd::List(_) => {
                    state.flush_para(false);
                    state.list_stack.pop();
                }
                TagEnd::Item => {
                    state.flush_para(false);
                    state.pending_item_prefix = None;
                }
                TagEnd::TableCell => {
                    state.flush_para(true);
                    if let Some(tbl) = state.table.as_mut() {
                        tbl.in_cell = false;
                        let paras = std::mem::take(&mut tbl.current_cell_paras);
                        let is_head = tbl.in_head;
                        tbl.current_row.push((is_head, paras));
                    }
                }
                TagEnd::TableHead => {
                    if let Some(tbl) = state.table.as_mut() {
                        let row = std::mem::take(&mut tbl.current_row);
                        tbl.rows.push(row);
                        tbl.in_head = false;
                    }
                }
                TagEnd::TableRow => {
                    if let Some(tbl) = state.table.as_mut() {
                        let row = std::mem::take(&mut tbl.current_row);
                        tbl.rows.push(row);
                    }
                }
                TagEnd::Table => {
                    if let Some(tbl) = state.table.take() {
                        state.docx = std::mem::take(&mut state.docx).add_table(tbl.into_table());
                    }
                }
                TagEnd::Strong => state.bold = false,
                TagEnd::Emphasis => state.italic = false,
                TagEnd::Strikethrough => state.strike = false,
                TagEnd::Link => {
                    if let Some((url, runs)) = state.current_link.take() {
                        let mut link = Hyperlink::new(url, HyperlinkType::External);
                        for r in runs {
                            link = link.add_run(r);
                        }
                        state.ensure_para().items.push(ParaItem::Link(link));
                    }
                }
                TagEnd::Image => {
                    if let Some((url, alt)) = state.current_image.take() {
                        state.push_image(&url, &alt);
                    }
                }
                _ => {}
            },
            Event::Text(text) => {
                if let Some((_, alt)) = state.current_image.as_mut() {
                    alt.push_str(&text);
                    continue;
                }
                if state.in_code_block {
                    state.code_buf.push_str(&text);
                    continue;
                }
                let emit_text: String = if state.callout.awaiting {
                    match state.callout.feed_text(&text) {
                        crate::CalloutStep::Buffer => continue,
                        crate::CalloutStep::Detected { spec, rest } => {
                            if let Some(slot) = state.quote_callouts.last_mut() {
                                *slot = Some(spec);
                            }
                            if let Some(pb) = state.current_para.as_mut()
                                && !pb.items.is_empty()
                            {
                                pb.items[0] = ParaItem::Run(Box::new(
                                    Run::new().add_text("▎ ").size(22).color(spec.hex),
                                ));
                            }
                            let mut badge_style = state.active_style();
                            badge_style.bold = true;
                            badge_style.italic = false;
                            badge_style.color = Some(spec.hex);
                            let badge = format!("{} {}", spec.icon, spec.title);
                            state.push_run(make_run(&badge, badge_style));
                            if rest.is_empty() {
                                continue;
                            }
                            format!(" {rest}")
                        }
                        crate::CalloutStep::PassThrough(full) => full,
                    }
                } else {
                    state.callout.skip_softbreak = false;
                    text.to_string()
                };
                let run = if state.current_link.is_some() {
                    let mut style = state.active_style();
                    style.color = Some("2563EB");
                    make_run(&emit_text, style).underline("single")
                } else {
                    state.styled_run(&emit_text)
                };
                state.push_run(run);
            }
            Event::Code(code) => {
                if let Some(pending) = state.callout.cancel() {
                    let r = state.styled_run(&pending);
                    state.push_run(r);
                }
                let run = make_mono_run(&code, state.active_style());
                state.push_run(run);
            }
            Event::InlineMath(ref latex) | Event::DisplayMath(ref latex) => {
                if let Some(pending) = state.callout.cancel() {
                    let r = state.styled_run(&pending);
                    state.push_run(r);
                }
                let is_display = matches!(event, Event::DisplayMath(_));
                let font_size = if is_display { 16.0 } else { 13.0 };
                if let Some((png, pw, ph)) =
                    crate::pdf::render_math_png_colored(latex, is_display, 0x1E293B, font_size)
                {
                    let logical_w = (pw / 2).max(1);
                    let logical_h = (ph / 2).max(1);
                    let (w, h) = if logical_w > MAX_IMAGE_PX {
                        let scaled_h = ((logical_h as u64 * MAX_IMAGE_PX as u64) / logical_w as u64)
                            .max(1) as u32;
                        (MAX_IMAGE_PX, scaled_h)
                    } else {
                        (logical_w, logical_h)
                    };
                    if is_display {
                        state.flush_para(false);
                    }
                    let pic = Pic::new_with_dimensions(png, w, h);
                    state.push_run(Run::new().add_image(pic));
                    if is_display {
                        state.flush_para(false);
                    }
                } else {
                    let mut style = state.active_style();
                    style.italic = true;
                    style.color = Some("4338CA");
                    let run = make_run(latex, style);
                    state.push_run(run);
                }
            }
            Event::TaskListMarker(checked) => {
                state.pending_item_prefix = None;
                let symbol = if checked { "☑ " } else { "☐ " };
                let style = InlineStyle {
                    bold: true,
                    color: Some(if checked { "16A34A" } else { "64748B" }),
                    ..state.active_style()
                };
                state.push_run(make_run(symbol, style));
            }
            Event::SoftBreak => {
                if let Some(pending) = state.callout.cancel() {
                    let r = state.styled_run(&pending);
                    state.push_run(r);
                } else if state.in_code_block {
                    state.code_buf.push('\n');
                } else if state.callout.skip_softbreak {
                    state.callout.skip_softbreak = false;
                    state.flush_para(false);
                } else {
                    state.push_run(state.styled_run(" "));
                }
            }
            Event::HardBreak => {
                if state.in_code_block {
                    state.code_buf.push('\n');
                } else {
                    state.push_run(Run::new().add_break(BreakType::TextWrapping));
                }
            }
            Event::Rule => {
                state.flush_para(false);
                let rule_para = Paragraph::new().add_run(
                    Run::new()
                        .add_text("────────────────────────────────────────")
                        .size(18)
                        .color("CBD5E1"),
                );
                state.docx = state.docx.add_paragraph(rule_para);
            }
            _ => {}
        }
    }

    state.flush_para(false);

    let mut buf = Cursor::new(Vec::new());
    state
        .docx
        .build()
        .pack(&mut buf)
        .map_err(|e| format!("DOCX 打包失败：{e}"))?;
    Ok(buf.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn read_docx_xml(bytes: &[u8]) -> String {
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid docx zip");
        let mut doc_xml = String::new();
        archive
            .by_name("word/document.xml")
            .expect("word/document.xml present")
            .read_to_string(&mut doc_xml)
            .expect("utf-8 document.xml");
        doc_xml
    }

    #[test]
    fn docx_contains_headings_formatting_and_cjk() {
        let md = "# 一级标题\n\n普通段落与**加粗**和*斜体*以及`行内代码`。\n";
        let bytes = markdown_to_docx(md).expect("docx bytes");
        assert!(bytes.starts_with(b"PK"), "DOCX 应为 zip 容器");
        let doc_xml = read_docx_xml(&bytes);
        assert!(doc_xml.contains("一级标题"));
        assert!(doc_xml.contains("加粗"));
        assert!(doc_xml.contains("斜体"));
        assert!(doc_xml.contains("行内代码"));
        assert!(doc_xml.contains("<w:b"));
        assert!(doc_xml.contains("<w:i"));
        // Word 内置 Heading 样式：导航窗格 / 自动目录可识别
        assert!(
            doc_xml.contains("w:val=\"Heading1\""),
            "标题应带 Heading1 样式"
        );
    }

    #[test]
    fn definition_lists_become_bold_terms_and_indented_definitions() {
        let md = "术语甲\n: 第一条定义\n";
        let xml = read_docx_xml(&markdown_to_docx(md).expect("docx"));
        assert!(xml.contains("术语甲"));
        assert!(xml.contains("第一条定义"));
        assert!(xml.contains("<w:b"), "术语应加粗：{xml}");
        assert!(xml.contains("w:left=\"240\""), "定义应缩进：{xml}");
    }

    #[test]
    fn mermaid_block_becomes_an_embedded_png() {
        let md = "```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```\n";
        let bytes = markdown_to_docx(md).expect("docx");
        let doc_xml = read_docx_xml(&bytes);
        assert!(
            doc_xml.contains("<w:drawing>"),
            "图应作为图片嵌入：{doc_xml}"
        );
        assert!(!doc_xml.contains("flowchart TD"), "不应再是代码块");
        // 语法错误：退回灰底代码块
        let broken = markdown_to_docx("```mermaid\nflowchart TD\n  A[开始 --> B{未闭合\n```\n")
            .expect("docx");
        let doc_xml = read_docx_xml(&broken);
        assert!(doc_xml.contains("flowchart"), "源码应作为代码保留");
    }

    #[test]
    fn toc_marker_lists_headings_with_indent() {
        let md = "[TOC]\n\n# 甲\n\n正文\n\n## 乙\n";
        let bytes = markdown_to_docx(md).expect("docx bytes");
        let doc_xml = read_docx_xml(&bytes);
        assert!(!doc_xml.contains("[TOC]"), "不应留下标记原文");
        // 正文里仍各有一份标题
        assert_eq!(
            doc_xml.matches(">甲<").count(),
            2,
            "目录与标题各一次：{doc_xml}"
        );
        assert_eq!(doc_xml.matches(">乙<").count(), 2);
        // 二级标题的那一行有缩进（目录按层级排）
        assert!(
            doc_xml.contains("w:left=\"240\"") || doc_xml.contains("w:left=\""),
            "目录行应有层级缩进"
        );
        // 句中的 `[TOC]` 只是普通文字
        let inline = read_docx_xml(&markdown_to_docx("见 [TOC] 一节\n").unwrap());
        assert!(inline.contains("见"), "普通文字应在：{inline}");
        assert!(inline.contains("TOC"), "标记应作为文字保留：{inline}");
    }

    #[test]
    fn docx_exports_footnotes() {
        let md = "正文有脚注[^1]。\n\n[^1]: 这是脚注的内容。\n";
        let bytes = markdown_to_docx(md).expect("docx bytes");
        let doc_xml = read_docx_xml(&bytes);
        // 引用以 footnoteReference 呈现；定义不再以字面量重复出现
        assert!(doc_xml.contains("footnoteReference"), "正文应含脚注引用");
        assert!(!doc_xml.contains("[^1]"), "引用不应保留字面标记");
        assert!(
            !doc_xml.contains("这是脚注的内容"),
            "定义不应重复出现在正文"
        );

        // 脚注内容进入 footnotes.xml
        let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).expect("valid docx zip");
        let mut fn_xml = String::new();
        archive
            .by_name("word/footnotes.xml")
            .expect("footnotes.xml present")
            .read_to_string(&mut fn_xml)
            .expect("utf-8 footnotes.xml");
        assert!(
            fn_xml.contains("这是脚注的内容"),
            "脚注内容应进入 footnotes.xml"
        );
    }

    #[test]
    fn docx_exports_tables_lists_tasks_quotes_links_and_code_blocks() {
        let md = "\
> 引用内容\n\n\
- 无序项目\n\
  1. 有序子项\n\
- [x] 已完成任务\n\
- [ ] 待办任务\n\n\
[官网链接](https://example.com)\n\n\
| 列A | 列B |\n\
| --- | --- |\n\
| 值1 | 值2 |\n\n\
```rust\nlet x = 42;\n```\n";

        let bytes = markdown_to_docx(md).expect("rich docx bytes");
        let doc_xml = read_docx_xml(&bytes);

        assert!(doc_xml.contains("引用内容"));
        assert!(doc_xml.contains("无序项目"));
        assert!(doc_xml.contains("1. "));
        assert!(doc_xml.contains("有序子项"));
        assert!(doc_xml.contains("☑ "));
        assert!(doc_xml.contains("☐ "));
        assert!(doc_xml.contains("官网链接"));
        assert!(doc_xml.contains("w:hyperlink"));
        assert!(doc_xml.contains("<w:tbl>"));
        assert!(doc_xml.contains("列A"));
        assert!(doc_xml.contains("值2"));
        assert!(doc_xml.contains("F1F5F9"));
        assert!(doc_xml.contains("let x = 42;"));
        assert!(doc_xml.contains("F8FAFC"));
    }

    #[test]
    fn docx_embeds_local_png_image_and_falls_back_for_missing() {
        let dir = std::env::temp_dir().join(format!("nmd_docx_img_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("mkdir");
        let img_path = dir.join("pixel.png");
        let img = image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]));
        img.save(&img_path).expect("save png");

        let md = "![红点](pixel.png)\n\n![缺失](missing.png)\n";
        let bytes = markdown_to_docx_with_base(md, Some(&dir)).expect("docx with image");
        let doc_xml = read_docx_xml(&bytes);
        assert!(doc_xml.contains("w:drawing"), "本地 PNG 应内嵌为 DrawingML");
        assert!(doc_xml.contains("[图片: 缺失]"), "缺失图片应回退文本占位");

        let mut archive = zip::ZipArchive::new(Cursor::new(&bytes)).expect("zip");
        assert!(
            archive.by_name("word/media/image1.png").is_ok()
                || (0..archive.len())
                    .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
                    .any(|n| n.starts_with("word/media/")),
            "zip 内应包含 word/media/ 图片文件"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn docx_embeds_math_png_and_styles_callouts() {
        let md = "> [!NOTE]\n> 提示正文\n\n行内 $x^2 + 1$ 与块级：\n\n$$\n\\frac{1}{2}\n$$\n";
        let bytes = markdown_to_docx(md).expect("docx with math and callout");
        let doc_xml = read_docx_xml(&bytes);
        assert!(doc_xml.contains("NOTE"), "DOCX 应导出 Callout 标题");
        assert!(doc_xml.contains("2563EB"), "NOTE Callout 应带蓝色强调色");
        assert!(doc_xml.contains("提示正文"));
        assert!(doc_xml.contains("w:drawing"), "公式应渲染为 PNG 内嵌");
    }
}

//! PDF 导出与公式排版渲染（typst 0.15 + typst-svg + resvg）。
//!
//! 管线：
//! - Markdown → typst 源（pulldown-cmark 事件映射，支持有序/无序/任务列表、数学公式、表格、图片占位）
//! - 系统字体全局缓存（`OnceLock` 只扫描一次字体目录，提速 20×）
//! - 块级公式 → `typst::compile` → `typst_svg::svg` → `resvg` 光栅化为 BGRA 像素供编辑器预览

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use typst::Library;
use typst::LibraryExt;
use typst::diag::{FileError, FileResult};
use typst::ecow::eco_format;
use typst::foundations::{Bytes, Datetime};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::utils::LazyHash;
use typst_pdf::PdfOptions;

static SYSTEM_FONTS: OnceLock<(Vec<Font>, FontBook)> = OnceLock::new();

fn cached_system_fonts() -> &'static (Vec<Font>, FontBook) {
    SYSTEM_FONTS.get_or_init(collect_system_fonts)
}

/// 将常见 LaTeX 数学表达式转为等价的 Typst 数学语法，便于内置 Typst 引擎排版。
pub fn latex_to_typst_math(latex: &str) -> String {
    let mut s = latex.trim().to_string();
    // 常见 LaTeX 结构宏转换为 Typst 函数调用：\frac{a}{b} -> frac(a, b)
    s = replace_two_arg_macro(&s, "\\frac", "frac");
    s = replace_one_arg_macro(&s, "\\sqrt", "sqrt");
    s = replace_one_arg_text_macro(&s, "\\text");
    s = replace_one_arg_text_macro(&s, "\\mathrm");

    const REPLACEMENTS: &[(&str, &str)] = &[
        ("\\left(", "("),
        ("\\right)", ")"),
        ("\\left[", "["),
        ("\\right]", "]"),
        ("\\left\\{", "{"),
        ("\\right\\}", "}"),
        ("\\left|", "|"),
        ("\\right|", "|"),
        ("\\cdot", "dot "),
        ("\\times", "times "),
        ("\\div", "div "),
        ("\\pm", "plus.minus "),
        ("\\leq", "<="),
        ("\\le", "<="),
        ("\\geq", ">="),
        ("\\ge", ">="),
        ("\\neq", "!="),
        ("\\ne", "!="),
        ("\\approx", "approx "),
        ("\\equiv", "equiv "),
        ("\\infty", "infinity "),
        ("\\to", "-> "),
        ("\\rightarrow", "-> "),
        ("\\leftarrow", "<- "),
        ("\\Rightarrow", "=> "),
        ("\\sum", "sum"),
        ("\\prod", "product"),
        ("\\int", "integral"),
        ("\\partial", "partial"),
        ("\\nabla", "nabla"),
        ("\\forall", "forall "),
        ("\\exists", "exists "),
        ("\\in", "in "),
        ("\\notin", "in.not "),
        ("\\subset", "subset "),
        ("\\cup", "union "),
        ("\\cap", "sect "),
        ("\\alpha", "alpha "),
        ("\\beta", "beta "),
        ("\\gamma", "gamma "),
        ("\\delta", "delta "),
        ("\\epsilon", "epsilon "),
        ("\\theta", "theta "),
        ("\\lambda", "lambda "),
        ("\\mu", "mu "),
        ("\\pi", "pi "),
        ("\\sigma", "sigma "),
        ("\\phi", "phi "),
        ("\\omega", "omega "),
        ("\\Delta", "Delta "),
        ("\\Sigma", "Sigma "),
        ("\\Omega", "Omega "),
        ("\\quad", " quad "),
        ("\\qquad", " wide "),
        ("\\,", " thin "),
        ("\\\\", " \\ "),
    ];
    for &(from, to) in REPLACEMENTS {
        s = s.replace(from, to);
    }
    // `^{...}` / `_{...}` -> `^(...)` / `_(...)`
    s = convert_script_braces(&s);
    // 清除其余未识别命令前导反斜杠，避免 Typst 报未知转义
    s.replace('\\', " ")
}

fn find_brace_group(s: &str, open_idx: usize) -> Option<(usize, &str)> {
    if !s[open_idx..].starts_with('{') {
        return None;
    }
    let mut depth = 0usize;
    for (off, ch) in s[open_idx..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some((open_idx + off, &s[open_idx + 1..open_idx + off]));
                }
            }
            _ => {}
        }
    }
    None
}

fn replace_two_arg_macro(input: &str, macro_name: &str, typst_fn: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(macro_name) {
        out.push_str(&rest[..pos]);
        let after = rest[pos + macro_name.len()..].trim_start();
        if let Some((end1, arg1)) = find_brace_group(after, 0) {
            let after1 = after[end1 + 1..].trim_start();
            if let Some((end2, arg2)) = find_brace_group(after1, 0) {
                let r1 = replace_two_arg_macro(arg1, macro_name, typst_fn);
                let r2 = replace_two_arg_macro(arg2, macro_name, typst_fn);
                out.push_str(&format!("{typst_fn}({r1}, {r2})"));
                rest = &after1[end2 + 1..];
                continue;
            }
        }
        out.push_str(macro_name);
        rest = &rest[pos + macro_name.len()..];
    }
    out.push_str(rest);
    out
}

fn replace_one_arg_macro(input: &str, macro_name: &str, typst_fn: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(macro_name) {
        out.push_str(&rest[..pos]);
        let after = rest[pos + macro_name.len()..].trim_start();
        if let Some((end1, arg1)) = find_brace_group(after, 0) {
            out.push_str(&format!("{typst_fn}({arg1})"));
            rest = &after[end1 + 1..];
            continue;
        }
        out.push_str(macro_name);
        rest = &rest[pos + macro_name.len()..];
    }
    out.push_str(rest);
    out
}

fn replace_one_arg_text_macro(input: &str, macro_name: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find(macro_name) {
        out.push_str(&rest[..pos]);
        let after = rest[pos + macro_name.len()..].trim_start();
        if let Some((end1, arg1)) = find_brace_group(after, 0) {
            out.push('"');
            out.push_str(&arg1.replace('"', "\\\""));
            out.push('"');
            rest = &after[end1 + 1..];
            continue;
        }
        out.push_str(macro_name);
        rest = &rest[pos + macro_name.len()..];
    }
    out.push_str(rest);
    out
}

fn convert_script_braces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if (bytes[i] == b'^' || bytes[i] == b'_')
            && i + 1 < bytes.len()
            && bytes[i + 1] == b'{'
            && let Some((end, inner)) = find_brace_group(input, i + 1)
        {
            out.push(bytes[i] as char);
            out.push('(');
            out.push_str(&convert_script_braces(inner));
            out.push(')');
            i = end + 1;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// Markdown → typst 源码。
pub fn markdown_to_typst(markdown: &str, image_base: Option<&Path>) -> String {
    let mut out = String::from(
        "#set page(paper: \"a4\", margin: 2cm, numbering: \"1 / 1\")\n\
         #set text(font: (\"Noto Sans CJK SC\", \"DejaVu Sans\"), size: 11pt, lang: \"zh\")\n\
         #set par(justify: true)\n\n",
    );

    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut pending_item = false;
    let mut in_image = false;

    for event in Parser::new_ext(markdown, options) {
        if pending_item && !matches!(event, Event::TaskListMarker(_)) {
            pending_item = false;
            let ordered = list_stack.last().copied().flatten().is_some();
            if matches!(event, Event::Start(Tag::Item)) {
                out.push_str(&format!("{}\n", list_marker(list_stack.len(), ordered)));
            } else {
                out.push_str(&list_marker(list_stack.len(), ordered));
            }
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                let hashes = "=".repeat(level as usize);
                out.push_str(&hashes);
                out.push(' ');
            }
            Event::End(TagEnd::Heading(_)) => out.push('\n'),
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => out.push('\n'),
            Event::Start(Tag::Strong) => out.push('*'),
            Event::End(TagEnd::Strong) => out.push('*'),
            Event::Start(Tag::Emphasis) => out.push('_'),
            Event::End(TagEnd::Emphasis) => out.push('_'),
            Event::Start(Tag::Strikethrough) => out.push_str("#strike["),
            Event::End(TagEnd::Strikethrough) => out.push(']'),
            Event::Start(Tag::Link { dest_url, .. }) => {
                out.push_str(&format!("#link(\"{}\")[", escape_typst(&dest_url)));
            }
            Event::End(TagEnd::Link) => out.push(']'),
            Event::Start(Tag::List(start)) => list_stack.push(start),
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
                out.push('\n');
            }
            Event::Start(Tag::Item) => {
                pending_item = true;
            }
            Event::End(TagEnd::Item) => {}
            Event::TaskListMarker(checked) => {
                pending_item = false;
                let mark = if checked { "x" } else { " " };
                out.push_str(&format!(
                    "{}#box(stroke: 1pt + black, inset: 3pt)[{mark}] ",
                    list_indent(list_stack.len())
                ));
            }
            Event::Start(Tag::BlockQuote(_)) => out.push_str("#quote["),
            Event::End(TagEnd::BlockQuote(_)) => out.push_str("]\n"),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                out.push_str(&format!("```{}\n", escape_typst(&info)));
            }
            Event::Start(Tag::CodeBlock(_)) => out.push_str("```\n"),
            Event::End(TagEnd::CodeBlock) => out.push_str("```\n\n"),
            Event::Start(Tag::Table { .. }) => {
                out.push_str("#table(\n  columns: auto,\n");
            }
            Event::End(TagEnd::Table) => out.push_str(")\n\n"),
            Event::Start(Tag::TableHead) => {}
            Event::End(TagEnd::TableHead) => {}
            Event::Start(Tag::TableRow) => {}
            Event::End(TagEnd::TableRow) => {}
            Event::Start(Tag::TableCell) => out.push('['),
            Event::End(TagEnd::TableCell) => out.push_str("],"),
            Event::Rule => out.push_str("#line(length: 100%)\n\n"),
            Event::Start(Tag::Image { dest_url, .. }) => {
                in_image = true;
                let resolved = resolve_image(&dest_url, image_base);
                let resolved_path = Path::new(&resolved);
                let missing_on_disk =
                    image_base.is_some_and(|b| b.exists()) && !resolved_path.exists();
                if missing_on_disk {
                    out.push_str(&format!(
                        "#rect(stroke: 0.6pt + gray, inset: 6pt)[[图片缺失: {}]]\n\n",
                        escape_typst(&dest_url)
                    ));
                } else {
                    out.push_str(&format!(
                        "#image(\"{}\", width: 80%)\n\n",
                        escape_typst(&resolved)
                    ));
                }
            }
            Event::End(TagEnd::Image) => {
                in_image = false;
            }
            Event::Text(_) if in_image => {}
            Event::Text(t) => out.push_str(&escape_typst(&t)),
            Event::Code(t) => out.push_str(&format!("`{}`", escape_typst(&t))),
            Event::InlineMath(latex) => {
                out.push('$');
                out.push_str(&latex_to_typst_math(&latex));
                out.push('$');
            }
            Event::DisplayMath(latex) => {
                out.push_str("$ ");
                out.push_str(&latex_to_typst_math(&latex));
                out.push_str(" $\n\n");
            }
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str(" \\ \\\n"),
            Event::FootnoteReference(label) => {
                out.push_str(&format!("^\\[{}\\]", escape_typst(&label)));
            }
            Event::Html(_) | Event::InlineHtml(_) => {}
            _ => {}
        }
    }
    out
}

/// 列表项缩进（嵌套层级 → 前导空格）。
fn list_indent(list_depth: usize) -> String {
    "  ".repeat(list_depth.saturating_sub(1))
}

/// 列表项标记（有序 `+ `、无序 `- `）。
fn list_marker(list_depth: usize, ordered: bool) -> String {
    let prefix = if ordered { "+ " } else { "- " };
    format!("{}{prefix}", list_indent(list_depth))
}

/// 转义 typst 标记字符。
fn escape_typst(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '#' | '$' | '%' | '&' | '*' | '_' | '\\' | '[' | ']' | '~' | '@' | '\'' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// 图片路径解析：相对路径以文档目录为基准转为绝对路径。
fn resolve_image(url: &str, image_base: Option<&Path>) -> String {
    let path = Path::new(url);
    if path.is_absolute() {
        return url.to_string();
    }
    match image_base {
        Some(base) => base.join(url).to_string_lossy().into_owned(),
        None => url.to_string(),
    }
}

// ---------------------------------------------------------------------------
// World 实现：全局缓存系统字体 + 文件访问
// ---------------------------------------------------------------------------

/// typst 编译所需的 World 实现（复用全局字体缓存）。
pub struct TypstWorld {
    library: LazyHash<Library>,
    book: &'static FontBook,
    fonts: &'static Vec<Font>,
    main: LazyHash<Source>,
}

impl TypstWorld {
    /// 用给定 typst 源构建 World（复用全局系统字体缓存）。
    pub fn new(typst_source: &str) -> Self {
        let (fonts, book) = cached_system_fonts();
        let main = Source::detached(eco_format!("{typst_source}"));
        Self {
            library: LazyHash::new(Library::default()),
            book,
            fonts,
            main: LazyHash::new(main),
        }
    }
}

/// 递归收集系统字体（Fedora/Linux 常规目录，全局仅执行一次）。
fn collect_system_fonts() -> (Vec<Font>, FontBook) {
    let mut fonts = Vec::new();
    let mut book = FontBook::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots = vec![
        PathBuf::from("/usr/share/fonts"),
        PathBuf::from("/usr/local/share/fonts"),
    ];
    if let Some(home) = home {
        roots.push(home.join(".local/share/fonts"));
        roots.push(home.join(".fonts"));
    }
    let mut queue: Vec<PathBuf> = roots;
    while let Some(dir) = queue.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                queue.push(path);
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let data = Bytes::new(bytes);
            let face_count = if ext == "ttc" {
                ttf_parser::fonts_in_collection(&data).unwrap_or(1)
            } else {
                1
            };
            for index in 0..face_count {
                if let Some(font) = Font::new(data.clone(), index) {
                    book.push(font.info().clone());
                    fonts.push(font);
                }
            }
        }
    }
    (fonts, book)
}

impl typst::World for TypstWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        // 借用全局静态 FontBook（仅构造一次轻量引用）
        static LAZY_BOOK: OnceLock<LazyHash<FontBook>> = OnceLock::new();
        LAZY_BOOK.get_or_init(|| LazyHash::new(self.book.clone()))
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok((*self.main).clone())
        } else {
            Err(FileError::NotFound(PathBuf::from(
                id.vpath().get_with_slash(),
            )))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let vpath = id.vpath().get_with_slash();
        match fs::read(vpath) {
            Ok(bytes) => Ok(Bytes::new(bytes)),
            Err(err) => Err(match err.kind() {
                std::io::ErrorKind::NotFound => FileError::NotFound(PathBuf::from(vpath)),
                std::io::ErrorKind::PermissionDenied => FileError::AccessDenied,
                _ => FileError::Other(Some(eco_format!("{}", err))),
            }),
        }
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.get(index).cloned()
    }

    fn today(&self, _offset: Option<typst::foundations::Duration>) -> Option<Datetime> {
        None
    }
}

/// 将 LaTeX 数学公式编译为纯矢量 SVG 字符串（供 HTML 导出内嵌；失败返回 None）。
pub fn render_math_svg(latex: &str, display: bool, font_size_pt: f32) -> Option<String> {
    let typst_expr = latex_to_typst_math(latex);
    if typst_expr.trim().is_empty() {
        return None;
    }
    let pt = font_size_pt.clamp(10.0, 24.0);
    let math_line = if display {
        format!("$ {typst_expr} $")
    } else {
        format!("${typst_expr}$")
    };
    let margin = if display { "4pt" } else { "1pt" };
    let src = format!(
        "#set page(width: auto, height: auto, margin: {margin}, fill: none)\n\
         #set text(size: {pt:.1}pt, fill: rgb(\"#1f2430\"))\n\
         {math_line}\n"
    );
    let world = TypstWorld::new(&src);
    let doc: typst_layout::PagedDocument = typst::compile(&world).output.ok()?;
    let page = doc.pages().first()?;
    Some(typst_svg::svg(
        page,
        &typst_svg::SvgOptions {
            render_bleed: false,
            pretty: false,
        },
    ))
}

/// 将块级 LaTeX 数学公式编译为 SVG 再光栅化为 BGRA 像素缓冲（用于 GPUI 渲染排版公式）。
pub fn render_math_block_bgra(
    latex: &str,
    dark: bool,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    let typst_expr = latex_to_typst_math(latex);
    if typst_expr.trim().is_empty() {
        return None;
    }
    let fg_hex = if dark { "#cdd6f4" } else { "#1f2430" };
    let pt = (font_size * 0.85).clamp(11.0, 24.0);
    let src = format!(
        "#set page(width: auto, height: auto, margin: 6pt, fill: none)\n\
         #set text(size: {pt:.1}pt, fill: rgb(\"{fg_hex}\"))\n\
         $ {typst_expr} $\n"
    );
    let world = TypstWorld::new(&src);
    let doc: typst_layout::PagedDocument = typst::compile(&world).output.ok()?;
    let page = doc.pages().first()?;
    let svg_str = typst_svg::svg(
        page,
        &typst_svg::SvgOptions {
            render_bleed: false,
            pretty: false,
        },
    );
    let tree = resvg::usvg::Tree::from_str(&svg_str, &resvg::usvg::Options::default()).ok()?;
    let sz = tree.size();
    let scale = 2.0f32;
    let pw = (sz.width() * scale).ceil().max(1.0) as u32;
    let ph = (sz.height() * scale).ceil().max(1.0) as u32;
    if pw > 4096 || ph > 2048 {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut bgra = pixmap.take();
    // tiny_skia 输出预乘 RGBA，转为非预乘 BGRA 供 GPUI RenderImage 使用
    for px in bgra.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = 255.0 / a as f32;
            px[0] = (px[0] as f32 * af).min(255.0) as u8;
            px[1] = (px[1] as f32 * af).min(255.0) as u8;
            px[2] = (px[2] as f32 * af).min(255.0) as u8;
        }
        px.swap(0, 2);
    }
    Some((bgra, pw, ph))
}

/// Markdown → PDF 字节流（编译约数十到数百毫秒，建议后台线程调用）。
pub fn markdown_to_pdf(markdown: &str, doc_dir: Option<&Path>) -> Result<Vec<u8>, String> {
    let typst_source = markdown_to_typst(markdown, doc_dir);
    let world = TypstWorld::new(&typst_source);
    let document = typst::compile(&world).output.map_err(|errors| {
        errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    typst_pdf::pdf(&document, &PdfOptions::default()).map_err(|errors| {
        errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heading_and_paragraph_mapping() {
        let src = markdown_to_typst("# 标题\n\n正文 **加粗** `_code_`", None);
        assert!(
            src.starts_with("#set page(paper: \"a4\""),
            "缺页面设置：{src}"
        );
        assert!(src.contains("= 标题"), "缺标题：{src}");
        assert!(src.contains("*加粗*"), "缺粗体：{src}");
    }

    #[test]
    fn typst_special_chars_escaped() {
        let src = markdown_to_typst("价格 #100 与 @用户 与 100% 可靠", None);
        assert!(src.contains("\\#100"), "缺 # 转义：{src}");
        assert!(src.contains("\\@用户"), "缺 @ 转义：{src}");
        assert!(src.contains("100\\%"), "缺 % 转义：{src}");
    }

    #[test]
    fn image_paths_resolved_to_absolute() {
        let base = Path::new("/home/zy/docs");
        let src = markdown_to_typst("![图](pic.png)", Some(base));
        assert!(src.contains("/home/zy/docs/pic.png"), "缺绝对路径：{src}");
    }

    #[test]
    fn table_mapping() {
        let src = markdown_to_typst("| a | b |\n| --- | --- |\n| 1 | 2 |", None);
        assert!(src.contains("#table("), "缺表格：{src}");
    }

    #[test]
    fn ordered_list_and_math_translate_to_typst() {
        let src = markdown_to_typst("1. 第一项\n2. 第二项\n\n$$\\frac{a}{b} + \\sum x_i$$", None);
        assert!(src.contains("+ 第一项"), "有序列表应映射为 +：{src}");
        assert!(
            src.contains("frac(a, b)"),
            "LaTeX \\frac 应映射为 Typst frac：{src}"
        );
        assert!(src.contains("sum"), "LaTeX \\sum 应映射为 Typst sum：{src}");
    }

    #[test]
    fn compile_smoke_produces_pdf() {
        let markdown =
            "# 中文标题\n\n正文 **加粗** 与表格：\n\n| a | b |\n| --- | --- |\n| 1 | 2 |";
        let pdf = markdown_to_pdf(markdown, None).expect("编译失败");
        assert!(pdf.starts_with(b"%PDF"), "非 PDF 输出");
        assert!(pdf.len() > 1000);
    }

    #[test]
    fn math_block_renders_nonempty_pixmap() {
        let rendered = render_math_block_bgra(r"\frac{E}{m} = c^2", false, 18.0);
        let (bytes, w, h) = rendered.expect("Typst+resvg 应成功光栅化数学公式");
        assert!(w > 10 && h > 10);
        assert_eq!(bytes.len(), (w * h * 4) as usize);
        assert!(
            bytes.iter().skip(3).step_by(4).any(|&a| a > 0),
            "应包含非透明前景像素"
        );
    }

    #[test]
    fn task_list_checkboxes_preserve_checked_state() {
        let src = markdown_to_typst("- [x] 已完成\n- [ ] 待办", None);
        let first = src.find("#box").expect("缺勾选框");
        let second = src[first + 4..].find("#box").expect("缺第二个勾选框") + first + 4;
        assert!(
            src[first..second].contains("[x]"),
            "第一项应为已勾选：{src}"
        );
        assert!(src[second..].contains("[ ]"), "第二项应为未勾选：{src}");
    }
}

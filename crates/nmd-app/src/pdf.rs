//! PDF 导出（计划书 3.4：typst 库嵌入，显式注册中文字体）。
//!
//! 管线：Markdown → typst 源（pulldown-cmark 事件映射）→ TypstWorld
//! （系统字体收集，含 Noto Sans CJK；图片按绝对路径访问）→
//! typst::compile → typst_pdf::pdf → 字节流。

use std::fs;
use std::path::{Path, PathBuf};

use typst::ecow::eco_format;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use typst::diag::{FileError, FileResult};
use typst::foundations::{Bytes, Datetime};
use typst::LibraryExt;

use typst::utils::LazyHash;

use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook};
use typst::Library;
use typst_pdf::PdfOptions;

/// Markdown → typst 源码。
pub fn markdown_to_typst(markdown: &str, image_base: Option<&Path>) -> String {
    let mut out = String::from(
        "#set page(paper: \"a4\", margin: 2cm)\n\
         #set text(font: (\"Noto Sans CJK SC\", \"DejaVu Sans\"), size: 11pt, lang: \"zh\")\n\
         #set par(justify: true)\n\n",
    );

    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut list_depth = 0usize;
    // Start(Item) 已发生但 bullet 未发射（等 TaskListMarker 区分任务项）
    let mut pending_item = false;

    for event in Parser::new_ext(markdown, options) {
        // 行首 bullet 延迟到任务标记之后发射（pulldown 顺序：Start(Item)
        // → TaskListMarker → 内容）；任务项用勾选框替代普通 bullet。
        // flush 落在下一个 Start(Item) 上说明上一项是空项：bullet 独占一行。
        if pending_item && !matches!(event, Event::TaskListMarker(_)) {
            pending_item = false;
            if matches!(event, Event::Start(Tag::Item)) {
                out.push_str(&format!("{}- \n", list_indent(list_depth)));
            } else {
                out.push_str(&item_bullet(list_depth));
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
            Event::Start(Tag::List(_)) => list_depth += 1,
            Event::End(TagEnd::List(_)) => {
                list_depth = list_depth.saturating_sub(1);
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
                    list_indent(list_depth)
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
                // 列数在表头行结束时确定：占位，End(Table) 前补齐
                out.push_str("#table(\n  columns: auto,\n");
                let _ = 0;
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
                let resolved = resolve_image(&dest_url, image_base);
                out.push_str(&format!(
                    "#image(\"{}\", width: 80%)\n\n",
                    escape_typst(&resolved)
                ));
            }
            Event::End(TagEnd::Image) => {}
            Event::Text(t) => out.push_str(&escape_typst(&t)),
            Event::Code(t) => out.push_str(&format!("`{}`", escape_typst(&t))),
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak => out.push_str(" \\ \\\n"),
            Event::Html(_) | Event::InlineHtml(_) | Event::FootnoteReference(_) => {}
            Event::InlineMath(_) | Event::DisplayMath(_) => {}
            _ => {}
        }
    }
    out
}

/// 列表项缩进（嵌套层级 → 前导空格）。
fn list_indent(list_depth: usize) -> String {
    "  ".repeat(list_depth.saturating_sub(1))
}

/// 非任务列表项的 bullet（延迟发射；任务项走 TaskListMarker 勾选框分支）。
fn item_bullet(list_depth: usize) -> String {
    format!("{}- ", list_indent(list_depth))
}

/// 转义 typst 标记字符。
fn escape_typst(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '#' | '$' | '%' | '&' | '*' | '_' | '\\' | '[' | ']' | '~' | '@' | '\'' | '<'
            | '>' => {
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
// World 实现：系统字体收集 + 文件访问
// ---------------------------------------------------------------------------

/// typst 编译所需的 World 实现。
pub struct TypstWorld {
    library: LazyHash<Library>,
    book: LazyHash<FontBook>,
    fonts: Vec<Font>,
    main: LazyHash<Source>,
}

impl TypstWorld {
    /// 用给定 typst 源构建 World（图片路径已在映射时转绝对路径）。
    pub fn new(typst_source: &str) -> Self {
        let (fonts, book) = collect_system_fonts();
        let main = Source::detached(eco_format!("{typst_source}"));
        Self {
            library: LazyHash::new(Library::default()),
            book: LazyHash::new(book),
            fonts,
            main: LazyHash::new(main),
        }
    }
}

/// 递归收集系统字体（Fedora/Linux 常规目录）。
fn collect_system_fonts() -> (Vec<Font>, FontBook) {
    let mut fonts = Vec::new();
    let mut book = FontBook::new();
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts")];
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
        &self.book
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok((*self.main).clone())
        } else {
            Err(FileError::NotFound(PathBuf::from(id.vpath().get_with_slash())))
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

/// Markdown → PDF 字节流（编译约数百毫秒，建议后台线程调用）。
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
        assert!(src.starts_with("#set page(paper: \"a4\""), "缺页面设置：{src}");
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
    fn compile_smoke_produces_pdf() {
        // 依赖系统字体（本机已装 Noto Sans CJK SC）
        let markdown = "# 中文标题\n\n正文 **加粗** 与表格：\n\n| a | b |\n| --- | --- |\n| 1 | 2 |";
        let pdf = markdown_to_pdf(markdown, None).expect("编译失败");
        assert!(pdf.starts_with(b"%PDF"), "非 PDF 输出");
        assert!(pdf.len() > 1000);
    }

    #[test]
    fn task_list_checkboxes_preserve_checked_state() {
        let src = markdown_to_typst("- [x] 已完成\n- [ ] 待办", None);
        let first = src.find("#box").expect("缺勾选框");
        let second = src[first + 4..].find("#box").expect("缺第二个勾选框") + first + 4;
        assert!(src[first..second].contains("[x]"), "第一项应为已勾选：{src}");
        assert!(src[second..].contains("[ ]"), "第二项应为未勾选：{src}");
    }
}

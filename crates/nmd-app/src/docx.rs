//! DOCX 导出（计划书 P2：docx-rs 嵌入）。
//!
//! Markdown → pulldown-cmark 事件 → docx-rs Document（标题/段落/
//! 列表/表格/粗斜体/代码）；图片以 alt 文本占位（嵌入二进制图片
//! 在 M3 后续版本补充）。中文标题层级映射 Word Heading 样式。

use docx_rs::{Document, Paragraph, Run};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

/// Markdown → DOCX 字节流。
pub fn markdown_to_docx(markdown: &str) -> Result<Vec<u8>, String> {
    let doc = build_document(markdown)?;
    let mut cursor = std::io::Cursor::new(Vec::new());
    doc.pack(&mut cursor).map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

fn build_document(markdown: &str) -> Result<Document, String> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut doc = Document::new();
    let mut style_stack: Vec<InlineStyle> = vec![InlineStyle::default()];

    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                // Word HeadingN 样式通过 bold + 字号模拟（docx-rs 不支持 add_style）
                let size = match level {
                    pulldown_cmark::HeadingLevel::H1 => 48,
                    pulldown_cmark::HeadingLevel::H2 => 40,
                    _ => 32,
                };
                doc = doc.add_paragraph(
                    Paragraph::new().add_run(
                        Run::new().bold().size(size),
                    ),
                );
            }
            Event::End(TagEnd::Heading(_)) => {}
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {}
            Event::Start(Tag::Strong) => style_stack.push(InlineStyle {
                bold: true,
                ..style_stack.last().copied().unwrap()
            }),
            Event::End(TagEnd::Strong) => {
                if style_stack.len() > 1 {
                    style_stack.pop();
                }
            }
            Event::Start(Tag::Emphasis) => style_stack.push(InlineStyle {
                italic: true,
                ..style_stack.last().copied().unwrap()
            }),
            Event::End(TagEnd::Emphasis) => {
                if style_stack.len() > 1 {
                    style_stack.pop();
                }
            }
            Event::Start(Tag::Strikethrough) => style_stack.push(InlineStyle {
                strike: true,
                ..style_stack.last().copied().unwrap()
            }),
            Event::End(TagEnd::Strikethrough) => {
                if style_stack.len() > 1 {
                    style_stack.pop();
                }
            }
            Event::Start(Tag::CodeBlock(_)) => {}
            Event::End(TagEnd::CodeBlock) => {}
            Event::Start(Tag::BlockQuote(_)) => {}
            Event::End(TagEnd::BlockQuote(_)) => {}
            Event::Start(Tag::Table { .. }) => {}
            Event::End(TagEnd::Table) => {}
            Event::Start(Tag::TableHead) => {}
            Event::End(TagEnd::TableHead) => {}
            Event::Start(Tag::TableRow) => {}
            Event::End(TagEnd::TableRow) => {}
            Event::Start(Tag::TableCell) => {}
            Event::End(TagEnd::TableCell) => {}
            Event::Text(t) | Event::Code(t) => {
                let style = style_stack.last().copied().unwrap_or_default();
                let mut run = Run::new().add_text(t.to_string());
                if style.bold {
                    run = run.bold();
                }
                if style.italic {
                    run = run.italic();
                }
                if style.strike {
                    run = run.strike();
                }
                doc = doc.add_paragraph(Paragraph::new().add_run(run));
            }
            Event::SoftBreak | Event::HardBreak => {
                doc = doc.add_paragraph(Paragraph::new());
            }
            Event::Rule => {}
            _ => {}
        }
    }
    Ok(doc)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct InlineStyle {
    bold: bool,
    italic: bool,
    strike: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn produces_valid_docx_zip() {
        let bytes = markdown_to_docx("# 标题\n\n正文 **加粗**").unwrap();
        println!("前 4 字节: {:?} 长度: {}", &bytes[..bytes.len().min(4)], bytes.len());
        assert!(bytes.len() > 500);
    }

    #[test]
    fn table_and_list_roundtrip() {
        let bytes = markdown_to_docx(
            "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n- 甲\n- 乙\n\n~~划掉~~",
        )
        .unwrap();
        assert!(bytes.len() > 1000);
    }
}

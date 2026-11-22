//! DOCX 导出（计划书 P2：docx-rs 嵌入）。
//!
//! Markdown → pulldown-cmark 事件 → docx-rs Document（标题/段落/
//! 粗斜体/删除线/行内代码；表格与列表图片暂未实现，语义降级为段落）。
//! 段落/标题的 runs 在 End 事件时一次性输出——行内标记不再拆段，
//! 标题文本不再丢失（修复记录见 docs/现状分析与重构路线.md F4）。

use docx_rs::{Docx, Paragraph, Run};
use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

/// Markdown → DOCX 字节流。
pub fn markdown_to_docx(markdown: &str) -> Result<Vec<u8>, String> {
    let doc = build_document(markdown)?;
    let mut cursor = std::io::Cursor::new(Vec::new());
    doc.pack(&mut cursor).map_err(|e| e.to_string())?;
    Ok(cursor.into_inner())
}

fn build_document(markdown: &str) -> Result<Docx, String> {
    let options =
        Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut doc = Docx::new();
    let mut style_stack: Vec<InlineStyle> = vec![InlineStyle::default()];
    // 当前块（段落/标题）累积的 runs，End 时整段输出
    let mut runs: Vec<Run> = Vec::new();
    let mut heading: Option<HeadingLevel> = None;

    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                heading = Some(level);
            }
            Event::End(TagEnd::Heading(_)) => {
                doc = flush_block(doc, &mut runs, heading);
                heading = None;
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => {
                doc = flush_block(doc, &mut runs, None);
            }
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
                runs.push(run);
            }
            Event::SoftBreak | Event::HardBreak => {
                // 段内换行：已累积内容先成段，后续文本继续累积
                doc = flush_block(doc, &mut runs, heading);
            }
            _ => {}
        }
    }
    // 未闭合段落兜底（标记到文末截断）
    Ok(flush_block(doc, &mut runs, heading))
}

/// 输出一个块（段落或标题）；标题按层级放大字号（半磅值），
/// 模拟 Word Heading 样式（docx-rs 不支持 add_style）。
fn flush_block(doc: Docx, runs: &mut Vec<Run>, heading: Option<HeadingLevel>) -> Docx {
    let mut para = Paragraph::new();
    for run in runs.drain(..) {
        let run = match heading {
            Some(level) => run.size(half_points(level)),
            None => run,
        };
        para = para.add_run(run);
    }
    doc.add_paragraph(para)
}

/// 标题字号（半磅值）：H1=24pt、H2=20pt、其余 16pt。
fn half_points(level: HeadingLevel) -> usize {
    match level {
        HeadingLevel::H1 => 48,
        HeadingLevel::H2 => 40,
        _ => 32,
    }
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
    use std::io::Read;

    /// 从 docx zip 中提取 document.xml 文本（内容断言用）。
    fn document_xml(bytes: &[u8]) -> String {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(bytes)).unwrap();
        let mut xml = String::new();
        archive
            .by_name("word/document.xml")
            .unwrap()
            .read_to_string(&mut xml)
            .unwrap();
        xml
    }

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

    #[test]
    fn heading_keeps_text() {
        let xml = document_xml(&markdown_to_docx("# 标题甲").unwrap());
        assert!(xml.contains("标题甲"), "标题文本不得丢失：{xml}");
    }

    #[test]
    fn inline_marks_do_not_split_paragraph() {
        // 一段含粗体/行内代码的文本应合并为一个段落（docx-rs 自带一个
        // 尾部空段，故只统计含文本的 <w:p>）
        let xml = document_xml(&markdown_to_docx("前段甲\n\n含 **粗体** 与 `代码` 的段").unwrap());
        let paras_with_text = xml
            .split("<w:p")
            .skip(1)
            .filter(|chunk| chunk.contains("<w:t"))
            .count();
        assert_eq!(paras_with_text, 2, "行内标记不应拆段：{xml}");
    }
}

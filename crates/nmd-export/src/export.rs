//! HTML 导出（内嵌自适应亮暗样式 + 目录导航 + 代码语法高亮 + 本地图片 Base64 内嵌）。

use std::path::Path;
use std::sync::OnceLock;

use base64::Engine as _;
use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use syntect::highlighting::ThemeSet;
use syntect::html::highlighted_html_for_string;
use syntect::parsing::SyntaxSet;

static HTML_SYNTAX_SET: OnceLock<SyntaxSet> = OnceLock::new();
static HTML_THEME_SET: OnceLock<ThemeSet> = OnceLock::new();

fn syntax_set() -> &'static SyntaxSet {
    HTML_SYNTAX_SET.get_or_init(SyntaxSet::load_defaults_newlines)
}

fn theme_set() -> &'static ThemeSet {
    HTML_THEME_SET.get_or_init(ThemeSet::load_defaults)
}

/// HTML 导出选项。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HtmlExportOptions {
    /// 是否在正文顶部生成目录（≥ 2 个标题时）。
    pub include_toc: bool,
    /// 是否强制使用亮色打印友好样式（忽略系统暗色模式）。
    pub light_only: bool,
    /// 追加到内置样式之后的自定义 CSS（置于 `</style>` 前，可覆盖默认样式）。
    pub custom_css: String,
}

impl Default for HtmlExportOptions {
    fn default() -> Self {
        Self {
            include_toc: true,
            light_only: false,
            custom_css: String::new(),
        }
    }
}

/// GitHub 风格标题锚点：小写、空白转连字符、剔除标点（保留 CJK 与字母数字）。
///
/// 实现下沉到 `nmd-core`（编辑器内锚点跳转与导出层必须一致），此处仅 re-export
/// 保持 `crate::export::slugify_heading` 的既有调用点可用。
pub use nmd_core::slug::slugify_heading;

/// Markdown → 完整 HTML 文档（无基准目录时图片保持原链接）。
#[cfg(test)]
pub fn markdown_to_html(title: &str, markdown: &str) -> String {
    markdown_to_html_with_base(title, markdown, None)
}

/// 由标题清单生成目录导航（`toc` 为 `(级别, 锚点 id, 标题文本)`）。
fn toc_nav_html(toc: &[(u8, String, String)]) -> String {
    let mut nav = String::from("<nav class=\"toc\"><div class=\"toc-title\">目录</div><ul>\n");
    for (level, id, label) in toc {
        let indent = level.saturating_sub(1);
        nav.push_str(&format!(
            "<li style=\"margin-left: {}em\"><a href=\"#{}\">{}</a></li>\n",
            indent,
            html_escape(id),
            html_escape(label)
        ));
    }
    nav.push_str("</ul></nav>\n");
    nav
}

/// Markdown → 自包含完整 HTML 文档（支持代码高亮、TOC 目录、数学样式与本地图片 Base64 内嵌）。
pub fn markdown_to_html_with_base(
    title: &str,
    markdown: &str,
    image_base: Option<&Path>,
) -> String {
    markdown_to_html_with_options(title, markdown, image_base, HtmlExportOptions::default())
}

/// Markdown → 自包含完整 HTML 文档（支持自定义目录与主题选项）。
pub fn markdown_to_html_with_options(
    title: &str,
    markdown: &str,
    image_base: Option<&Path>,
    export_opts: HtmlExportOptions,
) -> String {
    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_FOOTNOTES;

    let mut toc: Vec<(u8, String, String)> = Vec::new();
    let mut used_anchor_ids: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut in_heading: Option<(u8, String, String)> = None;
    let mut in_code: Option<(String, String)> = None;
    struct QuoteFrame {
        start_idx: usize,
        is_callout: bool,
    }
    let mut quote_stack: Vec<QuoteFrame> = Vec::new();
    let mut callout = crate::CalloutDetector::default();
    let mut mapped_events: Vec<Event<'_>> = Vec::new();

    // frontmatter 是元信息，不进正文（与编辑器折叠、PDF/DOCX 一致）
    let (markdown, _frontmatter) = nmd_core::parser::strip_frontmatter(markdown);
    // 单独一行的 `[TOC]` / `[目录]` 先在源文本里换成占位：目录要等标题全部收集完才生成
    let markdown = crate::replace_toc_markers(markdown);

    for event in Parser::new_ext(&markdown, options) {
        if let Some((lang, buf)) = in_code.as_mut() {
            match event {
                Event::Text(t) | Event::Code(t) => buf.push_str(&t),
                Event::SoftBreak | Event::HardBreak => buf.push('\n'),
                Event::End(TagEnd::CodeBlock) => {
                    let lang_name = std::mem::take(lang);
                    let code = std::mem::take(buf);
                    in_code = None;
                    // Mermaid 代码块：换成内嵌 SVG 的图；渲染失败退回高亮代码块
                    let rendered = if nmd_diagram::is_mermaid(&lang_name) {
                        match nmd_diagram::render_svg(&code, false) {
                            Ok(svg) => {
                                format!("<figure class=\"mermaid-diagram\">{svg}</figure>\n")
                            }
                            Err(err) => format!(
                                "<p class=\"mermaid-error\">{}</p>\n{}",
                                html_escape(&err),
                                render_code_block_html(&lang_name, &code)
                            ),
                        }
                    } else {
                        render_code_block_html(&lang_name, &code)
                    };
                    mapped_events.push(Event::Html(rendered.into()));
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(Tag::BlockQuote(kind)) => {
                quote_stack.push(QuoteFrame {
                    start_idx: mapped_events.len(),
                    is_callout: false,
                });
                callout.reset_for_quote();
                mapped_events.push(Event::Start(Tag::BlockQuote(kind)));
            }
            Event::End(TagEnd::BlockQuote(kind)) => {
                if let Some(pending) = callout.cancel() {
                    mapped_events.push(Event::Text(pending.into()));
                }
                if let Some(frame) = quote_stack.pop()
                    && frame.is_callout
                {
                    mapped_events.push(Event::Html("</blockquote>\n".into()));
                } else {
                    mapped_events.push(Event::End(TagEnd::BlockQuote(kind)));
                }
            }
            Event::End(TagEnd::Paragraph)
                if matches!(mapped_events.last(), Some(Event::Start(Tag::Paragraph))) =>
            {
                if let Some(pending) = callout.cancel() {
                    mapped_events.push(Event::Text(pending.into()));
                    mapped_events.push(Event::End(TagEnd::Paragraph));
                } else {
                    mapped_events.pop();
                }
            }
            Event::Start(Tag::CodeBlock(kind)) => {
                if let Some(pending) = callout.cancel() {
                    mapped_events.push(Event::Text(pending.into()));
                }
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                in_code = Some((lang, String::new()));
            }
            Event::Start(Tag::Heading { level, .. }) => {
                if let Some(pending) = callout.cancel() {
                    mapped_events.push(Event::Text(pending.into()));
                }
                in_heading = Some((level as u8, String::new(), String::new()));
            }
            Event::End(TagEnd::Heading(_level)) => {
                if let Some((lvl, _pending, raw_text)) = in_heading.take() {
                    let clean = raw_text.trim().to_string();
                    let lv = lvl.clamp(1, 6);
                    // 锚点 id 基于标题文本 slug（GitHub 风格，外链稳定不漂移）；
                    // 重复标题追加 -1/-2 序号（与 nmd-core 同一实现）
                    let id = nmd_core::slug::assign_unique_slug(&clean, &mut used_anchor_ids);
                    toc.push((lv, id.clone(), clean));
                    mapped_events.push(Event::Html(
                        format!("<h{lv} id=\"{id}\">{}</h{lv}>\n", html_escape(&raw_text)).into(),
                    ));
                }
            }
            Event::SoftBreak if callout.skip_softbreak => {
                callout.skip_softbreak = false;
            }
            Event::Text(t) if in_heading.is_some() => {
                if let Some((_, _, buf)) = in_heading.as_mut() {
                    buf.push_str(&t);
                }
            }
            Event::Text(t) if callout.awaiting && !quote_stack.is_empty() => {
                match callout.feed_text(&t) {
                    crate::CalloutStep::Buffer => {}
                    crate::CalloutStep::Detected { spec, rest } => {
                        if let Some(frame) = quote_stack.last_mut() {
                            frame.is_callout = true;
                            let start_idx = frame.start_idx;
                            mapped_events[start_idx] = Event::Html(
                                format!("<blockquote class=\"callout callout-{}\">\n", spec.class)
                                    .into(),
                            );
                            mapped_events.insert(
                                start_idx + 1,
                                Event::Html(
                                    format!(
                                        "<div class=\"callout-title\"><span>{}</span> {}</div>\n",
                                        spec.icon, spec.title
                                    )
                                    .into(),
                                ),
                            );
                        }
                        if !rest.is_empty() {
                            mapped_events.push(Event::Text(rest.into()));
                        }
                    }
                    crate::CalloutStep::PassThrough(full) => {
                        mapped_events.push(Event::Text(full.into()));
                    }
                }
            }
            Event::Text(t) => {
                callout.skip_softbreak = false;
                mapped_events.push(Event::Text(t));
            }

            Event::Code(t) if in_heading.is_some() => {
                if let Some((_, _, buf)) = in_heading.as_mut() {
                    buf.push_str(&t);
                }
            }
            Event::Start(Tag::Image {
                link_type,
                dest_url,
                title,
                id,
            }) => {
                let resolved = resolve_html_image(&dest_url, image_base);
                mapped_events.push(Event::Start(Tag::Image {
                    link_type,
                    dest_url: resolved.into(),
                    title,
                    id,
                }));
            }
            Event::InlineMath(latex) => {
                let html = match crate::pdf::render_math_svg(&latex, false, 11.5) {
                    Some(svg) => format!("<span class=\"math-inline math-svg\">{svg}</span>"),
                    None => format!("<code class=\"math-inline\">{}</code>", html_escape(&latex)),
                };
                mapped_events.push(Event::Html(html.into()));
            }
            Event::DisplayMath(latex) => {
                let html = match crate::pdf::render_math_svg(&latex, true, 13.0) {
                    Some(svg) => format!("<div class=\"math-block math-svg\">{svg}</div>\n"),
                    None => format!("<div class=\"math-block\">{}</div>\n", html_escape(&latex)),
                };
                mapped_events.push(Event::Html(html.into()));
            }
            other => {
                if !matches!(other, Event::Start(Tag::Paragraph))
                    && let Some(pending) = callout.cancel()
                {
                    mapped_events.push(Event::Text(pending.into()));
                }
                mapped_events.push(other);
            }
        }
    }

    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, mapped_events.into_iter());

    // 正文里的 `[TOC]` 段落换成目录（有标题才生成；没有标题时整段去掉）
    let inline_toc = if toc.is_empty() {
        String::new()
    } else {
        toc_nav_html(&toc)
    };
    let body = body.replace(crate::TOC_SENTINEL, &inline_toc);
    let toc_html = if export_opts.include_toc && toc.len() >= 2 {
        toc_nav_html(&toc)
    } else {
        String::new()
    };

    let color_scheme = if export_opts.light_only {
        "light"
    } else {
        "light dark"
    };
    let dark_css = if export_opts.light_only {
        ""
    } else {
        r#"  @media (prefers-color-scheme: dark) {
    body { color: #cdd6f4; background: #1e1e2e; }
    a { color: #89b4fa; }
    code { background: #313244; }
    .toc, .math-block { background: #181825; border-color: #45475a; }
    .callout { background: #181825; color: #cdd6f4; }
    .callout-note { background: rgba(137, 180, 250, 0.12); }
    .callout-tip { background: rgba(166, 227, 161, 0.12); }
    .callout-important { background: rgba(203, 166, 247, 0.12); }
    .callout-warning { background: rgba(249, 226, 175, 0.12); }
    .callout-caution { background: rgba(243, 139, 168, 0.12); }
    .math-svg svg { filter: invert(0.88) hue-rotate(180deg); }
    th { background: #313244; }
    table, th, td { border-color: #6c7086; }
  }"#
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
  :root {{ color-scheme: {color_scheme}; }}
  body {{
    font-family: "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", sans-serif;
    max-width: 880px; margin: 0 auto; padding: 2rem 1.5rem 6rem;
    line-height: 1.75;
    color: #1f2430; background: #ffffff;
  }}
{dark_css}
  h1, h2, h3 {{ line-height: 1.3; margin-top: 2em; }}
  a {{ color: #2563eb; text-decoration: none; }}
  a:hover {{ text-decoration: underline; }}
  .toc {{
    border: 1px solid #e2e8f0; background: #f8fafc;
    border-radius: 8px; padding: 0.9rem 1.2rem; margin-bottom: 2rem; font-size: 0.92em;
  }}
  .toc-title {{ font-weight: 700; margin-bottom: 0.4rem; }}
  .toc ul {{ list-style: none; margin: 0; padding: 0; }}
  .toc li {{ line-height: 1.65; }}
  code {{
    font-family: "Maple Mono NF CN", "JetBrains Mono", monospace;
    padding: 0.15em 0.4em; border-radius: 4px; font-size: 0.9em;
    background: #f1f5f9;
  }}
  pre {{
    padding: 1rem; border-radius: 8px; overflow-x: auto; line-height: 1.5;
  }}
  pre code {{ padding: 0; background: none; }}
  .math-inline {{ color: #4338ca; font-style: italic; }}
  .math-svg {{ display: inline-flex; vertical-align: middle; align-items: center; }}
  .math-block.math-svg {{ display: flex; justify-content: center; overflow-x: auto; }}
  .math-svg svg {{ max-width: 100%; height: auto; }}
  .math-block {{
    font-family: "Maple Mono NF CN", "JetBrains Mono", monospace;
    font-style: italic; padding: 0.85rem 1.1rem; margin: 1.2rem 0;
    border-left: 3px solid #3b82f6; background: #f8fafc; border-radius: 4px;
    white-space: pre-wrap;
  }}
  table {{ border-collapse: collapse; width: 100%; margin: 1.5rem 0; }}
  th, td {{
    border: 1px solid #ccc; padding: 0.45rem 0.8rem; text-align: left;
  }}
  th {{ font-weight: 700; background: #f8fafc; }}
  blockquote {{
    margin: 1.5rem 0; padding: 0.2rem 1.2rem;
    border-left: 4px solid #9ca0b0; color: #555;
  }}
  blockquote.callout {{
    padding: 0.75rem 1.1rem; border-radius: 6px; color: inherit;
    background: #f8fafc; border-left-width: 4px;
  }}
  .callout-title {{ font-weight: 700; margin-bottom: 0.35rem; }}
  .callout-note {{ border-left-color: #2563eb; background: #eff6ff; }}
  .callout-note .callout-title {{ color: #2563eb; }}
  .callout-tip {{ border-left-color: #16a34a; background: #f0fdf4; }}
  .callout-tip .callout-title {{ color: #16a34a; }}
  .callout-important {{ border-left-color: #7c3aed; background: #f5f3ff; }}
  .callout-important .callout-title {{ color: #7c3aed; }}
  .callout-warning {{ border-left-color: #d97706; background: #fffbeb; }}
  .callout-warning .callout-title {{ color: #d97706; }}
  .callout-caution {{ border-left-color: #dc2626; background: #fef2f2; }}
  .callout-caution .callout-title {{ color: #dc2626; }}
  img {{ max-width: 100%; border-radius: 6px; }}
  ul.task-list {{ list-style: none; padding-left: 1.2rem; }}
{custom_css}
</style>
</head>
<body>
{toc_html}{body}
</body>
</html>
"#,
        title = html_escape(title),
        toc_html = toc_html,
        body = body,
        custom_css = export_opts.custom_css,
    )
}

fn render_code_block_html(lang: &str, code: &str) -> String {
    let ss = syntax_set();
    let ts = theme_set();
    let syntax = ss
        .find_syntax_by_token(lang)
        .unwrap_or_else(|| ss.find_syntax_plain_text());
    let theme = ts
        .themes
        .get("base16-ocean.dark")
        .or_else(|| ts.themes.values().next())
        .expect("syntect default theme exists");
    highlighted_html_for_string(code, ss, syntax, theme)
        .unwrap_or_else(|_| format!("<pre><code>{}</code></pre>\n", html_escape(code)))
}

fn resolve_html_image(dest_url: &str, image_base: Option<&Path>) -> String {
    if dest_url.starts_with("http://")
        || dest_url.starts_with("https://")
        || dest_url.starts_with("data:")
    {
        return dest_url.to_string();
    }
    let raw = Path::new(dest_url);
    let resolved = if raw.is_absolute() {
        raw.to_path_buf()
    } else if let Some(base) = image_base {
        base.join(raw)
    } else {
        return dest_url.to_string();
    };
    let Ok(bytes) = std::fs::read(&resolved) else {
        return dest_url.to_string();
    };
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        _ => return dest_url.to_string(),
    };
    let encoded = base64::engine::general_purpose::STANDARD.encode(&bytes);
    format!("data:{mime};base64,{encoded}")
}

fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn export_contains_table_and_task_list_markup() {
        let html = markdown_to_html(
            "测试",
            "| a | b |\n| --- | --- |\n| 1 | 2 |\n\n- [x] 完成\n\n~~划掉~~",
        );
        assert!(html.contains("<table>"), "缺表格：{html}");
        assert!(html.contains("task-list"), "缺任务列表：{html}");
        assert!(html.contains("<del>"), "缺删除线：{html}");
        assert!(html.contains("<title>测试</title>"));
    }

    #[test]
    fn title_is_escaped() {
        let html = markdown_to_html("<script>", "正文");
        assert!(html.contains("&lt;script&gt;"));
        assert!(!html.contains("<title><script>"));
    }

    #[test]
    fn definition_lists_export_as_dl() {
        let md = "术语甲\n: 第一条定义\n: 第二条定义\n\n普通段落\n";
        let html = markdown_to_html("笔记", md);
        assert!(html.contains("<dl>"), "应生成定义列表：{html}");
        assert!(html.contains("<dt>"), "术语用 dt：{html}");
        assert!(html.contains("<dd>"), "定义用 dd：{html}");
        assert!(html.contains("第二条定义"));
    }

    #[test]
    fn mermaid_code_block_becomes_an_inline_svg() {
        let md = "```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```\n\n正文\n";
        let html = markdown_to_html("笔记", md);
        assert!(html.contains("mermaid-diagram"), "应换成图：{html}");
        assert!(html.contains("<svg"), "HTML 里应内嵌 SVG");
        assert!(!html.contains("language-mermaid"), "不应再是高亮代码块");
        // 语法错误：显示错误说明并保留源码
        let broken = "```mermaid\nflowchart TD\n  A[开始 --> B{未闭合\n```\n";
        let html = markdown_to_html("笔记", broken);
        assert!(html.contains("mermaid-error"), "{html}");
        assert!(
            html.contains("flowchart TD"),
            "源码应作为代码块保留：{html}"
        );
    }

    #[test]
    fn toc_marker_becomes_an_inline_toc() {
        let no_head_toc = || HtmlExportOptions {
            include_toc: false,
            ..HtmlExportOptions::default()
        };
        let md = "# 甲\n\n[TOC]\n\n## 乙\n\n正文\n";
        let html = markdown_to_html_with_options("笔记", md, None, no_head_toc());
        // 关掉页首目录后，正文里只剩 `[TOC]` 生成的那一份
        assert_eq!(html.matches("class=\"toc\"").count(), 1);
        assert!(html.contains("href=\"#甲\""), "页内目录应指向标题：{html}");
        assert!(html.contains("href=\"#乙\""));
        assert!(!html.contains("[TOC]"), "不应留下标记原文");
        assert!(!html.contains("nextmd-toc"), "占位应被替换掉");

        // 不带 `[TOC]` 的文档：页内目录为空
        let plain = markdown_to_html_with_options("笔记", "# 甲\n\n## 乙\n", None, no_head_toc());
        assert!(!plain.contains("class=\"toc\""));

        // 句中的 `[TOC]` 只是普通文字
        let inline =
            markdown_to_html_with_options("笔记", "见 [TOC] 一节。\n", None, no_head_toc());
        assert!(!inline.contains("class=\"toc\""));
        assert!(inline.contains("[TOC]"));

        // 围栏代码里的 `[TOC]` 是代码，不是目录
        let code =
            markdown_to_html_with_options("笔记", "```\n[TOC]\n```\n\n# 甲\n", None, no_head_toc());
        assert!(!code.contains("class=\"toc\""));
        assert!(code.contains("[TOC]"));

        // 页首目录与页内目录各自独立：两条目、两份目录
        let both = markdown_to_html_with_options(
            "笔记",
            "[TOC]\n\n# 甲\n\n## 乙\n",
            None,
            HtmlExportOptions::default(),
        );
        assert_eq!(both.matches("class=\"toc\"").count(), 2);
        assert_eq!(both.matches("href=\"#甲\"").count(), 2);
    }

    #[test]
    fn html_includes_toc_syntax_highlight_and_embedded_image() {
        let dir = std::env::temp_dir().join(format!("nmd_html_img_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let img_path = dir.join("dot.png");
        image::RgbaImage::from_pixel(1, 1, image::Rgba([0, 128, 255, 255]))
            .save(&img_path)
            .unwrap();

        let md =
            "# 第一章\n\n## 子节\n\n```rust\nlet x = 1;\n```\n\n![图](dot.png)\n\n$$a^2 + b^2$$\n";
        let html = markdown_to_html_with_base("笔记", md, Some(&dir));
        assert!(html.contains("class=\"toc\""), "应生成目录");
        // 锚点 id 基于标题文本 slug（GitHub 风格，外链稳定不漂移）
        assert!(
            html.contains("href=\"#第一章\""),
            "目录应锚点链接到标题 slug"
        );
        assert!(html.contains("id=\"子节\""), "标题应带文本 slug 锚点 id");
        assert!(html.contains("background-color:"), "代码应经 syntect 高亮");
        assert!(
            html.contains("data:image/png;base64,"),
            "本地图片应转 Data URI 内嵌"
        );
        assert!(html.contains("class=\"math-block"), "块级数学应带样式容器");
        assert!(html.contains("<svg"), "块级数学应内嵌 Typst 矢量 SVG");

        // 重复标题锚点去重
        let dup = "# 同名\n\n## 同名\n\n# 同名";
        let html_dup = markdown_to_html("笔记", dup);
        assert!(html_dup.contains("id=\"同名\""));
        assert!(html_dup.contains("id=\"同名-2\""));
        assert!(html_dup.contains("id=\"同名-3\""));

        let no_toc_light = markdown_to_html_with_options(
            "笔记",
            md,
            Some(&dir),
            HtmlExportOptions {
                include_toc: false,
                light_only: true,
                custom_css: "h1 { color: crimson; }".into(),
            },
        );
        assert!(!no_toc_light.contains("class=\"toc\""));
        assert!(!no_toc_light.contains("prefers-color-scheme: dark"));
        assert!(
            no_toc_light.contains("h1 { color: crimson; }"),
            "自定义 CSS 应注入"
        );

        let callout_html = markdown_to_html("提示", "> [!WARNING]\n> 小心操作\n\n> 普通引用\n");
        assert!(callout_html.contains("class=\"callout callout-warning\""));
        assert!(callout_html.contains("class=\"callout-title\""));
        assert!(callout_html.contains("小心操作"));
        assert!(callout_html.contains("<blockquote>\n<p>普通引用</p>"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn frontmatter_is_stripped_from_html_and_toc() {
        let md = "---\ntitle: 我的笔记\ntags: [a, b]\n---\n\n# 真标题\n\n正文\n";
        let html = markdown_to_html("测试", md);
        // 元信息不得渲染为分割线/假标题，也不得进目录
        assert!(
            !html.contains("title: 我的笔记"),
            "元信息泄漏到正文：{html}"
        );
        assert!(!html.contains("tags: "), "元信息泄漏到正文：{html}");
        assert!(html.contains("<h1 id=\"真标题\">真标题</h1>"));
        // TOC 只应有真标题（单条标题不生成目录，故断言不出现假条目）
        assert!(!html.contains("id=\"title-"), "目录出现假条目：{html}");
    }

    #[test]
    fn document_without_frontmatter_is_unchanged() {
        let md = "# 标题\n\n正文\n";
        let html = markdown_to_html("测试", md);
        assert!(html.contains("<h1 id=\"标题\">标题</h1>"));
        assert!(html.contains("<p>正文</p>"));
    }
}

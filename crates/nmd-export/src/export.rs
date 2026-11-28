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
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HtmlExportOptions {
    /// 是否在正文顶部生成目录（≥ 2 个标题时）。
    pub include_toc: bool,
    /// 是否强制使用亮色打印友好样式（忽略系统暗色模式）。
    pub light_only: bool,
}

impl Default for HtmlExportOptions {
    fn default() -> Self {
        Self {
            include_toc: true,
            light_only: false,
        }
    }
}

/// Markdown → 完整 HTML 文档（无基准目录时图片保持原链接）。
#[cfg(test)]
pub fn markdown_to_html(title: &str, markdown: &str) -> String {
    markdown_to_html_with_base(title, markdown, None)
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
        | Options::ENABLE_FOOTNOTES;

    let mut toc: Vec<(u8, String, String)> = Vec::new();
    let mut heading_seq = 0usize;
    let mut in_heading: Option<(u8, String, String)> = None;
    let mut in_code: Option<(String, String)> = None;
    let mut mapped_events: Vec<Event<'_>> = Vec::new();

    for event in Parser::new_ext(markdown, options) {
        if let Some((lang, buf)) = in_code.as_mut() {
            match event {
                Event::Text(t) | Event::Code(t) => buf.push_str(&t),
                Event::SoftBreak | Event::HardBreak => buf.push('\n'),
                Event::End(TagEnd::CodeBlock) => {
                    let lang_name = std::mem::take(lang);
                    let code = std::mem::take(buf);
                    in_code = None;
                    let rendered = render_code_block_html(&lang_name, &code);
                    mapped_events.push(Event::Html(rendered.into()));
                }
                _ => {}
            }
            continue;
        }

        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let lang = match kind {
                    CodeBlockKind::Fenced(info) => {
                        info.split_whitespace().next().unwrap_or("").to_string()
                    }
                    CodeBlockKind::Indented => String::new(),
                };
                in_code = Some((lang, String::new()));
            }
            Event::Start(Tag::Heading { level, .. }) => {
                heading_seq += 1;
                let id = format!("sec-{heading_seq}");
                in_heading = Some((level as u8, id, String::new()));
            }
            Event::End(TagEnd::Heading(level)) => {
                if let Some((lvl, id, raw_text)) = in_heading.take() {
                    let clean = raw_text.trim().to_string();
                    let lv = lvl.clamp(1, 6);
                    toc.push((lv, id.clone(), clean));
                    mapped_events.push(Event::Html(
                        format!("<h{lv} id=\"{id}\">{}</h{lv}>\n", html_escape(&raw_text)).into(),
                    ));
                } else {
                    let _ = level;
                }
            }
            Event::Text(t) if in_heading.is_some() => {
                if let Some((_, _, buf)) = in_heading.as_mut() {
                    buf.push_str(&t);
                }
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
            other => mapped_events.push(other),
        }
    }

    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, mapped_events.into_iter());

    let toc_html = if export_opts.include_toc && toc.len() >= 2 {
        let mut nav = String::from("<nav class=\"toc\"><div class=\"toc-title\">目录</div><ul>\n");
        for (level, id, label) in &toc {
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
  img {{ max-width: 100%; border-radius: 6px; }}
  ul.task-list {{ list-style: none; padding-left: 1.2rem; }}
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
        assert!(html.contains("href=\"#sec-1\""), "目录应锚点链接到标题");
        assert!(html.contains("id=\"sec-2\""), "标题应带锚点 id");
        assert!(html.contains("background-color:"), "代码应经 syntect 高亮");
        assert!(
            html.contains("data:image/png;base64,"),
            "本地图片应转 Data URI 内嵌"
        );
        assert!(html.contains("class=\"math-block"), "块级数学应带样式容器");
        assert!(html.contains("<svg"), "块级数学应内嵌 Typst 矢量 SVG");

        let no_toc_light = markdown_to_html_with_options(
            "笔记",
            md,
            Some(&dir),
            HtmlExportOptions {
                include_toc: false,
                light_only: true,
            },
        );
        assert!(!no_toc_light.contains("class=\"toc\""));
        assert!(!no_toc_light.contains("prefers-color-scheme: dark"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

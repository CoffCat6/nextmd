//! HTML 导出（计划书 P1 第一步：内嵌样式模板）。
//!
//! Markdown → pulldown-cmark HTML → 包上自适应亮暗的 CSS 模板。
//! 表格/任务列表/删除线随 pulldown 选项开启；本地图片以相对路径
//! 引用（导出文件与文档同目录时可直接显示）。

use pulldown_cmark::{Options, Parser};

/// Markdown → 完整 HTML 文档。
pub fn markdown_to_html(title: &str, markdown: &str) -> String {
    let options = Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS | Options::ENABLE_TABLES;
    let mut body = String::new();
    pulldown_cmark::html::push_html(&mut body, Parser::new_ext(markdown, options));

    format!(
        r#"<!DOCTYPE html>
<html lang="zh-CN">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
  :root {{ color-scheme: light dark; }}
  body {{
    font-family: "Noto Sans CJK SC", "PingFang SC", "Microsoft YaHei", sans-serif;
    max-width: 860px; margin: 0 auto; padding: 2rem 1.5rem 6rem;
    line-height: 1.75;
    color: #1f2430; background: #ffffff;
  }}
  @media (prefers-color-scheme: dark) {{
    body {{ color: #cdd6f4; background: #1e1e2e; }}
    a {{ color: #89b4fa; }}
    code, pre {{ background: #313244; }}
    th {{ background: #313244; }}
    table, th, td {{ border-color: #6c7086; }}
  }}
  h1, h2, h3 {{ line-height: 1.3; margin-top: 2em; }}
  code {{
    font-family: "Maple Mono NF CN", "JetBrains Mono", monospace;
    padding: 0.15em 0.4em; border-radius: 4px; font-size: 0.9em;
  }}
  pre {{
    padding: 1rem; border-radius: 8px; overflow-x: auto;
  }}
  pre code {{ padding: 0; background: none; }}
  table {{ border-collapse: collapse; width: 100%; margin: 1.5rem 0; }}
  th, td {{
    border: 1px solid #ccc; padding: 0.45rem 0.8rem; text-align: left;
  }}
  th {{ font-weight: 700; }}
  blockquote {{
    margin: 1.5rem 0; padding: 0.2rem 1.2rem;
    border-left: 4px solid #9ca0b0; color: #555;
  }}
  img {{ max-width: 100%; border-radius: 6px; }}
  ul.task-list {{ list-style: none; padding-left: 1.2rem; }}
</style>
</head>
<body>
{body}
</body>
</html>
"#,
        title = html_escape(title),
        body = body,
    )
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
}

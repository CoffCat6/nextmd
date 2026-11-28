//! NextMD 导出层。
//!
//! 职责：文档模型 → HTML（内嵌样式模板）/ PDF（typst 库嵌入，
//! 显式注册中文字体）/ DOCX（docx-rs）。导出器对不支持的
//! Markdown 结构做语义降级并明示（计划书风险表第 6 条）。

pub mod docx;
pub mod export;
pub mod pdf;

pub use docx::markdown_to_docx_with_base;
pub use export::{HtmlExportOptions, markdown_to_html_with_base, markdown_to_html_with_options};
pub use pdf::{
    PdfExportOptions, latex_to_typst_math, markdown_to_pdf, markdown_to_pdf_with_options,
    render_math_block_bgra,
};

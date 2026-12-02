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

/// GFM Callout 类型样式定义（HTML 与 DOCX 导出共用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CalloutSpec {
    pub class: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub hex: &'static str,
}

/// 识别引用块首段中的 `[!NOTE]` / `[!TIP]` / `[!IMPORTANT]` / `[!WARNING]` / `[!CAUTION]`。
pub(crate) fn parse_callout_marker(text: &str) -> Option<(CalloutSpec, &str)> {
    let trimmed = text.trim_start();
    let rest = trimmed.strip_prefix("[!")?;
    let end = rest.find(']')?;
    let kind = &rest[..end];
    let after = &rest[end + 1..];
    if !after.is_empty() && !after.starts_with(char::is_whitespace) {
        return None;
    }
    let spec = match kind.to_ascii_uppercase().as_str() {
        "NOTE" => CalloutSpec {
            class: "note",
            icon: "ℹ",
            title: "NOTE",
            hex: "2563EB",
        },
        "TIP" => CalloutSpec {
            class: "tip",
            icon: "💡",
            title: "TIP",
            hex: "16A34A",
        },
        "IMPORTANT" => CalloutSpec {
            class: "important",
            icon: "❗",
            title: "IMPORTANT",
            hex: "7C3AED",
        },
        "WARNING" => CalloutSpec {
            class: "warning",
            icon: "⚠",
            title: "WARNING",
            hex: "D97706",
        },
        "CAUTION" => CalloutSpec {
            class: "caution",
            icon: "🛑",
            title: "CAUTION",
            hex: "DC2626",
        },
        _ => return None,
    };
    Some((spec, after))
}

/// 逐 Text 事件增量识别块引用首部的 GFM Callout 标记（兼容 `[` 与 `!NOTE]` 拆分事件）。
#[derive(Debug, Default)]
pub(crate) struct CalloutDetector {
    pub awaiting: bool,
    pub buf: String,
    pub skip_softbreak: bool,
}

pub(crate) enum CalloutStep {
    Buffer,
    Detected { spec: CalloutSpec, rest: String },
    PassThrough(String),
}

impl CalloutDetector {
    pub fn reset_for_quote(&mut self) {
        self.awaiting = true;
        self.buf.clear();
        self.skip_softbreak = false;
    }

    pub fn cancel(&mut self) -> Option<String> {
        self.awaiting = false;
        self.skip_softbreak = false;
        (!self.buf.is_empty()).then(|| std::mem::take(&mut self.buf))
    }

    pub fn feed_text(&mut self, text: &str) -> CalloutStep {
        let mut combined = std::mem::take(&mut self.buf);
        combined.push_str(text);
        let trimmed = combined.trim_start();
        if trimmed == "["
            || (trimmed.starts_with("[!") && !trimmed.contains(']') && trimmed.len() < 16)
        {
            self.buf = combined;
            return CalloutStep::Buffer;
        }
        self.awaiting = false;
        if let Some((spec, rest)) = parse_callout_marker(&combined) {
            let trimmed_rest = rest.trim_start().to_string();
            self.skip_softbreak = trimmed_rest.is_empty();
            CalloutStep::Detected {
                spec,
                rest: trimmed_rest,
            }
        } else {
            CalloutStep::PassThrough(combined)
        }
    }
}

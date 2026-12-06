//! NextMD 文档模型层。
//!
//! 职责：块（Block）类型、全文 Rope 文本缓冲、块级 Markdown 解析、
//! 块映射维护与编辑原语。本 crate 不依赖 UI 框架与文件 IO，
//! 保证核心逻辑可 headless 单元测试（覆盖目标 ≥ 85%，见计划书第 9 节）。
//!
//! 架构（M1 W4 定型，见 [`document`] 模块文档）：Rope 是唯一文本事实源，
//! 块映射是解析器的派生视图，编辑后增量重解析。

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod block;
pub mod defs;
pub mod document;
pub mod html;
pub mod inline;
pub mod line_ending;
pub mod parser;
pub mod slug;
pub mod tags;

pub use block::{BlockKind, ImageSize, ListMarker, TableAlignment};
pub use defs::{DocDefs, LinkDef};
pub use document::{BlockInfo, Document, EditLog, EditRecord, LineIndex};
pub use html::{html_to_markdown, is_inline_fragment, markdown_for_paste};
pub use inline::{InlineSpan, InlineStyle, RenderedInline};
pub use line_ending::{LineEnding, apply_line_ending, detect_line_ending, normalize_to_lf};

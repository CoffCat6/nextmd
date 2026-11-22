//! NextMD AI 辅助写作层。
//!
//! 职责：OpenAI 兼容 API 客户端（流式 chat completion）、AI 续写与
//! 选区润色命令。本 crate 不依赖 UI 框架——GPUI app 层在后台线程
//! 调用，增量文本经回调更新视图。

pub mod commands;
pub mod provider;

pub use commands::{ai_continue, ai_polish, continue_prompt, polish_prompt};
pub use provider::{AiConfig, AiError, ChatMessage};

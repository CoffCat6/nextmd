//! NextMD AI 辅助层。
//!
//! 职责：AI provider 抽象（OpenAI 兼容 API / Ollama 本地端点）、
//! SSE 流式补全（ghost text）、选区改写的 diff 生成与应用。
//! 接入时机：M3 里程碑，架构上独立成 crate 以免污染编辑核心。

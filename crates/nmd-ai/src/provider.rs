//! OpenAI 兼容 API 客户端（流式 chat completion）。
//!
//! 兼容 OpenAI / DeepSeek / Ollama（OpenAI 兼容端点）等；SSE 流式
//! 解析 delta 块，回调式上报增量文本。API 密钥经 `Authorization`
//! 头传递；endpoint 可配（默认 `https://api.openai.com/v1`）。

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde::{Deserialize, Serialize};

/// AI 提供方配置。
#[derive(Debug, Clone, PartialEq)]
pub struct AiConfig {
    /// API 端点（不含 `/chat/completions`，如 `https://api.openai.com/v1`）。
    pub endpoint: String,
    /// API 密钥。
    pub api_key: String,
    /// 模型名（如 `gpt-4o-mini` / `deepseek-chat`）。
    pub model: String,
}

impl Default for AiConfig {
    fn default() -> Self {
        Self {
            endpoint: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4o-mini".into(),
        }
    }
}

/// 单条对话消息。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

/// chat completion 请求体。
#[derive(Debug, Serialize)]
struct ChatRequest {
    model: String,
    messages: Vec<ChatMessage>,
    stream: bool,
    max_tokens: u32,
    temperature: f64,
}

/// SSE delta 块响应体。
#[derive(Debug, Deserialize)]
struct StreamResponse {
    choices: Vec<StreamChoice>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    delta: StreamDelta,
}

#[derive(Debug, Deserialize)]
struct StreamDelta {
    content: Option<String>,
}

/// AI 调用错误。
#[derive(Debug, Clone)]
pub struct AiError(pub String);

/// 用户主动取消（Esc 放弃 / 切换请求）对应的错误文案。
pub const CANCELLED_MSG: &str = "已取消";

impl AiError {
    /// 是否为用户主动取消，而非真实失败（调用方据此决定是否提示）。
    pub fn is_cancelled(&self) -> bool {
        self.0 == CANCELLED_MSG
    }
}

impl std::fmt::Display for AiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for AiError {}

/// 流式回调：每收到一个增量文本块调用一次。
pub type ChunkCallback<'a> = dyn FnMut(&str) + Send + 'a;

/// 发送 chat completion 请求并流式回调增量文本；支持外部取消令牌，返回完整文本。
///
/// 同步阻塞调用（建议在后台线程/任务中执行）。
pub fn stream_chat(
    config: &AiConfig,
    messages: &[ChatMessage],
    max_tokens: u32,
    temperature: f64,
    on_chunk: &mut ChunkCallback<'_>,
) -> Result<String, AiError> {
    stream_chat_cancellable(config, messages, max_tokens, temperature, None, on_chunk)
}

/// 可取消版 SSE 流式对话请求。
pub fn stream_chat_cancellable(
    config: &AiConfig,
    messages: &[ChatMessage],
    max_tokens: u32,
    temperature: f64,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut ChunkCallback<'_>,
) -> Result<String, AiError> {
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Err(AiError(CANCELLED_MSG.into()));
    }
    let url = format!("{}/chat/completions", config.endpoint.trim_end_matches('/'));
    let request = ChatRequest {
        model: config.model.clone(),
        messages: messages.to_vec(),
        stream: true,
        max_tokens,
        temperature,
    };

    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        // blocking 客户端无 per-read timeout：以总时长上限兜底，防止服务端
        // 停滞导致后台线程无限挂起（取消令牌最迟在请求超时返回后生效）。
        // ghost 文本正常生成为秒级，远小于该上限。
        .timeout(Duration::from_secs(300))
        .build()
        .map_err(|e| AiError(format!("客户端构建失败: {e}")))?;
    let response = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", config.api_key))
        .header("Content-Type", "application/json")
        .json(&request)
        .send()
        .map_err(|e| AiError(format!("请求失败: {e}")))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(AiError(format!("HTTP {status}: {body}")));
    }

    // 阻塞式读取 SSE 流（response implements Read）
    let mut reader = response;
    let mut full_text = String::new();
    let mut buffer = String::new();
    let mut byte_buf = [0u8; 4096];

    use std::io::Read;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            return Err(AiError(CANCELLED_MSG.into()));
        }
        let n = match reader.read(&mut byte_buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) => {
                if e.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(AiError(format!("流读取失败: {e}")));
            }
        };
        buffer.push_str(&String::from_utf8_lossy(&byte_buf[..n]));

        // 按行分割，处理完整的 SSE 事件
        while let Some(pos) = buffer.find('\n') {
            if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
                return Err(AiError(CANCELLED_MSG.into()));
            }
            let line = buffer[..pos].to_string();
            buffer.drain(..=pos);
            if let Some(delta) = parse_sse_line(&line) {
                full_text.push_str(&delta);
                on_chunk(&delta);
            }
        }
    }
    // 处理残余缓冲
    if let Some(delta) = parse_sse_line(&buffer) {
        full_text.push_str(&delta);
        on_chunk(&delta);
    }

    Ok(full_text)
}

/// 解析 SSE `data: {...}` 行，提取 delta content。
/// SSE 规范允许 `data:` 后无空格（`data:foo` 与 `data: foo` 等价）。
fn parse_sse_line(line: &str) -> Option<String> {
    let rest = line.strip_prefix("data:")?;
    let data = rest.strip_prefix(' ').unwrap_or(rest).trim();
    if data == "[DONE]" {
        return None;
    }
    let response: StreamResponse = serde_json::from_str(data).ok()?;
    response.choices.first()?.delta.content.clone()
}

/// 非流式调用（简单场景/测试用）。
pub fn chat(config: &AiConfig, messages: &[ChatMessage]) -> Result<String, AiError> {
    let url = format!("{}/chat/completions", config.endpoint.trim_end_matches('/'));
    let request = ChatRequest {
        model: config.model.clone(),
        messages: messages.to_vec(),
        stream: false,
        max_tokens: 1024,
        temperature: 0.7,
    };

    let client = reqwest::blocking::Client::builder()
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(30))
        .build()
        .map_err(|e| AiError(format!("客户端构建失败: {e}")))?;
    let response = client
        .post(&url)
        .header("Authorization", format!("Bearer {}", config.api_key))
        .header("Content-Type", "application/json")
        .json(&request)
        .send()
        .map_err(|e| AiError(format!("请求失败: {e}")))?;

    let status = response.status();
    if !status.is_success() {
        let body = response.text().unwrap_or_default();
        return Err(AiError(format!("HTTP {status}: {body}")));
    }

    #[derive(Deserialize)]
    struct NonStreamResponse {
        choices: Vec<NonStreamChoice>,
    }
    #[derive(Deserialize)]
    struct NonStreamChoice {
        message: NonStreamMessage,
    }
    #[derive(Deserialize)]
    struct NonStreamMessage {
        content: String,
    }

    let body: NonStreamResponse = response.json().map_err(|e| AiError(e.to_string()))?;
    body.choices
        .first()
        .map(|c| c.message.content.clone())
        .ok_or_else(|| AiError("响应缺少 choices".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sse_line_parsing() {
        assert_eq!(
            parse_sse_line(r#"data: {"choices":[{"delta":{"content":"你好"}}]}"#),
            Some("你好".into())
        );
        // SSE 规范：字段名后空格可省略
        assert_eq!(
            parse_sse_line(r#"data:{"choices":[{"delta":{"content":"hi"}}]}"#),
            Some("hi".into())
        );
        assert_eq!(parse_sse_line("data: [DONE]"), None);
        assert_eq!(parse_sse_line("data:[DONE]"), None);
        assert_eq!(parse_sse_line(""), None);
        assert_eq!(parse_sse_line("event: ping"), None);
    }

    #[test]
    fn cancelled_error_is_typed() {
        let err = AiError(CANCELLED_MSG.into());
        assert!(err.is_cancelled());
        assert!(!AiError("HTTP 429: rate limited".into()).is_cancelled());
    }

    #[test]
    fn config_defaults() {
        let config = AiConfig::default();
        assert!(config.endpoint.contains("openai"));
        assert!(config.api_key.is_empty());
    }

    #[test]
    fn chat_request_serializes() {
        let request = ChatRequest {
            model: "test".into(),
            messages: vec![ChatMessage {
                role: "user".into(),
                content: "hello".into(),
            }],
            stream: true,
            max_tokens: 100,
            temperature: 0.5,
        };
        let json = serde_json::to_string(&request).unwrap();
        assert!(json.contains("\"stream\":true"));
        assert!(json.contains("\"model\":\"test\""));
    }
}

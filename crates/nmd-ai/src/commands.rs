//! AI 写作命令：续写与选区润色（计划书 2.1 P2 / 4.3 难点 6）。
//!
//! 续写：以光标前文本为上下文，生成后续内容。
//! 润色：将选区文本发给 AI 改写，返回建议文本（不自动替换）。

use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use crate::provider::{AiConfig, ChatMessage, stream_chat_cancellable};

const SYSTEM_CONTINUE: &str = "\
You are a writing assistant. Continue the user's Markdown document \
naturally from where it ends. Only output the continuation text, \
do not repeat existing content. Keep the same language and style.\
";

const SYSTEM_POLISH: &str = "\
You are an editor. Rewrite the user's text to be clearer and more \
polished while preserving the original meaning, language, and Markdown \
formatting. Only output the rewritten text.\
";

/// 生成续写 prompt 上下文。
pub fn continue_prompt(context_before: &str) -> Vec<ChatMessage> {
    // 截取光标前最近 2000 字符作为上下文（避免超长 token）
    let context: String = {
        let chars: Vec<char> = context_before.chars().collect();
        let start = chars.len().saturating_sub(2000);
        chars[start..].iter().collect()
    };
    vec![
        ChatMessage {
            role: "system".into(),
            content: SYSTEM_CONTINUE.into(),
        },
        ChatMessage {
            role: "user".into(),
            content: format!("Continue from here:\n{context}"),
        },
    ]
}

/// 生成润色 prompt。
pub fn polish_prompt(selected_text: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: "system".into(),
            content: SYSTEM_POLISH.into(),
        },
        ChatMessage {
            role: "user".into(),
            content: selected_text.to_string(),
        },
    ]
}

/// 生成自定义指令 prompt（摘要/翻译/纠错等模板）。
pub fn custom_prompt(instruction: &str, text: &str) -> Vec<ChatMessage> {
    vec![
        ChatMessage {
            role: "system".into(),
            content: format!(
                "You are a helpful Markdown writing assistant. Follow this instruction accurately and only output the resulting Markdown text without meta commentary: {instruction}"
            ),
        },
        ChatMessage {
            role: "user".into(),
            content: text.to_string(),
        },
    ]
}

/// AI 续写：流式回调增量文本，返回完整续写内容。
pub fn ai_continue(
    config: &AiConfig,
    context_before: &str,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_continue_cancellable(config, context_before, None, on_chunk)
}

fn append_system_hint(base: &str, custom_system: &str) -> String {
    let trimmed = custom_system.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else {
        format!("{base}\nAdditional user preference: {trimmed}")
    }
}

/// 可取消版 AI 续写。
pub fn ai_continue_cancellable(
    config: &AiConfig,
    context_before: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_continue_cancellable_with(config, context_before, 0.7, "", cancel, on_chunk)
}

/// 支持自定义温度与附加系统指令的 AI 续写。
pub fn ai_continue_cancellable_with(
    config: &AiConfig,
    context_before: &str,
    temperature: f64,
    custom_system: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = continue_prompt(context_before);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    stream_chat_cancellable(
        config,
        &messages,
        512,
        temperature.clamp(0.0, 1.5),
        cancel,
        on_chunk,
    )
}

/// AI 润色：将选区文本改写为建议版本。
pub fn ai_polish(
    config: &AiConfig,
    selected_text: &str,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_polish_cancellable(config, selected_text, None, on_chunk)
}

/// 可取消版 AI 润色。
pub fn ai_polish_cancellable(
    config: &AiConfig,
    selected_text: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_polish_cancellable_with(config, selected_text, 0.3, "", cancel, on_chunk)
}

/// 支持自定义温度与附加系统指令的 AI 润色。
pub fn ai_polish_cancellable_with(
    config: &AiConfig,
    selected_text: &str,
    temperature: f64,
    custom_system: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = polish_prompt(selected_text);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    stream_chat_cancellable(
        config,
        &messages,
        512,
        temperature.clamp(0.0, 1.5),
        cancel,
        on_chunk,
    )
}

/// 自定义 AI 指令模板执行（如翻译、摘要、修辞）。
pub fn ai_custom_cancellable(
    config: &AiConfig,
    instruction: &str,
    text: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_custom_cancellable_with(config, instruction, text, 0.4, "", cancel, on_chunk)
}

/// 支持自定义温度与附加系统指令的 AI 模板执行。
pub fn ai_custom_cancellable_with(
    config: &AiConfig,
    instruction: &str,
    text: &str,
    temperature: f64,
    custom_system: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = custom_prompt(instruction, text);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    stream_chat_cancellable(
        config,
        &messages,
        768,
        temperature.clamp(0.0, 1.5),
        cancel,
        on_chunk,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn continue_prompt_truncates() {
        let long_text = "字".repeat(3000);
        let messages = continue_prompt(&long_text);
        // 上下文截断到 2000 字符 + 前缀
        let content = &messages[1].content;
        assert!(content.chars().count() < 2500, "上下文应截断");
        assert!(content.contains("Continue from here"));
    }

    #[test]
    fn polish_prompt_contains_selection() {
        let messages = polish_prompt("需要润色的文本");
        assert_eq!(messages.len(), 2);
        assert!(messages[1].content.contains("需要润色的文本"));
    }

    #[test]
    fn system_prompts_are_set() {
        let messages = continue_prompt("test");
        assert_eq!(messages[0].role, "system");
        let messages = polish_prompt("test");
        assert_eq!(messages[0].role, "system");
        let custom = custom_prompt("翻译成英文", "你好世界");
        assert_eq!(custom.len(), 2);
        assert!(custom[0].content.contains("翻译成英文"));
        assert_eq!(custom[1].content, "你好世界");
    }

    #[test]
    fn cancel_token_aborts_before_network() {
        let cancel = Arc::new(AtomicBool::new(true));
        let res = ai_continue_cancellable(&AiConfig::default(), "abc", Some(&cancel), &mut |_| {});
        assert!(res.is_err());
        assert_eq!(res.unwrap_err().0, "已取消");
    }

    #[test]
    fn custom_system_hint_appended_and_with_respects_cancel() {
        assert_eq!(append_system_hint("base", "  "), "base");
        assert_eq!(
            append_system_hint("base", "使用学术口吻"),
            "base\nAdditional user preference: 使用学术口吻"
        );
        let cancel = Arc::new(AtomicBool::new(true));
        let res = ai_custom_cancellable_with(
            &AiConfig::default(),
            "翻译",
            "hello",
            0.2,
            "保留术语",
            Some(&cancel),
            &mut |_| {},
        );
        assert_eq!(res.unwrap_err().0, "已取消");
    }
}

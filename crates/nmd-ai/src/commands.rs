//! AI 写作命令：续写与选区润色（计划书 2.1 P2 / 4.3 难点 6）。
//!
//! 续写：以光标前文本为上下文，生成后续内容。
//! 润色：将选区文本发给 AI 改写，返回建议文本（不自动替换）。

use crate::provider::{stream_chat, AiConfig, ChatMessage};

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

/// AI 续写：流式回调增量文本，返回完整续写内容。
pub fn ai_continue(
    config: &AiConfig,
    context_before: &str,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let messages = continue_prompt(context_before);
    stream_chat(config, &messages, 512, 0.7, on_chunk)
}

/// AI 润色：将选区文本改写为建议版本。
pub fn ai_polish(
    config: &AiConfig,
    selected_text: &str,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let messages = polish_prompt(selected_text);
    stream_chat(config, &messages, 512, 0.3, on_chunk)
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
    }
}

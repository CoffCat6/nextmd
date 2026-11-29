//! AI 写作命令：续写与选区润色（计划书 2.1 P2 / 4.3 难点 6）。
//!
//! 续写：以光标前/后文本为上下文（可配截断上限），生成后续内容。
//! 润色：将选区文本发给 AI 改写，返回建议文本（不自动替换）。
//! diff 工具：词级比对原选区与改写结果，标出新文本中的变化区间，
//! 供 Ghost Text 差异高亮（计划书难点 6 的"生成 diff"环节）。

use std::ops::Range;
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

/// 续写上下文默认截断（字符数）：光标前 2000 / 光标后 400。
pub const DEFAULT_CONTEXT_BEFORE_CHARS: usize = 2000;
pub const DEFAULT_CONTEXT_AFTER_CHARS: usize = 400;

/// 续写上下文截断（字符数）。
pub struct ContextLimit {
    pub before_chars: usize,
    pub after_chars: usize,
}

impl Default for ContextLimit {
    fn default() -> Self {
        Self {
            before_chars: DEFAULT_CONTEXT_BEFORE_CHARS,
            after_chars: DEFAULT_CONTEXT_AFTER_CHARS,
        }
    }
}

/// 生成续写 prompt 上下文：光标前文截取尾部，光标后文截取头部
/// （后文仅供模型衔接参考，提示其不要重复）。
pub fn continue_prompt(
    context_before: &str,
    context_after: &str,
    limit: ContextLimit,
) -> Vec<ChatMessage> {
    let context: String = tail_chars(context_before, limit.before_chars);
    let after: String = head_chars(context_after, limit.after_chars);
    let mut user = format!("Continue from here:\n{context}");
    if !after.trim().is_empty() {
        user.push_str("\n\n[以下为光标后已有的内容，衔接时不要重复：]\n");
        user.push_str(&after);
    }
    vec![
        ChatMessage {
            role: "system".into(),
            content: SYSTEM_CONTINUE.into(),
        },
        ChatMessage {
            role: "user".into(),
            content: user,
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

/// 取字符串尾部至多 n 个字符。
fn tail_chars(text: &str, n: usize) -> String {
    let count = text.chars().count();
    if count <= n {
        return text.to_string();
    }
    text.chars().skip(count - n).collect()
}

/// 取字符串头部至多 n 个字符。
fn head_chars(text: &str, n: usize) -> String {
    text.chars().take(n).collect()
}

/// 润色建议的 max_tokens：按选区长度放大（约 2 token/字符），下限 base、上限 4096。
pub fn polish_max_tokens(base: u32, selected_chars: usize) -> u32 {
    (selected_chars as u32 * 2).max(base).min(4096)
}

/// 词级 diff（UAX#29 词边界，中英混排友好）：返回新文本中被"改动"的
/// 字节区间（插入或替换段）。未变段不在结果中——Ghost Text 据此只对
/// 变化部分做差异高亮。
pub fn changed_spans_in_new(orig: &str, new: &str) -> Vec<Range<usize>> {
    if orig == new {
        return Vec::new();
    }
    let diff = similar::TextDiff::from_unicode_words(orig, new);
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            similar::ChangeTag::Equal => cursor += change.value().len(),
            similar::ChangeTag::Insert => {
                let len = change.value().len();
                if len > 0 {
                    spans.push(cursor..cursor + len);
                }
                cursor += len;
            }
            similar::ChangeTag::Delete => {}
        }
    }
    spans.retain(|r| !r.is_empty());
    spans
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

/// 可取消版 AI 续写（默认上下文与 max_tokens）。
pub fn ai_continue_cancellable(
    config: &AiConfig,
    context_before: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    ai_continue_cancellable_with(
        config,
        context_before,
        "",
        ContextLimit::default(),
        512,
        0.7,
        "",
        cancel,
        on_chunk,
    )
}

/// 支持自定义温度与附加系统指令的 AI 续写。
#[allow(clippy::too_many_arguments)]
pub fn ai_continue_cancellable_with(
    config: &AiConfig,
    context_before: &str,
    context_after: &str,
    limit: ContextLimit,
    max_tokens: u32,
    temperature: f64,
    custom_system: &str,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = continue_prompt(context_before, context_after, limit);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    stream_chat_cancellable(
        config,
        &messages,
        max_tokens.max(64),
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
    ai_polish_cancellable_with(config, selected_text, 0.3, "", 512, cancel, on_chunk)
}

/// 支持自定义温度与附加系统指令的 AI 润色；max_tokens 按选区长度自适应放大。
pub fn ai_polish_cancellable_with(
    config: &AiConfig,
    selected_text: &str,
    temperature: f64,
    custom_system: &str,
    max_tokens: u32,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = polish_prompt(selected_text);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    let tokens = polish_max_tokens(max_tokens, selected_text.chars().count());
    stream_chat_cancellable(
        config,
        &messages,
        tokens,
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
    ai_custom_cancellable_with(config, instruction, text, 0.4, "", 768, cancel, on_chunk)
}

/// 支持自定义温度与附加系统指令的 AI 模板执行。
#[allow(clippy::too_many_arguments)]
pub fn ai_custom_cancellable_with(
    config: &AiConfig,
    instruction: &str,
    text: &str,
    temperature: f64,
    custom_system: &str,
    max_tokens: u32,
    cancel: Option<&Arc<AtomicBool>>,
    on_chunk: &mut crate::provider::ChunkCallback<'_>,
) -> Result<String, crate::provider::AiError> {
    let mut messages = custom_prompt(instruction, text);
    messages[0].content = append_system_hint(&messages[0].content, custom_system);
    stream_chat_cancellable(
        config,
        &messages,
        max_tokens.max(64),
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
        let messages = continue_prompt(&long_text, "后续内容", ContextLimit::default());
        // 上下文截断到 2000 字符 + 前缀 + 后文提示
        let content = &messages[1].content;
        assert!(content.chars().count() < 2600, "上下文应截断");
        assert!(content.contains("Continue from here"));
        assert!(content.contains("后续内容"), "光标后文应进入上下文");
    }

    #[test]
    fn continue_prompt_empty_after_has_no_tail_marker() {
        let messages = continue_prompt("前文", "", ContextLimit::default());
        assert!(!messages[1].content.contains("光标后已有"));
    }

    #[test]
    fn polish_prompt_contains_selection() {
        let messages = polish_prompt("需要润色的文本");
        assert_eq!(messages.len(), 2);
        assert!(messages[1].content.contains("需要润色的文本"));
    }

    #[test]
    fn system_prompts_are_set() {
        let messages = continue_prompt("test", "", ContextLimit::default());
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
            512,
            Some(&cancel),
            &mut |_| {},
        );
        assert_eq!(res.unwrap_err().0, "已取消");
    }

    #[test]
    fn polish_max_tokens_scales_with_selection() {
        assert_eq!(polish_max_tokens(512, 10), 512);
        assert_eq!(polish_max_tokens(512, 1000), 2000);
        assert_eq!(polish_max_tokens(512, 100_000), 4096);
    }

    #[test]
    fn changed_spans_marks_inserted_and_replaced_words() {
        // 纯插入
        assert_eq!(changed_spans_in_new("你好世界", "你好新世界"), vec![6..9]);
        // 词替换
        assert_eq!(
            changed_spans_in_new("the quick fox", "the slow fox"),
            vec![4..8]
        );
        // 无变化
        assert!(changed_spans_in_new("相同文本", "相同文本").is_empty());
        // 多段改动
        let spans = changed_spans_in_new("a b c", "a x c");
        assert_eq!(spans.len(), 1);
        assert_eq!(&"a x c"[spans[0].clone()], "x");
    }
}

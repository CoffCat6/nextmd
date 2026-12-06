//! AI 辅助写作动作与流式 Ghost Text 状态桥接。

use super::*;

impl BlockPrototype {
    /// 构造续写上下文：光标前全文 + 光标后文（字符安全截取，仅供衔接参考）。
    pub fn ai_continue_context(&self) -> (String, String) {
        let head = self.sel.head.min(self.doc.len_bytes());
        let before = self.doc.text_slice(0..head);
        let after = self
            .doc
            .text_after(head, self.settings.ai_context_after as usize);
        (before, after)
    }

    pub(super) fn ai_continue_action(
        &mut self,
        _: &AiContinue,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai_busy {
            return;
        }
        self.ai_busy = true;
        let (before, after) = self.ai_continue_context();
        cx.emit(EditorEvent::AiContinue { before, after });
        cx.notify();
    }

    pub(super) fn ai_polish_action(
        &mut self,
        _: &AiPolish,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.ai_busy {
            return;
        }
        let range = self.sel.range();
        if range.is_empty() {
            return;
        }
        self.ai_busy = true;
        let selected = self.doc.text_slice(range.clone());
        cx.emit(EditorEvent::AiPolish(selected));
        cx.notify();
    }

    pub(super) fn ai_custom_action(
        &mut self,
        instruction: &str,
        use_selection: bool,
        cx: &mut Context<Self>,
    ) {
        if self.ai_busy || instruction.trim().is_empty() {
            return;
        }
        let input = if use_selection {
            let range = self.sel.range();
            if range.is_empty() {
                return;
            }
            self.doc.text_slice(range)
        } else {
            self.doc
                .text_slice(0..self.sel.head.min(self.doc.len_bytes()))
        };
        self.ai_busy = true;
        cx.emit(EditorEvent::AiCustom {
            instruction: instruction.to_string(),
            input,
        });
        cx.notify();
    }

    pub(super) fn ai_custom_open_action(
        &mut self,
        _: &AiCustomOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.quick_open = false;
        self.command_palette = false;
        self.ai_prompt_open = !self.ai_prompt_open;
        if self.ai_prompt_open {
            self.ai_prompt_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.ai_prompt_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    pub(super) fn submit_ai_custom_instruction(
        &mut self,
        instruction: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = instruction.trim();
        self.ai_prompt_open = false;
        if !trimmed.is_empty() {
            let has_sel = !self.sel.is_empty();
            self.ai_custom_action(trimmed, has_sel, cx);
        }
        if let Some(w) = window {
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    pub fn ai_target_info(&self) -> (usize, Option<Range<usize>>) {
        let len = self.doc.len_bytes();
        let range = self.sel.range();
        if range.is_empty() {
            (self.sel.head.min(len), None)
        } else {
            (
                range.end.min(len),
                Some(range.start.min(len)..range.end.min(len)),
            )
        }
    }

    /// 启动 AI 流式 Ghost Text 预览。
    pub fn start_ai_ghost(
        &mut self,
        at: usize,
        replace_range: Option<Range<usize>>,
        orig_selection: Option<String>,
        cx: &mut Context<Self>,
    ) {
        // 作废旧请求的取消令牌并递增代号：迟到回调将因代号不匹配被丢弃
        self.ai_cancel.store(true, Ordering::Relaxed);
        self.ai_generation += 1;
        self.ai_cancel = Arc::new(AtomicBool::new(false));
        let at = at.min(self.doc.len_bytes());
        self.ai_busy = true;
        self.ai_ghost = Some(AiGhostState {
            at,
            text: String::new(),
            replace_range,
            streaming: true,
            orig_selection,
            changed_spans: Vec::new(),
        });
        self.note = Some("AI 生成中…（Tab 采纳 / Esc 放弃）".into());
        cx.notify();
    }

    /// 追加 AI 流式切片到 Ghost Text（仅在预览仍处于激活态时追加）。
    pub fn append_ai_ghost(&mut self, chunk: &str, cx: &mut Context<Self>) {
        if let Some(ghost) = self.ai_ghost.as_mut() {
            ghost.text.push_str(chunk);
            cx.notify();
        }
    }

    /// 标记 AI 流式输出完成，保持 Ghost Text 等待用户按 `Tab` 采纳或 `Esc` 放弃。
    pub fn finish_ai_ghost(&mut self, cx: &mut Context<Self>) {
        self.ai_busy = false;
        if let Some(ghost) = self.ai_ghost.as_mut() {
            ghost.streaming = false;
            if ghost.text.trim().is_empty() {
                self.ai_ghost = None;
                self.note = None;
            } else {
                // 润色场景：与原选区做词级 diff，标记新文本中的变化段（差异高亮）
                if let Some(orig) = ghost.orig_selection.take() {
                    ghost.changed_spans = nmd_ai::changed_spans_in_new(&orig, &ghost.text);
                    if ghost.changed_spans.is_empty() {
                        self.note = Some("AI 认为选区已足够完善：Tab 保留原文 / Esc 关闭".into());
                    } else {
                        self.note = Some("AI 改写就绪（差异已高亮）：Tab 采纳 / Esc 放弃".into());
                    }
                } else {
                    self.note = Some("AI 建议就绪：按 Tab 采纳 / Esc 放弃".into());
                }
            }
        }
        cx.notify();
    }

    /// 按 `Tab` 采纳当前 Ghost Text（合并为单次可撤销事务）。
    pub fn accept_ai_ghost(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ghost) = self.ai_ghost.take() else {
            return false;
        };
        self.ai_busy = false;
        self.note = None;
        if ghost.text.is_empty() {
            cx.notify();
            return true;
        }
        let now = self.now();
        if let Some(range) = ghost.replace_range {
            let len = self.doc.len_bytes();
            let clamped = range.start.min(len)..range.end.min(len);
            commands::replace_range_as(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                clamped,
                &ghost.text,
                nmd_engine::CommandKind::Edit,
                now,
            );
        } else {
            let at = ghost.at.min(self.doc.len_bytes());
            self.sel = Selection::collapsed(at);
            commands::insert_text(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                &ghost.text,
                now,
            );
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
        true
    }

    /// 按 `Esc` 放弃当前 Ghost Text 并取消在途网络请求。
    pub fn discard_ai_ghost(&mut self, cx: &mut Context<Self>) -> bool {
        self.ai_cancel.store(true, Ordering::Relaxed);
        if self.ai_ghost.take().is_some() {
            self.ai_busy = false;
            self.note = None;
            cx.notify();
            true
        } else {
            false
        }
    }

    pub fn set_ai_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.ai_busy = busy;
        cx.notify();
    }

    pub fn ai_config(&self) -> AiConfig {
        AiConfig {
            endpoint: self.settings.ai_endpoint.clone(),
            api_key: self.settings.ai_api_key.clone(),
            model: self.settings.ai_model.clone(),
        }
    }
}

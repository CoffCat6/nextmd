//! 编辑区查找替换交互（正则/大小写/全词切换、上下匹配跳转与单次/全部替换）。

use super::*;

impl BlockPrototype {
    pub(super) fn search_options(&self) -> nmd_engine::SearchOptions {
        nmd_engine::SearchOptions {
            case_sensitive: self.search_case_sensitive,
            whole_word: self.search_whole_word,
            use_regex: self.search_regex,
            preserve_case: self.search_preserve_case,
            scope: self.search_scope.clone(),
        }
    }

    /// 历史导航（搜索栏内 ↑/↓）：up=true 上一条，down 取消下一条到原始输入。
    pub(super) fn search_history_navigate(&mut self, up: bool, cx: &mut Context<Self>) {
        if self.search_history.is_empty() {
            return;
        }
        if up {
            let idx = match self.search_history_idx {
                None => {
                    // 首次上翻：记住当前输入以便下翻还原
                    self.search_history_draft = Some(self.current_query(cx));
                    self.search_history.len() - 1
                }
                Some(i) => i.saturating_sub(1),
            };
            self.search_history_idx = Some(idx);
            let entry = self.search_history[idx].clone();
            self.query_input.update(cx, |input, cx| {
                input.set_content(entry, cx);
            });
        } else if let Some(i) = self.search_history_idx {
            let next = i + 1;
            if next >= self.search_history.len() {
                // 回到原始输入
                self.search_history_idx = None;
                if let Some(draft) = self.search_history_draft.take() {
                    self.query_input.update(cx, |input, cx| {
                        input.set_content(draft, cx);
                    });
                }
            } else {
                self.search_history_idx = Some(next);
                let entry = self.search_history[next].clone();
                self.query_input.update(cx, |input, cx| {
                    input.set_content(entry, cx);
                });
            }
        }
        self.recompute_matches(cx);
        cx.notify();
    }

    fn current_query(&self, cx: &Context<Self>) -> String {
        self.query_input.read(cx).content()
    }

    /// 把查询记入历史（去重置顶、上限 50）并通知 app 层持久化。
    fn record_search_history(&mut self, cx: &mut Context<Self>) {
        let query = self.current_query(cx);
        if query.trim().is_empty() {
            return;
        }
        self.search_history.retain(|q| q != &query);
        self.search_history.push(query.clone());
        if self.search_history.len() > 50 {
            self.search_history.remove(0);
        }
        self.search_history_idx = None;
        self.search_history_draft = None;
        cx.emit(EditorEvent::SearchQuerySubmitted(query));
    }

    pub(super) fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).content();
        let opts = self.search_options();
        self.matches = if self.search_open && !query.is_empty() {
            nmd_engine::find_all_with_search(&self.doc, &query, opts)
        } else {
            Vec::new()
        };
        if self.match_index >= self.matches.len() {
            self.match_index = 0;
        }
    }

    pub(super) fn select_match(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.sel = Selection {
            anchor: range.start,
            head: range.end,
        };
        if let Some(index) = self.matches.iter().position(|r| *r == range) {
            self.match_index = index;
        }
        self.sync_col();
        self.scroll_caret = true;
        cx.notify();
    }

    pub(super) fn toggle_search_case(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_case_sensitive = !self.search_case_sensitive;
        self.recompute_matches(cx);
        cx.notify();
    }

    pub(super) fn toggle_search_whole_word(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_whole_word = !self.search_whole_word;
        self.recompute_matches(cx);
        cx.notify();
    }

    pub(super) fn toggle_search_regex(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_regex = !self.search_regex;
        self.recompute_matches(cx);
        cx.notify();
    }

    pub(super) fn toggle_search_preserve_case(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_preserve_case = !self.search_preserve_case;
        cx.notify();
    }

    /// 切换"在选区内查找"：开启时以当前选区为作用域（需非空选区）。
    pub(super) fn toggle_search_scope(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.search_scope.take().is_none() {
            let range = self.sel.range();
            if !range.is_empty() {
                self.search_scope = Some(range);
            }
        }
        self.recompute_matches(cx);
        cx.notify();
    }

    pub(super) fn search_open_action(
        &mut self,
        _: &SearchOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = true;
        // 多行选区时自动进入"选区内查找"（VS Code 行为）
        let range = self.sel.range();
        self.search_scope = if range.is_empty() {
            None
        } else {
            let first = self.doc.line_of(range.start);
            let last = self
                .doc
                .line_of(range.end.saturating_sub(1).max(range.start));
            (last > first).then_some(range)
        };
        self.search_history_idx = None;
        self.search_history_draft = None;
        self.recompute_matches(cx);
        let handle = self.query_input.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    pub(super) fn search_close_action(
        &mut self,
        _: &SearchClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.pending_close.is_some() {
            self.cancel_pending_close(cx);
            return;
        }
        if self.discard_ai_ghost(cx) {
            return;
        }
        if self.renaming_path.is_some() {
            self.cancel_rename(window, cx);
            return;
        }
        if self.lightbox_image.take().is_some() {
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.code_lang_picker.take().is_some() {
            cx.notify();
            return;
        }
        if self.wiki_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.slash_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.command_palette {
            self.command_palette = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.export_dialog_open {
            self.export_dialog_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.ai_prompt_open {
            self.ai_prompt_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.goto_line_open {
            self.goto_line_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.quick_open {
            self.quick_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.active_menu.is_some()
            || self.active_submenu.is_some()
            || self.active_context_menu.is_some()
        {
            self.dismiss_overlays();
            cx.notify();
            return;
        }
        self.search_open = false;
        self.search_scope = None;
        self.record_search_history(cx);
        self.matches.clear();
        let handle = self.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    pub(super) fn search_next(
        &mut self,
        _: &SearchNext,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.export_dialog_open {
            self.confirm_export_dialog(Some(window), cx);
            return;
        }
        if self.ai_prompt_open {
            let instr = self.ai_prompt_input.read(cx).content();
            self.submit_ai_custom_instruction(&instr, Some(window), cx);
            return;
        }
        if self.command_palette {
            self.confirm_command_palette(Some(window), cx);
            return;
        }
        if self.quick_open {
            self.confirm_quick_open(cx);
            return;
        }
        if self.renaming_path.is_some() {
            self.confirm_rename(window, cx);
            return;
        }
        if !self.search_open {
            self.search_open_action(&SearchOpen, window, cx);
            return;
        }
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        let opts = self.search_options();
        if let Some(range) =
            nmd_engine::find_next_with_search(&self.doc, self.sel.head, &query, opts)
        {
            self.select_match(range, cx);
        }
    }

    pub(super) fn search_prev(
        &mut self,
        _: &SearchPrev,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.search_open {
            self.search_open_action(&SearchOpen, window, cx);
            return;
        }
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        let opts = self.search_options();
        if let Some(range) =
            nmd_engine::find_prev_with_search(&self.doc, self.sel.head, &query, opts)
        {
            self.select_match(range, cx);
        }
    }

    pub(super) fn replace_current_action(
        &mut self,
        _: &ReplaceCurrent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.query_input.read(cx).content();
        let replacement = self.replace_input.read(cx).content();
        let opts = self.search_options();
        let now = self.now();
        self.pre_edit_len = self.doc.len_bytes();
        nmd_engine::replace_current_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts.clone(),
            now,
        );
        // 作用域随替换产生的长度变化平移（匹配恒在作用域内；差值 = 前后文档长度差）
        if let Some(scope) = self.search_scope.as_mut() {
            let new_end =
                scope.end as i64 + (self.doc.len_bytes() as i64 - self.pre_edit_len as i64);
            scope.end = new_end.max(scope.start as i64) as usize;
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        if let Some(range) =
            nmd_engine::find_next_with_search(&self.doc, self.sel.head, &query, opts)
        {
            self.select_match(range, cx);
        }
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn replace_all_action(
        &mut self,
        _: &ReplaceAll,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.query_input.read(cx).content();
        let replacement = self.replace_input.read(cx).content();
        let opts = self.search_options();
        let now = self.now();
        self.pre_edit_len = self.doc.len_bytes();
        nmd_engine::replace_all_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts,
            now,
        );
        if let Some(scope) = self.search_scope.as_mut() {
            let new_end =
                scope.end as i64 + (self.doc.len_bytes() as i64 - self.pre_edit_len as i64);
            scope.end = new_end.max(scope.start as i64) as usize;
        }
        self.record_search_history(cx);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.matches.clear();
        self.match_index = 0;
        window.invalidate_character_coordinates();
        cx.notify();
    }
}

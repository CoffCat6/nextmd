//! 编辑区查找替换交互（正则/大小写/全词切换、上下匹配跳转与单次/全部替换）。

use super::*;

impl BlockPrototype {
    pub(super) fn search_options(&self) -> nmd_engine::SearchOptions {
        nmd_engine::SearchOptions {
            case_sensitive: self.search_case_sensitive,
            whole_word: self.search_whole_word,
            use_regex: self.search_regex,
        }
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

    pub(super) fn search_open_action(
        &mut self,
        _: &SearchOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = true;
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
        nmd_engine::replace_current_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts,
            now,
        );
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
        nmd_engine::replace_all_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.matches.clear();
        self.match_index = 0;
        window.invalidate_character_coordinates();
        cx.notify();
    }
}

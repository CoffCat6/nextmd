//! 编辑器动作与命令分发（移动、编辑、行内/块格式、表格快捷操作与视图切换）。

use super::*;

/// 光标是否在网格表格里；源码模式下表格按普通文字编辑，不算。
pub(super) fn in_grid_table(doc: &Document, sel: &Selection, source_mode: bool) -> bool {
    !source_mode
        && matches!(
            doc.block_kind_at(sel.head.min(doc.len_bytes())),
            Some(BlockKind::Table { .. })
        )
}

impl BlockPrototype {
    pub(super) fn in_grid_table(&self) -> bool {
        in_grid_table(&self.doc, &self.sel, self.source_mode)
    }

    pub(super) fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_left(&self.doc, &mut self.sel, false) {
            commands::move_left(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_right(&self.doc, &mut self.sel, false) {
            commands::move_right(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    /// 基于 `hit_test` 视觉行几何进行像素 X 对齐的上下行移动；若行在视口缓存外则回退 `desired_col`。
    pub(super) fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_mark();
        let head = self.sel.head.min(self.doc.len_bytes());
        let cur_line = self.doc.line_of(head);
        let cur_ls = self.doc.line_start(cur_line);

        if self.in_grid_table() && !extend {
            // 若单元格本身存在多视觉行折行且仍在单元格内部移动，则沿视觉 X 坐标折行上下移动；
            // 跨出当前单元格边界时由引擎按逻辑列跳转相邻数据行/表头（跳过分隔行）。
            let stay_in_wrapped_cell = {
                let ht = self.hit_test.borrow();
                ht.entries
                    .get(cur_line.wrapping_sub(ht.entries_base))
                    .and_then(|entry| {
                        let wrapped = entry.wrapped.as_ref()?;
                        let bounds = commands::table_cell_editable_bounds(&self.doc, head)?;
                        let local = head.saturating_sub(bounds.0).min(wrapped.len());
                        let pos = wrapped.position_for_index(local, px(entry.row_h))?;
                        let rows = wrapped_row_ranges(wrapped).len() as isize;
                        let cur_row = if entry.row_h > 0.0 {
                            (f32::from(pos.y) / entry.row_h).round() as isize
                        } else {
                            0
                        };
                        let next_row = cur_row + delta;
                        (next_row >= 0 && next_row < rows).then(|| {
                            let target_x = self
                                .desired_x
                                .unwrap_or_else(|| f32::from(entry.origin.x + pos.x));
                            let y = entry.origin.y + px((next_row as f32 + 0.5) * entry.row_h);
                            let idx = wrapped
                                .closest_index_for_position(
                                    point(px(target_x) - entry.origin.x, y - entry.origin.y),
                                    px(entry.row_h),
                                )
                                .unwrap_or_else(|i| i);
                            (target_x, (bounds.0 + idx).min(bounds.1))
                        })
                    })
            };
            if let Some((target_x, new_head)) = stay_in_wrapped_cell {
                self.desired_x = Some(target_x);
                self.sel = Selection::collapsed(new_head);
                self.desired_col = cursor::col_of(&self.doc, self.sel.head);
                self.scroll_caret = true;
                cx.notify();
                return;
            }
            if commands::table_move_vertical_row(&self.doc, &mut self.sel, delta, false) {
                self.sync_col();
                self.scroll_caret = true;
                cx.notify();
                return;
            }
        }

        enum VerticalPlan {
            Hit(f32, usize, Point<Pixels>),
            Fallback,
        }

        let plan = {
            let ht = self.hit_test.borrow();
            let entry = cur_line
                .checked_sub(ht.entries_base)
                .and_then(|idx| ht.entries.get(idx));
            if let Some(entry) = entry
                && let Some(wrapped) = &entry.wrapped
            {
                let local = if let Some(row) = &entry.rendered_row {
                    let c_idx = row
                        .map
                        .partition_point(|&v| row.block_start + (v as usize) < head)
                        .min(row.content_len);
                    row.prefix_len + c_idx
                } else {
                    head.saturating_sub(cur_ls)
                };
                if let Some(pos) = wrapped.position_for_index(local, px(entry.row_h)) {
                    let target_x = self
                        .desired_x
                        .unwrap_or_else(|| f32::from(entry.origin.x + pos.x));
                    let rows = wrapped_row_ranges(wrapped).len() as isize;
                    let cur_row = if entry.row_h > 0.0 {
                        (f32::from(pos.y) / entry.row_h).round() as isize
                    } else {
                        0
                    };
                    let next_row = cur_row + delta;
                    if next_row >= 0 && next_row < rows {
                        let y = entry.origin.y + px((next_row as f32 + 0.5) * entry.row_h);
                        VerticalPlan::Hit(target_x, cur_line, point(px(target_x), y))
                    } else {
                        let target_line = cur_line as isize + delta;
                        if target_line >= 0 && (target_line as usize) < self.doc.line_count() {
                            let tl = target_line as usize;
                            if let Some(adj) = tl
                                .checked_sub(ht.entries_base)
                                .and_then(|idx| ht.entries.get(idx))
                                && let Some(adj_wrapped) = &adj.wrapped
                            {
                                let adj_rows = wrapped_row_ranges(adj_wrapped).len().max(1);
                                let adj_row = if delta < 0 { adj_rows - 1 } else { 0 };
                                let y = adj.origin.y + px((adj_row as f32 + 0.5) * adj.row_h);
                                VerticalPlan::Hit(target_x, tl, point(px(target_x), y))
                            } else {
                                VerticalPlan::Fallback
                            }
                        } else {
                            VerticalPlan::Fallback
                        }
                    }
                } else {
                    VerticalPlan::Fallback
                }
            } else {
                VerticalPlan::Fallback
            }
        };

        match plan {
            VerticalPlan::Hit(target_x, target_line, target_pt) => {
                self.desired_x = Some(target_x);
                let new_head = self.offset_at_point_in_line(target_pt, target_line);
                if extend {
                    self.sel.head = new_head;
                } else {
                    self.sel = Selection::collapsed(new_head);
                }
                self.desired_col = cursor::col_of(&self.doc, self.sel.head);
            }
            VerticalPlan::Fallback => {
                if delta < 0 {
                    commands::move_up(&self.doc, &mut self.sel, self.desired_col, extend);
                } else {
                    commands::move_down(&self.doc, &mut self.sel, self.desired_col, extend);
                }
            }
        }
        // 所见即所得模式下：↑/↓ 若落入表格分隔行（第 1 行 `| --- |`），自动越过到对应数据行/表头
        if !self.source_mode
            && !self.preview_mode
            && !extend
            && let Some(b_idx) = self.doc.block_at(self.sel.head.min(self.doc.len_bytes()))
            && matches!(self.doc.block(b_idx).kind, BlockKind::Table { .. })
        {
            let b = self.doc.block(b_idx);
            let first_line = self.doc.line_of(b.start);
            let last_line = self.doc.line_of(b.end.saturating_sub(1).max(b.start));
            let cur_after = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
            if cur_after == first_line + 1 {
                let col = commands::table_cell_col_at(
                    &self
                        .doc
                        .text_slice(self.doc.line_start(cur_line)..self.doc.line_end(cur_line)),
                    self.sel.head.saturating_sub(self.doc.line_start(cur_line)),
                )
                .unwrap_or(0);
                let target_line = if delta < 0 {
                    first_line
                } else {
                    (first_line + 2).min(last_line)
                };
                let tls = self.doc.line_start(target_line);
                let tle = self.doc.line_end(target_line);
                let ttext = self.doc.text_slice(tls..tle);
                self.sel =
                    Selection::collapsed(tls + commands::table_cell_caret_offset(&ttext, col));
            }
        }
        self.scroll_caret = true;
        cx.notify();
    }

    pub(super) fn move_page(&mut self, dir: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_mark();
        let line_count = self.doc.line_count();
        if line_count == 0 {
            return;
        }
        let cur_line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let jump_h = (self.viewport_h.get().max(240.0) * 0.85).max(120.0);
        let target_line = if self.line_prefix.len() > line_count {
            let cur_y = self.line_prefix[cur_line];
            if dir < 0 {
                let target_y = (cur_y - jump_h).max(0.0);
                self.line_prefix
                    .partition_point(|&p| p <= target_y)
                    .saturating_sub(1)
                    .min(cur_line.saturating_sub(1))
            } else {
                let target_y = (cur_y + jump_h).min(self.total_height);
                self.line_prefix
                    .partition_point(|&p| p < target_y)
                    .max((cur_line + 1).min(line_count - 1))
                    .min(line_count - 1)
            }
        } else {
            let approx_lines = (jump_h / 28.0).round() as isize;
            (cur_line as isize + dir * approx_lines).clamp(0, (line_count - 1) as isize) as usize
        };
        let target_offset = self.doc.offset_at_col(target_line, self.desired_col);
        if extend {
            self.sel.head = target_offset;
        } else {
            self.sel = Selection::collapsed(target_offset);
        }
        self.scroll_caret = true;
        cx.notify();
    }

    pub(super) fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            if count > 0 {
                state.selected = if state.selected == 0 {
                    count - 1
                } else {
                    state.selected - 1
                };
                self.popup_scroll_handle.scroll_to_item(state.selected);
                self.wiki_menu = Some(state);
                cx.notify();
                return;
            }
        }
        if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count > 0 {
                state.selected = if state.selected == 0 {
                    count - 1
                } else {
                    state.selected - 1
                };
                self.popup_scroll_handle.scroll_to_item(state.selected);
                self.slash_menu = Some(state);
                cx.notify();
                return;
            }
        }
        self.move_vertical(-1, false, cx);
    }

    pub(super) fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            if count > 0 {
                state.selected = (state.selected + 1) % count;
                self.popup_scroll_handle.scroll_to_item(state.selected);
                self.wiki_menu = Some(state);
                cx.notify();
                return;
            }
        }
        if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count > 0 {
                state.selected = (state.selected + 1) % count;
                self.popup_scroll_handle.scroll_to_item(state.selected);
                self.slash_menu = Some(state);
                cx.notify();
                return;
            }
        }
        self.move_vertical(1, false, cx);
    }

    pub(super) fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(-1, false, cx);
    }

    pub(super) fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(1, false, cx);
    }

    pub(super) fn select_page_up(
        &mut self,
        _: &SelectPageUp,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slash_menu = None;
        self.move_page(-1, true, cx);
    }

    pub(super) fn select_page_down(
        &mut self,
        _: &SelectPageDown,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.slash_menu = None;
        self.move_page(1, true, cx);
    }

    pub(super) fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_home(&self.doc, &mut self.sel, false) {
            commands::move_home(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_end(&self.doc, &mut self.sel, false) {
            commands::move_end(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_word_left(&self.doc, &mut self.sel, false)
        {
            commands::move_word_left(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table()
            || !commands::table_move_word_right(&self.doc, &mut self.sel, false)
        {
            commands::move_word_right(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_left(&self.doc, &mut self.sel, true) {
            commands::move_left(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_right(&self.doc, &mut self.sel, true) {
            commands::move_right(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    pub(super) fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    pub(super) fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_home(&self.doc, &mut self.sel, true) {
            commands::move_home(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_end(&self.doc, &mut self.sel, true) {
            commands::move_end(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_word_left(
        &mut self,
        _: &SelectWordLeft,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.in_grid_table() || !commands::table_move_word_left(&self.doc, &mut self.sel, true)
        {
            commands::move_word_left(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_word_right(
        &mut self,
        _: &SelectWordRight,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.in_grid_table() || !commands::table_move_word_right(&self.doc, &mut self.sel, true)
        {
            commands::move_word_right(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    pub(super) fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_select_all(&self.doc, &mut self.sel) {
            commands::select_all(&self.doc, &mut self.sel);
        }
        self.scroll_caret = true;
        cx.notify();
    }

    // ---- 编辑 ----

    pub(super) fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        if !self.in_grid_table()
            || !commands::table_backspace(&mut self.doc, &mut self.sel, &mut self.history, now)
        {
            commands::smart_backspace(&mut self.doc, &mut self.sel, &mut self.history, now);
        }
        self.sync_slash_menu();
        self.sync_wiki_menu();
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn delete_forward(
        &mut self,
        _: &DeleteForward,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        if !self.in_grid_table()
            || !commands::table_delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now)
        {
            commands::delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now);
        }
        self.sync_slash_menu();
        self.sync_wiki_menu();
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_wiki_menu(Some(window), cx) {
            return;
        }
        if self.confirm_slash_menu(Some(window), cx) {
            return;
        }
        self.commit_mark();
        let now = self.now();
        commands::enter(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.commit_mark();
            self.sel = Selection::collapsed(anchor);
            self.clamp_sel();
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    pub(super) fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.redo(&mut self.doc) {
            self.commit_mark();
            self.sel = Selection::collapsed(anchor);
            self.clamp_sel();
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    // ---- 行内标记与块格式快捷键 ----

    pub(super) fn apply_inline_pair(
        &mut self,
        prefix: &str,
        suffix: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::wrap_or_insert_pair(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            prefix,
            suffix,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn toggle_bold(
        &mut self,
        _: &ToggleBold,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("**", "**", window, cx);
    }

    pub(super) fn toggle_italic(
        &mut self,
        _: &ToggleItalic,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("*", "*", window, cx);
    }

    pub(super) fn toggle_inline_code(
        &mut self,
        _: &ToggleInlineCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("`", "`", window, cx);
    }

    pub(super) fn toggle_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("~~", "~~", window, cx);
    }

    pub(super) fn toggle_highlight(
        &mut self,
        _: &ToggleHighlight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("==", "==", window, cx);
    }

    pub(super) fn insert_link_action(
        &mut self,
        _: &InsertLink,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::insert_link(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn insert_code_block_action(
        &mut self,
        _: &InsertCodeBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::insert_code_block(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn toggle_inline_math(
        &mut self,
        _: &ToggleInlineMath,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("$", "$", window, cx);
    }

    pub(super) fn insert_math_block_action(
        &mut self,
        _: &InsertMathBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::insert_math_block(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn insert_image_action(
        &mut self,
        _: &InsertImage,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::InsertImageRequested);
    }

    pub(super) fn paste_markdown_snippet(
        &mut self,
        snippet: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::paste(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            snippet,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.clamp_sel();
        self.sync_col();
        if let Some(w) = window {
            w.invalidate_character_coordinates();
        }
        cx.notify();
    }

    /// 由 app 层图片选择器回调：在当前光标位置插入 Markdown 图片语法。
    pub fn insert_image_markdown(&mut self, alt: &str, url: &str, cx: &mut Context<Self>) {
        let snippet = format!("![{alt}]({url})\n");
        self.paste_markdown_snippet(&snippet, None, cx);
    }

    pub(super) fn apply_line_prefix(
        &mut self,
        mode: commands::LinePrefixMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::toggle_line_prefix(&mut self.doc, &mut self.sel, &mut self.history, mode, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn toggle_bullet_list(
        &mut self,
        _: &ToggleBulletList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Bullet, window, cx);
    }

    pub(super) fn toggle_ordered_list(
        &mut self,
        _: &ToggleOrderedList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Ordered, window, cx);
    }

    pub(super) fn toggle_task_list(
        &mut self,
        _: &ToggleTaskList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Task, window, cx);
    }

    pub(super) fn toggle_quote(
        &mut self,
        _: &ToggleQuote,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Quote, window, cx);
    }

    pub(super) fn move_line_up_action(
        &mut self,
        _: &MoveLineUp,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        if commands::move_lines_up(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    pub(super) fn move_line_down_action(
        &mut self,
        _: &MoveLineDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        if commands::move_lines_down(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    pub(super) fn duplicate_line_action(
        &mut self,
        _: &DuplicateLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::duplicate_lines(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    // ---- 文件（动作上报，持久化在 app 层） ----

    pub(super) fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::SaveRequested);
    }

    pub(super) fn save_as(&mut self, _: &SaveAs, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::SaveAsRequested);
    }

    pub(super) fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::OpenRequested);
    }

    pub(super) fn new_doc(&mut self, _: &New, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::NewRequested);
    }

    pub(super) fn export_html_action(
        &mut self,
        _: &ExportHtml,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::ExportHtml);
    }

    pub(super) fn export_pdf_action(
        &mut self,
        _: &ExportPdf,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::ExportPdf);
    }

    pub(super) fn open_folder_action(
        &mut self,
        _: &OpenFolder,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::OpenFolder);
    }

    pub(super) fn close_tab_action(
        &mut self,
        _: &CloseTab,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.close_tab(self.active_tab, cx);
    }

    pub(super) fn reopen_closed_tab_action(
        &mut self,
        _: &ReopenClosedTab,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.reopen_closed_tab(cx);
    }

    pub(super) fn export_docx_action(
        &mut self,
        _: &ExportDocx,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::ExportDocx);
    }

    pub(super) fn open_settings_action(
        &mut self,
        _: &OpenSettings,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.emit(EditorEvent::SettingsWindow);
    }

    pub(super) fn toggle_sidebar_button(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub(super) fn dismiss_overlays(&mut self) {
        self.active_menu = None;
        self.active_submenu = None;
        self.active_context_menu = None;
        self.slash_menu = None;
        self.wiki_menu = None;
        self.table_grid_hover = None;
        self.table_toolbar_more = false;
        self.code_lang_picker = None;
    }

    /// 跳转到文档字节偏移（大纲条目等按偏移索引使用）并将目标对齐到视口顶部。
    pub fn jump_to_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        let clamped = offset.min(self.doc.len_bytes());
        self.commit_mark();
        self.sel = Selection::collapsed(clamped);
        self.sync_col();
        self.scroll_caret = true;
        self.scroll_caret_align_top = true;
        cx.notify();
    }

    pub(super) fn toggle_preview_action(
        &mut self,
        _: &TogglePreview,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_mode = !self.preview_mode;
        cx.notify();
    }

    pub(super) fn toggle_source_mode_action(
        &mut self,
        _: &ToggleSourceMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.source_mode = !self.source_mode;
        let msg = if self.source_mode {
            "已切换纯源码视图"
        } else {
            "已切换所见即所得视图"
        };
        self.set_note(Some(msg.into()), cx);
    }

    /// 帧耗时 overlay 开关（F12；Phase 1 度量先行）。
    pub(super) fn toggle_perf(&mut self, _: &TogglePerf, _: &mut Window, cx: &mut Context<Self>) {
        let mut p = self.perf.get();
        p.show = !p.show;
        self.perf.set(p);
        cx.notify();
    }

    pub(super) fn toggle_sidebar_action(
        &mut self,
        _: &ToggleSidebar,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub(super) fn next_tab_action(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1 {
            let next = (self.active_tab + 1) % self.tabs.len();
            self.switch_tab(next, cx);
        }
    }

    pub(super) fn prev_tab_action(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1 {
            let prev = if self.active_tab == 0 {
                self.tabs.len() - 1
            } else {
                self.active_tab - 1
            };
            self.switch_tab(prev, cx);
        }
    }

    pub(super) fn apply_table_command(
        &mut self,
        action: fn(&mut Document, &mut Selection, &mut History, std::time::Instant) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        if action(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.focus(&self.focus.clone());
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    pub(super) fn apply_table_alignment(
        &mut self,
        align: commands::TableAlignment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        if commands::table_toggle_alignment(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            align,
            now,
        ) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.focus(&self.focus.clone());
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    pub(super) fn copy_current_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.sel.head.min(self.doc.len_bytes());
        if let Some(range) = commands::table_block_range(&self.doc, head) {
            let md = self.doc.text_slice(range);
            if !md.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(md));
                self.set_note(Some("已复制整张表格 Markdown".into()), cx);
            }
        }
        window.focus(&self.focus.clone());
    }

    pub(super) fn copy_code_block(&mut self, block_index: usize, cx: &mut Context<Self>) {
        if block_index >= self.doc.block_count() {
            return;
        }
        let raw = self.doc.block_text(block_index);
        let mut lines: Vec<&str> = raw.lines().collect();
        if lines
            .first()
            .is_some_and(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~"))
        {
            lines.remove(0);
        }
        if lines
            .last()
            .is_some_and(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~"))
        {
            lines.pop();
        }
        let code = lines.join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        let start = std::time::Instant::now();
        self.copied_code_block = Some((block_index, start));
        self.copied_anim_gen = self.copied_anim_gen.wrapping_add(1);
        let anim_gen = self.copied_anim_gen;
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            // 弹出过渡帧（0..230ms）
            while start.elapsed().as_millis() < 230 {
                bg.timer(std::time::Duration::from_millis(16)).await;
                let keep_going = view
                    .update(cx, |this, cx| {
                        if this.copied_anim_gen != anim_gen {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            // 稳定保持期（不轮询）
            let hold = std::time::Duration::from_millis(1500).saturating_sub(start.elapsed());
            if !hold.is_zero() {
                bg.timer(hold).await;
            }
            // 淡出回落帧（1500..1820ms）
            while start.elapsed().as_millis() < 1820 {
                bg.timer(std::time::Duration::from_millis(16)).await;
                let keep_going = view
                    .update(cx, |this, cx| {
                        if this.copied_anim_gen != anim_gen {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            let _ = view.update(cx, |this, cx| {
                if this.copied_anim_gen == anim_gen {
                    this.copied_code_block = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    // ---- 标题级别（Ctrl+1..6 / Ctrl+0，Typora 行为） ----

    pub(super) fn heading_1(&mut self, _: &Heading1, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(1, cx);
    }

    pub(super) fn heading_2(&mut self, _: &Heading2, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(2, cx);
    }

    pub(super) fn heading_3(&mut self, _: &Heading3, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(3, cx);
    }

    pub(super) fn heading_4(&mut self, _: &Heading4, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(4, cx);
    }

    pub(super) fn heading_5(&mut self, _: &Heading5, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(5, cx);
    }

    pub(super) fn heading_6(&mut self, _: &Heading6, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(6, cx);
    }

    pub(super) fn body_text(&mut self, _: &BodyText, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(0, cx);
    }

    /// 字号缩放（`Ctrl+=` / `Ctrl+-`）：按 1px 步进，落在设置窗口同一个区间内。
    ///
    /// 直接改 `settings.base_font_size` 并 bump `settings_gen`：行高表与视觉行数
    /// 都靠这个代次做脏检测，因此不需要额外失效逻辑。同时 emit 设置变更以持久化。
    pub(super) fn zoom_font_by(&mut self, delta: f32, cx: &mut Context<Self>) {
        const MIN: f32 = 12.0;
        const MAX: f32 = 28.0;
        let next = (self.settings.base_font_size + delta).clamp(MIN, MAX);
        if (next - self.settings.base_font_size).abs() < f32::EPSILON {
            return;
        }
        self.settings.base_font_size = next;
        self.settings_gen += 1;
        let msg = format!("字号：{next:.0}px");
        self.set_note(Some(msg), cx);
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    pub(super) fn zoom_in(&mut self, _: &ZoomIn, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_font_by(1.0, cx);
    }

    pub(super) fn zoom_out(&mut self, _: &ZoomOut, _: &mut Window, cx: &mut Context<Self>) {
        self.zoom_font_by(-1.0, cx);
    }

    /// 恢复默认字号（18px，与 `UiSettings::default` 一致）。
    pub(super) fn zoom_reset(&mut self, _: &ZoomReset, _: &mut Window, cx: &mut Context<Self>) {
        let next = 18.0f32;
        if (next - self.settings.base_font_size).abs() < f32::EPSILON {
            return;
        }
        self.settings.base_font_size = next;
        self.settings_gen += 1;
        self.set_note(Some("字号已重置为 18px".into()), cx);
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    pub(super) fn indent_action(
        &mut self,
        _: &Indent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.confirm_wiki_menu(Some(window), cx) {
            return;
        }
        if self.confirm_slash_menu(Some(window), cx) {
            return;
        }
        if self.accept_ai_ghost(window, cx) {
            return;
        }
        let now = std::time::Instant::now();
        let spaces = self.settings.tab_spaces.max(1) as usize;
        nmd_engine::commands::indent_with(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            spaces,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    pub(super) fn outdent_action(
        &mut self,
        _: &Outdent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = std::time::Instant::now();
        let spaces = self.settings.tab_spaces.max(1) as usize;
        nmd_engine::commands::outdent_with(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            spaces,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    /// 把当前行转为 ATX 标题（level 0 = 段落）。已是该级别时回段落
    /// （toggle）；仅作用于标题/段落/空行，列表引用代码块不动。
    pub(super) fn set_heading_level(&mut self, level: u8, cx: &mut Context<Self>) {
        self.commit_mark();
        let head = self.sel.head.min(self.doc.len_bytes());
        let line = self.doc.line_of(head);
        let ls = self.doc.line_start(line);
        let le = self.doc.line_end(line);
        let text = self.doc.text_slice(ls..le);
        let hashes = text.bytes().take_while(|&b| b == b'#').count();
        let is_heading =
            (1..=6).contains(&hashes) && (text.len() == hashes || text.as_bytes()[hashes] == b' ');
        if !is_heading
            && !matches!(
                self.doc.block_kind_at(head),
                Some(BlockKind::Paragraph) | None
            )
        {
            return;
        }
        let content_start = if is_heading {
            let mut idx = hashes;
            if text[idx..].starts_with(' ') {
                idx += 1;
            }
            idx
        } else {
            0
        };
        // 同级别再按一次 → 回段落
        let level = if is_heading && hashes == level as usize && level > 0 {
            0
        } else {
            level
        };
        let new_prefix = if level == 0 {
            String::new()
        } else {
            format!("{} ", "#".repeat(level as usize))
        };
        if !is_heading && level == 0 {
            return;
        }
        let now = self.now();
        let cursor_in_prefix = head < ls + content_start;
        commands::replace_range_as(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            ls..ls + content_start,
            &new_prefix,
            nmd_engine::CommandKind::Format,
            now,
        );
        if cursor_in_prefix {
            self.sel = Selection::collapsed(ls + new_prefix.len());
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }
}

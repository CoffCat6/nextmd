//! 输入法协议（EntityInputHandler）与聚焦（Focusable）实现。

use super::*;

impl BlockPrototype {
    // ---- IME 协议（UTF-16）：文本域 = 活动块 ----

    fn ime_domain(&self) -> (usize, String) {
        match self.doc.block_at(self.sel.head.min(self.doc.len_bytes())) {
            Some(index) => {
                let base = self.doc.block(index).start;
                (base, self.doc.block_text(index))
            }
            None => (self.sel.head, String::new()),
        }
    }

    fn offset_from_utf16(&self, base: usize, text: &str, utf16: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in text.chars() {
            if utf16_count >= utf16 {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        base + utf8_offset
    }

    fn offset_to_utf16(&self, base: usize, text: &str, offset: usize) -> usize {
        let offset = offset.min(base + text.len());
        text[..offset - base].chars().map(char::len_utf16).sum()
    }

    fn range_to_utf16(&self, base: usize, text: &str, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(base, text, range.start)..self.offset_to_utf16(base, text, range.end)
    }

    fn range_from_utf16(
        &self,
        base: usize,
        text: &str,
        range_utf16: &Range<usize>,
    ) -> Range<usize> {
        self.offset_from_utf16(base, text, range_utf16.start)
            ..self.offset_from_utf16(base, text, range_utf16.end)
    }
}

impl Focusable for BlockPrototype {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for BlockPrototype {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let (base, text) = self.ime_domain();
        let range = self.range_from_utf16(base, &text, &range_utf16);
        adjusted_range.replace(self.range_to_utf16(base, &text, &range));
        Some(text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (base, text) = self.ime_domain();
        let range = self.sel.range();
        let local = self.range_to_utf16(base, &text, &range);
        Some(UTF16Selection {
            range: local,
            reversed: self.sel.is_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let (base, text) = self.ime_domain();
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(base, &text, range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (base, text) = self.ime_domain();
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(base, &text, range))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        self.commit_mark();
        let sanitized;
        let effective_text = if !self.source_mode
            && matches!(
                self.doc
                    .block_kind_at(range.start.min(self.doc.len_bytes())),
                Some(BlockKind::Table { .. })
            ) {
            sanitized = commands::sanitize_table_cell_text(new_text);
            sanitized.as_str()
        } else {
            new_text
        };
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            range,
            effective_text,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.clamp_sel();
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (base, text) = self.ime_domain();
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(base, &text, range))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            range.clone(),
            new_text,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        if let Some(selected) = new_selected_range_utf16 {
            self.sel.head = range.start + self.offset_from_utf16(base, &text, selected.start);
            self.clamp_sel();
        }
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (base, text) = self.ime_domain();
        let range = self.range_from_utf16(base, &text, &range_utf16);
        let start_line = self.doc.line_of(range.start.min(self.doc.len_bytes()));
        let end_line = self
            .doc
            .line_of(range.end.saturating_sub(1).min(self.doc.len_bytes()));
        let ht = self.hit_test.borrow();
        let entry0 = start_line
            .checked_sub(ht.entries_base)
            .and_then(|index| ht.entries.get(index))?;
        let entry1 = end_line
            .checked_sub(ht.entries_base)
            .and_then(|index| ht.entries.get(index))?;
        let wrapped0 = entry0.wrapped.as_ref()?;
        let pitch = px(entry0.row_h);
        let map_index = |entry: &LineEntry, line: usize, abs_off: usize| -> usize {
            if let Some(row) = &entry.rendered_row {
                let c_idx = row
                    .map
                    .partition_point(|&v| row.block_start + (v as usize) < abs_off)
                    .min(row.content_len);
                row.prefix_len + c_idx
            } else {
                abs_off.saturating_sub(self.doc.line_start(line))
            }
        };
        // wrap 后：start/end 可能落在不同视觉行，y 随行号
        let pos0 =
            wrapped0.position_for_index(map_index(entry0, start_line, range.start), pitch)?;
        let pos1 = if start_line == end_line {
            wrapped0.position_for_index(map_index(entry0, start_line, range.end), pitch)
        } else {
            entry1.wrapped.as_ref().and_then(|wrapped| {
                wrapped.position_for_index(map_index(entry1, end_line, range.end), pitch)
            })
        };
        let (band_y, band_h) = centered_line_band(
            wrapped0,
            entry0.font_size,
            self.settings.line_height.max(1.0),
            entry0.row_h,
        );
        let p1 = pos1.unwrap_or(point(px(f32::from(entry1.width)), pos0.y));
        Some(Bounds::from_corners(
            point(
                entry0.origin.x + pos0.x,
                entry0.origin.y + pos0.y + px(band_y),
            ),
            point(
                entry1.origin.x + p1.x,
                entry0.origin.y + pos0.y + px(band_y + band_h),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line = self.hit_line(point)?;
        let (base, text) = self.ime_domain();
        let offset = self
            .offset_at_point_in_line(point, line)
            .clamp(base, base + text.len());
        Some(self.offset_to_utf16(base, &text, offset))
    }
}

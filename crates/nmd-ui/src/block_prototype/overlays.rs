//! 浮层命令面板、快速切换（Ctrl+K）、斜杠菜单、Wiki 双链补全与工作区全文搜索/反链调度。

use super::*;

impl BlockPrototype {
    pub(super) fn confirm_export_dialog(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        self.export_dialog_open = false;
        let st = self.export_dialog_state;
        match st.format {
            ExportFormat::Html => {
                let custom_css = self.html_custom_css_input.read(cx).content();
                cx.emit(EditorEvent::ExportHtmlCustom {
                    include_toc: st.html_include_toc,
                    light_only: st.html_light_only,
                    custom_css,
                });
            }
            ExportFormat::Pdf => cx.emit(EditorEvent::ExportPdfCustom {
                paper: st.pdf_paper,
                margin_cm: st.pdf_margin_cm,
                font_pt: st.pdf_font_pt,
                page_numbers: st.pdf_page_numbers,
            }),
            ExportFormat::Docx => cx.emit(EditorEvent::ExportDocx),
        }
        if let Some(w) = window {
            w.focus(&self.focus.clone());
        } else {
            self.pending_focus_editor = true;
        }
        cx.notify();
    }

    pub(super) fn quick_open_action(
        &mut self,
        _: &QuickOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.quick_open = !self.quick_open;
        self.quick_open_selected = 0;
        self.popup_scroll_handle.set_offset(point(px(0.), px(0.)));
        if self.quick_open {
            self.quick_open_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.quick_open_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    /// `Ctrl+G`：跳转到指定行（1 起）。输入非数字或越界时钳到合法范围。
    pub(super) fn goto_line_action(
        &mut self,
        _: &GotoLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.goto_line_open = true;
        self.goto_line_input
            .update(cx, |i, cx| i.set_content("", cx));
        self.goto_line_input.read(cx).focus(window);
        cx.notify();
    }

    /// 提交行号：接受 `42` / `42:8`（行:列）两种写法，越界钳到文档范围。
    pub(super) fn submit_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_goto_line(cx);
        window.focus(&self.focus.clone());
        cx.notify();
    }

    /// 无窗口版本（`TextInputSubmitted` 回调里没有 `Window`）。
    pub(super) fn submit_goto_line_no_window(&mut self, cx: &mut Context<Self>) {
        self.apply_goto_line(cx);
        self.pending_focus_editor = true;
        cx.notify();
    }

    fn apply_goto_line(&mut self, cx: &mut Context<Self>) {
        let raw = self.goto_line_input.read(cx).content();
        self.goto_line_open = false;
        let text = raw.trim().to_string();
        if text.is_empty() {
            return;
        }
        let Some((line_no, col)) = parse_goto_line_input(&text) else {
            self.set_note(Some(format!("无效行号：{text}")), cx);
            return;
        };
        let total = self.doc.line_count();
        // 1 起 → 0 起，越界钳到末行
        let line = line_no.saturating_sub(1).min(total.saturating_sub(1));
        let offset = match col {
            Some(col_no) => self.doc.offset_at_col(line, col_no.saturating_sub(1)),
            None => self.doc.line_start(line),
        };
        self.jump_to_offset(offset, cx);
    }

    pub(super) fn cancel_goto_line(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.goto_line_open = false;
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn quick_open_candidates(&self, cx: &App) -> Vec<PathBuf> {
        let query = self
            .quick_open_input
            .read(cx)
            .content()
            .trim()
            .to_lowercase();
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut seen_keys: Vec<String> = Vec::new();
        // 候选来源：已打开标签（最常见的切换目标，含工作区外文件）→ 工作区 → 最近文件；
        // 无路径的未保存新文档跳过（快速切换按路径打开）。
        // 去重按平台比较键（Windows/macOS 大小写不敏感文件系统）
        let sources = self
            .tabs
            .iter()
            .filter_map(|tab| tab.path.clone())
            .chain(self.workspace_files.iter().cloned())
            .chain(self.recents.iter().cloned());
        for p in sources {
            let key = nmd_platform::normalize_path_key(&p);
            if !seen_keys.contains(&key)
                && (query.is_empty() || p.to_string_lossy().to_lowercase().contains(&query))
            {
                seen_keys.push(key);
                candidates.push(p);
            }
        }
        candidates.truncate(12);
        candidates
    }

    pub(super) fn confirm_quick_open(&mut self, cx: &mut Context<Self>) {
        let candidates = self.quick_open_candidates(cx);
        if let Some(path) = candidates
            .get(self.quick_open_selected)
            .or_else(|| candidates.first())
        {
            let target = path.clone();
            self.quick_open = false;
            cx.emit(EditorEvent::OpenPath(target));
        } else {
            self.quick_open = false;
        }
        self.pending_focus_editor = true;
        cx.notify();
    }

    pub(super) fn command_palette_action(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.quick_open = false;
        self.command_palette = !self.command_palette;
        self.command_palette_selected = 0;
        self.popup_scroll_handle.set_offset(point(px(0.), px(0.)));
        if self.command_palette {
            self.command_palette_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.command_palette_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    pub(super) fn command_palette_candidates(&self, cx: &App) -> Vec<&'static PaletteCommand> {
        let query = self.command_palette_input.read(cx).content();
        filter_palette_commands(&query)
    }

    pub(super) fn confirm_command_palette_no_window(&mut self, cx: &mut Context<Self>) {
        self.confirm_command_palette(None, cx);
    }

    pub(super) fn confirm_command_palette(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let candidates = self.command_palette_candidates(cx);
        let chosen = candidates
            .get(self.command_palette_selected)
            .or_else(|| candidates.first())
            .map(|c| c.id);
        self.command_palette = false;
        if let Some(id) = chosen {
            self.execute_palette_command(id, window, cx);
        } else if let Some(w) = window {
            w.focus(&self.focus.clone());
        } else {
            self.pending_focus_editor = true;
        }
        cx.notify();
    }

    pub(super) fn execute_palette_command(
        &mut self,
        id: &str,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match id {
            "quick_open" => {
                if let Some(w) = window.as_deref_mut() {
                    self.quick_open_action(&QuickOpen, w, cx);
                } else {
                    self.quick_open = true;
                    self.quick_open_selected = 0;
                }
            }
            "search" => {
                if let Some(w) = window.as_deref_mut() {
                    self.search_open_action(&SearchOpen, w, cx);
                } else {
                    self.search_open = true;
                }
            }
            "workspace_search" => {
                if let Some(w) = window.as_deref_mut() {
                    self.workspace_search_open_action(&WorkspaceSearchOpen, w, cx);
                } else {
                    self.sidebar_open = true;
                    self.sidebar_tab = SidebarTab::Search;
                    self.trigger_workspace_search(cx);
                }
            }
            "toggle_preview" => {
                self.preview_mode = !self.preview_mode;
                let math_fg = window
                    .as_deref()
                    .map(|w| theme_of_window(w, &self.settings).fg)
                    .unwrap_or_else(|| {
                        theme_for_settings(&self.settings, gpui::WindowAppearance::Dark).fg
                    });
                self.sync_preview_heights(self.settings.base_font_size, self.editor_width, math_fg);
            }
            "toggle_source" => {
                self.source_mode = !self.source_mode;
            }
            "toggle_code_wrap" => {
                self.toggle_code_wrap(cx);
            }
            "toggle_sidebar" => {
                self.sidebar_open = !self.sidebar_open;
            }
            "goto_line" => {
                self.goto_line_open = true;
                self.goto_line_input
                    .update(cx, |i, cx| i.set_content("", cx));
            }
            "zoom_in" => self.zoom_font_by(1.0, cx),
            "zoom_out" => self.zoom_font_by(-1.0, cx),
            "zoom_reset" => {
                if (self.settings.base_font_size - 18.0).abs() > f32::EPSILON {
                    self.settings.base_font_size = 18.0;
                    self.settings_gen += 1;
                    cx.emit(EditorEvent::SettingsChanged);
                }
            }
            "reopen_closed_tab" => self.reopen_closed_tab(cx),
            "toggle_tags_panel" => {
                self.sidebar_open = true;
                self.sidebar_tab = SidebarTab::Tags;
                self.refresh_tag_index(cx);
            }
            "open_settings" => cx.emit(EditorEvent::SettingsWindow),
            "insert_math" => {
                let now = self.now();
                commands::insert_math_block(&mut self.doc, &mut self.sel, &mut self.history, now);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "toggle_inline_math" => {
                let now = self.now();
                commands::wrap_or_insert_pair(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    "$",
                    "$",
                    now,
                );
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "insert_image" => cx.emit(EditorEvent::InsertImageRequested),
            "insert_table" => {
                let now = self.now();
                let snippet = "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n|  |  |  |";
                let start = self.sel.range().start;
                commands::insert_text(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    snippet,
                    now,
                );
                self.sel = Selection::collapsed(start + 2);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "table_insert_row_above"
            | "table_insert_row_below"
            | "table_insert_col_left"
            | "table_insert_col_right"
            | "table_move_row_up"
            | "table_move_row_down"
            | "table_move_col_left"
            | "table_move_col_right"
            | "table_duplicate_row"
            | "table_clear_cell"
            | "table_delete_row"
            | "table_delete_col"
            | "table_format"
            | "table_delete" => {
                let action: fn(
                    &mut Document,
                    &mut Selection,
                    &mut History,
                    std::time::Instant,
                ) -> bool = match id {
                    "table_insert_row_above" => commands::table_insert_row_above,
                    "table_insert_row_below" => commands::table_insert_row_below,
                    "table_insert_col_left" => commands::table_insert_col_left,
                    "table_insert_col_right" => commands::table_insert_col_right,
                    "table_move_row_up" => commands::table_move_row_up,
                    "table_move_row_down" => commands::table_move_row_down,
                    "table_move_col_left" => commands::table_move_col_left,
                    "table_move_col_right" => commands::table_move_col_right,
                    "table_duplicate_row" => commands::table_duplicate_row,
                    "table_clear_cell" => commands::table_clear_cell,
                    "table_delete_row" => commands::table_delete_current_row,
                    "table_delete_col" => commands::table_delete_current_col,
                    "table_format" => commands::table_format,
                    _ => commands::table_delete_table,
                };
                let now = self.now();
                if action(&mut self.doc, &mut self.sel, &mut self.history, now) {
                    self.mark_dirty(cx);
                    self.schedule_autosave(cx);
                    self.sync_col();
                }
            }
            "table_copy" => {
                let head = self.sel.head.min(self.doc.len_bytes());
                if let Some(range) = commands::table_block_range(&self.doc, head) {
                    let md = self.doc.text_slice(range);
                    if !md.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(md));
                        self.set_note(Some("已复制整张表格 Markdown".into()), cx);
                    }
                }
            }
            "insert_code" => {
                let now = self.now();
                commands::insert_code_block(&mut self.doc, &mut self.sel, &mut self.history, now);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "insert_link" => {
                let now = self.now();
                commands::insert_link(&mut self.doc, &mut self.sel, &mut self.history, now);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "ai_continue" => {
                if !self.ai_busy {
                    self.ai_busy = true;
                    let (before, after) = self.ai_continue_context();
                    cx.emit(EditorEvent::AiContinue { before, after });
                }
            }
            "ai_polish" => {
                let range = self.sel.range();
                if !self.ai_busy && !range.is_empty() {
                    self.ai_busy = true;
                    let selected = self.doc.text_slice(range);
                    cx.emit(EditorEvent::AiPolish(selected));
                }
            }
            "ai_custom" => {
                if let Some(w) = window.as_deref_mut() {
                    self.ai_custom_open_action(&AiCustomOpen, w, cx);
                } else {
                    self.ai_prompt_open = true;
                }
            }
            "export_html" => cx.emit(EditorEvent::ExportHtml),
            "export_pdf" => cx.emit(EditorEvent::ExportPdf),
            "export_docx" => cx.emit(EditorEvent::ExportDocx),
            "export_options" => {
                self.export_dialog_open = true;
            }
            "save" => cx.emit(EditorEvent::SaveRequested),
            "new_doc" => cx.emit(EditorEvent::NewRequested),
            "open_folder" => cx.emit(EditorEvent::OpenFolder),
            _ => {}
        }
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            if !self.search_open && !self.quick_open {
                w.focus(&self.focus.clone());
            }
        } else if !self.search_open
            && !self.quick_open
            && !self.ai_prompt_open
            && !self.export_dialog_open
        {
            self.pending_focus_editor = true;
        }
    }

    pub(super) fn can_trigger_slash_at(&self, offset: usize) -> bool {
        if !self.sel.is_empty() {
            return false;
        }
        let check_at = offset.min(self.doc.len_bytes());
        if matches!(
            self.doc.block_kind_at(check_at),
            Some(BlockKind::CodeBlock { .. } | BlockKind::MathBlock)
        ) {
            return false;
        }
        if offset == 0 {
            return true;
        }
        let prev = cursor::left(&self.doc, offset);
        self.doc
            .text_slice(prev..offset)
            .chars()
            .next()
            .is_some_and(|c| c == '\n' || c.is_whitespace())
    }

    pub(super) fn slash_query(&self) -> Option<String> {
        let state = self.slash_menu?;
        let head = self.sel.head;
        if !self.sel.is_empty()
            || state.trigger_offset >= self.doc.len_bytes()
            || head <= state.trigger_offset
            || self.doc.line_of(head) != self.doc.line_of(state.trigger_offset)
        {
            return None;
        }
        if self
            .doc
            .text_slice(state.trigger_offset..state.trigger_offset + 1)
            != "/"
        {
            return None;
        }
        let q = self.doc.text_slice(state.trigger_offset + 1..head);
        if q.contains('\n') || q.len() > 32 || q.contains(' ') {
            return None;
        }
        Some(q)
    }

    pub(super) fn sync_slash_menu(&mut self) {
        if self.slash_menu.is_some() && self.slash_query().is_none() {
            self.slash_menu = None;
        } else if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count == 0 {
                state.selected = 0;
            } else {
                state.selected = state.selected.min(count - 1);
            }
            self.slash_menu = Some(state);
        }
    }

    pub(super) fn slash_candidates(&self) -> Vec<&'static SlashItem> {
        let Some(query) = self.slash_query() else {
            return Vec::new();
        };
        filter_slash_items(&query)
    }

    pub(super) fn confirm_slash_menu(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let candidates = self.slash_candidates();
        let Some(state) = self.slash_menu else {
            return false;
        };
        let Some(item) = candidates
            .get(state.selected)
            .or_else(|| candidates.first())
        else {
            self.slash_menu = None;
            return false;
        };
        self.apply_slash_item_inner(item.id, window, cx);
        true
    }

    pub(super) fn apply_slash_item(
        &mut self,
        id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_slash_item_inner(id, Some(window), cx);
    }

    pub(super) fn apply_slash_item_inner(
        &mut self,
        id: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.slash_menu.take() else {
            return;
        };
        let replace_end = self
            .sel
            .head
            .max(state.trigger_offset + 1)
            .min(self.doc.len_bytes());
        let (snippet, rel_cursor) = slash_snippet(id);
        self.commit_mark();
        let now = self.now();
        commands::replace_range_as(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            state.trigger_offset..replace_end,
            snippet,
            nmd_engine::CommandKind::Edit,
            now,
        );
        let new_head = (state.trigger_offset + rel_cursor).min(self.doc.len_bytes());
        self.sel = Selection::collapsed(new_head);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn trigger_anchor_point(&self, trigger_offset: usize) -> Point<Pixels> {
        let line = self.doc.line_of(trigger_offset.min(self.doc.len_bytes()));
        let ls = self.doc.line_start(line);
        let ht = self.hit_test.borrow();
        if let Some(entry) = line
            .checked_sub(ht.entries_base)
            .and_then(|idx| ht.entries.get(idx))
            && let Some(wrapped) = &entry.wrapped
            && let Some(pos) =
                wrapped.position_for_index(trigger_offset.saturating_sub(ls), px(entry.row_h))
        {
            let x = f32::from(entry.origin.x + pos.x).max(24.0);
            let y = f32::from(entry.origin.y + pos.y + px(entry.row_h))
                .clamp(48.0, (self.viewport_h.get() - 220.0).max(80.0));
            return point(px(x), px(y));
        }
        point(px(120.), px(120.))
    }

    pub(super) fn slash_anchor_point(&self) -> Point<Pixels> {
        self.slash_menu.map_or(point(px(120.), px(120.)), |state| {
            self.trigger_anchor_point(state.trigger_offset)
        })
    }

    pub(super) fn workspace_search_open_action(
        &mut self,
        _: &WorkspaceSearchOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Search;
        self.workspace_search_input.read(cx).focus(window);
        self.trigger_workspace_search(cx);
        cx.notify();
    }

    /// 工作区搜索与跨文件替换共用的匹配选项。
    pub(super) fn workspace_search_options(&self) -> nmd_engine::SearchOptions {
        nmd_engine::SearchOptions {
            case_sensitive: self.workspace_search_case,
            whole_word: self.workspace_search_whole_word,
            use_regex: self.workspace_search_regex,
            preserve_case: false,
            scope: None,
        }
    }

    pub(super) fn trigger_workspace_search(&mut self, cx: &mut Context<Self>) {
        // 查找词或匹配选项变了：之前算好的替换方案不再对应
        self.workspace_replace_plan = None;
        let query = self.workspace_search_input.read(cx).content();
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            self.workspace_search_gen = self.workspace_search_gen.wrapping_add(1);
            self.workspace_search_hits.clear();
            self.workspace_search_limited = false;
            return;
        }
        self.workspace_search_gen = self.workspace_search_gen.wrapping_add(1);
        let gen_id = self.workspace_search_gen;
        let files = self.workspace_files.clone();
        let opts = self.workspace_search_options();
        let current_override = self.path.clone().map(|p| (p, self.doc.to_markdown()));
        let index = std::sync::Arc::clone(&self.workspace_index);
        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let (hits, limited) = bg
                .spawn(async move {
                    const LIMIT: usize = 500;
                    let mut out = Vec::new();
                    let mut limited = false;
                    for path in files {
                        if out.len() >= LIMIT {
                            limited = true;
                            break;
                        }
                        // 当前文档用内存中的最新文本（可能有未保存修改）
                        if let Some((ref cur_p, ref cur_txt)) = current_override
                            && cur_p == &path
                        {
                            collect_search_hits(&path, cur_txt, &trimmed, &opts, LIMIT, &mut out);
                            continue;
                        }
                        // 其余文件走会话内索引（命中即不读盘）
                        let text = {
                            let Ok(mut guard) = index.lock() else {
                                continue;
                            };
                            guard.get_or_load(&path).map(|entry| entry.text.clone())
                        };
                        let Some(text) = text else {
                            continue;
                        };
                        collect_search_hits(&path, &text, &trimmed, &opts, LIMIT, &mut out);
                    }
                    if out.len() >= LIMIT {
                        limited = true;
                    }
                    (out, limited)
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.workspace_search_gen == gen_id {
                    this.workspace_search_hits = hits;
                    this.workspace_search_limited = limited;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 让工作区索引与磁盘/工作区列表对齐（工作区刷新、外部修改、保存后调用）。
    pub(super) fn sync_workspace_index(&self) {
        let Ok(mut index) = self.workspace_index.lock() else {
            return;
        };
        index.retain_paths(&self.workspace_files);
        if let Some(current) = self.path.as_deref() {
            // 当前文档可能有未保存修改或刚保存：让索引下次重读
            index.invalidate(current);
        }
    }

    pub(super) fn refresh_backlinks(&mut self, cx: &mut Context<Self>) {
        let Some(cur_path) = self.path.clone() else {
            self.backlinks.clear();
            return;
        };
        let Some(target_stem) = cur_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
        else {
            self.backlinks.clear();
            return;
        };
        self.backlinks_gen = self.backlinks_gen.wrapping_add(1);
        let gen_id = self.backlinks_gen;
        let files = self.workspace_files.clone();
        let index = std::sync::Arc::clone(&self.workspace_index);
        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let hits = bg
                .spawn(async move {
                    let mut out = Vec::new();
                    for path in files {
                        if path == cur_path {
                            continue;
                        }
                        // 走索引：反链扫描与搜索共用同一份缓存
                        let text = {
                            let Ok(mut guard) = index.lock() else {
                                continue;
                            };
                            guard.get_or_load(&path).map(|entry| entry.text.clone())
                        };
                        let Some(text) = text else {
                            continue;
                        };
                        collect_backlinks_in_text(&path, &text, &target_stem, &mut out);
                    }
                    out
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.backlinks_gen == gen_id {
                    this.backlinks = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 重建标签聚合（标签 → 文件+出现次数）。走索引，不重复读盘。
    pub(super) fn refresh_tag_index(&mut self, cx: &mut Context<Self>) {
        self.tag_index_gen = self.tag_index_gen.wrapping_add(1);
        let gen_id = self.tag_index_gen;
        let files = self.workspace_files.clone();
        let index = std::sync::Arc::clone(&self.workspace_index);
        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let index_result = bg
                .spawn(async move {
                    let Ok(mut guard) = index.lock() else {
                        return Vec::new();
                    };
                    // 先补齐工作区文件（首次打开标签面板时全量建立索引）
                    for path in &files {
                        guard.get_or_load(path);
                    }
                    guard.tag_index()
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.tag_index_gen == gen_id {
                    this.tag_index = index_result;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// 选中/取消选中某个标签（None = 收起文件清单）。
    pub(super) fn select_tag(&mut self, tag: Option<String>, cx: &mut Context<Self>) {
        self.selected_tag = match tag {
            Some(t) if self.selected_tag.as_deref() == Some(t.as_str()) => None,
            other => other,
        };
        cx.notify();
    }

    /// 打开含指定标签的文件，并跳到该标签第一次出现的位置。
    pub(super) fn open_tag_in_file(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let tag = match self.selected_tag.clone() {
            Some(t) => t,
            None => return,
        };
        let offset = {
            let Ok(index) = self.workspace_index.lock() else {
                return;
            };
            index
                .tag_hits(&path)
                .iter()
                .find(|(_, name)| nmd_core::tags::normalize_tag(name) == tag)
                .map(|(off, _)| *off)
        };
        match offset {
            Some(off) => self.open_file_at_offset(path, off, cx),
            None => {
                // 索引未命中（例如刚打开面板）：退化为打开文件本身
                cx.emit(EditorEvent::OpenPath(path));
                cx.notify();
            }
        }
    }

    /// 已定位到目标文件后，按标题 slug 跳转（`[[笔记#小节]]`）。
    pub fn set_pending_anchor(&mut self, path: PathBuf, slug: Option<String>) {
        self.pending_anchor = slug.map(|s| (path, s));
    }

    pub(super) fn open_file_at_offset(
        &mut self,
        path: PathBuf,
        offset: usize,
        cx: &mut Context<Self>,
    ) {
        if self.path.as_deref() == Some(path.as_path()) {
            self.jump_to_offset(offset, cx);
            return;
        }
        if let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path.as_path()))
        {
            self.switch_tab(tab_idx, cx);
            self.jump_to_offset(offset, cx);
            return;
        }
        self.pending_jump_offset = Some((path.clone(), offset));
        cx.emit(EditorEvent::OpenPath(path));
    }

    /// 大纲 ScrollSpy 锚点：若当前光标处于可视范围内，优先跟随光标章节；
    /// 否则自动跟随当前视口顶部所在章节。
    pub(super) fn outline_scroll_anchor_offset(&self) -> usize {
        let len = self.doc.len_bytes();
        let head = self.sel.head.min(len);
        let line_count = self.doc.line_count();
        if line_count == 0 || self.line_prefix.len() <= line_count {
            return head;
        }
        let scroll_top = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let viewport_h = self.viewport_h.get().max(120.0);
        let first_vis = first_visible_line(&self.line_prefix, scroll_top).min(line_count - 1);
        let end_vis = end_visible_line(&self.line_prefix, scroll_top + viewport_h);
        let cur_line = self.doc.line_of(head);
        if cur_line >= first_vis && cur_line < end_vis {
            head
        } else {
            self.doc.line_start(first_vis)
        }
    }

    pub(super) fn can_trigger_wiki_at(&self, offset: usize) -> bool {
        if !self.sel.is_empty() || offset == 0 {
            return false;
        }
        let check_at = offset.min(self.doc.len_bytes());
        if matches!(
            self.doc.block_kind_at(check_at),
            Some(BlockKind::CodeBlock { .. } | BlockKind::MathBlock)
        ) {
            return false;
        }
        let prev = cursor::left(&self.doc, offset);
        self.doc.text_slice(prev..offset) == "["
    }

    pub(super) fn wiki_query(&self) -> Option<String> {
        let state = self.wiki_menu?;
        let head = self.sel.head;
        if !self.sel.is_empty()
            || state.trigger_offset + 2 > self.doc.len_bytes()
            || head < state.trigger_offset + 2
            || self.doc.line_of(head) != self.doc.line_of(state.trigger_offset)
        {
            return None;
        }
        if self
            .doc
            .text_slice(state.trigger_offset..state.trigger_offset + 2)
            != "[["
        {
            return None;
        }
        let q = self.doc.text_slice(state.trigger_offset + 2..head);
        if q.contains('\n') || q.contains(']') || q.len() > 64 {
            return None;
        }
        Some(q)
    }

    pub(super) fn wiki_candidates(&self) -> Vec<String> {
        let Some(query) = self.wiki_query() else {
            return Vec::new();
        };
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        for p in &self.workspace_files {
            if self.path.as_ref() == Some(p) {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                && (q.is_empty() || stem.to_lowercase().contains(&q))
                && !out.iter().any(|existing: &String| existing == stem)
            {
                out.push(stem.to_string());
                if out.len() >= 12 {
                    break;
                }
            }
        }
        out
    }

    pub(super) fn sync_wiki_menu(&mut self) {
        if self.wiki_menu.is_some() && self.wiki_query().is_none() {
            self.wiki_menu = None;
        } else if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            state.selected = if count == 0 {
                0
            } else {
                state.selected.min(count - 1)
            };
            self.wiki_menu = Some(state);
        }
    }

    pub(super) fn confirm_wiki_menu(
        &mut self,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) -> bool {
        let candidates = self.wiki_candidates();
        let Some(state) = self.wiki_menu else {
            return false;
        };
        let Some(chosen) = candidates
            .get(state.selected)
            .or_else(|| candidates.first())
            .cloned()
        else {
            self.wiki_menu = None;
            return false;
        };
        self.apply_wiki_item(&chosen, window, cx);
        true
    }

    pub(super) fn apply_wiki_item(
        &mut self,
        stem: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.wiki_menu.take() else {
            return;
        };
        let mut replace_end = self
            .sel
            .head
            .max(state.trigger_offset + 2)
            .min(self.doc.len_bytes());
        // 若智能配对已自动补全了尾部 `]]`，一并覆盖以避免生成 `[[note]]]]`
        if replace_end + 2 <= self.doc.len_bytes()
            && self.doc.text_slice(replace_end..replace_end + 2) == "]]"
        {
            replace_end += 2;
        }
        let replacement = format!("[[{stem}]]");
        self.commit_mark();
        let now = self.now();
        commands::replace_range_as(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            state.trigger_offset..replace_end,
            &replacement,
            nmd_engine::CommandKind::Edit,
            now,
        );
        self.sel = Selection::collapsed(
            (state.trigger_offset + replacement.len()).min(self.doc.len_bytes()),
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    pub(super) fn wiki_anchor_point(&self) -> Point<Pixels> {
        self.wiki_menu.map_or(point(px(120.), px(120.)), |state| {
            self.trigger_anchor_point(state.trigger_offset)
        })
    }
}

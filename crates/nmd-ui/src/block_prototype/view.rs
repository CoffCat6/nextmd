//! 编辑器主视图（`impl Render for BlockPrototype`：菜单栏、侧栏、编辑/预览双栏、浮层与状态栏组装）。

use super::*;

impl Render for BlockPrototype {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let render_t0 = std::time::Instant::now();
        if std::mem::take(&mut self.pending_focus_editor) {
            window.focus(&self.focus.clone());
        }
        let theme = theme_for_settings(&self.settings, window.appearance());
        // 派生缓存同步：编辑日志 → 视觉行数（wrap 布局）→ 行高表
        let edit_log = self.doc.take_edit_log();
        self.apply_edit_log_to_layout(&edit_log, window, self.settings.base_font_size, false);
        self.apply_edit_log_to_layout(&edit_log, window, self.settings.base_font_size, true);
        self.sync_heights(self.settings.base_font_size, theme.fg);
        // 光标滚入视口（行高表已同步，几何最新；每帧至多一次）
        if self.scroll_caret {
            self.scroll_caret = false;
            let align_top = std::mem::take(&mut self.scroll_caret_align_top);
            self.scroll_caret_into_view(align_top);
        }
        if self.preview_mode {
            let ed_y = f32::from(self.scroll_handle.offset().y);
            let pv_y = f32::from(self.preview_scroll_handle.offset().y);
            let editor_max = (self.total_height - self.viewport_h.get()).max(1.0);
            let preview_max = (self.preview_total - self.viewport_h.get()).max(1.0);
            if (ed_y - self.last_editor_scroll_y.get()).abs() > 1.5 {
                let target_pv = sync_scroll_offset(ed_y, editor_max, preview_max);
                self.preview_scroll_handle
                    .set_offset(point(px(0.), px(target_pv)));
                self.last_editor_scroll_y.set(ed_y);
                self.last_preview_scroll_y.set(target_pv);
            } else if (pv_y - self.last_preview_scroll_y.get()).abs() > 1.5 {
                let target_ed = sync_scroll_offset(pv_y, preview_max, editor_max);
                self.scroll_handle.set_offset(point(px(0.), px(target_ed)));
                self.last_editor_scroll_y.set(target_ed);
                self.last_preview_scroll_y.set(pv_y);
            }
        }
        if self.outline_epoch != self.doc.edit_epoch() {
            self.outline = self.outline_entries();
            self.outline_epoch = self.doc.edit_epoch();
        }
        {
            // 以上是随文档变化的派生工作，计入帧耗时（F12 浮层与自动测量用）
            let mut perf = self.perf.get();
            perf.render_us = render_t0.elapsed().as_secs_f64() * 1e6;
            self.perf.set(perf);
        }
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let selection_len = self.sel.range().count();
        let file_label = format!(
            "{}{}",
            self.path.as_ref().map_or("未命名".into(), |p| p
                .file_name()
                .map_or("未命名".into(), |n| n.to_string_lossy().into_owned())),
            if self.dirty { " ●" } else { "" },
        );
        let note = self.note.clone();
        let query_text = self.query_input.read(cx).content();
        let regex_invalid = self.search_regex && !nmd_engine::is_valid_regex(&query_text);
        let head = self.sel.head.min(self.doc.len_bytes());
        let in_table = matches!(self.doc.block_kind_at(head), Some(BlockKind::Table { .. }));
        let active_table_align = in_table
            .then(|| commands::table_current_alignment(&self.doc, head))
            .flatten();
        let active_table_summary = in_table
            .then(|| commands::table_cursor_summary(&self.doc, head))
            .flatten();
        let match_count = self.matches.len();
        let match_label = if match_count == 0 {
            crate::locale::tr("无匹配", "No matches").to_string()
        } else {
            format!("{}/{}", self.match_index + 1, match_count)
        };
        let block_label = self
            .doc
            .block_at(self.sel.head.min(self.doc.len_bytes()))
            .map_or_else(|| "—".to_string(), |b| (b + 1).to_string());
        let char_count = self.doc.char_count();
        let read_mins = char_count.div_ceil(400).max(1);
        let status = if self.sel.is_empty() {
            crate::locale::tr(
                "行 {}/{} · 列 {} · 块 {}/{} · {} 字 · 约 {} 分钟",
                "Ln {}/{}, Col {} · Block {}/{} · {} words · ~{} min",
            )
            .replace("{}", &(line + 1).to_string())
            .replacen("{}", &self.doc.line_count().to_string(), 1)
            .replacen("{}", &self.desired_col.to_string(), 1)
            .replacen("{}", &block_label, 1)
            .replacen("{}", &self.doc.block_count().to_string(), 1)
            .replacen("{}", &char_count.to_string(), 1)
            .replacen("{}", &read_mins.to_string(), 1)
        } else {
            crate::locale::tr(
                "行 {}/{} · 已选 {selection_len} 字符 · 块 {}/{} · {} 字 · 约 {} 分钟",
                "Ln {}/{} · {selection_len} selected · Block {}/{} · {} words · ~{} min",
            )
            .replacen("{}", &(line + 1).to_string(), 1)
            .replacen("{}", &self.doc.line_count().to_string(), 1)
            .replacen("{selection_len}", &selection_len.to_string(), 1)
            .replacen("{}", &block_label, 1)
            .replacen("{}", &self.doc.block_count().to_string(), 1)
            .replacen("{}", &char_count.to_string(), 1)
            .replacen("{}", &read_mins.to_string(), 1)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.bg))
            .text_color(rgb(theme.fg))
            .on_drop(cx.listener(Self::handle_external_drop))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::new_doc))
            .on_action(cx.listener(Self::export_html_action))
            .on_action(cx.listener(Self::export_pdf_action))
            .on_action(cx.listener(Self::export_docx_action))
            .on_action(cx.listener(Self::open_folder_action))
            .on_action(cx.listener(Self::close_tab_action))
            .on_action(cx.listener(Self::reopen_closed_tab_action))
            .on_action(cx.listener(Self::zoom_in))
            .on_action(cx.listener(Self::zoom_out))
            .on_action(cx.listener(Self::zoom_reset))
            .on_action(cx.listener(Self::goto_line_action))
            .on_action(cx.listener(Self::next_tab_action))
            .on_action(cx.listener(Self::prev_tab_action))
            .on_action(cx.listener(Self::quick_open_action))
            .on_action(cx.listener(Self::command_palette_action))
            .on_action(cx.listener(Self::ai_custom_open_action))
            .on_action(cx.listener(Self::workspace_search_open_action))
            .on_action(cx.listener(Self::toggle_preview_action))
            .on_action(cx.listener(Self::toggle_source_mode_action))
            .on_action(cx.listener(Self::toggle_sidebar_action))
            .on_action(cx.listener(Self::open_settings_action))
            .on_action(cx.listener(Self::search_open_action))
            .on_action(cx.listener(Self::search_next))
            .on_action(cx.listener(Self::search_prev))
            .on_action(cx.listener(Self::search_close_action))
            .on_action(cx.listener(Self::replace_current_action))
            .on_action(cx.listener(Self::replace_all_action))
            .on_action(cx.listener(Self::toggle_perf))
            // 搜索栏
            .children(self.search_open.then(|| {
                search_bar(
                    &theme,
                    &self.query_input,
                    &self.replace_input,
                    &match_label,
                    self.search_case_sensitive,
                    self.search_whole_word,
                    self.search_regex,
                    regex_invalid,
                    self.search_preserve_case,
                    self.search_scope.is_some(),
                    cx,
                )
            }))
            // 顶部导航栏（极简 Typora 风格带下拉菜单栏）
            .child(
                div()
                    .h(px(38.))
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .px_3()
                    .bg(rgb(theme.surface))
                    .border_b_1()
                    .border_color(rgb(theme.overlay))
                    // 左侧：侧栏切换 + 菜单栏（文件、编辑、格式、查看）
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_row()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(if self.sidebar_open {
                                        rgb(theme.body_bg)
                                    } else {
                                        rgb(theme.surface)
                                    })
                                    .text_color(if self.sidebar_open {
                                        rgb(theme.fg)
                                    } else {
                                        rgb(theme.muted)
                                    })
                                    .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::toggle_sidebar_button),
                                    )
                                    .child("☰ 侧栏"),
                            )
                            .children({
                                let menu_state = MenuBarState {
                                    active_menu: self.active_menu,
                                    active_submenu: self.active_submenu,
                                    recents: &self.recents,
                                    table_grid_hover: self.table_grid_hover,
                                    in_table,
                                };
                                [
                                    MenuCategory::File,
                                    MenuCategory::Edit,
                                    MenuCategory::Format,
                                    MenuCategory::View,
                                ]
                                .into_iter()
                                .map(|cat| render_menu_button(cat, menu_state, &theme, cx))
                                .collect::<Vec<_>>()
                            }),
                    )
                    // 中间：当前文件名与状态提示
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight(600.))
                                    .text_sm()
                                    .text_color(rgb(theme.fg))
                                    .child(file_label),
                            )
                            .children(self.external_modified.then(|| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(rgb(theme.body_bg))
                                    .border_1()
                                    .border_color(rgb(theme.blue))
                                    .text_color(rgb(theme.blue))
                                    .text_xs()
                                    .hover(|s| s.bg(rgb(theme.overlay)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(EditorEvent::ReloadRequested);
                                        }),
                                    )
                                    .child("文件已被外部修改 · 点击重载")
                            }))
                            .children(note.map(|text| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.blue))
                                    .text_xs()
                                    .child(text)
                            })),
                    )
                    // 右侧：命令面板入口（F1）
                    .child(
                        div().flex_1().flex().justify_end().child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(rgb(theme.muted))
                                .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.command_palette_action(&CommandPalette, window, cx);
                                    }),
                                )
                                .child("⌘ 命令 (F1)"),
                        ),
                    ),
            )
            // 菜单或右键菜单展开时的外部点击遮罩（优先级 10，菜单 20，右键菜单 30）
            .children(
                (self.active_menu.is_some() || self.active_context_menu.is_some()).then(|| {
                    let top_offset = if self.active_context_menu.is_some() {
                        px(0.)
                    } else {
                        px(38.)
                    };
                    deferred(
                        div()
                            .absolute()
                            .top(top_offset)
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dismiss_overlays();
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, _, cx| {
                                    this.dismiss_overlays();
                                    cx.notify();
                                }),
                            ),
                    )
                    .with_priority(10)
                }),
            )
            .children(self.active_context_menu.clone().map(|(kind, pos)| {
                deferred(
                    anchored()
                        .anchor(Corner::TopLeft)
                        .position(pos)
                        .snap_to_window_with_margin(px(8.))
                        .child(render_context_menu(
                            &kind,
                            self.active_submenu,
                            self.table_grid_hover,
                            &theme,
                            cx,
                        )),
                )
                .with_priority(30)
            }))
            .children(self.quick_open.then(|| {
                let candidates = self.quick_open_candidates(cx);
                let selected_idx = if candidates.is_empty() {
                    0
                } else {
                    self.quick_open_selected.min(candidates.len() - 1)
                };
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_start()
                        .justify_center()
                        .pt(px(72.))
                        .bg(rgba(theme.modal_backdrop))
                        .occlude()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.quick_open = false;
                                window.focus(&this.focus.clone());
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w(px(480.))
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(theme.surface))
                                .border_1()
                                .border_color(rgb(theme.overlay))
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                    let count = this.quick_open_candidates(cx).len();
                                    if count == 0 {
                                        return;
                                    }
                                    match event.keystroke.key.as_str() {
                                        "down" => {
                                            this.quick_open_selected =
                                                (this.quick_open_selected + 1) % count;
                                            this.popup_scroll_handle
                                                .scroll_to_item(this.quick_open_selected);
                                            cx.notify();
                                        }
                                        "up" => {
                                            this.quick_open_selected =
                                                if this.quick_open_selected == 0 {
                                                    count - 1
                                                } else {
                                                    this.quick_open_selected - 1
                                                };
                                            this.popup_scroll_handle
                                                .scroll_to_item(this.quick_open_selected);
                                            cx.notify();
                                        }
                                        _ => {}
                                    }
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme.muted))
                                        .child("快速切换文件（↑/↓ 选择 · Enter 打开 · Esc 取消）"),
                                )
                                .child(self.quick_open_input.clone())
                                .child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .max_h(px(300.))
                                        .child(
                                            div()
                                                .id("quick-open-list-scroll")
                                                .w_full()
                                                .max_h(px(300.))
                                                .overflow_y_scroll()
                                                .track_scroll(&self.popup_scroll_handle)
                                                .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .children(if candidates.is_empty() {
                                                    vec![
                                                        div()
                                                            .px_2()
                                                            .py_2()
                                                            .text_sm()
                                                            .text_color(rgb(theme.muted))
                                                            .child("没有匹配的工作区或最近文件")
                                                            .into_any_element(),
                                                    ]
                                                } else {
                                                    candidates
                                                        .into_iter()
                                                        .enumerate()
                                                        .map(|(idx, path)| {
                                                            let active = idx == selected_idx;
                                                            let name = path
                                                                .file_name()
                                                                .map(|n| {
                                                                    n.to_string_lossy().into_owned()
                                                                })
                                                                .unwrap_or_else(|| {
                                                                    path.to_string_lossy()
                                                                        .into_owned()
                                                                });
                                                            let full =
                                                                path.to_string_lossy().into_owned();
                                                            div()
                                                                .px_2()
                                                                .py_1p5()
                                                                .rounded_md()
                                                                .cursor_pointer()
                                                                .flex()
                                                                .flex_col()
                                                                .bg(rgb(if active {
                                                                    theme.overlay
                                                                } else {
                                                                    theme.surface
                                                                }))
                                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    cx.listener(
                                                                        move |this, _, window, cx| {
                                                                            this.quick_open = false;
                                                                            window.focus(
                                                                                &this.focus.clone(),
                                                                            );
                                                                            cx.emit(EditorEvent::OpenPath(
                                                                                path.clone(),
                                                                            ));
                                                                            cx.notify();
                                                                        },
                                                                    ),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_sm()
                                                                        .text_color(rgb(theme.fg))
                                                                        .child(name),
                                                                )
                                                                .child(
                                                                    div()
                                                                        .text_xs()
                                                                        .text_color(rgb(theme.muted))
                                                                        .child(full),
                                                                )
                                                                .into_any_element()
                                                        })
                                                        .collect()
                                                }),
                                        )
                                        .child(crate::scrollbar::Scrollbar::vertical(
                                            self.popup_scroll_handle.clone(),
                                            self.popup_scrollbar.clone(),
                                            &theme,
                                        )),
                                ),
                        ),
                )
                .with_priority(55)
            }))
            .children(self.slash_menu.map(|state| {
                let items = self.slash_candidates();
                let anchor = self.slash_anchor_point();
                render_slash_menu(
                    &theme,
                    &items,
                    state.selected,
                    anchor,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.wiki_menu.map(|state| {
                let items = self.wiki_candidates();
                let anchor = self.wiki_anchor_point();
                render_wiki_menu(
                    &theme,
                    &items,
                    state.selected,
                    anchor,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.code_lang_picker.map(|(block_index, anchor)| {
                render_code_lang_picker(&theme, block_index, anchor, cx)
            }))
            .children(
                self.lightbox_image
                    .as_ref()
                    .map(|lb| render_image_lightbox(&theme, lb, cx)),
            )
            .children(self.command_palette.then(|| {
                let cmds = self.command_palette_candidates(cx);
                render_command_palette(
                    &theme,
                    &self.command_palette_input,
                    &cmds,
                    self.command_palette_selected,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.ai_prompt_open.then(|| {
                render_ai_prompt_modal(&theme, &self.ai_prompt_input, !self.sel.is_empty(), cx)
            }))
            .children(self.export_dialog_open.then(|| {
                render_export_dialog(
                    &theme,
                    self.export_dialog_state,
                    &self.html_custom_css_input,
                    cx,
                )
            }))
            .children(
                self.goto_line_open
                    .then(|| render_goto_line_dialog(&theme, &self.goto_line_input, cx)),
            )
            .children(self.render_confirm_dialog(&theme, cx))
            // 中间工作区（侧边栏抽屉 + 编辑预览区）
            .child(self.render_workspace(
                &theme,
                in_table,
                active_table_align,
                active_table_summary,
                cx,
            ))
            // 底部状态栏（极简 24px 高度）
            .child(self.render_status_bar(&theme, &status))
    }
}

/// 侧栏里的小按钮；不可用时变暗且不响应点击。`selector` 供无窗口的界面测试量几何。
pub(super) fn side_button(
    theme: &Theme,
    label: &'static str,
    selector: &'static str,
    primary: bool,
    enabled: bool,
    on_click: impl Fn(&mut BlockPrototype, &mut Window, &mut Context<BlockPrototype>) + 'static,
    cx: &mut Context<BlockPrototype>,
) -> AnyElement {
    div()
        .debug_selector(move || selector.to_string())
        .px_2()
        .py_1()
        .rounded_sm()
        .text_xs()
        .bg(rgb(match (primary, enabled) {
            (true, true) => theme.blue,
            (false, true) => theme.body_bg,
            (_, false) => theme.overlay,
        }))
        .text_color(rgb(if primary && enabled {
            0xffffff
        } else {
            theme.muted
        }))
        .when(enabled, |button| {
            button
                .cursor_pointer()
                .hover(|style| {
                    if primary {
                        style
                    } else {
                        style.text_color(rgb(theme.fg))
                    }
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| on_click(this, window, cx)),
                )
        })
        .child(label)
        .into_any_element()
}

impl BlockPrototype {
    /// 待确认弹窗（未保存关闭 / 删除文件；由 render 从主链拆出）。
    fn render_confirm_dialog(&self, theme: &Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        self.pending_close.as_ref().map(|pending| {
            let (title, message, is_delete) = match pending {
                PendingClose::Tab(idx) => {
                    let name = self
                        .tabs
                        .get(*idx)
                        .and_then(|t| t.path.as_ref())
                        .or_else(|| {
                            (*idx == self.active_tab)
                                .then_some(&self.path)
                                .and_then(|p| p.as_ref())
                        })
                        .and_then(|p| p.file_name())
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "未命名".into());
                    (
                        "未保存更改确认",
                        format!("文档「{name}」有未保存的修改，是否保存后再关闭？"),
                        false,
                    )
                }
                PendingClose::Window => (
                    "未保存更改确认",
                    "当前存在未保存的文档修改，是否在退出前保存？".to_string(),
                    false,
                ),
                PendingClose::DeleteFile(path) => {
                    let name = path
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                    (
                        "删除文件确认",
                        format!("确定要永久删除文件「{name}」吗？此操作无法撤销。"),
                        true,
                    )
                }
            };
            deferred(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgba(theme.modal_backdrop))
                    .occlude()
                    .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| cx.stop_propagation()),
                    )
                    .child(
                        div()
                            .w(px(400.))
                            .p_5()
                            .rounded_lg()
                            .bg(rgb(theme.surface))
                            .border_1()
                            .border_color(rgb(theme.overlay))
                            .shadow_lg()
                            .flex()
                            .flex_col()
                            .gap_4()
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(gpui::FontWeight(600.))
                                    .text_color(rgb(theme.fg))
                                    .child(title),
                            )
                            .child(div().text_sm().text_color(rgb(theme.muted)).child(message))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_end()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_3()
                                            .py_1p5()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_sm()
                                            .bg(rgb(theme.body_bg))
                                            .text_color(rgb(theme.muted))
                                            .hover(|s| s.text_color(rgb(theme.fg)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, _, cx| {
                                                    this.cancel_pending_close(cx);
                                                }),
                                            )
                                            .child("取消"),
                                    )
                                    .when(!is_delete, |row| {
                                        row.child(
                                            div()
                                                .px_3()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .text_sm()
                                                .bg(rgb(theme.body_bg))
                                                .text_color(rgb(theme.fg))
                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.confirm_pending_close_discard(cx);
                                                    }),
                                                )
                                                .child("放弃更改"),
                                        )
                                    })
                                    .child(
                                        div()
                                            .px_3()
                                            .py_1p5()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_sm()
                                            .bg(rgb(theme.blue))
                                            .text_color(rgb(0xffffff))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    if is_delete {
                                                        this.confirm_pending_delete(cx);
                                                    } else {
                                                        this.confirm_pending_close_save(cx);
                                                    }
                                                }),
                                            )
                                            .child(if is_delete {
                                                "删除"
                                            } else {
                                                "保存并关闭"
                                            }),
                                    ),
                            ),
                    ),
            )
            .with_priority(50)
            .into_any_element()
        })
    }

    /// 工作区搜索抽屉的替换栏：替换词输入框与「全部替换」，有待确认的方案时显示
    /// 影响范围与确认按钮，执行后显示结果。
    fn workspace_replace_row(&self, theme: &Theme, cx: &mut Context<Self>) -> AnyElement {
        let ready = self.workspace_replace_terms(cx).is_some();
        let mut rows = vec![
            div()
                .debug_selector(|| "workspace-replace-row".to_string())
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(self.workspace_replace_input.clone())
                .child(side_button(
                    theme,
                    "全部替换",
                    "workspace-replace-all",
                    true,
                    ready,
                    |this, _, cx| this.plan_workspace_replace(cx),
                    cx,
                ))
                .into_any_element(),
        ];
        if let Some(plan) = &self.workspace_replace_plan {
            let count: usize = plan.files.iter().map(|file| file.count).sum();
            rows.push(
                div()
                    .debug_selector(|| "workspace-replace-plan".to_string())
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .text_xs()
                    .text_color(rgb(theme.fg))
                    .child(
                        div()
                            .debug_selector(|| "workspace-replace-plan-text".to_string())
                            .child(format!(
                                "将在 {} 个文件中替换 {} 处",
                                plan.files.len(),
                                count
                            )),
                    )
                    .child(div().flex_1())
                    .child(side_button(
                        theme,
                        "取消",
                        "workspace-replace-cancel",
                        false,
                        true,
                        |this, _, cx| this.cancel_workspace_replace(cx),
                        cx,
                    ))
                    .child(side_button(
                        theme,
                        "确认",
                        "workspace-replace-confirm",
                        true,
                        true,
                        |this, _, cx| this.confirm_workspace_replace(cx),
                        cx,
                    ))
                    .into_any_element(),
            );
        } else if let Some(note) = &self.workspace_replace_note {
            rows.push(
                div()
                    .debug_selector(|| "workspace-replace-note".to_string())
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(note.clone())
                    .into_any_element(),
            );
        }
        div()
            .debug_selector(|| "workspace-replace-bar".to_string())
            .flex()
            .flex_col()
            .gap_1()
            .children(rows)
            .into_any_element()
    }

    /// 中部工作区（侧边栏抽屉 + 编辑/预览双栏）。
    fn render_workspace(
        &self,
        theme: &Theme,
        in_table: bool,
        active_table_align: Option<nmd_engine::commands::TableAlignment>,
        active_table_summary: Option<(usize, usize, usize, usize)>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        div()
            .flex()
            .flex_row()
            .flex_1()
            .min_h_0()
            .children(self.sidebar_open.then(|| {
                let outline_anchor = self.outline_scroll_anchor_offset();
                sidebar_drawer(
                    theme,
                    self.sidebar_tab,
                    self.workspace_dir.as_deref(),
                    &self.workspace_files,
                    &self.workspace_filter_input,
                    &self.expanded_folders,
                    &self.outline,
                    &self.collapsed_outline_headings,
                    outline_anchor,
                    &self.backlinks,
                    &self.tag_index,
                    self.selected_tag.as_deref(),
                    &self.tags_filter_input,
                    &self.workspace_search_input,
                    self.workspace_search_case,
                    self.workspace_search_whole_word,
                    self.workspace_search_regex,
                    &self.workspace_search_hits,
                    self.workspace_search_limited,
                    self.path.as_deref(),
                    self.renaming_path.as_deref(),
                    &self.rename_input,
                    &self.sidebar_scroll_handle,
                    &self.sidebar_scrollbar,
                    WorkspaceReplaceControls {
                        open: self.workspace_replace_open,
                        row: (self.sidebar_tab == SidebarTab::Search
                            && self.workspace_replace_open)
                            .then(|| self.workspace_replace_row(theme, cx)),
                    },
                    &HistoryPanel {
                        path: self.path.clone(),
                        entries: &self.history_entries,
                        preview: self.history_preview.as_ref(),
                        mono_font: &self.settings.mono_font,
                    },
                    cx,
                )
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .min_h_0()
                    .children((self.tabs.len() > 1).then(|| {
                        tabs_bar(
                            theme,
                            &self.tabs,
                            self.active_tab,
                            &self.tabs_scroll_handle,
                            &self.tabs_scrollbar,
                            cx,
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .child(
                                        div()
                                            .size_full()
                                            .id("editor-scroll")
                                            .overflow_y_scroll()
                                            .track_scroll(&self.scroll_handle)
                                            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                                            .key_context("BlockEditor")
                                            .track_focus(&self.focus)
                                            .cursor(
                                                if self.hovered_copy_block.is_some()
                                                    || self.hovered_link.is_some()
                                                {
                                                    CursorStyle::PointingHand
                                                } else {
                                                    CursorStyle::IBeam
                                                },
                                            )
                                            .on_action(cx.listener(Self::backspace))
                                            .on_action(cx.listener(Self::delete_forward))
                                            .on_action(cx.listener(Self::enter))
                                            .on_action(cx.listener(Self::left))
                                            .on_action(cx.listener(Self::right))
                                            .on_action(cx.listener(Self::up))
                                            .on_action(cx.listener(Self::down))
                                            .on_action(cx.listener(Self::home))
                                            .on_action(cx.listener(Self::end))
                                            .on_action(cx.listener(Self::page_up))
                                            .on_action(cx.listener(Self::page_down))
                                            .on_action(cx.listener(Self::word_left))
                                            .on_action(cx.listener(Self::word_right))
                                            .on_action(cx.listener(Self::select_left))
                                            .on_action(cx.listener(Self::select_right))
                                            .on_action(cx.listener(Self::select_up))
                                            .on_action(cx.listener(Self::select_down))
                                            .on_action(cx.listener(Self::select_home))
                                            .on_action(cx.listener(Self::select_end))
                                            .on_action(cx.listener(Self::select_page_up))
                                            .on_action(cx.listener(Self::select_page_down))
                                            .on_action(cx.listener(Self::select_word_left))
                                            .on_action(cx.listener(Self::select_word_right))
                                            .on_action(cx.listener(Self::select_all))
                                            .on_action(cx.listener(Self::copy))
                                            .on_action(cx.listener(Self::cut))
                                            .on_action(cx.listener(Self::paste))
                                            .on_action(cx.listener(Self::undo))
                                            .on_action(cx.listener(Self::redo))
                                            .on_action(cx.listener(Self::save))
                                            .on_action(cx.listener(Self::open))
                                            .on_action(cx.listener(Self::new_doc))
                                            .on_action(cx.listener(Self::export_html_action))
                                            .on_action(cx.listener(Self::export_pdf_action))
                                            .on_action(cx.listener(Self::export_docx_action))
                                            .on_action(cx.listener(Self::open_folder_action))
                                            .on_action(cx.listener(Self::close_tab_action))
                                            .on_action(cx.listener(Self::toggle_preview_action))
                                            .on_action(cx.listener(Self::toggle_source_mode_action))
                                            .on_action(cx.listener(Self::toggle_sidebar_action))
                                            .on_action(cx.listener(Self::search_open_action))
                                            .on_action(cx.listener(Self::search_next))
                                            .on_action(cx.listener(Self::search_prev))
                                            .on_action(cx.listener(Self::search_close_action))
                                            .on_action(cx.listener(Self::replace_current_action))
                                            .on_action(cx.listener(Self::replace_all_action))
                                            .on_action(cx.listener(Self::toggle_perf))
                                            .on_action(cx.listener(Self::heading_1))
                                            .on_action(cx.listener(Self::heading_2))
                                            .on_action(cx.listener(Self::heading_3))
                                            .on_action(cx.listener(Self::heading_4))
                                            .on_action(cx.listener(Self::heading_5))
                                            .on_action(cx.listener(Self::heading_6))
                                            .on_action(cx.listener(Self::body_text))
                                            .on_action(cx.listener(Self::indent_action))
                                            .on_action(cx.listener(Self::outdent_action))
                                            .on_action(cx.listener(Self::toggle_bold))
                                            .on_action(cx.listener(Self::toggle_italic))
                                            .on_action(cx.listener(Self::toggle_inline_code))
                                            .on_action(cx.listener(Self::toggle_strikethrough))
                                            .on_action(cx.listener(Self::toggle_highlight))
                                            .on_action(cx.listener(Self::insert_link_action))
                                            .on_action(cx.listener(Self::insert_code_block_action))
                                            .on_action(cx.listener(Self::toggle_inline_math))
                                            .on_action(cx.listener(Self::insert_math_block_action))
                                            .on_action(cx.listener(Self::insert_image_action))
                                            .on_action(cx.listener(Self::toggle_bullet_list))
                                            .on_action(cx.listener(Self::toggle_ordered_list))
                                            .on_action(cx.listener(Self::toggle_task_list))
                                            .on_action(cx.listener(Self::toggle_quote))
                                            .on_action(cx.listener(Self::move_line_up_action))
                                            .on_action(cx.listener(Self::move_line_down_action))
                                            .on_action(cx.listener(Self::duplicate_line_action))
                                            .on_action(cx.listener(Self::ai_continue_action))
                                            .on_action(cx.listener(Self::ai_polish_action))
                                            .on_key_down(cx.listener(Self::on_key_down))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(Self::on_mouse_down),
                                            )
                                            .on_mouse_down(
                                                MouseButton::Right,
                                                cx.listener(Self::on_editor_right_click),
                                            )
                                            .on_mouse_move(cx.listener(Self::on_mouse_move))
                                            .on_mouse_up(
                                                MouseButton::Left,
                                                cx.listener(Self::on_mouse_up),
                                            )
                                            .on_mouse_up_out(
                                                MouseButton::Left,
                                                cx.listener(Self::on_mouse_up),
                                            )
                                            .bg(rgb(theme.bg))
                                            .child(
                                                div().w_full().flex().justify_center().child(
                                                    div()
                                                        .w_full()
                                                        .max_w(if self.preview_mode {
                                                            px(self
                                                                .settings
                                                                .editor_max_width
                                                                .min(820.0))
                                                        } else {
                                                            px(self.settings.editor_max_width)
                                                        })
                                                        .px_8()
                                                        .py_6()
                                                        .text_size(px(self.settings.base_font_size))
                                                        .child(BlocksElement { view: cx.entity() }),
                                                ),
                                            ),
                                    )
                                    .child(crate::scrollbar::Scrollbar::vertical(
                                        self.scroll_handle.clone(),
                                        self.editor_scrollbar.clone(),
                                        theme,
                                    ))
                                    .children(in_table.then(|| {
                                        panels::table_floating_toolbar(
                                            theme,
                                            active_table_align,
                                            active_table_summary,
                                            self.table_toolbar_collapsed,
                                            self.table_toolbar_more,
                                            self.active_table_anchor.get(),
                                            cx,
                                        )
                                    }))
                                    .children(self.hovered_link_preview.as_ref().map(|preview| {
                                        div()
                                            .absolute()
                                            .bottom_2()
                                            .right_4()
                                            .max_w(px(420.))
                                            .px_2p5()
                                            .py_1()
                                            .rounded_md()
                                            .bg(rgb(theme.surface))
                                            .border_1()
                                            .border_color(rgb(theme.overlay))
                                            .shadow_md()
                                            .text_xs()
                                            .text_color(rgb(theme.fg))
                                            .truncate()
                                            .child(preview.clone())
                                    })),
                            )
                            .children(self.preview_mode.then(|| {
                                div()
                                    .relative()
                                    .flex_1()
                                    .min_h_0()
                                    .min_w_0()
                                    .bg(rgb(theme.surface))
                                    .border_l_1()
                                    .border_color(rgb(theme.overlay))
                                    .child(
                                        div()
                                            .id("preview-scroll")
                                            .track_scroll(&self.preview_scroll_handle)
                                            .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                                            .size_full()
                                            .overflow_y_scroll()
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(Self::jump_from_preview),
                                            )
                                            .on_mouse_move(cx.listener(Self::on_mouse_move))
                                            .cursor(if self.hovered_copy_block.is_some() {
                                                CursorStyle::PointingHand
                                            } else {
                                                CursorStyle::Arrow
                                            })
                                            .child(
                                                div().w_full().flex().justify_center().child(
                                                    div()
                                                        .w_full()
                                                        .max_w(px(self
                                                            .settings
                                                            .editor_max_width
                                                            .min(820.0)))
                                                        .px_8()
                                                        .py_6()
                                                        .text_size(px(self.settings.base_font_size))
                                                        .child(PreviewPane { view: cx.entity() }),
                                                ),
                                            ),
                                    )
                                    .child(crate::scrollbar::Scrollbar::vertical(
                                        self.preview_scroll_handle.clone(),
                                        self.preview_scrollbar.clone(),
                                        theme,
                                    ))
                            })),
                    ),
            )
            .into_any_element()
    }

    /// 底部状态栏（极简 24px 高度）。
    fn render_status_bar(&self, theme: &Theme, status: &str) -> AnyElement {
        div()
            .h(px(24.))
            .w_full()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .px_3()
            .bg(rgb(theme.surface))
            .border_t_1()
            .border_color(rgb(theme.overlay))
            .text_xs()
            .text_color(rgb(theme.muted))
            .child(div().child(status.to_string()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .children(self.hovered_link.as_ref().map(|link| {
                        let display = link.strip_prefix("wiki:").map_or_else(
                            || format!("Ctrl+点击打开：{link}"),
                            |t| format!("Ctrl+点击打开：[[{t}]]"),
                        );
                        div()
                            .max_w(px(360.))
                            .truncate()
                            .text_color(rgb(theme.blue))
                            .child(display)
                    }))
                    .children(
                        self.hovered_link
                            .is_none()
                            .then_some(self.hovered_math.as_ref())
                            .flatten()
                            .map(|latex| {
                                div()
                                    .max_w(px(320.))
                                    .truncate()
                                    .text_color(rgb(theme.blue))
                                    .child(format!("∑ 点击编辑公式：{latex}"))
                            }),
                    )
                    .child(div().child(ime_backend()))
                    .child(div().child("UTF-8")),
            )
            .into_any_element()
    }
}

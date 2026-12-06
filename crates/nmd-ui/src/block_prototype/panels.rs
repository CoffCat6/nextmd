//! 查找替换栏、标签栏、侧边栏抽屉（文件夹目录与文档大纲）。

use super::*;

/// 查找替换栏：查询/替换输入框 + 区分大小写 + 匹配计数 + 导航/替换按钮。
#[allow(clippy::too_many_arguments)]
pub(super) fn search_bar(
    theme: &Theme,
    query_input: &Entity<TextInput>,
    replace_input: &Entity<TextInput>,
    match_label: &str,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    regex_invalid: bool,
    preserve_case: bool,
    scope_active: bool,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    fn small_button(
        theme: &Theme,
        label: &str,
        handler: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(rgb(theme.body_bg))
            .text_color(rgb(theme.muted))
            .text_sm()
            .hover(|style| style.text_color(rgb(theme.fg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    handler(this, event, window, cx);
                }),
            )
            .child(label.to_string())
            .into_any_element()
    }

    fn toggle_badge(
        theme: &Theme,
        label: &str,
        active: bool,
        handler: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        let mut d = div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .border_1()
            .border_color(if active {
                rgb(theme.blue)
            } else {
                rgb(theme.overlay)
            })
            .bg(if active {
                rgba(theme.selection)
            } else {
                rgb(theme.body_bg)
            })
            .text_color(if active {
                rgb(theme.blue)
            } else {
                rgb(theme.muted)
            })
            .hover(|style| style.text_color(rgb(theme.fg)));
        if active {
            d = d.font_weight(gpui::FontWeight(600.));
        }
        d.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                handler(this, event, window, cx);
            }),
        )
        .child(label.to_string())
        .into_any_element()
    }

    div()
        .flex()
        .flex_row()
        .gap_2()
        .items_center()
        .px_3()
        .py_1p5()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .on_action(cx.listener(|this, _: &TabNext, window, cx| {
            if this.query_input.focus_handle(cx).is_focused(window) {
                this.replace_input.read(cx).focus(window);
            } else {
                this.query_input.read(cx).focus(window);
            }
        }))
        // 查询框内 ↑/↓ 循环查询历史（替换框或编辑器内不拦截）
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            let query_focused = this.query_input.focus_handle(cx).is_focused(window);
            if !query_focused {
                return;
            }
            match event.keystroke.key.as_str() {
                "up" if this.search_open && !this.search_history.is_empty() => {
                    this.search_history_navigate(true, cx);
                    cx.stop_propagation();
                }
                "down" if this.search_open && !this.search_history.is_empty() => {
                    this.search_history_navigate(false, cx);
                    cx.stop_propagation();
                }
                _ => {}
            }
        }))
        .child(query_input.clone())
        .child(toggle_badge(
            theme,
            "Aa",
            case_sensitive,
            BlockPrototype::toggle_search_case,
            cx,
        ))
        .child(toggle_badge(
            theme,
            "W",
            whole_word,
            BlockPrototype::toggle_search_whole_word,
            cx,
        ))
        .child(toggle_badge(
            theme,
            ".*",
            use_regex,
            BlockPrototype::toggle_search_regex,
            cx,
        ))
        .child(toggle_badge(
            theme,
            "⧉ 选区内",
            scope_active,
            BlockPrototype::toggle_search_scope,
            cx,
        ))
        .child(
            div()
                .px_2()
                .text_sm()
                .text_color(rgb(if regex_invalid {
                    theme.red
                } else {
                    theme.muted
                }))
                .min_w(px(64.))
                .child(if regex_invalid {
                    "正则无效".to_string()
                } else {
                    match_label.to_string()
                }),
        )
        .child(small_button(
            theme,
            "↑",
            |this, _, window, cx| this.search_prev(&SearchPrev, window, cx),
            cx,
        ))
        .child(small_button(
            theme,
            "↓",
            |this, _, window, cx| this.search_next(&SearchNext, window, cx),
            cx,
        ))
        .child(replace_input.clone())
        .child(toggle_badge(
            theme,
            "保大小写",
            preserve_case,
            BlockPrototype::toggle_search_preserve_case,
            cx,
        ))
        .child(small_button(
            theme,
            "替换",
            |this, _, window, cx| this.replace_current_action(&ReplaceCurrent, window, cx),
            cx,
        ))
        .child(small_button(
            theme,
            "全部替换",
            |this, _, window, cx| this.replace_all_action(&ReplaceAll, window, cx),
            cx,
        ))
        .child(small_button(
            theme,
            "×",
            |this, _, window, cx| this.search_close_action(&SearchClose, window, cx),
            cx,
        ))
        .into_any_element()
}

/// 递归扫描目录下的 Markdown 文件。
pub fn scan_markdown_files(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if let Some(name) = path.file_name().and_then(|n| n.to_str())
            && (name.starts_with('.') || name == "target" || name == "node_modules")
        {
            continue;
        }
        if path.is_dir() {
            scan_markdown_files(&path, files);
        } else if path
            .extension()
            .is_some_and(|ext| ext == "md" || ext == "markdown")
        {
            files.push(path);
        }
    }
}

/// 多标签页栏：标签切换与关闭。
pub(super) fn tabs_bar(
    theme: &Theme,
    tabs: &[TabSnapshot],
    active_tab: usize,
    scroll_handle: &gpui::ScrollHandle,
    scrollbar: &crate::scrollbar::ScrollbarState,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let tab_elements: Vec<gpui::AnyElement> = tabs
        .iter()
        .enumerate()
        .map(|(idx, tab)| {
            let is_active = idx == active_tab;
            let name = tab
                .path
                .as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| "未命名".to_string());
            let mut tab_div = div()
                .flex_shrink_0()
                .flex()
                .items_center()
                .gap_1p5()
                .px_3()
                .h_full()
                .text_xs()
                .bg(if is_active {
                    rgb(theme.bg)
                } else {
                    rgb(theme.surface)
                })
                .text_color(if is_active {
                    rgb(theme.fg)
                } else {
                    rgb(theme.muted)
                })
                .border_r_1()
                .border_color(rgb(theme.overlay))
                .cursor_pointer();
            if is_active {
                tab_div = tab_div
                    .border_t_2()
                    .border_color(rgb(theme.blue))
                    .font_weight(gpui::FontWeight(600.));
            }
            tab_div
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.switch_tab(idx, cx);
                        this.tab_drag = Some(TabDrag {
                            index: idx,
                            origin_x: f32::from(event.position.x),
                        });
                    }),
                )
                .on_mouse_down(
                    MouseButton::Right,
                    cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                        this.active_menu = None;
                        this.active_submenu = None;
                        this.active_context_menu =
                            Some((ContextMenuKind::Tab { index: idx }, event.position));
                        cx.notify();
                    }),
                )
                .child(name)
                .children(tab.dirty.then(|| {
                    div()
                        .w(px(5.))
                        .h(px(5.))
                        .rounded_full()
                        .bg(rgba(theme.accent_bar))
                }))
                .child(
                    div()
                        .pl_1()
                        .hover(|s| s.text_color(rgb(theme.fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.close_tab(idx, cx);
                            }),
                        )
                        .child("×"),
                )
                .into_any_element()
        })
        .collect();

    div()
        .h(px(28.))
        .w_full()
        .flex()
        .flex_row()
        .items_center()
        .bg(rgb(theme.surface))
        .border_b_1()
        .border_color(rgb(theme.overlay))
        // 松开鼠标即结束拖拽（标签栏不在编辑器元素内，需单独处理）
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.tab_drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| {
                if this.tab_drag.take().is_some() {
                    cx.notify();
                }
            }),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_w_0()
                .h_full()
                .child(
                    div()
                        .id("tabs-strip")
                        .size_full()
                        .overflow_x_scroll()
                        .track_scroll(scroll_handle)
                        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                        // 拖拽重排：按下起点记在 `on_mouse_down`（见标签项），
                        // 这里按位移逐格交换相邻标签；松开即结束（见根节点 on_mouse_up）。
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            let Some(drag) = this.tab_drag else {
                                return;
                            };
                            if !event.dragging() {
                                return;
                            }
                            // 阈值 48px：小于半个标签宽度，避免点选时误触发
                            const STEP: f32 = 48.0;
                            let dx = f32::from(event.position.x) - drag.origin_x;
                            if dx.abs() < STEP {
                                return;
                            }
                            let dir: isize = if dx > 0.0 { 1 } else { -1 };
                            let target = drag.index as isize + dir;
                            if target < 0 || target as usize >= this.tabs.len() {
                                this.tab_drag = None;
                                return;
                            }
                            let target = target as usize;
                            this.swap_tabs(drag.index, target, cx);
                            // 交换后基准点随标签一起移动，避免连续触发
                            this.tab_drag = Some(TabDrag {
                                index: target,
                                origin_x: f32::from(event.position.x),
                            });
                        }))
                        .flex()
                        .flex_row()
                        .items_center()
                        .children(tab_elements),
                )
                .child(crate::scrollbar::Scrollbar::horizontal(
                    scroll_handle.clone(),
                    scrollbar.clone(),
                    theme,
                )),
        )
        .child(
            div()
                .px_2p5()
                .h_full()
                .flex()
                .items_center()
                .text_xs()
                .text_color(rgb(theme.muted))
                .border_l_1()
                .border_color(rgb(theme.overlay))
                .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| {
                        this.new_tab_with(None, "", cx);
                    }),
                )
                .child("+"),
        )
        .into_any_element()
}

/// 光标位于表格内时悬浮在编辑区右上角的快捷操作条：
/// - 主栏保留高频操作与纯几何矢量图标（行列快捷增、三向对齐、整理、更多展开与收起）
/// - 可折叠为紧凑胶囊徽标，并可展开「更多」分组面板覆盖全量表操作
pub(super) fn table_floating_toolbar(
    theme: &Theme,
    active_align: Option<commands::TableAlignment>,
    cursor_summary: Option<(usize, usize, usize, usize)>,
    collapsed: bool,
    more_open: bool,
    anchor: Option<(f32, f32, f32, f32)>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    fn icon_table_grid(color: gpui::Rgba) -> gpui::AnyElement {
        div()
            .w(px(12.))
            .h(px(10.))
            .rounded(px(2.))
            .border_1()
            .border_color(color)
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(
                div()
                    .w_full()
                    .h(px(4.))
                    .border_b_1()
                    .border_color(color)
                    .flex()
                    .flex_row()
                    .child(div().w(px(5.)).h_full().border_r_1().border_color(color)),
            )
            .child(
                div()
                    .w_full()
                    .flex_1()
                    .flex()
                    .flex_row()
                    .child(div().w(px(5.)).h_full().border_r_1().border_color(color)),
            )
            .into_any_element()
    }

    fn icon_row_accent(border: gpui::Rgba, accent: gpui::Rgba, top: bool) -> gpui::AnyElement {
        let row_a = div().w_full().h(px(3.5)).bg(accent);
        let row_b = div().w_full().flex_1();
        let mut box_el = div()
            .w(px(12.))
            .h(px(10.))
            .rounded(px(2.))
            .border_1()
            .border_color(border)
            .flex()
            .flex_col()
            .overflow_hidden();
        if top {
            box_el = box_el
                .child(row_a.border_b_1().border_color(border))
                .child(row_b);
        } else {
            box_el = box_el
                .child(row_b.border_b_1().border_color(border))
                .child(row_a);
        }
        box_el.into_any_element()
    }

    fn icon_col_accent(border: gpui::Rgba, accent: gpui::Rgba, left: bool) -> gpui::AnyElement {
        let col_a = div().w(px(4.5)).h_full().bg(accent);
        let col_b = div().flex_1().h_full();
        let mut box_el = div()
            .w(px(12.))
            .h(px(10.))
            .rounded(px(2.))
            .border_1()
            .border_color(border)
            .flex()
            .flex_row()
            .overflow_hidden();
        if left {
            box_el = box_el
                .child(col_a.border_r_1().border_color(border))
                .child(col_b);
        } else {
            box_el = box_el
                .child(col_b.border_r_1().border_color(border))
                .child(col_a);
        }
        box_el.into_any_element()
    }

    fn icon_align(align: commands::TableAlignment, color: gpui::Rgba) -> gpui::AnyElement {
        let mut col = div()
            .w(px(12.))
            .h(px(10.))
            .flex()
            .flex_col()
            .justify_between();
        col = match align {
            commands::TableAlignment::Center => col.items_center(),
            commands::TableAlignment::Right => col.items_end(),
            _ => col.items_start(),
        };
        col.child(div().w(px(11.)).h(px(1.5)).rounded_full().bg(color))
            .child(div().w(px(7.)).h(px(1.5)).rounded_full().bg(color))
            .child(div().w(px(9.)).h(px(1.5)).rounded_full().bg(color))
            .into_any_element()
    }

    fn icon_more_dots(color: gpui::Rgba) -> gpui::AnyElement {
        let dot = || div().w(px(2.5)).h(px(2.5)).rounded_full().bg(color);
        div()
            .h(px(10.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .child(dot())
            .child(dot())
            .child(dot())
            .into_any_element()
    }

    fn icon_copy(color: gpui::Rgba, bg: gpui::Rgba) -> gpui::AnyElement {
        div()
            .w(px(11.))
            .h(px(11.))
            .relative()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(px(7.5))
                    .h(px(8.5))
                    .rounded(px(1.5))
                    .border_1()
                    .border_color(color),
            )
            .child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .w(px(7.5))
                    .h(px(8.5))
                    .rounded(px(1.5))
                    .bg(bg)
                    .border_1()
                    .border_color(color),
            )
            .into_any_element()
    }

    fn pill_btn(
        theme: &Theme,
        icon: Option<gpui::AnyElement>,
        label: &str,
        active: bool,
        danger: bool,
        handler: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        let text_col = if active {
            rgb(theme.blue)
        } else {
            rgb(theme.muted)
        };
        let mut el = div()
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .text_color(text_col)
            .flex()
            .flex_row()
            .items_center()
            .gap_1();
        if active {
            el = el.bg(rgba(theme.selection));
        }
        if let Some(ic) = icon {
            el = el.child(ic);
        }
        if !label.is_empty() {
            el = el.child(label.to_string());
        }
        el.hover(move |s| {
            s.text_color(if danger {
                rgb(theme.red)
            } else if active {
                rgb(theme.blue)
            } else {
                rgb(theme.fg)
            })
            .bg(rgb(theme.body_bg))
        })
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, e, window, cx| {
                cx.stop_propagation();
                handler(this, e, window, cx);
            }),
        )
        .into_any_element()
    }

    fn drawer_item(
        theme: &Theme,
        icon: Option<gpui::AnyElement>,
        glyph: &str,
        label: &str,
        danger: bool,
        handler: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        let mut el = div()
            .flex_1()
            .px_2()
            .py_1()
            .rounded_md()
            .cursor_pointer()
            .text_xs()
            .text_color(rgb(theme.fg))
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5();
        if let Some(ic) = icon {
            el = el.child(ic);
        } else if !glyph.is_empty() {
            el = el.child(
                div()
                    .w(px(14.))
                    .text_center()
                    .text_xs()
                    .text_color(if danger {
                        rgb(theme.red)
                    } else {
                        rgb(theme.blue)
                    })
                    .child(glyph.to_string()),
            );
        }
        el.child(label.to_string())
            .hover(move |s| {
                s.bg(rgb(theme.body_bg)).text_color(if danger {
                    rgb(theme.red)
                } else {
                    rgb(theme.fg)
                })
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, window, cx| {
                    cx.stop_propagation();
                    handler(this, e, window, cx);
                }),
            )
            .into_any_element()
    }

    let (anchor_top, anchor_right) =
        anchor.map_or((8.0f32, 16.0f32), |(rel_top, right_pad, vp_w, vp_h)| {
            let raw_top = if rel_top >= 46.0 { rel_top - 40.0 } else { 8.0 };
            let max_top = if more_open && !collapsed {
                (vp_h - 240.0).max(8.0)
            } else {
                (vp_h - 48.0).max(8.0)
            };
            let max_right = if collapsed {
                (vp_w - 140.0).max(16.0)
            } else {
                (vp_w - 280.0).max(16.0)
            };
            (
                raw_top.clamp(8.0, max_top),
                right_pad.clamp(16.0, max_right),
            )
        });

    let pos_label = cursor_summary
        .map(|(r, c, tr, tc)| format!("{r}/{tr} · {c}/{tc}"))
        .unwrap_or_else(|| "表格".to_string());

    if collapsed {
        return div()
            .absolute()
            .top(px(anchor_top))
            .right(px(anchor_right))
            .px_2p5()
            .py_1()
            .rounded_full()
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.overlay))
            .shadow_md()
            .cursor_pointer()
            .flex()
            .flex_row()
            .items_center()
            .gap_1p5()
            .text_xs()
            .text_color(rgb(theme.muted))
            .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    cx.stop_propagation();
                    this.table_toolbar_collapsed = false;
                    window.focus(&this.focus.clone());
                    cx.notify();
                }),
            )
            .child(icon_table_grid(rgb(theme.blue)))
            .child(pos_label)
            .child(div().text_color(rgb(theme.blue)).child("+"))
            .into_any_element();
    }

    let sep = || div().w(px(1.)).h(px(14.)).bg(rgb(theme.overlay));
    let left_col = if active_align == Some(commands::TableAlignment::Left) {
        rgb(theme.blue)
    } else {
        rgb(theme.muted)
    };
    let center_col = if active_align == Some(commands::TableAlignment::Center) {
        rgb(theme.blue)
    } else {
        rgb(theme.muted)
    };
    let right_col = if active_align == Some(commands::TableAlignment::Right) {
        rgb(theme.blue)
    } else {
        rgb(theme.muted)
    };
    let more_col = if more_open {
        rgb(theme.blue)
    } else {
        rgb(theme.muted)
    };

    let main_bar = div()
        .px_2()
        .py_1()
        .rounded_lg()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_md()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(
            div()
                .px_1p5()
                .py_0p5()
                .rounded_md()
                .bg(rgb(theme.body_bg))
                .flex()
                .flex_row()
                .items_center()
                .gap_1p5()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child(icon_table_grid(rgb(theme.blue)))
                .child(pos_label),
        )
        .child(sep())
        .child(pill_btn(
            theme,
            Some(icon_row_accent(rgb(theme.muted), rgb(theme.blue), false)),
            "+行",
            false,
            false,
            |this, _, window, cx| {
                this.apply_table_command(commands::table_insert_row_below, window, cx);
            },
            cx,
        ))
        .child(pill_btn(
            theme,
            Some(icon_col_accent(rgb(theme.muted), rgb(theme.blue), false)),
            "+列",
            false,
            false,
            |this, _, window, cx| {
                this.apply_table_command(commands::table_insert_col_right, window, cx);
            },
            cx,
        ))
        .child(sep())
        .child(pill_btn(
            theme,
            Some(icon_align(commands::TableAlignment::Left, left_col)),
            "",
            active_align == Some(commands::TableAlignment::Left),
            false,
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Left, window, cx);
            },
            cx,
        ))
        .child(pill_btn(
            theme,
            Some(icon_align(commands::TableAlignment::Center, center_col)),
            "",
            active_align == Some(commands::TableAlignment::Center),
            false,
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Center, window, cx);
            },
            cx,
        ))
        .child(pill_btn(
            theme,
            Some(icon_align(commands::TableAlignment::Right, right_col)),
            "",
            active_align == Some(commands::TableAlignment::Right),
            false,
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Right, window, cx);
            },
            cx,
        ))
        .child(sep())
        .child(pill_btn(
            theme,
            None,
            "≡ 整理",
            false,
            false,
            |this, _, window, cx| {
                this.apply_table_command(commands::table_format, window, cx);
            },
            cx,
        ))
        .child(pill_btn(
            theme,
            Some(icon_more_dots(more_col)),
            "更多",
            more_open,
            false,
            |this, _, window, cx| {
                this.table_toolbar_more = !this.table_toolbar_more;
                window.focus(&this.focus.clone());
                cx.notify();
            },
            cx,
        ))
        .child(pill_btn(
            theme,
            None,
            "−",
            false,
            false,
            |this, _, window, cx| {
                this.table_toolbar_more = false;
                this.table_toolbar_collapsed = true;
                window.focus(&this.focus.clone());
                cx.notify();
            },
            cx,
        ));

    let drawer = more_open.then(|| {
        let section_title = |title: &str| {
            div()
                .px_1()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child(title.to_string())
        };
        let row_pair = |left: gpui::AnyElement, right: gpui::AnyElement| {
            div()
                .w_full()
                .flex()
                .flex_row()
                .gap_1()
                .child(left)
                .child(right)
        };

        div()
            .w(px(284.))
            .p_2()
            .rounded_lg()
            .bg(rgb(theme.surface))
            .border_1()
            .border_color(rgb(theme.overlay))
            .shadow_lg()
            .flex()
            .flex_col()
            .gap_1p5()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(section_title("行操作"))
            .child(row_pair(
                drawer_item(
                    theme,
                    Some(icon_row_accent(rgb(theme.muted), rgb(theme.blue), true)),
                    "",
                    "上方插入行",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_insert_row_above, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    Some(icon_row_accent(rgb(theme.muted), rgb(theme.blue), false)),
                    "",
                    "下方插入行",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_insert_row_below, window, cx);
                    },
                    cx,
                ),
            ))
            .child(row_pair(
                drawer_item(
                    theme,
                    None,
                    "↑",
                    "上移当前行",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_move_row_up, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    None,
                    "↓",
                    "下移当前行",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_move_row_down, window, cx);
                    },
                    cx,
                ),
            ))
            .child(row_pair(
                drawer_item(
                    theme,
                    Some(icon_copy(rgb(theme.blue), rgb(theme.surface))),
                    "",
                    "复制当前行",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_duplicate_row, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    None,
                    "−",
                    "删除当前行",
                    true,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_delete_current_row, window, cx);
                    },
                    cx,
                ),
            ))
            .child(div().w_full().h(px(1.)).bg(rgb(theme.overlay)))
            .child(section_title("列操作"))
            .child(row_pair(
                drawer_item(
                    theme,
                    Some(icon_col_accent(rgb(theme.muted), rgb(theme.blue), true)),
                    "",
                    "左侧插入列",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_insert_col_left, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    Some(icon_col_accent(rgb(theme.muted), rgb(theme.blue), false)),
                    "",
                    "右侧插入列",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_insert_col_right, window, cx);
                    },
                    cx,
                ),
            ))
            .child(row_pair(
                drawer_item(
                    theme,
                    None,
                    "←",
                    "左移当前列",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_move_col_left, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    None,
                    "→",
                    "右移当前列",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_move_col_right, window, cx);
                    },
                    cx,
                ),
            ))
            .child(row_pair(
                drawer_item(
                    theme,
                    None,
                    "≡",
                    "重置列对齐",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_alignment(commands::TableAlignment::None, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    None,
                    "−",
                    "删除当前列",
                    true,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_delete_current_col, window, cx);
                    },
                    cx,
                ),
            ))
            .child(div().w_full().h(px(1.)).bg(rgb(theme.overlay)))
            .child(section_title("单元格与整表"))
            .child(row_pair(
                drawer_item(
                    theme,
                    None,
                    "×",
                    "清空单元格",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_clear_cell, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    Some(icon_copy(rgb(theme.blue), rgb(theme.surface))),
                    "",
                    "复制整张表",
                    false,
                    |this, _, window, cx| {
                        this.copy_current_table(window, cx);
                    },
                    cx,
                ),
            ))
            .child(row_pair(
                drawer_item(
                    theme,
                    None,
                    "≡",
                    "对齐整理源码",
                    false,
                    |this, _, window, cx| {
                        this.apply_table_command(commands::table_format, window, cx);
                    },
                    cx,
                ),
                drawer_item(
                    theme,
                    None,
                    "×",
                    "删除整张表格",
                    true,
                    |this, _, window, cx| {
                        this.table_toolbar_more = false;
                        this.apply_table_command(commands::table_delete_table, window, cx);
                    },
                    cx,
                ),
            ))
    });

    div()
        .absolute()
        .top(px(anchor_top))
        .right(px(anchor_right))
        .flex()
        .flex_col()
        .items_end()
        .gap_1p5()
        .child(main_bar)
        .children(drawer)
        .into_any_element()
}

/// 工作区搜索抽屉的替换栏：是否展开，以及展开时显示的内容（替换词输入框、
/// 按钮与确认提示，由 `view.rs` 组装后交给抽屉摆放）。
pub(super) struct WorkspaceReplaceControls {
    pub open: bool,
    pub row: Option<gpui::AnyElement>,
}

/// 侧边栏抽屉：文件夹目录 / 全局搜索 / 文档大纲 · 反向链接 / 标签面板。
#[allow(clippy::too_many_arguments)]
pub(super) fn sidebar_drawer(
    theme: &Theme,
    tab: SidebarTab,
    dir: Option<&Path>,
    files: &[PathBuf],
    filter_input: &Entity<TextInput>,
    expanded: &HashSet<PathBuf>,
    outline: &[(u8, String, usize)],
    collapsed_outline: &HashSet<usize>,
    cursor_offset: usize,
    backlinks: &[BacklinkHit],
    tags: &[(String, Vec<(PathBuf, usize)>)],
    selected_tag: Option<&str>,
    tag_filter_input: &Entity<TextInput>,
    workspace_search_input: &Entity<TextInput>,
    workspace_search_case: bool,
    workspace_search_whole_word: bool,
    workspace_search_regex: bool,
    workspace_search_hits: &[WorkspaceSearchHit],
    workspace_search_limited: bool,
    current_path: Option<&Path>,
    renaming_path: Option<&Path>,
    rename_input: &Entity<TextInput>,
    scroll_handle: &gpui::ScrollHandle,
    scrollbar: &crate::scrollbar::ScrollbarState,
    replace: WorkspaceReplaceControls,
    history: &HistoryPanel,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    /// 侧边栏选项卡按钮（选中态高亮）。
    fn tab_button(
        theme: &Theme,
        label: &'static str,
        active: bool,
        on_click: impl Fn(&mut BlockPrototype, &mut Window, &mut Context<BlockPrototype>) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        div()
            .flex_1()
            .py_0p5()
            .rounded_sm()
            .text_center()
            .text_xs()
            .cursor_pointer()
            .bg(if active {
                rgb(theme.body_bg)
            } else {
                rgb(theme.surface)
            })
            .text_color(if active {
                rgb(theme.fg)
            } else {
                rgb(theme.muted)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                    cx.notify();
                }),
            )
            .child(label)
            .into_any_element()
    }

    div()
        .w(px(248.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(rgb(theme.surface))
        .border_r_1()
        .border_color(rgb(theme.overlay))
        .child(
            // 选项卡切换头：[目录] [搜索] [大纲] [标签] [历史]
            div()
                .h(px(32.))
                .flex()
                .flex_row()
                .items_center()
                .justify_around()
                .px_1p5()
                .gap_1()
                .border_b_1()
                .border_color(rgb(theme.overlay))
                .child(tab_button(
                    theme,
                    crate::locale::tr("目录", "Files"),
                    tab == SidebarTab::Files,
                    |this, _, cx| {
                        this.sidebar_tab = SidebarTab::Files;
                        cx.notify();
                    },
                    cx,
                ))
                .child(tab_button(
                    theme,
                    crate::locale::tr("搜索", "Search"),
                    tab == SidebarTab::Search,
                    |this, window, cx| {
                        this.sidebar_tab = SidebarTab::Search;
                        this.workspace_search_input.read(cx).focus(window);
                        this.trigger_workspace_search(cx);
                    },
                    cx,
                ))
                .child(tab_button(
                    theme,
                    crate::locale::tr("大纲", "Outline"),
                    tab == SidebarTab::Outline,
                    |this, _, cx| {
                        this.sidebar_tab = SidebarTab::Outline;
                        this.refresh_backlinks(cx);
                        cx.notify();
                    },
                    cx,
                ))
                .child(tab_button(
                    theme,
                    crate::locale::tr("标签", "Tags"),
                    tab == SidebarTab::Tags,
                    |this, window, cx| {
                        this.sidebar_tab = SidebarTab::Tags;
                        this.tags_filter_input.read(cx).focus(window);
                        this.refresh_tag_index(cx);
                        cx.notify();
                    },
                    cx,
                ))
                .child(
                    div()
                        .debug_selector(|| "history-tab".to_string())
                        .flex_1()
                        .child(tab_button(
                            theme,
                            crate::locale::tr("历史", "History"),
                            tab == SidebarTab::History,
                            |this, _, cx| this.open_history_tab(cx),
                            cx,
                        )),
                ),
        )
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(
                    div()
                        .size_full()
                        .id("sidebar-content-scroll")
                        .overflow_y_scroll()
                        .track_scroll(scroll_handle)
                        .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                        .p_2()
                        .pr_3()
                        .child(match tab {
                            SidebarTab::Files => folder_tree_view(
                                theme,
                                dir,
                                files,
                                filter_input,
                                expanded,
                                current_path,
                                renaming_path,
                                rename_input,
                                cx,
                            ),
                            SidebarTab::Search => workspace_search_view(
                                theme,
                                dir,
                                workspace_search_input,
                                workspace_search_case,
                                workspace_search_whole_word,
                                workspace_search_regex,
                                workspace_search_hits,
                                workspace_search_limited,
                                replace,
                                cx,
                            ),
                            SidebarTab::Outline => outline_tree_view(
                                theme,
                                outline,
                                collapsed_outline,
                                cursor_offset,
                                backlinks,
                                cx,
                            ),
                            SidebarTab::Tags => {
                                tags_tree_view(theme, dir, tags, selected_tag, tag_filter_input, cx)
                            }
                            SidebarTab::History => history_view(theme, history, cx),
                        }),
                )
                .child(crate::scrollbar::Scrollbar::vertical(
                    scroll_handle.clone(),
                    scrollbar.clone(),
                    theme,
                )),
        )
        .into_any_element()
}

/// 文件夹目录树视图（仅展示目录结构；支持打开文件夹、目录折叠/展开、新建/重命名/副本/删除、右键菜单）。
#[allow(clippy::too_many_arguments)]
fn folder_tree_view(
    theme: &Theme,
    dir: Option<&Path>,
    files: &[PathBuf],
    filter_input: &Entity<TextInput>,
    expanded: &HashSet<PathBuf>,
    current_path: Option<&Path>,
    renaming_path: Option<&Path>,
    rename_input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let Some(root) = dir else {
        return div()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .bg(rgb(theme.body_bg))
            .rounded_md()
            .border_1()
            .border_color(rgb(theme.overlay))
            .child(
                div()
                    .font_weight(gpui::FontWeight(600.))
                    .text_xs()
                    .text_color(rgb(theme.fg))
                    .child("未打开文件夹"),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child("打开一个本地文件夹以浏览目录树与 Markdown 文档。"),
            )
            .child(
                div()
                    .px_3()
                    .py_1p5()
                    .rounded_md()
                    .bg(rgb(theme.surface))
                    .text_color(rgb(theme.fg))
                    .text_xs()
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.overlay)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|_, _, _, cx| {
                            cx.emit(EditorEvent::OpenFolder);
                        }),
                    )
                    .child("📁 打开文件夹… (Ctrl+Shift+O)"),
            )
            .into_any_element();
    };

    let dir_name = root
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| root.to_string_lossy().into_owned());

    // 目录操作栏：目录名 + [新建文件] + [新建文件夹] + [刷新] + [打开文件]
    let header_root = root.to_path_buf();
    let header_dir_ctx = root.to_path_buf();
    let header = div()
        .flex()
        .flex_row()
        .items_center()
        .justify_between()
        .pb_1p5()
        .px_1()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                this.active_menu = None;
                this.active_submenu = None;
                this.active_context_menu = Some((
                    ContextMenuKind::SidebarDir {
                        path: header_dir_ctx.clone(),
                    },
                    event.position,
                ));
                cx.notify();
            }),
        )
        .child(
            div()
                .font_weight(gpui::FontWeight(600.))
                .text_xs()
                .text_color(rgb(theme.fg))
                .child(format!("📁 {dir_name}")),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(BlockPrototype::new_workspace_file),
                        )
                        .child("+"),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.new_workspace_folder_in(&header_root, cx);
                            }),
                        )
                        .child("+📁"),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(BlockPrototype::refresh_workspace_button),
                        )
                        .child("↻"),
                )
                .child(
                    div()
                        .px_1p5()
                        .py_0p5()
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .cursor_pointer()
                        .hover(|s| s.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| {
                                cx.emit(EditorEvent::OpenFolder);
                            }),
                        )
                        .child("📂"),
                ),
        );

    // 收集所有相对子目录
    let mut dir_set: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    for f in files {
        if let Ok(rel) = f.strip_prefix(root) {
            let mut cur = PathBuf::new();
            if let Some(parent) = rel.parent() {
                for comp in parent.components() {
                    cur.push(comp);
                    dir_set.insert(cur.clone());
                }
            }
        }
    }

    let mut rows: Vec<gpui::AnyElement> = Vec::new();

    #[allow(clippy::too_many_arguments)]
    fn render_dir_level(
        root: &Path,
        current_rel: &Path,
        files: &[PathBuf],
        dir_set: &std::collections::BTreeSet<PathBuf>,
        expanded: &HashSet<PathBuf>,
        current_path: Option<&Path>,
        renaming_path: Option<&Path>,
        rename_input: &Entity<TextInput>,
        theme: &Theme,
        cx: &mut Context<BlockPrototype>,
        rows: &mut Vec<gpui::AnyElement>,
    ) {
        let depth = if current_rel.as_os_str().is_empty() {
            0
        } else {
            current_rel.components().count()
        };

        // 当前目录下的直接子文件夹
        let direct_subdirs: Vec<&PathBuf> = dir_set
            .iter()
            .filter(|d| {
                if current_rel.as_os_str().is_empty() {
                    d.parent().is_none_or(|p| p.as_os_str().is_empty())
                } else {
                    d.parent() == Some(current_rel)
                }
            })
            .collect();

        for subdir in direct_subdirs {
            let full_sub_path = root.join(subdir);
            let is_expanded = expanded.contains(&full_sub_path);
            let folder_name = subdir
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let toggle_path = full_sub_path.clone();
            let ctx_dir_path = full_sub_path;

            rows.push(
                div()
                    .pl(px(4. + (depth as f32) * 12.))
                    .pr_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .text_color(rgb(theme.fg))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            if this.expanded_folders.contains(&toggle_path) {
                                this.expanded_folders.remove(&toggle_path);
                            } else {
                                this.expanded_folders.insert(toggle_path.clone());
                            }
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.active_menu = None;
                            this.active_submenu = None;
                            this.active_context_menu = Some((
                                ContextMenuKind::SidebarDir {
                                    path: ctx_dir_path.clone(),
                                },
                                event.position,
                            ));
                            cx.notify();
                        }),
                    )
                    .child(format!(
                        "{} {}",
                        if is_expanded { "▼ 📂" } else { "▶ 📁" },
                        folder_name
                    ))
                    .into_any_element(),
            );

            if is_expanded {
                render_dir_level(
                    root,
                    subdir,
                    files,
                    dir_set,
                    expanded,
                    current_path,
                    renaming_path,
                    rename_input,
                    theme,
                    cx,
                    rows,
                );
            }
        }

        // 当前目录下的直接文件
        let direct_files: Vec<&PathBuf> = files
            .iter()
            .filter(|f| {
                if let Ok(rel) = f.strip_prefix(root) {
                    if current_rel.as_os_str().is_empty() {
                        rel.parent().is_none_or(|p| p.as_os_str().is_empty())
                    } else {
                        rel.parent() == Some(current_rel)
                    }
                } else {
                    false
                }
            })
            .collect();

        for file_path in direct_files {
            let is_current = current_path == Some(file_path.as_path());
            let is_renaming = renaming_path == Some(file_path.as_path());
            let name = file_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entry = file_path.clone();
            let ctx_file_path = file_path.clone();

            if is_renaming {
                rows.push(
                    div()
                        .pl(px(4. + ((depth + 1) as f32) * 12.))
                        .pr_1()
                        .py_0p5()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap_1()
                        .child(rename_input.clone())
                        .child(
                            div()
                                .px_1()
                                .text_xs()
                                .cursor_pointer()
                                .text_color(rgb(theme.blue))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.confirm_rename(window, cx);
                                    }),
                                )
                                .child("✓"),
                        )
                        .child(
                            div()
                                .px_1()
                                .text_xs()
                                .cursor_pointer()
                                .text_color(rgb(theme.muted))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.cancel_rename(window, cx);
                                    }),
                                )
                                .child("×"),
                        )
                        .into_any_element(),
                );
                continue;
            }

            rows.push(
                div()
                    .pl(px(4. + ((depth + 1) as f32) * 12.))
                    .pr_2()
                    .py_0p5()
                    .rounded_md()
                    .text_xs()
                    .bg(if is_current {
                        rgb(theme.body_bg)
                    } else {
                        rgb(theme.surface)
                    })
                    .text_color(if is_current {
                        rgb(theme.blue)
                    } else {
                        rgb(theme.fg)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.open_recent(entry.clone(), cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.active_menu = None;
                            this.active_submenu = None;
                            this.active_context_menu = Some((
                                ContextMenuKind::SidebarFile {
                                    path: ctx_file_path.clone(),
                                },
                                event.position,
                            ));
                            cx.notify();
                        }),
                    )
                    .child(format!("📄 {name}"))
                    .into_any_element(),
            );
        }
    }

    let filter_query = filter_input.read(cx).content().trim().to_ascii_lowercase();
    if !filter_query.is_empty() {
        for f in files {
            let rel = f
                .strip_prefix(root)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| f.to_string_lossy().into_owned());
            if !rel.to_ascii_lowercase().contains(&filter_query) {
                continue;
            }
            let is_current = current_path == Some(f.as_path());
            let entry = f.clone();
            let ctx_path = f.clone();
            rows.push(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .text_xs()
                    .bg(if is_current {
                        rgb(theme.body_bg)
                    } else {
                        rgb(theme.surface)
                    })
                    .text_color(if is_current {
                        rgb(theme.blue)
                    } else {
                        rgb(theme.fg)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.open_recent(entry.clone(), cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.active_menu = None;
                            this.active_submenu = None;
                            this.active_context_menu = Some((
                                ContextMenuKind::SidebarFile {
                                    path: ctx_path.clone(),
                                },
                                event.position,
                            ));
                            cx.notify();
                        }),
                    )
                    .child(format!("📄 {rel}"))
                    .into_any_element(),
            );
        }
        return div()
            .flex()
            .flex_col()
            .gap_1()
            .child(header)
            .child(filter_input.clone())
            .children(rows)
            .into_any_element();
    }

    render_dir_level(
        root,
        Path::new(""),
        files,
        &dir_set,
        expanded,
        current_path,
        renaming_path,
        rename_input,
        theme,
        cx,
        &mut rows,
    );

    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(header)
        .child(filter_input.clone())
        .children(rows)
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn workspace_search_view(
    theme: &Theme,
    dir: Option<&Path>,
    search_input: &Entity<TextInput>,
    case_sensitive: bool,
    whole_word: bool,
    use_regex: bool,
    hits: &[WorkspaceSearchHit],
    limited: bool,
    replace: WorkspaceReplaceControls,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let query_empty = search_input.read(cx).content().trim().is_empty();
    let query_text = search_input.read(cx).content();
    let regex_invalid = use_regex && !nmd_engine::is_valid_regex(query_text.trim());

    /// 搜索选项开关（Aa / 全词 / .*），与文档内查找栏同一套语义。
    fn toggle_chip(
        theme: &Theme,
        label: &'static str,
        active: bool,
        error: bool,
        on_click: impl Fn(&mut BlockPrototype, &mut Window, &mut Context<BlockPrototype>) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        let accent = if error { theme.red } else { theme.blue };
        div()
            .px_1p5()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .text_xs()
            .border_1()
            .border_color(if active || error {
                rgb(accent)
            } else {
                rgb(theme.overlay)
            })
            .bg(if active {
                rgba(theme.selection)
            } else {
                rgb(theme.body_bg)
            })
            .text_color(if active || error {
                rgb(accent)
            } else {
                rgb(theme.muted)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    on_click(this, window, cx);
                    cx.notify();
                }),
            )
            .child(label)
            .into_any_element()
    }

    let header = div()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(search_input.clone()),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(toggle_chip(
                    theme,
                    "Aa",
                    case_sensitive,
                    false,
                    |this, _, cx| {
                        this.workspace_search_case = !this.workspace_search_case;
                        this.trigger_workspace_search(cx);
                    },
                    cx,
                ))
                .child(toggle_chip(
                    theme,
                    "全词",
                    whole_word,
                    false,
                    |this, _, cx| {
                        this.workspace_search_whole_word = !this.workspace_search_whole_word;
                        this.trigger_workspace_search(cx);
                    },
                    cx,
                ))
                .child(toggle_chip(
                    theme,
                    ".*",
                    use_regex,
                    regex_invalid,
                    |this, _, cx| {
                        this.workspace_search_regex = !this.workspace_search_regex;
                        this.trigger_workspace_search(cx);
                    },
                    cx,
                ))
                .child(toggle_chip(
                    theme,
                    "替换",
                    replace.open,
                    false,
                    |this, window, cx| this.toggle_workspace_replace(window, cx),
                    cx,
                ))
                .child(div().flex_1())
                .children(
                    regex_invalid
                        .then(|| div().text_xs().text_color(rgb(theme.red)).child("正则无效")),
                ),
        )
        .children(replace.row);

    let body: Vec<gpui::AnyElement> = if dir.is_none() {
        vec![
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("请先打开一个工作区文件夹。")
                .into_any_element(),
        ]
    } else if query_empty {
        vec![
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("输入关键词跨工作区检索所有 Markdown 正文（Ctrl+Shift+F）。")
                .into_any_element(),
        ]
    } else if hits.is_empty() {
        vec![
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("未找到匹配正文内容")
                .into_any_element(),
        ]
    } else {
        let mut rows = Vec::with_capacity(hits.len() + 1);
        rows.push(
            div()
                .px_1()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child(format!(
                    "共 {} 条匹配{}",
                    hits.len(),
                    if limited {
                        "（已达上限，请细化关键词）"
                    } else {
                        ""
                    }
                ))
                .into_any_element(),
        );
        for hit in hits {
            let name = hit
                .path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| hit.path.to_string_lossy().into_owned());
            let target_path = hit.path.clone();
            let target_offset = hit.offset;
            rows.push(
                div()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .hover(|s| s.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, window, cx| {
                            this.open_file_at_offset(target_path.clone(), target_offset, cx);
                            window.focus(&this.focus.clone());
                        }),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .text_xs()
                            .text_color(rgb(theme.blue))
                            .child(name)
                            .child(
                                div()
                                    .text_color(rgb(theme.muted))
                                    .child(format!("L{}", hit.line + 1)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.fg))
                            .truncate()
                            .child(hit.preview.clone()),
                    )
                    .into_any_element(),
            );
        }
        rows
    };

    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(header)
        .children(body)
        .into_any_element()
}

/// 侧边栏大纲视图（支持滚动位置高亮联动、子标题折叠与工作区反向链接）。
pub(super) fn outline_tree_view(
    theme: &Theme,
    outline: &[(u8, String, usize)],
    collapsed_headings: &HashSet<usize>,
    cursor_offset: usize,
    backlinks: &[BacklinkHit],
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let mut sections: Vec<gpui::AnyElement> = Vec::new();
    if outline.is_empty() {
        sections.push(
            div()
                .p_4()
                .text_center()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("文档暂无标题")
                .into_any_element(),
        );
    } else {
        let active_idx = outline
            .iter()
            .rposition(|&(_, _, start)| start <= cursor_offset);

        let mut rows: Vec<gpui::AnyElement> = Vec::new();
        let mut hidden_below_level: Option<u8> = None;

        for (i, &(level, ref title, block_start)) in outline.iter().enumerate() {
            if let Some(hide_lvl) = hidden_below_level {
                if level > hide_lvl {
                    continue;
                }
                hidden_below_level = None;
            }
            let has_children = outline
                .get(i + 1)
                .is_some_and(|&(next_lvl, _, _)| next_lvl > level);
            let is_collapsed = has_children && collapsed_headings.contains(&block_start);
            if is_collapsed {
                hidden_below_level = Some(level);
            }

            let is_active = active_idx == Some(i);
            let indent = (level.saturating_sub(1) as f32) * 10.0;
            rows.push(
                div()
                    .pl(px(4. + indent))
                    .pr_2()
                    .py_1()
                    .rounded_md()
                    .text_xs()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_1()
                    .bg(if is_active {
                        rgb(theme.body_bg)
                    } else {
                        rgb(theme.surface)
                    })
                    .text_color(if is_active {
                        rgb(theme.blue)
                    } else if level == 1 {
                        rgb(theme.fg)
                    } else {
                        rgb(theme.muted)
                    })
                    .font_weight(if is_active || level == 1 {
                        gpui::FontWeight(600.)
                    } else {
                        gpui::FontWeight(400.)
                    })
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(theme.body_bg)).text_color(rgb(theme.fg)))
                    .children(has_children.then(|| {
                        div()
                            .w(px(14.))
                            .text_center()
                            .text_color(rgb(theme.muted))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    if !this.collapsed_outline_headings.remove(&block_start) {
                                        this.collapsed_outline_headings.insert(block_start);
                                    }
                                    this.fold_version += 1;
                                    cx.notify();
                                }),
                            )
                            .child(if is_collapsed { "▸" } else { "▾" })
                    }))
                    .child(
                        div()
                            .flex_1()
                            .truncate()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.jump_to_offset(block_start, cx);
                                    window.focus(&this.focus.clone());
                                }),
                            )
                            .child(title.clone()),
                    )
                    .into_any_element(),
            );
        }
        sections.push(
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .children(rows)
                .into_any_element(),
        );
    }

    // 反向链接（Backlinks）：工作区内通过 [[...]] 引用当前笔记的条目
    sections.push(
        div()
            .mt_3()
            .pt_2()
            .border_t_1()
            .border_color(rgb(theme.overlay))
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .px_1()
                    .text_xs()
                    .font_weight(gpui::FontWeight(600.))
                    .text_color(rgb(theme.muted))
                    .child(format!("🔗 反向链接 ({})", backlinks.len())),
            )
            .children(if backlinks.is_empty() {
                vec![
                    div()
                        .px_1()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child("暂无笔记引用当前文档")
                        .into_any_element(),
                ]
            } else {
                backlinks
                    .iter()
                    .map(|bl| {
                        let name = bl
                            .path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| bl.path.to_string_lossy().into_owned());
                        let target_path = bl.path.clone();
                        let target_offset = bl.offset;
                        div()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .cursor_pointer()
                            .hover(|s| s.bg(rgb(theme.body_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.open_file_at_offset(
                                        target_path.clone(),
                                        target_offset,
                                        cx,
                                    );
                                    window.focus(&this.focus.clone());
                                }),
                            )
                            .child(div().text_xs().text_color(rgb(theme.blue)).child(name))
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(rgb(theme.muted))
                                    .truncate()
                                    .child(bl.snippet.clone()),
                            )
                            .into_any_element()
                    })
                    .collect()
            })
            .into_any_element(),
    );

    div()
        .flex()
        .flex_col()
        .gap_1()
        .children(sections)
        .into_any_element()
}

/// 侧边栏标签面板：`#tag` 聚合列表 + 选中标签的文件清单。
///
/// 数据来自 `WorkspaceIndex::tag_index()`（会话内缓存，不再每次读盘）。
/// 选中某个标签后列出含它的笔记，点击可按首次出现位置跳转。
fn tags_tree_view(
    theme: &Theme,
    dir: Option<&Path>,
    tags: &[(String, Vec<(PathBuf, usize)>)],
    selected: Option<&str>,
    filter_input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    if dir.is_none() {
        return div()
            .p_3()
            .text_xs()
            .text_color(rgb(theme.muted))
            .child("请先打开一个工作区文件夹。")
            .into_any_element();
    }
    let filter = filter_input.read(cx).content().to_lowercase();
    let visible: Vec<&(String, Vec<(PathBuf, usize)>)> = tags
        .iter()
        .filter(|(tag, _)| filter.is_empty() || tag.contains(&filter))
        .collect();

    let mut sections: Vec<gpui::AnyElement> = Vec::new();
    sections.push(div().child(filter_input.clone()).into_any_element());

    if tags.is_empty() {
        sections.push(
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("工作区暂无 #标签。在正文里写 #标签 即可（行首 # 后带空格是标题）。")
                .into_any_element(),
        );
        return div()
            .flex()
            .flex_col()
            .gap_1p5()
            .children(sections)
            .into_any_element();
    }

    if visible.is_empty() {
        sections.push(
            div()
                .p_3()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("没有匹配的标签")
                .into_any_element(),
        );
        return div()
            .flex()
            .flex_col()
            .gap_1p5()
            .children(sections)
            .into_any_element();
    }

    // 标签列表：名字 + 文件数；选中项展开其文件清单
    let mut rows: Vec<gpui::AnyElement> = Vec::with_capacity(visible.len() + 4);
    for (tag, files) in &visible {
        let is_selected = selected == Some(tag.as_str());
        let total: usize = files.iter().map(|(_, n)| *n).sum();
        let tag_owned = (*tag).clone();
        rows.push(
            div()
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap_1()
                .bg(if is_selected {
                    rgb(theme.body_bg)
                } else {
                    rgb(theme.surface)
                })
                .hover(|s| s.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.select_tag(Some(tag_owned.clone()), cx);
                    }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(if is_selected {
                            rgb(theme.blue)
                        } else {
                            rgb(theme.fg)
                        })
                        .child(format!("#{tag}")),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child(format!("{total}")),
                )
                .into_any_element(),
        );
        if is_selected {
            for (path, count) in files {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                let target = path.clone();
                rows.push(
                    div()
                        .pl_6()
                        .pr_2()
                        .py_0p5()
                        .rounded_sm()
                        .cursor_pointer()
                        .flex()
                        .flex_row()
                        .items_center()
                        .justify_between()
                        .hover(|s| s.bg(rgb(theme.body_bg)))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, window, cx| {
                                this.open_tag_in_file(target.clone(), cx);
                                window.focus(&this.focus.clone());
                            }),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme.fg))
                                .truncate()
                                .child(name),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(rgb(theme.muted))
                                .child(format!("×{count}")),
                        )
                        .into_any_element(),
                );
            }
        }
    }

    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .children(sections)
        .children(rows)
        .into_any_element()
}

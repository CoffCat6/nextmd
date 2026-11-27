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
                    cx.listener(move |this, _, _, cx| {
                        this.switch_tab(idx, cx);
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
        .child(
            div()
                .id("tabs-strip")
                .flex_1()
                .min_w_0()
                .h_full()
                .overflow_x_scroll()
                .flex()
                .flex_row()
                .items_center()
                .children(tab_elements),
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

/// 光标位于表格内时悬浮在编辑区右上角的快捷操作条（增删行列与对齐）。
pub(super) fn table_floating_toolbar(
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    fn btn(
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
            .px_1p5()
            .py_0p5()
            .rounded_sm()
            .cursor_pointer()
            .text_xs()
            .text_color(rgb(theme.muted))
            .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, e, window, cx| {
                    cx.stop_propagation();
                    handler(this, e, window, cx);
                }),
            )
            .child(label.to_string())
            .into_any_element()
    }

    div()
        .absolute()
        .top_2()
        .right_4()
        .px_2()
        .py_1()
        .rounded_md()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_md()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(btn(
            theme,
            "+行",
            |this, _, window, cx| {
                this.apply_table_command(commands::table_insert_row_below, window, cx);
            },
            cx,
        ))
        .child(btn(
            theme,
            "-行",
            |this, _, window, cx| {
                this.apply_table_command(commands::table_delete_current_row, window, cx);
            },
            cx,
        ))
        .child(btn(
            theme,
            "+列",
            |this, _, window, cx| {
                this.apply_table_command(commands::table_insert_col_right, window, cx);
            },
            cx,
        ))
        .child(btn(
            theme,
            "-列",
            |this, _, window, cx| {
                this.apply_table_command(commands::table_delete_current_col, window, cx);
            },
            cx,
        ))
        .child(div().w(px(1.)).h(px(12.)).bg(rgb(theme.overlay)))
        .child(btn(
            theme,
            "左",
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Left, window, cx);
            },
            cx,
        ))
        .child(btn(
            theme,
            "中",
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Center, window, cx);
            },
            cx,
        ))
        .child(btn(
            theme,
            "右",
            |this, _, window, cx| {
                this.apply_table_alignment(commands::TableAlignment::Right, window, cx);
            },
            cx,
        ))
        .into_any_element()
}

/// 侧边栏抽屉：文件夹目录 / 文档大纲视图切换。
#[allow(clippy::too_many_arguments)]
pub(super) fn sidebar_drawer(
    theme: &Theme,
    tab: SidebarTab,
    dir: Option<&Path>,
    files: &[PathBuf],
    filter_input: &Entity<TextInput>,
    expanded: &HashSet<PathBuf>,
    outline: &[(u8, String, usize)],
    cursor_offset: usize,
    current_path: Option<&Path>,
    renaming_path: Option<&Path>,
    rename_input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    div()
        .w(px(240.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(rgb(theme.surface))
        .border_r_1()
        .border_color(rgb(theme.overlay))
        .child(
            // 选项卡切换头：[📁 目录] [📑 大纲]
            div()
                .h(px(32.))
                .flex()
                .flex_row()
                .items_center()
                .justify_around()
                .px_2()
                .border_b_1()
                .border_color(rgb(theme.overlay))
                .child(
                    div()
                        .flex_1()
                        .py_0p5()
                        .rounded_sm()
                        .text_center()
                        .text_xs()
                        .cursor_pointer()
                        .bg(if tab == SidebarTab::Files {
                            rgb(theme.body_bg)
                        } else {
                            rgb(theme.surface)
                        })
                        .text_color(if tab == SidebarTab::Files {
                            rgb(theme.fg)
                        } else {
                            rgb(theme.muted)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_tab = SidebarTab::Files;
                                cx.notify();
                            }),
                        )
                        .child("📁 目录"),
                )
                .child(
                    div()
                        .flex_1()
                        .py_0p5()
                        .rounded_sm()
                        .text_center()
                        .text_xs()
                        .cursor_pointer()
                        .bg(if tab == SidebarTab::Outline {
                            rgb(theme.body_bg)
                        } else {
                            rgb(theme.surface)
                        })
                        .text_color(if tab == SidebarTab::Outline {
                            rgb(theme.fg)
                        } else {
                            rgb(theme.muted)
                        })
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, _, cx| {
                                this.sidebar_tab = SidebarTab::Outline;
                                cx.notify();
                            }),
                        )
                        .child("📑 大纲"),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .id("sidebar-content-scroll")
                .overflow_y_scroll()
                .p_2()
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
                    SidebarTab::Outline => outline_tree_view(theme, outline, cursor_offset, cx),
                }),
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

/// 侧边栏大纲视图（高亮当前光标所属章节）。
pub(super) fn outline_tree_view(
    theme: &Theme,
    outline: &[(u8, String, usize)],
    cursor_offset: usize,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    if outline.is_empty() {
        return div()
            .p_4()
            .text_center()
            .text_xs()
            .text_color(rgb(theme.muted))
            .child("文档暂无标题")
            .into_any_element();
    }

    let active_idx = outline
        .iter()
        .rposition(|&(_, _, start)| start <= cursor_offset);

    let rows: Vec<gpui::AnyElement> = outline
        .iter()
        .enumerate()
        .map(|(i, &(level, ref title, block_start))| {
            let is_active = active_idx == Some(i);
            let indent = (level.saturating_sub(1) as f32) * 10.0;
            div()
                .pl(px(4. + indent))
                .pr_2()
                .py_1()
                .rounded_md()
                .text_xs()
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
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, window, cx| {
                        this.jump_to_offset(block_start, cx);
                        window.focus(&this.focus.clone());
                    }),
                )
                .child(title.clone())
                .into_any_element()
        })
        .collect();

    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(rows)
        .into_any_element()
}

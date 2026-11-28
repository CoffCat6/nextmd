//! 顶部下拉菜单、导出/最近文件子菜单与上下文右键菜单。

use super::*;

/// 下拉菜单条目：支持文本、可选快捷键提示、鼠标悬浮高亮、点击执行后关闭菜单。
pub(super) fn render_menu_item<F>(
    label: &'static str,
    shortcut: Option<&'static str>,
    theme: &Theme,
    handler: F,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement
where
    F: Fn(&mut BlockPrototype, &mut Window, &mut Context<BlockPrototype>) + 'static,
{
    div()
        .flex()
        .flex_row()
        .justify_between()
        .items_center()
        .px_2p5()
        .py_1p5()
        .cursor_pointer()
        .rounded_sm()
        .hover(|s| s.bg(rgb(theme.body_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, window, cx| {
                this.dismiss_overlays();
                handler(this, window, cx);
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(move |this, _, _, cx| {
            if this.active_submenu.is_some() {
                this.active_submenu = None;
                cx.notify();
            }
        }))
        .child(div().text_xs().text_color(rgb(theme.fg)).child(label))
        .children(shortcut.map(|sc| div().text_xs().text_color(rgb(theme.muted)).child(sc)))
        .into_any_element()
}

/// 下拉菜单水平分割线。
pub(super) fn render_menu_separator(theme: &Theme) -> gpui::AnyElement {
    div()
        .my_1()
        .mx_1()
        .h(px(1.))
        .bg(rgb(theme.overlay))
        .into_any_element()
}

/// 下拉菜单中带有二级子菜单的父条目（悬浮或点击展开二级菜单，右侧显示 › 箭头）。
pub(super) fn render_submenu_parent_item(
    label: &'static str,
    submenu: SubMenuCategory,
    active_submenu: Option<SubMenuCategory>,
    theme: &Theme,
    submenu_content: gpui::AnyElement,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let is_open = active_submenu == Some(submenu);
    div()
        .relative()
        .child(
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .px_2p5()
                .py_1p5()
                .cursor_pointer()
                .rounded_sm()
                .bg(if is_open {
                    rgb(theme.body_bg)
                } else {
                    rgb(theme.surface)
                })
                .hover(|s| s.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        if this.active_submenu == Some(submenu) {
                            this.active_submenu = None;
                        } else {
                            this.active_submenu = Some(submenu);
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.active_submenu != Some(submenu) {
                        this.active_submenu = Some(submenu);
                        cx.notify();
                    }
                }))
                .child(div().text_xs().text_color(rgb(theme.fg)).child(label))
                .child(div().text_xs().text_color(rgb(theme.muted)).child("›")),
        )
        .children(is_open.then(|| {
            anchored()
                .anchor(Corner::TopLeft)
                .offset(point(px(210.), px(-4.)))
                .child(submenu_content)
        }))
        .into_any_element()
}

/// 二级子菜单：最近打开的文件列表。
pub(super) fn render_recents_submenu(
    recents: &[std::path::PathBuf],
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let mut items: Vec<gpui::AnyElement> = Vec::new();

    if recents.is_empty() {
        items.push(
            div()
                .px_3()
                .py_2()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("（暂无最近打开的文件）")
                .into_any_element(),
        );
    } else {
        for path in recents.iter().take(10) {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let dir = path
                .parent()
                .map(|p| {
                    let s = p.to_string_lossy();
                    if s.len() > 24 {
                        format!("…{}", &s[s.len() - 22..])
                    } else {
                        s.into_owned()
                    }
                })
                .unwrap_or_default();
            let entry = path.clone();

            items.push(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .gap_3()
                    .px_2p5()
                    .py_1p5()
                    .cursor_pointer()
                    .rounded_sm()
                    .hover(|s| s.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.active_menu = None;
                            this.active_submenu = None;
                            this.open_recent(entry.clone(), cx);
                        }),
                    )
                    .child(
                        div()
                            .text_xs()
                            .font_weight(gpui::FontWeight(500.))
                            .text_color(rgb(theme.fg))
                            .child(name),
                    )
                    .child(div().text_xs().text_color(rgb(theme.muted)).child(dir))
                    .into_any_element(),
            );
        }

        // 分割线 + 清空最近记录
        items.push(render_menu_separator(theme));
        items.push(
            div()
                .px_2p5()
                .py_1p5()
                .cursor_pointer()
                .rounded_sm()
                .hover(|s| s.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.dismiss_overlays();
                        this.recents.clear();
                        cx.emit(EditorEvent::ClearRecents);
                        cx.notify();
                    }),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .hover(|s| s.text_color(rgb(theme.fg)))
                        .child("清空最近文件记录"),
                )
                .into_any_element(),
        );
    }

    div()
        .min_w(px(240.))
        .max_w(px(360.))
        .py_1()
        .px_1()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .rounded_md()
        .shadow_md()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(items)
        .into_any_element()
}

/// 二级子菜单：导出文档格式列表（HTML、PDF、DOCX）。
pub(super) fn render_export_submenu(
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let items = vec![
        render_menu_item(
            "HTML 网页 (.html)",
            None,
            theme,
            |_, _, cx| cx.emit(EditorEvent::ExportHtml),
            cx,
        ),
        render_menu_item(
            "PDF 文档 (.pdf)",
            None,
            theme,
            |_, _, cx| cx.emit(EditorEvent::ExportPdf),
            cx,
        ),
        render_menu_item(
            "Word 文档 (.docx)",
            None,
            theme,
            |_, _, cx| cx.emit(EditorEvent::ExportDocx),
            cx,
        ),
        render_menu_separator(theme),
        render_menu_item(
            "导出设置与定制…",
            None,
            theme,
            |this, _, cx| {
                this.export_dialog_open = true;
                cx.notify();
            },
            cx,
        ),
    ];

    div()
        .w(px(180.))
        .py_1()
        .px_1()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .rounded_md()
        .shadow_md()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(items)
        .into_any_element()
}

/// 根据菜单分类渲染对应的下拉菜单面板（带独立边框与内边距）。
pub(super) fn render_menu_dropdown(
    category: MenuCategory,
    active_submenu: Option<SubMenuCategory>,
    recents: &[std::path::PathBuf],
    table_grid_hover: Option<(usize, usize)>,
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let items = match category {
        MenuCategory::File => vec![
            render_menu_item(
                "新建文档",
                Some("Ctrl+N"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::NewRequested),
                cx,
            ),
            render_menu_item(
                "打开文件…",
                Some("Ctrl+O"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::OpenRequested),
                cx,
            ),
            render_menu_item(
                "快速切换文件…",
                Some("Ctrl+K"),
                theme,
                |this, window, cx| {
                    this.quick_open_action(&QuickOpen, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "打开文件夹…",
                Some("Ctrl+Shift+O"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::OpenFolder),
                cx,
            ),
            render_menu_separator(theme),
            render_submenu_parent_item(
                "打开最近",
                SubMenuCategory::Recents,
                active_submenu,
                theme,
                render_recents_submenu(recents, theme, cx),
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "保存",
                Some("Ctrl+S"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::SaveRequested),
                cx,
            ),
            render_menu_item(
                "另存为…",
                Some("Ctrl+Shift+S"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::SaveAsRequested),
                cx,
            ),
            render_menu_item(
                "关闭标签页",
                Some("Ctrl+W"),
                theme,
                |this, _, cx| {
                    this.close_tab(this.active_tab, cx);
                },
                cx,
            ),
            render_menu_separator(theme),
            render_submenu_parent_item(
                "导出",
                SubMenuCategory::Export,
                active_submenu,
                theme,
                render_export_submenu(theme, cx),
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "偏好设置…",
                Some("Ctrl+,"),
                theme,
                |_, _, cx| cx.emit(EditorEvent::SettingsWindow),
                cx,
            ),
        ],
        MenuCategory::Edit => vec![
            render_menu_item(
                "撤销",
                Some("Ctrl+Z"),
                theme,
                |this, window, cx| {
                    if let Some(anchor) = this.history.undo(&mut this.doc) {
                        this.commit_mark();
                        this.sel = Selection::collapsed(anchor);
                        this.clamp_sel();
                        this.mark_dirty(cx);
                        this.schedule_autosave(cx);
                        this.sync_col();
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                },
                cx,
            ),
            render_menu_item(
                "重做",
                Some("Ctrl+Shift+Z"),
                theme,
                |this, window, cx| {
                    if let Some(anchor) = this.history.redo(&mut this.doc) {
                        this.commit_mark();
                        this.sel = Selection::collapsed(anchor);
                        this.clamp_sel();
                        this.mark_dirty(cx);
                        this.schedule_autosave(cx);
                        this.sync_col();
                        window.invalidate_character_coordinates();
                        cx.notify();
                    }
                },
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "剪切",
                Some("Ctrl+X"),
                theme,
                |this, window, cx| this.cut(&Cut, window, cx),
                cx,
            ),
            render_menu_item(
                "复制",
                Some("Ctrl+C"),
                theme,
                |this, window, cx| this.copy(&Copy, window, cx),
                cx,
            ),
            render_menu_item(
                "粘贴",
                Some("Ctrl+V"),
                theme,
                |this, window, cx| this.paste(&Paste, window, cx),
                cx,
            ),
            render_menu_item(
                "全选",
                Some("Ctrl+A"),
                theme,
                |this, _, cx| {
                    commands::select_all(&this.doc, &mut this.sel);
                    cx.notify();
                },
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "查找与替换…",
                Some("Ctrl+F"),
                theme,
                |this, window, cx| {
                    this.search_open = true;
                    this.recompute_matches(cx);
                    let handle = this.query_input.focus_handle(cx);
                    window.focus(&handle);
                    cx.notify();
                },
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "AI 续写",
                Some("Ctrl+J"),
                theme,
                |this, _, cx| {
                    if !this.ai_busy {
                        this.ai_busy = true;
                        let context = this
                            .doc
                            .text_slice(0..this.sel.head.min(this.doc.len_bytes()));
                        cx.emit(EditorEvent::AiContinue(context));
                        cx.notify();
                    }
                },
                cx,
            ),
            render_menu_item(
                "AI 润色",
                Some("Ctrl+Shift+J"),
                theme,
                |this, _, cx| {
                    if !this.ai_busy {
                        let range = this.sel.range();
                        if !range.is_empty() {
                            this.ai_busy = true;
                            let selected = this.doc.text_slice(range);
                            cx.emit(EditorEvent::AiPolish(selected));
                            cx.notify();
                        }
                    }
                },
                cx,
            ),
            render_menu_item(
                "AI 自定义指令…",
                Some("Ctrl+Shift+I"),
                theme,
                |this, window, cx| {
                    this.ai_custom_open_action(&AiCustomOpen, window, cx);
                },
                cx,
            ),
        ],
        MenuCategory::Format => vec![
            render_menu_item(
                "一级标题",
                Some("Ctrl+1"),
                theme,
                |this, _, cx| this.set_heading_level(1, cx),
                cx,
            ),
            render_menu_item(
                "二级标题",
                Some("Ctrl+2"),
                theme,
                |this, _, cx| this.set_heading_level(2, cx),
                cx,
            ),
            render_menu_item(
                "三级标题",
                Some("Ctrl+3"),
                theme,
                |this, _, cx| this.set_heading_level(3, cx),
                cx,
            ),
            render_menu_item(
                "四级标题",
                Some("Ctrl+4"),
                theme,
                |this, _, cx| this.set_heading_level(4, cx),
                cx,
            ),
            render_menu_item(
                "正文段落",
                Some("Ctrl+0"),
                theme,
                |this, _, cx| this.set_heading_level(0, cx),
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "加粗",
                Some("Ctrl+B"),
                theme,
                |this, window, cx| this.toggle_bold(&ToggleBold, window, cx),
                cx,
            ),
            render_menu_item(
                "斜体",
                Some("Ctrl+I"),
                theme,
                |this, window, cx| this.toggle_italic(&ToggleItalic, window, cx),
                cx,
            ),
            render_menu_item(
                "行内代码",
                Some("Ctrl+`"),
                theme,
                |this, window, cx| this.toggle_inline_code(&ToggleInlineCode, window, cx),
                cx,
            ),
            render_menu_item(
                "删除线",
                Some("Ctrl+Shift+X"),
                theme,
                |this, window, cx| this.toggle_strikethrough(&ToggleStrikethrough, window, cx),
                cx,
            ),
            render_menu_item(
                "高亮文本",
                Some("Ctrl+Shift+H"),
                theme,
                |this, window, cx| this.toggle_highlight(&ToggleHighlight, window, cx),
                cx,
            ),
            render_menu_item(
                "插入链接",
                Some("Ctrl+L"),
                theme,
                |this, window, cx| this.insert_link_action(&InsertLink, window, cx),
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "无序列表",
                Some("Ctrl+Shift+8"),
                theme,
                |this, window, cx| this.toggle_bullet_list(&ToggleBulletList, window, cx),
                cx,
            ),
            render_menu_item(
                "有序列表",
                Some("Ctrl+Shift+7"),
                theme,
                |this, window, cx| this.toggle_ordered_list(&ToggleOrderedList, window, cx),
                cx,
            ),
            render_menu_item(
                "任务列表",
                Some("Ctrl+Shift+9"),
                theme,
                |this, window, cx| this.toggle_task_list(&ToggleTaskList, window, cx),
                cx,
            ),
            render_menu_item(
                "引用块",
                Some("Ctrl+Shift+Q"),
                theme,
                |this, window, cx| this.toggle_quote(&ToggleQuote, window, cx),
                cx,
            ),
            render_menu_item(
                "代码块",
                Some("Ctrl+Shift+C"),
                theme,
                |this, window, cx| this.insert_code_block_action(&InsertCodeBlock, window, cx),
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "增加缩进",
                Some("Tab"),
                theme,
                |this, window, cx| {
                    let now = this.now();
                    commands::indent(&mut this.doc, &mut this.sel, &mut this.history, now);
                    this.mark_dirty(cx);
                    this.schedule_autosave(cx);
                    this.sync_col();
                    window.invalidate_character_coordinates();
                    cx.notify();
                },
                cx,
            ),
            render_menu_item(
                "减少缩进",
                Some("Shift+Tab"),
                theme,
                |this, window, cx| {
                    let now = this.now();
                    commands::outdent(&mut this.doc, &mut this.sel, &mut this.history, now);
                    this.mark_dirty(cx);
                    this.schedule_autosave(cx);
                    this.sync_col();
                    window.invalidate_character_coordinates();
                    cx.notify();
                },
                cx,
            ),
            render_menu_separator(theme),
            {
                let (hover_r, hover_c) = table_grid_hover.unwrap_or((1, 2));
                let title = format!("插入 {}×{} 表格", hover_r + 1, hover_c + 1);
                let mut rows_el = Vec::with_capacity(4);
                for r in 0..4usize {
                    let mut cells_el = Vec::with_capacity(5);
                    for c in 0..5usize {
                        let lit = r <= hover_r && c <= hover_c;
                        cells_el.push(
                            div()
                                .w(px(18.))
                                .h(px(14.))
                                .rounded_sm()
                                .cursor_pointer()
                                .border_1()
                                .border_color(if lit {
                                    rgb(theme.blue)
                                } else {
                                    rgb(theme.overlay)
                                })
                                .bg(if lit {
                                    rgba(theme.selection)
                                } else {
                                    rgb(theme.body_bg)
                                })
                                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                                    if this.table_grid_hover != Some((r, c)) {
                                        this.table_grid_hover = Some((r, c));
                                        cx.notify();
                                    }
                                }))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.dismiss_overlays();
                                        this.commit_mark();
                                        let now = this.now();
                                        commands::table_insert_grid(
                                            &mut this.doc,
                                            &mut this.sel,
                                            &mut this.history,
                                            r + 1,
                                            c + 1,
                                            now,
                                        );
                                        this.mark_dirty(cx);
                                        this.schedule_autosave(cx);
                                        this.sync_col();
                                        window.invalidate_character_coordinates();
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                        );
                    }
                    rows_el.push(
                        div()
                            .flex()
                            .flex_row()
                            .gap_1()
                            .children(cells_el)
                            .into_any_element(),
                    );
                }
                div()
                    .px_2p5()
                    .py_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(theme.fg)).child(title))
                    .child(div().flex().flex_col().gap_1().children(rows_el))
                    .into_any_element()
            },
            render_menu_separator(theme),
            render_menu_item(
                "表格：上方插入行",
                None,
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_insert_row_above, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "表格：下方插入行",
                Some("Enter"),
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_insert_row_below, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "表格：左侧插入列",
                None,
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_insert_col_left, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "表格：右侧插入列",
                None,
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_insert_col_right, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "表格：对齐整理表格",
                None,
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_format, window, cx);
                },
                cx,
            ),
            render_menu_item(
                "表格：删除整张表格",
                None,
                theme,
                |this, window, cx| {
                    this.apply_table_command(commands::table_delete_table, window, cx);
                },
                cx,
            ),
        ],
        MenuCategory::View => vec![
            render_menu_item(
                "切换侧边栏",
                Some("Ctrl+\\"),
                theme,
                |this, _, cx| {
                    this.sidebar_open = !this.sidebar_open;
                    cx.notify();
                },
                cx,
            ),
            render_menu_item(
                "文件夹目录视图",
                None,
                theme,
                |this, _, cx| {
                    this.sidebar_open = true;
                    this.sidebar_tab = SidebarTab::Files;
                    cx.notify();
                },
                cx,
            ),
            render_menu_item(
                "文档大纲视图",
                None,
                theme,
                |this, _, cx| {
                    this.sidebar_open = true;
                    this.sidebar_tab = SidebarTab::Outline;
                    cx.notify();
                },
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "实时编辑 / 分栏预览",
                Some("Ctrl+P"),
                theme,
                |this, _, cx| {
                    this.preview_mode = !this.preview_mode;
                    cx.notify();
                },
                cx,
            ),
            render_menu_item(
                "纯源码 / 所见即所得视图",
                Some("Ctrl+E"),
                theme,
                |this, _, cx| {
                    this.source_mode = !this.source_mode;
                    let msg = if this.source_mode {
                        "已切换纯源码视图"
                    } else {
                        "已切换所见即所得视图"
                    };
                    this.set_note(Some(msg.into()), cx);
                },
                cx,
            ),
            render_menu_item(
                "开关代码块自动换行",
                None,
                theme,
                |this, _, cx| {
                    this.toggle_code_wrap(cx);
                },
                cx,
            ),
            render_menu_item(
                "切换外观主题（系统/亮/暗）",
                None,
                theme,
                |this, _, cx| {
                    this.settings.theme_mode = this.settings.theme_mode.next();
                    this.settings_gen += 1;
                    this.sync_input_themes(cx);
                    let label = this.settings.theme_mode.label();
                    this.set_note(Some(format!("外观主题：{label}")), cx);
                    cx.emit(EditorEvent::SettingsChanged);
                    cx.notify();
                },
                cx,
            ),
            render_menu_separator(theme),
            render_menu_item(
                "性能监控看板",
                Some("F12"),
                theme,
                |this, _, cx| {
                    let mut p = this.perf.get();
                    p.show = !p.show;
                    this.perf.set(p);
                    cx.notify();
                },
                cx,
            ),
        ],
    };

    div()
        .w(px(220.))
        .py_1()
        .px_1()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .rounded_md()
        .shadow_md()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(items)
        .into_any_element()
}

/// 渲染编辑区 / 侧边栏右键上下文菜单（复用菜单条目组件）。
pub(super) fn render_context_menu(
    kind: &ContextMenuKind,
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let items: Vec<gpui::AnyElement> = match kind {
        ContextMenuKind::Editor {
            in_table,
            has_selection,
            math_latex,
            in_code_block,
            image_block,
        } => {
            let mut v = vec![
                render_menu_item(
                    "剪切",
                    Some("Ctrl+X"),
                    theme,
                    |this, window, cx| this.cut(&Cut, window, cx),
                    cx,
                ),
                render_menu_item(
                    "复制",
                    Some("Ctrl+C"),
                    theme,
                    |this, window, cx| this.copy(&Copy, window, cx),
                    cx,
                ),
                render_menu_item(
                    "粘贴",
                    Some("Ctrl+V"),
                    theme,
                    |this, window, cx| this.paste(&Paste, window, cx),
                    cx,
                ),
                render_menu_item(
                    "全选",
                    Some("Ctrl+A"),
                    theme,
                    |this, _, cx| {
                        commands::select_all(&this.doc, &mut this.sel);
                        cx.notify();
                    },
                    cx,
                ),
                render_menu_separator(theme),
                render_menu_item(
                    "加粗",
                    Some("Ctrl+B"),
                    theme,
                    |this, window, cx| this.toggle_bold(&ToggleBold, window, cx),
                    cx,
                ),
                render_menu_item(
                    "斜体",
                    Some("Ctrl+I"),
                    theme,
                    |this, window, cx| this.toggle_italic(&ToggleItalic, window, cx),
                    cx,
                ),
                render_menu_item(
                    "行内代码",
                    Some("Ctrl+`"),
                    theme,
                    |this, window, cx| this.toggle_inline_code(&ToggleInlineCode, window, cx),
                    cx,
                ),
                render_menu_item(
                    "插入链接",
                    Some("Ctrl+L"),
                    theme,
                    |this, window, cx| this.insert_link_action(&InsertLink, window, cx),
                    cx,
                ),
                render_menu_item(
                    "插入代码块",
                    Some("Ctrl+Shift+C"),
                    theme,
                    |this, window, cx| this.insert_code_block_action(&InsertCodeBlock, window, cx),
                    cx,
                ),
                render_menu_item(
                    "插入表格",
                    None,
                    theme,
                    |this, window, cx| {
                        this.commit_mark();
                        let now = this.now();
                        commands::insert_text(
                            &mut this.doc,
                            &mut this.sel,
                            &mut this.history,
                            "| 标题 1 | 标题 2 | 标题 3 |\n| --- | --- | --- |\n| 内容 | 内容 | 内容 |\n",
                            now,
                        );
                        this.mark_dirty(cx);
                        this.schedule_autosave(cx);
                        this.sync_col();
                        window.invalidate_character_coordinates();
                        cx.notify();
                    },
                    cx,
                ),
            ];
            if let Some(latex) = math_latex {
                let latex = latex.clone();
                v.push(render_menu_item(
                    "复制 LaTeX 源码",
                    None,
                    theme,
                    move |this, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(latex.clone()));
                        this.set_note(Some("已复制 LaTeX 公式源码".into()), cx);
                    },
                    cx,
                ));
            }
            if let Some(code_idx) = *in_code_block {
                v.push(render_menu_separator(theme));
                v.push(render_menu_item(
                    "切换代码块语言…",
                    None,
                    theme,
                    move |this, _, cx| {
                        this.code_lang_picker = Some((code_idx, point(px(160.), px(140.))));
                        cx.notify();
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "开关代码块自动换行",
                    None,
                    theme,
                    |this, _, cx| {
                        this.toggle_code_wrap(cx);
                    },
                    cx,
                ));
            }
            if let Some((img_key, alt, url)) = image_block {
                let key = img_key.clone();
                let alt = alt.clone();
                let url = url.clone();
                v.push(render_menu_separator(theme));
                v.push(render_menu_item(
                    "放大预览图片",
                    None,
                    theme,
                    move |this, _, cx| {
                        this.open_image_lightbox_by_key(&key, &alt, &url, cx);
                    },
                    cx,
                ));
            }
            if *in_table {
                v.push(render_menu_separator(theme));
                v.push(render_menu_item(
                    "对齐整理表格",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_format, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：上方插入行",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_insert_row_above, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：下方插入行",
                    Some("Enter"),
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_insert_row_below, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：左侧插入列",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_insert_col_left, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：右侧插入列",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_insert_col_right, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：上移当前行",
                    Some("Alt+↑"),
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_move_row_up, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：下移当前行",
                    Some("Alt+↓"),
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_move_row_down, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：左移当前列",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_move_col_left, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：右移当前列",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_move_col_right, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：复制当前行",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_duplicate_row, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：清空当前单元格",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_clear_cell, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：删除当前行",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_delete_current_row, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：删除当前列",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_delete_current_col, window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_separator(theme));
                for (label, align) in [
                    ("表格：列左对齐", commands::TableAlignment::Left),
                    ("表格：列居中对齐", commands::TableAlignment::Center),
                    ("表格：列右对齐", commands::TableAlignment::Right),
                    ("表格：列默认对齐", commands::TableAlignment::None),
                ] {
                    v.push(render_menu_item(
                        label,
                        None,
                        theme,
                        move |this, window, cx| {
                            this.apply_table_alignment(align, window, cx);
                        },
                        cx,
                    ));
                }
                v.push(render_menu_separator(theme));
                v.push(render_menu_item(
                    "表格：复制整张表格",
                    None,
                    theme,
                    |this, window, cx| {
                        this.copy_current_table(window, cx);
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "表格：删除整张表格",
                    None,
                    theme,
                    |this, window, cx| {
                        this.apply_table_command(commands::table_delete_table, window, cx);
                    },
                    cx,
                ));
            }
            v.push(render_menu_separator(theme));
            v.push(render_menu_item(
                "AI 续写",
                Some("Ctrl+J"),
                theme,
                |this, window, cx| this.ai_continue_action(&AiContinue, window, cx),
                cx,
            ));
            v.push(render_menu_item(
                "AI 自定义指令…",
                Some("Ctrl+Shift+I"),
                theme,
                |this, window, cx| this.ai_custom_open_action(&AiCustomOpen, window, cx),
                cx,
            ));
            if *has_selection {
                v.push(render_menu_item(
                    "AI 润色",
                    Some("Ctrl+Shift+J"),
                    theme,
                    |this, window, cx| this.ai_polish_action(&AiPolish, window, cx),
                    cx,
                ));
                v.push(render_menu_item(
                    "AI 转为 LaTeX 公式",
                    None,
                    theme,
                    |this, _, cx| {
                        this.ai_custom_action(
                            "将选中内容转换为规范的 Markdown LaTeX 公式（$...$ 或 $$...$$）。",
                            true,
                            cx,
                        );
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "AI 转为 Markdown 表格",
                    None,
                    theme,
                    |this, _, cx| {
                        this.ai_custom_action(
                            "将选中内容整理成结构清晰的 GFM Markdown 表格。",
                            true,
                            cx,
                        );
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "AI 翻译为英文",
                    None,
                    theme,
                    |this, _, cx| {
                        this.ai_custom_action(
                            "Translate the selected text into natural idiomatic English.",
                            true,
                            cx,
                        );
                    },
                    cx,
                ));
                v.push(render_menu_item(
                    "AI 精简总结选区",
                    None,
                    theme,
                    |this, _, cx| {
                        this.ai_custom_action("Summarize the selected text concisely using bullet points in the same language.", true, cx);
                    },
                    cx,
                ));
            } else {
                v.push(render_menu_item(
                    "AI 总结全文要点",
                    None,
                    theme,
                    |this, _, cx| {
                        this.ai_custom_action("Summarize the document into a concise Markdown bulleted summary at the cursor in the same language.", false, cx);
                    },
                    cx,
                ));
            }
            v
        }
        ContextMenuKind::Tab { index } => {
            let idx = *index;
            vec![
                render_menu_item(
                    "关闭当前标签",
                    Some("Ctrl+W"),
                    theme,
                    move |this, _, cx| this.close_tab(idx, cx),
                    cx,
                ),
                render_menu_item(
                    "关闭其他标签",
                    None,
                    theme,
                    move |this, _, cx| this.close_other_tabs(idx, cx),
                    cx,
                ),
                render_menu_item(
                    "关闭右侧标签",
                    None,
                    theme,
                    move |this, _, cx| this.close_tabs_to_right(idx, cx),
                    cx,
                ),
            ]
        }
        ContextMenuKind::SidebarFile { path } => {
            let p_open = path.clone();
            let p_dup = path.clone();
            let p_ren = path.clone();
            let p_del = path.clone();
            vec![
                render_menu_item(
                    "打开文档",
                    None,
                    theme,
                    move |this, _, cx| this.open_recent(p_open.clone(), cx),
                    cx,
                ),
                render_menu_item(
                    "创建副本",
                    None,
                    theme,
                    move |this, _, cx| this.duplicate_workspace_file(&p_dup, cx),
                    cx,
                ),
                render_menu_item(
                    "重命名…",
                    None,
                    theme,
                    move |this, window, cx| this.begin_rename(p_ren.clone(), window, cx),
                    cx,
                ),
                render_menu_separator(theme),
                render_menu_item(
                    "删除文件",
                    None,
                    theme,
                    move |this, _, cx| this.delete_workspace_file(&p_del, cx),
                    cx,
                ),
            ]
        }
        ContextMenuKind::SidebarDir { path } => {
            let d_file = path.clone();
            let d_dir = path.clone();
            vec![
                render_menu_item(
                    "在此新建笔记",
                    None,
                    theme,
                    move |this, _, cx| this.new_workspace_file_in(&d_file, cx),
                    cx,
                ),
                render_menu_item(
                    "新建子文件夹",
                    None,
                    theme,
                    move |this, _, cx| this.new_workspace_folder_in(&d_dir, cx),
                    cx,
                ),
                render_menu_separator(theme),
                render_menu_item(
                    "刷新目录树",
                    None,
                    theme,
                    |this, _, cx| {
                        this.refresh_workspace();
                        cx.notify();
                    },
                    cx,
                ),
            ]
        }
    };

    div()
        .w(px(210.))
        .py_1()
        .px_1()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .rounded_md()
        .shadow_md()
        .flex()
        .flex_col()
        .gap_0p5()
        .children(items)
        .into_any_element()
}

/// 顶部菜单项按钮：支持激活态展示与 hover 自动切换。
pub(super) fn render_menu_button(
    category: MenuCategory,
    active_menu: Option<MenuCategory>,
    active_submenu: Option<SubMenuCategory>,
    recents: &[std::path::PathBuf],
    table_grid_hover: Option<(usize, usize)>,
    theme: &Theme,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let is_open = active_menu == Some(category);
    let theme_clone = *theme;
    let recents_clone = recents.to_vec();
    div()
        .relative()
        .child(
            div()
                .px_2()
                .py_1()
                .rounded_sm()
                .cursor_pointer()
                .text_xs()
                .bg(if is_open {
                    rgb(theme.body_bg)
                } else {
                    rgb(theme.surface)
                })
                .text_color(if is_open {
                    rgb(theme.fg)
                } else {
                    rgb(theme.muted)
                })
                .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.active_context_menu = None;
                        if this.active_menu == Some(category) {
                            this.active_menu = None;
                            this.active_submenu = None;
                        } else {
                            this.active_menu = Some(category);
                            this.active_submenu = None;
                        }
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.active_menu.is_some() && this.active_menu != Some(category) {
                        this.active_context_menu = None;
                        this.active_menu = Some(category);
                        this.active_submenu = None;
                        cx.notify();
                    }
                }))
                .child(category.label()),
        )
        .children(is_open.then(|| {
            deferred(
                anchored()
                    .anchor(Corner::TopLeft)
                    .offset(point(px(0.), px(28.)))
                    .child(render_menu_dropdown(
                        category,
                        active_submenu,
                        &recents_clone,
                        table_grid_hover,
                        &theme_clone,
                        cx,
                    )),
            )
            .with_priority(20)
        }))
        .into_any_element()
}

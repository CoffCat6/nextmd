//! Slash `/` 块命令菜单与全局命令面板（Command Palette）。

use super::*;

#[derive(Clone, Copy)]
pub(super) struct SlashItem {
    pub id: &'static str,
    pub icon: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub keywords: &'static str,
}

pub(super) const SLASH_ITEMS: &[SlashItem] = &[
    SlashItem {
        id: "h1",
        icon: "H1",
        title: "一级标题",
        subtitle: "# 大标题",
        keywords: "h1 heading 1 biaoti yiji",
    },
    SlashItem {
        id: "h2",
        icon: "H2",
        title: "二级标题",
        subtitle: "## 章节标题",
        keywords: "h2 heading 2 biaoti erji",
    },
    SlashItem {
        id: "h3",
        icon: "H3",
        title: "三级标题",
        subtitle: "### 小节标题",
        keywords: "h3 heading 3 biaoti sanji",
    },
    SlashItem {
        id: "bullet",
        icon: "•",
        title: "无序列表",
        subtitle: "- 列表项",
        keywords: "ul bullet list wuxu liebiao",
    },
    SlashItem {
        id: "ordered",
        icon: "1.",
        title: "有序列表",
        subtitle: "1. 编号列表项",
        keywords: "ol ordered list youxu bianhao",
    },
    SlashItem {
        id: "task",
        icon: "☑",
        title: "任务列表",
        subtitle: "- [ ] 待办事项",
        keywords: "todo task checkbox renwu daiban",
    },
    SlashItem {
        id: "quote",
        icon: "❝",
        title: "引用块",
        subtitle: "> 引用内容",
        keywords: "quote blockquote yinyong",
    },
    SlashItem {
        id: "callout_note",
        icon: "ℹ",
        title: "提示框（NOTE）",
        subtitle: "> [!NOTE] 提示说明",
        keywords: "callout note tip tishi",
    },
    SlashItem {
        id: "callout_warn",
        icon: "⚠",
        title: "警告框（WARNING）",
        subtitle: "> [!WARNING] 注意事项",
        keywords: "callout warning caution jinggao",
    },
    SlashItem {
        id: "math_block",
        icon: "∑",
        title: "块级数学公式",
        subtitle: "$$ LaTeX 公式 $$",
        keywords: "math latex formula gongshi shuxue",
    },
    SlashItem {
        id: "inline_math",
        icon: "$",
        title: "行内公式",
        subtitle: "$x^2$ 行内数学",
        keywords: "inline math latex hangnei gongshi",
    },
    SlashItem {
        id: "code",
        icon: "</>",
        title: "围栏代码块",
        subtitle: "```rust ... ```",
        keywords: "code block fence daima",
    },
    SlashItem {
        id: "image",
        // 用几何符号而不是表情：彩色表情字形在当前渲染栈下显示为空白
        icon: "▣",
        title: "图片",
        subtitle: "![alt](path) 插入图片",
        keywords: "image picture tupian photo",
    },
    SlashItem {
        id: "table",
        icon: "⊞",
        title: "插入 3×3 表格",
        subtitle: "| 列 1 | 列 2 | 列 3 |",
        keywords: "table grid biaoge",
    },
    SlashItem {
        id: "hr",
        icon: "—",
        title: "分割线",
        subtitle: "--- 水平分割线",
        keywords: "hr divider separator fengexian",
    },
];

pub(super) fn filter_slash_items(query: &str) -> Vec<&'static SlashItem> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return SLASH_ITEMS.iter().collect();
    }
    SLASH_ITEMS
        .iter()
        .filter(|item| {
            item.title.to_lowercase().contains(&q)
                || item.subtitle.to_lowercase().contains(&q)
                || item.keywords.to_lowercase().contains(&q)
                || item.id.to_lowercase().contains(&q)
        })
        .collect()
}

/// 返回 `(替换文本, 插入后光标相对替换起点的字节偏移)`。
pub(super) fn slash_snippet(id: &str) -> (&'static str, usize) {
    match id {
        "h1" => ("# ", 2),
        "h2" => ("## ", 3),
        "h3" => ("### ", 4),
        "bullet" => ("- ", 2),
        "ordered" => ("1. ", 3),
        "task" => ("- [ ] ", 6),
        "quote" => ("> ", 2),
        "callout_note" => ("> [!NOTE]\n> ", "> [!NOTE]\n> ".len()),
        "callout_warn" => ("> [!WARNING]\n> ", "> [!WARNING]\n> ".len()),
        "math_block" => ("$$\n\n$$", 3),
        "inline_math" => ("$$", 1),
        "code" => ("```rust\n\n```", "```rust\n".len()),
        "image" => ("![图片]()", "![".len()),
        "table" => ("| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n|  |  |  |", 2),
        "hr" => ("---\n\n", 5),
        _ => ("", 0),
    }
}

#[derive(Clone, Copy)]
pub(super) struct PaletteCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub category: &'static str,
    pub shortcut: &'static str,
    pub keywords: &'static str,
}

pub(super) const PALETTE_COMMANDS: &[PaletteCommand] = &[
    PaletteCommand {
        id: "quick_open",
        label: "快速切换文件",
        category: "导航",
        shortcut: "Ctrl+K",
        keywords: "quick open switch file",
    },
    PaletteCommand {
        id: "search",
        label: "文档内查找与替换",
        category: "编辑",
        shortcut: "Ctrl+F",
        keywords: "find search replace",
    },
    PaletteCommand {
        id: "workspace_search",
        label: "工作区全局全文搜索",
        category: "导航",
        shortcut: "Ctrl+Shift+F",
        keywords: "workspace global search grep",
    },
    PaletteCommand {
        id: "toggle_preview",
        label: "切换双栏实时预览",
        category: "视图",
        shortcut: "Ctrl+P",
        keywords: "preview split view",
    },
    PaletteCommand {
        id: "toggle_source",
        label: "切换纯源码 / 所见即所得",
        category: "视图",
        shortcut: "Ctrl+E",
        keywords: "source wysiwyg mode",
    },
    PaletteCommand {
        id: "toggle_code_wrap",
        label: "开关代码块自动换行",
        category: "视图",
        shortcut: "",
        keywords: "code wrap line break",
    },
    PaletteCommand {
        id: "toggle_sidebar",
        label: "显示 / 隐藏侧边栏",
        category: "视图",
        shortcut: "Ctrl+\\",
        keywords: "sidebar tree outline",
    },
    PaletteCommand {
        id: "goto_line",
        label: "跳转到指定行",
        category: "导航",
        shortcut: "Ctrl+G",
        keywords: "goto line jump 行号 tiaozhuan",
    },
    PaletteCommand {
        id: "zoom_in",
        label: "放大字号",
        category: "视图",
        shortcut: "Ctrl+=",
        keywords: "zoom in font bigger 字号 fangda",
    },
    PaletteCommand {
        id: "zoom_out",
        label: "缩小字号",
        category: "视图",
        shortcut: "Ctrl+-",
        keywords: "zoom out font smaller 字号 suoxiao",
    },
    PaletteCommand {
        id: "zoom_reset",
        label: "重置字号为默认",
        category: "视图",
        shortcut: "Ctrl+Shift+0",
        keywords: "zoom reset font default 字号 chongzhi",
    },
    PaletteCommand {
        id: "reopen_closed_tab",
        label: "恢复刚关闭的标签",
        category: "文件",
        shortcut: "Ctrl+Shift+T",
        keywords: "reopen closed tab restore 恢复标签",
    },
    PaletteCommand {
        id: "toggle_tags_panel",
        label: "打开标签面板（#tag）",
        category: "导航",
        shortcut: "",
        keywords: "tags 标签 biaoqian 面板",
    },
    PaletteCommand {
        id: "open_settings",
        label: "打开设置窗口",
        category: "视图",
        shortcut: "Ctrl+,",
        keywords: "settings preferences theme font",
    },
    PaletteCommand {
        id: "insert_math",
        label: "插入块级数学公式",
        category: "插入",
        shortcut: "Ctrl+Shift+M",
        keywords: "math latex formula equation",
    },
    PaletteCommand {
        id: "toggle_inline_math",
        label: "行内数学公式 ($...$)",
        category: "插入",
        shortcut: "Alt+M",
        keywords: "inline math latex formula dollar",
    },
    PaletteCommand {
        id: "insert_image",
        label: "插入本地图片…",
        category: "插入",
        shortcut: "",
        keywords: "image picture photo png jpg",
    },
    PaletteCommand {
        id: "insert_table",
        label: "插入 3×3 Markdown 表格",
        category: "插入",
        shortcut: "",
        keywords: "table grid",
    },
    PaletteCommand {
        id: "table_insert_row_above",
        label: "表格：上方插入行",
        category: "表格",
        shortcut: "",
        keywords: "table row insert above",
    },
    PaletteCommand {
        id: "table_insert_row_below",
        label: "表格：下方插入行",
        category: "表格",
        shortcut: "Enter",
        keywords: "table row insert below",
    },
    PaletteCommand {
        id: "table_insert_col_left",
        label: "表格：左侧插入列",
        category: "表格",
        shortcut: "",
        keywords: "table column insert left",
    },
    PaletteCommand {
        id: "table_insert_col_right",
        label: "表格：右侧插入列",
        category: "表格",
        shortcut: "",
        keywords: "table column insert right",
    },
    PaletteCommand {
        id: "table_move_row_up",
        label: "表格：上移当前行",
        category: "表格",
        shortcut: "Alt+↑",
        keywords: "table move row up",
    },
    PaletteCommand {
        id: "table_move_row_down",
        label: "表格：下移当前行",
        category: "表格",
        shortcut: "Alt+↓",
        keywords: "table move row down",
    },
    PaletteCommand {
        id: "table_move_col_left",
        label: "表格：左移当前列",
        category: "表格",
        shortcut: "",
        keywords: "table move column left",
    },
    PaletteCommand {
        id: "table_move_col_right",
        label: "表格：右移当前列",
        category: "表格",
        shortcut: "",
        keywords: "table move column right",
    },
    PaletteCommand {
        id: "table_duplicate_row",
        label: "表格：复制当前行",
        category: "表格",
        shortcut: "",
        keywords: "table duplicate row",
    },
    PaletteCommand {
        id: "table_clear_cell",
        label: "表格：清空当前单元格",
        category: "表格",
        shortcut: "",
        keywords: "table clear cell",
    },
    PaletteCommand {
        id: "table_delete_row",
        label: "表格：删除当前行",
        category: "表格",
        shortcut: "",
        keywords: "table delete row",
    },
    PaletteCommand {
        id: "table_delete_col",
        label: "表格：删除当前列",
        category: "表格",
        shortcut: "",
        keywords: "table delete column",
    },
    PaletteCommand {
        id: "table_format",
        label: "表格：对齐整理源码",
        category: "表格",
        shortcut: "",
        keywords: "table format align pretty",
    },
    PaletteCommand {
        id: "table_copy",
        label: "表格：复制整张表格",
        category: "表格",
        shortcut: "",
        keywords: "table copy markdown",
    },
    PaletteCommand {
        id: "table_delete",
        label: "表格：删除整张表格",
        category: "表格",
        shortcut: "",
        keywords: "table delete remove",
    },
    PaletteCommand {
        id: "insert_code",
        label: "插入围栏代码块",
        category: "插入",
        shortcut: "Ctrl+Shift+C",
        keywords: "code fence block",
    },
    PaletteCommand {
        id: "insert_link",
        label: "插入超链接",
        category: "插入",
        shortcut: "Ctrl+L",
        keywords: "link url",
    },
    PaletteCommand {
        id: "ai_continue",
        label: "AI 续写（Ghost Text）",
        category: "AI",
        shortcut: "Ctrl+J",
        keywords: "ai continue write",
    },
    PaletteCommand {
        id: "ai_polish",
        label: "AI 选区润色",
        category: "AI",
        shortcut: "Ctrl+Shift+J",
        keywords: "ai polish rewrite",
    },
    PaletteCommand {
        id: "ai_custom",
        label: "AI 自定义指令（转换/翻译/公式）",
        category: "AI",
        shortcut: "Ctrl+Shift+I",
        keywords: "ai custom prompt translate latex table",
    },
    PaletteCommand {
        id: "export_html",
        label: "导出为 HTML",
        category: "导出",
        shortcut: "Ctrl+Shift+E",
        keywords: "export html",
    },
    PaletteCommand {
        id: "export_pdf",
        label: "导出为 PDF",
        category: "导出",
        shortcut: "Ctrl+Shift+P",
        keywords: "export pdf typst",
    },
    PaletteCommand {
        id: "export_docx",
        label: "导出为 Word (.docx)",
        category: "导出",
        shortcut: "Ctrl+Shift+D",
        keywords: "export docx word",
    },
    PaletteCommand {
        id: "export_options",
        label: "导出设置与定制（HTML / PDF / DOCX）",
        category: "导出",
        shortcut: "",
        keywords: "export options settings pdf paper margin toc",
    },
    PaletteCommand {
        id: "save",
        label: "保存当前文档",
        category: "文件",
        shortcut: "Ctrl+S",
        keywords: "save",
    },
    PaletteCommand {
        id: "new_doc",
        label: "新建空白文档",
        category: "文件",
        shortcut: "Ctrl+N",
        keywords: "new file",
    },
    PaletteCommand {
        id: "open_folder",
        label: "打开工作区文件夹",
        category: "文件",
        shortcut: "Ctrl+Shift+O",
        keywords: "workspace folder",
    },
];

pub(super) fn filter_palette_commands(query: &str) -> Vec<&'static PaletteCommand> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return PALETTE_COMMANDS.iter().collect();
    }
    PALETTE_COMMANDS
        .iter()
        .filter(|cmd| {
            cmd.label.to_lowercase().contains(&q)
                || cmd.category.to_lowercase().contains(&q)
                || cmd.shortcut.to_lowercase().contains(&q)
                || cmd.keywords.to_lowercase().contains(&q)
                || cmd.id.to_lowercase().contains(&q)
        })
        .collect()
}

pub(super) fn render_slash_menu(
    theme: &Theme,
    items: &[&'static SlashItem],
    selected: usize,
    anchor: Point<Pixels>,
    scroll_handle: &gpui::ScrollHandle,
    scrollbar: &crate::scrollbar::ScrollbarState,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let selected_idx = if items.is_empty() {
        0
    } else {
        selected.min(items.len() - 1)
    };
    deferred(
        anchored().anchor(Corner::TopLeft).position(anchor).child(
            div()
                .w(px(268.))
                .p_1p5()
                .rounded_lg()
                .bg(rgb(theme.surface))
                .border_1()
                .border_color(rgb(theme.overlay))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_0p5()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px_2()
                        .py_0p5()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child("插入块（↑/↓ 选择 · Enter 确认 · Esc 取消）"),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .max_h(px(290.))
                        .child(
                            div()
                                .id("slash-menu-scroll")
                                .w_full()
                                .max_h(px(290.))
                                .overflow_y_scroll()
                                .track_scroll(scroll_handle)
                                .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(if items.is_empty() {
                                    vec![
                                        div()
                                            .px_2p5()
                                            .py_2()
                                            .text_xs()
                                            .text_color(rgb(theme.muted))
                                            .child("无匹配的块命令")
                                            .into_any_element(),
                                    ]
                                } else {
                                    items
                                        .iter()
                                        .enumerate()
                                        .map(|(idx, item)| {
                                            let active = idx == selected_idx;
                                            let id = item.id;
                                            div()
                                                .px_2()
                                                .py_1()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .flex()
                                                .flex_row()
                                                .items_center()
                                                .gap_2()
                                                .bg(rgb(if active {
                                                    theme.overlay
                                                } else {
                                                    theme.surface
                                                }))
                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.apply_slash_item(id, window, cx);
                                                    }),
                                                )
                                                .child(
                                                    div()
                                                        .w(px(24.))
                                                        .h(px(22.))
                                                        .rounded_sm()
                                                        .bg(rgb(theme.body_bg))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .text_xs()
                                                        .text_color(rgb(theme.blue))
                                                        .child(item.icon),
                                                )
                                                .child(
                                                    div()
                                                        .flex_1()
                                                        .flex()
                                                        .flex_col()
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(theme.fg))
                                                                .child(item.title),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(theme.muted))
                                                                .child(item.subtitle),
                                                        ),
                                                )
                                                .into_any_element()
                                        })
                                        .collect()
                                }),
                        )
                        .child(crate::scrollbar::Scrollbar::vertical(
                            scroll_handle.clone(),
                            scrollbar.clone(),
                            theme,
                        )),
                ),
        ),
    )
    .with_priority(45)
    .into_any_element()
}

pub(super) fn render_command_palette(
    theme: &Theme,
    input: &Entity<TextInput>,
    commands_list: &[&'static PaletteCommand],
    selected: usize,
    scroll_handle: &gpui::ScrollHandle,
    scrollbar: &crate::scrollbar::ScrollbarState,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let selected_idx = if commands_list.is_empty() {
        0
    } else {
        selected.min(commands_list.len() - 1)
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
                    this.command_palette = false;
                    window.focus(&this.focus.clone());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(500.))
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
                        let count = this.command_palette_candidates(cx).len();
                        if count == 0 {
                            return;
                        }
                        match event.keystroke.key.as_str() {
                            "down" => {
                                this.command_palette_selected =
                                    (this.command_palette_selected + 1) % count;
                                this.popup_scroll_handle
                                    .scroll_to_item(this.command_palette_selected);
                                cx.notify();
                            }
                            "up" => {
                                this.command_palette_selected =
                                    if this.command_palette_selected == 0 {
                                        count - 1
                                    } else {
                                        this.command_palette_selected - 1
                                    };
                                this.popup_scroll_handle
                                    .scroll_to_item(this.command_palette_selected);
                                cx.notify();
                            }
                            _ => {}
                        }
                    }))
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.muted))
                            .child("命令面板（↑/↓ 选择 · Enter 执行 · Esc 取消）"),
                    )
                    .child(input.clone())
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .max_h(px(320.))
                            .child(
                                div()
                                    .id("command-palette-list-scroll")
                                    .w_full()
                                    .max_h(px(320.))
                                    .overflow_y_scroll()
                                    .track_scroll(scroll_handle)
                                    .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                        cx.stop_propagation();
                                        cx.notify();
                                    }))
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .children(if commands_list.is_empty() {
                                        vec![
                                            div()
                                                .px_2()
                                                .py_2()
                                                .text_sm()
                                                .text_color(rgb(theme.muted))
                                                .child("没有匹配的命令")
                                                .into_any_element(),
                                        ]
                                    } else {
                                        commands_list
                                            .iter()
                                            .enumerate()
                                            .map(|(idx, cmd)| {
                                                let active = idx == selected_idx;
                                                let id = cmd.id;
                                                div()
                                                    .px_2p5()
                                                    .py_1p5()
                                                    .rounded_md()
                                                    .cursor_pointer()
                                                    .flex()
                                                    .flex_row()
                                                    .items_center()
                                                    .justify_between()
                                                    .bg(rgb(if active {
                                                        theme.overlay
                                                    } else {
                                                        theme.surface
                                                    }))
                                                    .hover(|s| s.bg(rgb(theme.overlay)))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(move |this, _, window, cx| {
                                                            this.command_palette = false;
                                                            this.execute_palette_command(
                                                                id,
                                                                Some(window),
                                                                cx,
                                                            );
                                                            cx.notify();
                                                        }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .flex_row()
                                                            .items_center()
                                                            .gap_2()
                                                            .child(
                                                                div()
                                                                    .px_1p5()
                                                                    .py_0p5()
                                                                    .rounded_sm()
                                                                    .bg(rgb(theme.body_bg))
                                                                    .text_xs()
                                                                    .text_color(rgb(theme.muted))
                                                                    .child(cmd.category),
                                                            )
                                                            .child(
                                                                div()
                                                                    .text_sm()
                                                                    .text_color(rgb(theme.fg))
                                                                    .child(cmd.label),
                                                            ),
                                                    )
                                                    .children((!cmd.shortcut.is_empty()).then(
                                                        || {
                                                            div()
                                                                .text_xs()
                                                                .text_color(rgb(theme.muted))
                                                                .child(cmd.shortcut)
                                                        },
                                                    ))
                                                    .into_any_element()
                                            })
                                            .collect()
                                    }),
                            )
                            .child(crate::scrollbar::Scrollbar::vertical(
                                scroll_handle.clone(),
                                scrollbar.clone(),
                                theme,
                            )),
                    ),
            ),
    )
    .with_priority(56)
    .into_any_element()
}

/// `[[Wiki 双链]]` 自动补全浮层。
pub(super) fn render_wiki_menu(
    theme: &Theme,
    candidates: &[String],
    selected: usize,
    anchor: Point<Pixels>,
    scroll_handle: &gpui::ScrollHandle,
    scrollbar: &crate::scrollbar::ScrollbarState,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let selected_idx = if candidates.is_empty() {
        0
    } else {
        selected.min(candidates.len() - 1)
    };
    deferred(
        anchored().anchor(Corner::TopLeft).position(anchor).child(
            div()
                .w(px(260.))
                .p_1p5()
                .rounded_lg()
                .bg(rgb(theme.surface))
                .border_1()
                .border_color(rgb(theme.overlay))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_0p5()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .px_2()
                        .py_0p5()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child("引用工作区笔记（↑/↓ · Enter 补全）"),
                )
                .child(
                    div()
                        .relative()
                        .w_full()
                        .max_h(px(230.))
                        .child(
                            div()
                                .id("wiki-menu-scroll")
                                .w_full()
                                .max_h(px(230.))
                                .overflow_y_scroll()
                                .track_scroll(scroll_handle)
                                .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                                .flex()
                                .flex_col()
                                .gap_0p5()
                                .children(if candidates.is_empty() {
                                    vec![
                                        div()
                                            .px_2p5()
                                            .py_1p5()
                                            .text_xs()
                                            .text_color(rgb(theme.muted))
                                            .child("没有匹配的笔记文件")
                                            .into_any_element(),
                                    ]
                                } else {
                                    candidates
                                        .iter()
                                        .enumerate()
                                        .map(|(idx, stem)| {
                                            let active = idx == selected_idx;
                                            let chosen = stem.clone();
                                            div()
                                                .px_2p5()
                                                .py_1()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .text_xs()
                                                .bg(rgb(if active {
                                                    theme.overlay
                                                } else {
                                                    theme.surface
                                                }))
                                                .text_color(rgb(theme.fg))
                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(move |this, _, window, cx| {
                                                        this.apply_wiki_item(
                                                            &chosen,
                                                            Some(window),
                                                            cx,
                                                        );
                                                    }),
                                                )
                                                .child(format!("[[{stem}]]"))
                                                .into_any_element()
                                        })
                                        .collect()
                                }),
                        )
                        .child(crate::scrollbar::Scrollbar::vertical(
                            scroll_handle.clone(),
                            scrollbar.clone(),
                            theme,
                        )),
                ),
        ),
    )
    .with_priority(46)
    .into_any_element()
}

pub(super) const CODE_LANGUAGES: &[&str] = &[
    "rust",
    "python",
    "typescript",
    "javascript",
    "bash",
    "json",
    "toml",
    "sql",
    "go",
    "cpp",
    "html",
    "css",
    "markdown",
    "latex",
    "text",
];

/// 代码块语言快速选择浮层。
pub(super) fn render_code_lang_picker(
    theme: &Theme,
    block_index: usize,
    anchor: Point<Pixels>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    deferred(
        anchored().anchor(Corner::TopLeft).position(anchor).child(
            div()
                .w(px(210.))
                .p_2()
                .rounded_lg()
                .bg(rgb(theme.surface))
                .border_1()
                .border_color(rgb(theme.overlay))
                .shadow_lg()
                .flex()
                .flex_col()
                .gap_1p5()
                .occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child("选择代码块语言"),
                )
                .child(div().flex().flex_row().flex_wrap().gap_1().children(
                    CODE_LANGUAGES.iter().map(|&lang| {
                        div()
                            .px_2()
                            .py_0p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_xs()
                            .bg(rgb(theme.body_bg))
                            .text_color(rgb(theme.fg))
                            .hover(|s| s.bg(rgb(theme.overlay)).text_color(rgb(theme.blue)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, window, cx| {
                                    this.set_code_block_lang(block_index, lang, window, cx);
                                }),
                            )
                            .child(lang)
                    }),
                )),
        ),
    )
    .with_priority(48)
    .into_any_element()
}

/// 图片全屏 Lightbox 放大查看模态框。
pub(super) fn render_image_lightbox(
    theme: &Theme,
    lightbox: &LightboxImage,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let max_w = 920.0f32;
    let max_h = 620.0f32;
    let sw = lightbox.src_w.max(1) as f32;
    let sh = lightbox.src_h.max(1) as f32;
    let scale = (max_w / sw).min(max_h / sh).min(2.0);
    let disp_w = (sw * scale).max(80.0);
    let disp_h = (sh * scale).max(80.0);
    let path_for_copy = lightbox.url.clone();

    deferred(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(rgba(0x000000c8))
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.lightbox_image = None;
                    window.focus(&this.focus.clone());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        gpui::img(lightbox.image.clone())
                            .w(px(disp_w))
                            .h(px(disp_h))
                            .rounded_md(),
                    )
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .gap_4()
                            .child(
                                div()
                                    .flex_1()
                                    .text_xs()
                                    .text_color(rgb(theme.muted))
                                    .truncate()
                                    .child(format!(
                                        "{}（{}×{}）— {}",
                                        if lightbox.alt.is_empty() {
                                            "图片"
                                        } else {
                                            lightbox.alt.as_str()
                                        },
                                        lightbox.src_w,
                                        lightbox.src_h,
                                        lightbox.url
                                    )),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_xs()
                                            .bg(rgb(theme.body_bg))
                                            .text_color(rgb(theme.fg))
                                            .hover(|s| s.bg(rgb(theme.overlay)))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(move |this, _, _, cx| {
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            path_for_copy.clone(),
                                                        ),
                                                    );
                                                    this.set_note(
                                                        Some("已复制图片路径".into()),
                                                        cx,
                                                    );
                                                }),
                                            )
                                            .child("复制路径"),
                                    )
                                    .child(
                                        div()
                                            .px_2p5()
                                            .py_1()
                                            .rounded_md()
                                            .cursor_pointer()
                                            .text_xs()
                                            .bg(rgb(theme.blue))
                                            .text_color(rgb(0xffffff))
                                            .on_mouse_down(
                                                MouseButton::Left,
                                                cx.listener(|this, _, window, cx| {
                                                    this.lightbox_image = None;
                                                    window.focus(&this.focus.clone());
                                                    cx.notify();
                                                }),
                                            )
                                            .child("关闭 (Esc)"),
                                    ),
                            ),
                    ),
            ),
    )
    .with_priority(60)
    .into_any_element()
}

pub(super) const AI_PRESETS: &[(&str, &str)] = &[
    (
        "转为 LaTeX 公式",
        "将给定描述或内容转换为规范的 Markdown LaTeX 数学公式（优先使用 $...$ 或 $$...$$），直接输出公式与必要符号。",
    ),
    (
        "转为 Markdown 表格",
        "将以下内容整理成结构清晰的 GFM Markdown 表格，直接输出表格。",
    ),
    (
        "英译中",
        "将以下内容准确自然地翻译为简体中文，保留 Markdown 排版格式。",
    ),
    (
        "中译英",
        "Translate the following content into natural idiomatic English while preserving Markdown formatting.",
    ),
    (
        "提炼 3 条要点",
        "提炼以下内容的核心观点，输出为 3 条简洁的 Markdown 无序列表。",
    ),
    (
        "精简润色",
        "精简冗余表述，保持原意并提升书面表达流畅度，保留 Markdown 排版。",
    ),
];

/// AI 行内自定义指令与快捷预设浮层（结果通过流式 Ghost Text 呈现在光标处）。
pub(super) fn render_ai_prompt_modal(
    theme: &Theme,
    input: &Entity<TextInput>,
    has_selection: bool,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let scope = if has_selection {
        "作用范围：当前选区（生成后按 Tab 替换）"
    } else {
        "作用范围：光标前上下文（生成后按 Tab 插入）"
    };
    deferred(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(88.))
            .bg(rgba(theme.modal_backdrop))
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.ai_prompt_open = false;
                    window.focus(&this.focus.clone());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(520.))
                    .p_3()
                    .rounded_lg()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(gpui::FontWeight(600.))
                                    .text_color(rgb(theme.fg))
                                    .child("✨ AI 自定义指令"),
                            )
                            .child(div().text_xs().text_color(rgb(theme.blue)).child(scope)),
                    )
                    .child(input.clone())
                    .child(div().flex().flex_row().flex_wrap().gap_1p5().children(
                        AI_PRESETS.iter().map(|&(label, prompt)| {
                            div()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .bg(rgb(theme.body_bg))
                                .text_color(rgb(theme.fg))
                                .border_1()
                                .border_color(rgb(theme.overlay))
                                .hover(|s| s.bg(rgb(theme.overlay)).border_color(rgb(theme.blue)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, window, cx| {
                                        this.submit_ai_custom_instruction(prompt, Some(window), cx);
                                    }),
                                )
                                .child(label)
                        }),
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.muted))
                                    .hover(|s| s.text_color(rgb(theme.fg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.ai_prompt_open = false;
                                            window.focus(&this.focus.clone());
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消 (Esc)"),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(rgb(theme.blue))
                                    .text_color(rgb(0xffffff))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            let instr = this.ai_prompt_input.read(cx).content();
                                            this.submit_ai_custom_instruction(
                                                &instr,
                                                Some(window),
                                                cx,
                                            );
                                        }),
                                    )
                                    .child("生成 (Enter)"),
                            ),
                    ),
            ),
    )
    .with_priority(57)
    .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExportFormat {
    Html,
    Pdf,
    Docx,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct ExportDialogState {
    pub(super) format: ExportFormat,
    pub(super) html_include_toc: bool,
    pub(super) html_light_only: bool,
    pub(super) pdf_paper: &'static str,
    pub(super) pdf_margin_cm: f32,
    pub(super) pdf_font_pt: f32,
    pub(super) pdf_page_numbers: bool,
}

impl Default for ExportDialogState {
    fn default() -> Self {
        Self {
            format: ExportFormat::Pdf,
            html_include_toc: true,
            html_light_only: false,
            pdf_paper: "a4",
            pdf_margin_cm: 2.0,
            pdf_font_pt: 11.0,
            pdf_page_numbers: true,
        }
    }
}

/// 导出参数定制弹窗（HTML 目录/打印主题、PDF 纸张/页边距/字号/页码、DOCX 快捷导出）。
pub(super) fn render_export_dialog(
    theme: &Theme,
    state: ExportDialogState,
    html_custom_css_input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    fn chip(
        theme: &Theme,
        label: &'static str,
        active: bool,
        on_click: impl Fn(&mut BlockPrototype, &mut Window, &mut Context<BlockPrototype>) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        div()
            .px_2p5()
            .py_1()
            .rounded_sm()
            .cursor_pointer()
            .text_xs()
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
                rgb(theme.fg)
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

    let options_body: Vec<gpui::AnyElement> = match state.format {
        ExportFormat::Html => vec![
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .gap_2()
                .child(chip(
                    theme,
                    if state.html_include_toc {
                        "☑ 自动生成目录"
                    } else {
                        "☐ 自动生成目录"
                    },
                    state.html_include_toc,
                    |this, _, _| {
                        this.export_dialog_state.html_include_toc =
                            !this.export_dialog_state.html_include_toc;
                    },
                    cx,
                ))
                .child(chip(
                    theme,
                    if state.html_light_only {
                        "☑ 强制亮色打印风格"
                    } else {
                        "☐ 强制亮色打印风格"
                    },
                    state.html_light_only,
                    |this, _, _| {
                        this.export_dialog_state.html_light_only =
                            !this.export_dialog_state.html_light_only;
                    },
                    cx,
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child("自定义 CSS（可选）"),
                )
                .child(html_custom_css_input.clone())
                .into_any_element(),
        ],
        ExportFormat::Pdf => vec![
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().w(px(64.)).text_xs().text_color(rgb(theme.muted)).child("纸张尺寸"))
                .child(chip(
                    theme,
                    "A4",
                    state.pdf_paper == "a4",
                    |this, _, _| this.export_dialog_state.pdf_paper = "a4",
                    cx,
                ))
                .child(chip(
                    theme,
                    "US Letter",
                    state.pdf_paper == "us-letter",
                    |this, _, _| this.export_dialog_state.pdf_paper = "us-letter",
                    cx,
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().w(px(64.)).text_xs().text_color(rgb(theme.muted)).child("页边距"))
                .child(chip(
                    theme,
                    "紧凑 1.5cm",
                    (state.pdf_margin_cm - 1.5).abs() < 0.05,
                    |this, _, _| this.export_dialog_state.pdf_margin_cm = 1.5,
                    cx,
                ))
                .child(chip(
                    theme,
                    "标准 2.0cm",
                    (state.pdf_margin_cm - 2.0).abs() < 0.05,
                    |this, _, _| this.export_dialog_state.pdf_margin_cm = 2.0,
                    cx,
                ))
                .child(chip(
                    theme,
                    "宽松 2.5cm",
                    (state.pdf_margin_cm - 2.5).abs() < 0.05,
                    |this, _, _| this.export_dialog_state.pdf_margin_cm = 2.5,
                    cx,
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(div().w(px(64.)).text_xs().text_color(rgb(theme.muted)).child("正文字号"))
                .child(chip(
                    theme,
                    "10pt",
                    (state.pdf_font_pt - 10.0).abs() < 0.1,
                    |this, _, _| this.export_dialog_state.pdf_font_pt = 10.0,
                    cx,
                ))
                .child(chip(
                    theme,
                    "11pt",
                    (state.pdf_font_pt - 11.0).abs() < 0.1,
                    |this, _, _| this.export_dialog_state.pdf_font_pt = 11.0,
                    cx,
                ))
                .child(chip(
                    theme,
                    "12pt",
                    (state.pdf_font_pt - 12.0).abs() < 0.1,
                    |this, _, _| this.export_dialog_state.pdf_font_pt = 12.0,
                    cx,
                ))
                .into_any_element(),
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_2()
                .child(chip(
                    theme,
                    if state.pdf_page_numbers {
                        "☑ 显示底部页码 (1 / N)"
                    } else {
                        "☐ 显示底部页码 (1 / N)"
                    },
                    state.pdf_page_numbers,
                    |this, _, _| {
                        this.export_dialog_state.pdf_page_numbers =
                            !this.export_dialog_state.pdf_page_numbers;
                    },
                    cx,
                ))
                .into_any_element(),
        ],
        ExportFormat::Docx => vec![
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("Word (.docx) 导出将保留标题层级、Callout 提示框、表格、任务列表、引用块、代码块、高清公式图片与本地图片。")
                .into_any_element(),
        ],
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
                cx.listener(|this, _, window, cx| {
                    this.export_dialog_open = false;
                    window.focus(&this.focus.clone());
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(460.))
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .text_base()
                            .font_weight(gpui::FontWeight(600.))
                            .text_color(rgb(theme.fg))
                            .child("导出文档选项"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_2()
                            .child(chip(
                                theme,
                                "HTML 网页",
                                state.format == ExportFormat::Html,
                                |this, _, _| this.export_dialog_state.format = ExportFormat::Html,
                                cx,
                            ))
                            .child(chip(
                                theme,
                                "PDF 文档",
                                state.format == ExportFormat::Pdf,
                                |this, _, _| this.export_dialog_state.format = ExportFormat::Pdf,
                                cx,
                            ))
                            .child(chip(
                                theme,
                                "Word (.docx)",
                                state.format == ExportFormat::Docx,
                                |this, _, _| this.export_dialog_state.format = ExportFormat::Docx,
                                cx,
                            )),
                    )
                    .child(
                        div()
                            .p_2p5()
                            .rounded_md()
                            .bg(rgb(theme.body_bg))
                            .flex()
                            .flex_col()
                            .gap_2()
                            .children(options_body),
                    )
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
                                    .text_xs()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.muted))
                                    .hover(|s| s.text_color(rgb(theme.fg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.export_dialog_open = false;
                                            window.focus(&this.focus.clone());
                                            cx.notify();
                                        }),
                                    )
                                    .child("取消 (Esc)"),
                            )
                            .child(
                                div()
                                    .px_3()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(rgb(theme.blue))
                                    .text_color(rgb(0xffffff))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.confirm_export_dialog(Some(window), cx);
                                        }),
                                    )
                                    .child("立即导出"),
                            ),
                    ),
            ),
    )
    .with_priority(58)
    .into_any_element()
}

/// `Ctrl+G` 跳转到行：极简单输入框浮层（`42` 或 `42:8`，Enter 确认 / Esc 取消）。
pub(super) fn render_goto_line_dialog(
    theme: &Theme,
    input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    deferred(
        div()
            .absolute()
            .inset_0()
            .flex()
            .items_start()
            .justify_center()
            .pt(px(96.))
            .bg(rgba(theme.modal_backdrop))
            .occlude()
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.cancel_goto_line(window, cx);
                }),
            )
            .child(
                div()
                    .w(px(380.))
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
                    .child(
                        div()
                            .text_sm()
                            .font_weight(gpui::FontWeight(600.))
                            .text_color(rgb(theme.fg))
                            .child("跳转到行"),
                    )
                    .child(input.clone())
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.muted))
                            .child("输入行号，或「行:列」（如 42:8）· Enter 跳转 · Esc 取消"),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.fg))
                                    .border_1()
                                    .border_color(rgb(theme.overlay))
                                    .hover(|s| s.border_color(rgb(theme.blue)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.cancel_goto_line(window, cx);
                                        }),
                                    )
                                    .child("取消"),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(rgb(theme.blue))
                                    .text_color(rgb(theme.bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, window, cx| {
                                            this.submit_goto_line(window, cx);
                                        }),
                                    )
                                    .child("跳转"),
                            ),
                    ),
            ),
    )
    .with_priority(59)
    .into_any_element()
}

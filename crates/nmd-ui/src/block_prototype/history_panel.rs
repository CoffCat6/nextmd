//! 侧栏「历史」页：当前文档的本地历史。
//!
//! 留底与读取都在 app 层（磁盘 I/O 不进编辑器）：这里只负责发请求（[`EditorEvent`]）
//! 与展示（列表、预览、操作按钮），结果由 app 层通过
//! [`BlockPrototype::set_history_entries`] 与 [`BlockPrototype::show_history_version`]
//! 送回。「恢复此版本」是一条可撤销的编辑，恢复之前先给当前内容留底。

use super::*;
use nmd_engine::{CommandKind, Selection, commands};

use super::view::side_button;

/// 预览框最多显示的行数。
const PREVIEW_LINES: usize = 24;

/// 画「历史」页需要的数据。
pub(super) struct HistoryPanel<'a> {
    pub path: Option<PathBuf>,
    pub entries: &'a [HistoryEntry],
    pub preview: Option<&'a HistoryVersion>,
    /// 预览正文用的等宽字体。
    pub mono_font: &'a str,
}

pub(super) fn history_view(
    theme: &Theme,
    panel: &HistoryPanel,
    cx: &mut Context<BlockPrototype>,
) -> AnyElement {
    /// 一行灰字提示。
    fn hint(theme: &Theme, text: &'static str, selector: &'static str) -> AnyElement {
        div()
            .debug_selector(move || selector.to_string())
            .p_3()
            .text_xs()
            .text_color(rgb(theme.muted))
            .child(text)
            .into_any_element()
    }

    let mut column: Vec<AnyElement> = Vec::new();

    // 标题行：份数 + 清空
    column.push(
        div()
            .debug_selector(|| "history-head".to_string())
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap_1()
            .px_1()
            .pb_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(if panel.path.is_some() {
                        format!("本地历史 · {} 份", panel.entries.len())
                    } else {
                        "本地历史".to_string()
                    }),
            )
            .child(side_button(
                theme,
                crate::locale::tr("清空", "Clear"),
                "history-clear",
                false,
                !panel.entries.is_empty(),
                |this, _, cx| this.clear_history(cx),
                cx,
            ))
            .into_any_element(),
    );
    if panel.path.is_none() {
        column.push(hint(
            theme,
            crate::locale::tr(
                "保存文档之后开始记录本地历史。",
                "Save the document to start keeping local history.",
            ),
            "history-untitled",
        ));
    } else if panel.entries.is_empty() {
        column.push(hint(
            theme,
            crate::locale::tr(
                "还没有历史版本。保存、跨文件替换、载入外部修改时会自动留底。",
                "No versions yet. Saving, replacing across files, or reloading from disk creates one.",
            ),
            "history-empty",
        ));
    }

    // 正在预览的版本：开头若干行 + 操作按钮
    if let Some(version) = panel.preview {
        let total = version.content.lines().count();
        let mut text = div()
            .debug_selector(|| "history-preview".to_string())
            .flex()
            .flex_col()
            .gap_0p5()
            .p_2()
            .rounded_md()
            .bg(rgb(theme.body_bg))
            .border_1()
            .border_color(rgb(theme.overlay))
            .font_family(panel.mono_font.to_string());
        for line in version.content.lines().take(PREVIEW_LINES) {
            text = text.child(div().text_xs().text_color(rgb(theme.fg)).child(
                if line.is_empty() {
                    " ".to_string()
                } else {
                    line.to_string()
                },
            ));
        }
        if total > PREVIEW_LINES {
            text = text.child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(format!("…… 共 {total} 行")),
            );
        }
        column.push(text.into_any_element());
        column.push(
            div()
                .debug_selector(|| "history-actions".to_string())
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .px_1()
                .py_1()
                .child(side_button(
                    theme,
                    crate::locale::tr("恢复此版本", "Restore"),
                    "history-restore",
                    true,
                    true,
                    |this, _, cx| this.restore_history_version(cx),
                    cx,
                ))
                .child(side_button(
                    theme,
                    crate::locale::tr("另存为", "Save As"),
                    "history-save-as",
                    false,
                    true,
                    |this, _, cx| this.save_history_version_as(cx),
                    cx,
                ))
                .child(side_button(
                    theme,
                    crate::locale::tr("删除", "Delete"),
                    "history-delete",
                    false,
                    true,
                    |this, _, cx| this.delete_history_version(cx),
                    cx,
                ))
                .into_any_element(),
        );
    }

    // 列表：最新在前
    for (index, entry) in panel.entries.iter().enumerate() {
        column.push(entry_row(
            theme,
            index,
            entry,
            panel.preview.is_some_and(|preview| preview.id == entry.id),
            cx,
        ));
    }

    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .children(column)
        .into_any_element()
}

/// 一条历史：时间、来源、大小，下面带一行正文开头。
fn entry_row(
    theme: &Theme,
    index: usize,
    entry: &HistoryEntry,
    selected: bool,
    cx: &mut Context<BlockPrototype>,
) -> AnyElement {
    let id = entry.id.clone();
    let title = entry
        .preview
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("")
        .to_string();
    div()
        .debug_selector(move || format!("history-entry-{index}"))
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .flex()
        .flex_col()
        .gap_0p5()
        .bg(rgb(if selected {
            theme.body_bg
        } else {
            theme.surface
        }))
        .hover(|style| style.bg(rgb(theme.body_bg)))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _, _, cx| this.open_history_version(&id, cx)),
        )
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.fg))
                        .child(entry.when.clone()),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child(entry.source.label()),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(theme.muted))
                        .child(size_label(entry.bytes)),
                ),
        )
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .truncate()
                .child(title),
        )
        .into_any_element()
}

fn size_label(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1_048_575 => format!("{:.1} KB", bytes as f64 / 1024.),
        _ => format!("{:.1} MB", bytes as f64 / 1_048_576.),
    }
}

impl BlockPrototype {
    /// 切到「历史」页并向 app 层要当前文档的列表。
    pub(super) fn open_history_tab(&mut self, cx: &mut Context<Self>) {
        self.sidebar_tab = SidebarTab::History;
        self.refresh_history(cx);
        cx.notify();
    }

    /// 向 app 层要当前文档的历史列表。换了文档时先清掉上一个文档的条目。
    pub(super) fn refresh_history(&mut self, cx: &mut Context<Self>) {
        if self.history_doc != self.path {
            self.history_entries.clear();
            self.history_preview = None;
            self.history_doc = self.path.clone();
        }
        if let Some(path) = self.path.clone() {
            cx.emit(EditorEvent::HistoryList { path });
        }
    }

    /// app 层送来历史列表（读盘之后）。文档已经换了的列表直接丢弃。
    pub fn set_history_entries(
        &mut self,
        path: &Path,
        entries: Vec<HistoryEntry>,
        cx: &mut Context<Self>,
    ) {
        if self.path.as_deref() != Some(path) {
            return;
        }
        if self
            .history_preview
            .as_ref()
            .is_some_and(|preview| !entries.iter().any(|entry| entry.id == preview.id))
        {
            self.history_preview = None;
        }
        self.history_entries = entries;
        cx.notify();
    }

    /// 点一条历史：请 app 层读出全文。
    pub(super) fn open_history_version(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(path) = self.path.clone() else {
            return;
        };
        cx.emit(EditorEvent::HistoryRead {
            path,
            id: id.to_string(),
        });
    }

    /// app 层送来一份历史全文（读盘之后），在侧栏里预览。
    pub fn show_history_version(&mut self, id: &str, content: String, cx: &mut Context<Self>) {
        if !self.history_entries.iter().any(|entry| entry.id == id) {
            return;
        }
        self.history_preview = Some(HistoryVersion {
            id: id.to_string(),
            content,
        });
        cx.notify();
    }

    /// 把预览的版本恢复到正文：一条可撤销的编辑；当前内容先留底。
    pub(super) fn restore_history_version(&mut self, cx: &mut Context<Self>) {
        let Some(version) = self.history_preview.clone() else {
            return;
        };
        let current = self.doc.to_markdown();
        if current == version.content {
            return;
        }
        if let Some(path) = self.path.clone() {
            cx.emit(EditorEvent::HistoryKeep {
                path,
                content: current,
                source: SnapshotSource::Restore,
            });
        }
        let (len, now) = (self.doc.len_bytes(), self.now());
        let mut sel = Selection::collapsed(0);
        commands::replace_range_as(
            &mut self.doc,
            &mut sel,
            &mut self.history,
            0..len,
            &version.content,
            CommandKind::Edit,
            now,
        );
        self.commit_mark();
        self.sel = sel;
        self.clamp_sel();
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        self.set_note(Some("已恢复历史版本，可撤销".into()), cx);
    }

    pub(super) fn save_history_version_as(&mut self, cx: &mut Context<Self>) {
        if let Some(version) = self.history_preview.clone() {
            cx.emit(EditorEvent::HistorySaveAs {
                content: version.content,
            });
        }
    }

    pub(super) fn delete_history_version(&mut self, cx: &mut Context<Self>) {
        let (Some(path), Some(version)) = (self.path.clone(), self.history_preview.as_ref()) else {
            return;
        };
        cx.emit(EditorEvent::HistoryDelete {
            path,
            id: version.id.clone(),
        });
    }

    pub(super) fn clear_history(&mut self, cx: &mut Context<Self>) {
        if let Some(path) = self.path.clone() {
            cx.emit(EditorEvent::HistoryClear { path });
        }
    }
}

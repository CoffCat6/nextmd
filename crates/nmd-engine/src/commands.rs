//! 编辑命令（M1 W6-8：键盘命令状态机）。
//!
//! 命令 = 文档原语调用 + 逆操作入撤销栈 + 选区更新。所有移动命令
//! 按 `extend`（shift 按住）决定是否延伸选区。
//!
//! 跨块语义即 Markdown 语义：Enter 插入换行（列表/引用/代码块续行并
//! 自动补标记），块首 Backspace 删 `\n` 使相邻块自然合并——块结构由
//! 解析器自愈，命令层不感知块边界，只感知行与块类型。

use nmd_core::parser;
use nmd_core::{BlockKind, Document, ListMarker};

use crate::cursor;
use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

// ---------------------------------------------------------------------------
// 移动（含选区延伸）
// ---------------------------------------------------------------------------

fn settled(sel: &mut Selection, target: usize, extend: bool) {
    sel.head = target;
    if !extend {
        sel.anchor = sel.head;
    }
}

pub fn move_left(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::left(doc, sel.head), extend);
}

pub fn move_right(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::right(doc, sel.head), extend);
}

pub fn move_up(doc: &Document, sel: &mut Selection, desired_col: usize, extend: bool) {
    settled(sel, cursor::up(doc, sel.head, desired_col), extend);
}

pub fn move_down(doc: &Document, sel: &mut Selection, desired_col: usize, extend: bool) {
    settled(sel, cursor::down(doc, sel.head, desired_col), extend);
}

pub fn move_home(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::line_start(doc, sel.head), extend);
}

pub fn move_end(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::line_end(doc, sel.head), extend);
}

pub fn move_word_left(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::word_left(doc, sel.head), extend);
}

pub fn move_word_right(doc: &Document, sel: &mut Selection, extend: bool) {
    settled(sel, cursor::word_right(doc, sel.head), extend);
}

/// 全选。
pub fn select_all(doc: &Document, sel: &mut Selection) {
    sel.anchor = 0;
    sel.head = doc.len_bytes();
}

// ---------------------------------------------------------------------------
// 编辑（打字 / 删除 / 粘贴 / Enter 续行）
// ---------------------------------------------------------------------------

/// 在光标处插入文本；选区非空时先替换选区（打字覆盖选区）。
pub fn insert_text(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    let range = sel.range();
    if range.is_empty() {
        let end = doc.insert(range.start, text);
        history.record(
            RopeEdit::Insert {
                at: range.start,
                text: text.to_string(),
            },
            CommandKind::Input,
            now,
        );
        *sel = Selection::collapsed(end);
    } else {
        replace_range(doc, sel, history, range, text, now);
    }
}

/// Backspace：选区非空删选区；否则删前一个字素（行首则删 `\n` 跨块合并）。
pub fn backspace(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    if sel.head == 0 {
        return;
    }
    let start = cursor::left(doc, sel.head);
    delete_range(doc, sel, history, start..sel.head, now);
}

/// Delete（向前删除）：选区非空删选区；否则删后一个字素。
pub fn delete_forward(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        let range = sel.range();
        delete_range(doc, sel, history, range, now);
        return;
    }
    let end = cursor::right(doc, sel.head);
    if end == sel.head {
        return;
    }
    delete_range(doc, sel, history, sel.head..end, now);
}

/// 用文本替换给定区间，整批记录事务（选区替换 / IME 提交共用）。
pub fn replace_range(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    text: &str,
    now: std::time::Instant,
) {
    let removed = doc.delete(range.clone());
    doc.insert(range.start, text);
    history.record_batch(
        vec![
            RopeEdit::Delete {
                range: range.clone(),
                text: removed,
            },
            RopeEdit::Insert {
                at: range.start,
                text: text.to_string(),
            },
        ],
        CommandKind::Input,
        now,
    );
    *sel = Selection::collapsed(range.start + text.len());
}

/// 删除区间并记录（退格/前删/剪切共用）。
pub fn delete_range(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    now: std::time::Instant,
) {
    let start = range.start;
    let removed = doc.delete(range.clone());
    history.record(
        RopeEdit::Delete { range, text: removed },
        CommandKind::Delete,
        now,
    );
    *sel = Selection::collapsed(start);
}

/// 选区包裹/取消包裹（Ctrl+B/I 的行内标记）：
/// 选区两侧紧邻相同前缀+后缀时剥掉（toggle），否则补上。
/// 塌缩光标不动作。跨行选区照包（行内标记的合法性由 Markdown 语义决定）。
pub fn wrap_selection(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    prefix: &str,
    suffix: &str,
    now: std::time::Instant,
) {
    let range = sel.range();
    if range.is_empty() {
        return;
    }
    let inner = doc.text_slice(range.clone());

    // toggle 检测：选区两侧紧邻标记（包裹后选区只含内容）
    let before_start = range.start.saturating_sub(prefix.len());
    let before = doc.text_slice(before_start..range.start);
    let after_end = (range.end + suffix.len()).min(doc.len_bytes());
    let after = doc.text_slice(range.end..after_end);
    let already_wrapped = before == prefix && after == suffix;

    if already_wrapped {
        // 取消：整段（标记+内容+标记）替换为内容
        let inner_len = inner.len();
        let removed = doc.delete(before_start..after_end);
        doc.insert(before_start, &inner);
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: before_start..after_end,
                    text: removed,
                },
                RopeEdit::Insert {
                    at: before_start,
                    text: inner,
                },
            ],
            CommandKind::Input,
            now,
        );
        *sel = Selection {
            anchor: before_start,
            head: before_start + inner_len,
        };
    } else {
        let wrapped = format!("{prefix}{inner}{suffix}");
        let removed = doc.delete(range.clone());
        doc.insert(range.start, &wrapped);
        let wrapped_len = wrapped.len();
        history.record_batch(
            vec![
                RopeEdit::Delete {
                    range: range.clone(),
                    text: removed,
                },
                RopeEdit::Insert {
                    at: range.start,
                    text: wrapped,
                },
            ],
            CommandKind::Input,
            now,
        );
        // 选中包裹后的内容本身（再按一次即取消）
        *sel = Selection {
            anchor: range.start + prefix.len(),
            head: range.start + wrapped_len - suffix.len(),
        };
    }
}


/// 选区文本（复制用；塌缩时为空）。
pub fn selection_text(doc: &Document, sel: &Selection) -> String {
    doc.text_slice(sel.range())
}

/// 粘贴：替换选区或插入，文本可含换行（结构由解析器派生）。
pub fn paste(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    insert_text(doc, sel, history, text, now);
}

/// Enter（键盘命令状态机的块类型分支）：
///
/// * 段落/标题：插入空行分隔（新段落 / 结束标题）
/// * 列表项：插入换行 + 下一项标记（有序项编号 +1；任务项新项未勾选）；
///   空项（只有标记）上 Enter 退出列表
/// * 引用：插入换行 + ">"；空引用行上 Enter 退出引用
/// * 代码块：插入单个换行（续行）
/// * 空行：插入单个换行
pub fn enter(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let head = sel.head;
    let line = doc.line_of(head);
    let line_start = doc.line_start(line);
    let line_text = doc.text_slice(line_start..doc.line_end(line));

    match doc.block_kind_at(head) {
        Some(BlockKind::ListItem(marker)) => {
            if let Some((_, prefix_len)) = parser::list_item_prefix(&line_text)
                && line_text[prefix_len..].trim().is_empty()
            {
                // 空项：退出列表（删掉标记前缀，行回归普通文本）
                delete_range(doc, sel, history, line_start..line_start + prefix_len, now);
                return;
            }
            let continuation = list_continuation(marker.clone());
            insert_text(doc, sel, history, &continuation, now);
        }
        Some(BlockKind::Quote) => {
            let gt = line_text.find('>').unwrap_or(0);
            let content = line_text[gt + 1..].trim();
            if content.is_empty() {
                // 空引用行：退出引用（删除 "> " 前缀）
                let prefix_len = gt + 1
                    + usize::from(line_text[gt + 1..].starts_with(' '));
                delete_range(doc, sel, history, line_start..line_start + prefix_len, now);
                return;
            }
            let mut continuation = String::from("\n>");
            if line_text[gt + 1..].starts_with(' ') {
                continuation.push(' ');
            }
            insert_text(doc, sel, history, &continuation, now);
        }
        Some(BlockKind::Heading { .. }) => {
            // ATX 标题是行级块：单换行即回到段落体（Typora 行为）
            insert_text(doc, sel, history, "\n", now);
        }
        Some(kind) if kind.continues_with_newline() => {
            // 列表/引用续行标记、代码块续行
            insert_text(doc, sel, history, "\n", now);
        }
        Some(_) => {
            // 段落等：空行分隔
            insert_text(doc, sel, history, "\n\n", now);
        }
        None => {
            // 空行：单换行
            insert_text(doc, sel, history, "\n", now);
        }
    }
}

/// 列表项的续行标记（有序项编号 +1，任务项新项未勾选）。
fn list_continuation(marker: ListMarker) -> String {
    match marker {
        ListMarker::Bullet(c) => format!("\n{c} "),
        ListMarker::Ordered { number, delimiter } => format!("\n{}{} ", number + 1, delimiter),
        ListMarker::Task { marker: c, .. } => format!("\n{c} [ ] "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;

    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn typing_over_selection_replaces_it() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: 6, // "甲乙"
        };
        insert_text(&mut doc, &mut sel, &mut hist, "X", t(0));
        assert_eq!(doc.to_markdown(), "X丙");
        assert_eq!(sel, Selection::collapsed(1));
    }

    #[test]
    fn backspace_and_delete_forward_on_selection() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: 6,
        };
        delete_forward(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "丙");
        assert_eq!(sel, Selection::collapsed(0));
        // 撤销恢复
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲乙丙");
    }

    #[test]
    fn selection_movement_extend_and_collapse() {
        let doc = Document::from_markdown("甲乙\n丙丁");
        let mut sel = Selection::collapsed(0);
        move_right(&doc, &mut sel, true);
        move_right(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..6);
        // 不按 shift：塌缩
        move_right(&doc, &mut sel, false);
        assert_eq!(sel, Selection::collapsed(7)); // 行尾 → 下一行行首
        // shift 反向：head 越过 anchor
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        move_left(&doc, &mut sel, true);
        assert_eq!(sel.range(), 0..7);
        assert!(sel.is_reversed());
        select_all(&doc, &mut sel);
        assert_eq!(sel.range(), 0..doc.len_bytes());
    }

    #[test]
    fn word_movement() {
        let doc = Document::from_markdown("hello 世界x foo");
        // hello=0..5 ' '=5 世界=6..12 x=12..13 ' '=13 foo=14..17
        // UAX-29：拉丁词按词分界，汉字逐字分界
        let mut sel = Selection::collapsed(17);
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 14); // foo 首（跳过空格）
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 12); // x 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 9); // 界 首
        move_word_left(&doc, &mut sel, false);
        assert_eq!(sel.head, 6); // 世 首（跳过空格）
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 9);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 12);
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 13); // x 尾
        move_word_right(&doc, &mut sel, false);
        assert_eq!(sel.head, 17); // 跳过空格到 foo 尾（文档末）
    }

    #[test]
    fn enter_continues_bullet_list() {
        let mut doc = Document::from_markdown("- 甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(5); // "- 甲" = 1+1+3
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- 甲\n- ");
        assert_eq!(doc.block_count(), 2);
    }

    #[test]
    fn enter_on_empty_item_exits_list() {
        let mut doc = Document::from_markdown("- 甲\n- ");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- 甲\n");
        assert_eq!(doc.block_count(), 1);
    }

    #[test]
    fn enter_continues_ordered_list_with_increment() {
        let mut doc = Document::from_markdown("1. 首项");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "1. 首项\n2. ");
    }

    #[test]
    fn enter_continues_task_as_unchecked() {
        let mut doc = Document::from_markdown("- [x] 已办");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- [x] 已办\n- [ ] ");
    }

    #[test]
    fn enter_continues_quote_and_exits_on_empty_line() {
        let mut doc = Document::from_markdown("> 引言");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "> 引言\n> ");
        assert_eq!(doc.block_count(), 1);

        // 再按 Enter（行内容只有 ">"）→ 退出引用
        enter(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "> 引言\n");
        assert_eq!(doc.block_count(), 1);
    }

    #[test]
    fn enter_on_heading_returns_to_paragraph_body() {
        let mut doc = Document::from_markdown("## 标题");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        // 单换行：标题结束，光标落在段落体行首
        assert_eq!(doc.to_markdown(), "## 标题\n");
        insert_text(&mut doc, &mut sel, &mut hist, "正文", t(100));
        assert_eq!(doc.to_markdown(), "## 标题\n正文");
        assert_eq!(
            doc.blocks().iter().map(|b| b.kind.clone()).collect::<Vec<_>>(),
            vec![
                nmd_core::BlockKind::Heading { level: 2 },
                nmd_core::BlockKind::Paragraph
            ]
        );
    }

    #[test]
    fn wrap_selection_toggles_bold() {
        let mut doc = Document::from_markdown("甲乙丙");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 6 };
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.to_markdown(), "**甲乙**丙");
        assert_eq!(sel.range(), 2..8); // 包裹后的内容仍被选中
        // 再按一次 → 取消（间隔超过 800ms 成组窗 → 独立事务）
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(1000));
        assert_eq!(doc.to_markdown(), "甲乙丙");
        assert_eq!(sel.range(), 0..6);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "**甲乙**丙");
    }

    #[test]
    fn wrap_selection_noop_on_collapsed() {
        let mut doc = Document::from_markdown("甲乙");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(3);
        wrap_selection(&mut doc, &mut sel, &mut hist, "**", "**", t(0));
        assert_eq!(doc.to_markdown(), "甲乙");
    }

    #[test]
    fn paste_replaces_selection() {
        let mut doc = Document::from_markdown("甲乙\n丙丁");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: 6,
        };
        paste(&mut doc, &mut sel, &mut hist, "XY", t(0));
        assert_eq!(doc.to_markdown(), "XY\n丙丁");
        // 粘贴含换行文本 → 结构由解析器派生
        paste(&mut doc, &mut sel, &mut hist, "\n\n新段", t(100));
        assert_eq!(doc.to_markdown(), "XY\n\n新段\n丙丁");
        doc.check_invariants();
    }
}

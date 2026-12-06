//! 基础光标移动、文本输入、删除、粘贴与 Enter / Tab 缩进状态机。

use nmd_core::parser;
use nmd_core::{BlockKind, Document, ListMarker};

use crate::cursor;
use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

use super::formatting::wrap_or_insert_pair;
use super::table::{table_enter, table_next_cell, table_prev_cell};

// ---------------------------------------------------------------------------
// 移动（含选区延伸）
// ---------------------------------------------------------------------------

pub(super) fn settled(sel: &mut Selection, target: usize, extend: bool) {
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

/// 在光标处插入文本；选区非空时先替换选区（打字覆盖选区）。记为一次键入。
pub fn insert_text(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    insert_text_as(doc, sel, history, text, CommandKind::Input, now);
}

/// [`insert_text`] 的指定命令类型版本：粘贴、行复制这类成批插入各有自己的事务类型，
/// 不和前后 800ms 内的键入并成同一个撤销事务。
pub fn insert_text_as(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    kind: CommandKind,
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
            kind,
            now,
        );
        *sel = Selection::collapsed(end);
    } else {
        replace_range_as(doc, sel, history, range, text, kind, now);
    }
}

pub(super) fn smart_pair_closing(ch: char) -> Option<(char, bool)> {
    match ch {
        '(' => Some((')', false)),
        '[' => Some((']', false)),
        '{' => Some(('}', false)),
        '（' => Some(('）', false)),
        '「' => Some(('」', false)),
        '『' => Some(('』', false)),
        '《' => Some(('》', false)),
        '【' => Some(('】', false)),
        '“' => Some(('”', false)),
        '‘' => Some(('’', false)),
        '"' => Some(('"', true)),
        '\'' => Some(('\'', true)),
        '`' => Some(('`', true)),
        '$' => Some(('$', true)),
        _ => None,
    }
}

fn is_smart_closer(ch: char) -> bool {
    matches!(
        ch,
        ')' | ']' | '}' | '）' | '」' | '』' | '》' | '】' | '”' | '’' | '"' | '\'' | '`' | '$'
    )
}

fn is_selection_wrap_char(ch: char) -> Option<char> {
    if let Some((close, _)) = smart_pair_closing(ch) {
        return Some(close);
    }
    match ch {
        '*' | '_' | '~' | '=' => Some(ch),
        _ => None,
    }
}

pub(super) fn doc_char_before(doc: &Document, offset: usize) -> Option<(usize, char)> {
    if offset == 0 {
        return None;
    }
    let start = cursor::left(doc, offset);
    doc.text_slice(start..offset)
        .chars()
        .next()
        .map(|c| (start, c))
}

pub(super) fn doc_char_at(doc: &Document, offset: usize) -> Option<(usize, char)> {
    if offset >= doc.len_bytes() {
        return None;
    }
    let end = cursor::right(doc, offset);
    doc.text_slice(offset..end).chars().next().map(|c| (end, c))
}

/// 智能输入字符：
/// * 选区非空且输入成对标记（括号/引号/中文括号/Markdown `* _ ~ = $ \``）→ 自动包裹选区；
/// * 空选区紧贴对应闭合符 → 跳过闭合符而不重复插入；
/// * 空选区后继为空白/行尾/闭合标点且前缀非反斜杠 → 自动补全右半符号并将光标置于中间。
pub fn insert_smart_text(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return;
    };
    if chars.next().is_some() {
        insert_text(doc, sel, history, text, now);
        return;
    }

    if !sel.is_empty() {
        if let Some(close) = is_selection_wrap_char(ch) {
            let open_str = ch.to_string();
            let close_str = close.to_string();
            wrap_or_insert_pair(doc, sel, history, &open_str, &close_str, now);
            return;
        }
        insert_text(doc, sel, history, text, now);
        return;
    }

    let head = sel.head;
    let prev = doc_char_before(doc, head).map(|(_, c)| c);
    let next = doc_char_at(doc, head).map(|(_, c)| c);

    // 转义符后直接原样插入
    if prev == Some('\\') {
        insert_text(doc, sel, history, text, now);
        return;
    }

    // 紧邻闭合符时跳过（如 `(|)` 输入 `)` → `()|`，`"$|"` 输入 `$` → `"$"`）
    if is_smart_closer(ch) && next == Some(ch) {
        *sel = Selection::collapsed(head + ch.len_utf8());
        return;
    }

    // 自动补全开闭符号
    if let Some((close, symmetric)) = smart_pair_closing(ch) {
        let next_ok = next.is_none_or(|c| {
            c.is_whitespace()
                || matches!(
                    c,
                    ')' | ']'
                        | '}'
                        | '）'
                        | '」'
                        | '』'
                        | '》'
                        | '】'
                        | '”'
                        | '’'
                        | ','
                        | '.'
                        | ';'
                        | ':'
                        | '!'
                        | '?'
                        | '，'
                        | '。'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                )
        });
        let prev_ok = if symmetric {
            prev != Some(ch) && !prev.is_some_and(|c| c.is_alphanumeric())
        } else {
            true
        };
        if next_ok && prev_ok {
            let pair = format!("{ch}{close}");
            let end = doc.insert(head, &pair);
            history.record(
                RopeEdit::Insert {
                    at: head,
                    text: pair,
                },
                CommandKind::Input,
                now,
            );
            let _ = end;
            *sel = Selection::collapsed(head + ch.len_utf8());
            return;
        }
    }

    insert_text(doc, sel, history, text, now);
}

/// 智能 Backspace：光标恰好位于空配对符号中间（如 `(|)`、`「|」`、`$|`、`$$` 中间）时一并删除左右配对符。
pub fn smart_backspace(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    if sel.is_empty()
        && let Some((prev_start, prev_ch)) = doc_char_before(doc, sel.head)
        && let Some((next_end, next_ch)) = doc_char_at(doc, sel.head)
        && smart_pair_closing(prev_ch).is_some_and(|(close, _)| close == next_ch)
    {
        delete_range(doc, sel, history, prev_start..next_end, now);
        return;
    }
    backspace(doc, sel, history, now);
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

/// 用文本替换给定区间，整批记录为一个键入事务（选区替换 / IME 提交共用）。
pub fn replace_range(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    text: &str,
    now: std::time::Instant,
) {
    replace_range_as(doc, sel, history, range, text, CommandKind::Input, now);
}

/// [`replace_range`] 的指定命令类型版本。
pub fn replace_range_as(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    range: std::ops::Range<usize>,
    text: &str,
    kind: CommandKind,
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
        kind,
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
        RopeEdit::Delete {
            range,
            text: removed,
        },
        CommandKind::Delete,
        now,
    );
    *sel = Selection::collapsed(start);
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
    insert_text_as(doc, sel, history, text, CommandKind::Paste, now);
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
        Some(BlockKind::ListItem { marker, .. }) => {
            if let Some((_, _, prefix_len)) = parser::list_item_prefix(&line_text)
                && line_text[prefix_len..].trim().is_empty()
            {
                // 空项：若有缩进，则反缩进（减少 2 空格）；若无缩进，则退出列表（删掉标记前缀，行回归普通文本）
                let indent_len = line_text.len() - line_text.trim_start_matches([' ', '\t']).len();
                if indent_len > 0 {
                    let dedent_len = indent_len.min(2);
                    delete_range(doc, sel, history, line_start..line_start + dedent_len, now);
                    return;
                }
                delete_range(doc, sel, history, line_start..line_start + prefix_len, now);
                return;
            }
            let indent_str =
                &line_text[..line_text.len() - line_text.trim_start_matches([' ', '\t']).len()];
            let continuation =
                format!("\n{indent_str}{}", list_continuation_suffix(marker.clone()));
            insert_text(doc, sel, history, &continuation, now);
        }
        Some(BlockKind::Quote) => {
            let gt = line_text.find('>').unwrap_or(0);
            let content = line_text[gt + 1..].trim();
            if content.is_empty() {
                // 空引用行：退出引用（删除 "> " 前缀）
                let prefix_len = gt + 1 + usize::from(line_text[gt + 1..].starts_with(' '));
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
        Some(BlockKind::Table { .. }) => {
            if !table_enter(doc, sel, history, now) {
                insert_text(doc, sel, history, "\n\n", now);
            }
        }
        Some(BlockKind::MathBlock) => {
            // 独立 `$$` 行按下 Enter 自动补齐闭合围栏 `$$\n\n$$`，并将光标放在中间公式行
            if let Some(idx) = doc.block_at(head)
                && doc.block(idx).start == line_start
                && doc.block_text(idx).trim() == "$$"
                && head >= line_start + line_text.trim_end().len()
            {
                let inner_pos = head + 1;
                insert_text(doc, sel, history, "\n\n$$", now);
                *sel = Selection::collapsed(inner_pos);
            } else {
                insert_text(doc, sel, history, "\n", now);
            }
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

/// 列表项的续行标记后缀（有序项编号 +1，任务项新项未勾选）。
fn list_continuation_suffix(marker: ListMarker) -> String {
    match marker {
        ListMarker::Bullet(c) => format!("{c} "),
        ListMarker::Ordered { number, delimiter } => format!("{}{} ", number + 1, delimiter),
        ListMarker::Task { marker: c, .. } => format!("{c} [ ] "),
    }
}

/// 列表缩进（Tab）：在表格内跳往下一单元格（末格自动增行），其余场景增加 2 空格缩进。
pub fn indent(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    indent_with(doc, sel, history, 2, now);
}

/// 可配置宽度的缩进（Tab）：表格内跳转单元格，其余场景为选中行前加 `spaces` 个空格。
pub fn indent_with(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    spaces: usize,
    now: std::time::Instant,
) {
    if matches!(doc.block_kind_at(sel.head), Some(BlockKind::Table { .. }))
        && doc.block_at(sel.start()) == doc.block_at(sel.end())
        && table_next_cell(doc, sel, history, now)
    {
        return;
    }
    let width = spaces.clamp(1, 8);
    let pad = " ".repeat(width);
    let start_line = doc.line_of(sel.start());
    let end_line = doc.line_of(sel.end());
    for line in (start_line..=end_line).rev() {
        let line_start = doc.line_start(line);
        let mut temp_sel = Selection::collapsed(line_start);
        insert_text(doc, &mut temp_sel, history, &pad, now);
    }
    let count = end_line - start_line + 1;
    if sel.is_collapsed() {
        sel.anchor += width;
        sel.head += width;
    } else if sel.anchor <= sel.head {
        sel.anchor += width;
        sel.head += width * count;
    } else {
        sel.head += width;
        sel.anchor += width * count;
    }
}

/// 列表反缩进（Shift+Tab）：在表格内跳往上一单元格，其余场景减少最多 2 空格缩进。
pub fn outdent(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    outdent_with(doc, sel, history, 2, now);
}

/// 可配置宽度的反缩进（Shift+Tab）：表格内回跳单元格，其余场景减少最多 `spaces` 个前导空格。
pub fn outdent_with(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    spaces: usize,
    now: std::time::Instant,
) {
    if matches!(doc.block_kind_at(sel.head), Some(BlockKind::Table { .. }))
        && doc.block_at(sel.start()) == doc.block_at(sel.end())
        && table_prev_cell(doc, sel)
    {
        return;
    }
    let width = spaces.clamp(1, 8);
    let start_line = doc.line_of(sel.start());
    let end_line = doc.line_of(sel.end());
    let mut removed_first = 0;
    let mut removed_total = 0;
    for line in (start_line..=end_line).rev() {
        let line_start = doc.line_start(line);
        let line_end = doc.line_end(line);
        let text = doc.text_slice(line_start..line_end);
        let count = text.chars().take_while(|&c| c == ' ').count().min(width);
        if count > 0 {
            let mut temp_sel = Selection::collapsed(line_start);
            delete_range(
                doc,
                &mut temp_sel,
                history,
                line_start..line_start + count,
                now,
            );
            removed_total += count;
            if line == start_line {
                removed_first = count;
            }
        }
    }
    if sel.is_collapsed() {
        sel.anchor = sel.anchor.saturating_sub(removed_first);
        sel.head = sel.anchor;
    } else if sel.anchor <= sel.head {
        sel.anchor = sel.anchor.saturating_sub(removed_first);
        sel.head = sel.head.saturating_sub(removed_total);
    } else {
        sel.head = sel.head.saturating_sub(removed_first);
        sel.anchor = sel.anchor.saturating_sub(removed_total);
    }
}

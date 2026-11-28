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

fn smart_pair_closing(ch: char) -> Option<(char, bool)> {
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

fn doc_char_before(doc: &Document, offset: usize) -> Option<(usize, char)> {
    if offset == 0 {
        return None;
    }
    let start = cursor::left(doc, offset);
    doc.text_slice(start..offset)
        .chars()
        .next()
        .map(|c| (start, c))
}

fn doc_char_at(doc: &Document, offset: usize) -> Option<(usize, char)> {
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
        RopeEdit::Delete {
            range,
            text: removed,
        },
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

/// 智能包裹或成对插入行内标记：
/// * 选区非空：与 [`wrap_selection`] 一致（包裹或剥离标记）；
/// * 光标塌缩：若两侧紧邻空标记对则移除，否则插入 `prefix + suffix` 并将光标置于中间。
pub fn wrap_or_insert_pair(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    prefix: &str,
    suffix: &str,
    now: std::time::Instant,
) {
    if !sel.is_empty() {
        wrap_selection(doc, sel, history, prefix, suffix, now);
        return;
    }
    let pos = sel.head.min(doc.len_bytes());
    let before_start = pos.saturating_sub(prefix.len());
    let after_end = (pos + suffix.len()).min(doc.len_bytes());
    if pos >= prefix.len()
        && after_end - pos == suffix.len()
        && doc.text_slice(before_start..pos) == prefix
        && doc.text_slice(pos..after_end) == suffix
    {
        delete_range(doc, sel, history, before_start..after_end, now);
        return;
    }
    let pair = format!("{prefix}{suffix}");
    insert_text(doc, sel, history, &pair, now);
    *sel = Selection::collapsed(pos + prefix.len());
}

/// 插入 Markdown 链接：
/// * 选中 URL 时生成 `[](url)` 并将光标留在 `[]` 内；
/// * 选中普通文本时生成 `[text](url)` 并选中 `url` 占位词；
/// * 无选区时生成 `[](url)` 并将光标留在 `[]` 内。
pub fn insert_link(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let range = sel.range();
    if range.is_empty() {
        let pos = range.start;
        insert_text(doc, sel, history, "[](url)", now);
        *sel = Selection::collapsed(pos + 1);
        return;
    }
    let inner = doc.text_slice(range.clone());
    if inner.starts_with("http://") || inner.starts_with("https://") {
        let replacement = format!("[]({inner})");
        replace_range(doc, sel, history, range.clone(), &replacement, now);
        *sel = Selection::collapsed(range.start + 1);
    } else {
        let replacement = format!("[{inner}](url)");
        let url_start = range.start + 1 + inner.len() + 2;
        replace_range(doc, sel, history, range, &replacement, now);
        *sel = Selection {
            anchor: url_start,
            head: url_start + 3,
        };
    }
}

/// 插入围栏代码块：有选区则包裹选区，无选区则插入空围栏并将光标置于代码行。
pub fn insert_code_block(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let range = sel.range();
    let line = doc.line_of(range.start.min(doc.len_bytes()));
    let at_line_start = range.start == doc.line_start(line);
    let lead = if at_line_start { "" } else { "\n" };
    if range.is_empty() {
        let pos = range.start;
        let snippet = format!("{lead}```\n\n```");
        insert_text(doc, sel, history, &snippet, now);
        *sel = Selection::collapsed(pos + lead.len() + 4);
    } else {
        let inner = doc.text_slice(range.clone());
        let snippet = format!("{lead}```\n{inner}\n```");
        let inner_start = range.start + lead.len() + 4;
        let inner_len = inner.len();
        replace_range(doc, sel, history, range, &snippet, now);
        *sel = Selection {
            anchor: inner_start,
            head: inner_start + inner_len,
        };
    }
}

/// 块级行首前缀切换模式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinePrefixMode {
    Bullet,
    Ordered,
    Task,
    Quote,
}

fn line_span_for_selection(doc: &Document, sel: &Selection) -> (usize, usize) {
    let range = sel.range();
    let start_line = doc.line_of(range.start.min(doc.len_bytes()));
    let mut end_line = doc.line_of(range.end.min(doc.len_bytes()));
    if !range.is_empty() && end_line > start_line && range.end == doc.line_start(end_line) {
        end_line -= 1;
    }
    (start_line, end_line)
}

fn detect_line_prefix(line: &str) -> (usize, usize, Option<LinePrefixMode>) {
    let indent_len = line.len() - line.trim_start_matches([' ', '\t']).len();
    let trimmed = &line[indent_len..];
    if let Some((marker, _, total_prefix)) = parser::list_item_prefix(line) {
        let mode = match marker {
            ListMarker::Bullet(_) => LinePrefixMode::Bullet,
            ListMarker::Ordered { .. } => LinePrefixMode::Ordered,
            ListMarker::Task { .. } => LinePrefixMode::Task,
        };
        return (indent_len, total_prefix - indent_len, Some(mode));
    }
    if let Some(after_gt) = trimmed.strip_prefix('>') {
        let space = usize::from(after_gt.starts_with(' '));
        return (indent_len, 1 + space, Some(LinePrefixMode::Quote));
    }
    (indent_len, 0, None)
}

/// 批量切换选区所在行的列表/引用前缀（单事务可撤销）。
pub fn toggle_line_prefix(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    mode: LinePrefixMode,
    now: std::time::Instant,
) {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    let mut line_infos = Vec::with_capacity(end_line - start_line + 1);
    for line in start_line..=end_line {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let (indent_len, prefix_len, cur_mode) = detect_line_prefix(&text);
        line_infos.push((line, ls, text, indent_len, prefix_len, cur_mode));
    }

    let has_non_empty = line_infos
        .iter()
        .any(|(_, _, t, _, _, _)| !t.trim().is_empty());
    let all_match = line_infos
        .iter()
        .filter(|(_, _, t, _, _, _)| !has_non_empty || !t.trim().is_empty())
        .all(|(_, _, _, _, _, cur)| *cur == Some(mode));

    let old_anchor = sel.anchor;
    let old_head = sel.head;
    let mut anchor_delta: isize = 0;
    let mut head_delta: isize = 0;
    let mut edits = Vec::new();
    let mut ordered_num = 1usize;

    // 预先算好每行目标前缀（有序列表需正序编号）
    let mut planned: Vec<(usize, usize, usize, String)> = Vec::with_capacity(line_infos.len());
    for (_, ls, text, indent_len, prefix_len, _) in &line_infos {
        if has_non_empty && text.trim().is_empty() {
            continue;
        }
        let new_prefix = if all_match {
            String::new()
        } else {
            match mode {
                LinePrefixMode::Bullet => "- ".to_string(),
                LinePrefixMode::Ordered => {
                    let s = format!("{ordered_num}. ");
                    ordered_num += 1;
                    s
                }
                LinePrefixMode::Task => "- [ ] ".to_string(),
                LinePrefixMode::Quote => "> ".to_string(),
            }
        };
        planned.push((*ls + *indent_len, *prefix_len, *ls, new_prefix));
    }

    for (edit_at, old_len, line_start, new_prefix) in planned.into_iter().rev() {
        let delta = new_prefix.len() as isize - old_len as isize;
        if old_len > 0 {
            let del_range = edit_at..(edit_at + old_len);
            let removed = doc.delete(del_range.clone());
            edits.push(RopeEdit::Delete {
                range: del_range,
                text: removed,
            });
        }
        if !new_prefix.is_empty() {
            doc.insert(edit_at, &new_prefix);
            edits.push(RopeEdit::Insert {
                at: edit_at,
                text: new_prefix,
            });
        }
        if old_anchor >= line_start {
            if old_anchor < edit_at {
                // 在缩进前不动
            } else if old_anchor < edit_at + old_len {
                anchor_delta += (edit_at as isize + delta) - old_anchor as isize;
            } else {
                anchor_delta += delta;
            }
        }
        if old_head >= line_start {
            if old_head < edit_at {
                // 在缩进前不动
            } else if old_head < edit_at + old_len {
                head_delta += (edit_at as isize + delta) - old_head as isize;
            } else {
                head_delta += delta;
            }
        }
    }

    if !edits.is_empty() {
        history.record_batch(edits, CommandKind::Input, now);
        let max_len = doc.len_bytes();
        sel.anchor = (old_anchor as isize + anchor_delta).clamp(0, max_len as isize) as usize;
        sel.head = (old_head as isize + head_delta).clamp(0, max_len as isize) as usize;
    }
}

/// 将选区所在行整体上移一行（`Alt+Up`，表格内自动改为上移数据行，单事务可撤销）。
pub fn move_lines_up(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    if start_line == end_line
        && matches!(doc.block_kind_at(sel.head), Some(BlockKind::Table { .. }))
    {
        return table_move_row_up(doc, sel, history, now);
    }
    if start_line == 0 {
        return false;
    }
    let prev_ls = doc.line_start(start_line - 1);
    let prev_le = doc.line_end(start_line - 1);
    let cur_ls = doc.line_start(start_line);
    let cur_le = doc.line_end(end_line);
    let prev_text = doc.text_slice(prev_ls..prev_le);
    let cur_text = doc.text_slice(cur_ls..cur_le);
    let shift = prev_text.len() + 1;
    let swapped = format!("{cur_text}\n{prev_text}");
    let full_range = prev_ls..cur_le;
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    replace_range(doc, sel, history, full_range, &swapped, now);
    sel.anchor = old_anchor.saturating_sub(shift);
    sel.head = old_head.saturating_sub(shift);
    true
}

/// 将选区所在行整体下移一行（`Alt+Down`，表格内自动改为下移数据行，单事务可撤销）。
pub fn move_lines_down(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    if start_line == end_line
        && matches!(doc.block_kind_at(sel.head), Some(BlockKind::Table { .. }))
    {
        return table_move_row_down(doc, sel, history, now);
    }
    if end_line + 1 >= doc.line_count() {
        return false;
    }
    let cur_ls = doc.line_start(start_line);
    let cur_le = doc.line_end(end_line);
    let next_ls = doc.line_start(end_line + 1);
    let next_le = doc.line_end(end_line + 1);
    let cur_text = doc.text_slice(cur_ls..cur_le);
    let next_text = doc.text_slice(next_ls..next_le);
    let shift = next_text.len() + 1;
    let swapped = format!("{next_text}\n{cur_text}");
    let full_range = cur_ls..next_le;
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    replace_range(doc, sel, history, full_range, &swapped, now);
    sel.anchor = (old_anchor + shift).min(doc.len_bytes());
    sel.head = (old_head + shift).min(doc.len_bytes());
    true
}

/// 向下复制选区所在行（`Ctrl+D`，表格内改为复制当前行，单事务可撤销）。
pub fn duplicate_lines(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    let (start_line, end_line) = line_span_for_selection(doc, sel);
    if start_line == end_line
        && matches!(doc.block_kind_at(sel.head), Some(BlockKind::Table { .. }))
    {
        let _ = table_duplicate_row(doc, sel, history, now);
        return;
    }
    let ls = doc.line_start(start_line);
    let le = doc.line_end(end_line);
    let block_text = doc.text_slice(ls..le);
    let shift = block_text.len() + 1;
    let insert_str = format!("\n{block_text}");
    let old_anchor = sel.anchor;
    let old_head = sel.head;
    let mut temp_sel = Selection::collapsed(le);
    insert_text(doc, &mut temp_sel, history, &insert_str, now);
    sel.anchor = (old_anchor + shift).min(doc.len_bytes());
    sel.head = (old_head + shift).min(doc.len_bytes());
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

// ---------------------------------------------------------------------------
// 表格交互编辑命令（单元格定位、Tab/Shift+Tab 跳格、Enter 增行、增删行列）
// ---------------------------------------------------------------------------

/// 解析单行 GFM 表格中每个单元格在 `line_text` 内的字节区间 `(start, end)`（跳过转义 `\|`）。
pub fn parse_table_cell_spans(line_text: &str) -> Vec<(usize, usize)> {
    let trimmed_start = line_text.len() - line_text.trim_start().len();
    let trimmed_end = line_text.trim_end().len();
    if trimmed_start >= trimmed_end {
        return Vec::new();
    }
    let has_leading_pipe = line_text[trimmed_start..].starts_with('|');
    let mut cell_start = if has_leading_pipe {
        trimmed_start + 1
    } else {
        trimmed_start
    };
    let mut spans = Vec::new();
    let mut escaped = false;
    let bytes = line_text.as_bytes();
    for (i, &b) in bytes.iter().enumerate().skip(cell_start) {
        if i >= trimmed_end {
            break;
        }
        if escaped {
            escaped = false;
            continue;
        }
        if b == b'\\' {
            escaped = true;
            continue;
        }
        if b == b'|' {
            spans.push((cell_start, i));
            cell_start = i + 1;
        }
    }
    if cell_start < trimmed_end {
        spans.push((cell_start, trimmed_end));
    }
    spans
}

/// 返回点击某个渲染表格单元格 `(line_text, col)` 时对应的行内字节偏移（空单元格落于 `| ` 后）。
pub fn table_cell_caret_offset(line_text: &str, col: usize) -> usize {
    let spans = parse_table_cell_spans(line_text);
    let Some(&(cs, ce)) = spans.get(col).or_else(|| spans.last()) else {
        return 0;
    };
    let raw = &line_text[cs..ce];
    if raw.trim().is_empty() {
        if raw.starts_with(' ') && cs < ce {
            cs + 1
        } else {
            cs
        }
    } else {
        let r_ws = raw.len() - raw.trim_end().len();
        ce - r_ws
    }
}

fn table_cell_selection(line_start: usize, line_text: &str, cs: usize, ce: usize) -> Selection {
    let raw = &line_text[cs..ce];
    if raw.trim().is_empty() {
        let caret = if raw.starts_with(' ') && cs < ce {
            cs + 1
        } else {
            cs
        };
        Selection::collapsed(line_start + caret)
    } else {
        let l_ws = raw.len() - raw.trim_start().len();
        let r_ws = raw.len() - raw.trim_end().len();
        Selection {
            anchor: line_start + cs + l_ws,
            head: line_start + ce - r_ws,
        }
    }
}

fn table_context_at(doc: &Document, offset: usize) -> Option<(usize, usize, usize, usize, usize)> {
    let block_index = doc.block_at(offset)?;
    let block = doc.block(block_index);
    if !matches!(block.kind, BlockKind::Table { .. }) {
        return None;
    }
    let first_line = doc.line_of(block.start);
    let last_line = doc.line_of(block.end.saturating_sub(1).max(block.start));
    let cur_line = doc.line_of(offset).clamp(first_line, last_line);
    let line_start = doc.line_start(cur_line);
    let line_text = doc.text_slice(line_start..doc.line_end(cur_line));
    let rel = offset.saturating_sub(line_start);
    let spans = parse_table_cell_spans(&line_text);
    let col = spans
        .iter()
        .position(|&(cs, ce)| rel <= ce || (rel >= cs && rel <= ce))
        .unwrap_or_else(|| spans.len().saturating_sub(1));
    Some((block_index, first_line, last_line, cur_line, col))
}

fn empty_table_row(cols: usize) -> String {
    let mut row = String::from("|");
    for _ in 0..cols.max(1) {
        row.push_str("   |");
    }
    row
}

fn table_col_count(doc: &Document, first_line: usize) -> usize {
    let ls = doc.line_start(first_line);
    let le = doc.line_end(first_line);
    let spans = parse_table_cell_spans(&doc.text_slice(ls..le));
    spans.len().max(1)
}

/// 表格内 Tab：选中下一单元格文本；末行末格则自动追加新行并落入首格。
pub fn table_next_cell(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let spans = parse_table_cell_spans(&doc.text_slice(ls..le));
    if cur_line - first_line != 1 && col + 1 < spans.len() {
        let (cs, ce) = spans[col + 1];
        *sel = table_cell_selection(ls, &doc.text_slice(ls..le), cs, ce);
        return true;
    }

    // 跳往下一有效行（跳过 row 1 分隔行）
    let mut next_line = cur_line + 1;
    if next_line == first_line + 1 {
        next_line += 1;
    }
    if next_line <= last_line {
        let nls = doc.line_start(next_line);
        let nle = doc.line_end(next_line);
        let ntext = doc.text_slice(nls..nle);
        let nspans = parse_table_cell_spans(&ntext);
        if let Some(&(cs, ce)) = nspans.first() {
            *sel = table_cell_selection(nls, &ntext, cs, ce);
            return true;
        }
    }

    // 已在表格末行末格：自动追加空行并定位到新行第 1 格
    let cols = table_col_count(doc, first_line);
    let table_end = doc.line_end(last_line);
    let new_row = format!("\n{}", empty_table_row(cols));
    let mut temp_sel = Selection::collapsed(table_end);
    insert_text(doc, &mut temp_sel, history, &new_row, now);
    // "|   |" 中第 1 格紧跟在 "\n| " 之后
    *sel = Selection::collapsed(table_end + 3);
    true
}

/// 表格内 Shift+Tab：选中上一单元格文本（自动跳过分隔行）。
pub fn table_prev_cell(doc: &mut Document, sel: &mut Selection) -> bool {
    let Some((_, first_line, _, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let text = doc.text_slice(ls..le);
    let spans = parse_table_cell_spans(&text);
    if cur_line - first_line != 1 && col > 0 && col - 1 < spans.len() {
        let (cs, ce) = spans[col - 1];
        *sel = table_cell_selection(ls, &text, cs, ce);
        return true;
    }

    if cur_line == first_line {
        return true; // 已在表头首格，拦截避免反缩进破坏表格
    }
    let mut prev_line = cur_line - 1;
    if prev_line == first_line + 1 {
        prev_line = first_line;
    }
    let pls = doc.line_start(prev_line);
    let ple = doc.line_end(prev_line);
    let ptext = doc.text_slice(pls..ple);
    let pspans = parse_table_cell_spans(&ptext);
    if let Some(&(cs, ce)) = pspans.last() {
        *sel = table_cell_selection(pls, &ptext, cs, ce);
    }
    true
}

/// 表格内 Enter：在下方插入同列数新行并定位到第 1 格；若当前为末尾空数据行则退出表格。
pub fn table_enter(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, _)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let row_rel = cur_line - first_line;
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let line_text = doc.text_slice(ls..le);
    let spans = parse_table_cell_spans(&line_text);
    let row_is_empty = !spans.is_empty()
        && spans
            .iter()
            .all(|&(cs, ce)| line_text[cs..ce].trim().is_empty());

    // 末尾空数据行按 Enter：删除该空行并在表尾插入空行退出表格
    if row_rel >= 2 && cur_line == last_line && row_is_empty && ls > 0 {
        delete_range(doc, sel, history, (ls - 1)..le, now);
        insert_text(doc, sel, history, "\n\n", now);
        return true;
    }

    // 在表头或分隔行按 Enter，固定插在分隔行之后
    let insert_after_line = if row_rel <= 1 && first_line < last_line {
        first_line + 1
    } else {
        cur_line
    };
    let anchor = doc.line_end(insert_after_line);
    let cols = table_col_count(doc, first_line);
    let new_row = format!("\n{}", empty_table_row(cols));
    let mut temp_sel = Selection::collapsed(anchor);
    insert_text(doc, &mut temp_sel, history, &new_row, now);
    *sel = Selection::collapsed(anchor + 3);
    true
}

/// 在当前表格行下方插入一行。
pub fn table_insert_row_below(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, _)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let insert_after_line = if cur_line - first_line <= 1 && first_line < last_line {
        first_line + 1
    } else {
        cur_line
    };
    let anchor = doc.line_end(insert_after_line);
    let cols = table_col_count(doc, first_line);
    let new_row = format!("\n{}", empty_table_row(cols));
    let mut temp_sel = Selection::collapsed(anchor);
    insert_text(doc, &mut temp_sel, history, &new_row, now);
    *sel = Selection::collapsed(anchor + 3);
    true
}

/// 删除当前表格数据行（表头与分隔行不可单独删空）。
pub fn table_delete_current_row(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, _, cur_line, _)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if cur_line - first_line < 2 {
        return false;
    }
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let del_start = ls.saturating_sub(1);
    delete_range(doc, sel, history, del_start..le, now);
    true
}

/// 在当前列右侧为整张表格插入一列（单事务原子操作）。
pub fn table_insert_col_right(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let mut edits = Vec::new();
    for line in (first_line..=last_line).rev() {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let spans = parse_table_cell_spans(&text);
        let insert_rel = spans
            .get(col)
            .or_else(|| spans.last())
            .map(|&(_, ce)| ce)
            .unwrap_or(text.len());
        let after_pipe = text.as_bytes().get(insert_rel) == Some(&b'|');
        let cell_insert = if line == first_line + 1 {
            if after_pipe { " --- |" } else { " | --- |" }
        } else if after_pipe {
            "   |"
        } else {
            " |   |"
        };
        let abs_pos = ls
            + if after_pipe {
                insert_rel + 1
            } else {
                insert_rel
            };
        doc.insert(abs_pos, cell_insert);
        edits.push(RopeEdit::Insert {
            at: abs_pos,
            text: cell_insert.to_string(),
        });
    }
    history.record_batch(edits, CommandKind::Input, now);
    let cls = doc.line_start(cur_line);
    let cle = doc.line_end(cur_line);
    let cur_text = doc.text_slice(cls..cle);
    *sel = Selection::collapsed(cls + table_cell_caret_offset(&cur_text, col + 1));
    true
}

/// 删除当前列（至少保留 1 列；单事务原子操作）。
pub fn table_delete_current_col(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, _, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if table_col_count(doc, first_line) <= 1 {
        return false;
    }
    let mut edits = Vec::new();
    for line in (first_line..=last_line).rev() {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let spans = parse_table_cell_spans(&text);
        let Some(&(cs, ce)) = spans.get(col) else {
            continue;
        };
        let has_trailing_pipe = text.as_bytes().get(ce) == Some(&b'|');
        let del_range = if has_trailing_pipe {
            (ls + cs)..(ls + ce + 1)
        } else if cs > 0 && text.as_bytes().get(cs - 1) == Some(&b'|') {
            (ls + cs - 1)..(ls + ce)
        } else {
            (ls + cs)..(ls + ce)
        };
        let removed = doc.delete(del_range.clone());
        edits.push(RopeEdit::Delete {
            range: del_range,
            text: removed,
        });
    }
    if edits.is_empty() {
        return false;
    }
    history.record_batch(edits, CommandKind::Delete, now);
    let block_start = doc.line_start(first_line);
    *sel = Selection::collapsed(sel.head.clamp(block_start, doc.len_bytes()));
    true
}

/// 表格列对齐方式。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    Left,
    Center,
    Right,
    None,
}

impl TableAlignment {
    pub fn from_core(align: nmd_core::TableAlignment) -> Self {
        match align {
            nmd_core::TableAlignment::Left => Self::Left,
            nmd_core::TableAlignment::Center => Self::Center,
            nmd_core::TableAlignment::Right => Self::Right,
            nmd_core::TableAlignment::None => Self::None,
        }
    }
}

fn sep_marker_for(align: TableAlignment) -> &'static str {
    match align {
        TableAlignment::Left => " :--- ",
        TableAlignment::Center => " :---: ",
        TableAlignment::Right => " ---: ",
        TableAlignment::None => " --- ",
    }
}

fn parse_sep_alignment(cell: &str) -> TableAlignment {
    let t = cell.trim();
    match (t.starts_with(':'), t.ends_with(':')) {
        (true, true) => TableAlignment::Center,
        (true, false) => TableAlignment::Left,
        (false, true) => TableAlignment::Right,
        (false, false) => TableAlignment::None,
    }
}

/// 返回当前光标所在表格列在分隔行中配置的对齐方式。
pub fn table_current_alignment(doc: &Document, offset: usize) -> Option<TableAlignment> {
    let (_, first_line, last_line, _, col) = table_context_at(doc, offset)?;
    let sep_line = first_line + 1;
    if sep_line > last_line {
        return None;
    }
    let ls = doc.line_start(sep_line);
    let le = doc.line_end(sep_line);
    let sep_text = doc.text_slice(ls..le);
    let spans = parse_table_cell_spans(&sep_text);
    let &(cs, ce) = spans.get(col)?;
    Some(parse_sep_alignment(&sep_text[cs..ce]))
}

/// 返回光标所在表格单元格的可编辑字节区间 `(abs_start, abs_end)`（分隔行返回 `None`）。
pub fn table_cell_editable_bounds(doc: &Document, offset: usize) -> Option<(usize, usize)> {
    let (_, first_line, _, cur_line, col) = table_context_at(doc, offset)?;
    if cur_line == first_line + 1 {
        return None;
    }
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let text = doc.text_slice(ls..le);
    let (cs, ce) = table_cell_editable_span(&text, col)?;
    Some((ls + cs, ls + ce))
}

/// 若光标位于表格内，返回整张表格块的源码区间 `start..end`。
pub fn table_block_range(doc: &Document, offset: usize) -> Option<std::ops::Range<usize>> {
    let idx = doc.block_at(offset)?;
    let block = doc.block(idx);
    matches!(block.kind, BlockKind::Table { .. }).then_some(block.start..block.end)
}

/// 返回表格光标位置摘要 `(当前可见行 1-based, 当前列 1-based, 总可见行数, 总列数)`（不含分隔行）。
pub fn table_cursor_summary(doc: &Document, offset: usize) -> Option<(usize, usize, usize, usize)> {
    let (_, first_line, last_line, cur_line, col) = table_context_at(doc, offset)?;
    let cols = table_col_count(doc, first_line);
    let total_lines = last_line - first_line + 1;
    let visible_rows = total_lines
        .saturating_sub(usize::from(total_lines >= 2))
        .max(1);
    let cur_row = if cur_line <= first_line + 1 {
        1
    } else {
        cur_line - first_line
    };
    Some((
        cur_row.min(visible_rows),
        (col + 1).min(cols),
        visible_rows,
        cols,
    ))
}

/// 设置表格当前列的对齐方式（更新分隔行 `---` 标记，单事务原子操作）。
pub fn table_set_alignment(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    align: TableAlignment,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let sep_line = first_line + 1;
    if sep_line > last_line {
        return false;
    }
    let ls = doc.line_start(sep_line);
    let le = doc.line_end(sep_line);
    let sep_text = doc.text_slice(ls..le);
    let spans = parse_table_cell_spans(&sep_text);
    let Some(&(cs, ce)) = spans.get(col) else {
        return false;
    };
    if !sep_text[cs..ce].contains('-') {
        return false;
    }
    let marker = sep_marker_for(align);
    let replace_range_abs = (ls + cs)..(ls + ce);
    let old = doc.delete(replace_range_abs.clone());
    doc.insert(ls + cs, marker);
    history.record_batch(
        vec![
            RopeEdit::Delete {
                range: replace_range_abs,
                text: old,
            },
            RopeEdit::Insert {
                at: ls + cs,
                text: marker.to_string(),
            },
        ],
        CommandKind::Input,
        now,
    );
    let cls = doc.line_start(cur_line);
    let cle = doc.line_end(cur_line);
    let cur_text = doc.text_slice(cls..cle);
    *sel = Selection::collapsed(cls + table_cell_caret_offset(&cur_text, col));
    true
}

/// 切换表格当前列的对齐方式；若与当前对齐一致则重置为默认（无冒号）。
pub fn table_toggle_alignment(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    align: TableAlignment,
    now: std::time::Instant,
) -> bool {
    let target = match table_current_alignment(doc, sel.head) {
        Some(cur) if cur == align => TableAlignment::None,
        _ => align,
    };
    table_set_alignment(doc, sel, history, target, now)
}

/// 在当前表格行上方插入一行（若在表头/分隔行，则插在首条数据行位置），光标落入同列。
pub fn table_insert_row_above(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let insert_after_line = if cur_line >= first_line + 2 {
        cur_line - 1
    } else if first_line < last_line {
        first_line + 1
    } else {
        cur_line
    };
    let anchor = doc.line_end(insert_after_line);
    let cols = table_col_count(doc, first_line);
    let new_row = format!("\n{}", empty_table_row(cols));
    let mut temp_sel = Selection::collapsed(anchor);
    insert_text(doc, &mut temp_sel, history, &new_row, now);
    let target_line = (insert_after_line + 1).min(doc.line_count().saturating_sub(1));
    let tls = doc.line_start(target_line);
    let ttext = doc.text_slice(tls..doc.line_end(target_line));
    *sel = Selection::collapsed(tls + table_cell_caret_offset(&ttext, col));
    true
}

/// 在当前列左侧为整张表格插入一列（单事务原子操作），光标落入新增列。
pub fn table_insert_col_left(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let mut edits = Vec::new();
    for line in (first_line..=last_line).rev() {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let spans = parse_table_cell_spans(&text);
        let insert_rel = spans
            .get(col)
            .map(|&(cs, _)| cs)
            .unwrap_or_else(|| usize::from(text.trim_start().starts_with('|')));
        let has_leading_pipe = insert_rel > 0 && text.as_bytes().get(insert_rel - 1) == Some(&b'|');
        let cell_insert = if line == first_line + 1 {
            if has_leading_pipe {
                " --- |"
            } else {
                "| --- |"
            }
        } else if has_leading_pipe {
            "   |"
        } else {
            "|   |"
        };
        let abs_pos = ls + insert_rel;
        doc.insert(abs_pos, cell_insert);
        edits.push(RopeEdit::Insert {
            at: abs_pos,
            text: cell_insert.to_string(),
        });
    }
    history.record_batch(edits, CommandKind::Input, now);
    let cls = doc.line_start(cur_line);
    let cle = doc.line_end(cur_line);
    let cur_text = doc.text_slice(cls..cle);
    *sel = Selection::collapsed(cls + table_cell_caret_offset(&cur_text, col));
    true
}

fn table_swap_rows(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    rows: (usize, usize, usize),
    col: usize,
    now: std::time::Instant,
) -> bool {
    let (line_a, line_b, target_line_after) = rows;
    let (lo, hi) = (line_a.min(line_b), line_a.max(line_b));
    if lo == hi || hi >= doc.line_count() {
        return false;
    }
    let lo_s = doc.line_start(lo);
    let lo_e = doc.line_end(lo);
    let hi_s = doc.line_start(hi);
    let hi_e = doc.line_end(hi);
    let text_lo = doc.text_slice(lo_s..lo_e);
    let text_hi = doc.text_slice(hi_s..hi_e);
    let mid = doc.text_slice(lo_e..hi_s);
    let swapped = format!("{text_hi}{mid}{text_lo}");
    let mut temp_sel = Selection::collapsed(lo_s);
    replace_range(doc, &mut temp_sel, history, lo_s..hi_e, &swapped, now);
    let tls = doc.line_start(target_line_after);
    let tle = doc.line_end(target_line_after);
    let ttext = doc.text_slice(tls..tle);
    *sel = Selection::collapsed(tls + table_cell_caret_offset(&ttext, col));
    true
}

/// 将当前数据行上移一行（不跨越分隔行进入表头）。
pub fn table_move_row_up(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, _, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if cur_line <= first_line + 2 {
        return false;
    }
    table_swap_rows(
        doc,
        sel,
        history,
        (cur_line - 1, cur_line, cur_line - 1),
        col,
        now,
    )
}

/// 将当前数据行下移一行。
pub fn table_move_row_down(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if cur_line < first_line + 2 || cur_line >= last_line {
        return false;
    }
    table_swap_rows(
        doc,
        sel,
        history,
        (cur_line, cur_line + 1, cur_line + 1),
        col,
        now,
    )
}

fn table_swap_columns(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    lines: (usize, usize, usize),
    cols: (usize, usize, usize),
    now: std::time::Instant,
) -> bool {
    let (first_line, last_line, cur_line) = lines;
    let (col_a, col_b, target_col) = cols;
    let table_start = doc.line_start(first_line);
    let table_end = doc.line_end(last_line);
    let mut new_lines = Vec::with_capacity(last_line - first_line + 1);
    let mut swapped_any = false;
    for line in first_line..=last_line {
        let text = doc.text_slice(doc.line_start(line)..doc.line_end(line));
        let spans = parse_table_cell_spans(&text);
        if col_a >= spans.len() || col_b >= spans.len() {
            new_lines.push(text);
            continue;
        }
        let mut cells: Vec<&str> = spans.iter().map(|&(cs, ce)| &text[cs..ce]).collect();
        cells.swap(col_a, col_b);
        swapped_any = true;
        new_lines.push(format!("|{}|", cells.join("|")));
    }
    if !swapped_any {
        return false;
    }
    let rebuilt = new_lines.join("\n");
    let mut temp_sel = Selection::collapsed(table_start);
    replace_range(
        doc,
        &mut temp_sel,
        history,
        table_start..table_end,
        &rebuilt,
        now,
    );
    let cls = doc.line_start(cur_line);
    let cle = doc.line_end(cur_line);
    let cur_text = doc.text_slice(cls..cle);
    *sel = Selection::collapsed(cls + table_cell_caret_offset(&cur_text, target_col));
    true
}

/// 将当前列与左侧列交换（表头、对齐分隔行与全部数据行同步交换，单事务可撤销）。
pub fn table_move_col_left(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if col == 0 {
        return false;
    }
    table_swap_columns(
        doc,
        sel,
        history,
        (first_line, last_line, cur_line),
        (col - 1, col, col - 1),
        now,
    )
}

/// 将当前列与右侧列交换（表头、对齐分隔行与全部数据行同步交换，单事务可撤销）。
pub fn table_move_col_right(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let cols = table_col_count(doc, first_line);
    if col + 1 >= cols {
        return false;
    }
    table_swap_columns(
        doc,
        sel,
        history,
        (first_line, last_line, cur_line),
        (col, col + 1, col + 1),
        now,
    )
}

/// 复制当前数据行到紧邻下方，并将光标落入新行同列。
pub fn table_duplicate_row(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if cur_line == first_line + 1 {
        return false;
    }
    let ls = doc.line_start(cur_line);
    let le = doc.line_end(cur_line);
    let row_text = doc.text_slice(ls..le);
    let insert_after = if cur_line == first_line && first_line < last_line {
        first_line + 1
    } else {
        cur_line
    };
    let anchor = doc.line_end(insert_after);
    let mut temp_sel = Selection::collapsed(anchor);
    insert_text(doc, &mut temp_sel, history, &format!("\n{row_text}"), now);
    let target_line = (insert_after + 1).min(doc.line_count().saturating_sub(1));
    let tls = doc.line_start(target_line);
    let ttext = doc.text_slice(tls..doc.line_end(target_line));
    *sel = Selection::collapsed(tls + table_cell_caret_offset(&ttext, col));
    true
}

/// 清空当前单元格文本内容但保留表格边框分隔符。
pub fn table_clear_cell(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((cs, ce)) = table_cell_editable_bounds(doc, sel.head) else {
        return false;
    };
    if cs < ce {
        replace_range(doc, sel, history, cs..ce, "", now);
    } else {
        *sel = Selection::collapsed(cs);
    }
    true
}

/// 删除整张表格（含其尾部紧邻换行），单事务可撤销。
pub fn table_delete_table(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some(range) = table_block_range(doc, sel.head) else {
        return false;
    };
    let total = doc.len_bytes();
    let del_range = if range.end < total && doc.text_slice(range.end..range.end + 1) == "\n" {
        range.start..(range.end + 1)
    } else if range.start > 0 && doc.text_slice(range.start - 1..range.start) == "\n" {
        (range.start - 1)..range.end
    } else {
        range
    };
    delete_range(doc, sel, history, del_range, now);
    true
}

/// 将传入文本清洗为单行单元格安全文本：换行合并为空格，未转义 `|` 转为 `\|`。
pub fn sanitize_table_cell_text(raw: &str) -> String {
    let normalized = raw.replace("\r\n", "\n").replace('\r', "\n");
    let joined: Vec<&str> = normalized.split('\n').map(str::trim).collect();
    let single_line = joined
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::with_capacity(single_line.len());
    let mut prev_backslash = false;
    for ch in single_line.chars() {
        if ch == '|' && !prev_backslash {
            out.push_str("\\|");
        } else {
            out.push(ch);
        }
        prev_backslash = ch == '\\' && !prev_backslash;
    }
    out
}

/// 表格内单元格级左右移动（不踩进 `| ` 分隔符，扩展选区时约束在当前单元格内）。
pub fn table_move_left(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((_, first_line, _, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if !extend && !sel.is_empty() {
        *sel = Selection::collapsed(sel.range().start);
        return true;
    }
    if cur_line == first_line + 1 {
        return false;
    }
    let ls = doc.line_start(cur_line);
    let text = doc.text_slice(ls..doc.line_end(cur_line));
    let Some((cs, ce)) = table_cell_editable_span(&text, col) else {
        return false;
    };
    let abs_cs = ls + cs;
    let abs_ce = ls + ce;
    if sel.head > abs_cs {
        let next = cursor::left(doc, sel.head).max(abs_cs).min(abs_ce);
        settled(sel, next, extend);
        return true;
    }
    if extend {
        return true;
    }
    let spans = parse_table_cell_spans(&text);
    if col > 0 && col - 1 < spans.len() {
        if let Some((_, p_ce)) = table_cell_editable_span(&text, col - 1) {
            settled(sel, ls + p_ce, false);
            return true;
        }
    } else if cur_line > first_line {
        let prev_line = if cur_line - 1 == first_line + 1 {
            first_line
        } else {
            cur_line - 1
        };
        let pls = doc.line_start(prev_line);
        let ptext = doc.text_slice(pls..doc.line_end(prev_line));
        let pspans = parse_table_cell_spans(&ptext);
        if !pspans.is_empty()
            && let Some((_, p_ce)) = table_cell_editable_span(&ptext, pspans.len() - 1)
        {
            settled(sel, pls + p_ce, false);
            return true;
        }
    } else if first_line > 0 {
        settled(sel, doc.line_end(first_line - 1), false);
        return true;
    }
    true
}

/// 表格内单元格级向右移动（不踩进 ` |` 分隔符，扩展选区时约束在当前单元格内）。
pub fn table_move_right(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if !extend && !sel.is_empty() {
        *sel = Selection::collapsed(sel.range().end);
        return true;
    }
    if cur_line == first_line + 1 {
        return false;
    }
    let ls = doc.line_start(cur_line);
    let text = doc.text_slice(ls..doc.line_end(cur_line));
    let Some((cs, ce)) = table_cell_editable_span(&text, col) else {
        return false;
    };
    let abs_cs = ls + cs;
    let abs_ce = ls + ce;
    if sel.head < abs_ce {
        let next = cursor::right(doc, sel.head).min(abs_ce).max(abs_cs);
        settled(sel, next, extend);
        return true;
    }
    if extend {
        return true;
    }
    let spans = parse_table_cell_spans(&text);
    if col + 1 < spans.len() {
        if let Some((n_cs, _)) = table_cell_editable_span(&text, col + 1) {
            settled(sel, ls + n_cs, false);
            return true;
        }
    } else if cur_line < last_line {
        let next_line = if cur_line + 1 == first_line + 1 {
            (cur_line + 2).min(last_line)
        } else {
            cur_line + 1
        };
        if next_line != first_line + 1 {
            let nls = doc.line_start(next_line);
            let ntext = doc.text_slice(nls..doc.line_end(next_line));
            if let Some((n_cs, _)) = table_cell_editable_span(&ntext, 0) {
                settled(sel, nls + n_cs, false);
                return true;
            }
        }
    } else if last_line + 1 < doc.line_count() {
        settled(sel, doc.line_start(last_line + 1), false);
        return true;
    }
    true
}

/// 表格单元格内 Home：跳至当前单元格文本开头。
pub fn table_move_home(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((cs, _)) = table_cell_editable_bounds(doc, sel.head) else {
        return false;
    };
    settled(sel, cs, extend);
    true
}

/// 表格单元格内 End：跳至当前单元格文本末尾。
pub fn table_move_end(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((_, ce)) = table_cell_editable_bounds(doc, sel.head) else {
        return false;
    };
    settled(sel, ce, extend);
    true
}

/// 表格单元格内按词向左移动（约束在当前单元格内）。
pub fn table_move_word_left(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((cs, _)) = table_cell_editable_bounds(doc, sel.head) else {
        return false;
    };
    let next = cursor::word_left(doc, sel.head).max(cs);
    settled(sel, next, extend);
    true
}

/// 表格单元格内按词向右移动（约束在当前单元格内）。
pub fn table_move_word_right(doc: &Document, sel: &mut Selection, extend: bool) -> bool {
    let Some((_, ce)) = table_cell_editable_bounds(doc, sel.head) else {
        return false;
    };
    let next = cursor::word_right(doc, sel.head).min(ce);
    settled(sel, next, extend);
    true
}

/// 表格内按列上下跨行移动（自动跳过分隔行并保持逻辑列一致；超出首末行则离开表格）。
pub fn table_move_vertical_row(
    doc: &Document,
    sel: &mut Selection,
    delta: isize,
    extend: bool,
) -> bool {
    if extend {
        return false;
    }
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let cls = doc.line_start(cur_line);
    let ctext = doc.text_slice(cls..doc.line_end(cur_line));
    let char_in_cell = table_cell_editable_span(&ctext, col).map_or(0, |(cs, ce)| {
        let abs_cs = cls + cs;
        let abs_ce = cls + ce;
        let clamped = sel.head.clamp(abs_cs, abs_ce);
        ctext[cs..clamped - cls].chars().count()
    });

    if delta < 0 {
        if cur_line <= first_line {
            if first_line > 0 {
                let prev = first_line - 1;
                *sel = Selection::collapsed(doc.line_end(prev));
                return true;
            }
            return false;
        }
        let target_line = if cur_line - 1 == first_line + 1 {
            first_line
        } else {
            cur_line - 1
        };
        let tls = doc.line_start(target_line);
        let ttext = doc.text_slice(tls..doc.line_end(target_line));
        if let Some((tcs, tce)) = table_cell_editable_span(&ttext, col) {
            let off = ttext[tcs..tce]
                .char_indices()
                .nth(char_in_cell)
                .map_or(tce, |(i, _)| tcs + i);
            *sel = Selection::collapsed(tls + off);
        } else {
            *sel = Selection::collapsed(tls + table_cell_caret_offset(&ttext, col));
        }
        return true;
    }

    if cur_line >= last_line {
        if last_line + 1 < doc.line_count() {
            *sel = Selection::collapsed(doc.line_start(last_line + 1));
            return true;
        }
        return false;
    }
    let mut target_line = cur_line + 1;
    if target_line == first_line + 1 {
        if target_line < last_line {
            target_line += 1;
        } else {
            return false;
        }
    }
    let tls = doc.line_start(target_line);
    let ttext = doc.text_slice(tls..doc.line_end(target_line));
    if let Some((tcs, tce)) = table_cell_editable_span(&ttext, col) {
        let off = ttext[tcs..tce]
            .char_indices()
            .nth(char_in_cell)
            .map_or(tce, |(i, _)| tcs + i);
        *sel = Selection::collapsed(tls + off);
    } else {
        *sel = Selection::collapsed(tls + table_cell_caret_offset(&ttext, col));
    }
    true
}

/// 表格内渐进式全选：第 1 次选当前单元格 -> 第 2 次选整张表格 -> 第 3 次返回 false 交由全选整篇文档。
pub fn table_select_all(doc: &Document, sel: &mut Selection) -> bool {
    let Some(block_range) = table_block_range(doc, sel.head) else {
        return false;
    };
    if let Some((cs, ce)) = table_cell_editable_bounds(doc, sel.head)
        && cs < ce
        && sel.range() != (cs..ce)
        && sel.range() != block_range
    {
        sel.anchor = cs;
        sel.head = ce;
        return true;
    }
    if sel.range() != block_range {
        sel.anchor = block_range.start;
        sel.head = block_range.end;
        return true;
    }
    false
}

fn clear_selection_inside_table_pipes(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let range = sel.range();
    let Some(block_range) = table_block_range(doc, range.start) else {
        return false;
    };
    if range.end > block_range.end {
        return false;
    }
    if range == block_range {
        return table_delete_table(doc, sel, history, now);
    }
    let start_line = doc.line_of(range.start);
    let end_line = doc.line_of(range.end);
    let first_line = doc.line_of(block_range.start);
    let mut edits = Vec::new();
    let mut caret_after = range.start;
    for line in (start_line..=end_line).rev() {
        if line == first_line + 1 {
            continue;
        }
        let ls = doc.line_start(line);
        let text = doc.text_slice(ls..doc.line_end(line));
        let spans = parse_table_cell_spans(&text);
        for col in (0..spans.len()).rev() {
            let Some((cs, ce)) = table_cell_editable_span(&text, col) else {
                continue;
            };
            let abs_s = (ls + cs).max(range.start);
            let abs_e = (ls + ce).min(range.end);
            if abs_s < abs_e {
                let removed = doc.delete(abs_s..abs_e);
                edits.push(RopeEdit::Delete {
                    range: abs_s..abs_e,
                    text: removed,
                });
                caret_after = abs_s;
            }
        }
    }
    if !edits.is_empty() {
        history.record_batch(edits, CommandKind::Delete, now);
    }
    *sel = Selection::collapsed(caret_after.min(doc.len_bytes()));
    true
}

/// 表格内安全 Backspace：保护 `|` 边框不被删毁；跨格选区时只清空单元格内容不破坏列结构。
pub fn table_backspace(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((cs, ce)) = table_cell_editable_bounds(doc, sel.head) else {
        return table_block_range(doc, sel.head).is_some();
    };
    if !sel.is_empty() {
        let range = sel.range();
        if range.start >= cs && range.end <= ce {
            delete_range(doc, sel, history, range, now);
            return true;
        }
        return clear_selection_inside_table_pipes(doc, sel, history, now);
    }
    if sel.head <= cs {
        *sel = Selection::collapsed(cs);
        return true;
    }
    if let Some((prev_start, prev_ch)) = doc_char_before(doc, sel.head)
        && let Some((next_end, next_ch)) = doc_char_at(doc, sel.head)
        && prev_start >= cs
        && next_end <= ce
        && smart_pair_closing(prev_ch).is_some_and(|(close, _)| close == next_ch)
    {
        delete_range(doc, sel, history, prev_start..next_end, now);
        return true;
    }
    let start = cursor::left(doc, sel.head).max(cs);
    delete_range(doc, sel, history, start..sel.head, now);
    true
}

/// 表格内安全 Delete：保护单元格右边界 `|` 不被删毁。
pub fn table_delete_forward(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((cs, ce)) = table_cell_editable_bounds(doc, sel.head) else {
        return table_block_range(doc, sel.head).is_some();
    };
    if !sel.is_empty() {
        let range = sel.range();
        if range.start >= cs && range.end <= ce {
            delete_range(doc, sel, history, range, now);
            return true;
        }
        return clear_selection_inside_table_pipes(doc, sel, history, now);
    }
    if sel.head >= ce {
        *sel = Selection::collapsed(ce);
        return true;
    }
    let end = cursor::right(doc, sel.head).min(ce);
    if end > sel.head {
        delete_range(doc, sel, history, sel.head..end, now);
    }
    true
}

/// 表格内智能粘贴：
/// - 含 `\t` 的制表符表格（Excel/Sheets/Calc TSV）从当前格起铺入多行多列并自动扩充表格尺寸；
/// - 普通文本/多行文本清洗换行并转义 `|` 后安全粘贴到当前单元格。
pub fn table_paste(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    if !text.contains('\t') {
        let safe = sanitize_table_cell_text(text);
        if let Some((cs, ce)) = table_cell_editable_bounds(doc, sel.head) {
            if !sel.is_empty() {
                let r = sel.range();
                if r.start < cs || r.end > ce {
                    *sel = Selection::collapsed(sel.head.clamp(cs, ce));
                }
            }
            insert_text(doc, sel, history, &safe, now);
        } else {
            insert_text(doc, sel, history, &safe, now);
        }
        return true;
    }

    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let mut raw_rows: Vec<&str> = normalized.split('\n').collect();
    if raw_rows.len() > 1 && raw_rows.last().is_some_and(|l| l.is_empty()) {
        raw_rows.pop();
    }
    let grid: Vec<Vec<String>> = raw_rows
        .into_iter()
        .map(|row| row.split('\t').map(sanitize_table_cell_text).collect())
        .collect();
    if grid.is_empty() {
        return true;
    }

    let existing_cols = table_col_count(doc, first_line);
    let max_paste_cols = grid.iter().map(|r| r.len()).max().unwrap_or(1);
    let total_cols = existing_cols.max(col + max_paste_cols);

    let mut table_rows: Vec<Vec<String>> = Vec::with_capacity(last_line - first_line + 1);
    for line in first_line..=last_line {
        let line_text = doc.text_slice(doc.line_start(line)..doc.line_end(line));
        let spans = parse_table_cell_spans(&line_text);
        let mut cells: Vec<String> = spans
            .iter()
            .map(|&(cs, ce)| line_text[cs..ce].trim().to_string())
            .collect();
        while cells.len() < total_cols {
            cells.push(if line == first_line + 1 {
                "---".to_string()
            } else {
                String::new()
            });
        }
        table_rows.push(cells);
    }

    let mut target_row_idx = if cur_line == first_line + 1 {
        2
    } else {
        cur_line - first_line
    };
    let mut last_target_row = target_row_idx;
    let mut last_target_col = col;
    for row_vals in &grid {
        if target_row_idx == 1 {
            target_row_idx = 2;
        }
        while target_row_idx >= table_rows.len() {
            table_rows.push(vec![String::new(); total_cols]);
        }
        for (dc, val) in row_vals.iter().enumerate() {
            let c = col + dc;
            if c < total_cols {
                table_rows[target_row_idx][c] = val.clone();
                last_target_col = c;
            }
        }
        last_target_row = target_row_idx;
        target_row_idx += 1;
    }

    let rebuilt_lines: Vec<String> = table_rows
        .iter()
        .enumerate()
        .map(|(r_idx, cells)| {
            let joined: Vec<String> = cells
                .iter()
                .map(|c| {
                    if r_idx == 1 {
                        let t = if c.is_empty() { "---" } else { c.as_str() };
                        format!(" {t} ")
                    } else if c.is_empty() {
                        "   ".to_string()
                    } else {
                        format!(" {c} ")
                    }
                })
                .collect();
            format!("|{}|", joined.join("|"))
        })
        .collect();
    let table_start = doc.line_start(first_line);
    let table_end = doc.line_end(last_line);
    let mut temp_sel = Selection::collapsed(table_start);
    replace_range(
        doc,
        &mut temp_sel,
        history,
        table_start..table_end,
        &rebuilt_lines.join("\n"),
        now,
    );
    let dest_line = (first_line + last_target_row).min(doc.line_count().saturating_sub(1));
    let dls = doc.line_start(dest_line);
    let dtext = doc.text_slice(dls..doc.line_end(dest_line));
    *sel = Selection::collapsed(dls + table_cell_caret_offset(&dtext, last_target_col));
    true
}

/// 返回当前行中光标 `rel_in_line` 所在的列索引（0-based）。
pub fn table_cell_col_at(line_text: &str, rel_in_line: usize) -> Option<usize> {
    let spans = parse_table_cell_spans(line_text);
    if spans.is_empty() {
        return None;
    }
    Some(
        spans
            .iter()
            .position(|&(cs, ce)| rel_in_line <= ce || (rel_in_line >= cs && rel_in_line <= ce))
            .unwrap_or_else(|| spans.len() - 1),
    )
}

/// 返回表格某列在行内的可编辑文本字节区间 `(cs_edit, ce_edit)`：
/// 至多剥离左右各 1 个格式化留白空格，保留用户在单元格内键入的其余空格。
pub fn table_cell_editable_span(line_text: &str, col: usize) -> Option<(usize, usize)> {
    let spans = parse_table_cell_spans(line_text);
    let &(cs, ce) = spans.get(col)?;
    let raw = &line_text[cs..ce];
    if raw.trim().is_empty() {
        let off = table_cell_caret_offset(line_text, col);
        return Some((off, off));
    }
    let l_ws = usize::from(raw.starts_with(' '));
    let r_ws = usize::from(raw.ends_with(' ') && (ce - cs) > l_ws + 1);
    Some((cs + l_ws, ce - r_ws))
}

fn cell_display_width(s: &str) -> usize {
    s.chars().map(|c| if c.is_ascii() { 1 } else { 2 }).sum()
}

/// 按各列最大显示宽度美化并对齐整张 Markdown 表格源码（单事务原子操作）。
pub fn table_format(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) -> bool {
    let Some((_, first_line, last_line, cur_line, col)) = table_context_at(doc, sel.head) else {
        return false;
    };
    let cols = table_col_count(doc, first_line);
    let mut rows_cells: Vec<Vec<String>> = Vec::with_capacity(last_line - first_line + 1);
    let mut widths = vec![3usize; cols];

    for line in first_line..=last_line {
        let ls = doc.line_start(line);
        let le = doc.line_end(line);
        let text = doc.text_slice(ls..le);
        let spans = parse_table_cell_spans(&text);
        let mut cells = Vec::with_capacity(cols);
        for (c, w) in widths.iter_mut().enumerate() {
            let cell = spans
                .get(c)
                .map(|&(cs, ce)| text[cs..ce].trim().to_string())
                .unwrap_or_default();
            if line != first_line + 1 {
                *w = (*w).max(cell_display_width(&cell));
            }
            cells.push(cell);
        }
        rows_cells.push(cells);
    }

    let mut formatted = Vec::with_capacity(rows_cells.len());
    for (r_idx, cells) in rows_cells.iter().enumerate() {
        let mut row = String::from("|");
        for (c, w) in widths.iter().enumerate() {
            let cell = cells.get(c).map(String::as_str).unwrap_or("");
            if r_idx == 1 {
                let left_colon = cell.starts_with(':');
                let right_colon = cell.ends_with(':');
                let dashes = w
                    .saturating_sub(usize::from(left_colon) + usize::from(right_colon))
                    .max(1);
                row.push(' ');
                if left_colon {
                    row.push(':');
                }
                for _ in 0..dashes {
                    row.push('-');
                }
                if right_colon {
                    row.push(':');
                }
                row.push(' ');
            } else {
                let dw = cell_display_width(cell);
                let pad = w.saturating_sub(dw);
                row.push(' ');
                row.push_str(cell);
                for _ in 0..pad {
                    row.push(' ');
                }
                row.push(' ');
            }
            row.push('|');
        }
        formatted.push(row);
    }

    let new_table = formatted.join("\n");
    let table_start = doc.line_start(first_line);
    let table_end = doc.line_end(last_line);
    if doc.text_slice(table_start..table_end) == new_table {
        return true;
    }
    let mut temp_sel = Selection::collapsed(table_start);
    replace_range(
        doc,
        &mut temp_sel,
        history,
        table_start..table_end,
        &new_table,
        now,
    );
    let target_line = cur_line.min(doc.line_count().saturating_sub(1));
    let cls = doc.line_start(target_line);
    let cle = doc.line_end(target_line);
    let cur_text = doc.text_slice(cls..cle);
    *sel = Selection::collapsed(cls + table_cell_caret_offset(&cur_text, col));
    true
}

/// 在光标处插入指定行列数的 Markdown 表格，并将光标置于首格。
pub fn table_insert_grid(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    rows: usize,
    cols: usize,
    now: std::time::Instant,
) {
    let cols = cols.clamp(1, 10);
    let data_rows = rows.clamp(2, 12) - 1;
    let mut lines = Vec::with_capacity(data_rows + 2);
    let header: Vec<String> = (1..=cols).map(|c| format!("列 {c}")).collect();
    lines.push(format!("| {} |", header.join(" | ")));
    let sep: Vec<&str> = vec!["---"; cols];
    lines.push(format!("| {} |", sep.join(" | ")));
    for _ in 0..data_rows {
        let blanks: Vec<&str> = vec!["  "; cols];
        lines.push(format!("| {} |", blanks.join(" | ")));
    }
    let table_md = lines.join("\n");
    let start = sel.range().start;
    let cur_line = doc.line_of(start.min(doc.len_bytes()));
    let cur_line_empty = doc
        .text_slice(doc.line_start(cur_line)..doc.line_end(cur_line))
        .trim()
        .is_empty();
    let prefix = if cur_line_empty { "" } else { "\n\n" };
    let snippet = format!("{prefix}{table_md}");
    insert_text(doc, sel, history, &snippet, now);
    let caret = start + prefix.len() + 2;
    *sel = Selection::collapsed(caret.min(doc.len_bytes()));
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
        let mut sel = Selection { anchor: 0, head: 6 };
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
            doc.blocks()
                .iter()
                .map(|b| b.kind.clone())
                .collect::<Vec<_>>(),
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
        let mut sel = Selection { anchor: 0, head: 6 };
        paste(&mut doc, &mut sel, &mut hist, "XY", t(0));
        assert_eq!(doc.to_markdown(), "XY\n丙丁");
        // 粘贴含换行文本 → 结构由解析器派生
        paste(&mut doc, &mut sel, &mut hist, "\n\n新段", t(100));
        assert_eq!(doc.to_markdown(), "XY\n\n新段\n丙丁");
        doc.check_invariants();
    }

    #[test]
    fn enter_continues_nested_list_and_unindents() {
        let mut doc = Document::from_markdown("  - 子项");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.len_bytes());
        enter(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "  - 子项\n  - ");

        // 在空子项按 Enter：反缩进 2 空格变为根项
        enter(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "  - 子项\n- ");

        // 再在空根项按 Enter：退出列表
        enter(&mut doc, &mut sel, &mut hist, t(200));
        assert_eq!(doc.to_markdown(), "  - 子项\n");
    }

    #[test]
    fn indent_and_outdent_list() {
        let mut doc = Document::from_markdown("- 项 1\n- 项 2");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        indent(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "  - 项 1\n- 项 2");
        assert_eq!(sel.head, 2);

        outdent(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "- 项 1\n- 项 2");
        assert_eq!(sel.head, 0);
    }

    #[test]
    fn table_tab_and_enter_navigation_and_mutations() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut hist = History::new();
        // 光标置于表头第 1 格
        let mut sel = Selection::collapsed(2);
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.text_slice(sel.range()), "B");

        // 再按 Tab 跳过分隔行到数据行第 1 格
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(100)));
        assert_eq!(doc.text_slice(sel.range()), "1");

        // Shift+Tab 退回表头第 2 格
        assert!(table_prev_cell(&mut doc, &mut sel));
        assert_eq!(doc.text_slice(sel.range()), "B");

        // 跳到末尾格并再次 Tab 自动增行
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(200)));
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(300)));
        assert_eq!(doc.text_slice(sel.range()), "2");
        assert!(table_next_cell(&mut doc, &mut sel, &mut hist, t(400)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n|   |   |"
        );

        // 在末尾空行按 Enter 退出表格
        enter(&mut doc, &mut sel, &mut hist, t(500));
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |\n\n");
        doc.check_invariants();
    }

    #[test]
    fn table_insert_and_delete_row_and_col() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(doc.line_start(2) + 2); // 第 1 列 "1"

        assert!(table_insert_col_right(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| --- | --- | --- |\n| 1 |   | 2 |"
        );

        // 撤销原子恢复整列
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |");

        // 插入行并删除该行
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_insert_row_below(
            &mut doc,
            &mut sel,
            &mut hist,
            t(100)
        ));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n|   |   |"
        );
        assert!(table_delete_current_row(
            &mut doc,
            &mut sel,
            &mut hist,
            t(200)
        ));
        assert_eq!(doc.to_markdown(), "| A | B |\n| --- | --- |\n| 1 | 2 |");

        // 删除第 1 列
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_delete_current_col(
            &mut doc,
            &mut sel,
            &mut hist,
            t(300)
        ));
        assert_eq!(doc.to_markdown(), "| B |\n| --- |\n| 2 |");
        doc.check_invariants();
    }

    #[test]
    fn table_alignment_updates_delimiter_row() {
        let mut doc = Document::from_markdown("| A | B |\n| --- | --- |\n| 1 | 2 |");
        let mut sel = Selection::collapsed(doc.line_start(2) + 6); // 第二列
        let mut hist = History::new();
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Center,
            t(0)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| :---: |"));
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Right,
            t(100)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| ---: |"));
        assert!(table_set_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Left,
            t(200)
        ));
        assert!(doc.text_slice(0..doc.len_bytes()).contains("| :--- |"));
    }

    #[test]
    fn indent_with_four_spaces_roundtrip() {
        let mut doc = Document::from_markdown("hello");
        let mut sel = Selection::collapsed(2);
        let mut hist = History::new();
        indent_with(&mut doc, &mut sel, &mut hist, 4, t(0));
        assert_eq!(doc.to_markdown(), "    hello");
        assert_eq!(sel.head, 6);
        outdent_with(&mut doc, &mut sel, &mut hist, 4, t(100));
        assert_eq!(doc.to_markdown(), "hello");
        assert_eq!(sel.head, 2);
    }

    #[test]
    fn wrap_or_insert_pair_handles_collapsed_and_toggle() {
        let mut doc = Document::from_markdown("hello");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(5);
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(0));
        assert_eq!(doc.to_markdown(), "hello``");
        assert_eq!(sel.head, 6);

        // 再按一次空对自动剥离
        wrap_or_insert_pair(&mut doc, &mut sel, &mut hist, "`", "`", t(1000));
        assert_eq!(doc.to_markdown(), "hello");
        assert_eq!(sel.head, 5);
    }

    #[test]
    fn insert_link_adapts_to_selection_and_url() {
        let mut doc = Document::from_markdown("Rust https://rust-lang.org");
        let mut hist = History::new();
        let mut sel = Selection { anchor: 0, head: 4 };
        insert_link(&mut doc, &mut sel, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "[Rust](url) https://rust-lang.org");
        assert_eq!(doc.text_slice(sel.range()), "url");

        let mut doc2 = Document::from_markdown("https://example.com");
        let mut sel2 = Selection {
            anchor: 0,
            head: 19,
        };
        insert_link(&mut doc2, &mut sel2, &mut hist, t(1000));
        assert_eq!(doc2.to_markdown(), "[](https://example.com)");
        assert_eq!(sel2.head, 1);
    }

    #[test]
    fn toggle_line_prefix_formats_and_strips_atomically() {
        let mut doc = Document::from_markdown("第一行\n第二行");
        let mut hist = History::new();
        let mut sel = Selection {
            anchor: 0,
            head: doc.len_bytes(),
        };

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Ordered, t(0));
        assert_eq!(doc.to_markdown(), "1. 第一行\n2. 第二行");

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Task, t(1000));
        assert_eq!(doc.to_markdown(), "- [ ] 第一行\n- [ ] 第二行");

        toggle_line_prefix(&mut doc, &mut sel, &mut hist, LinePrefixMode::Task, t(2000));
        assert_eq!(doc.to_markdown(), "第一行\n第二行");

        toggle_line_prefix(
            &mut doc,
            &mut sel,
            &mut hist,
            LinePrefixMode::Quote,
            t(3000),
        );
        assert_eq!(doc.to_markdown(), "> 第一行\n> 第二行");
    }

    #[test]
    fn move_lines_and_duplicate_preserve_relative_caret() {
        let mut doc = Document::from_markdown("alpha\nbeta\ngamma");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(8); // "be|ta"

        assert!(move_lines_up(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(doc.to_markdown(), "beta\nalpha\ngamma");
        assert_eq!(sel.head, 2);

        assert!(move_lines_down(&mut doc, &mut sel, &mut hist, t(1000)));
        assert_eq!(doc.to_markdown(), "alpha\nbeta\ngamma");
        assert_eq!(sel.head, 8);

        duplicate_lines(&mut doc, &mut sel, &mut hist, t(2000));
        assert_eq!(doc.to_markdown(), "alpha\nbeta\nbeta\ngamma");
        assert_eq!(doc.line_of(sel.head), 2);
    }

    #[test]
    fn smart_pair_inserts_skips_wraps_and_deletes_pairs() {
        let mut doc = Document::from_markdown("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);

        // 自动补全中文括号并将光标置于中间
        insert_smart_text(&mut doc, &mut sel, &mut hist, "「", t(0));
        assert_eq!(doc.to_markdown(), "「」");
        assert_eq!(sel.head, "「".len());

        // 空配对内 Backspace 一并删除左右括号
        smart_backspace(&mut doc, &mut sel, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "");
        assert_eq!(sel.head, 0);

        // 英文括号输入内容后按右括号跳过
        insert_smart_text(&mut doc, &mut sel, &mut hist, "(", t(200));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "x", t(300));
        insert_smart_text(&mut doc, &mut sel, &mut hist, ")", t(400));
        assert_eq!(doc.to_markdown(), "(x)");
        assert_eq!(sel.head, 3);

        // 单词内单引号不自动补全（如 don't）
        insert_smart_text(&mut doc, &mut sel, &mut hist, " don", t(500));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "'", t(600));
        insert_smart_text(&mut doc, &mut sel, &mut hist, "t", t(700));
        assert_eq!(doc.to_markdown(), "(x) don't");

        // 选中文本按 `$` 或 `*` 直接包裹
        sel = Selection { anchor: 1, head: 2 }; // 选中 x
        insert_smart_text(&mut doc, &mut sel, &mut hist, "$", t(800));
        assert_eq!(doc.to_markdown(), "($x$) don't");
    }

    #[test]
    fn table_format_and_insert_grid() {
        let mut doc = Document::from_markdown("| A | 名称 |\n| :--- | ---: |\n| 1234 | 甲 |");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(2);
        assert!(table_format(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A    | 名称 |\n| :--- | ---: |\n| 1234 | 甲   |"
        );

        let mut doc2 = Document::from_markdown("");
        let mut sel2 = Selection::collapsed(0);
        table_insert_grid(&mut doc2, &mut sel2, &mut hist, 2, 3, t(100));
        assert_eq!(
            doc2.to_markdown(),
            "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n|    |    |    |"
        );
        assert_eq!(sel2.head, 2);
    }

    #[test]
    fn table_insert_above_left_move_duplicate_clear_and_delete() {
        let mut doc = Document::from_markdown("| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |");
        let mut hist = History::new();
        // 第二行第 1 列 ("3")
        let row3_col0 = doc.line_start(3) + 2;
        let mut sel = Selection::collapsed(row3_col0);

        // 上方插入行
        assert!(table_insert_row_above(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n|   |   |\n| 3 | 4 |"
        );
        assert_eq!(doc.line_of(sel.head), 3);

        // 撤销恢复
        hist.undo(&mut doc);
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 在第 2 列左侧插入列
        sel = Selection::collapsed(doc.line_start(2) + 6); // "2"
        assert!(table_insert_col_left(&mut doc, &mut sel, &mut hist, t(100)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| :--- | --- | ---: |\n| 1 |   | 2 |\n| 3 |   | 4 |"
        );

        // 左移新增列到第 0 列
        assert!(table_move_col_left(&mut doc, &mut sel, &mut hist, t(200)));
        assert_eq!(
            doc.to_markdown(),
            "|   | A | B |\n| --- | :--- | ---: |\n|   | 1 | 2 |\n|   | 3 | 4 |"
        );
        // 右移回来
        assert!(table_move_col_right(&mut doc, &mut sel, &mut hist, t(250)));
        assert_eq!(
            doc.to_markdown(),
            "| A |   | B |\n| :--- | --- | ---: |\n| 1 |   | 2 |\n| 3 |   | 4 |"
        );
        // 删掉新增列
        assert!(table_delete_current_col(
            &mut doc,
            &mut sel,
            &mut hist,
            t(300)
        ));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 数据行上移与下移（不可跨分隔行进表头）
        sel = Selection::collapsed(doc.line_start(3) + 2); // "3"
        assert!(table_move_row_up(&mut doc, &mut sel, &mut hist, t(400)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 3 | 4 |\n| 1 | 2 |"
        );
        // 已经在首条数据行：不能再上移跨过分隔行
        assert!(!move_lines_up(&mut doc, &mut sel, &mut hist, t(450)));

        // 下移回原位
        assert!(table_move_row_down(&mut doc, &mut sel, &mut hist, t(500)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |"
        );

        // 复制当前行
        assert!(table_duplicate_row(&mut doc, &mut sel, &mut hist, t(600)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |\n| 3 | 4 |"
        );

        // 清空单元格
        assert!(table_clear_cell(&mut doc, &mut sel, &mut hist, t(700)));
        assert_eq!(
            doc.to_markdown(),
            "| A | B |\n| :--- | ---: |\n| 1 | 2 |\n| 3 | 4 |\n|  | 4 |"
        );

        // 切换对齐状态（含恢复默认）
        assert_eq!(
            table_current_alignment(&doc, doc.line_start(2) + 2),
            Some(TableAlignment::Left)
        );
        sel = Selection::collapsed(doc.line_start(2) + 2);
        assert!(table_toggle_alignment(
            &mut doc,
            &mut sel,
            &mut hist,
            TableAlignment::Left,
            t(800)
        ));
        assert_eq!(
            table_current_alignment(&doc, sel.head),
            Some(TableAlignment::None)
        );

        // 删除整张表格
        assert!(table_delete_table(&mut doc, &mut sel, &mut hist, t(900)));
        assert_eq!(doc.to_markdown(), "");
        doc.check_invariants();
    }

    #[test]
    fn table_navigation_pipe_protection_select_all_and_tsv_paste() {
        let mut doc = Document::from_markdown(
            "| 姓名 | 个人简介很长的一段文字 |\n| --- | --- |\n| 张三 | 简短 |",
        );
        let mut hist = History::new();

        // 竖向移动严格保持逻辑列（不因第一行第二列更长而漂移列）
        let row0_col1 = doc.to_markdown().find("个人简介").unwrap();
        let mut sel = Selection::collapsed(row0_col1); // 第 0 行第 2 列
        assert_eq!(table_cursor_summary(&doc, sel.head), Some((1, 2, 2, 2)));
        assert!(table_move_vertical_row(&doc, &mut sel, 1, false));
        assert_eq!(table_cursor_summary(&doc, sel.head), Some((2, 2, 2, 2)));
        assert_eq!(doc.line_of(sel.head), 2);
        assert_eq!(
            table_cell_col_at(
                &doc.text_slice(doc.line_start(2)..doc.line_end(2)),
                sel.head - doc.line_start(2)
            ),
            Some(1)
        );

        // Home / End 停留在当前单元格内部
        assert!(table_move_home(&doc, &mut sel, false));
        let (cs, ce) = table_cell_editable_bounds(&doc, sel.head).unwrap();
        assert_eq!(sel.head, cs);
        assert!(table_move_end(&doc, &mut sel, false));
        assert_eq!(sel.head, ce);

        // 在单元格开头 Backspace 不会删坏 '|' 边框
        sel = Selection::collapsed(cs);
        assert!(table_backspace(&mut doc, &mut sel, &mut hist, t(0)));
        assert_eq!(
            doc.to_markdown(),
            "| 姓名 | 个人简介很长的一段文字 |\n| --- | --- |\n| 张三 | 简短 |"
        );

        // 渐进式全选：单元格 -> 整表 -> false（整篇文档）
        sel = Selection::collapsed(cs + 1);
        assert!(table_select_all(&doc, &mut sel));
        assert_eq!(sel.range(), cs..ce);
        assert!(table_select_all(&doc, &mut sel));
        assert_eq!(sel.range(), 0..doc.len_bytes());
        assert!(!table_select_all(&doc, &mut sel));

        // 单格多行含 `|` 粘贴自动清洗
        sel = Selection::collapsed(cs);
        assert!(table_paste(
            &mut doc,
            &mut sel,
            &mut hist,
            "第一行\n含|竖线",
            t(100)
        ));
        assert!(doc.to_markdown().contains("第一行 含\\|竖线"));

        // TSV 多行多列粘贴自动扩充列数与行数
        let mut doc_grid = Document::from_markdown("| C1 | C2 |\n| --- | --- |\n| a | b |");
        let mut sel_grid = Selection::collapsed(doc_grid.line_start(2) + 2); // 第 2 行第 0 列
        assert!(table_paste(
            &mut doc_grid,
            &mut sel_grid,
            &mut hist,
            "x1\tx2\tx3\ny1\ty2\ty3\n",
            t(200)
        ));
        assert_eq!(
            doc_grid.to_markdown(),
            "| C1 | C2 |   |\n| --- | --- | --- |\n| x1 | x2 | x3 |\n| y1 | y2 | y3 |"
        );
        doc_grid.check_invariants();
    }
}

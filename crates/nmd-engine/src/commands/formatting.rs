//! 行内标记包裹、链接/代码块插入、列表/引用前缀切换与整行移动复制命令。

use nmd_core::parser;
use nmd_core::{BlockKind, Document, ListMarker};

use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

use super::editing::{delete_range, insert_text, insert_text_as, replace_range, replace_range_as};
use super::table::{table_duplicate_row, table_move_row_down, table_move_row_up};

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
            CommandKind::Format,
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
            CommandKind::Format,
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

fn insert_fenced_block(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    fence: &str,
    now: std::time::Instant,
) {
    let range = sel.range();
    let line = doc.line_of(range.start.min(doc.len_bytes()));
    let at_line_start = range.start == doc.line_start(line);
    let lead = if at_line_start { "" } else { "\n" };
    let open_len = lead.len() + fence.len() + 1;
    if range.is_empty() {
        let pos = range.start;
        let snippet = format!("{lead}{fence}\n\n{fence}");
        insert_text(doc, sel, history, &snippet, now);
        *sel = Selection::collapsed(pos + open_len);
    } else {
        let inner = doc.text_slice(range.clone());
        let snippet = format!("{lead}{fence}\n{inner}\n{fence}");
        let inner_start = range.start + open_len;
        let inner_len = inner.len();
        replace_range(doc, sel, history, range, &snippet, now);
        *sel = Selection {
            anchor: inner_start,
            head: inner_start + inner_len,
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
    insert_fenced_block(doc, sel, history, "```", now);
}

/// 插入 `$$ ... $$` 块级数学公式：有选区则包裹选区，无选区则插入空围栏并将光标置于公式行。
pub fn insert_math_block(
    doc: &mut Document,
    sel: &mut Selection,
    history: &mut History,
    now: std::time::Instant,
) {
    insert_fenced_block(doc, sel, history, "$$", now);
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
        history.record_batch(edits, CommandKind::Format, now);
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
    replace_range_as(
        doc,
        sel,
        history,
        full_range,
        &swapped,
        CommandKind::Edit,
        now,
    );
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
    replace_range_as(
        doc,
        sel,
        history,
        full_range,
        &swapped,
        CommandKind::Edit,
        now,
    );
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
    insert_text_as(
        doc,
        &mut temp_sel,
        history,
        &insert_str,
        CommandKind::Edit,
        now,
    );
    sel.anchor = (old_anchor + shift).min(doc.len_bytes());
    sel.head = (old_head + shift).min(doc.len_bytes());
}

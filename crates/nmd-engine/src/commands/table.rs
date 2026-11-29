//! 表格交互编辑命令（单元格定位、Tab/Enter 跳格、行列增删移动、对齐整理与 TSV 粘贴）。

use nmd_core::{BlockKind, Document};

use crate::cursor;
use crate::history::{CommandKind, History, RopeEdit};
use crate::selection::Selection;

use super::editing::{
    delete_range, doc_char_at, doc_char_before, insert_text, replace_range, settled,
    smart_pair_closing,
};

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

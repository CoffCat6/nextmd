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
    let mut target_caret = sel.head;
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
        if line == cur_line {
            target_caret = abs_pos + if after_pipe { 1 } else { 3 };
        }
        edits.push(RopeEdit::Insert {
            at: abs_pos,
            text: cell_insert.to_string(),
        });
    }
    history.record_batch(edits, CommandKind::Input, now);
    *sel = Selection::collapsed(target_caret.min(doc.len_bytes()));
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
    let marker = match align {
        TableAlignment::Left => " :--- ",
        TableAlignment::Center => " :---: ",
        TableAlignment::Right => " ---: ",
    };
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
}

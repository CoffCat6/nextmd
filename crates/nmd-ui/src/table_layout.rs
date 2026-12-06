//! Markdown 表格双阶段列宽协商算法（Two-Phase Column Width Negotiation）。
//!
//! 背景：
//! GPUI 底层布局引擎 Taffy 仅实现 Flexbox 与 CSS Grid，不具备 HTML 浏览器的
//! `display: table` 自动两阶段列宽协商算法。若简单采用均匀切分 (`width / cols`)
//! 或简单 flex 弹性，极易导致：
//! 1. 列错位（不同行各自计算列宽时，竖向网格线无法对齐）。
//! 2. 单字换行（列宽被极度压缩，中英文字符逐字折行）。
//! 3. 撑爆容器（无最小/最大约束，长文本单行横向溢出）。
//!
//! 本模块实现标准的两阶段协商布局算法：
//! - Phase 1（内禀测量）：遍历整块表格的所有行，统计每列的 min-content（不可拆分词/字符的最窄宽度）
//!   和 max-content（整单元格不折行最宽宽度）。
//! - Phase 2（宽度协商）：根据容器可用宽度与各列的弹性空间，按比例分配列宽：
//!   * 空间充裕时，根据 max-content 比例分配，不无节制拉伸小列。
//!   * 空间受限时，基于 (max - min) 弹性系数压缩宽列，小列（如序号、状态、勾选框）保持紧凑。
//!   * 空间极度不足时，下限不低于 min-content，整表向右平滑溢出，彻底杜绝单字换行。
//! - Phase 3（行高估算）：支持单元格折行后的高度自适应，保证虚拟滚动与绘制对齐。

use gpui::{Pixels, px};
use nmd_core::TableAlignment;
use std::sync::Arc;

/// 表格布局计算结果。
#[derive(Clone, Debug, PartialEq)]
pub struct TableLayout {
    /// 各列协商宽度 (长度等于有效列数)。
    pub col_widths: Arc<Vec<Pixels>>,
    /// 表格总协商宽度 (`sum(col_widths)`).
    pub table_width: Pixels,
    /// 表格每行的高度（包含表头、分隔行与数据行；分隔行在渲染态为 0）。
    pub row_heights: Vec<Pixels>,
}

/// 估算纯文本在指定字号下的视觉宽度。
pub fn estimate_text_width(text: &str, font_size: Pixels) -> Pixels {
    let fs = f32::from(font_size);
    let mut w = 0.0f32;
    for c in text.chars() {
        if c.is_ascii() {
            if c == ' ' || matches!(c, 'i' | 'l' | '!' | '|' | ':' | ';' | '\'' | '.' | ',') {
                w += fs * 0.28;
            } else if matches!(c, 'm' | 'w' | 'M' | 'W' | '@' | '%') {
                w += fs * 0.82;
            } else if c.is_ascii_uppercase() {
                w += fs * 0.65;
            } else {
                w += fs * 0.54;
            }
        } else {
            // CJK 汉字与全角标点通常为 1.0em
            w += fs * 1.02;
        }
    }
    px(w)
}

/// 把单元格按行内代码切分为 `(是否为代码, 文本)`。
///
/// 代码片段（反引号之间）保留原文，按等宽字体计量；其余部分取渲染后的文字，
/// 粗体、链接等标记不占宽度。
fn cell_segments(raw_cell: &str) -> Vec<(bool, String)> {
    raw_cell
        .split('`')
        .enumerate()
        .map(|(ix, segment)| {
            let is_code = ix % 2 == 1;
            let text = if is_code {
                segment.to_string()
            } else {
                clean_cell_text(segment)
            };
            (is_code, text)
        })
        .collect()
}

/// 估算行内代码的视觉宽度：等宽字体每个 ASCII 字符约 0.6em，取 0.62 留出余量。
fn estimate_code_width(text: &str, font_size: Pixels) -> Pixels {
    let fs = f32::from(font_size);
    let mut w = 0.0f32;
    for c in text.chars() {
        w += if c.is_ascii() { fs * 0.62 } else { fs * 1.02 };
    }
    px(w)
}

/// 单元格渲染后的总宽度。
fn cell_text_width(raw_cell: &str, font_size: Pixels) -> Pixels {
    let mut total = 0.0f32;
    for (is_code, text) in cell_segments(raw_cell) {
        total += f32::from(if is_code {
            estimate_code_width(&text, font_size)
        } else {
            estimate_text_width(&text, font_size)
        });
    }
    px(total)
}

/// 计算单元格文本的最小内容宽度（不可拆分片段的最宽者）。
///
/// 中文任何汉字间均可换行（min-content 为单个汉字宽）；
/// 英文不可在单词中间折行（min-content 为最长连续单词宽）。
/// 行内代码整体算一个片段：标识符、路径、命令被从中间拆到两行会难以阅读。
/// 单个片段的宽度以 `token_cap` 封顶，避免一个超长片段把整列撑出容器。
fn estimate_min_content_width(raw_cell: &str, font_size: Pixels, token_cap: f32) -> Pixels {
    let mut max_token_w = px(0.);
    {
        let push_token = |token: &str, max_token_w: &mut Pixels| {
            if !token.is_empty() {
                *max_token_w = (*max_token_w).max(estimate_text_width(token, font_size));
            }
        };
        for (is_code, text) in cell_segments(raw_cell) {
            if is_code {
                max_token_w = max_token_w.max(estimate_code_width(&text, font_size));
                continue;
            }
            let mut cur_token = String::new();
            for c in text.chars() {
                if c == ' ' || c == '\t' || c == '-' || c == '/' || c == '_' {
                    push_token(&cur_token, &mut max_token_w);
                    cur_token.clear();
                } else if !c.is_ascii() {
                    push_token(&cur_token, &mut max_token_w);
                    cur_token.clear();
                    // 单个中文字符的宽度
                    let mut s = String::new();
                    s.push(c);
                    push_token(&s, &mut max_token_w);
                } else {
                    cur_token.push(c);
                }
            }
            push_token(&cur_token, &mut max_token_w);
        }
    }
    px(f32::from(max_token_w).min(token_cap.max(0.0)))
}

/// 提取单元格展示文本（去除常见行内语法标记对长度的影响）。
fn clean_cell_text(raw_cell: &str) -> String {
    let trimmed = raw_cell.trim();
    let (_, rendered) = nmd_core::inline::parse_inline(trimmed);
    rendered.text
}

/// 对表格块进行两阶段列宽协商与行高计算。
pub fn compute_table_layout(
    table_text: &str,
    alignments: &[TableAlignment],
    available_width: Pixels,
    base_font_size: Pixels,
) -> TableLayout {
    let lines: Vec<&str> = table_text.lines().collect();
    if lines.is_empty() {
        return TableLayout {
            col_widths: Arc::new(Vec::new()),
            table_width: px(0.),
            row_heights: Vec::new(),
        };
    }

    // 单元格左右总内边距 (8px * 2) + 边框安全余量 (4px)
    let cell_padding = px(20.);
    let min_col_floor = px(56.);

    // 解析每行切分出来的单元格
    let mut parsed_rows = Vec::with_capacity(lines.len());
    let mut max_cols = alignments.len();

    for line in &lines {
        let cells = nmd_core::parser::split_table_cells(line);
        max_cols = max_cols.max(cells.len());
        parsed_rows.push(cells);
    }
    let num_cols = max_cols.max(1);

    // Phase 1: 测量各列的 min-content 和 max-content 宽度
    let mut col_min = vec![min_col_floor; num_cols];
    let mut col_max = vec![min_col_floor; num_cols];

    for (row_idx, cells) in parsed_rows.iter().enumerate() {
        // 第 1 行为分隔行 (| --- | --- |)，不参与内容宽度测量
        if row_idx == 1 {
            continue;
        }

        for (col_idx, raw_cell) in cells.iter().enumerate() {
            if col_idx >= num_cols {
                break;
            }
            let text_max = cell_text_width(raw_cell, base_font_size);
            let text_min = estimate_min_content_width(
                raw_cell,
                base_font_size,
                f32::from(available_width) * 0.6,
            );

            let cell_max = (text_max + cell_padding).max(min_col_floor);
            let cell_min = (text_min + cell_padding).max(min_col_floor);

            col_max[col_idx] = col_max[col_idx].max(cell_max);
            col_min[col_idx] = col_min[col_idx].max(cell_min);
        }
    }

    // 确保 col_max >= col_min
    for c in 0..num_cols {
        if col_max[c] < col_min[c] {
            col_max[c] = col_min[c];
        }
    }

    // Phase 2: 两阶段宽度分配
    let sum_min: f32 = col_min.iter().map(|&w| f32::from(w)).sum();
    let sum_max: f32 = col_max.iter().map(|&w| f32::from(w)).sum();
    let avail = f32::from(available_width).max(sum_min);

    let mut col_widths = vec![px(0.); num_cols];

    if avail >= sum_max {
        // 容器空间充裕：所有内容无需折行
        if sum_max >= avail * 0.72 || avail <= 800.0 {
            // 填满可用容器宽度（等比例按 max_content 展开）
            let scale = if sum_max > 0.0 { avail / sum_max } else { 1.0 };
            let mut allocated = 0.0f32;
            for c in 0..num_cols {
                if c == num_cols - 1 {
                    col_widths[c] = px((avail - allocated).max(f32::from(col_min[c])));
                } else {
                    let w = (f32::from(col_max[c]) * scale).max(f32::from(col_min[c]));
                    col_widths[c] = px(w);
                    allocated += w;
                }
            }
        } else {
            // 大宽屏上内容较短时，适度放大 15%~25%，不无节制横向撑爆
            let target_w = (sum_max * 1.2).min(avail);
            let scale = if sum_max > 0.0 {
                target_w / sum_max
            } else {
                1.0
            };
            for c in 0..num_cols {
                col_widths[c] = px((f32::from(col_max[c]) * scale).max(f32::from(col_min[c])));
            }
        }
    } else if avail > sum_min {
        // 容器空间受限但高于最小极限：宽列分担折行，小列保持最小/紧凑
        let extra = avail - sum_min;
        let mut flex = Vec::with_capacity(num_cols);
        for c in 0..num_cols {
            let f = (f32::from(col_max[c]) - f32::from(col_min[c])).max(1.0);
            flex.push(f);
        }
        let total_flex: f32 = flex.iter().sum();
        let mut allocated = 0.0f32;

        for c in 0..num_cols {
            if c == num_cols - 1 {
                let last_w = (avail - sum_min + f32::from(col_min[c]) - allocated)
                    .max(f32::from(col_min[c]));
                col_widths[c] = px(last_w);
            } else {
                let share = extra * (flex[c] / total_flex);
                let w = f32::from(col_min[c]) + share;
                col_widths[c] = px(w);
                allocated += share;
            }
        }
    } else {
        // 容器极度狭窄：保持各列 min_content 保证中英文可读，杜绝单字换行
        col_widths[..num_cols].copy_from_slice(&col_min[..num_cols]);
    }

    let total_table_width = px(col_widths.iter().map(|&w| f32::from(w)).sum());

    // Phase 3: 行高自适应估算
    let base_row_h = (base_font_size * 1.55).max(px(32.));
    let line_step = base_font_size * 1.35;
    let mut row_heights = Vec::with_capacity(parsed_rows.len());

    for (row_idx, cells) in parsed_rows.iter().enumerate() {
        if row_idx == 1 {
            // 分隔行在渲染态不占位
            row_heights.push(px(0.));
            continue;
        }

        let mut max_lines = 1usize;
        for (col_idx, raw_cell) in cells.iter().enumerate() {
            if col_idx >= num_cols {
                break;
            }
            let col_w = col_widths[col_idx];
            let usable_w = (col_w - cell_padding).max(px(10.));
            let text_w = cell_text_width(raw_cell, base_font_size);
            // 留 1px 容差：文字恰好占满列宽时，浮点舍入不应被算成「多出一行」
            if text_w > usable_w + px(1.0) {
                let lines_needed =
                    (f32::from(text_w - px(0.5)) / f32::from(usable_w)).ceil() as usize;
                // 最大折行限制在 6 行，避免单个异常长文本占据数千像素
                max_lines = max_lines.max(lines_needed.min(6));
            }
        }

        let row_h = base_row_h + px(f32::from(line_step) * (max_lines - 1) as f32);
        row_heights.push(row_h);
    }

    TableLayout {
        col_widths: Arc::new(col_widths),
        table_width: total_table_width,
        row_heights,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nmd_core::TableAlignment;

    #[test]
    fn test_table_layout_proportional_distribution() {
        let table_text = "| ID | 标题 | 详细说明 |\n| --- | :--- | :--- |\n| 1 | 短标题 | 这是一段非常长且内容丰富的详细说明文本，用于测试多列弹性宽度协商分配机制 |\n| 2 | 另一个标题 | 普通说明 |";
        let alignments = vec![
            TableAlignment::None,
            TableAlignment::None,
            TableAlignment::None,
        ];
        let layout = compute_table_layout(table_text, &alignments, px(800.), px(15.));

        assert_eq!(layout.col_widths.len(), 3);
        // ID 列应该明显小于详细说明列
        assert!(layout.col_widths[0] < layout.col_widths[1]);
        assert!(layout.col_widths[1] < layout.col_widths[2]);
        // 总体应该填满 800px 左右
        let sum_w: f32 = layout.col_widths.iter().map(|&w| f32::from(w)).sum();
        assert!((sum_w - 800.0).abs() < 1.0);

        // 分隔行高度应为 0
        assert_eq!(layout.row_heights[1], px(0.));
        // 表头和数据行高度应 >= 32px
        assert!(layout.row_heights[0] >= px(32.));
        assert!(layout.row_heights[2] >= px(32.));
    }

    #[test]
    fn test_table_layout_narrow_container_min_floor() {
        let table_text = "| A | B | C |\n| - | - | - |\n| 1 | 2 | 3 |";
        let alignments = vec![TableAlignment::None; 3];
        // 给予极其狭窄的容器宽度 (例如 50px)
        let layout = compute_table_layout(table_text, &alignments, px(50.), px(14.));

        // 每列必须至少达到 min_col_floor (>= 56px)，不能单字换行或崩溃
        for &w in layout.col_widths.iter() {
            assert!(w >= px(56.));
        }
        assert!(layout.table_width >= px(168.));
    }

    /// 行内代码是一个整体：列宽要容纳整个代码片段，不能把标识符从中间拆成两行。
    #[test]
    fn inline_code_in_cell_stays_on_one_line() {
        let table_text = "| 项目 | 说明 | 备注 |\n| --- | --- | --- |\n| `VERY_LONG_CODE_VALUE` | `another_wide_monospace_value_in_cell` | x |\n| 短 | 普通说明 | x |";
        let alignments = vec![TableAlignment::None; 3];
        let layout = compute_table_layout(table_text, &alignments, px(740.), px(18.));

        for (col, code) in [
            (0, "VERY_LONG_CODE_VALUE"),
            (1, "another_wide_monospace_value_in_cell"),
        ] {
            // 单元格左右各有 8px 内边距，剩余宽度必须放得下整个代码片段
            let usable = f32::from(layout.col_widths[col]) - 16.0;
            assert!(
                usable >= f32::from(estimate_code_width(code, px(18.))),
                "第 {col} 列可用宽度 {usable} 不足以容纳 `{code}`"
            );
        }
        // 代码行与表头一样只占一行
        assert_eq!(layout.row_heights[2], layout.row_heights[0]);
    }

    /// 超长代码片段不能把整列撑出容器：最小宽度按可用宽度的 60% 封顶，
    /// 超出部分在单元格内折行。
    #[test]
    fn oversized_code_in_cell_is_capped() {
        let code = "x".repeat(120);
        let table_text = format!("| `{code}` | 说明 |\n| --- | --- |\n| 短 | 普通说明 |");
        let alignments = vec![TableAlignment::None; 2];
        let layout = compute_table_layout(&table_text, &alignments, px(400.), px(14.));

        // 列宽没有为了容纳整个片段而超出容器
        assert!(f32::from(layout.col_widths[0]) < f32::from(estimate_code_width(&code, px(14.))));
        // 表格总宽不超过容器
        assert!(layout.table_width <= px(400.0));
    }

    #[test]
    fn test_table_layout_escaped_pipe() {
        let table_text = "| 列 1 | 列 2 |\n| --- | --- |\n| 含有 \\| 符号的内容 | 正常内容 |";
        let alignments = vec![TableAlignment::None, TableAlignment::None];
        let layout = compute_table_layout(table_text, &alignments, px(600.), px(14.));

        assert_eq!(layout.col_widths.len(), 2);
    }
}

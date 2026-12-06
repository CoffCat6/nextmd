//! 主编辑区虚拟化渲染管线（BlocksElement / HeightTable / 行高与可视裁剪）。

use super::*;

// ---------------------------------------------------------------------------
// BlocksElement：行级渲染（渲染态/编辑态按块切换）
// ---------------------------------------------------------------------------

pub(super) struct BlocksElement {
    pub(super) view: Entity<BlockPrototype>,
}

pub(super) struct PrepaintState {
    /// 本帧首个可视行（虚拟化后 entries 只含可视行，写回 entries_base 用）。
    base_line: usize,
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>, // 代码块底色 / 选区 / 勾选框 / 表格底（先画）
    overlays: Vec<PaintQuad>,  // 分割线 / 引用条 / 强调条 / 表格线 / 光标
    table_rows: Vec<TableRowPaint>,
    images: Vec<PaintedImage>,
    /// 任务勾选框命中区（块索引）。
    task_boxes: Vec<(Bounds<Pixels>, usize)>,
    /// 表格单元格命中区（精准定位光标到表格单元格内）。
    table_cells: Vec<TableCellHit>,
    /// 代码块顶部标题栏与复制按钮绘制数据。
    code_badges: Vec<CodeCopyBadge>,
    /// 图片块命中区（双击放大查看 Lightbox）。
    image_boxes: Vec<ImageHitBox>,
    /// 行内及块级已渲染数学公式命中区。
    math_boxes: Vec<MathHitBox>,
    /// 脚注上标命中区（点击跳到定义块）。
    footnote_boxes: Vec<FootnoteHitBox>,
    /// 脚注定义块编号前缀命中区（点击回跳到首次引用）。
    footnote_back_boxes: Vec<FootnoteBackHitBox>,
    /// 行号栏绘制数据（设置开启时收集；关闭时为空）。
    line_numbers: Vec<LineNumberPaint>,
    /// 光标位于公式块或行内公式内时的实时预览浮层。
    math_preview: Option<MathPreviewCard>,
    /// AI 流式 Ghost Text 行几何（起始点 + 行高 + 分行塑形结果）。
    ghost_lines: Option<(Point<Pixels>, f32, Vec<WrappedLine>)>,
    /// 目录块画出的各行，以及它们各自的点击命中区（目标标题的字节偏移）。
    toc_rows: Vec<TocRowPaint>,
    toc_boxes: Vec<(Bounds<Pixels>, usize)>,
    /// 代码块内的行号（设置开启时收集）。
    code_numbers: Vec<CodeLineNumber>,
}

/// 表格单个单元格在 prepaint 阶段完成塑形与行内公式排版后的数据。
pub(super) struct PreparedTableCell {
    pub(super) wrapped: Option<WrappedLine>,
    pub(super) text_origin: Point<Pixels>,
    pub(super) col_left: Pixels,
    pub(super) col_w: Pixels,
    pub(super) cell_line_h: Pixels,
    pub(super) cell_w: Pixels,
    pub(super) text_align: TextAlign,
    pub(super) is_active: bool,
}

/// 表格一行的绘制数据（网格线与单元格文本在 paint 阶段绘制）。
pub(super) struct TableRowPaint {
    pub(super) row_bounds: Bounds<Pixels>,
    pub(super) is_header: bool,
    pub(super) row_index: usize,
    /// 分隔行标记（M2 表格编辑用）。
    #[allow(dead_code)]
    pub(super) separator_row: bool,
    pub(super) col_widths: Arc<Vec<Pixels>>,
    pub(super) prepared_cells: Vec<PreparedTableCell>,
}

/// 专注模式：将非活动块的文本前景透明度按比例柔化。
fn fade_runs(runs: &mut [TextRun], alpha: f32) {
    for run in runs {
        run.color.a *= alpha;
    }
}

/// 块级排版上下外边距（Typora 风格自然呼吸节奏）。
pub fn block_vertical_margins(kind: &BlockKind) -> (f32, f32) {
    match kind {
        BlockKind::Heading { level } => match level {
            1 => (24.0, 10.0),
            2 => (20.0, 8.0),
            3 => (16.0, 6.0),
            4 => (12.0, 4.0),
            _ => (8.0, 4.0),
        },
        BlockKind::CodeBlock { .. } => (14.0, 14.0),
        BlockKind::MathBlock => (10.0, 12.0),
        BlockKind::Quote => (8.0, 10.0),
        BlockKind::ThematicBreak => (18.0, 18.0),
        BlockKind::Toc => (6.0, 10.0),
        BlockKind::Table { .. } => (10.0, 12.0),
        BlockKind::Paragraph => (2.0, 8.0),
        BlockKind::ListItem { .. } => (2.0, 2.0),
        _ => (0.0, 4.0),
    }
}

/// 一行排版结果实际占用的视觉行数（折行边界数 + 1）。
pub(super) fn wrapped_row_count(wrapped: &WrappedLine) -> u32 {
    (wrapped.wrap_boundaries().len() + 1) as u32
}

/// Mermaid 代码块的正文（去掉首尾围栏行）。缓存键与渲染都用它，
/// 避免光标进出块时（围栏显示与否不同）算出两份结果。
pub(super) fn mermaid_source(block_text: &str) -> String {
    let lines: Vec<&str> = block_text.lines().collect();
    if lines.is_empty() {
        return String::new();
    }
    let start = if is_fence_line(lines[0].trim()) { 1 } else { 0 };
    let end = if lines.len() > start && is_fence_line(lines[lines.len() - 1].trim()) {
        lines.len() - 1
    } else {
        lines.len()
    };
    lines[start.min(end)..end].join("\n")
}

/// 该行的行高是否由「视觉行数 × 行距」推导——只有这类行才能用真实折行数校正行高表。
///
/// `at_block_edge`：该行是所在块的首行或末行。表格（渲染态）的行高来自列宽协商，
/// 非活动代码块的首尾行是标题栏 / 被隐藏的围栏，这些行的高度另有来源，
/// 若也按折行数校正会与绘制规则互相矛盾。
pub(super) fn row_count_drives_height(
    kind: Option<&BlockKind>,
    all_source: bool,
    at_block_edge: bool,
) -> bool {
    match kind {
        None => true,
        Some(BlockKind::Table { .. }) => all_source,
        Some(BlockKind::CodeBlock { .. }) => all_source || !at_block_edge,
        _ => true,
    }
}

/// 单个逻辑行的视觉行数（快速几何近似；wrap 宽 = 内容宽 - 缩进）。
/// 结果只是行高表的**初始值**：行进入可视区后会用真实排版行数校正
/// （见 `prepaint` 的 `row_fixes`），所以估偏只影响未显示区域的滚动坐标，
/// 不会造成重叠。
/// 代码块不换行（恒 1，与 Typora 一致）；空行 1。
#[cfg(test)]
pub(super) fn line_visual_count(
    doc: &Document,
    line: usize,
    base_size: f32,
    content_width: f32,
) -> u32 {
    line_visual_count_with_code_wrap(doc, line, base_size, content_width, false)
}

pub(super) fn line_visual_count_with_code_wrap(
    doc: &Document,
    line: usize,
    base_size: f32,
    content_width: f32,
    code_wrap: bool,
) -> u32 {
    let line_start = doc.line_start(line);
    let line_end = doc.line_end(line);
    let Some(block_index) = doc.block_at(line_start) else {
        return 1;
    };
    let block = doc.block(block_index);
    if matches!(block.kind, BlockKind::CodeBlock { .. }) && !code_wrap {
        return 1;
    }
    let text = doc.text_slice(line_start..line_end);
    if text.is_empty() {
        return 1;
    }
    let font_size = f32::from(block_font_size(&block.kind, px(base_size)));
    let quote_depth = if matches!(block.kind, BlockKind::Quote) {
        quote_depth_of_line(&text)
    } else {
        0
    };
    let indent = block_indent(Some(&block.kind), false, quote_depth, 0.0);
    let wrap_width = (content_width - indent).max(40.0);
    let mut est_w = 0.0f32;
    for ch in text.chars() {
        if ch.is_ascii() {
            est_w += font_size * 0.55;
        } else {
            est_w += font_size;
        }
    }
    if est_w <= wrap_width {
        1
    } else {
        ((est_w / wrap_width).ceil() as u32).max(1)
    }
}

/// 计算折叠标题节的隐藏行集合：每个被折叠的标题块，隐藏其后所有行
/// （含块间空行），直到下一个级别不深于它的标题块之前。
/// 活动光标所在折叠区间自动排除——光标进入即展开（Obsidian 行为）。
pub(super) fn fold_hidden_lines(
    doc: &Document,
    folded: &HashSet<usize>,
    active_line: Option<usize>,
) -> HashSet<usize> {
    let mut hidden = HashSet::new();
    if folded.is_empty() {
        return hidden;
    }
    let blocks = doc.blocks();
    let line_count = doc.line_count();
    for (index, block) in blocks.iter().enumerate() {
        let level = match block.kind {
            BlockKind::Heading { level } => level,
            _ => continue,
        };
        if !folded.contains(&block.start) {
            continue;
        }
        let heading_last_line = doc.line_of(block.end.saturating_sub(1).max(block.start));
        let first_hidden = heading_last_line + 1;
        let end_hidden = blocks
            .iter()
            .skip(index + 1)
            .find_map(|b| match &b.kind {
                BlockKind::Heading { level: l2 } if *l2 <= level => {
                    Some(doc.line_of(b.start.saturating_sub(1).max(b.start)))
                }
                _ => None,
            })
            .map_or(line_count.saturating_sub(1), |l| l.saturating_sub(1));
        if first_hidden > end_hidden {
            continue;
        }
        if let Some(al) = active_line
            && (first_hidden..=end_hidden).contains(&al)
        {
            continue; // 光标在折叠区内：本帧保持展开
        }
        for line in first_hidden..=end_hidden {
            hidden.insert(line);
        }
    }
    hidden
}

/// 渲染态下 Setext 标题的底线行（`===` / `---`）是否只作为标记被隐藏。
///
/// 非活动块且块内不止一行时成立：此时底线行不绘制任何内容，行高表也必须让它
/// 不占高度，否则标题与后文之间会多出一整行空白。
pub(super) fn hidden_setext_underline(
    kind: &BlockKind,
    first_line: usize,
    last_line: usize,
    hide_markers: bool,
    is_active: bool,
) -> bool {
    hide_markers
        && !is_active
        && last_line > first_line
        && matches!(kind, BlockKind::Heading { .. })
}

/// 行高表：行高、前缀和、每块行跨、总高（编辑/字号/图片/宽度变化时重建）。
pub(super) struct HeightTable {
    pub(super) heights: Vec<f32>,
    /// prefix[i] = Σ_{k<i} (heights[k] + LINE_GAP)；prefix[n] = 总高。
    pub(super) prefix: Vec<f32>,
    /// 每块 (首行, 末行)，与块映射对齐（可视块定位用）。
    pub(super) spans: Vec<(usize, usize)>,
    pub(super) total: f32,
}

/// 重建行高表（O(行数)，无逐行块二分）。高度规则与 prepaint 一致：
/// 块行 = block_font_size × 1.45 + 语义外边距（图片行为缩放后显示高），
/// 块间空行 = base × 1.45，每行后加 LINE_GAP。
///
/// 每次编辑都会整表重建，所以表格的行高必须走 `table_cache`：列宽协商是这里
/// 唯一的非算术开销，表格多的文档若每次都重新协商，键入一帧要十几毫秒。
#[allow(clippy::needless_range_loop, clippy::too_many_arguments)]
pub(super) fn rebuild_heights(
    doc: &Document,
    counts: &[u32],
    image_cache: &ImageCache,
    math_cache: &MathCache,
    table_cache: &RefCell<HashMap<TableLayoutKey, crate::table_layout::TableLayout>>,
    diagram_cache: &DiagramCache,
    doc_dir: Option<&Path>,
    base_size: f32,
    avail_width: f32,
    active_block: Option<usize>,
    hide_code_fences: bool,
    line_height: f32,
    hidden_lines: &HashSet<usize>,
    math_fg: u32,
) -> HeightTable {
    let lh_scale = line_height.max(1.0);
    let line_count = doc.line_count();
    let mut heights = vec![0.0f32; line_count];
    let lines = doc.line_index();
    let blank_pitch = base_size * lh_scale + LINE_GAP;
    for (index, block) in doc.blocks().iter().enumerate() {
        let (first_line, last_line) = lines.spans[index];
        let font = f32::from(block_font_size(&block.kind, px(base_size)));
        let pitch = font * lh_scale + LINE_GAP;
        let (top_margin, bottom_margin) = block_vertical_margins(&block.kind);

        // 目录块（渲染态、非活动）：一行占「标题数」行，与 prepaint 画出的行数一致
        if matches!(block.kind, BlockKind::Toc) && hide_code_fences && active_block != Some(index) {
            heights[first_line] = toc_row_count(doc) as f32 * pitch + top_margin + bottom_margin;
            continue;
        }

        if let BlockKind::Table { alignments } = &block.kind
            && hide_code_fences
        {
            let _ = active_block;
            let layout = cached_table_layout(
                table_cache,
                doc,
                index,
                alignments,
                px(avail_width),
                px(base_size),
            );
            let row_count = last_line - first_line + 1;
            for i in 0..row_count {
                let line = first_line + i;
                let h = layout
                    .row_heights
                    .get(i)
                    .copied()
                    .map_or((base_size * 1.5).max(30.0), f32::from);
                let mut row_h = h;
                if i == 0 {
                    row_h += top_margin;
                }
                if i == row_count - 1 {
                    row_h += bottom_margin;
                }
                heights[line] = row_h;
            }
            continue;
        }

        // Mermaid 代码块（渲染态、非活动）：按图的显示尺寸占高，与 prepaint 一致
        if hide_code_fences
            && active_block != Some(index)
            && let BlockKind::CodeBlock { info } = &block.kind
            && nmd_diagram::is_mermaid(info.as_deref().unwrap_or(""))
        {
            let source = mermaid_source(&doc.block_text(index));
            // 行高表不知道当前是亮主题还是暗主题：两种配色各查一次，
            // 命中哪份都行（同一张图在两套配色下的逻辑尺寸几乎一致）
            let cached = diagram_cache
                .get(&(source.clone(), false))
                .or_else(|| diagram_cache.get(&(source, true)));
            let h = match cached {
                Some(Ok((_, w, h))) => {
                    let avail = (avail_width - 32.0).max(60.0);
                    let scale = (avail / *w as f32).min(1.0);
                    (*h as f32 * scale).max(font * lh_scale) + top_margin + bottom_margin
                }
                // 还没渲染出来 / 渲染失败：按一行错误提示占高
                _ => pitch + top_margin + bottom_margin,
            };
            heights[first_line] = h;
            for line in first_line + 1..=last_line {
                heights[line] = 0.0;
            }
            continue;
        }

        if matches!(block.kind, BlockKind::CodeBlock { .. })
            && hide_code_fences
            && active_block != Some(index)
        {
            let len = doc.len_bytes();
            let first_txt =
                doc.text_slice(lines.starts[first_line]..lines.line_end(first_line, len));
            let last_txt = doc.text_slice(lines.starts[last_line]..lines.line_end(last_line, len));
            let hide_open = is_fence_line(first_txt.trim());
            let hide_close = last_line > first_line && is_fence_line(last_txt.trim());
            if hide_open || hide_close {
                let hdr_h = 24.0;
                if first_line == last_line {
                    heights[first_line] =
                        if hide_open { hdr_h } else { pitch } + top_margin + bottom_margin;
                } else if hide_close && last_line == first_line + 1 {
                    heights[first_line] =
                        if hide_open { hdr_h } else { pitch } + top_margin + bottom_margin;
                    heights[last_line] = 0.0;
                } else {
                    heights[first_line] = if hide_open { hdr_h } else { pitch } + top_margin;
                    for line in first_line + 1..last_line {
                        let extra = if hide_close && line + 1 == last_line {
                            bottom_margin
                        } else {
                            0.0
                        };
                        heights[line] =
                            counts.get(line).copied().unwrap_or(1) as f32 * pitch + extra;
                    }
                    heights[last_line] = if hide_close {
                        0.0
                    } else {
                        counts.get(last_line).copied().unwrap_or(1) as f32 * pitch + bottom_margin
                    };
                }
                continue;
            }
        }

        if matches!(block.kind, BlockKind::Frontmatter) && active_block != Some(index) {
            // 折叠为单行信息条：首行占一个行距 + 上下留白，其余行零高
            heights[first_line] = pitch + top_margin + bottom_margin;
            for line in first_line + 1..=last_line {
                heights[line] = 0.0;
            }
            continue;
        }

        if matches!(block.kind, BlockKind::MathBlock) && active_block != Some(index) {
            let formula = extract_math_formula(&doc.block_text(index));
            let key = math_cache_key(&formula, math_fg, px(base_size), false);
            let cached_math = math_cache.get(&key).or_else(|| {
                let ft = math_font_tenths(px(base_size));
                math_cache
                    .iter()
                    .find(|((f, _, f_t, inl), v)| {
                        f == &formula && *f_t == ft && !*inl && v.is_some()
                    })
                    .map(|(_, v)| v)
            });
            if let Some(Some((_, pw, ph))) = cached_math {
                let avail = (avail_width - 32.0).max(60.0);
                let disp_scale = (avail / (*pw as f32 * 0.5)).min(1.0);
                let h = ((*ph as f32 * 0.5) * disp_scale).max(font * lh_scale);
                heights[first_line] = h + top_margin + bottom_margin;
                for line in first_line + 1..=last_line {
                    heights[line] = 0.0;
                }
                continue;
            }
        }

        if hidden_setext_underline(
            &block.kind,
            first_line,
            last_line,
            hide_code_fences,
            active_block == Some(index),
        ) {
            // 底线行零高，下外边距并入标题文字行
            heights[first_line] = counts.get(first_line).copied().unwrap_or(1) as f32 * pitch
                + top_margin
                + bottom_margin;
            for line in first_line + 1..=last_line {
                heights[line] = 0.0;
            }
            continue;
        }

        if let BlockKind::Image { alt, url, size } = &block.kind {
            let key = resolve_image_url(url, doc_dir);
            // 已解码：缩放后的显示高 + 图题高。未解码或加载失败：占位文本可能折成
            // 多行，按视觉行数预留（固定按一行预留会让占位文字压到下一块上）。
            let h = match image_cache.get(&key).and_then(|c| c.as_ref()) {
                Some((_, w, h)) => {
                    let (disp_h, caption_h) =
                        image_block_display_height(*w, *h, avail_width, alt, *size);
                    disp_h + caption_h
                }
                None => counts.get(first_line).copied().unwrap_or(1) as f32 * pitch,
            };
            if first_line == last_line {
                heights[first_line] = h + top_margin + bottom_margin;
            } else {
                heights[first_line] = h + top_margin;
                for line in first_line + 1..last_line {
                    heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * pitch;
                }
                heights[last_line] =
                    counts.get(last_line).copied().unwrap_or(1) as f32 * pitch + bottom_margin;
            }
        } else if first_line == last_line {
            heights[first_line] = counts.get(first_line).copied().unwrap_or(1) as f32 * pitch
                + top_margin
                + bottom_margin;
        } else {
            heights[first_line] =
                counts.get(first_line).copied().unwrap_or(1) as f32 * pitch + top_margin;
            for line in first_line + 1..last_line {
                heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * pitch;
            }
            heights[last_line] =
                counts.get(last_line).copied().unwrap_or(1) as f32 * pitch + bottom_margin;
        }
    }
    // 块前空行（首块之前含文档首空行）与尾部空行
    let mut cursor = 0usize;
    for &(first_line, last_line) in &lines.spans {
        for line in cursor..first_line.min(line_count) {
            heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * blank_pitch;
        }
        cursor = last_line + 1;
    }
    for line in cursor..line_count {
        heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * blank_pitch;
    }
    // 折叠隐藏行：高度归零（前缀和由此坍缩，prepaint 跳过这些行不生成条目）
    if !hidden_lines.is_empty() {
        for &line in hidden_lines {
            if line < line_count {
                heights[line] = 0.0;
            }
        }
    }
    let mut prefix = Vec::with_capacity(line_count + 1);
    let mut acc = 0.0f32;
    for &h in &heights {
        prefix.push(acc);
        acc += h + if h > 0.0 { LINE_GAP } else { 0.0 };
    }
    prefix.push(acc);
    // 底部留白（Typora 风格 overscroll，编辑末尾不贴底）
    acc += 120.0f32;
    HeightTable {
        heights,
        prefix,
        spans: lines.spans,
        total: acc,
    }
}

/// 首个底边超过 top 的行（prefix[i+1] > top；prefix 长 n+1）。
pub(super) fn first_visible_line(prefix: &[f32], top: f32) -> usize {
    let n = prefix.len().saturating_sub(1);
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if prefix[mid + 1] <= top {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// 首个顶边 ≥ bottom 的行（exclusive 上界；prefix[i] ≥ bottom）。
pub(super) fn end_visible_line(prefix: &[f32], bottom: f32) -> usize {
    let n = prefix.len().saturating_sub(1);
    let (mut lo, mut hi) = (0usize, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if prefix[mid] < bottom {
            lo = mid + 1;
        } else {
            hi = mid;
        }
    }
    lo
}

/// 渲染行的映射信息：把行内渲染偏移换算回源偏移（Phase 2-G3）。
#[derive(Debug, Clone)]
pub(super) struct RenderedRowInfo {
    /// 所属块的源起始偏移。
    pub(super) block_start: usize,
    /// 该行内容长度（渲染字节）。
    pub(super) content_len: usize,
    /// 行首前缀（圆点/编号）占用的 entry 文本字节。
    pub(super) prefix_len: usize,
    /// 该行渲染字节的源偏移映射（块相对；content_len 个）。
    pub(super) map: Vec<u32>,
}

/// 行号栏单条绘制数据（`show_line_numbers` 开启时收集）。
#[derive(Clone, Copy)]
pub(super) struct LineNumberPaint {
    pub(super) line_no: usize,
    pub(super) y: Pixels,
    pub(super) height: Pixels,
    pub(super) is_active_line: bool,
}

/// 代码块内的行号：块内第几行，画在代码内容左侧的槽位里。
#[derive(Clone, Copy)]
pub(super) struct CodeLineNumber {
    pub(super) line_no: usize,
    pub(super) origin: Point<Pixels>,
    pub(super) font_size: Pixels,
}

/// 渲染态单行描述：
/// `(内容, 行内跨度, 行首相对块起点的偏移, 行内公式区间, 行内图片区间, 脚注引用区间)`。
pub(super) type RenderedBlockLine = (
    String,
    Vec<InlineSpan>,
    usize,
    Vec<(Range<usize>, String)>,
    Vec<(Range<usize>, String)>,
    Vec<(Range<usize>, String)>,
);

/// 当前块的渲染态行（每帧每块构建一次，替代旧每行 O(块行数) 重切分）。
pub(super) struct RenderedBlock {
    pub(super) index: usize,
    pub(super) lines: Vec<RenderedBlockLine>,
}

pub(super) fn build_rendered_block(
    index: usize,
    text: &str,
    spans: &[InlineSpan],
    inline_maths: &[(Range<usize>, String)],
    inline_images: &[(Range<usize>, String)],
    footnote_refs: &[(Range<usize>, String)],
) -> RenderedBlock {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for line in text.split('\n') {
        let end = offset + line.len();
        let line_spans = spans_for_line(spans, offset, end);
        let line_maths = inline_maths
            .iter()
            .filter(|(r, _)| r.start >= offset && r.end <= end)
            .map(|(r, latex)| ((r.start - offset)..(r.end - offset), latex.clone()))
            .collect();
        let line_images = inline_images
            .iter()
            .filter(|(r, _)| r.start >= offset && r.end <= end)
            .map(|(r, url)| ((r.start - offset)..(r.end - offset), url.clone()))
            .collect();
        let line_footnotes = footnote_refs
            .iter()
            .filter(|(r, _)| r.start >= offset && r.end <= end)
            .map(|(r, label)| ((r.start - offset)..(r.end - offset), label.clone()))
            .collect();
        lines.push((
            line.to_string(),
            line_spans,
            offset,
            line_maths,
            line_images,
            line_footnotes,
        ));
        offset = end + 1; // 跳过 '\n'
    }
    RenderedBlock { index, lines }
}

/// 解码图片文件为 gpui 渲染图（后台线程执行；RGBA→BGRA 供渲染管线）。
pub(super) fn decode_image_bytes(key: &str) -> Option<(Arc<gpui::RenderImage>, u32, u32)> {
    let bytes = std::fs::read(key).ok()?;
    // SVG 是矢量图，`image` crate 解不了：用 resvg 光栅化（与导出同一个光栅化器）
    let is_svg = key.to_ascii_lowercase().ends_with(".svg");
    let decoded = if is_svg {
        decode_svg(&bytes)?
    } else {
        let format = image::ImageFormat::from_path(key).ok()?;
        let mut buffer = image::load_from_memory_with_format(&bytes, format)
            .ok()?
            .into_rgba8();
        let (w, h) = (buffer.width(), buffer.height());
        // `image` 输出 RGBA，GPUI 要 BGRA
        for pixel in buffer.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        (buffer, w, h)
    };
    let (buffer, w, h) = decoded;
    let frame = image::Frame::new(buffer);
    Some((
        Arc::new(gpui::RenderImage::new(smallvec::smallvec![frame])),
        w,
        h,
    ))
}

/// 把 SVG 光栅化成 BGRA 位图。放大到 2 倍（上限 2048px）保证在高分屏上不糊；
/// 尺寸为 0 或解析失败时返回 `None`，由调用方显示占位提示。
fn decode_svg(bytes: &[u8]) -> Option<(image::RgbaImage, u32, u32)> {
    let text = std::str::from_utf8(bytes).ok()?;
    let tree = resvg::usvg::Tree::from_str(text, &resvg::usvg::Options::default()).ok()?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !(width > 0.0 && height > 0.0) {
        return None;
    }
    let scale = (4096.0 / width.max(height)).clamp(0.5, 2.0);
    let pw = (width * scale).ceil().max(1.0) as u32;
    let ph = (height * scale).ceil().max(1.0) as u32;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = pixmap.take();
    // tiny_skia 输出预乘 RGBA：先还原成非预乘，再换成 BGRA
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let a = pixel[3];
        if a > 0 && a < 255 {
            let af = 255.0 / a as f32;
            pixel[0] = (pixel[0] as f32 * af).min(255.0) as u8;
            pixel[1] = (pixel[1] as f32 * af).min(255.0) as u8;
            pixel[2] = (pixel[2] as f32 * af).min(255.0) as u8;
        }
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(pw, ph, rgba)?;
    // 位图按 2 倍光栅化以保持清晰，但显示尺寸要按 SVG 声明的尺寸（CSS 像素）报给布局
    Some((
        buffer,
        width.round().max(1.0) as u32,
        height.round().max(1.0) as u32,
    ))
}

/// 代码块内的行号：画在代码内容左侧的槽位里，右对齐。
fn paint_code_line_numbers(
    numbers: &[CodeLineNumber],
    theme: &crate::theme::Theme,
    window: &mut Window,
    cx: &mut App,
) {
    for item in numbers {
        let label = item.line_no.to_string();
        let size = (f32::from(item.font_size) * 0.78).max(9.0);
        let run = TextRun {
            len: label.len(),
            font: gpui::font("monospace"),
            color: rgb(theme.muted).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped =
            window
                .text_system()
                .shape_line(SharedString::from(label), px(size), &[run], None);
        // 槽位右边缘固定：起始 16 + 槽宽 - 右侧留白
        let gutter_right = item.origin.x + px(code_gutter_width(9999) - 8.0);
        let x = gutter_right - shaped.width;
        let y = item.origin.y + px((f32::from(item.font_size) * 1.2 - size * 1.25) / 2.0);
        let _ = shaped.paint(point(x, y), px(size * 1.25), window, cx);
    }
}

/// 行号栏绘制：把行号画在版心左侧的 padding 区。
///
/// 刻意不做布局改动、不参与命中测试：`BlocksElement` 的几何、视口计算、
/// 点击映射全部保持原样，行号纯粹是叠在上面的一层装饰。这样开启/关闭
/// 行号栏对既有渲染路径零影响，代价是行号与正文的间距由版心的 `px_8`
/// 内边距决定（约 32px，够放 4 位数行号）。
fn paint_line_numbers(
    numbers: &[LineNumberPaint],
    bounds: Bounds<Pixels>,
    theme: &crate::theme::Theme,
    window: &mut Window,
    cx: &mut App,
) {
    if numbers.is_empty() {
        return;
    }
    // 右侧对齐到版心左边界再留 8px 间隙
    let right_edge = bounds.origin.x - px(8.);
    for item in numbers {
        let label = item.line_no.to_string();
        let color = if item.is_active_line {
            rgb(theme.blue)
        } else {
            rgb(theme.muted)
        };
        let run = TextRun {
            len: label.len(),
            font: gpui::font("monospace"),
            color: color.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped =
            window
                .text_system()
                .shape_line(SharedString::from(label), px(11.), &[run], None);
        let width = shaped.width;
        let x = right_edge - width;
        shaped
            .paint(
                point(x, item.y + (item.height - px(11. * 1.3)) / 2.0),
                px(11. * 1.3),
                window,
                cx,
            )
            .ok();
    }
}

/// 帧耗时 overlay（F12 开关；调试用，绘制在编辑区左上角）。
fn paint_perf_overlay(
    view: &Entity<BlockPrototype>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) {
    let perf = view.read(cx).perf.get();
    let line1 = format!(
        "render {:.0}µs · layout {:.0}µs · prepaint {:.0}µs (ema {:.0}) · paint {:.0}µs",
        perf.render_us, perf.layout_us, perf.prepaint_us, perf.prepaint_ema_us, perf.paint_us,
    );
    let line2 = format!(
        "可视行 {}/{} · 帧预算 16667µs",
        perf.visible_lines, perf.total_lines
    );
    let font = window.text_style().font();
    let runs = |text: &str| {
        vec![TextRun {
            len: text.len(),
            font: font.clone(),
            color: rgb(theme.fg).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }]
    };
    let runs1 = runs(&line1);
    let runs2 = runs(&line2);
    let shaped1 = window
        .text_system()
        .shape_line(SharedString::from(line1), px(12.), &runs1, None);
    let shaped2 = window
        .text_system()
        .shape_line(SharedString::from(line2), px(12.), &runs2, None);
    let panel_w = px(460.).min(bounds.size.width);
    window.paint_quad(fill(
        Bounds::new(bounds.origin, size(panel_w, px(40.))),
        rgba(0x000000a0),
    ));
    let _ = shaped1.paint(
        point(bounds.origin.x + px(6.), bounds.origin.y + px(4.)),
        px(18.),
        window,
        cx,
    );
    let _ = shaped2.paint(
        point(bounds.origin.x + px(6.), bounds.origin.y + px(21.)),
        px(18.),
        window,
        cx,
    );
}

impl IntoElement for BlocksElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for BlocksElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let t0 = std::time::Instant::now();
        // 行高表已在 render() 内按 edit_epoch 脏检测同步；此处直读总高
        let total = self.view.read(cx).total_height;
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(total).into();
        let layout = window.request_layout(style, [], cx);
        let us = t0.elapsed().as_secs_f64() * 1e6;
        let mut perf = self.view.read(cx).perf.get();
        perf.layout_us = us;
        self.view.read(cx).perf.set(perf);
        (layout, ())
    }

    #[allow(unused_assignments, unused_mut, clippy::needless_range_loop)]
    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let t0 = std::time::Instant::now();
        let view = self.view.read(cx);
        let mut base_font = window.text_style().font();
        base_font.family = view.settings.body_font.clone().into();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let dark = view.settings.theme_mode.is_dark(window.appearance());
        let theme = theme_for_settings(&view.settings, window.appearance());
        let _ = ensure_italic_fallback(window, &base_font.family, &view.settings.mono_font);
        let _ = syntect_theme_name(dark);
        let width = f32::from(bounds.size.width);
        let focused = view.focus.is_focused(window);

        // 宽度/图片版本变化 → 视觉行数与行高表重建（编辑日志消费已在
        // render() 完成；此处补窗口缩放与图片加载完成两类）
        {
            let stale = (view.editor_width - width).abs() > 2.0
                || view.heights_sig.0 != view.doc.edit_epoch()
                || (view.heights_sig.1 - view.settings.base_font_size).abs() > 0.01
                || view.heights_sig.2 != view.image_version
                || view.heights_sig.6 != view.settings_gen
                || view.heights_sig.8 != theme.fg
                || view.line_heights.len() != view.doc.line_count();
            if stale {
                self.view.update(cx, |view, _| {
                    view.editor_width = width;
                    // 宽度变化影响换行 → 视觉行数全量重算
                    view.apply_edit_log_to_layout(
                        &nmd_core::EditLog::default(),
                        window,
                        f32::from(base_size),
                        false,
                    );
                    view.apply_edit_log_to_layout(
                        &nmd_core::EditLog::default(),
                        window,
                        f32::from(base_size),
                        true,
                    );
                    view.sync_heights(f32::from(base_size), theme.fg);
                    view.sync_preview_heights(
                        f32::from(base_size),
                        f32::from(bounds.size.width) * 0.5,
                        theme.fg,
                    );
                });
            }
        }

        // ---- 主借用段：全程只读视图（不再 clone Document/渲染缓存） ----
        // 包成可重复执行的闭包：行高表依据的视觉行数只是估算值，若与本帧真实
        // 折行数不符，需要写回校正后立即重排一次，本帧才不会按错误几何绘制。
        let layout_pass = |window: &mut Window, cx: &mut App| {
            let view = self.view.read(cx);
            let doc = &view.doc;
            // 文档级定义索引（参考式链接 / 脚注）：同代次内复用同一份快照
            let defs = doc.defs();
            let defs_sig = defs.render_sig();
            let sel = view.sel;
            let marked_range = view.marked_range.clone();
            let preview_mode = view.preview_mode;
            let all_source = preview_mode || view.source_mode;
            let matches = &view.matches;
            let match_index = view.match_index;
            let theme = theme_for_settings(&view.settings, window.appearance());
            let mono_font = view.settings.mono_font.clone();
            let line_height = view.settings.line_height.max(1.0);
            let focus_mode = view.settings.focus_mode;
            let code_wrap = view.settings.code_wrap;
            let doc_dir = view
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let image_cache = &view.image_cache;
            let math_cache = &view.math_cache;
            let diagram_cache = view.diagram_cache.borrow();
            let has_math_renderer = view.math_renderer.is_some();
            let rendered_cache = view.rendered.borrow();
            let code_cache = view.code_runs_cache.borrow();
            let heights = &view.line_heights;
            let prefix = &view.line_prefix;
            let spans = &view.block_spans;
            let counts = &view.visual_counts;
            let active_block = doc.block_at(sel.head.min(doc.len_bytes()));
            let selection = sel.range();
            // 活动块的源码辅助跨度（按 block revision + 起止缓存，光标移动零重解析）
            let active_source_spans: Vec<InlineSpan> = match active_block {
                Some(index) => {
                    let binfo = doc.block(index);
                    let rev = doc.block_revision(index);
                    let mut cache = view.active_spans_cache.borrow_mut();
                    let hit = cache.as_ref().and_then(|(ci, crev, cs, ce, spans)| {
                        (*ci == index && *crev == rev && *cs == binfo.start && *ce == binfo.end)
                            .then(|| spans.clone())
                    });
                    if let Some(spans) = hit {
                        spans
                    } else {
                        let spans = parse_inline_with_defs(&doc.block_text(index), &defs).0;
                        *cache = Some((index, rev, binfo.start, binfo.end, spans.clone()));
                        spans
                    }
                }
                None => Vec::new(),
            };

            let mut rendered_updates: Vec<(usize, RenderedEntry)> = Vec::new();
            let mut code_updates: Vec<(CodeRunsKey, Vec<Vec<TextRun>>)> = Vec::new();
            let mut image_requests: Vec<String> = Vec::new();
            let mut math_requests: Vec<MathCacheKey> = Vec::new();
            let mut diagram_requests: Vec<DiagramKey> = Vec::new();

            // ---- 视口计算（Phase 1-D）：滚动容器的 content_mask 即裁剪区。
            let mask = window.content_mask().bounds;
            let local_top = f32::from(mask.origin.y - bounds.origin.y);
            let local_bottom = f32::from(mask.bottom() - bounds.origin.y);
            let viewport_h = f32::from(mask.size.height).max(60.0);
            let _ = viewport_h; // 写回段统一记录
            let overscan = (local_bottom - local_top).max(0.0) * 2.0; // ±2 屏
            let line_count = doc.line_count();
            let first_line = if prefix.len() < line_count + 1 {
                0
            } else {
                first_visible_line(prefix, local_top - overscan)
            };
            let last_line = if prefix.len() < line_count + 1 {
                line_count
            } else {
                end_visible_line(prefix, local_bottom + overscan)
                    .max(first_line + 1)
                    .min(line_count)
            };

            let mut entries = Vec::with_capacity((last_line - first_line).max(1));
            let mut underlays = Vec::new();
            let mut overlays = Vec::new();
            let mut table_rows: Vec<TableRowPaint> = Vec::new();
            let mut images: Vec<PaintedImage> = Vec::new();
            let mut task_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
            let mut table_cells: Vec<TableCellHit> = Vec::new();
            let mut code_badges: Vec<CodeCopyBadge> = Vec::new();
            let mut image_boxes: Vec<ImageHitBox> = Vec::new();
            let mut math_boxes: Vec<MathHitBox> = Vec::new();
            let mut footnote_boxes: Vec<FootnoteHitBox> = Vec::new();
            let mut footnote_back_boxes: Vec<FootnoteBackHitBox> = Vec::new();
            let mut line_numbers: Vec<LineNumberPaint> = Vec::new();
            let mut toc_rows: Vec<TocRowPaint> = Vec::new();
            let mut toc_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
            // 代码块内的行号（块内从 1 数，不是文档行号）
            let mut code_numbers: Vec<CodeLineNumber> = Vec::new();
            // 列表项纵向跨度（渲染态）：块级图形处据此画层级竖线
            let mut list_items: Vec<(u8, f32, f32)> = Vec::new();
            let show_line_numbers = view.settings.show_line_numbers;
            let active_line = doc.line_of(sel.head.min(doc.len_bytes()));
            // 当前块的渲染态行（跨行复用；每帧每块构建一次而非每行一次）
            let mut rendered_block: Option<RenderedBlock> = None;
            // 表格双阶段协商列宽缓存（整块一次，行进复用）
            let mut current_table_layout: Option<(usize, Arc<Vec<Pixels>>)> = None;
            // 本帧新算的代码块 runs（整块一次，行进复用，块尾统一入缓存）
            let mut pending_code: Option<(CodeRunsKey, Vec<Vec<TextRun>>)> = None;

            for line in first_line..last_line {
                // 折叠隐藏行（高度 0）：写入零高占位条目以维持 `entries[line - first_line]` 1:1 映射
                if heights.get(line).is_some_and(|&h| h <= 0.0) {
                    let y0 = bounds.origin.y + px(prefix.get(line).copied().unwrap_or(0.0));
                    entries.push(hidden_line_entry(
                        point(bounds.origin.x, y0),
                        bounds.size.width,
                        base_size,
                        line_height,
                    ));
                    continue;
                }
                let line_start = doc.line_start(line);
                let line_end = doc.line_end(line);
                let block = doc.block_at(line_start);
                // 预览模式与纯源码模式：全部源码态；表格在所见即所得模式下始终保持网格就地编辑
                let is_source = all_source
                    || block.is_none_or(|index| {
                        (Some(index) == active_block
                            && !matches!(doc.block(index).kind, BlockKind::Table { .. }))
                            || matches!(
                                doc.block(index).kind,
                                BlockKind::CodeBlock { .. }
                                    | BlockKind::HtmlBlock
                                    | BlockKind::LinkDef
                            )
                    });

                let kind = block.map(|index| doc.block(index).kind.clone());
                let is_active = block.is_some() && block == active_block;

                let font_size = kind
                    .as_ref()
                    .map_or(base_size, |kind| block_font_size(kind, base_size));
                // 视觉行距（含行间隙）；逻辑行高 = 视觉行数 × 行距
                let row_h = f32::from(font_size) * line_height + LINE_GAP;
                let top_margin = block.as_ref().map_or(0.0, |idx| {
                    let b = doc.block(*idx);
                    if doc.line_of(b.start) == line {
                        block_vertical_margins(&b.kind).0
                    } else {
                        0.0
                    }
                });
                let y = bounds.origin.y + px(prefix[line] + top_margin);
                let line_h = heights.get(line).copied().unwrap_or(row_h);
                let mut wrapped: Option<WrappedLine> = None;

                // 行号栏：只记录「真实占高」的行（折叠块/零高行自然跳过）
                if show_line_numbers && line_h > 1.0 {
                    line_numbers.push(LineNumberPaint {
                        line_no: line + 1,
                        y,
                        height: px(line_h),
                        is_active_line: line == active_line,
                    });
                }

                // YAML frontmatter 折叠信息条：仅在「非活动块 + 所见即所得模式」下
                // 折叠为一行提示；光标进入该块（is_source 为真）时按源码显示。
                if matches!(kind, Some(BlockKind::Frontmatter)) && !is_source {
                    let first_line_of_block = block
                        .map(|idx| doc.line_of(doc.block(idx).start))
                        .unwrap_or(line);
                    if line > first_line_of_block {
                        // 其余行不占高度（与折叠标题的 hidden_line_entry 同策略）
                        entries.push(hidden_line_entry(
                            point(bounds.origin.x, y),
                            bounds.size.width,
                            font_size,
                            line_height,
                        ));
                        continue;
                    }
                    let line_count = block.map_or(0, |idx| {
                        let b = doc.block(idx);
                        doc.line_of(b.end.saturating_sub(1).max(b.start)) - doc.line_of(b.start) + 1
                    });
                    let label = format!("  YAML 元信息 · {line_count} 行 · 点击展开");
                    wrapped = window
                        .text_system()
                        .shape_text(
                            SharedString::from(label.clone()),
                            font_size,
                            &[TextRun {
                                len: label.len(),
                                font: gpui::font(mono_font.clone()),
                                color: rgb(theme.muted).into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }],
                            None,
                            None,
                        )
                        .ok()
                        .and_then(|mut lines| lines.pop());
                    // 背景条：整行淡色胶囊，hover 时略提亮（见 paint 的高亮分支）
                    let mut bar = fill(
                        Bounds::new(
                            point(bounds.origin.x + px(4.), y + px(1.)),
                            size(
                                (bounds.size.width - px(8.)).max(px(12.)),
                                px((row_h - 2.0).max(4.0)),
                            ),
                        ),
                        rgb(theme.surface),
                    );
                    bar.corner_radii = (4.0).into();
                    bar.border_widths = (1.0).into();
                    bar.border_color = rgb(theme.overlay).into();
                    underlays.push(bar);
                    entries.push(LineEntry {
                        wrapped,
                        origin: point(bounds.origin.x, y),
                        width: bounds.size.width,
                        font_size,
                        row_h,
                        height: px(line_h),
                        kind: kind.clone(),
                        rendered_row: None,
                    });
                    continue;
                }

                // Mermaid 代码块（渲染态、非活动）：画成图；光标进入该块时显示源码
                if !is_active
                    && !all_source
                    && let Some(BlockKind::CodeBlock { info }) = &kind
                    && nmd_diagram::is_mermaid(info.as_deref().unwrap_or(""))
                    && let Some(index) = block
                {
                    let binfo = doc.block(index);
                    let first_line_of_block = doc.line_of(binfo.start);
                    if line > first_line_of_block {
                        // 图的其余行不占高度（行高表里已归零）
                        entries.push(hidden_line_entry(
                            point(bounds.origin.x, y),
                            bounds.size.width,
                            font_size,
                            line_height,
                        ));
                        continue;
                    }
                    let source = mermaid_source(&doc.block_text(index));
                    let key = (source, dark);
                    match diagram_cache.get(&key) {
                        Some(Ok((image, w, h))) => {
                            let avail = (f32::from(bounds.size.width) - 32.0).max(60.0);
                            let scale = (avail / *w as f32).min(1.0);
                            let disp_w = px(*w as f32 * scale);
                            let disp_h = px(*h as f32 * scale);
                            let x_offset = ((avail - f32::from(disp_w)) * 0.5).max(0.0);
                            let origin = point(bounds.origin.x + px(16. + x_offset), y);
                            images.push(PaintedImage::formula(
                                image.clone(),
                                Bounds::new(origin, size(disp_w, disp_h)),
                            ));
                            entries.push(LineEntry {
                                wrapped: None,
                                origin,
                                width: disp_w,
                                font_size,
                                row_h,
                                height: px(line_h.max(f32::from(disp_h))),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                        }
                        Some(Err(err)) => {
                            // 渲染失败：显示错误说明，源码仍留在文档里
                            let text = format!("Mermaid 渲染失败：{err}");
                            let run = TextRun {
                                len: text.len(),
                                font: base_font.clone(),
                                color: rgb(theme.red).into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            };
                            wrapped = window
                                .text_system()
                                .shape_text(
                                    SharedString::from(text),
                                    font_size,
                                    &[run],
                                    Some(bounds.size.width.max(px(40.))),
                                    None,
                                )
                                .ok()
                                .and_then(|mut lines| lines.pop());
                            entries.push(LineEntry {
                                wrapped,
                                origin: point(bounds.origin.x + px(16.), y),
                                width: bounds.size.width,
                                font_size,
                                row_h,
                                height: px(line_h),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                        }
                        None => {
                            // 还没渲染：先占位，同时提交后台渲染
                            diagram_requests.push(key);
                            entries.push(LineEntry {
                                wrapped: None,
                                origin: point(bounds.origin.x, y),
                                width: bounds.size.width,
                                font_size,
                                row_h,
                                height: px(line_h),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                        }
                    }
                    continue;
                }

                // 目录块（渲染态、非活动）：按文档大纲逐行画出标题，点击某一行跳过去。
                // 行高表给这一行留了「标题数」行的高度，条目本身不带文字（不能把光标放进目录）。
                if matches!(kind, Some(BlockKind::Toc)) && !is_source {
                    let (rows, boxes) = shape_toc_rows(
                        &view.outline,
                        point(bounds.origin.x, y),
                        bounds.size.width,
                        &base_font,
                        font_size,
                        row_h,
                        theme.fg,
                        theme.muted,
                        window,
                    );
                    toc_rows.extend(rows);
                    toc_boxes.extend(boxes);
                    entries.push(LineEntry {
                        wrapped: None,
                        origin: point(bounds.origin.x, y),
                        width: bounds.size.width,
                        font_size,
                        row_h,
                        height: px(line_h),
                        kind: kind.clone(),
                        rendered_row: None,
                    });
                    continue;
                }

                if is_source {
                    // 源码态：源行 + 行内辅助色（表格/图片/分割线行也显示源码）
                    let text = doc.text_slice(line_start..line_end);
                    let is_code = matches!(kind.as_ref(), Some(BlockKind::CodeBlock { .. }));
                    let mut runs = if let (true, Some(index)) = (is_code, block) {
                        // 代码块：整块 runs 按 (区间, revision, 暗色) 缓存；
                        // 未命中时从块首行起算（保留跨行高亮状态）
                        let binfo = doc.block(index);
                        let rev = doc.block_revision(index);
                        let key = (binfo.start, binfo.end, rev, dark);
                        let first_line_of_block = doc.line_of(binfo.start);
                        let line_runs = match code_cache.get(&key) {
                            Some(block_runs) => block_runs.get(line - first_line_of_block).cloned(),
                            None => {
                                let block_runs = match &pending_code {
                                    Some((pk, runs)) if *pk == key => Some(runs.clone()),
                                    _ => {
                                        let text = doc.block_text(index);
                                        let lang = match &binfo.kind {
                                            BlockKind::CodeBlock { info } => info.as_deref(),
                                            _ => None,
                                        };
                                        let all = highlight_code_block(
                                            &text, lang, dark, &theme, &mono_font,
                                        );
                                        pending_code = Some((key, all.clone()));
                                        Some(all)
                                    }
                                };
                                block_runs
                                    .and_then(|runs| runs.get(line - first_line_of_block).cloned())
                            }
                        };
                        line_runs.unwrap_or_default()
                    } else {
                        let spans = block
                            .filter(|index| Some(*index) == active_block)
                            .map(|index| {
                                let block_start = doc.block(index).start;
                                spans_for_line(
                                    &active_source_spans,
                                    line_start - block_start,
                                    line_end - block_start,
                                )
                            })
                            .unwrap_or_default();
                        let quote_depth = matches!(kind.as_ref(), Some(BlockKind::Quote))
                            .then(|| quote_depth_of_line(&text))
                            .unwrap_or(0);
                        let (font, color, _indent) = line_visual(
                            &theme,
                            kind.as_ref(),
                            is_active,
                            base_font.clone(),
                            &mono_font,
                            quote_depth,
                        );
                        let runs =
                            runs_from_spans(&theme, &text, &spans, font, color, 0, &mono_font);
                        let mut runs = runs;
                        if let Some(marked) = &marked_range {
                            apply_mark_underline(&theme, &mut runs, &text, marked, line_start);
                        }
                        runs
                    };
                    let quote_depth = matches!(kind.as_ref(), Some(BlockKind::Quote))
                        .then(|| quote_depth_of_line(&text))
                        .unwrap_or(0);
                    // 代码块：块内行号槽位（围栏行不编号，与 Typora / VS Code 一致）
                    let code_number = if is_code {
                        if let Some(index) = block {
                            let b = doc.block(index);
                            let first_l = doc.line_of(b.start);
                            let last_l = doc.line_of(b.end.saturating_sub(1).max(b.start));
                            let is_fence =
                                (line == first_l || line == last_l) && is_fence_line(text.trim());
                            (!is_fence).then(|| line - first_l)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    let gutter = if show_line_numbers && code_number.is_some() {
                        code_gutter_width(doc.line_count())
                    } else {
                        0.0
                    };
                    let indent = block_indent(kind.as_ref(), true, quote_depth, gutter);
                    let origin = point(bounds.origin.x + px(indent), y);
                    let width = bounds.size.width - px(indent);
                    if show_line_numbers && let Some(n) = code_number {
                        code_numbers.push(CodeLineNumber {
                            line_no: n,
                            origin: point(bounds.origin.x + px(16.0), y),
                            font_size,
                        });
                    }
                    let hide_this_fence = if let (true, Some(idx)) = (is_code, block) {
                        let b = doc.block(idx);
                        let fl = doc.line_of(b.start);
                        let ll = doc.line_of(b.end.saturating_sub(1).max(b.start));
                        !all_source
                            && active_block != Some(idx)
                            && ((line == fl && is_fence_line(text.trim()))
                                || (line == ll && line > fl && is_fence_line(text.trim())))
                    } else {
                        false
                    };
                    if hide_this_fence {
                        entries.push(LineEntry {
                            wrapped: None,
                            origin,
                            width,
                            font_size,
                            row_h,
                            height: px(line_h),
                            kind: kind.clone(),
                            rendered_row: None,
                        });
                        continue;
                    }
                    // 源码行换行；代码块按设置决定是否换行
                    if focus_mode && !all_source && block.is_some() && !is_active {
                        fade_runs(&mut runs, 0.42);
                    }
                    let wrap_width = (!is_code || code_wrap).then(|| width.max(px(40.)));
                    wrapped = window
                        .text_system()
                        .shape_text(
                            SharedString::from(text.clone()),
                            font_size,
                            &runs,
                            wrap_width,
                            None,
                        )
                        .ok()
                        .and_then(|lines| lines.into_iter().next());
                    entries.push(LineEntry {
                        wrapped,
                        origin,
                        width,
                        font_size,
                        row_h,
                        height: px(line_h),
                        kind: kind.clone(),
                        rendered_row: None,
                    });
                    continue;
                }

                match kind.as_ref() {
                    Some(BlockKind::Table { .. }) => {
                        // 表格渲染态（含活动单元格就地编辑）：本行 = 表格的一行，网格在 paint 阶段绘制
                        let Some(index) = block else {
                            continue;
                        };
                        let table = doc.block(index);
                        let first_line_of_block = doc.line_of(table.start);
                        let row = line - first_line_of_block;
                        if row == 1 {
                            // 分隔行在渲染态不占行，高度 0
                            entries.push(LineEntry {
                                wrapped: None,
                                origin: point(bounds.origin.x, y),
                                width: bounds.size.width,
                                font_size,
                                row_h,
                                height: px(0.),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                            continue;
                        }
                        let text = doc.text_slice(line_start..line_end);
                        let is_active_row = Some(index) == active_block
                            && doc.line_of(sel.head.min(doc.len_bytes())) == line;
                        let active_col = is_active_row
                            .then(|| {
                                commands::table_cell_col_at(
                                    &text,
                                    sel.head.saturating_sub(line_start),
                                )
                            })
                            .flatten();
                        let mut active_entry_wrapped: Option<WrappedLine> = None;
                        let mut active_entry_origin = point(bounds.origin.x, y);
                        let mut active_entry_row_h = row_h;
                        let mut active_rendered_row: Option<RenderedRowInfo> = None;

                        if let Some(alignments) = table_alignments(&kind).cloned() {
                            let col_widths = match &current_table_layout {
                                Some((prev_idx, widths)) if *prev_idx == index => widths.clone(),
                                _ => {
                                    let layout = cached_table_layout(
                                        &view.table_layout_cache,
                                        doc,
                                        index,
                                        &alignments,
                                        bounds.size.width,
                                        font_size,
                                    );
                                    let widths = layout.col_widths.clone();
                                    current_table_layout = Some((index, widths.clone()));
                                    widths
                                }
                            };
                            let cell_font_size = (font_size * 0.92).max(px(13.));
                            let row_paint = prepaint_table_row(
                                bounds.origin.x,
                                bounds.size.width,
                                y,
                                line_h,
                                &text,
                                line_start,
                                &alignments,
                                col_widths.clone(),
                                row == 0,
                                row,
                                &base_font,
                                &mono_font,
                                font_size,
                                &theme,
                                active_col,
                                math_cache,
                                has_math_renderer,
                                &mut math_requests,
                                image_cache,
                                doc_dir.as_deref(),
                                &mut image_requests,
                                &mut images,
                                window,
                            );

                            for (col, cell_p) in row_paint.prepared_cells.iter().enumerate() {
                                let caret_rel = commands::table_cell_caret_offset(&text, col);
                                let (cs_edit, ce_edit) =
                                    commands::table_cell_editable_span(&text, col)
                                        .unwrap_or((caret_rel, caret_rel));
                                let cell_src_start = line_start + cs_edit;
                                let cell_src_end = line_start + ce_edit;
                                let raw_edit = &text[cs_edit..ce_edit];
                                let cell_w = cell_p.cell_w;
                                let cell_line_h = cell_p.cell_line_h;
                                let text_origin = cell_p.text_origin;
                                let shaped_cell = &cell_p.wrapped;
                                let col_w = cell_p.col_w;
                                let cell_x = cell_p.col_left;

                                if cell_p.is_active {
                                    // 活动单元格焦点外框
                                    let cell_box = Bounds::new(
                                        point(cell_x + px(1.), y + px(1.)),
                                        size(
                                            (col_w - px(2.)).max(px(4.)),
                                            (px(line_h) - px(2.)).max(px(4.)),
                                        ),
                                    );
                                    overlays.push(fill(
                                        Bounds::new(
                                            cell_box.origin,
                                            size(cell_box.size.width, px(1.5)),
                                        ),
                                        rgb(theme.blue),
                                    ));
                                    overlays.push(fill(
                                        Bounds::new(
                                            point(cell_box.left(), cell_box.bottom() - px(1.5)),
                                            size(cell_box.size.width, px(1.5)),
                                        ),
                                        rgb(theme.blue),
                                    ));
                                    overlays.push(fill(
                                        Bounds::new(
                                            cell_box.origin,
                                            size(px(1.5), cell_box.size.height),
                                        ),
                                        rgb(theme.blue),
                                    ));
                                    overlays.push(fill(
                                        Bounds::new(
                                            point(cell_box.right() - px(1.5), cell_box.top()),
                                            size(px(1.5), cell_box.size.height),
                                        ),
                                        rgb(theme.blue),
                                    ));

                                    // 活动单元格内选区高亮
                                    if !selection.is_empty()
                                        && selection.end > cell_src_start
                                        && selection.start < cell_src_end
                                        && let Some(w_cell) = shaped_cell.as_ref()
                                    {
                                        let s_rel = selection.start.saturating_sub(cell_src_start);
                                        let e_rel = selection
                                            .end
                                            .min(cell_src_end)
                                            .saturating_sub(cell_src_start);
                                        for (rix, (rs, re)) in
                                            wrapped_row_ranges(w_cell).into_iter().enumerate()
                                        {
                                            let s = s_rel.clamp(rs, re);
                                            let e = e_rel.clamp(rs, re);
                                            if s >= e {
                                                continue;
                                            }
                                            let x0 = w_cell
                                                .position_for_index(s, cell_line_h)
                                                .map_or(0.0, |p| f32::from(p.x));
                                            let x1 = w_cell
                                                .position_for_index(e, cell_line_h)
                                                .map_or(f32::from(cell_w), |p| f32::from(p.x));
                                            if x1 > x0 {
                                                let (by, bh) = centered_line_band(
                                                    w_cell,
                                                    cell_font_size,
                                                    1.35,
                                                    f32::from(cell_line_h),
                                                );
                                                let mut sq = fill(
                                                    Bounds::new(
                                                        point(
                                                            text_origin.x + px(x0),
                                                            text_origin.y
                                                                + px(f32::from(cell_line_h)
                                                                    * rix as f32
                                                                    + by),
                                                        ),
                                                        size(px(x1 - x0), px(bh)),
                                                    ),
                                                    rgba(theme.selection),
                                                );
                                                sq.corner_radii = (2.5).into();
                                                underlays.push(sq);
                                            }
                                        }
                                    }

                                    // 活动单元格内光标（兼容空单元格与多字节位置）
                                    if focused && sel.is_empty() {
                                        let local = sel
                                            .head
                                            .saturating_sub(cell_src_start)
                                            .min(raw_edit.len());
                                        let (cell_spans, _) = parse_inline(raw_edit);
                                        let caret_color = caret_color_for_offset(
                                            &theme,
                                            false,
                                            &cell_spans,
                                            local,
                                        );
                                        if let Some(w_cell) = shaped_cell.as_ref()
                                            && let Some(pos) =
                                                w_cell.position_for_index(local, cell_line_h)
                                        {
                                            let (by, bh) = centered_line_band(
                                                w_cell,
                                                cell_font_size,
                                                1.35,
                                                f32::from(cell_line_h),
                                            );
                                            overlays.push(fill(
                                                Bounds::new(
                                                    point(
                                                        text_origin.x + pos.x,
                                                        text_origin.y + pos.y + px(by),
                                                    ),
                                                    size(px(2.), px(bh)),
                                                ),
                                                caret_color,
                                            ));
                                        } else {
                                            let caret_h = cell_font_size * 1.2;
                                            let caret_y = text_origin.y
                                                + ((cell_line_h - caret_h) * 0.5).max(px(0.));
                                            overlays.push(fill(
                                                Bounds::new(
                                                    point(text_origin.x, caret_y),
                                                    size(px(2.), caret_h),
                                                ),
                                                caret_color,
                                            ));
                                        }
                                    }

                                    active_entry_origin = text_origin;
                                    active_entry_row_h = f32::from(cell_line_h);
                                    active_rendered_row = Some(RenderedRowInfo {
                                        block_start: line_start,
                                        content_len: ce_edit - cs_edit,
                                        prefix_len: 0,
                                        map: (cs_edit..ce_edit).map(|i| i as u32).collect(),
                                    });
                                    active_entry_wrapped = shaped_cell.clone();
                                }

                                table_cells.push(TableCellHit {
                                    bounds: Bounds::new(point(cell_x, y), size(col_w, px(line_h))),
                                    offset: line_start + caret_rel,
                                    wrapped: shaped_cell.clone(),
                                    text_origin,
                                    cell_line_h,
                                    cell_w,
                                    alignment: alignments
                                        .get(col)
                                        .copied()
                                        .unwrap_or(nmd_core::TableAlignment::None),
                                    is_active: cell_p.is_active,
                                    src_start: cell_src_start,
                                    src_end: cell_src_end,
                                });
                            }

                            table_rows.push(row_paint);
                        }
                        entries.push(LineEntry {
                            wrapped: active_entry_wrapped,
                            origin: active_entry_origin,
                            width: bounds.size.width,
                            font_size,
                            row_h: active_entry_row_h,
                            height: px(line_h),
                            kind: kind.clone(),
                            rendered_row: active_rendered_row,
                        });
                        continue;
                    }
                    Some(BlockKind::Image { alt, url, size }) => {
                        let img_before = images.len();
                        // 图片渲染态：缓存命中画圆角图+图题；未加载/失败 → 占位行 + 异步解码
                        wrapped = prepaint_image_block(
                            alt,
                            url,
                            *size,
                            doc_dir.as_deref(),
                            bounds,
                            y,
                            font_size,
                            &theme,
                            &base_font,
                            image_cache,
                            window,
                            &mut underlays,
                            &mut images,
                            &mut image_requests,
                        );
                        if images.len() > img_before {
                            let src_range = block
                                .map(|index| {
                                    let b = doc.block(index);
                                    b.start..b.end
                                })
                                .unwrap_or(0..0);
                            image_boxes.push(ImageHitBox {
                                bounds: images[img_before].bounds,
                                url: url.clone(),
                                alt: alt.clone(),
                                resolved_key: resolve_image_url(url, doc_dir.as_deref()),
                                src_range,
                            });
                        }
                        entries.push(LineEntry {
                            wrapped,
                            origin: point(bounds.origin.x, y),
                            width: bounds.size.width,
                            font_size,
                            row_h,
                            height: px(line_h),
                            kind: kind.clone(),
                            rendered_row: None,
                        });
                    }
                    Some(BlockKind::ThematicBreak) => {
                        // 渲染态分割线：横线由块级图形绘制；行占位
                        entries.push(LineEntry {
                            wrapped: None,
                            origin: point(bounds.origin.x, y),
                            width: bounds.size.width,
                            font_size,
                            row_h,
                            height: px(line_h),
                            kind: kind.clone(),
                            rendered_row: None,
                        });
                    }
                    Some(BlockKind::MathBlock) => {
                        let Some(index) = block else {
                            continue;
                        };
                        let binfo = doc.block(index);
                        let is_first = doc.line_of(binfo.start) == line;
                        let formula = extract_math_formula(&doc.block_text(index));
                        let raw_line = doc.text_slice(line_start..line_end);
                        let img_before = images.len();
                        let entry = prepaint_math_block_line(
                            window,
                            bounds,
                            y,
                            line_h,
                            row_h,
                            font_size,
                            &theme,
                            &base_font,
                            &mono_font,
                            &formula,
                            &raw_line,
                            is_first,
                            math_cache,
                            has_math_renderer,
                            &mut math_requests,
                            &mut images,
                        );
                        if is_first && images.len() > img_before {
                            let formula_start = doc
                                .block_text(index)
                                .find(&formula)
                                .map_or(binfo.start, |rel| binfo.start + rel);
                            let formula_end = (formula_start + formula.len()).min(binfo.end);
                            math_boxes.push(MathHitBox {
                                bounds: images[img_before].bounds,
                                src_range: formula_start..formula_end,
                                latex: formula,
                            });
                        }
                        entries.push(entry);
                    }
                    _ => {
                        // 其余块渲染态：剥离标记的排版行
                        let Some(index) = block else {
                            continue;
                        };
                        let block_info = doc.block(index);
                        let first_line_of_block = doc.line_of(block_info.start);
                        let last_line_of_block =
                            doc.line_of(block_info.end.saturating_sub(1).max(block_info.start));
                        let line_in_block = line - first_line_of_block;
                        let source_count = last_line_of_block - first_line_of_block + 1;

                        // Setext 标题底线行（`===` / `---`）：渲染态隐藏标记
                        if matches!(kind.as_ref(), Some(BlockKind::Heading { .. }))
                            && line_in_block > 0
                        {
                            entries.push(LineEntry {
                                wrapped: None,
                                origin: point(bounds.origin.x, y),
                                width: bounds.size.width,
                                font_size,
                                row_h,
                                height: px(line_h),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                            continue;
                        }

                        // 每块构建一次渲染行（缓存按 (revision, 起止) 校验）
                        let need_rebuild =
                            rendered_block.as_ref().is_none_or(|rb| rb.index != index);
                        if need_rebuild {
                            let rev = doc.block_revision(index);
                            let cached = rendered_cache.get(index).is_some_and(|entry| {
                                entry.revision == rev
                                    && entry.start == block_info.start
                                    && entry.end == block_info.end
                                    && entry.defs_sig == defs_sig
                            });
                            let inline = if cached {
                                let entry = &rendered_cache[index];
                                build_rendered_block(
                                    index,
                                    &entry.rendered.text,
                                    &entry.rendered.spans,
                                    &entry.rendered.inline_maths,
                                    &entry.rendered.inline_images,
                                    &entry.rendered.footnote_refs,
                                )
                            } else {
                                let parsed =
                                    parse_inline_with_defs(&doc.block_text(index), &defs).1;
                                rendered_updates.push((
                                    index,
                                    RenderedEntry {
                                        revision: rev,
                                        start: block_info.start,
                                        end: block_info.end,
                                        defs_sig,
                                        rendered: parsed.clone(),
                                    },
                                ));
                                build_rendered_block(
                                    index,
                                    &parsed.text,
                                    &parsed.spans,
                                    &parsed.inline_maths,
                                    &parsed.inline_images,
                                    &parsed.footnote_refs,
                                )
                            };
                            rendered_block = Some(inline);
                        }

                        let is_setext_first =
                            matches!(kind.as_ref(), Some(BlockKind::Heading { .. }))
                                && source_count > 1
                                && line_in_block == 0;
                        if let Some(rb) = rendered_block.as_ref()
                            && (rb.lines.len() == source_count || is_setext_first)
                            && let Some((
                                content,
                                spans,
                                line_off,
                                line_maths,
                                line_images,
                                line_footnotes,
                            )) = rb.lines.get(line_in_block)
                        {
                            // 本帧新解析（缓存未命中）时从 rendered_updates 取映射
                            let fresh_map = rendered_updates.iter().rev().find_map(|(idx, e)| {
                                (*idx == index)
                                    .then(|| {
                                        e.rendered
                                            .source_map
                                            .get(*line_off..*line_off + content.len())
                                            .map(<[u32]>::to_vec)
                                    })
                                    .flatten()
                            });
                            // 行映射信息（精确点击/选区高亮，Phase 2-G3）
                            let cached_map = rendered_cache
                                .get(index)
                                .filter(|entry| {
                                    entry.revision == doc.block_revision(index)
                                        && entry.start == block_info.start
                                        && entry.end == block_info.end
                                })
                                .and_then(|entry| {
                                    entry
                                        .rendered
                                        .source_map
                                        .get(*line_off..*line_off + content.len())
                                        .map(<[u32]>::to_vec)
                                });
                            let raw_map = cached_map.or(fresh_map);
                            let quote_depth = matches!(kind.as_ref(), Some(BlockKind::Quote))
                                .then(|| quote_depth_of_line(&doc.text_slice(line_start..line_end)))
                                .unwrap_or(0);
                            let (mut font, color, base_indent) = line_visual(
                                &theme,
                                kind.as_ref(),
                                false,
                                base_font.clone(),
                                &mono_font,
                                quote_depth,
                            );
                            // 定义列表（渲染层识别）：术语行加粗，定义行去掉 `: ` 并缩进
                            let mut content = content.clone();
                            let mut definition_indent = 0.0;
                            let mut definition_bold = false;
                            if let Some((indent_extra, bold, text)) =
                                definition_line(&kind, line_in_block, &content)
                            {
                                definition_indent = indent_extra;
                                definition_bold = bold;
                                content = text;
                            }
                            if definition_bold {
                                font.weight = gpui::FontWeight(600.);
                            }
                            let indent = base_indent + definition_indent;
                            let origin = point(bounds.origin.x + px(indent), y);
                            let width = bounds.size.width - px(indent);
                            let prefix_text = item_prefix(
                                &kind,
                                line == first_line_of_block,
                                footnote_number_for(&kind, &defs),
                            );
                            let prepared = prepare_rendered_line_with_inline_math(
                                &content,
                                spans,
                                line_maths,
                                line_images,
                                image_cache,
                                doc_dir.as_deref(),
                                &mut image_requests,
                                raw_map.as_deref(),
                                prefix_text.len(),
                                font_size,
                                &font,
                                theme.fg,
                                math_cache,
                                has_math_renderer,
                                &mut math_requests,
                                window,
                            );
                            let rendered_row = prepared.map.map(|map| RenderedRowInfo {
                                block_start: block_info.start,
                                content_len: prepared.content.len(),
                                prefix_len: prefix_text.len(),
                                map,
                            });
                            let full_text = format!("{prefix_text}{}", prepared.content);
                            let mut runs = runs_from_spans(
                                &theme,
                                &full_text,
                                &prepared.spans,
                                font,
                                color,
                                prefix_text.len(),
                                &mono_font,
                            );
                            if focus_mode && !preview_mode && block.is_some() && !is_active {
                                fade_runs(&mut runs, 0.42);
                            }
                            wrapped = window
                                .text_system()
                                .shape_text(
                                    SharedString::from(full_text),
                                    font_size,
                                    &runs,
                                    Some(width.max(px(40.))),
                                    None,
                                )
                                .ok()
                                .and_then(|lines| lines.into_iter().next());
                            place_inline_math_images(
                                prepared.placed,
                                wrapped.as_ref(),
                                origin,
                                row_h,
                                block_info.start,
                                font_size,
                                line_height,
                                &mut images,
                                Some(&mut math_boxes),
                            );
                            place_inline_images(
                                prepared.placed_images,
                                wrapped.as_ref(),
                                origin,
                                row_h,
                                &mut images,
                            );
                            place_footnote_refs(
                                line_footnotes,
                                wrapped.as_ref(),
                                origin,
                                row_h,
                                &mut footnote_boxes,
                            );
                            // 脚注定义块首行的编号前缀：点击回跳到首次引用
                            if line == first_line_of_block
                                && !prefix_text.is_empty()
                                && let Some(BlockKind::FootnoteDef { label }) = kind.as_ref()
                            {
                                footnote_back_boxes.push(FootnoteBackHitBox {
                                    bounds: Bounds::new(
                                        origin,
                                        size(px(f32::from(width).min(48.0)), px(row_h)),
                                    ),
                                    label: nmd_core::parser::normalize_link_label(label),
                                });
                            }
                            entries.push(LineEntry {
                                wrapped,
                                origin,
                                width,
                                font_size,
                                row_h,
                                height: px(line_h),
                                kind: kind.clone(),
                                rendered_row,
                            });
                            // 任务列表勾选框（首行；按层级缩进对齐）
                            if line == first_line_of_block
                                && let Some(BlockKind::ListItem {
                                    marker: nmd_core::ListMarker::Task { checked, .. },
                                    depth,
                                }) = kind.as_ref()
                            {
                                let box_size = TASK_BOX_SIZE;
                                let box_y = origin.y + px((row_h - box_size) / 2.);
                                let box_x = bounds.origin.x
                                    + px(TASK_BOX_LEFT + (*depth as f32) * LIST_DEPTH_STEP);
                                let box_bounds = Bounds::new(
                                    point(box_x, box_y),
                                    size(px(box_size), px(box_size)),
                                );
                                if *checked {
                                    let mut q = fill(box_bounds, rgb(theme.blue));
                                    q.corner_radii = (3.0).into();
                                    underlays.push(q);
                                } else {
                                    let mut q = fill(box_bounds, rgb(theme.surface));
                                    q.corner_radii = (3.0).into();
                                    q.border_widths = (1.5).into();
                                    q.border_color = rgb(theme.overlay).into();
                                    underlays.push(q);
                                }
                                task_boxes.push((box_bounds, index));
                            }
                        } else {
                            // 行数不一致兜底：源码态
                            let text = doc.text_slice(line_start..line_end);
                            let runs = vec![TextRun {
                                len: text.len(),
                                font: base_font.clone(),
                                color: rgb(theme.fg).into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            wrapped = window
                                .text_system()
                                .shape_text(
                                    SharedString::from(text),
                                    font_size,
                                    &runs,
                                    Some(bounds.size.width.max(px(40.))),
                                    None,
                                )
                                .ok()
                                .and_then(|lines| lines.into_iter().next());
                            entries.push(LineEntry {
                                wrapped,
                                origin: point(bounds.origin.x, y),
                                width: bounds.size.width,
                                font_size,
                                row_h,
                                height: px(line_h),
                                kind: kind.clone(),
                                rendered_row: None,
                            });
                        }
                    }
                }
            }
            if let Some(pending) = pending_code {
                code_updates.push(pending);
            }
            // 列表层级竖线：所有可视列表项一起算，跨项连线才连贯
            build_list_container_quads(bounds, &list_items, LINE_GAP * 2.5, &theme, &mut underlays);

            // 块级图形（代码块底色、引用条、分割线、活动块强调条）——仅可视块
            let lo_blk = spans.partition_point(|&(_, last)| last < first_line);
            let hi_blk = spans.partition_point(|&(first, _)| first < last_line);
            // 列表项跨度（内容坐标）：渲染态才画层级竖线
            if !all_source {
                for (index, &(first_line_of_block, last_line_of_block)) in spans
                    .iter()
                    .enumerate()
                    .skip(lo_blk)
                    .take(hi_blk.saturating_sub(lo_blk))
                {
                    if let BlockKind::ListItem { depth, .. } = &doc.block(index).kind {
                        list_items.push((
                            *depth,
                            prefix[first_line_of_block],
                            prefix[last_line_of_block] + heights[last_line_of_block],
                        ));
                    }
                }
            }
            for (index, &(first_line_of_block, last_line_of_block)) in spans
                .iter()
                .enumerate()
                .skip(lo_blk)
                .take(hi_blk.saturating_sub(lo_blk))
            {
                let block = doc.block(index);
                let (top_margin, bottom_margin) = block_vertical_margins(&block.kind);
                let top = bounds.origin.y + px(prefix[first_line_of_block] + top_margin * 0.3);
                // 渲染态 Setext 标题的底线行零高：装饰线与强调条以标题文字行为底边
                let last_shown_line = if hidden_setext_underline(
                    &block.kind,
                    first_line_of_block,
                    last_line_of_block,
                    !all_source,
                    Some(index) == active_block,
                ) {
                    first_line_of_block
                } else {
                    last_line_of_block
                };
                let bottom = bounds.origin.y
                    + px(prefix[last_shown_line] + heights[last_shown_line] - bottom_margin * 0.3);
                match &block.kind {
                    BlockKind::CodeBlock { info } => {
                        let (card_bounds, hdr_h) = build_code_block_card(
                            bounds,
                            prefix,
                            heights,
                            (first_line_of_block, last_line_of_block),
                            &theme,
                            Some(index) == active_block,
                            &mut underlays,
                        );
                        if first_line_of_block >= first_line && card_bounds.size.height >= px(24.) {
                            code_badges.push(CodeCopyBadge {
                                card_bounds,
                                hdr_h,
                                lang: info.as_deref().unwrap_or("").trim().to_string(),
                                block_index: index,
                                hide_fences: !all_source && Some(index) != active_block,
                            });
                        }
                    }
                    BlockKind::MathBlock => {
                        build_math_block_card(
                            bounds,
                            prefix,
                            heights,
                            (first_line_of_block, last_line_of_block),
                            &theme,
                            Some(index) == active_block,
                            &mut underlays,
                            &mut overlays,
                        );
                    }
                    BlockKind::Quote => build_quote_card_for_block(
                        bounds,
                        (top, bottom),
                        doc,
                        index,
                        prefix,
                        heights,
                        (first_line_of_block, last_line_of_block),
                        &theme,
                        dark,
                        &mut underlays,
                        &mut overlays,
                    ),
                    BlockKind::Heading { level } if *level <= 2 => {
                        overlays.push(fill(
                            Bounds::new(
                                point(bounds.origin.x, bottom - px(2.)),
                                size(bounds.size.width, px(1.)),
                            ),
                            rgb(theme.overlay),
                        ));
                    }
                    BlockKind::ThematicBreak => build_thematic_break_quads(
                        bounds,
                        top + px(heights[first_line_of_block]) / 2.,
                        &theme,
                        &mut overlays,
                    ),
                    _ => {}
                }
                if Some(index) == active_block {
                    overlays.push(fill(
                        Bounds::new(
                            point(bounds.origin.x - px(8.), top),
                            size(px(2.), (bottom - top).max(px(18.))),
                        ),
                        rgba(theme.accent_bar),
                    ));
                }
            }

            // 选区高亮：逐视觉行绘制。源码行选区 = 源偏移直映射；渲染行经
            // source_map 换算为 entry 文本偏移后按 wrap 边界分片（Phase 2-G3）
            if !selection.is_empty() {
                for (i, entry) in entries.iter().enumerate() {
                    if !all_source && matches!(entry.kind, Some(BlockKind::Table { .. })) {
                        continue;
                    }
                    let line = first_line + i;
                    let ls = doc.line_start(line);
                    let le = doc.line_end(line);
                    if selection.end <= ls || selection.start >= le {
                        continue;
                    }
                    let Some(wrapped) = &entry.wrapped else {
                        continue;
                    };
                    let row_pitch = px(entry.row_h);
                    let entry_range: (usize, usize) = if let Some(row) = &entry.rendered_row {
                        let content_src_start = row.map.first().map_or(0, |&v| v as usize);
                        let content_src_end = row.map.last().map_or(0, |&v| v as usize + 1);
                        let c0 = if selection.start <= content_src_start {
                            0
                        } else {
                            row.map.partition_point(|&v| (v as usize) < selection.start)
                        };
                        let c1 = if selection.end >= content_src_end {
                            row.content_len
                        } else {
                            row.map.partition_point(|&v| (v as usize) < selection.end)
                        };
                        (row.prefix_len + c0, row.prefix_len + c1)
                    } else {
                        (
                            selection.start.saturating_sub(ls),
                            selection.end.min(le) - ls,
                        )
                    };
                    for (row_ix, (row_start, row_end)) in
                        wrapped_row_ranges(wrapped).into_iter().enumerate()
                    {
                        let s = entry_range.0.clamp(row_start, row_end);
                        let e = entry_range.1.clamp(row_start, row_end);
                        if s >= e {
                            continue;
                        }
                        let x0 = wrapped
                            .position_for_index(s, row_pitch)
                            .map_or(0.0, |p| f32::from(p.x));
                        let x1 = wrapped
                            .position_for_index(e, row_pitch)
                            .map_or(f32::from(entry.width), |p| f32::from(p.x));
                        if x1 <= x0 {
                            continue;
                        }
                        let (band_y, band_h) =
                            centered_line_band(wrapped, entry.font_size, line_height, entry.row_h);
                        let row_y = entry.origin.y + px(entry.row_h * row_ix as f32 + band_y);
                        let mut sel_quad = fill(
                            Bounds::new(
                                point(entry.origin.x + px(x0), row_y),
                                size(px(x1 - x0), px(band_h)),
                            ),
                            rgba(theme.selection),
                        );
                        sel_quad.corner_radii = (2.5).into();
                        underlays.push(sel_quad);
                    }
                }
            }

            // 查找匹配高亮（当前匹配蓝、其余黄；双指针 + 逐视觉行分片）
            if !matches.is_empty() {
                let mut mcur = 0usize;
                for (i, entry) in entries.iter().enumerate() {
                    let line = first_line + i;
                    let ls = doc.line_start(line);
                    let le = doc.line_end(line);
                    while mcur < matches.len() && matches[mcur].end <= ls {
                        mcur += 1;
                    }
                    let mut k = mcur;
                    while k < matches.len() && matches[k].start < le {
                        let match_range = &matches[k];
                        if match_range.start >= le || match_range.end <= ls {
                            k += 1;
                            continue;
                        }
                        let Some(wrapped) = &entry.wrapped else {
                            break;
                        };
                        let row_pitch = px(entry.row_h);
                        let entry_range: (usize, usize) = if let Some(row) = &entry.rendered_row {
                            let content_src_start = row.map.first().map_or(0, |&v| v as usize);
                            let content_src_end = row.map.last().map_or(0, |&v| v as usize + 1);
                            let c0 = if match_range.start <= content_src_start {
                                0
                            } else {
                                row.map
                                    .partition_point(|&v| (v as usize) < match_range.start)
                            };
                            let c1 = if match_range.end >= content_src_end {
                                row.content_len
                            } else {
                                row.map.partition_point(|&v| (v as usize) < match_range.end)
                            };
                            (row.prefix_len + c0, row.prefix_len + c1)
                        } else {
                            (
                                match_range.start.saturating_sub(ls),
                                match_range.end.min(le) - ls,
                            )
                        };
                        for (row_ix, (row_start, row_end)) in
                            wrapped_row_ranges(wrapped).into_iter().enumerate()
                        {
                            let s = entry_range.0.clamp(row_start, row_end);
                            let e = entry_range.1.clamp(row_start, row_end);
                            if s >= e {
                                continue;
                            }
                            let x0 = wrapped
                                .position_for_index(s, row_pitch)
                                .map_or(0.0, |p| f32::from(p.x));
                            let x1 = wrapped
                                .position_for_index(e, row_pitch)
                                .map_or(f32::from(entry.width), |p| f32::from(p.x));
                            if x1 <= x0 {
                                continue;
                            }
                            let (band_y, band_h) = centered_line_band(
                                wrapped,
                                entry.font_size,
                                line_height,
                                entry.row_h,
                            );
                            let row_y = entry.origin.y + px(entry.row_h * row_ix as f32 + band_y);
                            let color = if k == match_index {
                                rgba(theme.search_match_active)
                            } else {
                                rgba(theme.search_match)
                            };
                            let mut match_quad = fill(
                                Bounds::new(
                                    point(entry.origin.x + px(x0), row_y),
                                    size(px(x1 - x0), px(band_h)),
                                ),
                                color,
                            );
                            match_quad.corner_radii = (2.5).into();
                            underlays.push(match_quad);
                        }
                        k += 1;
                    }
                }
            }

            // 光标（塌缩点；光标所在块恒为源码态，wrap 后经
            // position_for_index 定位到视觉行内；表格活动单元格光标已在表格阶段绘制）
            if focused && sel.is_empty() {
                let cursor_line = doc.line_of(sel.head.min(doc.len_bytes()));
                if cursor_line >= first_line
                    && cursor_line < last_line
                    && let Some(entry) = entries.get(cursor_line - first_line)
                    && !(!all_source && matches!(entry.kind, Some(BlockKind::Table { .. })))
                {
                    let line_start = doc.line_start(cursor_line);
                    let line_end = doc.line_end(cursor_line);
                    let local = sel.head - line_start;
                    let rel_in_block =
                        active_block.map_or(0, |idx| sel.head.saturating_sub(doc.block(idx).start));
                    let caret_color = caret_color_for_offset(
                        &theme,
                        matches!(entry.kind, Some(BlockKind::MathBlock)),
                        &active_source_spans,
                        rel_in_block,
                    );
                    if let Some(wrapped) = &entry.wrapped
                        && let Some(pos) = wrapped.position_for_index(local, px(entry.row_h))
                    {
                        let (band_y, band_h) =
                            centered_line_band(wrapped, entry.font_size, line_height, entry.row_h);
                        overlays.push(fill(
                            Bounds::new(
                                point(entry.origin.x + pos.x, entry.origin.y + pos.y + px(band_y)),
                                size(px(2.), px(band_h)),
                            ),
                            caret_color,
                        ));
                    } else if line_start == line_end {
                        let (band_y, band_h) = centered_band_for_glyphs(
                            0.0,
                            entry.font_size,
                            line_height,
                            entry.row_h,
                        );
                        overlays.push(fill(
                            Bounds::new(
                                point(entry.origin.x, entry.origin.y + px(band_y)),
                                size(px(2.), px(band_h)),
                            ),
                            caret_color,
                        ));
                    }
                }
            }

            // AI 流式 Ghost Text（斜体灰显附加在建议位置，不干扰文档字节偏移）
            let ghost_lines = if let Some(ghost) = view.ai_ghost.as_ref()
                && !ghost.text.is_empty()
            {
                let anchor = ghost.at.min(doc.len_bytes());
                let g_line = doc.line_of(anchor);
                if g_line >= first_line
                    && g_line < last_line
                    && let Some(entry) = entries.get(g_line - first_line)
                    && let Some(wrapped) = &entry.wrapped
                {
                    let local = anchor - doc.line_start(g_line);
                    if let Some(pos) = wrapped.position_for_index(local, px(entry.row_h)) {
                        let mut ghost_font = gpui::font(view.settings.body_font.clone());
                        ghost_font.style = gpui::FontStyle::Italic;
                        let ghost_color: gpui::Hsla = rgb(theme.muted).into();
                        let ghost_accent: gpui::Hsla = rgb(theme.blue).into();
                        // 按行塑形；差异高亮区间相对 ghost 全文，行内偏移 = 全文偏移 - 行起点
                        let mut consumed = 0usize;
                        let shaped: Vec<WrappedLine> = ghost
                            .text
                            .split('\n')
                            .filter_map(|seg| {
                                let seg_start = consumed;
                                consumed += seg.len() + 1; // +1 跳过 '\n'
                                let avail = (bounds.size.width - pos.x).max(px(40.));
                                shape_ghost_line(
                                    window,
                                    seg,
                                    seg_start,
                                    entry.font_size,
                                    ghost_font.clone(),
                                    ghost_color,
                                    ghost_accent,
                                    &ghost.changed_spans,
                                    avail,
                                )
                            })
                            .collect();
                        Some((
                            point(entry.origin.x + pos.x, entry.origin.y + pos.y),
                            entry.row_h,
                            shaped,
                        ))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let math_preview = if focused && !all_source {
                if let Some(idx) = active_block {
                    let b = doc.block(idx);
                    match &b.kind {
                        BlockKind::MathBlock => {
                            let formula = extract_math_formula(&doc.block_text(idx));
                            let last_l = doc
                                .line_of(b.end.saturating_sub(1).max(b.start))
                                .min(heights.len().saturating_sub(1));
                            let anchor_y = bounds.origin.y
                                + px(prefix.get(last_l).copied().unwrap_or(0.0)
                                    + heights.get(last_l).copied().unwrap_or(0.0)
                                    + 4.0);
                            build_math_preview_card(
                                bounds.origin.x,
                                anchor_y,
                                f32::from(bounds.size.width),
                                &formula,
                                false,
                                base_size,
                                &theme,
                                &base_font,
                                math_cache,
                                has_math_renderer,
                                &mut math_requests,
                                window,
                            )
                        }
                        BlockKind::CodeBlock { .. } | BlockKind::Table { .. } => None,
                        _ => {
                            let b_text = doc.block_text(idx);
                            let rel = sel.head.saturating_sub(b.start);
                            if let Some((_, formula)) =
                                nmd_core::inline::inline_math_at(&b_text, rel)
                            {
                                let cur_line = doc.line_of(sel.head.min(doc.len_bytes()));
                                if let Some(entry) = cur_line
                                    .checked_sub(first_line)
                                    .and_then(|i| entries.get(i))
                                {
                                    let pos_y = entry
                                        .wrapped
                                        .as_ref()
                                        .and_then(|w| {
                                            w.position_for_index(
                                                sel.head.saturating_sub(doc.line_start(cur_line)),
                                                px(entry.row_h),
                                            )
                                        })
                                        .map_or(px(0.), |p| p.y);
                                    let anchor_x = entry.origin.x;
                                    let anchor_y = entry.origin.y + pos_y + px(entry.row_h + 4.0);
                                    build_math_preview_card(
                                        anchor_x,
                                        anchor_y,
                                        f32::from(entry.width),
                                        &formula,
                                        true,
                                        entry.font_size,
                                        &theme,
                                        &base_font,
                                        math_cache,
                                        has_math_renderer,
                                        &mut math_requests,
                                        window,
                                    )
                                } else {
                                    None
                                }
                            } else {
                                None
                            }
                        }
                    }
                } else {
                    None
                }
            } else {
                None
            };

            let table_anchor = if !all_source
                && let Some(idx) = active_block
                && matches!(doc.block(idx).kind, BlockKind::Table { .. })
            {
                let table_block = doc.block(idx);
                let first_l = doc.line_of(table_block.start);
                if first_l < prefix.len() {
                    let table_top_y = bounds.origin.y
                        + px(prefix[first_l] + block_vertical_margins(&table_block.kind).0);
                    let rel_top = f32::from(table_top_y - mask.origin.y);
                    let alignments = if let BlockKind::Table { alignments } = &table_block.kind {
                        alignments.clone()
                    } else {
                        Vec::new()
                    };
                    let table_w = current_table_layout
                        .as_ref()
                        .filter(|(ti, _)| *ti == idx)
                        .map(|(_, ws)| ws.iter().map(|&w| f32::from(w)).sum::<f32>())
                        .unwrap_or_else(|| {
                            let layout = cached_table_layout(
                                &view.table_layout_cache,
                                doc,
                                idx,
                                &alignments,
                                bounds.size.width,
                                base_size,
                            );
                            f32::from(layout.table_width)
                        });
                    let right_pad = f32::from(mask.right() - (bounds.origin.x + px(table_w)));
                    Some((
                        rel_top,
                        right_pad,
                        f32::from(mask.size.width),
                        f32::from(mask.size.height),
                    ))
                } else {
                    None
                }
            } else {
                None
            };

            let visible_lines = entries.iter().filter(|e| e.height > px(0.)).count();

            // ---- 行高校正：行高由「视觉行数 × 行距」推导的行，真实折行数必须与
            //      行高表依据的行数一致，否则多出的文字会压到下一行或下一个块上 ----
            let mut row_fixes: Vec<(usize, u32)> = Vec::new();
            for (i, entry) in entries.iter().enumerate() {
                let Some(wrapped) = entry.wrapped.as_ref() else {
                    continue;
                };
                let line = first_line + i;
                let at_block_edge = entry.kind.is_some()
                    && doc.block_at(doc.line_start(line)).is_some_and(|index| {
                        let b = doc.block(index);
                        line == doc.line_of(b.start)
                            || line == doc.line_of(b.end.saturating_sub(1).max(b.start))
                    });
                if !row_count_drives_height(entry.kind.as_ref(), all_source, at_block_edge) {
                    continue;
                }
                let real = wrapped_row_count(wrapped);
                if counts.get(line) != Some(&real) {
                    row_fixes.push((line, real));
                }
            }

            (
                entries,
                underlays,
                overlays,
                table_rows,
                images,
                task_boxes,
                table_cells,
                code_badges,
                image_boxes,
                math_boxes,
                footnote_boxes,
                footnote_back_boxes,
                line_numbers,
                math_preview,
                ghost_lines,
                first_line,
                visible_lines,
                line_count,
                rendered_updates,
                code_updates,
                image_requests,
                math_requests,
                viewport_h,
                table_anchor,
                row_fixes,
                toc_rows,
                toc_boxes,
                code_numbers,
                diagram_requests,
            )
        };

        // 估算行数与真实折行数不符：写回真实行数并重建行高表，随后重排一次，使本帧
        // 直接按校正后的几何绘制。重排后可视范围边缘可能新进入需要校正的行，
        // 这部分留到下一帧处理——每帧最多排版两遍。
        let mut pass = 0u8;
        let (
            entries,
            underlays,
            overlays,
            table_rows,
            images,
            task_boxes,
            table_cells,
            code_badges,
            image_boxes,
            math_boxes,
            footnote_boxes,
            footnote_back_boxes,
            line_numbers,
            math_preview,
            ghost_lines,
            base_line,
            visible_lines,
            total_lines,
            rendered_updates,
            code_updates,
            image_requests,
            math_requests,
            viewport_h,
            table_anchor,
            _,
            toc_rows,
            toc_boxes,
            code_numbers,
            diagram_requests,
        ) = loop {
            pass += 1;
            let mut out = layout_pass(window, cx);
            let fixes = std::mem::take(&mut out.24);
            if fixes.is_empty() {
                break out;
            }
            let last_pass = pass >= 2;
            self.view.update(cx, |view, cx| {
                for (line, rows) in fixes {
                    if let Some(count) = view.visual_counts.get_mut(line) {
                        *count = rows;
                    }
                }
                view.counts_gen += 1;
                view.sync_heights(f32::from(base_size), theme.fg);
                cx.notify();
            });
            if last_pass {
                break out;
            }
        };

        // ---- 写回段：借用已释放 ----
        let prepaint_us = t0.elapsed().as_secs_f64() * 1e6;
        {
            let view = self.view.read(cx);
            // 渲染态缓存回填（仅本帧可视且过期的块；长度随块映射对齐）
            if !rendered_updates.is_empty() {
                let mut rendered = view.rendered.borrow_mut();
                rendered.truncate(view.doc.block_count());
                if rendered.len() < view.doc.block_count() {
                    rendered.resize_with(view.doc.block_count(), || RenderedEntry {
                        revision: u64::MAX,
                        start: usize::MAX,
                        end: usize::MAX,
                        defs_sig: u64::MAX,
                        rendered: RenderedInline::default(),
                    });
                }
                for (index, entry) in rendered_updates {
                    if index < rendered.len() {
                        rendered[index] = entry;
                    }
                }
            }
            // 代码高亮缓存回填（粗粒度 GC 防无界增长）
            store_code_cache_updates(view, code_updates);
            let mut perf = view.perf.get();
            perf.frame = perf.frame.wrapping_add(1);
            perf.prepaint_us = prepaint_us;
            perf.prepaint_ema_us = perf.prepaint_ema_us * 0.9 + prepaint_us * 0.1;
            perf.visible_lines = visible_lines;
            perf.total_lines = total_lines;
            view.perf.set(perf);
            view.viewport_h.set(viewport_h);
            let prev_anchor = view.active_table_anchor.get();
            let anchor_changed = match (prev_anchor, table_anchor) {
                (None, None) => false,
                (Some(a), Some(b)) => {
                    (a.0 - b.0).abs() > 1.5
                        || (a.1 - b.1).abs() > 1.5
                        || (a.2 - b.2).abs() > 1.5
                        || (a.3 - b.3).abs() > 1.5
                }
                _ => true,
            };
            if anchor_changed {
                view.active_table_anchor.set(table_anchor);
                window.refresh();
            }
        }
        spawn_image_requests(&self.view, image_requests, cx);
        spawn_math_requests(&self.view, math_requests, cx);
        spawn_diagram_requests(&self.view, diagram_requests, cx);

        PrepaintState {
            base_line,
            entries,
            underlays,
            overlays,
            table_rows,
            images,
            task_boxes,
            table_cells,
            code_badges,
            image_boxes,
            math_boxes,
            footnote_boxes,
            footnote_back_boxes,
            line_numbers,
            math_preview,
            ghost_lines,
            toc_rows,
            toc_boxes,
            code_numbers,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let t0 = std::time::Instant::now();
        let (focus_handle, perf_show, code_wrap) = {
            let view = self.view.read(cx);
            (
                view.focus.clone(),
                view.perf.get().show,
                view.settings.code_wrap,
            )
        };
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        for quad in prepaint.underlays.drain(..) {
            window.paint_quad(quad);
        }
        for entry in &prepaint.entries {
            paint_clipped_entry_opt(entry, !code_wrap, window, cx);
        }
        paint_toc_rows(&prepaint.toc_rows, bounds, window, cx);
        {
            let theme = theme_of_window(window, &self.view.read(cx).settings);
            paint_code_line_numbers(&prepaint.code_numbers, &theme, window, cx);
        }
        if let Some((origin, row_h, lines)) = &prepaint.ghost_lines {
            for (idx, wrapped) in lines.iter().enumerate() {
                let pt = if idx == 0 {
                    *origin
                } else {
                    point(
                        bounds.origin.x + px(16.),
                        origin.y + px(*row_h * idx as f32),
                    )
                };
                wrapped
                    .paint(pt, px(*row_h), TextAlign::Left, None, window, cx)
                    .ok();
            }
        }
        for quad in prepaint.overlays.drain(..) {
            window.paint_quad(quad);
        }
        // 表格网格 + 单元格文本
        let (theme, body_font, mono_font) = {
            let view = self.view.read(cx);
            (
                theme_of_window(window, &view.settings),
                view.settings.body_font.clone(),
                view.settings.mono_font.clone(),
            )
        };
        let _ = ensure_italic_fallback(window, &body_font, &mono_font);
        for row in &prepaint.table_rows {
            paint_table_row(row, window, cx, &theme);
        }
        paint_images(&prepaint.images, window, cx);

        // 任务列表已勾选项绘制对勾符号
        let checked_boxes: Vec<Bounds<Pixels>> = {
            let view = self.view.read(cx);
            prepaint
                .task_boxes
                .iter()
                .filter_map(|&(box_bounds, block_index)| {
                    if let Some(BlockKind::ListItem {
                        marker: nmd_core::ListMarker::Task { checked: true, .. },
                        ..
                    }) = view.doc.blocks().get(block_index).map(|b| &b.kind)
                    {
                        Some(box_bounds)
                    } else {
                        None
                    }
                })
                .collect()
        };
        paint_task_checkmarks(&checked_boxes, &body_font, window, cx);

        // 代码块顶部标题栏语言标签与动态复制按钮
        let (copied_state, hovered_copy) = {
            let view = self.view.read(cx);
            (view.copied_code_block, view.hovered_copy_block)
        };
        let mut code_copy_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
        let mut code_lang_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
        for badge in &prepaint.code_badges {
            let (copy_hit, lang_hit) = paint_code_copy_badge_with_lang(
                badge,
                copied_state,
                hovered_copy,
                &theme,
                (&body_font, &mono_font),
                window,
                cx,
            );
            code_copy_boxes.push((copy_hit, badge.block_index));
            if let Some(lb) = lang_hit {
                code_lang_boxes.push((lb, badge.block_index));
            }
        }

        // 编辑态公式实时预览浮层（置于所有正文字行上方）
        if let Some(card) = prepaint.math_preview.take() {
            paint_math_preview_card(card, window, cx);
        }

        // 帧耗时 overlay（F12 开关）
        if perf_show {
            paint_perf_overlay(&self.view, bounds, window, cx, &theme);
        }

        // 行号栏：画在版心左侧的 padding 区（不参与布局与命中测试）
        paint_line_numbers(&prepaint.line_numbers, bounds, &theme, window, cx);

        let entries = std::mem::take(&mut prepaint.entries);
        let base_line = prepaint.base_line;
        let task_boxes = std::mem::take(&mut prepaint.task_boxes);
        let table_cells = std::mem::take(&mut prepaint.table_cells);
        let image_boxes = std::mem::take(&mut prepaint.image_boxes);
        let toc_boxes = std::mem::take(&mut prepaint.toc_boxes);
        let code_numbers = std::mem::take(&mut prepaint.code_numbers);
        let math_boxes = std::mem::take(&mut prepaint.math_boxes);
        let footnote_boxes = std::mem::take(&mut prepaint.footnote_boxes);
        let footnote_back_boxes = std::mem::take(&mut prepaint.footnote_back_boxes);
        let paint_us = t0.elapsed().as_secs_f64() * 1e6;
        {
            let view = self.view.read(cx);
            let mut ht = view.hit_test.borrow_mut();
            ht.entries = entries;
            ht.entries_base = base_line;
            ht.task_boxes = task_boxes;
            ht.table_cells = table_cells;
            ht.code_copy_boxes = code_copy_boxes;
            ht.code_lang_boxes = code_lang_boxes;
            ht.image_boxes = image_boxes;
            ht.toc_boxes = toc_boxes;
            ht.code_numbers = code_numbers;
            ht.math_boxes = math_boxes;
            ht.footnote_boxes = footnote_boxes;
            ht.footnote_back_boxes = footnote_back_boxes;
            let mut perf = view.perf.get();
            perf.paint_us = paint_us;
            view.perf.set(perf);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: f32 = 18.0;

    fn heights_for(
        doc: &Document,
        counts: &[u32],
        active_block: Option<usize>,
        hide_markers: bool,
    ) -> HeightTable {
        rebuild_heights(
            doc,
            counts,
            &HashMap::new(),
            &HashMap::new(),
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            BASE,
            800.0,
            active_block,
            hide_markers,
            1.45,
            &HashSet::new(),
            0,
        )
    }

    fn pitch(kind: &BlockKind) -> f32 {
        f32::from(block_font_size(kind, px(BASE))) * 1.45 + LINE_GAP
    }

    #[test]
    fn row_count_drives_height_excludes_rows_sized_by_other_rules() {
        // 表格行高来自列宽协商；源码 / 预览模式下表格按普通源码行排版
        let table = BlockKind::Table {
            alignments: Vec::new(),
        };
        assert!(!row_count_drives_height(Some(&table), false, false));
        assert!(row_count_drives_height(Some(&table), true, false));

        // 非活动代码块的首尾行是标题栏 / 隐藏围栏，内部行才按折行数计
        let code = BlockKind::CodeBlock { info: None };
        assert!(!row_count_drives_height(Some(&code), false, true));
        assert!(row_count_drives_height(Some(&code), false, false));
        assert!(row_count_drives_height(Some(&code), true, true));

        // 其余块与块间空行都按折行数计
        assert!(row_count_drives_height(
            Some(&BlockKind::Paragraph),
            false,
            true
        ));
        assert!(row_count_drives_height(None, false, false));
    }

    #[test]
    fn setext_underline_is_hidden_only_in_rendered_state() {
        let heading = BlockKind::Heading { level: 1 };
        assert!(hidden_setext_underline(&heading, 0, 1, true, false));
        // 源码 / 预览模式、活动块、单行标题（ATX）都不隐藏
        assert!(!hidden_setext_underline(&heading, 0, 1, false, false));
        assert!(!hidden_setext_underline(&heading, 0, 1, true, true));
        assert!(!hidden_setext_underline(&heading, 0, 0, true, false));
        assert!(!hidden_setext_underline(
            &BlockKind::Paragraph,
            0,
            1,
            true,
            false
        ));
    }

    #[test]
    fn rebuild_heights_drops_hidden_setext_underline_row() {
        let doc = Document::from_markdown("标题\n=====\n\n正文");
        assert_eq!(doc.line_count(), 4);
        let heading = BlockKind::Heading { level: 1 };
        let counts = vec![1; doc.line_count()];
        let (top, bottom) = block_vertical_margins(&heading);

        // 渲染态：底线行不绘制，也不占高度；下外边距并入标题文字行
        let rendered = heights_for(&doc, &counts, None, true);
        assert_eq!(rendered.heights[1], 0.0);
        assert!((rendered.heights[0] - (pitch(&heading) + top + bottom)).abs() < 1e-3);

        // 光标进入该块后按源码显示，底线行恢复正常行高
        let source = heights_for(&doc, &counts, Some(0), true);
        assert!(source.heights[1] > 0.0);
    }

    #[test]
    fn rebuild_heights_reserves_wrapped_rows_for_image_placeholder() {
        let doc = Document::from_markdown("![图](missing.png)\n\n后文");
        let image = BlockKind::Image {
            alt: "图".into(),
            url: "missing.png".into(),
            size: None,
        };
        let (top, bottom) = block_vertical_margins(&image);

        // 图片未加载 / 加载失败：占位文字折成几行就预留几行
        let counts = vec![3, 1, 1];
        let table = heights_for(&doc, &counts, None, true);
        assert!((table.heights[0] - (3.0 * pitch(&image) + top + bottom)).abs() < 1e-3);
    }
}

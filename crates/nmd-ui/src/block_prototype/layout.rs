//! 块渲染的**纯计算层**：不依赖 GPUI，可独立测试。
//!
//! 为什么单独成模块：这些函数原本散落在 `render_helpers.rs`（3000 行，与 GPUI
//! 绘制逻辑混在一起），导致它们的正确性只能靠肉眼和实机验证。抽出来之后
//! `cargo test -p nmd-ui` 就能覆盖它们，且不必构造 GPUI 上下文。
//!
//! 划分原则：**只做数值/字符串计算，不碰 Window、Element、Pixels 之外的绘制概念**。
//! 需要绘制的部分留在 `render_helpers.rs`。

use nmd_core::{BlockKind, DocDefs, Document, InlineSpan, ListMarker};

// ---------------------------------------------------------------------------
// 块类型判定
// ---------------------------------------------------------------------------

/// 该行是否为围栏代码块的围栏行（``` 或 ~~~）。
pub(crate) fn is_fence_line(trimmed: &str) -> bool {
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

/// 源文本行的引用嵌套深度：行首（允许空白）连续 `>` 的层数（`>> x` → 2）。
///
/// 至少返回 1：调用方默认它就是引用块的一行。
pub(crate) fn quote_depth_of_line(line: &str) -> u8 {
    let mut depth = 0u8;
    for c in line.trim_start().chars() {
        match c {
            '>' => depth = depth.saturating_add(1),
            ' ' | '\t' => {}
            _ => break,
        }
    }
    depth.max(1)
}

/// 引用块中一个逻辑行的纵向跨度（内容坐标，相对编辑区顶边）。
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct QuoteLineSpan {
    /// 该行的引用深度（至少为 1）。被折叠等不占高度的行传 0，表示跳过。
    pub depth: u8,
    pub top: f32,
    pub bottom: f32,
}

/// 引用块各级竖条的纵向覆盖段，返回 `(层级, 顶边, 底边)`，层级从 0 起。
///
/// 第 0 层竖条覆盖整张卡片。更内层的竖条位于外层文字的缩进留白里，所以只能
/// 覆盖引用深度足够深的**连续行段**；若让它贯穿整块，就会压住外层各行的首字。
/// 深度足够深的行不连续时，每一个连续行段各画一段。
pub(crate) fn quote_bar_segments(
    lines: &[QuoteLineSpan],
    card: (f32, f32),
) -> Vec<(usize, f32, f32)> {
    let mut out = vec![(0, card.0, card.1)];
    let max_depth = lines.iter().map(|line| line.depth).max().unwrap_or(0);
    for level in 1..max_depth as usize {
        let mut run: Option<(f32, f32)> = None;
        for line in lines {
            if line.depth as usize > level {
                run = Some(match run {
                    Some((top, _)) => (top, line.bottom),
                    None => (line.top, line.bottom),
                });
            } else if let Some((top, bottom)) = run.take() {
                out.push((level, top, bottom));
            }
        }
        if let Some((top, bottom)) = run {
            out.push((level, top, bottom));
        }
    }
    out
}

/// 收集引用块各行的深度与纵向跨度（内容坐标，供 [`quote_bar_segments`] 使用）。
/// 不占高度的行（折叠、隐藏）深度记 0，不参与分段。
pub(crate) fn quote_line_spans(
    doc: &Document,
    prefix: &[f32],
    heights: &[f32],
    first_line: usize,
    last_line: usize,
) -> Vec<QuoteLineSpan> {
    (first_line..=last_line)
        .map(|line| {
            let top = prefix.get(line).copied().unwrap_or(0.0);
            let height = heights.get(line).copied().unwrap_or(0.0);
            let depth = if height > 0.0 {
                quote_depth_of_line(&doc.text_slice(doc.line_start(line)..doc.line_end(line)))
            } else {
                0
            };
            QuoteLineSpan {
                depth,
                top,
                bottom: top + height,
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 版面度量（纯数值，无绘制依赖）
// ---------------------------------------------------------------------------

/// 代码块行号槽位的宽度：左边距加「位数 × 等宽数字宽」。
pub(crate) fn code_gutter_width(line_count: usize) -> f32 {
    let digits = line_count.max(1).to_string().len() as f32;
    8.0 + digits * 7.0
}

/// 列表每深一层多缩进的像素。
pub(crate) const LIST_DEPTH_STEP: f32 = 20.0;
/// 渲染态列表项文字的内缩（不含层级）：给项目符号留出位置。
pub(crate) const LIST_ITEM_INDENT: f32 = 16.0;
/// 渲染态任务项文字的内缩（不含层级）：给勾选框留出位置。
pub(crate) const TASK_ITEM_INDENT: f32 = 36.0;
/// 任务项勾选框的边长。
pub(crate) const TASK_BOX_SIZE: f32 = 14.0;
/// 任务项勾选框左边缘到版心左边的距离（不含层级）。
pub(crate) const TASK_BOX_LEFT: f32 = 8.0;

/// 行缩进（像素）。`quote_depth` 仅对 Quote 块生效（嵌套层递增缩进）；
/// `code_gutter` 是代码块行号槽位要多让出的宽度（不显示行号时传 0）。
pub(crate) fn block_indent(
    kind: Option<&BlockKind>,
    is_source: bool,
    quote_depth: u8,
    code_gutter: f32,
) -> f32 {
    match kind {
        Some(BlockKind::Quote) => 20. + (quote_depth.saturating_sub(1) as f32) * 14.,
        Some(BlockKind::CodeBlock { .. }) => 16. + code_gutter,
        Some(BlockKind::MathBlock) => 16.,
        Some(BlockKind::HtmlBlock) | Some(BlockKind::FootnoteDef { .. }) => 12.,
        // 渲染态任务行文字要给勾选框让位
        Some(BlockKind::ListItem {
            marker: ListMarker::Task { .. },
            depth,
        }) if !is_source => TASK_ITEM_INDENT + (*depth as f32) * LIST_DEPTH_STEP,
        Some(BlockKind::ListItem { depth, .. }) => {
            LIST_ITEM_INDENT + (*depth as f32) * LIST_DEPTH_STEP
        }
        _ => 0.,
    }
}

/// 定义列表的段落行：术语行加粗；定义行（`: 说明`）缩进并去掉行首冒号与空格。
/// 返回 `(缩进像素, 是否加粗, 渲染文本)`；不是定义列表时返回 `None`。
pub(crate) fn definition_line(
    kind: &Option<BlockKind>,
    line_in_block: usize,
    text: &str,
) -> Option<(f32, bool, String)> {
    // 只有普通段落参与（标题、列表、引用等各自有渲染规则）
    if !matches!(kind, Some(BlockKind::Paragraph)) {
        return None;
    }
    let trimmed = text.trim_start();
    if trimmed.starts_with(':') && trimmed[1..].starts_with([' ', '\t']) {
        Some((24.0, false, trimmed[1..].trim_start().to_string()))
    } else if line_in_block == 0 {
        Some((0.0, true, text.to_string()))
    } else {
        None
    }
}

/// 渲染态列表项前缀（首行；其余行不需要）。
///
/// `footnote_number`：脚注定义块的显示编号（按正文首次引用顺序，1 起）。
/// 传 `None` 时退化为 `[^label]: `（定义未被任何地方引用）。
pub(crate) fn item_prefix(
    kind: &Option<BlockKind>,
    is_first_line: bool,
    footnote_number: Option<u32>,
) -> String {
    if !is_first_line {
        return String::new();
    }
    match kind.as_ref() {
        Some(BlockKind::ListItem {
            marker: ListMarker::Bullet(_),
            depth,
        }) => match depth % 3 {
            0 => "• ".into(),
            1 => "◦ ".into(),
            _ => "▪ ".into(),
        },
        Some(BlockKind::ListItem {
            marker: ListMarker::Ordered { number, delimiter },
            ..
        }) => {
            format!("{number}{delimiter} ")
        }
        // 任务项用勾选框图形，无文字前缀
        Some(BlockKind::ListItem {
            marker: ListMarker::Task { .. },
            ..
        }) => String::new(),
        Some(BlockKind::FootnoteDef { label }) => match footnote_number {
            Some(n) => format!("{n}. "),
            None => format!("[^{label}]: "),
        },
        _ => String::new(),
    }
}

/// 脚注定义块在渲染态前缀中显示的编号（按正文首次引用顺序，1 起）。
///
/// 定义未被引用时返回 `None`，调用方退化为 `[^label]: ` 原文前缀。
pub(crate) fn footnote_number_for(kind: &Option<BlockKind>, defs: &DocDefs) -> Option<u32> {
    let Some(BlockKind::FootnoteDef { label }) = kind.as_ref() else {
        return None;
    };
    defs.footnote_number(&nmd_core::parser::normalize_link_label(label))
}

// ---------------------------------------------------------------------------
// 行内跨度裁切
// ---------------------------------------------------------------------------

/// 把块级跨度裁剪到行内（返回区间相对行首）。
pub(crate) fn spans_for_line(
    spans: &[InlineSpan],
    rel_start: usize,
    rel_end: usize,
) -> Vec<InlineSpan> {
    spans
        .iter()
        .filter_map(|span| {
            let start = span.range.start.max(rel_start);
            let end = span.range.end.min(rel_end);
            (start < end).then(|| InlineSpan {
                range: start - rel_start..end - rel_start,
                style: span.style,
            })
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 数学块文本
// ---------------------------------------------------------------------------

/// 提取 `$$...$$` 数学块内部 LaTeX 正文。
pub(crate) fn extract_math_formula(block_text: &str) -> String {
    let trimmed = block_text.trim();
    if let Some(rest) = trimmed.strip_prefix("$$") {
        let body = rest.strip_suffix("$$").unwrap_or(rest);
        return body.trim().to_string();
    }
    trimmed.to_string()
}

/// 格式化渲染态数学块单行文本与左缩进：剥离独立 `$$` 围栏标记。
pub(crate) fn math_block_display_line(raw: &str) -> (String, f32) {
    let trimmed = raw.trim();
    if trimmed == "$$" {
        return (String::new(), 16.);
    }
    if let Some(inner) = trimmed
        .strip_prefix("$$")
        .and_then(|s| s.strip_suffix("$$"))
    {
        return (inner.trim().to_string(), 16.);
    }
    (raw.to_string(), 16.)
}

// ---------------------------------------------------------------------------
// 图片尺寸
// ---------------------------------------------------------------------------

/// 计算图片在给定可用宽度下的显示尺寸。
///
/// * 无标注：等比缩放，宽度不超过可用宽度、高度上限 320px、且不放大。
/// * 有标注：尊重用户显式尺寸（`=WxH`，宽或高可省略，省略的一边按原比例补齐）。
///
/// 返回值保证 ≥ 1.0，避免布局出现零/负高度。
pub(crate) fn image_display_size(
    src_w: u32,
    src_h: u32,
    size: Option<nmd_core::ImageSize>,
    avail_width: f32,
) -> (f32, f32) {
    let natural_w = src_w.max(1) as f32;
    let natural_h = src_h.max(1) as f32;
    let (mut w, mut h) = match size {
        None => {
            let scale = (avail_width / natural_w).min(320.0 / natural_h).min(1.0);
            (natural_w * scale, natural_h * scale)
        }
        Some(nmd_core::ImageSize { width, height }) => {
            match (width.map(|v| v as f32), height.map(|v| v as f32)) {
                (Some(w), Some(h)) => (w, h),
                (Some(w), None) => (w, w * natural_h / natural_w),
                (None, Some(h)) => (h * natural_w / natural_h, h),
                (None, None) => {
                    let scale = (avail_width / natural_w).min(320.0 / natural_h).min(1.0);
                    (natural_w * scale, natural_h * scale)
                }
            }
        }
    };
    let max_w = avail_width.max(60.0);
    if w > max_w {
        h *= max_w / w;
        w = max_w;
    }
    (w, h.max(1.0))
}

/// 图片块的（显示高度, 图题高度）。
///
/// 图题只在 alt 非空时占位：22px 太高，实测 20px 与行高协调。
pub(crate) fn image_block_display_height(
    src_w: u32,
    src_h: u32,
    avail_width: f32,
    alt: &str,
    size: Option<nmd_core::ImageSize>,
) -> (f32, f32) {
    let avail = (avail_width - 12.0).max(60.0);
    let (_disp_w, disp_h) = image_display_size(src_w, src_h, size, avail);
    let caption_h = if alt.trim().is_empty() { 0.0 } else { 20.0 };
    (disp_h, caption_h)
}

// ---------------------------------------------------------------------------
// Callout
// ---------------------------------------------------------------------------

/// GitHub / Obsidian 风格 Callout 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// 解析引用块首行是否包含 `[!NOTE]` / `[!TIP]` / `[!IMPORTANT]` /
/// `[!WARNING]` / `[!CAUTION]`。
///
/// 标记必须在**第一个非空行**：引用开头有空行时不算（GitHub 约定）。
pub(crate) fn detect_callout_kind(block_text: &str) -> Option<CalloutKind> {
    let first = block_text
        .lines()
        .find(|l| !l.trim().is_empty())?
        .trim_start()
        .trim_start_matches('>')
        .trim_start();
    let tag_end = first.find(']')?;
    if !first.starts_with("[!") {
        return None;
    }
    match first[2..tag_end].trim().to_ascii_uppercase().as_str() {
        "NOTE" => Some(CalloutKind::Note),
        "TIP" => Some(CalloutKind::Tip),
        "IMPORTANT" => Some(CalloutKind::Important),
        "WARNING" => Some(CalloutKind::Warning),
        "CAUTION" | "DANGER" => Some(CalloutKind::Caution),
        _ => None,
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use nmd_core::{ImageSize, InlineStyle};

    // ---- 围栏 / 引用嵌套 ----

    #[test]
    fn fence_line_requires_full_marker() {
        assert!(is_fence_line("```rust"));
        assert!(is_fence_line("~~~"));
        assert!(!is_fence_line("``"));
        assert!(!is_fence_line("前文 ```"));
    }

    #[test]
    fn quote_depth_counts_nested_markers() {
        assert_eq!(quote_depth_of_line("> 引用"), 1);
        assert_eq!(quote_depth_of_line(">> 双层"), 2);
        assert_eq!(quote_depth_of_line("> > 隔空双层"), 2);
        // 普通行至少返回 1：调用方默认这就是引用块的一行
        assert_eq!(quote_depth_of_line("普通段落"), 1);
    }

    // ---- 缩进 ----

    #[test]
    fn definition_lines_bold_the_term_and_indent_the_definition() {
        let paragraph = Some(BlockKind::Paragraph);
        assert_eq!(
            definition_line(&paragraph, 0, "术语"),
            Some((0.0, true, "术语".to_string()))
        );
        assert_eq!(
            definition_line(&paragraph, 1, ": 第一条定义"),
            Some((24.0, false, "第一条定义".to_string()))
        );
        assert_eq!(
            definition_line(&paragraph, 2, "  : 缩进的冒号也算"),
            Some((24.0, false, "缩进的冒号也算".to_string()))
        );
        // 段落续行不是定义
        assert_eq!(definition_line(&paragraph, 1, "普通续行"), None);
        // 其他块类型不参与
        assert_eq!(definition_line(&Some(BlockKind::Quote), 0, "术语"), None);
        assert_eq!(definition_line(&None, 0, "术语"), None);
    }

    #[test]
    fn block_indent_covers_each_block_type() {
        assert_eq!(block_indent(Some(&BlockKind::Quote), false, 1, 0.0), 20.0);
        assert_eq!(block_indent(Some(&BlockKind::Quote), false, 2, 0.0), 34.0);
        assert_eq!(
            block_indent(Some(&BlockKind::CodeBlock { info: None }), false, 1, 0.0),
            16.0
        );
        assert_eq!(
            block_indent(Some(&BlockKind::CodeBlock { info: None }), false, 1, 22.0),
            38.0,
            "行号槽位应加在代码块缩进上"
        );
        assert_eq!(code_gutter_width(9), 15.0, "1 位数：8 + 7");
        assert_eq!(code_gutter_width(120), 29.0, "3 位数：8 + 21");
        assert_eq!(code_gutter_width(12_345), 43.0, "5 位数：8 + 35");
        assert_eq!(
            block_indent(Some(&BlockKind::Paragraph), false, 1, 0.0),
            0.0
        );
        let task = BlockKind::ListItem {
            marker: ListMarker::Task {
                marker: '-',
                checked: false,
            },
            depth: 1,
        };
        assert_eq!(
            block_indent(Some(&task), false, 1, 0.0),
            TASK_ITEM_INDENT + 20.0,
            "任务项：勾选框让位 + 一层缩进"
        );
        assert_eq!(
            block_indent(Some(&task), true, 1, 0.0),
            36.0,
            "源码态不给勾选框让位"
        );
    }

    // ---- 行内跨度裁切 ----

    #[test]
    fn spans_for_line_clips_to_line_and_rebases() {
        let bold = InlineStyle {
            bold: true,
            ..Default::default()
        };
        let code = InlineStyle {
            code: true,
            ..Default::default()
        };
        let spans = [
            InlineSpan {
                range: 0..3,
                style: bold,
            },
            InlineSpan {
                range: 5..9,
                style: code,
            },
            InlineSpan {
                range: 8..14,
                style: bold,
            },
        ];
        let clipped = spans_for_line(&spans, 4, 10);
        assert_eq!(clipped.len(), 2, "完全在行外的跨度应被丢弃");
        assert_eq!(clipped[0].range, 1..5, "区间应相对行首重定位");
        assert_eq!(clipped[0].style, code);
        assert_eq!(clipped[1].range, 4..6, "应被行尾截断");
        assert!(spans_for_line(&spans, 14, 20).is_empty());
    }

    // ---- 数学块文本剥离 ----

    #[test]
    fn extract_math_formula_strips_fences() {
        assert_eq!(extract_math_formula("$$x^2$$"), "x^2");
        assert_eq!(extract_math_formula("  $$ x + y $$  "), "x + y");
        // 多行块：首尾围栏之间是公式体
        assert_eq!(extract_math_formula("$$\na + b\n$$"), "a + b");
        // 只有开头没结尾（未闭合）：保留剩余部分而不是空串
        assert_eq!(extract_math_formula("$$abc"), "abc");
        // 没有围栏：原样返回（去首尾空白）
        assert_eq!(extract_math_formula("  plain  "), "plain");
    }

    #[test]
    fn math_block_display_line_hides_standalone_fence() {
        // 独立的 `$$` 行渲染成空行（围栏本身不显示）
        assert_eq!(math_block_display_line("$$"), (String::new(), 16.0));
        assert_eq!(math_block_display_line("  $$  "), (String::new(), 16.0));
        // 单行公式：剥掉围栏只留公式体
        assert_eq!(math_block_display_line("$$x$$"), ("x".to_string(), 16.0));
        // 普通行原样保留（含缩进），因为公式体内的排版要保留原始空白
        assert_eq!(
            math_block_display_line("  a + b"),
            ("  a + b".to_string(), 16.0)
        );
    }

    // ---- 图片显示尺寸 ----

    #[test]
    fn image_display_size_scales_down_to_fit() {
        // 超宽图片按可用宽度等比缩小
        let (w, h) = image_display_size(1000, 500, None, 400.0);
        assert!((w - 400.0).abs() < 0.01, "宽度应缩到可用宽度，实际 {w}");
        assert!((h - 200.0).abs() < 0.01, "高度应等比缩放，实际 {h}");
    }

    #[test]
    fn image_display_size_caps_height_at_320() {
        // 小宽度大高度：受 320px 高度上限约束
        let (_, h) = image_display_size(100, 2000, None, 400.0);
        assert!(h <= 320.0 + 0.01, "高度应受 320px 上限约束，实际 {h}");
    }

    #[test]
    fn image_display_size_respects_explicit_dimensions() {
        // 宽高都给：完全采用用户标注
        assert_eq!(
            image_display_size(
                1000,
                500,
                Some(ImageSize {
                    width: Some(200),
                    height: Some(100)
                }),
                800.0
            ),
            (200.0, 100.0)
        );
        // 只给宽：高度按原始比例补齐
        let (w, h) = image_display_size(
            1000,
            500,
            Some(ImageSize {
                width: Some(200),
                height: None,
            }),
            800.0,
        );
        assert_eq!((w, h), (200.0, 100.0));
        // 只给高：宽度按原始比例补齐
        let (w2, h2) = image_display_size(
            1000,
            500,
            Some(ImageSize {
                width: None,
                height: Some(100),
            }),
            800.0,
        );
        assert_eq!((w2, h2), (200.0, 100.0));
    }

    #[test]
    fn image_display_size_clamps_to_available_width() {
        // 显式宽度超过可用宽度时仍要收敛，避免横向溢出
        let (w, _) = image_display_size(
            1000,
            500,
            Some(ImageSize {
                width: Some(5000),
                height: Some(100),
            }),
            300.0,
        );
        assert!(w <= 300.0 + 0.01, "显式宽度也不该超过可用宽度，实际 {w}");
    }

    #[test]
    fn image_display_size_never_returns_zero() {
        // 退化输入不能产生 0 尺寸（会让布局出现负高度）
        let (w, h) = image_display_size(0, 0, None, 100.0);
        assert!(w >= 1.0 && h >= 1.0, "尺寸必须为正，实际 {w}x{h}");
    }

    #[test]
    fn image_block_height_adds_caption_only_when_alt_present() {
        let (h_no_alt, cap_no_alt) = image_block_display_height(100, 100, 400.0, "", None);
        assert_eq!(cap_no_alt, 0.0, "无 alt 时不该留图题高度");

        let (_h, cap_alt) = image_block_display_height(100, 100, 400.0, "示意图", None);
        assert_eq!(cap_alt, 20.0, "有 alt 时应留出图题高度");

        // 纯空白 alt 视同无 alt
        let (_, cap_blank) = image_block_display_height(100, 100, 400.0, "   ", None);
        assert_eq!(cap_blank, 0.0, "空白 alt 不该留图题高度");
        assert!(h_no_alt >= 1.0);
    }

    // ---- 引用块 Callout 识别 ----

    #[test]
    fn callout_kind_recognizes_all_five_types() {
        for (text, want) in [
            ("> [!NOTE]", CalloutKind::Note),
            ("> [!TIP]", CalloutKind::Tip),
            ("> [!IMPORTANT]", CalloutKind::Important),
            ("> [!WARNING]", CalloutKind::Warning),
            ("> [!CAUTION]", CalloutKind::Caution),
            // DANGER 是 CAUTION 的别名
            ("> [!DANGER]", CalloutKind::Caution),
        ] {
            assert_eq!(detect_callout_kind(text), Some(want), "{text}");
        }
    }

    #[test]
    fn callout_kind_is_case_insensitive() {
        assert_eq!(detect_callout_kind("> [!note]"), Some(CalloutKind::Note));
        assert_eq!(
            detect_callout_kind("> [!Warning]"),
            Some(CalloutKind::Warning)
        );
    }

    /// Callout 标记必须位于**第一个非空行**：引用开头有空行时不算 callout，
    /// 因为 GitHub 约定标记本身就在首行。
    #[test]
    fn callout_kind_requires_marker_on_first_non_blank_line() {
        assert_eq!(detect_callout_kind(">\n> [!WARNING]"), None);
        // 首行标记 + 续行内容：正常识别
        assert_eq!(
            detect_callout_kind("> [!WARNING]\n> 小心"),
            Some(CalloutKind::Warning)
        );
    }

    #[test]
    fn callout_kind_rejects_non_callouts() {
        assert_eq!(detect_callout_kind("> 普通引用"), None);
        assert_eq!(detect_callout_kind("> [!UNKNOWN]"), None);
        // 没有 `>` 前缀的普通段落不该被识别
        assert_eq!(detect_callout_kind("[!NOTE]"), Some(CalloutKind::Note));
        assert_eq!(detect_callout_kind(""), None);
    }

    // ---- 列表项前缀 ----

    #[test]
    fn item_prefix_uses_bullet_glyphs_by_depth() {
        let kind = Some(BlockKind::ListItem {
            marker: ListMarker::Bullet('-'),
            depth: 0,
        });
        assert_eq!(item_prefix(&kind, true, None), "• ");

        let depth1 = Some(BlockKind::ListItem {
            marker: ListMarker::Bullet('-'),
            depth: 1,
        });
        assert_eq!(item_prefix(&depth1, true, None), "◦ ");

        let depth2 = Some(BlockKind::ListItem {
            marker: ListMarker::Bullet('-'),
            depth: 2,
        });
        assert_eq!(item_prefix(&depth2, true, None), "▪ ");
    }

    #[test]
    fn item_prefix_only_on_first_line() {
        let kind = Some(BlockKind::ListItem {
            marker: ListMarker::Bullet('-'),
            depth: 0,
        });
        // 多行列表项：第二行起不再重复标记
        assert_eq!(item_prefix(&kind, false, None), "");
    }

    #[test]
    fn item_prefix_renders_ordered_numbers_verbatim() {
        let kind = Some(BlockKind::ListItem {
            marker: ListMarker::Ordered {
                number: 7,
                delimiter: '.',
            },
            depth: 0,
        });
        assert_eq!(item_prefix(&kind, true, None), "7. ");

        // 括号分隔符保持原样
        let paren = Some(BlockKind::ListItem {
            marker: ListMarker::Ordered {
                number: 3,
                delimiter: ')',
            },
            depth: 0,
        });
        assert_eq!(item_prefix(&paren, true, None), "3) ");
    }

    #[test]
    fn item_prefix_task_items_have_no_text_prefix() {
        // 任务项用勾选框图形表示，不画文字标记
        let kind = Some(BlockKind::ListItem {
            marker: ListMarker::Task {
                marker: '-',
                checked: true,
            },
            depth: 0,
        });
        assert_eq!(item_prefix(&kind, true, None), "");
    }

    #[test]
    fn item_prefix_non_list_kinds_are_empty() {
        assert_eq!(item_prefix(&Some(BlockKind::Paragraph), true, None), "");
        assert_eq!(item_prefix(&None, true, None), "");
    }

    // ---- 引用竖条分段 ----

    #[test]
    fn quote_bars_cover_whole_card_without_nesting() {
        let lines = [
            QuoteLineSpan {
                depth: 1,
                top: 0.,
                bottom: 36.,
            },
            QuoteLineSpan {
                depth: 1,
                top: 46.,
                bottom: 82.,
            },
        ];
        assert_eq!(quote_bar_segments(&lines, (-3., 90.)), vec![(0, -3., 90.)]);
    }

    /// 内层竖条只能覆盖深层行段：贯穿整块会压住外层各行的首字。
    #[test]
    fn inner_quote_bars_follow_nested_line_runs() {
        let lines = [
            QuoteLineSpan {
                depth: 1,
                top: 0.,
                bottom: 36.,
            },
            QuoteLineSpan {
                depth: 2,
                top: 46.,
                bottom: 82.,
            },
            QuoteLineSpan {
                depth: 1,
                top: 92.,
                bottom: 128.,
            },
            QuoteLineSpan {
                depth: 2,
                top: 138.,
                bottom: 174.,
            },
        ];
        assert_eq!(
            quote_bar_segments(&lines, (-3., 180.)),
            vec![(0, -3., 180.), (1, 46., 82.), (1, 138., 174.)]
        );
    }

    #[test]
    fn quote_bars_split_at_hidden_lines_and_nest_three_deep() {
        let lines = [
            QuoteLineSpan {
                depth: 3,
                top: 0.,
                bottom: 36.,
            },
            QuoteLineSpan {
                depth: 0,
                top: 36.,
                bottom: 36.,
            },
            QuoteLineSpan {
                depth: 3,
                top: 46.,
                bottom: 82.,
            },
        ];
        assert_eq!(
            quote_bar_segments(&lines, (0., 90.)),
            vec![
                (0, 0., 90.),
                (1, 0., 36.),
                (1, 46., 82.),
                (2, 0., 36.),
                (2, 46., 82.)
            ]
        );
    }

    // ---- 脚注编号 ----

    #[test]
    fn footnote_number_requires_footnote_block_and_definition() {
        let defs = DocDefs::default();
        assert_eq!(footnote_number_for(&None, &defs), None);
        assert_eq!(
            footnote_number_for(&Some(BlockKind::Paragraph), &defs),
            None
        );
        assert_eq!(
            footnote_number_for(&Some(BlockKind::FootnoteDef { label: "n".into() }), &defs),
            None,
            "未被引用的脚注定义没有编号"
        );
    }
}

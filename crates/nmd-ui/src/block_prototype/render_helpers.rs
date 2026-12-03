//! 表格、数学公式、行内/代码块塑形与样式合并辅助渲染函数。

use super::*;

/// 将像素字号量化为 0.1px 整数（用于 `MathCacheKey` 与 `TableLayoutKey` 稳定性）。
pub(super) fn math_font_tenths(font_size: Pixels) -> u32 {
    (f32::from(font_size) * 10.0).round().max(10.0) as u32
}

/// 构造数学公式缓存键 `(latex, fg_rgb, font_size_tenths, is_inline)`。
pub(super) fn math_cache_key(
    formula: &str,
    fg_rgb: u32,
    font_size: Pixels,
    is_inline: bool,
) -> MathCacheKey {
    (
        formula.to_string(),
        fg_rgb,
        math_font_tenths(font_size),
        is_inline,
    )
}

/// 写回代码块语法高亮缓存，并在超出 512 条时清仓回收内存。
pub(super) fn store_code_cache_updates(
    view: &BlockPrototype,
    code_updates: Vec<(CodeRunsKey, Vec<Vec<TextRun>>)>,
) {
    if code_updates.is_empty() {
        return;
    }
    let mut code_runs_cache = view.code_runs_cache.borrow_mut();
    if code_runs_cache.len() > 512 {
        code_runs_cache.clear();
    }
    code_runs_cache.extend(code_updates);
}

/// 从 `view.table_layout_cache` 查询或计算并缓存表格双阶段协商列宽（上限 256 项）。
pub(super) fn cached_table_layout(
    cache: &std::cell::RefCell<HashMap<TableLayoutKey, crate::table_layout::TableLayout>>,
    doc: &Document,
    block_idx: usize,
    alignments: &[nmd_core::TableAlignment],
    avail_width: Pixels,
    font_size: Pixels,
) -> crate::table_layout::TableLayout {
    let b = doc.block(block_idx);
    let rev = doc.block_revision(block_idx);
    let key: TableLayoutKey = (
        rev,
        b.start,
        b.end,
        math_font_tenths(avail_width),
        math_font_tenths(font_size),
    );
    if let Some(cached) = cache.borrow().get(&key) {
        return cached.clone();
    }
    let table_text = doc.text_slice(b.start..b.end);
    let layout =
        crate::table_layout::compute_table_layout(&table_text, alignments, avail_width, font_size);
    let mut map = cache.borrow_mut();
    if map.len() >= 256 {
        map.clear();
    }
    map.insert(key, layout.clone());
    layout
}

/// 后台异步解码未缓存图片并执行容量上限裁剪（最多保留 128 项）。
pub(super) fn spawn_image_requests(
    view_entity: &Entity<BlockPrototype>,
    image_requests: Vec<String>,
    cx: &mut App,
) {
    if image_requests.is_empty() {
        return;
    }
    let view = view_entity.read(cx);
    for key in image_requests {
        if view.image_loading.borrow_mut().insert(key.clone()) {
            let bg = cx.background_executor().clone();
            let view_handle = view_entity.downgrade();
            cx.spawn(async move |cx| {
                let decoded = {
                    let decode_key = key.clone();
                    bg.spawn(async move { decode_image_bytes(&decode_key) })
                        .await
                };
                let _ = view_handle.update(cx, |view, cx| {
                    view.image_loading.borrow_mut().remove(&key);
                    if view.image_cache.len() >= 128 {
                        view.image_cache.retain(|_, v| v.is_some());
                        if view.image_cache.len() >= 128 {
                            view.image_cache.clear();
                        }
                    }
                    view.image_cache.insert(key, decoded);
                    view.image_version += 1;
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

pub(super) fn theme_of_window(window: &Window, settings: &UiSettings) -> Theme {
    theme_for_settings(settings, window.appearance())
}

pub(super) fn is_fence_line(trimmed: &str) -> bool {
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
}

/// 为被折叠或跨行渲染占位的零高逻辑行构造空条目，保证 `entries` 与逻辑行号保持 1:1 下标对应。
pub(super) fn hidden_line_entry(
    origin: Point<Pixels>,
    width: Pixels,
    font_size: Pixels,
    line_height: f32,
) -> LineEntry {
    LineEntry {
        wrapped: None,
        origin,
        width,
        font_size,
        row_h: f32::from(font_size) * line_height.max(1.0) + LINE_GAP,
        height: px(0.),
        kind: None,
        rendered_row: None,
    }
}

/// 解析编辑器光标颜色：处于公式块或行内 `$...$` 公式内时改用高对比前景色，避免与蓝色公式源码同色淹没。
pub(super) fn caret_color_for_offset(
    theme: &Theme,
    in_math_block: bool,
    spans: &[InlineSpan],
    rel_offset: usize,
) -> gpui::Rgba {
    let in_inline_math = in_math_block
        || spans
            .iter()
            .any(|s| s.style.math && rel_offset >= s.range.start && rel_offset <= s.range.end);
    if in_inline_math {
        rgb(theme.fg)
    } else {
        rgb(theme.blue)
    }
}

/// 代码块顶部标题栏与复制按钮布局描述符（编辑器与预览栏共用）。
pub(super) struct CodeCopyBadge {
    pub(super) card_bounds: Bounds<Pixels>,
    pub(super) hdr_h: Pixels,
    pub(super) lang: String,
    pub(super) block_index: usize,
    pub(super) hide_fences: bool,
}

fn blend_rgb_hsla(a_hex: u32, b_hex: u32, t: f32) -> gpui::Hsla {
    let t = t.clamp(0.0, 1.0);
    let mix = |shift: u32| -> f32 {
        let ca = ((a_hex >> shift) & 0xff) as f32 / 255.0;
        let cb = ((b_hex >> shift) & 0xff) as f32 / 255.0;
        ca + (cb - ca) * t
    };
    gpui::Rgba {
        r: mix(16),
        g: mix(8),
        b: mix(0),
        a: 1.0,
    }
    .into()
}

/// 计算代码块复制成功动画进度 `(progress 0..=1, pop_dy px)`，超时返回 None。
pub(super) fn copy_feedback_anim(
    copied: Option<(usize, std::time::Instant)>,
    block_index: usize,
    now: std::time::Instant,
) -> Option<(f32, f32)> {
    let (idx, t0) = copied?;
    if idx != block_index {
        return None;
    }
    let elapsed = now.saturating_duration_since(t0).as_secs_f32();
    if elapsed >= 1.80 {
        return None;
    }
    if elapsed < 0.22 {
        let u = (elapsed / 0.22).clamp(0.0, 1.0);
        let ease = 1.0 - (1.0 - u).powi(3);
        let pop = -1.8 * (u * std::f32::consts::PI).sin();
        Some((ease, pop))
    } else if elapsed < 1.50 {
        Some((1.0, 0.0))
    } else {
        let u = ((elapsed - 1.50) / 0.30).clamp(0.0, 1.0);
        let smooth = u * u * (3.0 - 2.0 * u);
        Some((1.0 - smooth, 0.0))
    }
}

/// 在代码块标题栏绘制语言标签与带动画/悬浮态的「复制 / ✓ 已复制」胶囊按钮，返回可点击碰撞框。
pub(super) fn paint_code_copy_badge(
    badge: &CodeCopyBadge,
    copied: Option<(usize, std::time::Instant)>,
    hovered_block: Option<usize>,
    theme: &Theme,
    fonts: (&str, &str),
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    paint_code_copy_badge_with_lang(badge, copied, hovered_block, theme, fonts, window, cx).0
}

pub(super) fn paint_code_copy_badge_with_lang(
    badge: &CodeCopyBadge,
    copied: Option<(usize, std::time::Instant)>,
    hovered_block: Option<usize>,
    theme: &Theme,
    fonts: (&str, &str),
    window: &mut Window,
    cx: &mut App,
) -> (Bounds<Pixels>, Option<Bounds<Pixels>>) {
    let (body_font, mono_font) = fonts;
    let lang_bounds = if badge.hide_fences {
        Some(paint_code_header_label(
            badge.card_bounds,
            badge.hdr_h,
            &badge.lang,
            theme,
            mono_font,
            window,
            cx,
        ))
    } else {
        None
    };

    let anim = copy_feedback_anim(copied, badge.block_index, std::time::Instant::now());
    let anim_t = anim.map_or(0.0, |a| a.0);
    let pop_dy = anim.map_or(0.0, |a| a.1);
    let is_hovered = hovered_block == Some(badge.block_index);
    let show_lang_in_pill = !badge.hide_fences && !badge.lang.is_empty();

    let lang_w = if show_lang_in_pill {
        (badge.lang.chars().count() as f32 * 7.5 + 14.0).min(96.0)
    } else {
        0.0
    };
    let base_copy_w = 48.0f32;
    let copy_w = base_copy_w + 28.0 * anim_t;
    let total_w = px(lang_w + copy_w + if show_lang_in_pill { 6.0 } else { 0.0 });
    let pill_h = px(22.0);
    let badge_x =
        (badge.card_bounds.right() - total_w - px(10.0)).max(badge.card_bounds.left() + px(10.0));
    let badge_y =
        badge.card_bounds.top() + ((badge.hdr_h - pill_h) / 2.0).max(px(3.0)) + px(pop_dy);
    let badge_bounds = Bounds::new(point(badge_x, badge_y), size(total_w, pill_h));
    let copy_bounds = Bounds::new(
        point(badge_bounds.right() - px(copy_w), badge_bounds.top()),
        size(px(copy_w), pill_h),
    );

    let bg_color: gpui::Hsla = if anim_t > 0.0 {
        blend_rgb_hsla(theme.bg, theme.green, 0.18 * anim_t)
    } else if is_hovered {
        rgb(theme.body_bg).into()
    } else {
        rgb(theme.bg).into()
    };
    let border_color: gpui::Hsla = if anim_t > 0.0 {
        blend_rgb_hsla(theme.overlay, theme.green, anim_t)
    } else if is_hovered {
        rgb(theme.blue).into()
    } else {
        rgb(theme.overlay).into()
    };
    let text_color: gpui::Hsla = if anim_t > 0.0 {
        blend_rgb_hsla(theme.fg, theme.green, anim_t.max(0.4))
    } else if is_hovered {
        rgb(theme.fg).into()
    } else {
        rgb(theme.muted).into()
    };

    let mut pill = fill(badge_bounds, bg_color);
    pill.corner_radii = (6.0).into();
    pill.border_widths = gpui::Edges::all(px(1.0));
    pill.border_color = border_color;
    window.paint_quad(pill);

    let action_text = if anim_t >= 0.25 {
        "✓ 已复制"
    } else {
        "复制"
    };
    let label = if show_lang_in_pill {
        format!("{} · {action_text}", badge.lang)
    } else {
        action_text.to_string()
    };
    let mut font = gpui::font(body_font.to_string());
    if anim_t >= 0.25 {
        font.weight = gpui::FontWeight(600.);
    }
    let run = [TextRun {
        len: label.len(),
        font,
        color: text_color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let shaped = window
        .text_system()
        .shape_line(SharedString::from(label), px(11.), &run, None);
    let text_x = badge_bounds.left() + ((total_w - shaped.width) / 2.0).max(px(6.0));
    let _ = shaped.paint(
        point(text_x, badge_bounds.top() + px(3.5)),
        px(16.),
        window,
        cx,
    );

    let copy_hit = if show_lang_in_pill {
        badge_bounds
    } else {
        copy_bounds
    };
    (copy_hit, lang_bounds)
}

/// 在代码块标题栏左侧绘制语义化语言名称（隐藏围栏符号时的渲染态与预览栏共用）。
pub(super) fn paint_code_header_label(
    card_bounds: Bounds<Pixels>,
    hdr_h: Pixels,
    lang: &str,
    theme: &Theme,
    mono_font: &str,
    window: &mut Window,
    cx: &mut App,
) -> Bounds<Pixels> {
    let label = if lang.is_empty() {
        "代码块 ▾".to_string()
    } else {
        format!("{lang} ▾")
    };
    let mut font = gpui::font(mono_font.to_string());
    font.weight = gpui::FontWeight(600.);
    let run = [TextRun {
        len: label.len(),
        font,
        color: rgb(if lang.is_empty() {
            theme.muted
        } else {
            theme.blue
        })
        .into(),
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    let shaped = window
        .text_system()
        .shape_line(SharedString::from(label), px(12.), &run, None);
    let y = card_bounds.top() + ((hdr_h - px(16.)) / 2.0).max(px(4.));
    let left = card_bounds.left() + px(14.);
    let _ = shaped.paint(point(left, y), px(16.), window, cx);
    Bounds::new(
        point(left - px(4.), card_bounds.top() + px(2.)),
        size(shaped.width + px(10.), hdr_h.max(px(20.))),
    )
}

/// 生成单个代码块各行的高亮 `TextRun`（首尾围栏行做语义弱化/语言色突出，避免干扰 `syntect` 高亮状态）。
pub(super) fn highlight_code_block(
    block_text: &str,
    lang: Option<&str>,
    dark: bool,
    theme: &Theme,
    mono_font: &str,
) -> Vec<Vec<TextRun>> {
    let mut hl = syntect::easy::HighlightLines::new(
        code_syntax(lang),
        &theme_set().themes[syntect_theme_name(dark)],
    );
    let lines: Vec<&str> = block_text.split('\n').collect();
    let total = lines.len();
    let mono = gpui::font(mono_font.to_string());
    lines
        .into_iter()
        .enumerate()
        .map(|(idx, l)| {
            let trimmed = l.trim();
            if idx == 0 && is_fence_line(trimmed) {
                let fence_len = l
                    .find(|c: char| c != '`' && c != '~' && !c.is_whitespace())
                    .unwrap_or(l.len());
                let mut runs = Vec::new();
                if fence_len > 0 {
                    runs.push(TextRun {
                        len: fence_len,
                        font: mono.clone(),
                        color: rgb(theme.muted).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                if fence_len < l.len() {
                    let mut lang_font = mono.clone();
                    lang_font.weight = gpui::FontWeight(600.);
                    runs.push(TextRun {
                        len: l.len() - fence_len,
                        font: lang_font,
                        color: rgb(theme.blue).into(),
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    });
                }
                return runs;
            }
            if idx > 0 && idx + 1 == total && is_fence_line(trimmed) {
                if l.is_empty() {
                    return Vec::new();
                }
                return vec![TextRun {
                    len: l.len(),
                    font: mono.clone(),
                    color: rgb(theme.muted).into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
            }
            code_line_runs(&mut hl, l, theme, mono_font)
        })
        .collect()
}

/// 根据块首末行前缀和与行高统一计算代码块卡片几何并生成背景/标题栏/边框 quads（编辑器与预览栏共用）。
pub(super) fn build_code_block_card(
    editor_bounds: Bounds<Pixels>,
    prefix: &[f32],
    heights: &[f32],
    block_lines: (usize, usize),
    theme: &Theme,
    is_active: bool,
    underlays: &mut Vec<PaintQuad>,
) -> (Bounds<Pixels>, Pixels) {
    let (first_line, last_line) = block_lines;
    let card_top = editor_bounds.origin.y + px(prefix[first_line] + 4.0);
    let card_bottom = editor_bounds.origin.y + px(prefix[last_line] + heights[last_line] - 8.0);
    let box_h = (card_bottom - card_top).max(px(28.));
    let card_bounds = Bounds::new(
        point(editor_bounds.origin.x, card_top),
        size(editor_bounds.size.width, box_h),
    );
    let hdr_h = px((heights[first_line] - 7.0).clamp(26., 46.));
    build_code_block_quads(card_bounds, hdr_h, theme, is_active, underlays);
    (card_bounds, hdr_h)
}

/// 统一绘制 `$$...$$` 数学公式块背景卡片与焦点边框（编辑器与预览栏共用）。
#[allow(clippy::too_many_arguments)]
pub(super) fn build_math_block_card(
    editor_bounds: Bounds<Pixels>,
    prefix: &[f32],
    heights: &[f32],
    block_lines: (usize, usize),
    theme: &Theme,
    is_active: bool,
    underlays: &mut Vec<PaintQuad>,
    overlays: &mut Vec<PaintQuad>,
) {
    let (first_line, last_line) = block_lines;
    let top = editor_bounds.origin.y + px(prefix[first_line] + 3.0);
    let bottom = editor_bounds.origin.y + px(prefix[last_line] + heights[last_line] - 4.0);
    let h = (bottom - top).max(px(26.));
    let card_bounds = Bounds::new(
        point(editor_bounds.origin.x, top),
        size(editor_bounds.size.width, h),
    );
    let mut body = fill(card_bounds, rgb(theme.code_bg));
    body.corner_radii = (8.0).into();
    body.border_widths = gpui::Edges::all(px(1.2));
    body.border_color = if is_active {
        rgba(theme.accent_bar).into()
    } else {
        rgb(theme.overlay).into()
    };
    underlays.push(body);
    overlays.push(fill(
        Bounds::new(
            point(editor_bounds.origin.x + px(4.), top + px(5.)),
            size(px(3.), (h - px(10.)).max(px(14.))),
        ),
        rgb(theme.blue),
    ));
}

/// 统一待绘制图像及可选居左说明图题（普通图片圆角带框 + Alt 图题；数学公式裸图像无图题）。
pub(super) struct PaintedImage {
    pub(super) image: Arc<gpui::RenderImage>,
    pub(super) bounds: Bounds<Pixels>,
    pub(super) rounded: bool,
    pub(super) caption: Option<(WrappedLine, Point<Pixels>, f32)>,
}

impl PaintedImage {
    pub(super) fn formula(image: Arc<gpui::RenderImage>, bounds: Bounds<Pixels>) -> Self {
        Self {
            image,
            bounds,
            rounded: false,
            caption: None,
        }
    }
}

/// GitHub / Obsidian 风格 Callout 类型。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CalloutKind {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

/// 解析引用块首行是否包含 `[!NOTE]` / `[!TIP]` / `[!IMPORTANT]` / `[!WARNING]` / `[!CAUTION]`。
pub(super) fn detect_callout_kind(block_text: &str) -> Option<CalloutKind> {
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

fn hsla_alpha(hex: u32, alpha: f32) -> gpui::Hsla {
    gpui::Rgba {
        r: ((hex >> 16) & 0xff) as f32 / 255.0,
        g: ((hex >> 8) & 0xff) as f32 / 255.0,
        b: (hex & 0xff) as f32 / 255.0,
        a: alpha,
    }
    .into()
}

/// 绘制引用块或 Callout 卡片（背景填充 + 圆角微边框 + 左侧强调色条，编辑器与预览栏共用）。
pub(super) fn build_quote_card(
    bounds: Bounds<Pixels>,
    y_span: (Pixels, Pixels),
    block_text: &str,
    theme: &Theme,
    dark: bool,
    underlays: &mut Vec<PaintQuad>,
    overlays: &mut Vec<PaintQuad>,
) {
    let (top, bottom) = y_span;
    let h = (bottom - top).max(px(20.));
    let callout = detect_callout_kind(block_text);
    let accent_hex = match callout {
        Some(CalloutKind::Note) => theme.blue,
        Some(CalloutKind::Tip) => theme.green,
        Some(CalloutKind::Important) => {
            if dark {
                0xbb9af7
            } else {
                0x8b5cf6
            }
        }
        Some(CalloutKind::Warning) => {
            if dark {
                0xe0af68
            } else {
                0xd97706
            }
        }
        Some(CalloutKind::Caution) => theme.red,
        None => 0,
    };

    let bg_color: gpui::Hsla = if callout.is_some() {
        hsla_alpha(accent_hex, if dark { 0.10 } else { 0.07 })
    } else {
        hsla_alpha(theme.overlay, if dark { 0.22 } else { 0.16 })
    };
    // 嵌套引用：按最深层级逐级右移绘制竖条（同色不同位形成嵌套层次）
    let max_depth = if callout.is_none() {
        quote_block_depth(block_text).max(1)
    } else {
        1
    };
    let card_bounds = Bounds::new(
        point(bounds.origin.x + px(4.), top),
        size((bounds.size.width - px(4.)).max(px(20.)), h),
    );
    let mut card = fill(card_bounds, bg_color);
    card.corner_radii = (6.0).into();
    if callout.is_some() {
        card.border_widths = gpui::Edges::all(px(1.0));
        card.border_color = hsla_alpha(accent_hex, if dark { 0.28 } else { 0.24 });
    }
    underlays.push(card);

    let bar_w = if callout.is_some() { px(4.0) } else { px(3.5) };
    let bar_color: gpui::Hsla = if callout.is_some() {
        rgb(accent_hex).into()
    } else {
        rgba(theme.quote_bar).into()
    };
    // 外层竖条先画，内层逐级右移 14px 形成嵌套层次
    for level in 0..max_depth {
        let mut bar = fill(
            Bounds::new(
                point(bounds.origin.x + px(6.) + px(level as f32 * 14.0), top),
                size(bar_w, h),
            ),
            bar_color,
        );
        bar.corner_radii = (2.0).into();
        overlays.push(bar);
    }
}

/// 构建优雅分隔线（圆角细线 + 居中点缀微标，编辑器与预览栏共用）。
pub(super) fn build_thematic_break_quads(
    bounds: Bounds<Pixels>,
    mid_y: Pixels,
    theme: &Theme,
    overlays: &mut Vec<PaintQuad>,
) {
    let mut rule = fill(
        Bounds::new(
            point(bounds.origin.x + px(8.), mid_y),
            size((bounds.size.width - px(16.)).max(px(12.)), px(1.5)),
        ),
        rgb(theme.overlay),
    );
    rule.corner_radii = (1.0).into();
    overlays.push(rule);

    let center_x = bounds.origin.x + bounds.size.width / 2.0;
    let mut dot = fill(
        Bounds::new(
            point(center_x - px(10.), mid_y - px(1.5)),
            size(px(20.), px(4.5)),
        ),
        rgb(theme.muted),
    );
    dot.corner_radii = (2.25).into();
    overlays.push(dot);
}

/// 计算图片显示总高（含 Alt 图题预留高度），供 `rebuild_heights` 与 `prepaint_image_block` 严格一致。
/// 按自然尺寸 + 可选尺寸标注计算显示尺寸：显式宽/高缺省侧按原图比例补齐，
/// 显式值超出可用宽度时整体等比收缩（无标注时保持自适应缩放）。
pub(super) fn image_display_size(
    src_w: u32,
    src_h: u32,
    size: Option<ImageSize>,
    avail_width: f32,
) -> (f32, f32) {
    let natural_w = src_w.max(1) as f32;
    let natural_h = src_h.max(1) as f32;
    let (mut w, mut h) = match size {
        None => {
            let scale = (avail_width / natural_w).min(320.0 / natural_h).min(1.0);
            (natural_w * scale, natural_h * scale)
        }
        Some(ImageSize { width, height }) => {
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

pub(super) fn image_block_display_height(
    src_w: u32,
    src_h: u32,
    avail_width: f32,
    alt: &str,
    size: Option<ImageSize>,
) -> (f32, f32) {
    let avail = (avail_width - 12.0).max(60.0);
    // image_display_size：无标注时自带 320px 高度上限；有标注时尊重用户显式尺寸
    let (_disp_w, disp_h) = image_display_size(src_w, src_h, size, avail);
    let caption_h = if alt.trim().is_empty() { 0.0 } else { 20.0 };
    (disp_h, caption_h)
}

/// 渲染图片块（解码图 + 圆角微边框 + Alt 图题，或柔和卡片占位符；返回 `Option<WrappedLine>` 占位文与需要请求加载的键）。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepaint_image_block(
    alt: &str,
    url: &str,
    img_size: Option<ImageSize>,
    doc_dir: Option<&Path>,
    bounds: Bounds<Pixels>,
    y: Pixels,
    font_size: Pixels,
    theme: &Theme,
    base_font: &gpui::Font,
    image_cache: &ImageCache,
    window: &mut Window,
    underlays: &mut Vec<PaintQuad>,
    images: &mut Vec<PaintedImage>,
    image_requests: &mut Vec<String>,
) -> Option<WrappedLine> {
    let img_key = resolve_image_url(url, doc_dir);
    match image_cache.get(&img_key) {
        Some(Some((render_image, src_w, src_h))) => {
            let avail_inner = (f32::from(bounds.size.width) - 12.0).max(60.0);
            let (w, h) = image_display_size(*src_w, *src_h, img_size, avail_inner);
            let disp_w = px(w);
            let disp_h = px(h);
            let origin = point(bounds.origin.x + px(6.), y);
            let img_bounds = Bounds::new(origin, size(disp_w, disp_h));

            let mut frame = fill(img_bounds, rgba(0x00000000));
            frame.corner_radii = (6.0).into();
            frame.border_widths = gpui::Edges::all(px(1.0));
            frame.border_color = rgb(theme.overlay).into();
            underlays.push(frame);

            let caption = (!alt.trim().is_empty())
                .then(|| alt.trim().to_string())
                .and_then(|text| {
                    let mut cap_font = base_font.clone();
                    cap_font.style = gpui::FontStyle::Italic;
                    let wrapped = shape_plain_styled_line(
                        window,
                        text,
                        px(12.),
                        cap_font,
                        rgb(theme.muted).into(),
                        Some(disp_w.max(px(80.))),
                    )?;
                    let x = origin.x + ((disp_w - wrapped.width()) / 2.0).max(px(0.));
                    Some((wrapped, point(x, y + disp_h + px(4.)), 16.0))
                });

            images.push(PaintedImage {
                image: render_image.clone(),
                bounds: img_bounds,
                rounded: true,
                caption,
            });
            None
        }
        Some(None) => {
            let placeholder = format!("🖼 无法加载图片：{alt}（{url}）");
            shape_plain_styled_line(
                window,
                placeholder,
                font_size,
                base_font.clone(),
                rgb(theme.muted).into(),
                Some(bounds.size.width.max(px(40.))),
            )
        }
        None => {
            let placeholder = format!("🖼 加载中：{alt}（{url}）");
            image_requests.push(img_key);
            shape_plain_styled_line(
                window,
                placeholder,
                font_size,
                base_font.clone(),
                rgb(theme.muted).into(),
                Some(bounds.size.width.max(px(40.))),
            )
        }
    }
}

/// 绘制图片/公式与可选图题（编辑器与预览栏共用）。
pub(super) fn paint_images(images: &[PaintedImage], window: &mut Window, cx: &mut App) {
    for item in images {
        let radii = if item.rounded {
            Corners::all(px(6.))
        } else {
            Corners::default()
        };
        let _ = window.paint_image(item.bounds, radii, item.image.clone(), 0, false);
        if let Some((wrapped, origin, row_h)) = &item.caption {
            let _ = wrapped.paint(*origin, px(*row_h), TextAlign::Left, None, window, cx);
        }
    }
}

/// 在已勾选任务列表复选框内绘制白色 `✓` 勾号（编辑器与预览栏共用）。
pub(super) fn paint_task_checkmarks(
    checked_boxes: &[Bounds<Pixels>],
    body_font: &str,
    window: &mut Window,
    cx: &mut App,
) {
    for box_bounds in checked_boxes {
        let font = gpui::font(body_font.to_string());
        let check = window.text_system().shape_line(
            SharedString::from("✓"),
            px(11.),
            &[TextRun {
                len: "✓".len(),
                font,
                color: rgb(0xffffff).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let _ = check.paint(
            point(box_bounds.left() + px(2.5), box_bounds.top() + px(0.5)),
            px(14.),
            window,
            cx,
        );
    }
}

/// 绘制单行排版文本；代码块不换行时在卡片右侧边界内裁剪防溢出（编辑器与预览栏共用）。
pub(super) fn paint_clipped_entry_opt(
    entry: &LineEntry,
    clip_code: bool,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(wrapped) = &entry.wrapped else {
        return;
    };
    if clip_code && matches!(entry.kind, Some(BlockKind::CodeBlock { .. })) {
        let clip_bounds = Bounds::new(
            entry.origin,
            size(
                (entry.width - px(12.)).max(px(40.)),
                entry.height.max(px(entry.row_h)),
            ),
        );
        window.with_content_mask(
            Some(gpui::ContentMask {
                bounds: clip_bounds,
            }),
            |window| {
                wrapped
                    .paint(
                        entry.origin,
                        px(entry.row_h),
                        TextAlign::Left,
                        None,
                        window,
                        cx,
                    )
                    .ok();
            },
        );
    } else {
        wrapped
            .paint(
                entry.origin,
                px(entry.row_h),
                TextAlign::Left,
                None,
                window,
                cx,
            )
            .ok();
    }
}

pub(super) fn paint_clipped_entry(entry: &LineEntry, window: &mut Window, cx: &mut App) {
    paint_clipped_entry_opt(entry, true, window, cx);
}

/// 构建代码块背景卡片：主底色、顶部标题栏底纹、分割线与圆角边框（编辑器与预览栏共用）。
pub(super) fn build_code_block_quads(
    card_bounds: Bounds<Pixels>,
    header_h: Pixels,
    theme: &Theme,
    is_active: bool,
    underlays: &mut Vec<PaintQuad>,
) {
    let mut body = fill(card_bounds, rgb(theme.code_bg));
    body.corner_radii = (8.0).into();
    underlays.push(body);

    if card_bounds.size.height > px(26.) && header_h > px(16.) {
        let h = header_h.min(card_bounds.size.height);
        let mut hdr = fill(
            Bounds::new(card_bounds.origin, size(card_bounds.size.width, h)),
            rgb(theme.surface),
        );
        hdr.corner_radii = Corners {
            top_left: px(8.),
            top_right: px(8.),
            bottom_left: px(0.),
            bottom_right: px(0.),
        };
        underlays.push(hdr);
        underlays.push(fill(
            Bounds::new(
                point(card_bounds.origin.x + px(1.), card_bounds.origin.y + h),
                size((card_bounds.size.width - px(2.)).max(px(0.)), px(1.)),
            ),
            rgb(theme.overlay),
        ));
    }

    let mut frame = fill(card_bounds, rgba(0x00000000));
    frame.corner_radii = (8.0).into();
    frame.border_widths = gpui::Edges::all(px(1.2));
    frame.border_color = if is_active {
        rgba(theme.accent_bar).into()
    } else {
        rgb(theme.overlay).into()
    };
    underlays.push(frame);
}

/// 表格单行 prepaint：统一在编辑态与预览态中完成单元格行内解析、`$...$` 公式占位与文本塑形。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepaint_table_row(
    bounds_x: Pixels,
    bounds_w: Pixels,
    y: Pixels,
    line_h: f32,
    text: &str,
    line_start: usize,
    alignments: &[nmd_core::TableAlignment],
    col_widths: Arc<Vec<Pixels>>,
    is_header: bool,
    row_index: usize,
    base_font: &gpui::Font,
    mono_font: &str,
    font_size: Pixels,
    theme: &Theme,
    active_col: Option<usize>,
    math_cache: &MathCache,
    has_math_renderer: bool,
    math_requests: &mut Vec<MathCacheKey>,
    image_cache: &ImageCache,
    doc_dir: Option<&Path>,
    image_requests: &mut Vec<String>,
    images: &mut Vec<PaintedImage>,
    window: &mut Window,
) -> TableRowPaint {
    let cells = split_table_cells(text);
    let cell_pad = px(8.);
    let cell_font_size = (font_size * 0.92).max(px(13.));
    let cell_line_h = cell_font_size * 1.35;
    let cell_y_offset = if px(line_h) > cell_line_h * 1.5 {
        px(6.)
    } else {
        ((px(line_h) - cell_line_h) / 2.0).max(px(4.))
    };
    let mut cell_font = base_font.clone();
    if is_header {
        cell_font.weight = gpui::FontWeight(700.);
    }

    let mut prepared_cells = Vec::with_capacity(col_widths.len());
    let mut cell_x = bounds_x;
    for (col, &col_w) in col_widths.iter().enumerate() {
        let cell_w = (col_w - cell_pad * 2.0).max(px(10.));
        let text_origin = point(cell_x + cell_pad, y + cell_y_offset);
        let is_active = active_col == Some(col);
        let alignment = alignments
            .get(col)
            .copied()
            .unwrap_or(nmd_core::TableAlignment::None);
        let text_align = if is_active {
            TextAlign::Left
        } else {
            match alignment {
                nmd_core::TableAlignment::Center => TextAlign::Center,
                nmd_core::TableAlignment::Right => TextAlign::Right,
                _ => TextAlign::Left,
            }
        };

        let wrapped = if is_active {
            let caret_rel = commands::table_cell_caret_offset(text, col);
            let (cs_edit, ce_edit) =
                commands::table_cell_editable_span(text, col).unwrap_or((caret_rel, caret_rel));
            let raw_edit = &text[cs_edit..ce_edit];
            if raw_edit.is_empty() {
                None
            } else {
                let (src_spans, _) = parse_inline(raw_edit);
                let runs = runs_from_spans(
                    theme,
                    raw_edit,
                    &src_spans,
                    cell_font.clone(),
                    rgb(theme.fg).into(),
                    0,
                    mono_font,
                );
                window
                    .text_system()
                    .shape_text(
                        SharedString::from(raw_edit.to_string()),
                        cell_font_size,
                        &runs,
                        Some(cell_w),
                        Some(6),
                    )
                    .ok()
                    .and_then(|lines| lines.into_iter().next())
            }
        } else {
            let trimmed = cells.get(col).map(|s| s.trim()).unwrap_or("");
            if trimmed.is_empty() {
                None
            } else {
                let (_, rendered_cell) = parse_inline(trimmed);
                let prepared = prepare_rendered_line_with_inline_math(
                    &rendered_cell.text,
                    &rendered_cell.spans,
                    &rendered_cell.inline_maths,
                    &rendered_cell.inline_images,
                    image_cache,
                    doc_dir,
                    image_requests,
                    None,
                    0,
                    cell_font_size,
                    &cell_font,
                    theme.fg,
                    math_cache,
                    has_math_renderer,
                    math_requests,
                    window,
                );
                let runs = runs_from_spans(
                    theme,
                    &prepared.content,
                    &prepared.spans,
                    cell_font.clone(),
                    rgb(theme.fg).into(),
                    0,
                    mono_font,
                );
                let shaped = window
                    .text_system()
                    .shape_text(
                        SharedString::from(prepared.content),
                        cell_font_size,
                        &runs,
                        Some(cell_w),
                        Some(6),
                    )
                    .ok()
                    .and_then(|lines| lines.into_iter().next());
                if !prepared.placed.is_empty()
                    && let Some(w_cell) = shaped.as_ref()
                {
                    let align_shift = match text_align {
                        TextAlign::Center => (cell_w - w_cell.width()).max(px(0.)) * 0.5,
                        TextAlign::Right => (cell_w - w_cell.width()).max(px(0.)),
                        TextAlign::Left => px(0.),
                    };
                    let math_origin = point(text_origin.x + align_shift, text_origin.y);
                    place_inline_math_images(
                        prepared.placed,
                        Some(w_cell),
                        math_origin,
                        f32::from(cell_line_h),
                        line_start,
                        cell_font_size,
                        1.35,
                        images,
                        None,
                    );
                }
                if !prepared.placed_images.is_empty()
                    && let Some(w_cell) = shaped.as_ref()
                {
                    let align_shift = match text_align {
                        TextAlign::Center => (cell_w - w_cell.width()).max(px(0.)) * 0.5,
                        TextAlign::Right => (cell_w - w_cell.width()).max(px(0.)),
                        TextAlign::Left => px(0.),
                    };
                    let img_origin = point(text_origin.x + align_shift, text_origin.y);
                    place_inline_images(
                        prepared.placed_images,
                        Some(w_cell),
                        img_origin,
                        f32::from(cell_line_h),
                        images,
                    );
                }
                shaped
            }
        };

        prepared_cells.push(PreparedTableCell {
            wrapped,
            text_origin,
            col_left: cell_x,
            col_w,
            cell_line_h,
            cell_w,
            text_align,
            is_active,
        });
        cell_x += col_w;
    }

    TableRowPaint {
        row_bounds: Bounds::new(point(bounds_x, y), size(bounds_w, px(line_h))),
        is_header,
        row_index,
        separator_row: false,
        col_widths,
        prepared_cells,
    }
}

/// 表格单行绘制：直接消费 prepaint 阶段塑形的单元格与网格几何。
pub(super) fn paint_table_row(
    row: &TableRowPaint,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) {
    if row.separator_row {
        return;
    }

    let bounds = row.row_bounds;
    let line_h = bounds.size.height;
    let col_widths = &row.col_widths;
    let columns = col_widths.len();
    if columns == 0 {
        return;
    }
    let table_w: Pixels = px(col_widths.iter().map(|&w| f32::from(w)).sum());

    // 行底色：表头深色，数据行交替（斑马纹）
    let row_bg: gpui::Hsla = if row.is_header {
        rgb(theme.surface).into()
    } else if row.row_index.saturating_sub(2).is_multiple_of(2) {
        rgb(theme.bg).into()
    } else {
        blend_rgb_hsla(theme.bg, theme.surface, 0.55)
    };
    window.paint_quad(fill(
        Bounds::new(bounds.origin, size(table_w, line_h)),
        row_bg,
    ));

    for cell in &row.prepared_cells {
        if cell.is_active {
            window.paint_quad(fill(
                Bounds::new(point(cell.col_left, bounds.top()), size(cell.col_w, line_h)),
                rgb(theme.body_bg),
            ));
        }
        if let Some(wrapped) = cell.wrapped.as_ref() {
            let cell_clip = Bounds::new(
                point(cell.col_left + px(1.), bounds.top()),
                size((cell.col_w - px(2.)).max(px(0.)), line_h),
            );
            window.with_content_mask(Some(gpui::ContentMask { bounds: cell_clip }), |window| {
                let _ = wrapped.paint(
                    cell.text_origin,
                    cell.cell_line_h,
                    cell.text_align,
                    None,
                    window,
                    cx,
                );
            });
        }
    }

    // 表头行顶边线
    if row.is_header {
        window.paint_quad(fill(
            Bounds::new(bounds.origin, size(table_w, px(1.))),
            rgb(theme.overlay),
        ));
    }

    // 列分隔竖线（内网格）
    let mut split_x = bounds.left();
    for &w in &col_widths[..columns.saturating_sub(1)] {
        split_x += w;
        window.paint_quad(fill(
            Bounds::new(point(split_x, bounds.top()), size(px(1.), line_h)),
            rgb(theme.overlay),
        ));
    }

    // 外边框竖线（左边框 + 右边框）
    window.paint_quad(fill(
        Bounds::new(point(bounds.left(), bounds.top()), size(px(1.), line_h)),
        rgb(theme.overlay),
    ));
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.left() + table_w - px(1.), bounds.top()),
            size(px(1.), line_h),
        ),
        rgb(theme.overlay),
    ));

    // 行底部分隔线（表头行 2px 粗底线，普通行 1px）
    let line_w = if row.is_header { px(2.) } else { px(1.) };
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.left(), bounds.bottom() - line_w),
            size(table_w, line_w),
        ),
        rgb(theme.overlay),
    ));
}

/// 渲染态列表项前缀（首行；其余行不需要）。
///
/// `footnote_number`：脚注定义块的显示编号（按正文首次引用顺序，1 起）。
/// 传 `None` 时退化为 `[^label]: `（定义未被任何地方引用）。
pub(super) fn item_prefix(
    kind: &Option<BlockKind>,
    is_first_line: bool,
    footnote_number: Option<u32>,
) -> String {
    if !is_first_line {
        return String::new();
    }
    match kind.as_ref() {
        Some(BlockKind::ListItem {
            marker: nmd_core::ListMarker::Bullet(_),
            depth,
        }) => match depth % 3 {
            0 => "• ".into(),
            1 => "◦ ".into(),
            _ => "▪ ".into(),
        },
        Some(BlockKind::ListItem {
            marker: nmd_core::ListMarker::Ordered { number, delimiter },
            ..
        }) => {
            format!("{number}{delimiter} ")
        }
        // 任务项用勾选框图形，无文字前缀
        Some(BlockKind::ListItem {
            marker: nmd_core::ListMarker::Task { .. },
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
pub(super) fn footnote_number_for(kind: &Option<BlockKind>, defs: &DocDefs) -> Option<u32> {
    let Some(BlockKind::FootnoteDef { label }) = kind.as_ref() else {
        return None;
    };
    defs.footnote_number(&nmd_core::parser::normalize_link_label(label))
}

/// 提取 `$$...$$` 数学块内部 LaTeX 正文。
pub(super) fn extract_math_formula(block_text: &str) -> String {
    let trimmed = block_text.trim();
    if let Some(rest) = trimmed.strip_prefix("$$") {
        let body = rest.strip_suffix("$$").unwrap_or(rest);
        return body.trim().to_string();
    }
    trimmed.to_string()
}

/// 格式化渲染态数学块单行文本与左缩进：剥离独立 `$$` 围栏标记。
pub(super) fn math_block_display_line(raw: &str) -> (String, f32) {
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

/// 渲染态数学公式块：命中 Typst+resvg 缓存则输出光栅图像，未命中则调度异步渲染并回退等宽斜体文本。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepaint_math_block_line(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    y: Pixels,
    line_h: f32,
    row_h: f32,
    font_size: Pixels,
    theme: &Theme,
    base_font: &gpui::Font,
    mono_font: &str,
    formula: &str,
    raw_line: &str,
    is_first: bool,
    math_cache: &MathCache,
    has_renderer: bool,
    math_requests: &mut Vec<MathCacheKey>,
    images: &mut Vec<PaintedImage>,
) -> LineEntry {
    let kind = Some(BlockKind::MathBlock);
    let key = math_cache_key(formula, theme.fg, font_size, false);
    match math_cache.get(&key) {
        Some(Some((img, pw, ph))) => {
            if is_first {
                let avail = (f32::from(bounds.size.width) - 32.0).max(60.0);
                let disp_scale = (avail / (*pw as f32 * 0.5)).min(1.0);
                let disp_w = px((*pw as f32 * 0.5) * disp_scale);
                let disp_h = px((*ph as f32 * 0.5) * disp_scale);
                let x_offset = ((avail - f32::from(disp_w)) * 0.5).max(0.0);
                let origin = point(bounds.origin.x + px(16. + x_offset), y);
                images.push(PaintedImage::formula(
                    img.clone(),
                    Bounds::new(origin, size(disp_w, disp_h)),
                ));
                return LineEntry {
                    wrapped: None,
                    origin,
                    width: disp_w,
                    font_size,
                    row_h,
                    height: px(line_h.max(f32::from(disp_h))),
                    kind,
                    rendered_row: None,
                };
            }
            return LineEntry {
                wrapped: None,
                origin: point(bounds.origin.x, y),
                width: bounds.size.width,
                font_size,
                row_h,
                height: px(0.),
                kind,
                rendered_row: None,
            };
        }
        None if has_renderer && !formula.is_empty() && is_first => {
            math_requests.push(key);
        }
        _ => {}
    }

    let (display, indent_x) = math_block_display_line(raw_line);
    let (font, color, _) =
        line_visual(theme, kind.as_ref(), false, base_font.clone(), mono_font, 0);
    let origin = point(bounds.origin.x + px(indent_x), y);
    let width = (bounds.size.width - px(indent_x)).max(px(40.));
    let wrapped = shape_plain_styled_line(window, display, font_size, font, color, Some(width));
    LineEntry {
        wrapped,
        origin,
        width,
        font_size,
        row_h,
        height: px(line_h),
        kind,
        rendered_row: None,
    }
}

/// 在后台线程池异步光栅化未缓存的块级/行内公式，并限制缓存条目上限防长期编辑膨胀。
pub(super) fn spawn_math_requests(
    view_entity: &Entity<BlockPrototype>,
    requests: Vec<MathCacheKey>,
    cx: &mut App,
) {
    if requests.is_empty() {
        return;
    }
    let renderer = {
        let view = view_entity.read(cx);
        let Some(r) = view.math_renderer.clone() else {
            return;
        };
        r
    };
    let view = view_entity.read(cx);
    for key in requests {
        if view.math_loading.borrow_mut().insert(key.clone()) {
            let bg = cx.background_executor().clone();
            let view_handle = view_entity.downgrade();
            let renderer = renderer.clone();
            let (formula, fg_rgb, font_tenths, is_inline) = key.clone();
            let font_size = (font_tenths as f32) / 10.0;
            cx.spawn(async move |cx| {
                let decoded = {
                    let f = formula.clone();
                    bg.spawn(async move { renderer(&f, fg_rgb, font_size, is_inline) })
                        .await
                };
                let _ = view_handle.update(cx, |view, cx| {
                    view.math_loading.borrow_mut().remove(&key);
                    if view.math_cache.len() >= 512 {
                        view.math_cache.retain(|_, v| v.is_some());
                        if view.math_cache.len() >= 512 {
                            view.math_cache.clear();
                        }
                    }
                    view.math_cache.insert(key, decoded);
                    view.image_version += 1;
                    cx.notify();
                });
            })
            .detach();
        }
    }
}

/// 图片块鼠标命中区（用于双击放大 Lightbox 与右键菜单操作）。
#[derive(Clone)]
pub(super) struct ImageHitBox {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) url: String,
    pub(super) alt: String,
    pub(super) resolved_key: String,
}

/// 行内或块级已渲染公式的鼠标命中区（用于点击直达 LaTeX 源码及悬停提示）。
#[derive(Clone)]
pub(super) struct MathHitBox {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) src_range: Range<usize>,
    pub(super) latex: String,
}

/// 脚注上标的鼠标命中区（点击跳转到定义块）。
#[derive(Clone)]
pub(super) struct FootnoteHitBox {
    pub(super) bounds: Bounds<Pixels>,
    /// 归一化 label（跳转时用它查定义块偏移）。
    pub(super) label: String,
}

/// 脚注定义块的编号前缀命中区（点击回跳到首次引用位置）。
#[derive(Clone)]
pub(super) struct FootnoteBackHitBox {
    pub(super) bounds: Bounds<Pixels>,
    pub(super) label: String,
}

/// 定位一行内的脚注上标并生成命中区（与行内公式同一套 `position_for_index`）。
#[allow(clippy::too_many_arguments)]
pub(super) fn place_footnote_refs(
    line_footnotes: &[(Range<usize>, String)],
    wrapped: Option<&WrappedLine>,
    origin: Point<Pixels>,
    row_h: f32,
    boxes: &mut Vec<FootnoteHitBox>,
) {
    let Some(wrapped) = wrapped else {
        return;
    };
    for (range, label) in line_footnotes {
        let Some(start) = wrapped.position_for_index(range.start, px(row_h)) else {
            continue;
        };
        let Some(end) = wrapped.position_for_index(range.end, px(row_h)) else {
            continue;
        };
        // 上标可能跨视觉行（极端窄栏），只取首个视觉行上的水平范围
        if (f32::from(end.y) - f32::from(start.y)).abs() > 0.5 {
            continue;
        }
        let width = (end.x - start.x).max(px(1.));
        boxes.push(FootnoteHitBox {
            bounds: Bounds::new(
                point(origin.x + start.x, origin.y + start.y),
                size(width, px(row_h.max(1.0))),
            ),
            label: label.clone(),
        });
    }
}

/// 编辑态数学公式实时预览浮层卡片。
pub(super) struct MathPreviewCard {
    pub(super) card_quad: PaintQuad,
    pub(super) accent_quad: PaintQuad,
    pub(super) label: Option<WrappedLine>,
    pub(super) label_pt: Point<Pixels>,
    pub(super) image: Option<PaintedImage>,
    pub(super) status: Option<WrappedLine>,
    pub(super) status_pt: Point<Pixels>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn build_math_preview_card(
    anchor_x: Pixels,
    anchor_y: Pixels,
    avail_w: f32,
    formula: &str,
    is_inline: bool,
    font_size: Pixels,
    theme: &Theme,
    base_font: &gpui::Font,
    math_cache: &MathCache,
    has_renderer: bool,
    math_requests: &mut Vec<MathCacheKey>,
    window: &mut Window,
) -> Option<MathPreviewCard> {
    let trimmed = formula.trim();
    if trimmed.is_empty() || !has_renderer {
        return None;
    }

    let key = math_cache_key(trimmed, theme.fg, font_size, is_inline);
    let label_text = if is_inline {
        "行内公式预览"
    } else {
        "公式实时预览"
    };
    let label = shape_plain_styled_line(
        window,
        label_text.to_string(),
        px(11.),
        base_font.clone(),
        rgb(theme.muted).into(),
        None,
    );

    let max_card_w = if is_inline {
        avail_w.clamp(160.0, 460.0)
    } else {
        avail_w.max(220.0)
    };

    let (inner_w, inner_h, image, status, is_error) = match math_cache.get(&key) {
        Some(Some((img, pw, ph))) => {
            let max_img_w = (max_card_w - 28.0).max(80.0);
            let natural_w = (*pw as f32) * 0.5;
            let natural_h = (*ph as f32) * 0.5;
            let scale = (max_img_w / natural_w.max(1.0)).min(1.0);
            let dw = (natural_w * scale).max(16.0);
            let dh = (natural_h * scale).max(16.0);
            (dw, dh, Some((img.clone(), dw, dh)), None, false)
        }
        Some(None) => {
            let err_line = shape_plain_styled_line(
                window,
                "LaTeX 语法暂无法解析，请检查括号或命令拼写".to_string(),
                px(12.),
                base_font.clone(),
                rgb(theme.red).into(),
                Some(px((max_card_w - 28.0).max(120.0))),
            );
            (260.0, 20.0, None, err_line, true)
        }
        None => {
            math_requests.push(key);
            let loading = shape_plain_styled_line(
                window,
                "正在渲染公式预览…".to_string(),
                px(12.),
                base_font.clone(),
                rgb(theme.muted).into(),
                None,
            );
            (150.0, 18.0, None, loading, false)
        }
    };

    let card_w = if is_inline {
        (inner_w + 28.0).clamp(132.0, max_card_w)
    } else {
        max_card_w
    };
    let header_h = 18.0;
    let card_h = header_h + inner_h + 18.0;
    let card_bounds = Bounds::new(point(anchor_x, anchor_y), size(px(card_w), px(card_h)));
    let mut card_quad = fill(card_bounds, rgb(theme.surface));
    card_quad.corner_radii = (8.0).into();
    card_quad.border_widths = gpui::Edges::all(px(1.2));
    card_quad.border_color = if is_error {
        rgb(theme.red).into()
    } else {
        rgb(theme.blue).into()
    };

    let accent_quad = fill(
        Bounds::new(
            point(anchor_x + px(4.), anchor_y + px(5.)),
            size(px(3.), px((card_h - 10.0).max(12.0))),
        ),
        if is_error {
            rgb(theme.red)
        } else {
            rgb(theme.blue)
        },
    );

    let label_pt = point(anchor_x + px(14.), anchor_y + px(5.));
    let content_y = anchor_y + px(header_h + 6.0);
    let status_pt = point(anchor_x + px(14.), content_y);
    let painted_image = image.map(|(img, dw, dh)| {
        let img_x = if is_inline {
            anchor_x + px(14.)
        } else {
            anchor_x + px(((card_w - dw) * 0.5).max(14.0))
        };
        PaintedImage::formula(
            img,
            Bounds::new(point(img_x, content_y), size(px(dw), px(dh))),
        )
    });

    Some(MathPreviewCard {
        card_quad,
        accent_quad,
        label,
        label_pt,
        image: painted_image,
        status,
        status_pt,
    })
}

pub(super) fn paint_math_preview_card(card: MathPreviewCard, window: &mut Window, cx: &mut App) {
    window.paint_quad(card.card_quad);
    window.paint_quad(card.accent_quad);
    if let Some(label) = card.label {
        label
            .paint(card.label_pt, px(16.), TextAlign::Left, None, window, cx)
            .ok();
    }
    if let Some(img) = card.image {
        paint_images(&[img], window, cx);
    }
    if let Some(status) = card.status {
        status
            .paint(card.status_pt, px(18.), TextAlign::Left, None, window, cx)
            .ok();
    }
}

/// 行内公式排版定位项。
pub(super) struct PlacedInlineMath {
    pub(super) full_off: usize,
    pub(super) image: Arc<gpui::RenderImage>,
    pub(super) disp_w: f32,
    pub(super) disp_h: f32,
    pub(super) src_rel_range: Range<usize>,
    pub(super) latex: String,
}

/// 行内图片排版定位项（NBSP 占位上原地绘制的解码图）。
pub(super) struct PlacedInlineImage {
    pub(super) full_off: usize,
    pub(super) image: Arc<gpui::RenderImage>,
    pub(super) disp_w: f32,
    pub(super) disp_h: f32,
}

/// 行内 `$...$` / 行内图片渲染预处理结果：替换已缓存对象为等宽不换行
/// 占位符并重映射跨度/源偏移；未就绪对象保留原文（LaTeX / alt）兜底。
pub(super) struct PreparedInlineMathLine {
    pub(super) content: String,
    pub(super) spans: Vec<InlineSpan>,
    pub(super) map: Option<Vec<u32>>,
    pub(super) placed: Vec<PlacedInlineMath>,
    pub(super) placed_images: Vec<PlacedInlineImage>,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare_rendered_line_with_inline_math(
    content: &str,
    spans: &[InlineSpan],
    line_maths: &[(Range<usize>, String)],
    line_images: &[(Range<usize>, String)],
    image_cache: &ImageCache,
    doc_dir: Option<&Path>,
    image_requests: &mut Vec<String>,
    row_map: Option<&[u32]>,
    prefix_len: usize,
    font_size: Pixels,
    font: &gpui::Font,
    math_fg: u32,
    math_cache: &MathCache,
    has_math_renderer: bool,
    math_requests: &mut Vec<MathCacheKey>,
    window: &mut Window,
) -> PreparedInlineMathLine {
    if line_maths.is_empty() && line_images.is_empty() {
        return PreparedInlineMathLine {
            content: content.to_string(),
            spans: spans.to_vec(),
            map: row_map.map(|m| m.to_vec()),
            placed: Vec::new(),
            placed_images: Vec::new(),
        };
    }

    // 公式与图片按渲染字节起点合并遍历（携带原序列下标，彻底避免迭代器失配 panic）
    let mut order: Vec<(usize, bool, usize)> = line_maths
        .iter()
        .enumerate()
        .map(|(i, (r, _))| (r.start, true, i))
        .chain(
            line_images
                .iter()
                .enumerate()
                .map(|(i, (r, _))| (r.start, false, i)),
        )
        .collect();
    order.sort_by_key(|&(start, _, _)| start);

    let mut nbsp_w_cache: Option<f32> = None;
    let mut out_text = String::with_capacity(content.len() + 16);
    let mut out_map = row_map.map(|m| Vec::with_capacity(m.len() + 16));
    let mut remap = vec![0usize; content.len() + 1];
    let mut placed = Vec::new();
    let mut placed_images = Vec::new();
    let mut cursor = 0usize;

    for (_, is_math, item_idx) in order {
        let (m_range, latex, url) = if is_math {
            let Some((r, latex)) = line_maths.get(item_idx) else {
                continue;
            };
            (r.clone(), Some(latex.clone()), None)
        } else {
            let Some((r, url)) = line_images.get(item_idx) else {
                continue;
            };
            (r.clone(), None, Some(url.clone()))
        };
        if m_range.start < cursor || m_range.end > content.len() || m_range.start >= m_range.end {
            continue;
        }
        // 复制公式/图片前的普通字符并建立 1:1 偏移映射
        let before = &content[cursor..m_range.start];
        let base_out = out_text.len();
        for (i, slot) in remap
            .iter_mut()
            .enumerate()
            .take(m_range.start)
            .skip(cursor)
        {
            *slot = base_out + (i - cursor);
        }
        out_text.push_str(before);
        if let (Some(om), Some(rm)) = (out_map.as_mut(), row_map) {
            om.extend_from_slice(&rm[cursor..m_range.start]);
        }

        // 公式：缓存命中则替换为 NBSP 占位（宽 = 渲染宽），未命中保留 LaTeX 兜底；
        // 图片：同管线，缓存命中替换 alt 文本，未命中/失败保留 alt 并请求后台解码
        let mut replaced: Option<(Arc<gpui::RenderImage>, f32, f32)> = None;
        match (latex.as_deref(), url.as_deref()) {
            (Some(latex), _) => {
                let key = math_cache_key(latex, math_fg, font_size, true);
                match math_cache.get(&key) {
                    Some(Some((img, pw, ph))) => {
                        replaced = Some((img.clone(), (*pw as f32) * 0.5, (*ph as f32) * 0.5));
                    }
                    _ => {
                        if !math_cache.contains_key(&key) && has_math_renderer {
                            math_requests.push(key);
                        }
                    }
                }
            }
            (_, Some(url)) => {
                let key = resolve_image_url(url, doc_dir);
                match image_cache.get(&key) {
                    Some(Some((img, w, h))) => {
                        replaced = Some((img.clone(), *w as f32, *h as f32));
                    }
                    _ => {
                        // 未解码（None）→ 请求后台解码；解码失败（Some(None)）→ 保留 alt 兜底
                        if !image_cache.contains_key(&key) {
                            image_requests.push(key);
                        }
                    }
                }
            }
            _ => {}
        }

        if let Some((img, natural_w, natural_h)) = replaced {
            let nbsp_w = *nbsp_w_cache.get_or_insert_with(|| {
                let run = [TextRun {
                    len: "\u{00A0}".len(),
                    font: font.clone(),
                    color: gpui::transparent_black(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }];
                let shaped = window.text_system().shape_line(
                    SharedString::from("\u{00A0}"),
                    font_size,
                    &run,
                    None,
                );
                f32::from(shaped.width).max(2.0)
            });
            let max_h = (f32::from(font_size) * 1.45).max(14.0);
            let scale = if natural_h > max_h {
                max_h / natural_h
            } else {
                1.0
            };
            let disp_w = ((natural_w * scale).max(6.0)).min(nbsp_w * 120.0);
            let disp_h = (natural_h * scale).max(6.0);
            let count = ((disp_w + 2.0) / nbsp_w).ceil().clamp(1.0, 120.0) as usize;
            let placeholder = "\u{00A0}".repeat(count);

            let new_start = out_text.len();
            for r in remap.iter_mut().take(m_range.end).skip(m_range.start) {
                *r = new_start;
            }
            out_text.push_str(&placeholder);

            if let Some(latex) = latex.filter(|l| !l.is_empty()) {
                let src_rel_range = row_map
                    .and_then(|rm| rm.get(m_range.start).copied())
                    .map(|s| {
                        let start = s as usize + 1;
                        start..(start + latex.len())
                    })
                    .unwrap_or_else(|| 0..latex.len());
                placed.push(PlacedInlineMath {
                    full_off: prefix_len + new_start,
                    image: img.clone(),
                    disp_w,
                    disp_h,
                    src_rel_range,
                    latex,
                });
            }
            if url.is_some() {
                placed_images.push(PlacedInlineImage {
                    full_off: prefix_len + new_start,
                    image: img.clone(),
                    disp_w,
                    disp_h,
                });
            }

            if let (Some(om), Some(rm)) = (out_map.as_mut(), row_map) {
                let src_slice = &rm[m_range.start..m_range.end];
                let placeholder_bytes = placeholder.len();
                for b in 0..placeholder_bytes {
                    let mapped = if src_slice.is_empty() {
                        0
                    } else {
                        let idx = (b * src_slice.len()) / placeholder_bytes;
                        src_slice[idx.min(src_slice.len() - 1)]
                    };
                    om.push(mapped);
                }
            }
        } else {
            // 兜底：保留原文（LaTeX / alt 文本），映射 1:1 平移
            let seg = &content[m_range.clone()];
            let seg_base = out_text.len();
            for (i, slot) in remap
                .iter_mut()
                .enumerate()
                .take(m_range.end)
                .skip(m_range.start)
            {
                *slot = seg_base + (i - m_range.start);
            }
            out_text.push_str(seg);
            if let (Some(om), Some(rm)) = (out_map.as_mut(), row_map) {
                om.extend_from_slice(&rm[m_range.clone()]);
            }
        }
        cursor = m_range.end;
    }

    // 复制尾部剩余文本
    let tail = &content[cursor..];
    let tail_base = out_text.len();
    for (i, slot) in remap
        .iter_mut()
        .enumerate()
        .take(content.len() + 1)
        .skip(cursor)
    {
        *slot = tail_base + (i - cursor);
    }
    out_text.push_str(tail);
    if let (Some(om), Some(rm)) = (out_map.as_mut(), row_map) {
        om.extend_from_slice(&rm[cursor..]);
    }

    let new_spans = spans
        .iter()
        .filter_map(|span| {
            let s = remap[span.range.start.min(content.len())];
            let e = remap[span.range.end.min(content.len())];
            (s < e).then_some(InlineSpan {
                range: s..e,
                style: span.style,
            })
        })
        .collect();

    PreparedInlineMathLine {
        content: out_text,
        spans: new_spans,
        map: out_map,
        placed,
        placed_images,
    }
}

/// 计算文本在 `row_h` 视觉行盒内垂直居中的高亮/光标区间 `(y_offset, height)`。
/// GPUI 绘制文本时会将 `(ascent + descent)` 垂直居中放置在 `row_h` 内，
/// 因此光标、选区、搜索匹配与 IME 候选框必须按同一中心对齐。
pub(super) fn centered_band_for_glyphs(
    glyph_h: f32,
    font_size: Pixels,
    line_height: f32,
    row_h: f32,
) -> (f32, f32) {
    let band_h = if glyph_h > 1.0 {
        (glyph_h + 2.0).min(row_h)
    } else {
        (f32::from(font_size) * line_height).min(row_h)
    };
    let y_offset = ((row_h - band_h) * 0.5).max(0.0);
    (y_offset, band_h)
}

pub(super) fn centered_line_band(
    wrapped: &WrappedLine,
    font_size: Pixels,
    line_height: f32,
    row_h: f32,
) -> (f32, f32) {
    let glyph_h = f32::from(wrapped.unwrapped_layout.ascent + wrapped.unwrapped_layout.descent);
    centered_band_for_glyphs(glyph_h, font_size, line_height, row_h)
}

/// 根据已塑形 `WrappedLine` 定位每个行内公式的视觉坐标并生成待绘制图像（可选收集命中区）。
#[allow(clippy::too_many_arguments)]
pub(super) fn place_inline_math_images(
    placed: Vec<PlacedInlineMath>,
    wrapped: Option<&WrappedLine>,
    origin: Point<Pixels>,
    row_h: f32,
    block_start: usize,
    _font_size: Pixels,
    _line_height: f32,
    images: &mut Vec<PaintedImage>,
    mut math_boxes: Option<&mut Vec<MathHitBox>>,
) {
    let Some(wrapped) = wrapped else {
        return;
    };
    for item in placed {
        if let Some(pos) = wrapped.position_for_index(item.full_off, px(row_h)) {
            let y_off = ((row_h - item.disp_h) * 0.5).max(0.0);
            let bounds = Bounds::new(
                point(origin.x + pos.x, origin.y + pos.y + px(y_off)),
                size(px(item.disp_w), px(item.disp_h)),
            );
            images.push(PaintedImage::formula(item.image, bounds));
            if let Some(boxes) = math_boxes.as_deref_mut() {
                boxes.push(MathHitBox {
                    bounds,
                    src_range: (block_start + item.src_rel_range.start)
                        ..(block_start + item.src_rel_range.end),
                    latex: item.latex,
                });
            }
        }
    }
}

/// 行内图片定位绘制：NBSP 占位处原地绘制解码图（与行内公式同一管线，行内垂直居中）。
pub(super) fn place_inline_images(
    placed: Vec<PlacedInlineImage>,
    wrapped: Option<&WrappedLine>,
    origin: Point<Pixels>,
    row_h: f32,
    images: &mut Vec<PaintedImage>,
) {
    let Some(wrapped) = wrapped else {
        return;
    };
    for item in placed {
        if let Some(pos) = wrapped.position_for_index(item.full_off, px(row_h)) {
            let y_off = ((row_h - item.disp_h) * 0.5).max(0.0);
            let bounds = Bounds::new(
                point(origin.x + pos.x, origin.y + pos.y + px(y_off)),
                size(px(item.disp_w), px(item.disp_h)),
            );
            images.push(PaintedImage {
                image: item.image,
                bounds,
                rounded: true,
                caption: None,
            });
        }
    }
}

/// Ghost Text 行塑形：`changed_spans`（相对 ghost 全文的字节区间）覆盖的
/// 段落以强调色下划线做差异高亮，其余保持灰显斜体。
#[allow(clippy::too_many_arguments)]
pub(super) fn shape_ghost_line(
    window: &mut Window,
    seg: &str,
    seg_start: usize,
    font_size: Pixels,
    font: gpui::Font,
    color: gpui::Hsla,
    accent: gpui::Hsla,
    changed_spans: &[Range<usize>],
    wrap_width: Pixels,
) -> Option<WrappedLine> {
    let fallback = cached_italic_fallback_for_family(font.family.as_ref());
    let mut runs = Vec::new();
    if changed_spans.is_empty() {
        push_runs_with_italic_fallback(
            &mut runs,
            seg,
            font,
            color,
            None,
            None,
            None,
            true,
            fallback.as_ref(),
        );
    } else {
        // 分段点：段首/尾 + 落在本段内的差异区间端点（转为段内偏移）
        let mut points: Vec<usize> = [0usize, seg.len()]
            .into_iter()
            .chain(changed_spans.iter().flat_map(|r| {
                [
                    r.start.saturating_sub(seg_start).min(seg.len()),
                    r.end.saturating_sub(seg_start).min(seg.len()),
                ]
            }))
            .collect();
        points.sort_unstable();
        points.dedup();
        for pair in points.windows(2) {
            let (s, e) = (pair[0], pair[1]);
            if s >= e {
                continue;
            }
            let covered = changed_spans.iter().any(|r| {
                let rs = r.start.saturating_sub(seg_start);
                let re = r.end.saturating_sub(seg_start);
                s >= rs && s < re
            });
            let underline = covered.then(|| gpui::UnderlineStyle {
                thickness: px(1.5),
                color: Some(accent),
                wavy: false,
            });
            push_runs_with_italic_fallback(
                &mut runs,
                &seg[s..e],
                font.clone(),
                color,
                None,
                underline,
                None,
                true,
                fallback.as_ref(),
            );
        }
    }
    window
        .text_system()
        .shape_text(
            SharedString::from(seg.to_string()),
            font_size,
            &runs,
            Some(wrap_width),
            None,
        )
        .ok()
        .and_then(|lines| lines.into_iter().next())
}

/// 用指定字体/颜色/换行宽度塑形单行文本，供 Ghost Text 与数学块等共享。
pub(super) fn shape_plain_styled_line(
    window: &mut Window,
    text: String,
    font_size: Pixels,
    font: gpui::Font,
    color: gpui::Hsla,
    wrap_width: Option<Pixels>,
) -> Option<WrappedLine> {
    if text.is_empty() {
        return None;
    }
    let fallback = cached_italic_fallback_for_family(font.family.as_ref());
    let mut runs = Vec::new();
    push_runs_with_italic_fallback(
        &mut runs,
        &text,
        font,
        color,
        None,
        None,
        None,
        false,
        fallback.as_ref(),
    );
    window
        .text_system()
        .shape_text(SharedString::from(text), font_size, &runs, wrap_width, None)
        .ok()
        .and_then(|lines| lines.into_iter().next())
}

/// 源文本行的引用嵌套深度：行首（允许空白）连续 `>` 的层数（`>> x` → 2）。
pub(super) fn quote_depth_of_line(line: &str) -> u8 {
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

/// 块文本的最大引用深度（嵌套竖条与卡片缩进按最深层绘制）。
pub(super) fn quote_block_depth(block_text: &str) -> u8 {
    block_text
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(quote_depth_of_line)
        .max()
        .unwrap_or(1)
}

/// 行缩进（像素）。`quote_depth` 仅对 Quote 块生效（嵌套层递增缩进）。
pub(super) fn block_indent(kind: Option<&BlockKind>, is_source: bool, quote_depth: u8) -> f32 {
    match kind {
        Some(BlockKind::Quote) => 20. + (quote_depth.saturating_sub(1) as f32) * 14.,
        Some(BlockKind::CodeBlock { .. }) => 16.,
        Some(BlockKind::MathBlock) => 16.,
        Some(BlockKind::HtmlBlock) | Some(BlockKind::FootnoteDef { .. }) => 12.,
        // 渲染态任务行文字要给勾选框让位
        Some(BlockKind::ListItem {
            marker: nmd_core::ListMarker::Task { .. },
            depth,
        }) if !is_source => 36. + (*depth as f32) * 20.,
        Some(BlockKind::ListItem { depth, .. }) => 16. + (*depth as f32) * 20.,
        _ => 0.,
    }
}

/// 行的视觉样式：字体、颜色、缩进（块级图形由第二遍统一绘制）。
#[allow(clippy::type_complexity)]
pub(super) fn line_visual(
    theme: &Theme,
    kind: Option<&BlockKind>,
    _is_active: bool,
    base_font: gpui::Font,
    mono_font: &str,
    quote_depth: u8,
) -> (gpui::Font, gpui::Hsla, f32) {
    let default_fg: gpui::Hsla = rgb(theme.fg).into();
    match kind {
        Some(BlockKind::Heading { .. }) => {
            let mut font = base_font;
            font.weight = gpui::FontWeight(700.);
            (font, default_fg, 0.)
        }
        Some(BlockKind::Quote) => {
            let mut font = base_font;
            font.style = gpui::FontStyle::Italic;
            (
                font,
                rgb(theme.muted).into(),
                20. + (quote_depth.saturating_sub(1) as f32) * 14.,
            )
        }
        Some(BlockKind::CodeBlock { .. }) => {
            let mut font = base_font;
            font.family = mono_font.to_string().into();
            (font, rgb(theme.green).into(), 12.)
        }
        Some(BlockKind::MathBlock) => {
            let mut font = base_font;
            font.family = mono_font.to_string().into();
            font.style = gpui::FontStyle::Italic;
            (font, rgb(theme.blue).into(), 16.)
        }
        Some(BlockKind::HtmlBlock) => {
            let mut font = base_font;
            font.family = mono_font.to_string().into();
            (font, rgb(theme.muted).into(), 12.)
        }
        Some(BlockKind::LinkDef) => {
            let mut font = base_font;
            font.family = mono_font.to_string().into();
            (font, rgb(theme.muted).into(), 0.)
        }
        Some(BlockKind::FootnoteDef { .. }) => (base_font, rgb(theme.muted).into(), 12.),
        Some(BlockKind::ListItem {
            marker: nmd_core::ListMarker::Task { .. },
            depth,
        }) => (base_font, default_fg, 32. + (*depth as f32) * 20.),
        Some(BlockKind::ListItem { depth, .. }) => {
            (base_font, default_fg, 16. + (*depth as f32) * 20.)
        }
        _ => (base_font, default_fg, 0.),
    }
}

/// 把块级跨度裁剪到行内（返回区间相对行首）。
pub(super) fn spans_for_line(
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

/// 当基础字体缺少真斜体字重（如 Noto Sans CJK SC）时，为西文、CJK 与等宽代码
/// 分别记录具备真斜体的回退字体族；GPUI Linux 不会对缺斜体字体合成伪斜体。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ItalicFontFallback {
    pub(super) latin_family: String,
    pub(super) cjk_family: String,
    pub(super) mono_family: String,
}

thread_local! {
    static ITALIC_FONT_CACHE: RefCell<HashMap<(String, String), ItalicFontFallback>> =
        RefCell::new(HashMap::new());
}

fn is_cjk_char(ch: char) -> bool {
    matches!(
        ch as u32,
        0x2E80..=0x303F
            | 0x3040..=0x31BF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0xFF00..=0xFFEF
            | 0x20000..=0x323AF
    )
}

/// 按候选优先级挑选真斜体回退字体；`has_italic(family, require_cjk)` 判定字重与字形覆盖。
pub(super) fn pick_italic_fallback_with_probe<F>(
    body_font: &str,
    mono_font: &str,
    mut has_italic: F,
) -> ItalicFontFallback
where
    F: FnMut(&str, bool) -> bool,
{
    let is_serif = body_font.contains("Serif") || body_font.contains("Song");
    let latin_candidates_sans = [
        body_font,
        "Noto Sans",
        "Inter",
        "Liberation Sans",
        "DejaVu Sans",
        "IBM Plex Sans",
        "Ubuntu",
        "Roboto",
        "Cantarell",
        "Arial",
        "Helvetica",
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
    ];
    let latin_candidates_serif = [
        body_font,
        "Noto Serif",
        "Liberation Serif",
        "DejaVu Serif",
        "Times New Roman",
        "Georgia",
        "Noto Sans",
        mono_font,
        "Maple Mono NF CN",
    ];
    let latin_list: &[&str] = if is_serif {
        &latin_candidates_serif
    } else {
        &latin_candidates_sans
    };
    let latin_family = latin_list
        .iter()
        .copied()
        .find(|f| has_italic(f, false))
        .unwrap_or(body_font)
        .to_string();

    let cjk_candidates = [
        body_font,
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
        "LXGW WenKai Mono",
        "Noto Sans Mono CJK SC",
    ];
    let cjk_family = cjk_candidates
        .iter()
        .copied()
        .find(|f| has_italic(f, true))
        .unwrap_or(body_font)
        .to_string();

    let mono_candidates = [
        mono_font,
        "Maple Mono NF CN",
        "Maple Mono Normal NF CN",
        "JetBrains Mono",
        "Fira Code",
        "DejaVu Sans Mono",
        "Noto Sans Mono CJK SC",
    ];
    let mono_family = mono_candidates
        .iter()
        .copied()
        .find(|f| has_italic(f, false))
        .unwrap_or(mono_font)
        .to_string();

    ItalicFontFallback {
        latin_family,
        cjk_family,
        mono_family,
    }
}

/// 解析并缓存 `(body_font, mono_font)` 对应的真斜体字体回退方案（每组配置只查询一次 TextSystem）。
pub(super) fn ensure_italic_fallback(
    window: &Window,
    body_font: &str,
    mono_font: &str,
) -> ItalicFontFallback {
    let key = (body_font.to_string(), mono_font.to_string());
    if let Some(hit) = ITALIC_FONT_CACHE.with(|c| c.borrow().get(&key).cloned()) {
        return hit;
    }
    let ts = window.text_system();
    let all_names = ts.all_font_names();
    let resolved = pick_italic_fallback_with_probe(body_font, mono_font, |family, require_cjk| {
        if all_names
            .binary_search_by(|name| name.as_str().cmp(family))
            .is_err()
        {
            return false;
        }
        let normal = gpui::font(family.to_string());
        let mut italic = normal.clone();
        italic.style = gpui::FontStyle::Italic;
        let normal_id = ts.resolve_font(&normal);
        let italic_id = ts.resolve_font(&italic);
        if normal_id == italic_id {
            return false;
        }
        let probe = if require_cjk { '中' } else { 'a' };
        ts.typographic_bounds(italic_id, px(16.), probe).is_ok()
    });
    ITALIC_FONT_CACHE.with(|c| {
        c.borrow_mut().insert(key, resolved.clone());
    });
    resolved
}

pub(super) fn cached_italic_fallback(
    body_font: &str,
    mono_font: &str,
) -> Option<ItalicFontFallback> {
    ITALIC_FONT_CACHE.with(|c| {
        c.borrow()
            .iter()
            .find(|((b, m), _)| b == body_font && m == mono_font)
            .map(|(_, v)| v.clone())
    })
}

pub(super) fn cached_italic_fallback_for_family(family: &str) -> Option<ItalicFontFallback> {
    ITALIC_FONT_CACHE.with(|c| {
        let map = c.borrow();
        map.iter()
            .find(|((b, _), _)| b == family)
            .or_else(|| map.iter().find(|((_, m), _)| m == family))
            .map(|(_, v)| v.clone())
    })
}

/// 将一段同样式文本拆分为一个或多个 `TextRun`；当处于斜体样式且启用了字体回退时，
/// 沿 CJK / 非 CJK 脚本边界拆分，确保拉丁字母与中文各自命中真斜体字面。
#[allow(clippy::too_many_arguments)]
pub(super) fn push_runs_with_italic_fallback(
    out: &mut Vec<TextRun>,
    segment: &str,
    mut font: gpui::Font,
    color: gpui::Hsla,
    background_color: Option<gpui::Hsla>,
    underline: Option<UnderlineStyle>,
    strikethrough: Option<gpui::StrikethroughStyle>,
    is_code: bool,
    fallback: Option<&ItalicFontFallback>,
) {
    if segment.is_empty() {
        return;
    }
    if font.style != gpui::FontStyle::Italic {
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }
    let Some(fb) = fallback else {
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    };
    if is_code {
        if font.family.as_ref() != fb.mono_family {
            font.family = fb.mono_family.clone().into();
        }
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }
    if fb.latin_family == fb.cjk_family {
        if font.family.as_ref() != fb.latin_family {
            font.family = fb.latin_family.clone().into();
        }
        out.push(TextRun {
            len: segment.len(),
            font,
            color,
            background_color,
            underline,
            strikethrough,
        });
        return;
    }

    let mut run_start = 0usize;
    let mut cur_cjk: Option<bool> = None;
    for (idx, ch) in segment.char_indices() {
        let cjk = is_cjk_char(ch);
        match cur_cjk {
            Some(prev) if prev != cjk => {
                let mut part_font = font.clone();
                part_font.family = if prev {
                    fb.cjk_family.clone().into()
                } else {
                    fb.latin_family.clone().into()
                };
                out.push(TextRun {
                    len: idx - run_start,
                    font: part_font,
                    color,
                    background_color,
                    underline,
                    strikethrough,
                });
                run_start = idx;
                cur_cjk = Some(cjk);
            }
            None => cur_cjk = Some(cjk),
            _ => {}
        }
    }
    if run_start < segment.len() {
        let mut part_font = font;
        part_font.family = if cur_cjk.unwrap_or(false) {
            fb.cjk_family.clone().into()
        } else {
            fb.latin_family.clone().into()
        };
        out.push(TextRun {
            len: segment.len() - run_start,
            font: part_font,
            color,
            background_color,
            underline,
            strikethrough,
        });
    }
}

/// 从行内样式跨度构造 TextRun（逐字节并集样式，间隙默认样式）。
/// `spans_offset`：跨度相对行文本的偏移（渲染态前缀占位，前缀弱化色）。
pub(super) fn runs_from_spans(
    theme: &Theme,
    text: &str,
    spans: &[InlineSpan],
    base_font: gpui::Font,
    color: gpui::Hsla,
    spans_offset: usize,
    mono_font: &str,
) -> Vec<TextRun> {
    let len = text.len();
    if len == 0 {
        return vec![TextRun {
            len: 0,
            font: base_font,
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        }];
    }
    let fallback = cached_italic_fallback(base_font.family.as_ref(), mono_font);
    // 逐字节样式并集
    let mut styles = vec![InlineStyle::default(); len];
    for span in spans {
        let start = span.range.start.saturating_add(spans_offset).min(len);
        let end = span.range.end.saturating_add(spans_offset).min(len);
        if start < end {
            for s in styles[..end].iter_mut().skip(start) {
                s.bold |= span.style.bold;
                s.italic |= span.style.italic;
                s.strike |= span.style.strike;
                s.code |= span.style.code;
                s.link |= span.style.link;
                s.highlight |= span.style.highlight;
                s.math |= span.style.math;
                s.footnote |= span.style.footnote;
            }
        }
    }
    // 合并连续同样式段
    let mut runs = Vec::new();
    let mut pos = 0usize;
    while pos < len {
        let style = styles[pos];
        let mut end = pos + 1;
        while end < len && styles[end] == style {
            end += 1;
        }
        let mut font = base_font.clone();
        if style.bold {
            font.weight = gpui::FontWeight(700.);
        }
        if style.italic || style.math {
            font.style = gpui::FontStyle::Italic;
        }
        if style.code {
            font.family = mono_font.to_string().into();
        }
        // 脚注上标：gpui 0.2.2 的 Font 无字号字段、TextRun 无 baseline shift，
        // 上标观感完全由 Unicode 上标码点承担（见 nmd_core::inline::superscript_number）。
        // 这里只用颜色区分，不做字号缩放。
        let run_color = if style.link || style.math || style.footnote {
            rgb(theme.blue).into()
        } else if pos < spans_offset {
            rgba(theme.accent_bar).into()
        } else if style.code {
            rgb(theme.green).into()
        } else if style.strike {
            rgb(theme.muted).into()
        } else {
            color
        };
        let background_color = if style.code {
            Some(rgb(theme.code_bg).into())
        } else if style.highlight {
            Some(rgba(theme.highlight_bg).into())
        } else {
            None
        };
        let underline = style.link.then_some(UnderlineStyle {
            color: Some(rgb(theme.blue).into()),
            thickness: px(1.),
            wavy: false,
        });
        let strikethrough = style.strike.then_some(gpui::StrikethroughStyle {
            color: Some(rgb(theme.muted).into()),
            thickness: px(1.5),
        });
        push_runs_with_italic_fallback(
            &mut runs,
            &text[pos..end],
            font,
            run_color,
            background_color,
            underline,
            strikethrough,
            style.code,
            fallback.as_ref(),
        );
        pos = end;
    }
    runs
}

/// 在 IME 组词区间上加下划线（按字节切分已有 run）。
pub(super) fn apply_mark_underline(
    theme: &Theme,
    runs: &mut Vec<TextRun>,
    text: &str,
    mark: &Range<usize>,
    line_start: usize,
) {
    let mark_start = mark.start.saturating_sub(line_start);
    let mark_end = mark.end.saturating_sub(line_start).min(text.len());
    if mark_start >= mark_end || mark_start >= text.len() {
        return;
    }
    let mut result = Vec::new();
    let mut pos = 0usize;
    for run in runs.drain(..) {
        let start = pos;
        let end = pos + run.len;
        pos = end;
        let mut cursor = start;
        while cursor < end {
            let seg_end = if cursor < mark_start {
                end.min(mark_start)
            } else if cursor < mark_end {
                end.min(mark_end)
            } else {
                end
            };
            if seg_end <= cursor {
                break;
            }
            let mut piece = run.clone();
            piece.len = seg_end - cursor;
            if cursor >= mark_start && seg_end <= mark_end {
                piece.underline = Some(UnderlineStyle {
                    color: Some(rgb(theme.blue).into()),
                    thickness: px(2.),
                    wavy: false,
                });
            }
            result.push(piece);
            cursor = seg_end;
        }
        if cursor < end {
            // 组词区间之后剩余部分
            let mut piece = run;
            piece.len = end - cursor;
            result.push(piece);
        }
    }
    *runs = result;
}

/// 块类型的字号（相对基础字号，Typora 比例）。
pub(super) fn block_font_size(kind: &BlockKind, base: Pixels) -> Pixels {
    match kind {
        BlockKind::Heading { level } => {
            base * match level {
                1 => 1.85,
                2 => 1.45,
                3 => 1.22,
                4 => 1.10,
                _ => 1.0,
            }
        }
        _ => base,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use nmd_core::ListMarker;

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

    // ---- 字号量化（缓存键稳定性） ----

    #[test]
    fn math_font_tenths_quantizes_and_floors() {
        assert_eq!(math_font_tenths(px(18.0)), 180);
        assert_eq!(math_font_tenths(px(18.34)), 183);
        assert_eq!(math_font_tenths(px(18.36)), 184);
        // 下限 10：极小字号不能量化成 0（否则缓存键会撞车）
        assert_eq!(math_font_tenths(px(0.5)), 10);
        assert_eq!(math_font_tenths(px(0.0)), 10);
    }

    #[test]
    fn math_cache_key_distinguishes_inline_and_block() {
        let inline = math_cache_key("x", 0x112233, px(18.0), true);
        let block = math_cache_key("x", 0x112233, px(18.0), false);
        assert_ne!(inline, block, "行内与块级必须分开缓存");

        // 颜色不同也不能命中同一条
        let other_color = math_cache_key("x", 0x445566, px(18.0), true);
        assert_ne!(inline, other_color);

        // 同一输入必须稳定命中
        assert_eq!(inline, math_cache_key("x", 0x112233, px(18.0), true));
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
}

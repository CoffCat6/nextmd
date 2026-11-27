//! 表格、数学公式、行内/代码块塑形与样式合并辅助渲染函数。

use super::*;

pub(super) fn theme_of_window(window: &Window, settings: &UiSettings) -> Theme {
    theme_for_mode(settings.theme_mode, window.appearance())
}

pub(super) fn is_fence_line(trimmed: &str) -> bool {
    trimmed.starts_with("```") || trimmed.starts_with("~~~")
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
    let (body_font, mono_font) = fonts;
    if badge.hide_fences {
        paint_code_header_label(
            badge.card_bounds,
            badge.hdr_h,
            &badge.lang,
            theme,
            mono_font,
            window,
            cx,
        );
    }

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

    if show_lang_in_pill {
        badge_bounds
    } else {
        copy_bounds
    }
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
) {
    let label = if lang.is_empty() {
        "代码块".to_string()
    } else {
        lang.to_string()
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
    let _ = shaped.paint(point(card_bounds.left() + px(14.), y), px(16.), window, cx);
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
    let mut bar = fill(
        Bounds::new(point(bounds.origin.x + px(6.), top), size(bar_w, h)),
        bar_color,
    );
    bar.corner_radii = (2.0).into();
    overlays.push(bar);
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
pub(super) fn image_block_display_height(
    src_w: u32,
    src_h: u32,
    avail_width: f32,
    alt: &str,
) -> (f32, f32) {
    let avail = (avail_width - 12.0).max(60.0);
    let scale = (avail / src_w.max(1) as f32)
        .min(320.0 / src_h.max(1) as f32)
        .min(1.0);
    let disp_h = src_h as f32 * scale;
    let caption_h = if alt.trim().is_empty() { 0.0 } else { 20.0 };
    (disp_h, caption_h)
}

/// 渲染图片块（解码图 + 圆角微边框 + Alt 图题，或柔和卡片占位符；返回 `Option<WrappedLine>` 占位文与需要请求加载的键）。
#[allow(clippy::too_many_arguments)]
pub(super) fn prepaint_image_block(
    alt: &str,
    url: &str,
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
            let avail = f32::from(bounds.size.width);
            let avail_inner = (avail - 12.0).max(60.0);
            let scale = (avail_inner / (*src_w).max(1) as f32)
                .min(320.0 / (*src_h).max(1) as f32)
                .min(1.0);
            let disp_w = px(*src_w as f32 * scale);
            let disp_h = px(*src_h as f32 * scale);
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

/// 绘制单行排版文本；代码块单行在卡片右侧边界内裁剪防溢出（编辑器与预览栏共用）。
pub(super) fn paint_clipped_entry(entry: &LineEntry, window: &mut Window, cx: &mut App) {
    let Some(wrapped) = &entry.wrapped else {
        return;
    };
    if matches!(entry.kind, Some(BlockKind::CodeBlock { .. })) {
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

/// 表格单行绘制：底色、网格线、单元格文本（支持双阶段协商列宽、单元格折行、内边距与视口裁剪）。
pub(super) fn paint_table_row(
    row: &TableRowPaint,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
    font_family: &str,
    mono_font: &str,
    font_size: Pixels,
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
    let row_bg = if row.is_header {
        rgb(theme.surface)
    } else {
        rgb(theme.body_bg)
    };
    window.paint_quad(fill(
        Bounds::new(bounds.origin, size(table_w, line_h)),
        row_bg,
    ));

    // 单元格基础字体
    let mut font = gpui::font(font_family.to_string());
    if row.is_header {
        font.weight = gpui::FontWeight(700.);
    }
    let cell_pad = px(8.);
    let cell_font_size = (font_size * 0.92).max(px(13.));
    let cell_line_h = cell_font_size * 1.35;

    let mut current_x = bounds.left();
    for col in 0..columns {
        let col_w = col_widths[col];
        let col_left = current_x;
        current_x += col_w;

        let raw_cell = row.cells.get(col).map(|s| s.as_str()).unwrap_or("");
        let trimmed = raw_cell.trim();
        if trimmed.is_empty() {
            continue;
        }

        let cell_w = (col_w - cell_pad * 2.0).max(px(10.));
        let (spans, cell_text) = if row.is_header {
            let style = InlineStyle {
                bold: true,
                ..Default::default()
            };
            (
                vec![InlineSpan {
                    range: 0..trimmed.len(),
                    style,
                }],
                trimmed.to_string(),
            )
        } else {
            let (_, rendered) = parse_inline(trimmed);
            (rendered.spans.clone(), rendered.text)
        };

        let runs = runs_from_spans(
            theme,
            &cell_text,
            &spans,
            font.clone(),
            rgb(theme.fg).into(),
            0,
            mono_font,
        );

        let shaped_lines = window.text_system().shape_text(
            SharedString::from(cell_text),
            cell_font_size,
            &runs,
            Some(cell_w),
            Some(6),
        );

        if let Ok(lines) = shaped_lines
            && let Some(wrapped) = lines.into_iter().next()
        {
            let alignment = row
                .alignments
                .get(col)
                .copied()
                .unwrap_or(nmd_core::TableAlignment::None);
            let text_align = match alignment {
                nmd_core::TableAlignment::Center => TextAlign::Center,
                nmd_core::TableAlignment::Right => TextAlign::Right,
                _ => TextAlign::Left,
            };
            let cell_clip = Bounds::new(
                point(col_left + px(1.), bounds.top()),
                size((col_w - px(2.)).max(px(0.)), line_h),
            );
            let y_offset = if line_h > cell_line_h * 1.5 {
                px(6.)
            } else {
                ((line_h - cell_line_h) / 2.0).max(px(4.))
            };
            window.with_content_mask(Some(gpui::ContentMask { bounds: cell_clip }), |window| {
                let _ = wrapped.paint(
                    point(col_left + cell_pad, bounds.top() + y_offset),
                    cell_line_h,
                    text_align,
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
pub(super) fn item_prefix(kind: &Option<BlockKind>, is_first_line: bool) -> String {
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
        _ => String::new(),
    }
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
    dark: bool,
    formula: &str,
    raw_line: &str,
    is_first: bool,
    math_cache: &MathCache,
    has_renderer: bool,
    math_requests: &mut Vec<(String, bool)>,
    images: &mut Vec<PaintedImage>,
) -> LineEntry {
    let kind = Some(BlockKind::MathBlock);
    match math_cache.get(&(formula.to_string(), dark)) {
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
                    height: disp_h,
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
            math_requests.push((formula.to_string(), dark));
        }
        _ => {}
    }

    let (display, indent_x) = math_block_display_line(raw_line);
    let (font, color, _) = line_visual(theme, kind.as_ref(), false, base_font.clone(), mono_font);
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

/// 在后台线程池异步光栅化未缓存的公式块。
pub(super) fn spawn_math_requests(
    view_entity: &Entity<BlockPrototype>,
    requests: Vec<(String, bool)>,
    base_size: f32,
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
    for (formula, dark) in requests {
        let key = (formula.clone(), dark);
        if view.math_loading.borrow_mut().insert(key.clone()) {
            let bg = cx.background_executor().clone();
            let view_handle = view_entity.downgrade();
            let renderer = renderer.clone();
            cx.spawn(async move |cx| {
                let decoded = {
                    let f = formula.clone();
                    bg.spawn(async move { renderer(&f, dark, base_size) }).await
                };
                let _ = view_handle.update(cx, |view, cx| {
                    view.math_loading.borrow_mut().remove(&key);
                    view.math_cache.insert(key, decoded);
                    view.image_version += 1;
                    cx.notify();
                });
            })
            .detach();
        }
    }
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
    let runs = [TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    }];
    window
        .text_system()
        .shape_text(SharedString::from(text), font_size, &runs, wrap_width, None)
        .ok()
        .and_then(|lines| lines.into_iter().next())
}

/// 行缩进（像素）。
pub(super) fn block_indent(kind: Option<&BlockKind>, is_source: bool) -> f32 {
    match kind {
        Some(BlockKind::Quote) => 20.,
        Some(BlockKind::CodeBlock { .. }) => 16.,
        Some(BlockKind::MathBlock) => 16.,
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
            (font, rgb(theme.muted).into(), 20.)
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
        if style.italic {
            font.style = gpui::FontStyle::Italic;
        }
        if style.code {
            font.family = mono_font.to_string().into();
        }
        let run_color = if style.link {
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
        runs.push(TextRun {
            len: end - pos,
            font,
            color: run_color,
            background_color: if style.code {
                Some(rgb(theme.code_bg).into())
            } else if style.highlight {
                Some(rgba(theme.highlight_bg).into())
            } else {
                None
            },
            underline: style.link.then_some(UnderlineStyle {
                color: Some(rgb(theme.blue).into()),
                thickness: px(1.),
                wavy: false,
            }),
            strikethrough: style.strike.then_some(gpui::StrikethroughStyle {
                color: Some(rgb(theme.muted).into()),
                thickness: px(1.5),
            }),
        });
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

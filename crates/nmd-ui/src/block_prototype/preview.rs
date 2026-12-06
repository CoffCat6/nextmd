//! 实时分栏只读预览面板（PreviewPane）与预览区表/图/公式辅助。

use super::*;

/// 表格行切分单元格：支持转义管道符 `\|`。
pub(super) fn split_table_cells(line: &str) -> Vec<String> {
    nmd_core::parser::split_table_cells(line)
}

/// 从块类型取表格对齐（非表格返回 None）。
pub(super) fn table_alignments(kind: &Option<BlockKind>) -> Option<&Vec<nmd_core::TableAlignment>> {
    match kind.as_ref()? {
        BlockKind::Table { alignments } => Some(alignments),
        _ => None,
    }
}

/// 解析图片 url 到加载键：绝对路径 / file:// / 相对文档目录 / 工作目录。
pub(super) fn resolve_image_url(url: &str, doc_dir: Option<&Path>) -> String {
    if let Some(rest) = url.strip_prefix("file://") {
        return rest.to_string();
    }
    if Path::new(url).is_absolute() {
        return url.to_string();
    }
    if let Some(dir) = doc_dir {
        return dir.join(url).to_string_lossy().into_owned();
    }
    url.to_string()
}

// ---------------------------------------------------------------------------
// PreviewPane：双栏预览右栏（全文渲染态；源行 1:1 映射，点击跳转）
// ---------------------------------------------------------------------------

pub(super) struct PreviewPane {
    pub(super) view: Entity<BlockPrototype>,
}

pub(super) struct PreviewPrepaintState {
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>,
    overlays: Vec<PaintQuad>,
    table_rows: Vec<TableRowPaint>,
    images: Vec<PaintedImage>,
    checked_task_boxes: Vec<Bounds<Pixels>>,
    code_badges: Vec<CodeCopyBadge>,
    /// 目录块画出的各行（点击命中区在 prepaint 里直接写进 `preview_hit_test`）。
    toc_rows: Vec<TocRowPaint>,
}

impl IntoElement for PreviewPane {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for PreviewPane {
    type RequestLayoutState = ();
    type PrepaintState = PreviewPrepaintState;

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
        // 预览面板独立行高表（图片缩放宽度与编辑区不同）
        let total = self.view.read(cx).preview_total;
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(total).into();
        (window.request_layout(style, [], cx), ())
    }

    #[allow(clippy::needless_range_loop)]
    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let view = self.view.read(cx);
        let mut base_font = window.text_style().font();
        base_font.family = view.settings.body_font.clone().into();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let dark = view.settings.theme_mode.is_dark(window.appearance());
        let theme = theme_for_settings(&view.settings, window.appearance());
        let _ = ensure_italic_fallback(window, &base_font.family, &view.settings.mono_font);
        let _ = syntect_theme_name(dark);
        let width = f32::from(bounds.size.width);
        {
            let stale = (view.preview_sig.3 - width).abs() > 2.0
                || view.preview_sig.0 != view.doc.edit_epoch()
                || (view.preview_sig.1 - view.settings.base_font_size).abs() > 0.01
                || view.preview_sig.2 != view.image_version
                || view.preview_sig.4 != view.settings_gen
                || view.preview_sig.6 != theme.fg
                || view.preview_heights.len() != view.doc.line_count();
            if stale {
                self.view.update(cx, |view, _| {
                    view.sync_preview_heights(view.settings.base_font_size, width, theme.fg);
                });
            }
        }

        // 包成可重复执行的闭包：预览行高表依据的视觉行数只是估算值，若与本帧真实
        // 折行数不符，需要写回校正后立即重排一次（与主编辑区同一机制）。
        let layout_pass = |window: &mut Window, cx: &mut App| {
            let view = self.view.read(cx);
            let doc = &view.doc;
            // 文档级定义索引（参考式链接 / 脚注），与编辑器面板同一份快照
            let defs = doc.defs();
            let defs_sig = defs.render_sig();
            let theme = theme_for_settings(&view.settings, window.appearance());
            let mono_font = view.settings.mono_font.clone();
            let line_height = view.settings.line_height.max(1.0);
            let doc_dir = view
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let image_cache = &view.image_cache;
            let math_cache = &view.math_cache;
            let has_math_renderer = view.math_renderer.is_some();
            let rendered_cache = view.rendered.borrow();
            let code_cache = view.code_runs_cache.borrow();
            let heights = &view.preview_heights;
            let prefix = &view.preview_prefix;
            let counts = &view.preview_counts;

            let mut rendered_updates: Vec<(usize, RenderedEntry)> = Vec::new();
            let mut code_updates: Vec<(CodeRunsKey, Vec<Vec<TextRun>>)> = Vec::new();
            let mut image_requests: Vec<String> = Vec::new();
            let mut math_requests: Vec<MathCacheKey> = Vec::new();

            let mask = window.content_mask().bounds;
            let local_top = f32::from(mask.origin.y - bounds.origin.y);
            let local_bottom = f32::from(mask.bottom() - bounds.origin.y);
            let overscan = (local_bottom - local_top).max(0.0) * 2.0;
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
            let mut checked_task_boxes: Vec<Bounds<Pixels>> = Vec::new();
            let mut code_badges: Vec<CodeCopyBadge> = Vec::new();
            let mut toc_rows: Vec<TocRowPaint> = Vec::new();
            let mut toc_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
            let mut diagram_requests: Vec<DiagramKey> = Vec::new();
            let mut rendered_block: Option<RenderedBlock> = None;
            // 表格双阶段协商列宽缓存（整块一次，行进复用）
            let mut current_table_layout: Option<(usize, Arc<Vec<Pixels>>)> = None;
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
                let font_size = block.as_ref().map_or(base_size, |index| {
                    block_font_size(&doc.block(*index).kind, base_size)
                });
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

                let Some(index) = block else {
                    // 分隔空行
                    entries.push(LineEntry {
                        wrapped: None,
                        origin: point(bounds.origin.x, y),
                        width: bounds.size.width,
                        font_size,
                        row_h,
                        height: px(line_h),
                        kind: None,
                        rendered_row: None,
                    });
                    continue;
                };
                let block_info = doc.block(index);
                let first_line_of_block = doc.line_of(block_info.start);
                let line_in_block = line - first_line_of_block;
                let kind = block_info.kind.clone();

                match &kind {
                    // Mermaid 代码块：画成图（预览栏永远渲染态）
                    BlockKind::CodeBlock { info }
                        if nmd_diagram::is_mermaid(info.as_deref().unwrap_or("")) =>
                    {
                        if line_in_block > 0 {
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
                        match view.diagram_cache.borrow().get(&key) {
                            Some(Ok((image, w, h))) => {
                                let avail = (f32::from(bounds.size.width) - 32.0).max(60.0);
                                let scale = (avail / *w as f32).min(1.0);
                                let disp_w = px(*w as f32 * scale);
                                let disp_h = px(*h as f32 * scale);
                                let origin = point(bounds.origin.x + px(16.), y);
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
                                    kind: Some(kind.clone()),
                                    rendered_row: None,
                                });
                            }
                            Some(Err(err)) => {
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
                                    kind: Some(kind.clone()),
                                    rendered_row: None,
                                });
                            }
                            None => {
                                diagram_requests.push(key);
                                entries.push(LineEntry {
                                    wrapped: None,
                                    origin: point(bounds.origin.x, y),
                                    width: bounds.size.width,
                                    font_size,
                                    row_h,
                                    height: px(line_h),
                                    kind: Some(kind.clone()),
                                    rendered_row: None,
                                });
                            }
                        }
                        continue;
                    }
                    // 目录块：按文档大纲逐行画出标题，点击某一行跳过去
                    BlockKind::Toc => {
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
                            kind: Some(kind.clone()),
                            rendered_row: None,
                        });
                        continue;
                    }
                    // 预览面板展示的是「导出后的正文」：frontmatter 与导出一样整段跳过
                    BlockKind::Frontmatter => {
                        entries.push(hidden_line_entry(
                            point(bounds.origin.x, y),
                            bounds.size.width,
                            font_size,
                            line_height,
                        ));
                        continue;
                    }
                    BlockKind::CodeBlock { info } => {
                        let text = doc.text_slice(line_start..line_end);
                        let last_line_of_block =
                            doc.line_of(block_info.end.saturating_sub(1).max(block_info.start));
                        let hide_fence = (line == first_line_of_block
                            && is_fence_line(text.trim()))
                            || (line == last_line_of_block
                                && line > first_line_of_block
                                && is_fence_line(text.trim()));
                        if !hide_fence {
                            let rev = doc.block_revision(index);
                            let key = (block_info.start, block_info.end, rev, dark);
                            let line_runs = match code_cache.get(&key) {
                                Some(block_runs) => block_runs.get(line_in_block).cloned(),
                                None => {
                                    let block_runs = match &pending_code {
                                        Some((pk, runs)) if *pk == key => Some(runs.clone()),
                                        _ => {
                                            let text = doc.block_text(index);
                                            let all = highlight_code_block(
                                                &text,
                                                info.as_deref(),
                                                dark,
                                                &theme,
                                                &mono_font,
                                            );
                                            pending_code = Some((key, all.clone()));
                                            Some(all)
                                        }
                                    };
                                    block_runs.and_then(|runs| runs.get(line_in_block).cloned())
                                }
                            };
                            wrapped = window
                                .text_system()
                                .shape_text(
                                    SharedString::from(text),
                                    font_size,
                                    &line_runs.unwrap_or_default(),
                                    None, // 代码块不换行
                                    None,
                                )
                                .ok()
                                .and_then(|lines| lines.into_iter().next());
                        }
                    }
                    BlockKind::HtmlBlock | BlockKind::LinkDef => {
                        let text = doc.text_slice(line_start..line_end);
                        let (font, color, indent) = line_visual(
                            &theme,
                            Some(&kind),
                            false,
                            base_font.clone(),
                            &mono_font,
                            0,
                        );
                        let origin = point(bounds.origin.x + px(indent), y);
                        let width = bounds.size.width - px(indent);
                        let runs = vec![TextRun {
                            len: text.len(),
                            font,
                            color,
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
                                Some(width.max(px(40.))),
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
                            kind: Some(kind),
                            rendered_row: None,
                        });
                        continue;
                    }
                    BlockKind::ThematicBreak => {}
                    BlockKind::Table { alignments } => {
                        if line_in_block == 1 {
                            entries.push(hidden_line_entry(
                                point(bounds.origin.x, y),
                                bounds.size.width,
                                font_size,
                                line_height,
                            ));
                            continue;
                        }
                        let col_widths = match &current_table_layout {
                            Some((prev_idx, widths)) if *prev_idx == index => widths.clone(),
                            _ => {
                                let layout = cached_table_layout(
                                    &view.table_layout_cache,
                                    doc,
                                    index,
                                    alignments,
                                    bounds.size.width,
                                    font_size,
                                );
                                let widths = layout.col_widths.clone();
                                current_table_layout = Some((index, widths.clone()));
                                widths
                            }
                        };
                        let text = doc.text_slice(line_start..line_end);
                        table_rows.push(prepaint_table_row(
                            bounds.origin.x,
                            bounds.size.width,
                            y,
                            line_h,
                            &text,
                            line_start,
                            alignments,
                            col_widths,
                            line_in_block == 0,
                            line_in_block,
                            &base_font,
                            &mono_font,
                            font_size,
                            &theme,
                            None,
                            math_cache,
                            has_math_renderer,
                            &mut math_requests,
                            image_cache,
                            doc_dir.as_deref(),
                            &mut image_requests,
                            &mut images,
                            window,
                        ));
                    }
                    BlockKind::Image { alt, url, size } => {
                        if line_in_block == 0 {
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
                        }
                    }
                    BlockKind::MathBlock => {
                        let formula = extract_math_formula(&doc.block_text(index));
                        let raw_line = doc.text_slice(line_start..line_end);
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
                            line_in_block == 0,
                            math_cache,
                            has_math_renderer,
                            &mut math_requests,
                            &mut images,
                        );
                        entries.push(entry);
                        continue;
                    }
                    _ => {
                        // Setext 标题底线行（`===` / `---`）在预览面板隐藏标记
                        if !(matches!(kind, BlockKind::Heading { .. }) && line_in_block > 0) {
                            // 段落/标题/列表/引用：渲染态文本（wrap）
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
                            if let Some(rb) = rendered_block.as_ref()
                                && let Some((
                                    content,
                                    spans,
                                    _line_off,
                                    line_maths,
                                    line_images,
                                    _line_footnotes,
                                )) = rb.lines.get(line_in_block)
                            {
                                let quote_depth = matches!(kind, BlockKind::Quote)
                                    .then(|| {
                                        quote_depth_of_line(&doc.text_slice(line_start..line_end))
                                    })
                                    .unwrap_or(0);
                                let (mut font, color, base_indent) = line_visual(
                                    &theme,
                                    Some(&kind),
                                    false,
                                    base_font.clone(),
                                    &mono_font,
                                    quote_depth,
                                );
                                // 定义列表：术语加粗、定义去掉 `: ` 并缩进
                                let mut content = content.clone();
                                let mut definition_indent = 0.0;
                                let mut definition_bold = false;
                                if let Some((indent_extra, bold, text)) =
                                    definition_line(&Some(kind.clone()), line_in_block, &content)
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
                                    &Some(kind.clone()),
                                    line_in_block == 0,
                                    footnote_number_for(&Some(kind.clone()), &defs),
                                );
                                let prepared = prepare_rendered_line_with_inline_math(
                                    &content,
                                    spans,
                                    line_maths,
                                    line_images,
                                    image_cache,
                                    doc_dir.as_deref(),
                                    &mut image_requests,
                                    None,
                                    prefix_text.len(),
                                    font_size,
                                    &font,
                                    theme.fg,
                                    math_cache,
                                    has_math_renderer,
                                    &mut math_requests,
                                    window,
                                );
                                let full_text = format!("{prefix_text}{}", prepared.content);
                                let runs = runs_from_spans(
                                    &theme,
                                    &full_text,
                                    &prepared.spans,
                                    font,
                                    color,
                                    prefix_text.len(),
                                    &mono_font,
                                );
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
                                    None,
                                );
                                place_inline_images(
                                    prepared.placed_images,
                                    wrapped.as_ref(),
                                    origin,
                                    row_h,
                                    &mut images,
                                );

                                // 任务列表勾选框（首行；按层级缩进对齐）
                                if line_in_block == 0
                                    && let BlockKind::ListItem {
                                        marker: nmd_core::ListMarker::Task { checked, .. },
                                        depth,
                                    } = &kind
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
                                        checked_task_boxes.push(box_bounds);
                                    } else {
                                        let mut q = fill(box_bounds, rgb(theme.surface));
                                        q.corner_radii = (3.0).into();
                                        q.border_widths = (1.5).into();
                                        q.border_color = rgb(theme.overlay).into();
                                        underlays.push(q);
                                    }
                                }

                                entries.push(LineEntry {
                                    wrapped,
                                    origin,
                                    width,
                                    font_size,
                                    row_h,
                                    height: px(line_h),
                                    kind: Some(kind),
                                    rendered_row: None,
                                });
                                continue;
                            }
                        }
                    }
                }

                let indent = if matches!(kind, BlockKind::CodeBlock { .. }) {
                    block_indent(Some(&kind), true, 0, 0.0)
                } else {
                    0.
                };
                entries.push(LineEntry {
                    wrapped,
                    origin: point(bounds.origin.x + px(indent), y),
                    width: (bounds.size.width - px(indent)).max(px(40.)),
                    font_size,
                    row_h,
                    height: px(line_h),
                    kind: Some(kind),
                    rendered_row: None,
                });
            }

            // 预览面板块级图形（代码块底色、引用条、分割线）——仅可视块
            let spans = &view.preview_spans;
            let lo_blk = spans.partition_point(|&(_, last)| last < first_line);
            let hi_blk = spans.partition_point(|&(first, _)| first < last_line);
            // 列表项跨度（内容坐标）：渲染态才画层级竖线
            let mut list_items: Vec<(u8, f32, f32)> = Vec::new();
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
            build_list_container_quads(bounds, &list_items, LINE_GAP * 2.5, &theme, &mut underlays);
            for (index, &(first_line_of_block, last_line_of_block)) in spans
                .iter()
                .enumerate()
                .skip(lo_blk)
                .take(hi_blk.saturating_sub(lo_blk))
            {
                let block = doc.block(index);
                let (top_margin, bottom_margin) = block_vertical_margins(&block.kind);
                let top = bounds.origin.y + px(prefix[first_line_of_block] + top_margin * 0.3);
                let bottom = bounds.origin.y
                    + px(prefix[last_line_of_block] + heights[last_line_of_block]
                        - bottom_margin * 0.3);
                match &block.kind {
                    BlockKind::CodeBlock { info } => {
                        let (card_bounds, hdr_h) = build_code_block_card(
                            bounds,
                            prefix,
                            heights,
                            (first_line_of_block, last_line_of_block),
                            &theme,
                            false,
                            &mut underlays,
                        );
                        if first_line_of_block >= first_line && card_bounds.size.height >= px(24.) {
                            code_badges.push(CodeCopyBadge {
                                card_bounds,
                                hdr_h,
                                lang: info.as_deref().unwrap_or("").trim().to_string(),
                                block_index: index,
                                hide_fences: true,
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
                            false,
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
            }

            if let Some(pending) = pending_code {
                code_updates.push(pending);
            }

            // ---- 行高校正：行高由「视觉行数 × 行距」推导的行，真实折行数必须与
            //      行高表依据的行数一致（预览栏没有活动块，全部按渲染态判定） ----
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
                if !row_count_drives_height(entry.kind.as_ref(), false, at_block_edge) {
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
                checked_task_boxes,
                code_badges,
                first_line,
                rendered_updates,
                code_updates,
                image_requests,
                math_requests,
                row_fixes,
                toc_rows,
                toc_boxes,
                diagram_requests,
            )
        };

        // 估算行数与真实折行数不符：写回并重建预览行高表，随后重排一次（每帧最多两遍）
        let mut pass = 0u8;
        let (
            entries,
            underlays,
            overlays,
            table_rows,
            images,
            checked_task_boxes,
            code_badges,
            base_line,
            rendered_updates,
            code_updates,
            image_requests,
            math_requests,
            _,
            toc_rows,
            toc_boxes,
            diagram_requests,
        ) = loop {
            pass += 1;
            let mut out = layout_pass(window, cx);
            let fixes = std::mem::take(&mut out.12);
            if fixes.is_empty() {
                break out;
            }
            let last_pass = pass >= 2;
            self.view.update(cx, |view, cx| {
                for (line, rows) in fixes {
                    if let Some(count) = view.preview_counts.get_mut(line) {
                        *count = rows;
                    }
                }
                view.counts_gen += 1;
                view.sync_preview_heights(view.settings.base_font_size, width, theme.fg);
                cx.notify();
            });
            if last_pass {
                break out;
            }
        };

        // 写回：渲染/高亮缓存 + 预览行几何 + 图片异步解码（RefCell 写入，无 cx.notify）
        {
            let view = self.view.read(cx);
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
            store_code_cache_updates(view, code_updates);
            let mut pht = view.preview_hit_test.borrow_mut();
            pht.preview_entries = entries
                .iter()
                .map(|entry| (entry.origin, entry.height))
                .collect();
            pht.preview_entries_base = base_line;
            pht.toc_boxes = toc_boxes;
        }
        spawn_image_requests(&self.view, image_requests, cx);
        spawn_math_requests(&self.view, math_requests, cx);
        spawn_diagram_requests(&self.view, diagram_requests, cx);

        PreviewPrepaintState {
            entries,
            underlays,
            overlays,
            table_rows,
            images,
            checked_task_boxes,
            code_badges,
            toc_rows,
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
        let (theme, body_font, mono_font, copied_state, hovered_copy) = {
            let view = self.view.read(cx);
            (
                theme_of_window(window, &view.settings),
                view.settings.body_font.clone(),
                view.settings.mono_font.clone(),
                view.copied_code_block,
                view.hovered_copy_block,
            )
        };
        let _ = ensure_italic_fallback(window, &body_font, &mono_font);
        for quad in prepaint.underlays.drain(..) {
            window.paint_quad(quad);
        }
        for row in &prepaint.table_rows {
            paint_table_row(row, window, cx, &theme);
        }
        for entry in &prepaint.entries {
            paint_clipped_entry(entry, window, cx);
        }
        paint_toc_rows(&prepaint.toc_rows, bounds, window, cx);
        paint_images(&prepaint.images, window, cx);
        paint_task_checkmarks(&prepaint.checked_task_boxes, &body_font, window, cx);
        let mut preview_copy_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
        for badge in &prepaint.code_badges {
            let hit = paint_code_copy_badge(
                badge,
                copied_state,
                hovered_copy,
                &theme,
                (&body_font, &mono_font),
                window,
                cx,
            );
            preview_copy_boxes.push((hit, badge.block_index));
        }
        self.view
            .read(cx)
            .preview_hit_test
            .borrow_mut()
            .preview_code_copy_boxes = preview_copy_boxes;
        for quad in prepaint.overlays.drain(..) {
            window.paint_quad(quad);
        }
    }
}

//! 键鼠事件、剪贴板、文件拖放与文档几何命中测试（单元格 / 数学公式 / 超链接 / 任务复选框）。

use super::*;

impl BlockPrototype {
    pub(super) fn jump_from_preview(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let pht = self.preview_hit_test.borrow();
        if let Some(&(_, block_index)) = pht
            .preview_code_copy_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
        {
            drop(pht);
            self.copy_code_block(block_index, cx);
            window.focus(&self.focus.clone());
            return;
        }
        // 目录块的某一行：点击跳到对应标题
        if let Some(&(_, offset)) = pht
            .toc_boxes
            .iter()
            .rev()
            .find(|(bounds, _)| bounds.contains(&event.position))
        {
            drop(pht);
            self.jump_to_offset(offset, cx);
            window.focus(&self.focus.clone());
            return;
        }
        let Some(index) = find_line_index_by_y(
            pht.preview_entries
                .iter()
                .map(|(origin, height)| (f32::from(origin.y), f32::from(*height))),
            f32::from(event.position.y),
            LINE_GAP * 0.5,
        ) else {
            return;
        };
        let line = pht.preview_entries_base + index;
        drop(pht);
        self.commit_mark();
        self.sel = Selection::collapsed(self.doc.line_start(line.min(self.doc.line_count() - 1)));
        self.sync_col();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn open_recent(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        cx.emit(EditorEvent::OpenPath(path));
    }

    // ---- 剪贴板与文件拖放 ----

    pub(super) fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = commands::selection_text(&self.doc, &self.sel);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub(super) fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let text = commands::selection_text(&self.doc, &self.sel);
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.commit_mark();
        let now = self.now();
        if !self.in_grid_table()
            || !commands::table_backspace(&mut self.doc, &mut self.sel, &mut self.history, now)
        {
            let range = self.sel.range();
            commands::delete_range(&mut self.doc, &mut self.sel, &mut self.history, range, now);
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    pub(super) fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = item.text() {
            // 换行归一（跨平台适配 §3.2）：剪贴板可能带 CRLF，内存统一 LF
            let text = nmd_core::normalize_to_lf(&text);
            // 从网页等处复制的富文本按 Markdown 结构插入；剪贴板里没有 HTML 时用纯文本
            if let Some(markdown) = self.clipboard_html_as_markdown() {
                self.paste_markdown_snippet(&markdown, Some(window), cx);
                return;
            }
            self.commit_mark();
            let now = self.now();
            if !self.in_grid_table()
                || !commands::table_paste(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    &text,
                    now,
                )
            {
                commands::paste(&mut self.doc, &mut self.sel, &mut self.history, &text, now);
            }
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.clamp_sel();
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
            return;
        }
        for entry in item.entries() {
            if let ClipboardEntry::Image(img) = entry {
                self.paste_clipboard_image(img, window, cx);
                return;
            }
        }
    }

    /// 剪贴板里的 HTML 转成 Markdown 后应插入的文字；剪贴板没有 HTML、HTML 里没有
    /// 可转换的结构，或光标在表格、代码块等按原样显示文字的地方时返回 `None`，
    /// 由调用方按纯文本粘贴。
    fn clipboard_html_as_markdown(&self) -> Option<String> {
        html_paste_text(&self.doc, &self.sel, self.source_mode, || {
            nmd_platform::read_clipboard_html()
        })
    }

    pub(super) fn paste_clipboard_image(
        &mut self,
        img: &gpui::Image,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ext = match img.format {
            ImageFormat::Png => "png",
            ImageFormat::Jpeg => "jpg",
            ImageFormat::Webp => "webp",
            ImageFormat::Gif => "gif",
            ImageFormat::Svg => "svg",
            ImageFormat::Bmp => "bmp",
            ImageFormat::Tiff => "tiff",
        };
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let filename = format!("paste-{ts}.{ext}");
        let (target_dir, markdown_url) = match self.path.as_ref().and_then(|p| p.parent()) {
            Some(doc_dir) => (doc_dir.join("assets"), format!("assets/{filename}")),
            None => {
                let dir = std::env::temp_dir().join("nextmd-assets");
                let abs = dir.join(&filename);
                (dir, abs.to_string_lossy().into_owned())
            }
        };
        if let Err(err) = std::fs::create_dir_all(&target_dir) {
            self.set_note(Some(format!("创建图片目录失败：{err}")), cx);
            return;
        }
        let target_path = target_dir.join(&filename);
        if let Err(err) = std::fs::write(&target_path, &img.bytes) {
            self.set_note(Some(format!("保存剪贴板图片失败：{err}")), cx);
            return;
        }
        let snippet = format!("![]({markdown_url})\n");
        self.paste_markdown_snippet(&snippet, Some(window), cx);
    }

    pub(super) fn handle_external_drop(
        &mut self,
        paths: &ExternalPaths,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for path in paths.paths() {
            if path.is_dir() {
                cx.emit(EditorEvent::OpenDirPath(path.clone()));
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "md" | "markdown" | "mdown" | "mdx") {
                cx.emit(EditorEvent::OpenPath(path.clone()));
            } else if matches!(
                ext.as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp"
            ) {
                let url = match self.path.as_ref().and_then(|p| p.parent()) {
                    Some(doc_dir) => path
                        .strip_prefix(doc_dir)
                        .map(|r| r.to_string_lossy().into_owned())
                        .unwrap_or_else(|_| path.to_string_lossy().into_owned()),
                    None => path.to_string_lossy().into_owned(),
                };
                let alt = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let snippet = format!("![{alt}]({url})\n");
                self.paste_markdown_snippet(&snippet, Some(window), cx);
            }
        }
    }

    /// 直输字符（拉丁/数字/标点）；有键位绑定的按键不会走到这里。
    pub(super) fn on_key_down(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.active_menu.is_some()
            || self.active_submenu.is_some()
            || self.active_context_menu.is_some()
        {
            if event.keystroke.key == "escape" {
                if self.active_submenu.is_some() {
                    self.active_submenu = None;
                } else {
                    self.dismiss_overlays();
                }
                cx.stop_propagation();
                cx.notify();
                return;
            }
            self.dismiss_overlays();
            cx.notify();
        }
        let keystroke = &event.keystroke;
        let Some(text) = keystroke.key_char.clone() else {
            return;
        };
        let m = keystroke.modifiers;
        if m.control || m.alt || m.platform || m.function {
            return;
        }
        if text.chars().any(char::is_control) {
            return;
        }
        let now = self.now();
        let effective_text = if text == "|" && self.in_grid_table() {
            "\\|".to_string()
        } else {
            text.clone()
        };
        let trigger_slash = text == "/" && self.can_trigger_slash_at(self.sel.head);
        let slash_at = self.sel.head;
        let trigger_wiki = text == "[" && self.can_trigger_wiki_at(self.sel.head);
        let wiki_at = self.sel.head.saturating_sub(1);
        commands::insert_smart_text(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &effective_text,
            now,
        );
        if trigger_slash {
            self.wiki_menu = None;
            self.slash_menu = Some(SlashMenuState {
                trigger_offset: slash_at,
                selected: 0,
            });
            self.popup_scroll_handle.set_offset(point(px(0.), px(0.)));
        } else if trigger_wiki {
            self.slash_menu = None;
            self.wiki_menu = Some(WikiMenuState {
                trigger_offset: wiki_at,
                selected: 0,
            });
            self.popup_scroll_handle.set_offset(point(px(0.), px(0.)));
        } else {
            self.sync_slash_menu();
            self.sync_wiki_menu();
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.stop_propagation();
        cx.notify();
    }

    // ---- 鼠标 ----

    pub(super) fn table_cell_hit_at(
        &self,
        position: Point<Pixels>,
    ) -> Option<(usize, usize, usize)> {
        let hit = self
            .hit_test
            .borrow()
            .table_cells
            .iter()
            .rev()
            .find(|hit| hit.bounds.contains(&position))
            .cloned()?;
        if let Some(wrapped) = &hit.wrapped
            && hit.src_end > hit.src_start
        {
            let align_shift = if hit.is_active {
                px(0.)
            } else {
                let slack = (hit.cell_w - wrapped.width()).max(px(0.));
                match hit.alignment {
                    nmd_core::TableAlignment::Center => slack * 0.5,
                    nmd_core::TableAlignment::Right => slack,
                    _ => px(0.),
                }
            };
            let local = wrapped
                .closest_index_for_position(
                    point(
                        position.x - hit.text_origin.x - align_shift,
                        position.y - hit.text_origin.y,
                    ),
                    hit.cell_line_h,
                )
                .unwrap_or_else(|idx| idx);
            let mapped = if !hit.is_active && local >= wrapped.len() {
                hit.src_end
            } else {
                (hit.src_start + local).min(hit.src_end)
            };
            return Some((mapped, hit.src_start, hit.src_end));
        }
        Some((hit.offset, hit.src_start, hit.src_end))
    }

    pub(super) fn table_cell_offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        self.table_cell_hit_at(position).map(|(off, _, _)| off)
    }

    pub(super) fn math_hit_at(&self, position: Point<Pixels>) -> Option<(usize, String)> {
        let hit = self
            .hit_test
            .borrow()
            .math_boxes
            .iter()
            .rev()
            .find(|hit| hit.bounds.contains(&position))
            .cloned()?;
        let start = hit.src_range.start.min(self.doc.len_bytes());
        let end = hit.src_range.end.min(self.doc.len_bytes()).max(start);
        if start == end {
            return Some((start, hit.latex));
        }
        let w = f32::from(hit.bounds.size.width).max(1.0);
        let ratio = ((f32::from(position.x - hit.bounds.origin.x)) / w).clamp(0.0, 1.0);
        let text = self.doc.text_slice(start..end);
        let approx = ((text.len() as f32) * ratio).round() as usize;
        let snapped = text
            .char_indices()
            .map(|(i, _)| i)
            .chain(std::iter::once(text.len()))
            .min_by_key(|&i| i.abs_diff(approx))
            .unwrap_or(0);
        Some((start + snapped, hit.latex))
    }

    pub(super) fn current_math_latex(&self) -> Option<String> {
        let head = self.sel.head.min(self.doc.len_bytes());
        let idx = self.doc.block_at(head)?;
        let b = self.doc.block(idx);
        let b_text = self.doc.block_text(idx);
        match b.kind {
            BlockKind::MathBlock => {
                let f = extract_math_formula(&b_text);
                (!f.trim().is_empty()).then_some(f)
            }
            _ => nmd_core::inline::inline_math_at(&b_text, head.saturating_sub(b.start))
                .map(|(_, f)| f),
        }
    }

    pub(super) fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Alt+Click 标题行：切换该节的正文折叠（与大纲面板树折叠联动）
        if event.modifiers.alt
            && let Some(line) = self.hit_line(event.position)
        {
            let line_start = self.doc.line_start(line);
            if let Some(index) = self.doc.block_at(line_start)
                && matches!(self.doc.block(index).kind, BlockKind::Heading { .. })
            {
                let block_start = self.doc.block(index).start;
                self.toggle_fold(block_start, cx);
                window.focus(&self.focus.clone());
                return;
            }
        }
        // 代码块右上角"复制"按钮：一键复制代码主体
        let clicked_code_copy = self
            .hit_test
            .borrow()
            .code_copy_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
            .map(|&(_, block_index)| block_index);
        if let Some(block_index) = clicked_code_copy {
            self.copy_code_block(block_index, cx);
            window.focus(&self.focus.clone());
            return;
        }
        // 图片右下角缩放柄：进入拖拽缩放，不改变选区
        let handle = self
            .hit_test
            .borrow()
            .image_boxes
            .iter()
            .rev()
            .find(|hit| image_handle_bounds(hit.bounds).contains(&event.position))
            .map(|hit| (hit.src_range.clone(), hit.bounds.size));
        if let Some((src_range, bounds)) = handle {
            let start_text = self.doc.text_slice(src_range.clone());
            let natural = match nmd_core::parser::standalone_image(start_text.trim()) {
                Some((_, url, _)) => {
                    let key = crate::block_prototype::preview::resolve_image_url(
                        &url,
                        self.path.as_ref().and_then(|p| p.parent()),
                    );
                    match self.image_cache.get(&key) {
                        Some(Some((_, w, h))) => (*w, *h),
                        _ => (0, 0),
                    }
                }
                None => (0, 0),
            };
            self.image_resize = Some(ImageResize {
                src_range,
                anchor: event.position,
                start: (f32::from(bounds.width), f32::from(bounds.height)),
                natural,
            });
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        // 目录块的某一行：点击跳到对应标题
        let clicked_toc = self
            .hit_test
            .borrow()
            .toc_boxes
            .iter()
            .rev()
            .find(|(bounds, _)| bounds.contains(&event.position))
            .map(|&(_, offset)| offset);
        if let Some(offset) = clicked_toc {
            self.jump_to_offset(offset, cx);
            window.focus(&self.focus.clone());
            return;
        }
        // 脚注上标：点击跳到定义块（双向跳转的另一半见下方定义块编号）
        let clicked_footnote = self
            .hit_test
            .borrow()
            .footnote_boxes
            .iter()
            .rev()
            .find(|b| b.bounds.contains(&event.position))
            .map(|b| b.label.clone());
        if let Some(label) = clicked_footnote {
            if let Some(range) = self.doc.defs().footnote_def(&label).cloned() {
                self.jump_to_offset(range.start, cx);
            } else {
                self.set_note(Some(format!("未找到脚注定义：[^{label}]")), cx);
            }
            window.focus(&self.focus.clone());
            return;
        }
        // 脚注定义块的编号前缀：点击回跳到首次引用处
        let clicked_back = self
            .hit_test
            .borrow()
            .footnote_back_boxes
            .iter()
            .rev()
            .find(|b| b.bounds.contains(&event.position))
            .map(|b| b.label.clone());
        if let Some(label) = clicked_back {
            match self.doc.defs().footnote_first_ref(&label) {
                Some(offset) => self.jump_to_offset(offset, cx),
                None => {
                    self.set_note(Some(format!("脚注 [^{label}] 尚未被引用")), cx);
                }
            }
            window.focus(&self.focus.clone());
            return;
        }
        // 代码块左上角语言标签：点击弹出语言切换菜单
        let clicked_code_lang = self
            .hit_test
            .borrow()
            .code_lang_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
            .map(|&(_, block_index)| block_index);
        if let Some(block_index) = clicked_code_lang {
            self.code_lang_picker = Some((block_index, event.position));
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        // 图片块双击：打开 Lightbox 放大查看
        if event.click_count == 2 {
            let clicked_img = self
                .hit_test
                .borrow()
                .image_boxes
                .iter()
                .rev()
                .find(|hit| hit.bounds.contains(&event.position))
                .cloned();
            if let Some(img_hit) = clicked_img {
                self.open_image_lightbox_by_key(
                    &img_hit.resolved_key,
                    &img_hit.alt,
                    &img_hit.url,
                    cx,
                );
                return;
            }
        }
        // 渲染态任务勾选框：点击即切换（Typora 行为，走事务可撤销）
        let clicked_task = self
            .hit_test
            .borrow()
            .task_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
            .map(|&(_, block_index)| block_index);
        if let Some(block_index) = clicked_task {
            self.toggle_task_box(block_index, cx);
            window.focus(&self.focus.clone());
            return;
        }
        // 渲染态数学公式点击：直接精准定位光标到对应的 LaTeX 源码位置
        if event.click_count == 1
            && !(event.modifiers.control || event.modifiers.platform)
            && let Some((math_offset, _)) = self.math_hit_at(event.position)
        {
            self.commit_mark();
            self.sel = Selection::collapsed(math_offset);
            self.sync_col();
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        // 渲染态表格单元格点击：支持单击定位、拖拽选区、Shift 扩选、双击选词、三击选整格
        if let Some((cell_offset, src_start, src_end)) = self.table_cell_hit_at(event.position) {
            self.clear_stale_ghost();
            self.commit_mark();
            if event.click_count == 2 {
                let start = cursor::word_left(&self.doc, cell_offset).max(src_start);
                let end = cursor::word_right(&self.doc, start).min(src_end);
                self.sel = Selection {
                    anchor: start,
                    head: end,
                };
            } else if event.click_count >= 3 {
                self.sel = Selection {
                    anchor: src_start,
                    head: src_end,
                };
            } else if event.modifiers.shift
                && self.sel.anchor >= src_start
                && self.sel.anchor <= src_end
            {
                self.sel.head = cell_offset;
            } else {
                self.sel = Selection::collapsed(cell_offset);
                self.is_selecting = true;
            }
            self.sync_col();
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        let Some(line) = self.hit_line(event.position) else {
            return;
        };
        let offset = self.offset_at_point_in_line(event.position, line);
        if (event.modifiers.control || event.modifiers.platform)
            && let Some(blk_idx) = self.doc.block_at(offset.min(self.doc.len_bytes()))
        {
            let b = self.doc.block(blk_idx);
            let b_text = self.doc.block_text(blk_idx);
            if let Some(url) = nmd_core::inline::link_url_at_with_defs(
                &b_text,
                offset.saturating_sub(b.start),
                &self.doc.defs(),
            ) {
                cx.emit(EditorEvent::OpenUrl(url));
                return;
            }
        }
        self.clear_stale_ghost();
        self.commit_mark();
        // 双击选词 / 三击选行（Typora/主流编辑器行为）
        if event.click_count == 2 {
            let start = cursor::word_left(&self.doc, offset);
            let end = cursor::word_right(&self.doc, start);
            self.sel = Selection {
                anchor: start,
                head: end,
            };
            self.sync_col();
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        if event.click_count >= 3 {
            self.sel = Selection {
                anchor: self.doc.line_start(line),
                head: self.doc.line_end(line),
            };
            self.sync_col();
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        if event.modifiers.shift {
            self.sel.head = offset;
        } else {
            self.sel = Selection::collapsed(offset);
            self.is_selecting = true;
        }
        self.sync_col();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    /// 切换渲染态任务勾选框：首行 "[ ]" ↔ "[x]" 单字节翻转（走事务）。
    pub(super) fn toggle_task_box(&mut self, block_index: usize, cx: &mut Context<Self>) {
        let block = self.doc.block(block_index);
        let line = self.doc.line_of(block.start);
        let line_start = self.doc.line_start(line);
        let line_end = self.doc.line_end(line);
        let text = self.doc.text_slice(line_start..line_end);
        let Some(bracket_rel) = text
            .find("[ ]")
            .or_else(|| text.find("[x]"))
            .or_else(|| text.find("[X]"))
        else {
            return;
        };
        let pos = line_start + bracket_rel + 1; // '[' 后的状态字节
        let replacement = if text[bracket_rel + 1..].starts_with(['x', 'X']) {
            " "
        } else {
            "x"
        };
        let cursor_before = self.sel;
        let now = self.now();
        commands::replace_range_as(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            pos..pos + 1,
            replacement,
            nmd_engine::CommandKind::Edit,
            now,
        );
        self.sel = cursor_before; // 光标留在原处；仅同步列信息，不强制滚动回旧光标（防勾选远处复选框跳屏）
        self.desired_col = cursor::col_of(&self.doc, self.sel.head);
        self.desired_x = None;
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        cx.notify();
    }

    pub(super) fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // 图片缩放拖拽：只把右下角往外/往里拖，宽高按原图比例
        if let Some(resize) = self.image_resize.clone() {
            let dx = f32::from(event.position.x - resize.anchor.x);
            let dy = f32::from(event.position.y - resize.anchor.y);
            let (start_w, start_h) = resize.start;
            // 取水平与竖直位移里更明显的一个，拖动方向一致
            let delta = if dx.abs() >= dy.abs() {
                dx
            } else {
                dy * start_w / start_h.max(1.0)
            };
            let width = (start_w + delta).max(24.0);
            let (natural_w, natural_h) = resize.natural;
            let size = if natural_w > 0 && natural_h > 0 {
                ImageSize {
                    width: Some((width.round() as u32).max(1)),
                    height: Some(
                        ((width * natural_h as f32 / natural_w as f32).round() as u32).max(1),
                    ),
                }
            } else {
                ImageSize {
                    width: Some((width.round() as u32).max(1)),
                    height: None,
                }
            };
            let line = self.doc.text_slice(resize.src_range.clone());
            let Some(rewritten) = nmd_core::parser::with_image_size(&line, size) else {
                return;
            };
            if rewritten == line {
                return;
            }
            let range = resize.src_range.clone();
            let new_end = range.start + rewritten.len();
            let now = self.now();
            commands::replace_range_as(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                range.clone(),
                &rewritten,
                nmd_engine::CommandKind::Edit,
                now,
            );
            self.image_resize = Some(ImageResize {
                src_range: range.start..new_end,
                ..resize
            });
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            cx.notify();
            return;
        }
        if self.is_selecting {
            if self.in_grid_table()
                && let Some((cs, ce)) =
                    commands::table_cell_editable_bounds(&self.doc, self.sel.anchor)
                && let Some((cell_offset, hit_s, hit_e)) = self.table_cell_hit_at(event.position)
                && hit_s == cs
                && hit_e == ce
            {
                self.sel.head = cell_offset;
                self.sync_col();
                cx.notify();
                return;
            }
            if let Some(line) = self.hit_line(event.position) {
                let mut offset = self.offset_at_point_in_line(event.position, line);
                if self.in_grid_table()
                    && let Some((cs, ce)) =
                        commands::table_cell_editable_bounds(&self.doc, self.sel.anchor)
                {
                    offset = offset.clamp(cs, ce);
                }
                self.sel.head = offset;
                self.sync_col();
                cx.notify();
            }
            return;
        }
        let hovered = self
            .hit_test
            .borrow()
            .code_copy_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
            .map(|&(_, idx)| idx)
            .or_else(|| {
                self.preview_hit_test
                    .borrow()
                    .preview_code_copy_boxes
                    .iter()
                    .rev()
                    .find(|(b, _)| b.contains(&event.position))
                    .map(|&(_, idx)| idx)
            });
        let link = if hovered.is_some() {
            None
        } else {
            self.hit_test_link_at(event.position)
        };
        let math = if hovered.is_some() || link.is_some() {
            None
        } else {
            self.math_hit_at(event.position).map(|(_, latex)| latex)
        };
        if self.hovered_copy_block != hovered
            || self.hovered_link != link
            || self.hovered_math != math
        {
            self.hovered_copy_block = hovered;
            self.hovered_link_preview = link.as_deref().map(|l| self.build_link_preview(l));
            self.hovered_link = link;
            self.hovered_math = math;
            cx.notify();
        }
    }

    pub(super) fn build_link_preview(&self, link: &str) -> String {
        if let Some(target) = link.strip_prefix("wiki:") {
            let stem = target.trim().strip_suffix(".md").unwrap_or(target.trim());
            if let Some(found) = self.workspace_files.iter().find(|p| {
                p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case(stem) || s == stem)
            }) {
                let first_line = std::fs::read_to_string(found)
                    .ok()
                    .and_then(|content| {
                        content
                            .lines()
                            .map(str::trim)
                            .find(|l| !l.is_empty())
                            .map(|l| {
                                l.trim_start_matches('#')
                                    .trim()
                                    .chars()
                                    .take(48)
                                    .collect::<String>()
                            })
                    })
                    .filter(|s| !s.is_empty());
                return match first_line {
                    Some(snippet) => format!("📄 [[{target}]] — {snippet} · Ctrl+点击打开"),
                    None => format!("📄 [[{target}]] · Ctrl+点击打开"),
                };
            }
            return format!("📄 [[{target}]]（新建笔记）· Ctrl+点击创建/打开");
        }
        format!("🔗 {link} · Ctrl+点击在浏览器打开")
    }

    pub(super) fn toggle_code_wrap(&mut self, cx: &mut Context<Self>) {
        self.settings.code_wrap = !self.settings.code_wrap;
        self.settings_gen += 1;
        let msg = if self.settings.code_wrap {
            "代码块自动换行：已开启"
        } else {
            "代码块自动换行：已关闭"
        };
        self.set_note(Some(msg.into()), cx);
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    pub(super) fn set_code_block_lang(
        &mut self,
        block_index: usize,
        lang: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.code_lang_picker = None;
        if block_index >= self.doc.block_count() {
            return;
        }
        let b = self.doc.block(block_index);
        if !matches!(b.kind, BlockKind::CodeBlock { .. }) {
            return;
        }
        let first_line = self.doc.line_of(b.start);
        let ls = self.doc.line_start(first_line);
        let le = self.doc.line_end(first_line);
        let line_text = self.doc.text_slice(ls..le);
        let trimmed = line_text.trim_start();
        let indent_len = line_text.len() - trimmed.len();
        let fence_ch = if trimmed.starts_with("~~~") { '~' } else { '`' };
        let fence_len = trimmed
            .bytes()
            .take_while(|&c| c == fence_ch as u8)
            .count()
            .max(3);
        let fence: String = std::iter::repeat_n(fence_ch, fence_len).collect();
        let new_line = if lang == "text" {
            format!("{}{fence}", &line_text[..indent_len])
        } else {
            format!("{}{fence}{lang}", &line_text[..indent_len])
        };
        if new_line != line_text {
            self.commit_mark();
            let now = self.now();
            commands::replace_range_as(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                ls..le,
                &new_line,
                nmd_engine::CommandKind::Edit,
                now,
            );
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
        }
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn open_image_lightbox_by_key(
        &mut self,
        key: &str,
        alt: &str,
        url: &str,
        cx: &mut Context<Self>,
    ) {
        if let Some(Some((img, w, h))) = self.image_cache.get(key) {
            self.lightbox_image = Some(LightboxImage {
                image: img.clone(),
                url: url.to_string(),
                alt: alt.to_string(),
                src_w: *w,
                src_h: *h,
            });
            cx.notify();
        }
    }

    pub(super) fn hit_test_link_at(&self, position: Point<Pixels>) -> Option<String> {
        let ht = self.hit_test.borrow();
        let entry_idx = ht.entries.iter().position(|entry| {
            entry.height > px(0.)
                && position.y >= entry.origin.y
                && position.y <= entry.origin.y + entry.height
                && position.x >= entry.origin.x
                && position.x <= entry.origin.x + entry.width
        })?;
        let line = ht.entries_base + entry_idx;
        drop(ht);
        let offset = self.offset_at_point_in_line(position, line);
        let blk_idx = self.doc.block_at(offset.min(self.doc.len_bytes()))?;
        let b = self.doc.block(blk_idx);
        let b_text = self.doc.block_text(blk_idx);
        nmd_core::inline::link_url_at_with_defs(
            &b_text,
            offset.saturating_sub(b.start),
            &self.doc.defs(),
        )
    }

    pub(super) fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.image_resize.take().is_some() {
            self.set_note(Some("图片尺寸已改，可用 Ctrl+Z 撤销".into()), cx);
            cx.notify();
        }
        self.is_selecting = false;
        // 标签拖拽结束：清空状态，避免之后单纯移动鼠标继续换位
        self.tab_drag = None;
    }

    pub(super) fn on_editor_right_click(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.active_menu = None;
        self.active_submenu = None;
        if let Some(cell_offset) = self.table_cell_offset_at(event.position) {
            if self.sel.is_collapsed() || !self.sel.range().contains(&cell_offset) {
                self.sel = Selection::collapsed(cell_offset);
                self.sync_col();
            }
        } else if let Some(line) = self.hit_line(event.position) {
            let offset = self.offset_at_point_in_line(event.position, line);
            if self.sel.is_collapsed() || !self.sel.range().contains(&offset) {
                self.sel = Selection::collapsed(offset);
                self.sync_col();
            }
        }
        let math_hit = self.math_hit_at(event.position).map(|(_, l)| l);
        let img_hit = self
            .hit_test
            .borrow()
            .image_boxes
            .iter()
            .rev()
            .find(|hit| hit.bounds.contains(&event.position))
            .map(|h| (h.resolved_key.clone(), h.alt.clone(), h.url.clone()));
        let head = self.sel.head.min(self.doc.len_bytes());
        let cur_blk = self.doc.block_at(head);
        let in_table = matches!(
            cur_blk.map(|i| &self.doc.block(i).kind),
            Some(BlockKind::Table { .. })
        );
        let in_code_block =
            cur_blk.filter(|&i| matches!(self.doc.block(i).kind, BlockKind::CodeBlock { .. }));
        let has_selection = !self.sel.is_collapsed();
        let math_latex = math_hit.or_else(|| self.current_math_latex());
        self.active_context_menu = Some((
            ContextMenuKind::Editor {
                in_table,
                has_selection,
                math_latex,
                in_code_block,
                image_block: img_hit,
            },
            event.position,
        ));
        window.focus(&self.focus.clone());
        cx.notify();
    }

    pub(super) fn hit_line(&self, position: Point<Pixels>) -> Option<usize> {
        let ht = self.hit_test.borrow();
        find_line_index_by_y(
            ht.entries
                .iter()
                .map(|entry| (f32::from(entry.origin.y), f32::from(entry.height))),
            f32::from(position.y),
            LINE_GAP * 0.5,
        )
        .map(|index| ht.entries_base + index)
    }

    /// 点击 → 全局偏移。源码态行按源文本直接换算；渲染态行经
    /// `RenderedRowInfo` 的源偏移映射精确换算（Phase 2-G3，替代旧的
    /// "源行首 + 前缀 + 渲染列" 近似方案，行内标记不再引入漂移）。
    pub(super) fn offset_at_point_in_line(&self, position: Point<Pixels>, line: usize) -> usize {
        let line_start = self.doc.line_start(line);
        let line_len = self.doc.line_end(line) - line_start;
        let ht = self.hit_test.borrow();
        let Some(entry) = line
            .checked_sub(ht.entries_base)
            .and_then(|index| ht.entries.get(index))
        else {
            return line_start;
        };
        let Some(wrapped) = &entry.wrapped else {
            return line_start;
        };
        // wrap 后：视觉行由 y 决定，行内列由 x 决定（行内最近字节边界）
        let local = wrapped
            .closest_index_for_position(
                point(position.x - entry.origin.x, position.y - entry.origin.y),
                px(entry.row_h),
            )
            .unwrap_or_else(|index| index);
        if let Some(row) = &entry.rendered_row {
            if local < row.prefix_len {
                // 前缀（圆点/编号/引用条区）→ 行首
                return line_start;
            }
            let content_index = (local - row.prefix_len).min(row.content_len.saturating_sub(1));
            let source_rel = row.map.get(content_index).map_or(0, |&v| v as usize);
            return (row.block_start + source_rel).min(line_start + line_len);
        }
        line_start + local.min(line_len)
    }
}

/// 根据指针 Y 坐标在渲染行条目序列中定位最匹配的行下标：
/// 1. 优先命中 `[top - half_gap, bottom + half_gap]`；
/// 2. 落在块前 `top_margin`、公式/图片留白或行间间隙时，选取竖直距离最近的有效行，
///    避免回落到 overscan 末行导致点击后突然跳到底部。
pub(super) fn find_line_index_by_y<I>(entries: I, pos_y: f32, half_gap: f32) -> Option<usize>
where
    I: IntoIterator<Item = (f32, f32)>,
{
    let mut best: Option<(usize, f32)> = None;
    for (index, (top, height)) in entries.into_iter().enumerate() {
        if height <= 0.0 {
            continue;
        }
        let bottom = top + height;
        if pos_y >= top - half_gap && pos_y <= bottom + half_gap {
            return Some(index);
        }
        let dist = if pos_y < top {
            top - pos_y
        } else {
            pos_y - bottom
        };
        if best.is_none_or(|(_, best_dist)| dist < best_dist) {
            best = Some((index, dist));
        }
    }
    best.map(|(index, _)| index)
}

/// 剪贴板里的 HTML 转成 Markdown 后应插入的文字。`read_html` 负责读取剪贴板，
/// 只在选区不在按原样显示文字的地方（表格单元格、代码块、数学块、HTML 块、
/// frontmatter）时调用。
///
/// 剪贴板没有 HTML 或 HTML 里没有可转换的结构时返回 `None`，由调用方按纯文本粘贴。
pub(super) fn html_paste_text(
    doc: &Document,
    sel: &Selection,
    source_mode: bool,
    read_html: impl FnOnce() -> Option<String>,
) -> Option<String> {
    let kind = doc.block_kind_at(sel.head.min(doc.len_bytes()));
    let verbatim = matches!(
        kind,
        Some(
            BlockKind::CodeBlock { .. }
                | BlockKind::MathBlock
                | BlockKind::HtmlBlock
                | BlockKind::Frontmatter
        )
    );
    if verbatim || actions::in_grid_table(doc, sel, source_mode) {
        return None;
    }
    let markdown = nmd_core::html_to_markdown(&read_html()?)?;
    let range = sel.range();
    let before = doc.text_slice(doc.line_start(doc.line_of(range.start))..range.start);
    let after = doc.text_slice(range.end..doc.line_end(doc.line_of(range.end)));
    Some(nmd_core::markdown_for_paste(&markdown, &before, &after))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::rc::Rc;

    /// 记录读取次数的剪贴板替身，提供一份带标题的网页片段。
    fn clipboard() -> (Rc<Cell<usize>>, impl Fn() -> Option<String>) {
        let reads = Rc::new(Cell::new(0));
        let counter = Rc::clone(&reads);
        let read = move || {
            counter.set(counter.get() + 1);
            Some("<h2>标题</h2>".to_string())
        };
        (reads, read)
    }

    #[test]
    fn html_paste_converts_and_gives_blocks_their_own_lines() {
        let (reads, read) = clipboard();
        let doc = Document::from_markdown("");
        let at = |text: &str, needle: &str| text.find(needle).unwrap();
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(0), false, read),
            Some("## 标题".to_string())
        );
        assert_eq!(reads.get(), 1);

        // 选区前后的文字各成一段，不与粘贴的块粘连
        let text = "before after";
        let doc = Document::from_markdown(text);
        let (_, read) = clipboard();
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(at(text, "after")), false, read),
            Some("\n\n## 标题\n\n".to_string())
        );
        let (_, read) = clipboard();
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(at(text, "before")), false, read),
            Some("## 标题\n\n".to_string())
        );
        // 替换选区时按选区两端判断
        let (_, read) = clipboard();
        assert_eq!(
            html_paste_text(
                &doc,
                &Selection {
                    anchor: 0,
                    head: 12
                },
                false,
                read
            ),
            Some("## 标题".to_string())
        );
    }

    #[test]
    fn html_paste_keeps_inline_formatting_in_place() {
        let text = "before after";
        let doc = Document::from_markdown(text);
        let html = Some("<b>bold</b> text".to_string());
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(7), false, || html.clone()),
            Some("**bold** text".to_string())
        );
    }

    #[test]
    fn html_paste_falls_back_to_plain_text_where_text_is_shown_verbatim() {
        let code = "```\nabc\n```";
        let math = "$$\nx\n$$";
        let html = "<div>\nabc\n</div>";
        let front = "---\ntitle: t\n---\n\nabc";
        let table = "| a |\n| --- |\n| b |";
        for (text, needle) in [
            (code, "abc"),
            (math, "x"),
            (html, "abc"),
            (front, "title"),
            (table, "b"),
        ] {
            let doc = Document::from_markdown(text);
            let (reads, read) = clipboard();
            assert_eq!(
                html_paste_text(
                    &doc,
                    &Selection::collapsed(text.find(needle).unwrap()),
                    false,
                    read
                ),
                None,
                "{text:?}"
            );
            // 这些位置上根本不去读取剪贴板里的 HTML
            assert_eq!(reads.get(), 0, "{text:?}");
        }
        // 源码模式下表格按普通文字编辑，照常转换
        let doc = Document::from_markdown(table);
        let (reads, read) = clipboard();
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(2), true, read).as_deref(),
            Some("\n\n## 标题\n\n")
        );
        assert_eq!(reads.get(), 1);
    }

    #[test]
    fn html_paste_falls_back_when_clipboard_has_no_usable_html() {
        let doc = Document::from_markdown("");
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(0), false, || None),
            None
        );
        // 只有样式、没有结构：纯文本更准确
        assert_eq!(
            html_paste_text(&doc, &Selection::collapsed(0), false, || {
                Some("<span style=\"color:red\">plain</span>".to_string())
            }),
            None
        );
    }
}

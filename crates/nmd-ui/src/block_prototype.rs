//! M0 W3 —— 块数组渲染原型（M0 最后一个 gate）。
//!
//! 验证目标（计划书 4.4）：文档 = 有序块数组；一个焦点 + 一个
//! InputHandler 路由到"活动块"；光标跨块移动/编辑由 nmd-engine
//! 纯逻辑命令驱动，UI 只负责换算与绘制。
//!
//! 原型范围：段落块（无 Markdown 解析）、单行不换行、无选区。
//! 块类型/解析/事务/虚拟化在 M1 落地。

use std::ops::Range;

use gpui::{
    App, Bounds, Context, CursorStyle, Element, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, PaintQuad, Pixels, Point, Render, ShapedLine,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill,
    point, prelude::*, px, relative, rgb, rgba, size,
};
use nmd_core::Document;
use nmd_engine::{Cursor, commands, cursor};

actions!(
    block_editor,
    [Backspace, Enter, Left, Right, Up, Down, Home, End]
);

// Catppuccin Mocha 子集（M1 由主题系统统一收口）
const BG: u32 = 0x181825;
const SURFACE: u32 = 0x1e1e2e;
const BODY_BG: u32 = 0x313244;
const FG: u32 = 0xcdd6f4;
const MUTED: u32 = 0x9399b2;
const BLUE: u32 = 0x89b4fa;
const GREEN: u32 = 0xa6e3a1;

const LINE_GAP: f32 = 14.;

pub fn ime_backend() -> &'static str {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "Wayland · zwp_text_input_v3"
    } else {
        "X11 · XIM"
    }
}

/// 块数组原型视图。
///
/// 架构要点：整块编辑区只有一个 FocusHandle；IME 组词/提交经
/// `EntityInputHandler` 全部路由到 [`Self::cursor`] 所在的活动块。
/// 光标状态就是引擎的 [`Cursor`]，视图不做第二份坐标状态。
pub struct BlockPrototype {
    doc: Document,
    focus: FocusHandle,
    cursor: Cursor,
    /// 跨块 ↑/↓ 移动时的期望列（字符数，水平移动/输入后刷新）。
    desired_col: usize,
    /// 活动块的 IME 组词区间（块内字节偏移）。
    marked_range: Option<Range<usize>>,
    /// 每块行布局缓存（prepaint/paint 阶段刷新）。
    layouts: Vec<ShapedLine>,
    /// 每块的窗口坐标（prepaint/paint 阶段刷新，供命中测试与候选框定位）。
    block_bounds: Vec<Bounds<Pixels>>,
}

impl BlockPrototype {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            doc: Document::from_lines(&[
                "NextMD 的块级模型：文档是有序的块数组，这里是第 1 块。",
                "光标所在块为编辑态，其余块按渲染态显示 —— 典型 Typora 模式。",
                "↑/↓ 跨块移动并记忆期望列，←/→ 在块边界回绕，试试中文输入。",
                "Enter 拆分块；块首 Backspace 把它并回上一块 —— 都由 nmd-engine 驱动。",
            ]),
            focus: cx.focus_handle(),
            cursor: Cursor::new(0, 0),
            desired_col: 0,
            marked_range: None,
            layouts: Vec::new(),
            block_bounds: Vec::new(),
        }
    }

    // ---- 状态一致性 ----

    /// 水平移动/输入后刷新期望列（↑/↓ 不刷新，这正是"记忆"）。
    fn sync_col(&mut self) {
        self.desired_col = cursor::col_of(&self.doc, self.cursor);
    }

    /// 组词中切走焦点/移动光标时，把 preedit 文本保留为普通文本。
    fn commit_mark(&mut self) {
        self.marked_range = None;
    }

    // ---- 键盘命令（on_action） ----

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor = cursor::left(&self.doc, self.cursor);
        self.sync_col();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor = cursor::right(&self.doc, self.cursor);
        self.sync_col();
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor = cursor::up(&self.doc, self.cursor, self.desired_col);
        cx.notify();
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor = cursor::down(&self.doc, self.cursor, self.desired_col);
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor.offset = 0;
        self.sync_col();
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        self.cursor.offset = self.doc.block_len(self.cursor.block);
        self.sync_col();
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::backspace(&mut self.doc, &mut self.cursor);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::split_block(&mut self.doc, &mut self.cursor);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    /// 直输字符（拉丁/数字/标点）：有键位绑定的按键不会走到这里。
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        commands::insert_text(&mut self.doc, &mut self.cursor, &text);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.stop_propagation();
        cx.notify();
    }

    /// 点击命中：按 y 定位块，再按 x 定位块内偏移（字素边界）。
    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some((block, bounds)) = self.hit_block(event.position) else {
            return;
        };
        let line = self.layouts.get(block);
        let offset = line
            .map(|line| line.closest_index_for_x(event.position.x - bounds.left()))
            .unwrap_or(0)
            .min(self.doc.block_len(block));
        self.commit_mark();
        self.cursor = Cursor::new(block, offset);
        self.sync_col();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    fn hit_block(&self, position: Point<Pixels>) -> Option<(usize, Bounds<Pixels>)> {
        self.block_bounds
            .iter()
            .enumerate()
            .find(|(_, bounds)| position.y >= bounds.top() && position.y <= bounds.bottom())
            .map(|(index, bounds)| (index, *bounds))
    }

    // ---- IME 协议（UTF-16）换算：作用于活动块 ----

    fn active_text(&self) -> &str {
        self.doc.block_text(self.cursor.block)
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.active_text()[..offset]
            .chars()
            .map(char::len_utf16)
            .sum()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in self.active_text().chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        utf8_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }
}

impl Focusable for BlockPrototype {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl EntityInputHandler for BlockPrototype {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        adjusted_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        adjusted_range.replace(self.range_to_utf16(&range));
        Some(self.active_text()[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&(self.cursor.offset..self.cursor.offset)),
            reversed: false,
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, _window: &mut Window, _cx: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.cursor.offset..self.cursor.offset);
        commands::replace_text(&mut self.doc, &mut self.cursor, range, new_text);
        self.marked_range = None;
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(range))
            .or(self.marked_range.clone())
            .unwrap_or(self.cursor.offset..self.cursor.offset);
        commands::replace_text(&mut self.doc, &mut self.cursor, range.clone(), new_text);
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        if let Some(selected) = new_selected_range_utf16 {
            self.cursor.offset = range.start + self.offset_from_utf16(selected.start);
        }
        self.sync_col();
        cx.notify();
    }

    /// 候选框定位：活动块布局 + 活动块窗口坐标。
    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let block_bounds = *self.block_bounds.get(self.cursor.block)?;
        let line = self.layouts.get(self.cursor.block)?;
        Some(Bounds::from_corners(
            point(
                block_bounds.left() + line.x_for_index(range.start),
                block_bounds.top(),
            ),
            point(
                block_bounds.left() + line.x_for_index(range.end),
                block_bounds.bottom(),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let bounds = self.block_bounds.get(self.cursor.block)?.localize(&point)?;
        let line = self.layouts.get(self.cursor.block)?;
        let utf8_index = line.index_for_x(point.x - bounds.x)?;
        Some(self.offset_to_utf16(utf8_index))
    }
}

impl Render for BlockPrototype {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = format!(
            "活动块 {}/{} · 块内偏移 {} B · 期望列 {} 字符",
            self.cursor.block + 1,
            self.doc.block_count(),
            self.cursor.offset,
            self.desired_col
        );

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(BG))
            .text_color(rgb(FG))
            // 顶栏
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .items_center()
                            .child(div().text_lg().child("NextMD · M0 W3 块数组原型"))
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(BODY_BG))
                                    .text_color(rgb(GREEN))
                                    .text_sm()
                                    .child(ime_backend()),
                            ),
                    )
                    .child(
                        div().text_sm().text_color(rgb(MUTED)).child(status),
                    ),
            )
            // 编辑区：一个焦点承载全部块；键盘/鼠标/IME 监听都在这里
            .child(
                div()
                    .key_context("BlockEditor")
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeam)
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::enter))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .line_height(px(30.))
                    .text_size(px(18.))
                    .child(BlocksElement {
                        view: cx.entity(),
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("↑/↓ 跨块（记忆期望列） · ←/→ 块边界回绕 · Enter 拆分块 · 块首 Backspace 合并 · 点击任意块定位光标"),
            )
    }
}

// ---------------------------------------------------------------------------
// BlocksElement：一次性绘制全部块（W3 简化为逐块单行；M1 块渲染器拆分 + 虚拟化）
// ---------------------------------------------------------------------------

struct BlocksElement {
    view: Entity<BlockPrototype>,
}

struct PrepaintState {
    lines: Vec<ShapedLine>,
    block_bounds: Vec<Bounds<Pixels>>,
    cursor: Option<PaintQuad>,
    accent: Option<PaintQuad>,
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
        let count = self.view.read(cx).doc.block_count();
        let line_height = window.line_height();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height =
            px(count as f32 * (f32::from(line_height) + LINE_GAP)).into();
        (window.request_layout(style, [], cx), ())
    }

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
        let count = view.doc.block_count();
        let active = view.cursor.block;
        let marked_range = view.marked_range.clone();
        let focused = view.focus.is_focused(window);
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let line_height = window.line_height();

        let mut lines = Vec::with_capacity(count);
        let mut block_bounds = Vec::with_capacity(count);
        for index in 0..count {
            let text = view.doc.block_text(index);

            let base = TextRun {
                len: text.len(),
                font: style.font(),
                color: if index == active {
                    rgb(FG).into()
                } else {
                    rgb(MUTED).into()
                },
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            // 组词区间画下划线（仅活动块；len 为字节长度，与区间一致）
            let runs = if index == active
                && let Some(marked) = marked_range.as_ref()
            {
                vec![
                    TextRun {
                        len: marked.start,
                        ..base.clone()
                    },
                    TextRun {
                        len: marked.end - marked.start,
                        underline: Some(UnderlineStyle {
                            color: Some(rgb(BLUE).into()),
                            thickness: px(2.),
                            wavy: false,
                        }),
                        ..base.clone()
                    },
                    TextRun {
                        len: text.len().saturating_sub(marked.end),
                        ..base
                    },
                ]
                .into_iter()
                .filter(|run| run.len > 0)
                .collect()
            } else {
                vec![base]
            };

            lines.push(
                window
                    .text_system()
                    .shape_line(SharedString::from(text.to_owned()), font_size, &runs, None),
            );
            block_bounds.push(Bounds::new(
                point(
                    bounds.origin.x,
                    bounds.origin.y + px(index as f32 * (f32::from(line_height) + LINE_GAP)),
                ),
                size(bounds.size.width, line_height),
            ));
        }

        // 活动块左侧强调条 + 光标
        let active_bounds = block_bounds[active];
        let accent = Some(fill(
            Bounds::new(
                point(active_bounds.left() - px(10.), active_bounds.top()),
                size(px(2.), line_height),
            ),
            rgba(0x89b4fa60),
        ));
        let cursor = focused.then(|| {
            let x = lines[active].x_for_index(view.cursor.offset);
            fill(
                Bounds::new(
                    point(active_bounds.left() + x, active_bounds.top()),
                    size(px(2.), line_height),
                ),
                rgb(BLUE),
            )
        });

        PrepaintState {
            lines,
            block_bounds,
            cursor,
            accent,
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
        let focus_handle = self.view.read(cx).focus.clone();
        // 注册输入处理器：IME 事件路由到活动块（W2 沙盒单块情形的推广）
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        if let Some(accent) = prepaint.accent.take() {
            window.paint_quad(accent);
        }
        let line_height = window.line_height();
        for (line, block_bounds) in prepaint.lines.iter().zip(prepaint.block_bounds.iter()) {
            line.paint(block_bounds.origin, line_height, window, cx).unwrap();
        }
        if let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }

        // 刷新布局/坐标缓存（命中测试与候选框定位用）
        let lines = std::mem::take(&mut prepaint.lines);
        let block_bounds = std::mem::take(&mut prepaint.block_bounds);
        self.view.update(cx, |view, _cx| {
            view.layouts = lines;
            view.block_bounds = block_bounds;
        });
    }
}

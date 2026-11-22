//! M1 块编辑器视图（W6-8：选区 + 键盘命令状态机接入）。
//!
//! 文档迁移到 nmd-core 的 Rope + 块映射模型后，本视图为 **行级渲染**：
//! 每行按所属块的类型取样式（标题字号/加粗、引用缩进斜体、代码块等宽
//! 底色、分割线绘制横线），选区/光标/IME 全部工作在全局坐标上；IME 的
//! 文本域是活动块（W2 沙盒方案在块模型上的推广）。
//!
//! 编辑命令全部经 nmd-engine（含事务记录）：选区移动、词级移动、
//! 鼠标拖选、剪贴板、列表/引用自动续项、Ctrl+Z/Y 撤销重做。

use std::ops::Range;

use gpui::{
    point, px, relative, rgba, size, App, Bounds, ClipboardItem, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    GlobalElementId, InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine, SharedString,
    Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, prelude::*, rgb,
};
use nmd_core::{BlockKind, Document};
use nmd_engine::{History, Selection, commands, cursor};

actions!(
    block_editor,
    [
        Backspace, DeleteForward, Enter, Left, Right, Up, Down, Home, End,
        WordLeft, WordRight, SelectLeft, SelectRight, SelectUp, SelectDown,
        SelectHome, SelectEnd, SelectWordLeft, SelectWordRight, SelectAll,
        Copy, Cut, Paste, Undo, Redo,
    ]
);

// Catppuccin Mocha 子集（M1 后半由主题系统统一收口）
const BG: u32 = 0x181825;
const SURFACE: u32 = 0x1e1e2e;
const BODY_BG: u32 = 0x313244;
const FG: u32 = 0xcdd6f4;
const MUTED: u32 = 0x9399b2;
const BLUE: u32 = 0x89b4fa;
const GREEN: u32 = 0xa6e3a1;
const OVERLAY: u32 = 0x6c7086;
const SELECTION: u32 = 0x89b4fa30;

const LINE_GAP: f32 = 10.;
/// 代码块等宽字体（中英混排；M2 设置面板可配）
const MONO_FONT: &str = "Maple Mono NF CN";

pub fn ime_backend() -> &'static str {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "Wayland · zwp_text_input_v3"
    } else {
        "X11 · XIM"
    }
}

/// 块编辑器视图。
///
/// 状态不变量：选区两端都是全文 Rope 上的全局字节偏移（字符边界），
/// 块结构由文档派生，视图不持有第二份坐标系统。
pub struct BlockPrototype {
    doc: Document,
    history: History,
    focus: FocusHandle,
    sel: Selection,
    /// ↑/↓ 跨行时的期望列（字符数；水平移动/输入后刷新）。
    desired_col: usize,
    /// IME 组词区间（全局字节偏移）。
    marked_range: Option<Range<usize>>,
    /// 鼠标拖选中。
    is_selecting: bool,
    /// 每行布局缓存（prepaint/paint 阶段刷新，按全文行号索引）。
    entries: Vec<LineEntry>,
}

/// 一行的布局与绘制信息。
struct LineEntry {
    shaped: Option<ShapedLine>,
    /// 文本绘制起点（含类型缩进）。
    origin: Point<Pixels>,
    /// 可用宽度（总宽 - 缩进）。
    width: Pixels,
    font_size: Pixels,
}

impl BlockPrototype {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            doc: Document::from_markdown(
                "# 树莓派烘焙手记\n\n周末试了冷萃版司康，比上周的曲奇成功。\n\n- 面团冷藏 30 分钟\n- [ ] 预热烤箱到 200°C\n\n> 烘焙的关键是耐心，其次才是配方。\n\n```rust\nlet oven = Oven::preheat(200);\n```\n\n---\n\n接下来试试磅蛋糕。",
            ),
            history: History::new(),
            focus: cx.focus_handle(),
            sel: Selection::collapsed(0),
            desired_col: 0,
            marked_range: None,
            is_selecting: false,
            entries: Vec::new(),
        }
    }

    // ---- 状态一致性 ----

    fn sync_col(&mut self) {
        self.desired_col = cursor::col_of(&self.doc, self.sel.head);
    }

    /// 组词中移动光标时，preedit 文本保留为普通文本。
    fn commit_mark(&mut self) {
        self.marked_range = None;
    }

    fn clamp_sel(&mut self) {
        let len = self.doc.len_bytes();
        self.sel.anchor = self.sel.anchor.min(len);
        self.sel.head = self.sel.head.min(len);
    }

    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }

    // ---- 移动 ----

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_left(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_right(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_up(&self.doc, &mut self.sel, self.desired_col, false);
        cx.notify();
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_down(&self.doc, &mut self.sel, self.desired_col, false);
        cx.notify();
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_home(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_end(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_word_left(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_word_right(&self.doc, &mut self.sel, false);
        self.sync_col();
        cx.notify();
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_left(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_right(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_up(&self.doc, &mut self.sel, self.desired_col, true);
        cx.notify();
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_down(&self.doc, &mut self.sel, self.desired_col, true);
        cx.notify();
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_home(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_end(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_word_left(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_word_right(&self.doc, &mut self.sel, true);
        self.sync_col();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        commands::select_all(&self.doc, &mut self.sel);
        cx.notify();
    }

    // ---- 编辑 ----

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::backspace(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn delete_forward(&mut self, _: &DeleteForward, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::enter(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.commit_mark();
            self.sel = Selection::collapsed(anchor);
            self.clamp_sel();
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.redo(&mut self.doc) {
            self.commit_mark();
            self.sel = Selection::collapsed(anchor);
            self.clamp_sel();
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    // ---- 剪贴板 ----

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let text = commands::selection_text(&self.doc, &self.sel);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let text = commands::selection_text(&self.doc, &self.sel);
        if text.is_empty() {
            return;
        }
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.commit_mark();
        let range = self.sel.range();
        let now = self.now();
        commands::delete_range(&mut self.doc, &mut self.sel, &mut self.history, range, now);
        self.sync_col();
        cx.notify();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) else {
            return;
        };
        self.commit_mark();
        let now = self.now();
        commands::paste(&mut self.doc, &mut self.sel, &mut self.history, &text, now);
        self.clamp_sel();
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    /// 直输字符（拉丁/数字/标点）；有键位绑定的按键不会走到这里。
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
        let now = self.now();
        commands::insert_text(&mut self.doc, &mut self.sel, &mut self.history, &text, now);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.stop_propagation();
        cx.notify();
    }

    // ---- 鼠标 ----

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.hit_line(event.position) else {
            return;
        };
        let offset = self.offset_at_point_in_line(event.position, line);
        self.commit_mark();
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

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        if let Some(line) = self.hit_line(event.position) {
            self.sel.head = self.offset_at_point_in_line(event.position, line);
            self.sync_col();
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn hit_line(&self, position: Point<Pixels>) -> Option<usize> {
        self.entries
            .iter()
            .position(|entry| {
                position.y >= entry.origin.y - px(LINE_GAP / 2.)
                    && position.y
                        <= entry.origin.y + line_height_of(entry.font_size) + px(LINE_GAP / 2.)
            })
            .or(if self.entries.is_empty() {
                None
            } else if position.y < self.entries[0].origin.y {
                Some(0)
            } else {
                Some(self.entries.len() - 1)
            })
    }

    fn offset_at_point_in_line(&self, position: Point<Pixels>, line: usize) -> usize {
        let line_start = self.doc.line_start(line);
        let Some(entry) = self.entries.get(line) else {
            return line_start;
        };
        let Some(shaped) = &entry.shaped else {
            return line_start;
        };
        let local = shaped.closest_index_for_x(position.x - entry.origin.x);
        line_start + local
    }

    // ---- IME 协议（UTF-16）：文本域 = 活动块 ----

    /// IME 文本域：(基准全局偏移, 域文本)。光标在块内时域为该块，
    /// 在空行（分隔区）时域为空文本、基准即光标位置。
    fn ime_domain(&self) -> (usize, String) {
        match self.doc.block_at(self.sel.head) {
            Some(index) => {
                let base = self.doc.block(index).start;
                (base, self.doc.block_text(index))
            }
            None => (self.sel.head, String::new()),
        }
    }

    /// 域内 UTF-16 偏移 → 全局字节偏移。
    fn offset_from_utf16(&self, base: usize, text: &str, utf16: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;
        for ch in text.chars() {
            if utf16_count >= utf16 {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }
        base + utf8_offset
    }

    /// 全局字节偏移 → 域内 UTF-16 偏移（越界钳到域末）。
    fn offset_to_utf16(&self, base: usize, text: &str, offset: usize) -> usize {
        let offset = offset.min(base + text.len());
        text[..offset - base].chars().map(char::len_utf16).sum()
    }

    fn range_to_utf16(&self, base: usize, text: &str, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(base, text, range.start)
            ..self.offset_to_utf16(base, text, range.end)
    }

    fn range_from_utf16(
        &self,
        base: usize,
        text: &str,
        range_utf16: &Range<usize>,
    ) -> Range<usize> {
        self.offset_from_utf16(base, text, range_utf16.start)
            ..self.offset_from_utf16(base, text, range_utf16.end)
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
        let (base, text) = self.ime_domain();
        let range = self.range_from_utf16(base, &text, &range_utf16);
        adjusted_range.replace(self.range_to_utf16(base, &text, &range));
        Some(text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (base, text) = self.ime_domain();
        let range = self.sel.range();
        let local = self.range_to_utf16(base, &text, &range);
        Some(UTF16Selection {
            range: local,
            reversed: self.sel.is_reversed(),
        })
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        let (base, text) = self.ime_domain();
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(base, &text, range))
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
        let (base, text) = self.ime_domain();
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(base, &text, range))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        self.commit_mark();
        let now = self.now();
        commands::replace_range(&mut self.doc, &mut self.sel, &mut self.history, range, new_text, now);
        self.clamp_sel();
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (base, text) = self.ime_domain();
        let range = range_utf16
            .as_ref()
            .map(|range| self.range_from_utf16(base, &text, range))
            .or(self.marked_range.clone())
            .unwrap_or_else(|| self.sel.range());
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            range.clone(),
            new_text,
            now,
        );
        self.marked_range = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        if let Some(selected) = new_selected_range_utf16 {
            self.sel.head = range.start + self.offset_from_utf16(base, &text, selected.start);
            self.clamp_sel();
        }
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    /// 候选框定位：全局区间映射到行布局的窗口矩形。
    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (base, text) = self.ime_domain();
        let range = self.range_from_utf16(base, &text, &range_utf16);
        let start_line = self.doc.line_of(range.start.min(self.doc.len_bytes()));
        let end_line = self
            .doc
            .line_of(range.end.saturating_sub(1).min(self.doc.len_bytes()));
        let entry0 = self.entries.get(start_line)?;
        let entry1 = self.entries.get(end_line)?;
        let shaped0 = entry0.shaped.as_ref()?;
        let x0 = shaped0.x_for_index(range.start - self.doc.line_start(start_line));
        let x1 = if start_line == end_line {
            shaped0.x_for_index(range.end - self.doc.line_start(start_line))
        } else {
            entry1
                .shaped
                .as_ref()
                .map_or(px(f32::from(entry1.width)), |shaped| {
                    shaped.x_for_index(range.end - self.doc.line_start(end_line))
                })
        };
        Some(Bounds::from_corners(
            point(entry0.origin.x + x0, entry0.origin.y),
            point(
                entry1.origin.x + x1,
                entry1.origin.y + line_height_of(entry1.font_size),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let line = self.hit_line(point)?;
        let (base, text) = self.ime_domain();
        let offset = self
            .offset_at_point_in_line(point, line)
            .clamp(base, base + text.len());
        Some(self.offset_to_utf16(base, &text, offset))
    }
}

impl Render for BlockPrototype {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let selection_len = self.sel.range().count();
        let status = if self.sel.is_empty() {
            format!(
                "行 {}/{} · 列 {} · 块 {}/{}",
                line + 1,
                self.doc.line_count(),
                self.desired_col,
                self.doc.block_at(self.sel.head).map_or(0, |b| b + 1),
                self.doc.block_count(),
            )
        } else {
            format!(
                "行 {}/{} · 已选 {selection_len} 字符 · 块 {}/{}",
                line + 1,
                self.doc.line_count(),
                self.doc.block_at(self.sel.head).map_or(0, |b| b + 1),
                self.doc.block_count(),
            )
        };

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
                            .child(div().text_lg().child("NextMD · M1 块编辑器"))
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
                    .child(div().text_sm().text_color(rgb(MUTED)).child(status)),
            )
            // 编辑区
            .child(
                div()
                    .key_context("BlockEditor")
                    .track_focus(&self.focus)
                    .cursor(CursorStyle::IBeam)
                    .on_action(cx.listener(Self::backspace))
                    .on_action(cx.listener(Self::delete_forward))
                    .on_action(cx.listener(Self::enter))
                    .on_action(cx.listener(Self::left))
                    .on_action(cx.listener(Self::right))
                    .on_action(cx.listener(Self::up))
                    .on_action(cx.listener(Self::down))
                    .on_action(cx.listener(Self::home))
                    .on_action(cx.listener(Self::end))
                    .on_action(cx.listener(Self::word_left))
                    .on_action(cx.listener(Self::word_right))
                    .on_action(cx.listener(Self::select_left))
                    .on_action(cx.listener(Self::select_right))
                    .on_action(cx.listener(Self::select_up))
                    .on_action(cx.listener(Self::select_down))
                    .on_action(cx.listener(Self::select_home))
                    .on_action(cx.listener(Self::select_end))
                    .on_action(cx.listener(Self::select_word_left))
                    .on_action(cx.listener(Self::select_word_right))
                    .on_action(cx.listener(Self::select_all))
                    .on_action(cx.listener(Self::copy))
                    .on_action(cx.listener(Self::cut))
                    .on_action(cx.listener(Self::paste))
                    .on_action(cx.listener(Self::undo))
                    .on_action(cx.listener(Self::redo))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(SURFACE))
                    .text_size(px(18.))
                    .child(BlocksElement {
                        view: cx.entity(),
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(MUTED))
                    .child("Shift+方向键选区 · Ctrl+←/→ 词级移动 · 拖拽选择 · 列表/引用自动续项（空项 Enter 退出） · Ctrl+C/X/V · Ctrl+Z/Y"),
            )
    }
}

// ---------------------------------------------------------------------------
// BlocksElement：行级渲染（每行按所属块类型取样式）
// ---------------------------------------------------------------------------

struct BlocksElement {
    view: Entity<BlockPrototype>,
}

struct PrepaintState {
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>, // 代码块底色 / 选区（先画）
    overlays: Vec<PaintQuad>,  // 分割线 / 引用条 / 强调条 / 光标（后画）
}

fn line_height_of(font_size: Pixels) -> Pixels {
    font_size * 1.45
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
        // 高度按行数与行高估算（与 prepaint 的实际布局一致）
        let view = self.view.read(cx);
        let count = view.doc.line_count();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let total: f32 = (0..count)
            .map(|line| {
                let ls = view.doc.line_start(line);
                f32::from(view.doc.block_at(ls).map_or(base_size, |index| {
                    block_font_size(&view.doc.block(index).kind, base_size)
                })) * 1.45
                    + LINE_GAP
            })
            .sum();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(total).into();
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
        let doc = &view.doc;
        let base_font = window.text_style().font();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let active_block = doc.block_at(view.sel.head.min(doc.len_bytes()));
        let marked_range = view.marked_range.clone();
        let selection = view.sel.range();
        let focused = view.focus.is_focused(window);

        // 第一遍：逐行布局（文本 + 类型缩进/字号/颜色）
        let mut entries = Vec::with_capacity(doc.line_count());
        let mut y = bounds.origin.y;
        for line in 0..doc.line_count() {
            let line_start = doc.line_start(line);
            let line_end = doc.line_end(line);
            let block = doc.block_at(line_start);

            let kind = block.map(|index| doc.block(index).kind.clone());
            let is_active = block.is_some() && block == active_block;

            let text = doc.text_slice(line_start..line_end);
            let font_size = kind
                .as_ref()
                .map_or(base_size, |kind| block_font_size(kind, base_size));
            let (font, color, indent) = line_visual(kind.as_ref(), is_active, base_font.clone());

            let line_h = line_height_of(font_size);
            let origin = point(bounds.origin.x + px(indent), y);
            let width = bounds.size.width - px(indent);

            let shaped = if matches!(kind.as_ref(), Some(BlockKind::ThematicBreak)) {
                None
            } else {
                let runs = line_runs(&text, font, color, marked_range.as_ref(), line_start);
                Some(window.text_system().shape_line(
                    SharedString::from(text.clone()),
                    font_size,
                    &runs,
                    None,
                ))
            };

            entries.push(LineEntry {
                shaped,
                origin,
                width,
                font_size,
            });
            y += line_h + px(LINE_GAP);
        }

        // 第二遍：块级图形（代码块底色、引用条、分割线、活动块强调条）
        let mut underlays = Vec::new();
        let mut overlays = Vec::new();
        for (index, block) in doc.blocks().iter().enumerate() {
            let first_line = doc.line_of(block.start);
            let last_line = doc.line_of(block.end.saturating_sub(1).max(block.start));
            let (Some(first), Some(last)) = (entries.get(first_line), entries.get(last_line))
            else {
                continue;
            };
            let top = first.origin.y;
            let bottom = last.origin.y + line_height_of(last.font_size);
            match &block.kind {
                BlockKind::CodeBlock { .. } => underlays.push(fill(
                    Bounds::new(
                        point(bounds.origin.x, top),
                        size(bounds.size.width, bottom - top),
                    ),
                    rgb(0x11111b),
                )),
                BlockKind::Quote => overlays.push(fill(
                    Bounds::new(
                        point(bounds.origin.x + px(6.), top),
                        size(px(2.), bottom - top),
                    ),
                    rgba(0x6c708680),
                )),
                BlockKind::ThematicBreak => overlays.push(fill(
                    Bounds::new(
                        point(
                            bounds.origin.x + px(4.),
                            top + line_height_of(first.font_size) / 2.,
                        ),
                        size(bounds.size.width - px(8.), px(1.)),
                    ),
                    rgb(OVERLAY),
                )),
                _ => {}
            }
            if Some(index) == active_block {
                overlays.push(fill(
                    Bounds::new(
                        point(bounds.origin.x - px(8.), top),
                        size(px(2.), bottom - top),
                    ),
                    rgba(0x89b4fa60),
                ));
            }
        }

        // 选区高亮：逐行求交集
        if !selection.is_empty() {
            for (line, entry) in entries.iter().enumerate() {
                let ls = doc.line_start(line);
                let le = ls + entry.shaped.as_ref().map_or(0, |shaped| shaped.len());
                let start = selection.start.max(ls);
                let end = selection.end.min(le);
                if start >= end {
                    continue;
                }
                let Some(shaped) = &entry.shaped else {
                    continue;
                };
                let x0 = if start == ls {
                    px(0.)
                } else {
                    shaped.x_for_index(start - ls)
                };
                let x1 = if end == le {
                    f32::from(entry.width)
                } else {
                    f32::from(shaped.x_for_index(end - ls))
                };
                if x1 <= f32::from(x0) {
                    continue;
                }
                underlays.push(fill(
                    Bounds::new(
                        point(entry.origin.x + x0, entry.origin.y),
                        size(
                            px(x1 - f32::from(x0)),
                            line_height_of(entry.font_size),
                        ),
                    ),
                    rgb(SELECTION),
                ));
            }
        }

        // 光标
        if focused
            && view.sel.is_empty()
            && let Some(entry) = entries.get(doc.line_of(view.sel.head.min(doc.len_bytes())))
        {
            let cursor_line = doc.line_of(view.sel.head.min(doc.len_bytes()));
            let local = view.sel.head - doc.line_start(cursor_line);
            let x = entry
                .shaped
                .as_ref()
                .map_or(px(0.), |shaped| shaped.x_for_index(local));
            overlays.push(fill(
                Bounds::new(
                    point(entry.origin.x + x, entry.origin.y),
                    size(px(2.), line_height_of(entry.font_size)),
                ),
                rgb(BLUE),
            ));
        }

        PrepaintState {
            entries,
            underlays,
            overlays,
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
        // 注册输入处理器：IME 事件路由到活动块
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.view.clone()),
            cx,
        );

        for quad in prepaint.underlays.drain(..) {
            window.paint_quad(quad);
        }
        for entry in &prepaint.entries {
            if let Some(shaped) = &entry.shaped {
                shaped
                    .paint(entry.origin, line_height_of(entry.font_size), window, cx)
                    .unwrap();
            }
        }
        for quad in prepaint.overlays.drain(..) {
            window.paint_quad(quad);
        }

        // 刷新缓存（命中测试 / 候选框定位 / 点击定位用）
        let entries = std::mem::take(&mut prepaint.entries);
        self.view.update(cx, |view, _cx| {
            view.entries = entries;
        });
    }
}

/// 块类型的字号（相对基础字号）。
fn block_font_size(kind: &BlockKind, base: Pixels) -> Pixels {
    match kind {
        BlockKind::Heading { level } => base
            * match level {
                1 => 1.45,
                2 => 1.28,
                3 => 1.12,
                _ => 1.0,
            },
        _ => base,
    }
}

/// 行的视觉样式：字体、颜色、缩进（块级图形由第二遍统一绘制）。
#[allow(clippy::type_complexity)]
fn line_visual(
    kind: Option<&BlockKind>,
    is_active: bool,
    base_font: gpui::Font,
) -> (gpui::Font, gpui::Hsla, f32) {
    let color = if is_active {
        rgb(FG).into()
    } else {
        rgb(MUTED).into()
    };
    match kind {
        Some(BlockKind::Heading { .. }) => {
            let mut font = base_font;
            font.weight = gpui::FontWeight(700.);
            (font, rgb(FG).into(), 0.)
        }
        Some(BlockKind::Quote) => {
            let mut font = base_font;
            font.style = gpui::FontStyle::Italic;
            (font, rgb(MUTED).into(), 20.)
        }
        Some(BlockKind::CodeBlock { .. }) => {
            let mut font = base_font;
            font.family = MONO_FONT.into();
            (font, rgb(GREEN).into(), 12.)
        }
        Some(BlockKind::ListItem(_)) => (base_font, color, 16.),
        _ => (base_font, color, 0.),
    }
}

/// 构造一行的 TextRun 序列（组词区间加下划线）。
fn line_runs(
    text: &str,
    font: gpui::Font,
    color: gpui::Hsla,
    marked_range: Option<&Range<usize>>,
    line_start: usize,
) -> Vec<TextRun> {
    let base = TextRun {
        len: text.len(),
        font,
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let Some(marked) = marked_range else {
        return vec![base];
    };
    // 组词区间与本行的交集（全局字节 → 行内字节）
    let line_end = line_start + text.len();
    let mark_start = marked.start.clamp(line_start, line_end) - line_start;
    let mark_end = marked.end.clamp(line_start, line_end) - line_start;
    if mark_start >= mark_end {
        return vec![base];
    }
    vec![
        TextRun {
            len: mark_start,
            ..base.clone()
        },
        TextRun {
            len: mark_end - mark_start,
            underline: Some(UnderlineStyle {
                color: Some(rgb(BLUE).into()),
                thickness: px(2.),
                wavy: false,
            }),
            ..base.clone()
        },
        TextRun {
            len: text.len().saturating_sub(mark_end),
            ..base
        },
    ]
    .into_iter()
    .filter(|run| run.len > 0)
    .collect()
}

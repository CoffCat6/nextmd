//! M1 块编辑器视图（W9-10：块渲染态 + 行内样式）。
//!
//! 计划书 4.4 的核心模型落地：每个块两种呈现态——
//! * **编辑态**（光标所在块）：显示 Markdown 源码 + 行内语法辅助色
//!   （`**加粗**` 加粗、行内代码等宽等），IME/光标在此工作
//! * **渲染态**（其余块）：绘制剥离标记后的排版结果（行内粗斜体/
//!   删除线/链接样式，列表圆点/编号/勾选框前缀，引用斜体左条）
//!
//! 渲染行数与源行数 1:1（软换行保留、无自动换行），因此光标移动、
//! 点击命中、选区渲染全部沿用源行坐标系；代码块整体始终编辑态。
//! 行内解析经 nmd-core::inline（pulldown-cmark），按块缓存、编辑时失效。

use std::ops::Range;

use gpui::{
    point, px, relative, size, App, Bounds, ClipboardItem, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    GlobalElementId, InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine, SharedString,
    Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, prelude::*, rgb,
};
use nmd_core::{
    BlockKind, Document, InlineSpan, InlineStyle, RenderedInline, inline::parse_inline, parser,
};
use crate::theme::{Theme, theme_for};
use nmd_engine::{History, Selection, commands, cursor};

actions!(
    block_editor,
    [
        Backspace, DeleteForward, Enter, Left, Right, Up, Down, Home, End,
        WordLeft, WordRight, SelectLeft, SelectRight, SelectUp, SelectDown,
        SelectHome, SelectEnd, SelectWordLeft, SelectWordRight, SelectAll,
        Copy, Cut, Paste, Undo, Redo, Save, Open, New, ToggleBold, ToggleItalic,
    ]
);

/// 编辑器向 app 层上报的事件（文件持久化在 app 层执行，计划书 4.1）。
pub enum EditorEvent {
    /// 防抖期满且不再有编辑：执行自动保存 + 恢复快照。
    AutosaveDue,
    /// Ctrl+S：有路径则保存，无路径弹出另存为。
    SaveRequested,
    /// Ctrl+O：打开文件。
    OpenRequested,
    /// Ctrl+N：新建文档。
    NewRequested,
    /// 点击最近文件条目：打开指定路径。
    OpenPath(std::path::PathBuf),
}

impl gpui::EventEmitter<EditorEvent> for BlockPrototype {}

/// 自动保存防抖窗口（计划书 4.3 / 非功能指标：非正常退出不丢超过 800ms 的输入）。
const AUTOSAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(800);

const LINE_GAP: f32 = 10.;
/// 等宽字体（代码块与行内代码；中英混排，M2 设置面板可配）
const MONO_FONT: &str = "Maple Mono NF CN";

pub fn ime_backend() -> &'static str {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty()) {
        "Wayland · zwp_text_input_v3"
    } else {
        "X11 · XIM"
    }
}

/// 块编辑器视图。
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
    /// 渲染态缓存（按块索引对齐；编辑后失效）。
    rendered: Vec<RenderedInline>,
    rendered_dirty: bool,
    /// 每行布局缓存（prepaint/paint 阶段刷新，按全文行号索引）。
    entries: Vec<LineEntry>,
    // ---- 文件状态（持久化动作由 app 层经 EditorEvent 执行） ----
    /// 当前文档路径（未命名文档为 None）。
    path: Option<std::path::PathBuf>,
    /// 最近文件（app 层注入）。
    recents: Vec<std::path::PathBuf>,
    /// 最近文件面板展开中。
    show_recents: bool,
    /// 距上次落盘有修改。
    dirty: bool,
    /// 自动保存防抖代次：每次编辑 +1，只有最新代次的定时器生效。
    save_generation: u64,
    /// 顶栏提示（如"已从崩溃快照恢复"）。
    note: Option<String>,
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
                "# 树莓派烘焙手记\n\n周末试了**冷萃版**司康，配方来自[烘焙笔记](https://example.com)。\n\n- 面团冷藏 30 分钟\n- [ ] 预热烤箱到 200°C\n- [x] 称量干料\n\n> 烘焙的关键是`耐心`，其次才是配方。\n\n```rust\nlet oven = Oven::preheat(200);\n```\n\n下周计划：改用 ~~低筋面粉~~ 高筋面粉，\n观察成品组织。",
            ),
            history: History::new(),
            focus: cx.focus_handle(),
            sel: Selection::collapsed(0),
            desired_col: 0,
            marked_range: None,
            is_selecting: false,
            rendered: Vec::new(),
            rendered_dirty: true,
            entries: Vec::new(),
            path: None,
            recents: Vec::new(),
            show_recents: false,
            dirty: false,
            save_generation: 0,
            note: None,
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

    fn mark_dirty(&mut self) {
        self.rendered_dirty = true;
    }

    fn clamp_sel(&mut self) {
        let len = self.doc.len_bytes();
        self.sel.anchor = self.sel.anchor.min(len);
        self.sel.head = self.sel.head.min(len);
    }

    fn now(&self) -> std::time::Instant {
        std::time::Instant::now()
    }

    // ---- 文件状态（供 app 层持久化调用） ----

    pub fn content(&self) -> String {
        self.doc.to_markdown()
    }

    pub fn path(&self) -> Option<&std::path::Path> {
        self.path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 打开/新建/恢复：整体替换文档。
    pub fn set_document(&mut self, path: Option<&std::path::Path>, content: &str, cx: &mut Context<Self>) {
        self.doc = Document::from_markdown(content);
        self.path = path.map(std::path::PathBuf::from);
        self.history = History::new();
        self.sel = Selection::collapsed(0);
        self.desired_col = 0;
        self.marked_range = None;
        self.rendered_dirty = true;
        self.dirty = false;
        self.save_generation += 1; // 取消在途自动保存
        self.sync_col();
        cx.notify();
    }

    /// 保存成功后回写路径并清除脏标记。
    pub fn set_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.path = Some(path);
        self.dirty = false;
        cx.notify();
    }

    pub fn set_saved(&mut self, cx: &mut Context<Self>) {
        self.dirty = false;
        cx.notify();
    }

    pub fn set_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        self.note = note;
        cx.notify();
    }

    pub fn set_recents(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        self.recents = paths;
        cx.notify();
    }

    /// 每次编辑后调用：标记脏 + 重置 800ms 防抖定时器。
    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.save_generation += 1;
        let generation = self.save_generation;
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(AUTOSAVE_DELAY).await;
            view.update(cx, |view, cx| {
                // 期间又有编辑 → 本代次作废，由最新代次的定时器接管
                if view.save_generation == generation {
                    view.dirty = true;
                    view.save_generation += 1; // 防止重复触发
                    cx.emit(EditorEvent::AutosaveDue);
                }
            })
            .ok();
        })
        .detach();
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
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn delete_forward(&mut self, _: &DeleteForward, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::enter(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(anchor) = self.history.undo(&mut self.doc) {
            self.commit_mark();
            self.sel = Selection::collapsed(anchor);
            self.clamp_sel();
            self.mark_dirty();
            self.schedule_autosave(cx);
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
            self.mark_dirty();
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    // ---- 行内标记 ----

    fn toggle_bold(&mut self, _: &ToggleBold, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::wrap_selection(&mut self.doc, &mut self.sel, &mut self.history, "**", "**", now);
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    fn toggle_italic(&mut self, _: &ToggleItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::wrap_selection(&mut self.doc, &mut self.sel, &mut self.history, "*", "*", now);
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    // ---- 文件（动作上报，持久化在 app 层） ----

    fn save(&mut self, _: &Save, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::SaveRequested);
    }

    fn open(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::OpenRequested);
    }

    fn new_doc(&mut self, _: &New, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::NewRequested);
    }

    fn toggle_recents_panel(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show_recents = !self.show_recents;
        cx.notify();
    }

    fn open_recent(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.show_recents = false;
        cx.emit(EditorEvent::OpenPath(path));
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
        self.mark_dirty();
        self.schedule_autosave(cx);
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
        self.mark_dirty();
        self.schedule_autosave(cx);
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
        self.mark_dirty();
        self.schedule_autosave(cx);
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

    /// 点击 → 全局偏移。渲染态行的标记前缀被剥离，命中位置按
    /// "源行首 + 前缀 + 渲染列" 近似换算（行内标记会引入少量漂移）。
    fn offset_at_point_in_line(&self, position: Point<Pixels>, line: usize) -> usize {
        let line_start = self.doc.line_start(line);
        let line_len = self.doc.line_end(line) - line_start;
        let Some(entry) = self.entries.get(line) else {
            return line_start;
        };
        let Some(shaped) = &entry.shaped else {
            return line_start;
        };
        let local = shaped.closest_index_for_x(position.x - entry.origin.x);
        // 渲染态行：补回被剥离的前缀长度
        let extra = if self.entry_is_rendered(line) {
            self.rendered_prefix_len(line)
        } else {
            0
        };
        line_start + (local + extra).min(line_len)
    }

    /// 该行是否属于渲染态块（非活动块的行）。
    fn entry_is_rendered(&self, line: usize) -> bool {
        let line_start = self.doc.line_start(line);
        match self.doc.block_at(line_start) {
            Some(index) => {
                Some(index) != self.doc.block_at(self.sel.head.min(self.doc.len_bytes()))
                    && !matches!(self.doc.block(index).kind, BlockKind::CodeBlock { .. })
            }
            None => false,
        }
    }

    /// 渲染态行被剥离的标记前缀字节数（点击换算用）。
    fn rendered_prefix_len(&self, line: usize) -> usize {
        let line_start = self.doc.line_start(line);
        let line_text = self.doc.text_slice(line_start..self.doc.line_end(line));
        let Some(index) = self.doc.block_at(line_start) else {
            return 0;
        };
        match &self.doc.block(index).kind {
            BlockKind::Heading { level } => usize::from(*level) + 1, // "# ".len()
            BlockKind::Quote => 2,                                  // "> ".len()
            BlockKind::ListItem(_) => parser::list_item_prefix(&line_text)
                .map_or(0, |(_, len)| len),
            _ => 0,
        }
    }

    // ---- IME 协议（UTF-16）：文本域 = 活动块 ----

    fn ime_domain(&self) -> (usize, String) {
        match self.doc.block_at(self.sel.head.min(self.doc.len_bytes())) {
            Some(index) => {
                let base = self.doc.block(index).start;
                (base, self.doc.block_text(index))
            }
            None => (self.sel.head, String::new()),
        }
    }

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
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            range,
            new_text,
            now,
        );
        self.mark_dirty();
        self.schedule_autosave(cx);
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
        self.mark_dirty();
        self.schedule_autosave(cx);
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for(window.appearance());
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let selection_len = self.sel.range().count();
        let file_label = format!(
            "{}{}",
            self.path
                .as_ref()
                .map_or("未命名".into(), |p| p
                    .file_name()
                    .map_or("未命名".into(), |n| n.to_string_lossy().into_owned())),
            if self.dirty { " ●" } else { "" },
        );
        let note = self.note.clone();
        let block_label = self
            .doc
            .block_at(self.sel.head.min(self.doc.len_bytes()))
            .map_or_else(|| "—".to_string(), |b| (b + 1).to_string());
        let status = if self.sel.is_empty() {
            format!(
                "行 {}/{} · 列 {} · 块 {}/{}",
                line + 1,
                self.doc.line_count(),
                self.desired_col,
                block_label,
                self.doc.block_count(),
            )
        } else {
            format!(
                "行 {}/{} · 已选 {selection_len} 字符 · 块 {}/{}",
                line + 1,
                self.doc.line_count(),
                block_label,
                self.doc.block_count(),
            )
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(rgb(theme.bg))
            .text_color(rgb(theme.fg))
            // gpui Linux 默认字体（.SystemUIFont → IBM Plex Sans）在本机缺失，
            // 显式指定含 Bold 字面的中文字体（计划书"中文一等公民"）
            .font_family("Noto Sans CJK SC")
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
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.green))
                                    .text_sm()
                                    .child(ime_backend()),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.muted))
                                    .text_sm()
                                    .hover(|style| style.text_color(rgb(theme.fg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::toggle_recents_panel),
                                    )
                                    .child("最近文件"),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .gap_3()
                            .items_center()
                            .children(note.map(|text| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.blue))
                                    .text_sm()
                                    .child(text)
                            }))
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.muted))
                                    .text_sm()
                                    .child(file_label),
                            )
                            .child(div().text_sm().text_color(rgb(theme.muted)).child(status)),
                    ),
            )
            .children(self.show_recents.then(|| {
                recents_panel(&theme, &self.recents, cx)
            }))
            // 编辑区（flex_1 占剩余高度；内容超高时滚动）
            .child(
                div()
                    .id("editor-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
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
                    .on_action(cx.listener(Self::save))
                    .on_action(cx.listener(Self::open))
                    .on_action(cx.listener(Self::new_doc))
                    .on_action(cx.listener(Self::toggle_bold))
                    .on_action(cx.listener(Self::toggle_italic))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(theme.surface))
                    .text_size(px(18.))
                    .child(BlocksElement {
                        view: cx.entity(),
                    }),
            )
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(theme.muted))
                    .child("点击任意块进入编辑态（源码 + 语法辅助色），其余块保持渲染态 · Shift/Ctrl 选区与词移动 · 列表引用自动续项 · Ctrl+Z/Y"),
            )
    }
}

// ---------------------------------------------------------------------------
// BlocksElement：行级渲染（渲染态/编辑态按块切换）
// ---------------------------------------------------------------------------

struct BlocksElement {
    view: Entity<BlockPrototype>,
}

struct PrepaintState {
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>, // 代码块底色 / 选区 / 勾选框（先画）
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
        let theme = theme_for(window.appearance());
        // 读取视图状态（Document 克隆廉价：rope 为 Arc）
        let (doc, sel, marked_range, mut rendered, rendered_dirty) = {
            let view = self.view.read(cx);
            (
                view.doc.clone(),
                view.sel,
                view.marked_range.clone(),
                view.rendered.clone(),
                view.rendered_dirty,
            )
        };
        let base_font = window.text_style().font();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let active_block = doc.block_at(sel.head.min(doc.len_bytes()));
        let selection = sel.range();
        let focused = self.view.read(cx).focus.is_focused(window);

        // 渲染态缓存（编辑后失效，整表重建；写回不触发重渲染）
        let cache_stale = rendered_dirty || rendered.len() != doc.block_count();
        if cache_stale {
            rendered = doc
                .blocks()
                .iter()
                .enumerate()
                .map(|(index, block)| match &block.kind {
                    // 代码块始终源码态，渲染结果不会被用到
                    BlockKind::CodeBlock { .. } => RenderedInline::default(),
                    _ => parse_inline(&doc.block_text(index)).1,
                })
                .collect();
        }
        // 活动块的源码辅助跨度（仅一个块，逐帧解析可接受）
        let active_source_spans: Vec<InlineSpan> = active_block.map_or(Vec::new(), |index| {
            parse_inline(&doc.block_text(index)).0
        });

        let mut entries = Vec::with_capacity(doc.line_count());
        let mut underlays = Vec::new();
        let mut overlays = Vec::new();
        let mut y = bounds.origin.y;

        for line in 0..doc.line_count() {
            let line_start = doc.line_start(line);
            let line_end = doc.line_end(line);
            let block = doc.block_at(line_start);
            let is_source = block.is_none_or(|index| {
                Some(index) == active_block
                    || matches!(doc.block(index).kind, BlockKind::CodeBlock { .. })
            });

            let kind = block.map(|index| doc.block(index).kind.clone());
            let font_size = kind
                .as_ref()
                .map_or(base_size, |kind| block_font_size(kind, base_size));
            let indent = block_indent(kind.as_ref(), is_source);
            let line_h = line_height_of(font_size);
            let origin = point(bounds.origin.x + px(indent), y);
            let width = bounds.size.width - px(indent);

            // 行内容：编辑态 = 源行 + 行内辅助跨度；渲染态 = 剥离标记的排版结果
            let (line_text, spans, prefix) = if is_source {
                let text = doc.text_slice(line_start..line_end);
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
                (text, spans, String::new())
            } else {
                let index = block.unwrap();
                let block_info = doc.block(index);
                let first_line = doc.line_of(block_info.start);
                let last_line = doc.line_of(block_info.end.saturating_sub(1).max(block_info.start));
                let line_in_block = line - first_line;
                let source_count = last_line - first_line + 1;
                let rendered_lines: Vec<&str> = rendered
                    .get(index)
                    .map(|r| r.lines().collect())
                    .unwrap_or_default();
                if rendered_lines.len() == source_count
                    && let Some(content) = rendered_lines.get(line_in_block)
                {
                    // 渲染跨度换算到行内（行在渲染文本中的相对区间）
                    let line_off: usize = rendered
                        .get(index)
                        .map(|r| {
                            r.text
                                .split('\n')
                                .take(line_in_block)
                                .map(|l| l.len() + 1)
                                .sum()
                        })
                        .unwrap_or(0);
                    let spans = rendered
                        .get(index)
                        .map(|r| spans_for_line(&r.spans, line_off, line_off + content.len()))
                        .unwrap_or_default();
                    (
                        content.to_string(),
                        spans,
                        item_prefix(&kind, line == first_line),
                    )
                } else {
                    // 行数不一致（解析差异兜底）：退回源码态
                    (doc.text_slice(line_start..line_end), Vec::new(), String::new())
                }
            };

            // 行文本 = 前缀 + 内容（渲染态列表前缀在这里）
            let full_text = format!("{prefix}{line_text}");
            let prefix_len = prefix.len();
            let color = line_color(&theme, kind.as_ref());
            let mut runs = runs_from_spans(
                &theme,
                &full_text,
                &spans,
                base_font.clone(),
                color,
                prefix_len,
            );
            if is_source && let Some(marked) = &marked_range {
                apply_mark_underline(&theme, &mut runs, &full_text, marked, line_start);
            }

            let shaped = if matches!(kind.as_ref(), Some(BlockKind::ThematicBreak)) {
                None
            } else {
                Some(
                    window
                        .text_system()
                        .shape_line(SharedString::from(full_text), font_size, &runs, None),
                )
            };

            // 任务列表勾选框（渲染态）
            if !is_source
                && let Some(checked) = task_checked(&kind)
            {
                let box_size = px(14.);
                let box_y = y + (line_h - box_size) / 2.;
                // 框贴编辑区左缘（文字缩进 26px 起步，互不重叠）
                let box_bounds = Bounds::new(
                    point(bounds.origin.x + px(8.), box_y),
                    size(box_size, box_size),
                );
                if checked {
                    underlays.push(fill(box_bounds, rgb(theme.blue)));
                } else {
                    underlays.push(fill(box_bounds, rgb(theme.checkbox_unchecked)));
                }
            }

            entries.push(LineEntry {
                shaped,
                origin,
                width,
                font_size,
            });
            y += line_h + px(LINE_GAP);
        }

        // 块级图形（代码块底色、引用条、分割线、活动块强调条）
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
                    Bounds::new(point(bounds.origin.x, top), size(bounds.size.width, bottom - top)),
                    rgb(theme.code_bg),
                )),
                BlockKind::Quote => overlays.push(fill(
                    Bounds::new(point(bounds.origin.x + px(6.), top), size(px(2.), bottom - top)),
                    rgb(theme.quote_bar),
                )),
                BlockKind::ThematicBreak => overlays.push(fill(
                    Bounds::new(
                        point(bounds.origin.x + px(4.), top + line_height_of(first.font_size) / 2.),
                        size(bounds.size.width - px(8.), px(1.)),
                    ),
                    rgb(theme.overlay),
                )),
                _ => {}
            }
            if Some(index) == active_block {
                overlays.push(fill(
                    Bounds::new(point(bounds.origin.x - px(8.), top), size(px(2.), bottom - top)),
                    rgb(theme.accent_bar),
                ));
            }
        }

        // 选区高亮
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
                let x0 = if start == ls { px(0.) } else { shaped.x_for_index(start - ls) };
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
                        size(px(x1 - f32::from(x0)), line_height_of(entry.font_size)),
                    ),
                    rgb(theme.selection),
                ));
            }
        }

        // 光标（塌缩点；光标所在块恒为源码态）
        if focused
            && sel.is_empty()
            && let Some(entry) = entries.get(doc.line_of(sel.head.min(doc.len_bytes())))
        {
            let cursor_line = doc.line_of(sel.head.min(doc.len_bytes()));
            let local = sel.head - doc.line_start(cursor_line);
            let x = entry
                .shaped
                .as_ref()
                .map_or(px(0.), |shaped| shaped.x_for_index(local));
            overlays.push(fill(
                Bounds::new(
                    point(entry.origin.x + x, entry.origin.y),
                    size(px(2.), line_height_of(entry.font_size)),
                ),
                rgb(theme.blue),
            ));
        }

        // 缓存写回（不 notify：布局不变，下一帧直接复用）
        if cache_stale {
            self.view.update(cx, |view, _| {
                view.rendered = rendered;
                view.rendered_dirty = false;
            });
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

        let entries = std::mem::take(&mut prepaint.entries);
        self.view.update(cx, |view, _cx| {
            view.entries = entries;
        });
    }
}

/// 任务列表项的勾选状态（渲染态画勾选框）。
fn task_checked(kind: &Option<BlockKind>) -> Option<bool> {
    match kind.as_ref()? {
        BlockKind::ListItem(nmd_core::ListMarker::Task { checked, .. }) => Some(*checked),
        _ => None,
    }
}

/// 渲染态列表项前缀（首行；其余行不需要）。
fn item_prefix(kind: &Option<BlockKind>, is_first_line: bool) -> String {
    if !is_first_line {
        return String::new();
    }
    match kind.as_ref() {
        Some(BlockKind::ListItem(nmd_core::ListMarker::Bullet(_))) => "• ".into(),
        Some(BlockKind::ListItem(nmd_core::ListMarker::Ordered { number, delimiter })) => {
            format!("{number}{delimiter} ")
        }
        // 任务项用勾选框图形，无文字前缀
        Some(BlockKind::ListItem(nmd_core::ListMarker::Task { .. })) => String::new(),
        _ => String::new(),
    }
}

/// 行缩进（像素）。
fn block_indent(kind: Option<&BlockKind>, is_source: bool) -> f32 {
    match kind {
        Some(BlockKind::Quote) => 20.,
        Some(BlockKind::CodeBlock { .. }) => 12.,
        // 渲染态任务行文字要给勾选框让位
        Some(BlockKind::ListItem(nmd_core::ListMarker::Task { .. })) if !is_source => 26.,
        Some(BlockKind::ListItem(_)) => 16.,
        _ => 0.,
    }
}

/// 行文字颜色。
fn line_color(theme: &Theme, kind: Option<&BlockKind>) -> gpui::Hsla {
    match kind {
        Some(BlockKind::Quote) => rgb(theme.muted).into(),
        Some(BlockKind::CodeBlock { .. }) => rgb(theme.green).into(),
        _ => rgb(theme.fg).into(),
    }
}

/// 把块级跨度裁剪到行内（返回区间相对行首）。
fn spans_for_line(spans: &[InlineSpan], rel_start: usize, rel_end: usize) -> Vec<InlineSpan> {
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
fn runs_from_spans(
    theme: &Theme,
    text: &str,
    spans: &[InlineSpan],
    base_font: gpui::Font,
    color: gpui::Hsla,
    spans_offset: usize,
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
        let end = span.range.end.min(len);
        for s in styles[..end].iter_mut().skip(span.range.start) {
            s.bold |= span.style.bold;
            s.italic |= span.style.italic;
            s.strike |= span.style.strike;
            s.code |= span.style.code;
            s.link |= span.style.link;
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
            font.family = MONO_FONT.into();
        }
        let run_color = if style.link {
            rgb(theme.blue).into()
        } else if pos < spans_offset {
            rgb(theme.muted).into()
        } else {
            color
        };
        runs.push(TextRun {
            len: end - pos,
            font,
            color: run_color,
            background_color: style.code.then_some(rgb(theme.body_bg).into()),
            underline: style.link.then_some(UnderlineStyle {
                color: Some(rgb(theme.blue).into()),
                thickness: px(1.),
                wavy: false,
            }),
            strikethrough: style.strike.then_some(gpui::StrikethroughStyle {
                color: Some(run_color),
                thickness: px(1.5),
            }),
        });
        pos = end;
    }
    runs
}

/// 在 IME 组词区间上加下划线（按字节切分已有 run）。
fn apply_mark_underline(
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

/// 最近文件面板（顶栏下方展开；点击条目 → OpenPath 事件交给 app 层读取）。
fn recents_panel(
    theme: &Theme,
    recents: &[std::path::PathBuf],
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let rows: Vec<gpui::AnyElement> = if recents.is_empty() {
        vec![div()
            .px_3()
            .py_1()
            .text_sm()
            .text_color(rgb(theme.muted))
            .child("（暂无最近文件 —— 打开或保存一个文档后出现在这里）")
            .into_any_element()]
    } else {
        recents
            .iter()
            .map(|path| {
                let name = path
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| path.to_string_lossy().into_owned());
                let dir = path
                    .parent()
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let entry = path.clone();
                div()
                    .id(SharedString::from(format!("recent-{}", entry.display())))
                    .flex()
                    .flex_row()
                    .justify_between()
                    .px_3()
                    .py_1()
                    .rounded_md()
                    .hover(|style| style.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.open_recent(entry.clone(), cx);
                        }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(rgb(theme.fg))
                            .child(name),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(theme.muted))
                            .child(dir),
                    )
                    .into_any_element()
            })
            .collect()
    };
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_2()
        .rounded_md()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .children(rows)
        .into_any_element()
}

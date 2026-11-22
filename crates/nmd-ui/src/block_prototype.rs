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
use std::path::{Path, PathBuf};

use gpui::{
    rgba,
    point, px, relative, size, App, Bounds, ClipboardItem, Context, Corners, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, FocusHandle, Focusable,
    GlobalElementId, InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, ShapedLine, SharedString,
    Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div, fill, prelude::*, rgb,
};
use nmd_core::{
    BlockKind, Document, InlineSpan, InlineStyle, RenderedInline, inline::parse_inline, parser,
};
use std::collections::HashMap;
use std::sync::Arc;
use crate::text_input::TextInput;
use crate::theme::{Theme, UiSettings, theme_for_mode};
use nmd_ai::AiConfig;
use nmd_engine::{History, Selection, commands, cursor};

actions!(
    block_editor,
    [
        Backspace, DeleteForward, Enter, Left, Right, Up, Down, Home, End,
        WordLeft, WordRight, SelectLeft, SelectRight, SelectUp, SelectDown,
        SelectHome, SelectEnd, SelectWordLeft, SelectWordRight, SelectAll,
        Copy, Cut, Paste, Undo, Redo, Save, Open, New, ToggleBold, ToggleItalic, ExportHtml,
        TogglePreview, SearchOpen, SearchNext, SearchPrev, SearchClose, ReplaceCurrent,
        ReplaceAll, ExportPdf, ExportDocx, OpenFolder, CloseTab,
    ]
);

actions!(
    block_editor,
    [AiContinue, AiPolish]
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
    /// 打开文件夹（工作区）。
    OpenFolder,
    /// 导出 HTML（app 层决定路径并写盘）。
    ExportHtml,
    /// 导出 PDF（typst 编译，app 层后台执行）。
    ExportPdf,
    /// 设置变更（app 层持久化到 settings.json）。
    SettingsChanged,
    /// 导出 DOCX（docx-rs 嵌入）。
    ExportDocx,
    /// AI 续写（携带光标前上下文文本）。
    AiContinue(String),
    /// AI 润色（携带选区文本）。
    AiPolish(String),
}

impl gpui::EventEmitter<EditorEvent> for BlockPrototype {}

/// 自动保存防抖窗口（计划书 4.3 / 非功能指标：非正常退出不丢超过 800ms 的输入）。
const AUTOSAVE_DELAY: std::time::Duration = std::time::Duration::from_millis(800);

/// 标签快照：切换标签时暂存当前文档状态。
#[derive(Debug, Clone)]
pub struct TabSnapshot {
    pub path: Option<PathBuf>,
    pub content: String,
    pub cursor: usize,
}

/// 工作区 UI 状态（文件夹树/标签面板开关）。
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WorkspaceUi {
    pub show_tree: bool,
}

// ---------------------------------------------------------------------------
// 代码块语法高亮（syntect，纯 Rust fancy-regex 后端）
// ---------------------------------------------------------------------------

use std::sync::OnceLock;

static SYNTAX_SET: OnceLock<syntect::parsing::SyntaxSet> = OnceLock::new();
static THEME_SET: OnceLock<syntect::highlighting::ThemeSet> = OnceLock::new();

fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    SYNTAX_SET.get_or_init(syntect::parsing::SyntaxSet::load_defaults_newlines)
}

fn theme_set() -> &'static syntect::highlighting::ThemeSet {
    THEME_SET.get_or_init(syntect::highlighting::ThemeSet::load_defaults)
}

/// 代码块内一行的文本 run（syntect 样式 → gpui TextRun）。
fn code_line_runs(
    highlighter: &mut syntect::easy::HighlightLines,
    line: &str,
    theme: &Theme,
    mono_font: &str,
) -> Vec<TextRun> {
    let mut runs = Vec::new();
    if let Ok(style_spans) = highlighter.highlight_line(line, syntax_set()) {
        let mono = gpui::font(mono_font.to_string());
        for (style, text) in style_spans {
            let fg = style.foreground;
            let mut font = mono.clone();
            if style
                .font_style
                .contains(syntect::highlighting::FontStyle::BOLD)
            {
                font.weight = gpui::FontWeight(700.);
            }
            if style
                .font_style
                .contains(syntect::highlighting::FontStyle::ITALIC)
            {
                font.style = gpui::FontStyle::Italic;
            }
            let hex = u32::from(fg.r) << 16 | u32::from(fg.g) << 8 | u32::from(fg.b);
            runs.push(TextRun {
                len: text.len(),
                font,
                color: rgb(hex).into(),
                background_color: None,
                underline: None,
                strikethrough: None,
            });
        }
    }
    if runs.is_empty() && !line.is_empty() {
        runs.push(TextRun {
            len: line.len(),
            font: gpui::font(mono_font.to_string()),
            color: rgb(theme.green).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
    }
    runs
}

/// 为代码块行选择语法（按 info 串；未知回退纯文本）。
fn code_syntax(info: Option<&str>) -> &'static syntect::parsing::SyntaxReference {
    let ss = syntax_set();
    info.and_then(|lang| ss.find_syntax_by_token(lang))
        .unwrap_or_else(|| ss.find_syntax_plain_text())
}

/// 亮暗主题对应的 syntect 主题名。
fn syntect_theme_name(dark: bool) -> &'static str {
    if dark {
        "base16-ocean.dark"
    } else {
        "base16-ocean.light"
    }
}

const LINE_GAP: f32 = 10.;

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
    /// 图片缓存。
    image_cache: ImageCache,
    /// 每行布局缓存（prepaint/paint 阶段刷新，按全文行号索引）。
    entries: Vec<LineEntry>,
    // ---- 文件状态（持久化动作由 app 层经 EditorEvent 执行） ----
    /// 当前文档路径（未命名文档为 None）。
    path: Option<std::path::PathBuf>,
    /// 最近文件（app 层注入）。
    recents: Vec<std::path::PathBuf>,
    /// 最近文件面板展开中。
    show_recents: bool,
    /// 大纲面板展开中。
    show_outline: bool,
    /// 设置面板展开中。
    show_settings: bool,
    /// AI 设置输入框实体。
    ai_endpoint_input: Entity<TextInput>,
    ai_model_input: Entity<TextInput>,
    ai_key_input: Entity<TextInput>,
    /// 工作区文件夹（None = 未打开）。
    workspace_dir: Option<PathBuf>,
    /// 工作区内的 .md 文件（app 层注入）。
    workspace_files: Vec<PathBuf>,
    /// 多标签快照（路径 + 内容 + 光标；快照式切换，撤销栈不跨标签保留）。
    tabs: Vec<TabSnapshot>,
    /// 当前标签索引。
    active_tab: usize,
    /// UI 设置（app 层注入/持久化）。
    settings: UiSettings,
    /// 工作区/标签相关的 UI 状态（面板开关等）。
    pub workspace: WorkspaceUi,
    /// AI 续写/润色进行中（阻止重复请求）。
    ai_busy: bool,
    /// 双栏预览模式：左编辑态全源码，右渲染态全文。
    preview_mode: bool,
    /// 查找替换栏展开中。
    search_open: bool,
    /// 搜索词输入框。
    query_input: Entity<TextInput>,
    /// 替换词输入框。
    replace_input: Entity<TextInput>,
    /// 全文匹配区间（渲染帧内随查询/文档重算）。
    matches: Vec<Range<usize>>,
    /// 当前匹配序号。
    match_index: usize,
    /// 预览面板行几何缓存（点击跳转源行用；PreviewPane paint 时刷新）。
    preview_entries: Vec<(Point<Pixels>, Pixels)>,
    /// 距上次落盘有修改。
    dirty: bool,
    /// 自动保存防抖代次：每次编辑 +1，只有最新代次的定时器生效。
    save_generation: u64,
    /// 顶栏提示（如"已从崩溃快照恢复"）。
    note: Option<String>,
}

/// 图片解码缓存：url 解析键 → (渲染图, 宽, 高)；None = 加载失败。
pub type ImageCache = HashMap<String, Option<(Arc<gpui::RenderImage>, u32, u32)>>;

/// 一行的布局与绘制信息。
struct LineEntry {
    shaped: Option<ShapedLine>,
    /// 文本绘制起点（含类型缩进）。
    origin: Point<Pixels>,
    /// 可用宽度（总宽 - 缩进）。
    width: Pixels,
    font_size: Pixels,
    /// 行高（图片行 = 图片显示高度）。
    height: Pixels,
    /// 所属块类型（M2 虚拟化渲染分支用）。
    #[allow(dead_code)]
    kind: Option<BlockKind>,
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
            image_cache: HashMap::new(),
            entries: Vec::new(),
            path: None,
            recents: Vec::new(),
            show_recents: false,
            show_outline: true,
            show_settings: false,
            ai_endpoint_input: cx.new(|cx| TextInput::new("https://api.openai.com/v1", cx)),
            ai_model_input: cx.new(|cx| TextInput::new("gpt-4o-mini", cx)),
            ai_key_input: cx.new(|cx| TextInput::new("sk-…", cx)),
            workspace_dir: None,
            workspace_files: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            workspace: WorkspaceUi::default(),
            ai_busy: false,
            settings: UiSettings::default(),
            preview_mode: false,
            preview_entries: Vec::new(),
            search_open: false,
            query_input: cx.new(|cx| TextInput::new("查找…", cx)),
            replace_input: cx.new(|cx| TextInput::new("替换为…", cx)),
            matches: Vec::new(),
            match_index: 0,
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

    // ---- AI 辅助写作 ----

    fn ai_continue_action(&mut self, _: &AiContinue, _: &mut Window, cx: &mut Context<Self>) {
        if self.ai_busy {
            return;
        }
        self.ai_busy = true;
        let context = self.doc.text_slice(0..self.sel.head.min(self.doc.len_bytes()));
        cx.emit(EditorEvent::AiContinue(context));
        cx.notify();
    }

    fn ai_polish_action(&mut self, _: &AiPolish, _: &mut Window, cx: &mut Context<Self>) {
        if self.ai_busy {
            return;
        }
        let range = self.sel.range();
        if range.is_empty() {
            return;
        }
        self.ai_busy = true;
        let selected = self.doc.text_slice(range.clone());
        cx.emit(EditorEvent::AiPolish(selected));
        cx.notify();
    }

    /// AI 结果写回文档（app 层调用）。
    pub fn insert_ai_result(&mut self, text: &str, cx: &mut Context<Self>) {
        let now = self.now();
        commands::insert_text(&mut self.doc, &mut self.sel, &mut self.history, text, now);
        self.ai_busy = false;
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    pub fn replace_selection_with_ai(&mut self, text: &str, cx: &mut Context<Self>) {
        let range = self.sel.range();
        if range.is_empty() {
            self.insert_ai_result(text, cx);
            return;
        }
        let now = self.now();
        commands::replace_range(&mut self.doc, &mut self.sel, &mut self.history, range, text, now);
        self.ai_busy = false;
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    pub fn set_ai_busy(&mut self, busy: bool, cx: &mut Context<Self>) {
        self.ai_busy = busy;
        cx.notify();
    }

    pub fn ai_config(&self) -> AiConfig {
        AiConfig {
            endpoint: self.settings.ai_endpoint.clone(),
            api_key: self.settings.ai_api_key.clone(),
            model: self.settings.ai_model.clone(),
        }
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

    fn export_html_action(&mut self, _: &ExportHtml, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportHtml);
    }

    fn export_pdf_action(&mut self, _: &ExportPdf, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportPdf);
    }

    fn open_folder_action(&mut self, _: &OpenFolder, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::OpenFolder);
    }

    fn close_tab_action(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        self.close_tab(self.active_tab, cx);
    }

    fn export_pdf_button(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportPdf);
    }

    fn export_docx_action(&mut self, _: &ExportDocx, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportDocx);
    }

    fn export_docx_button(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportDocx);
    }

    fn export_html_button(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportHtml);
    }

    fn toggle_recents_panel(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show_recents = !self.show_recents;
        cx.notify();
    }

    fn toggle_outline(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show_outline = !self.show_outline;
        cx.notify();
    }

    fn toggle_settings(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.show_settings = !self.show_settings;
        cx.notify();
    }

    fn cycle_body_font(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let candidates = &crate::theme::BODY_FONT_CANDIDATES;
        let pos = candidates
            .iter()
            .position(|f| *f == self.settings.body_font)
            .map_or(0, |p| (p + 1) % candidates.len());
        self.settings.body_font = candidates[pos].into();
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    fn cycle_mono_font(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let candidates = &crate::theme::MONO_FONT_CANDIDATES;
        let pos = candidates
            .iter()
            .position(|f| *f == self.settings.mono_font)
            .map_or(0, |p| (p + 1) % candidates.len());
        self.settings.mono_font = candidates[pos].into();
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    fn step_font_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let next = (self.settings.base_font_size + delta)
            .clamp(crate::theme::FONT_SIZE_MIN_UI, crate::theme::FONT_SIZE_MAX_UI);
        self.settings.base_font_size = next;
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    fn font_size_up(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.step_font_size(1.0, cx);
    }

    fn font_size_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.step_font_size(-1.0, cx);
    }

    fn cycle_theme(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme_mode = self.settings.theme_mode.next();
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    /// pub 接口：app 层启动时注入设置。
    /// 打开工作区：注入目录与文件列表。
    pub fn set_workspace(&mut self, dir: PathBuf, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.workspace_dir = Some(dir);
        self.workspace_files = files;
        self.workspace.show_tree = true;
        cx.notify();
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    /// 新建标签：把当前文档快照入栈并切换到新内容。
    pub fn new_tab_with(&mut self, path: Option<&Path>, content: &str, cx: &mut Context<Self>) {
        // 快照当前标签
        let snapshot = TabSnapshot {
            path: self.path.clone(),
            content: self.doc.to_markdown(),
            cursor: self.sel.head.min(self.doc.len_bytes()),
        };
        let len = self.tabs.len();
        if len > 0 {
            let slot = self.active_tab.min(len - 1);
            self.tabs[slot] = snapshot;
        } else {
            self.tabs.push(snapshot);
        }
        self.set_document(path, content, cx);
        self.tabs.push(TabSnapshot {
            path: path.map(PathBuf::from),
            content: content.to_string(),
            cursor: 0,
        });
        self.active_tab = self.tabs.len() - 1;
        cx.notify();
    }

    /// 切换标签：快照当前 → 恢复目标。
    pub fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        // 快照当前
        self.tabs[self.active_tab] = TabSnapshot {
            path: self.path.clone(),
            content: self.doc.to_markdown(),
            cursor: self.sel.head.min(self.doc.len_bytes()),
        };
        // 恢复目标
        let target = self.tabs[index].clone();
        self.set_document(target.path.as_deref(), &target.content, cx);
        self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
        self.active_tab = index;
        self.sync_col();
        cx.notify();
    }

    /// 关闭标签：移除快照；若只剩一个标签则清空为未命名。
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        if self.tabs.is_empty() {
            self.set_document(None, "", cx);
            self.active_tab = 0;
        } else {
            let next = index.min(self.tabs.len() - 1);
            self.switch_tab(next, cx);
        }
    }

    pub fn tabs(&self) -> &[TabSnapshot] {
        &self.tabs
    }

    pub fn active_tab(&self) -> usize {
        self.active_tab
    }

    pub fn workspace_files(&self) -> &[PathBuf] {
        &self.workspace_files
    }

    pub fn workspace_dir_path(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    pub fn set_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        cx.notify();
    }

    pub fn settings(&self) -> &UiSettings {
        &self.settings
    }

    fn toggle_preview_action(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_mode = !self.preview_mode;
        cx.notify();
    }

    fn toggle_preview_button(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.preview_mode = !self.preview_mode;
        cx.notify();
    }

    // ---- 查找替换 ----
    fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).content();
        self.matches = if self.search_open && !query.is_empty() {
            nmd_engine::find_all(&self.doc, &query)
        } else {
            Vec::new()
        };
        if self.match_index >= self.matches.len() {
            self.match_index = 0;
        }
    }

    fn select_match(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.sel = Selection {
            anchor: range.start,
            head: range.end,
        };
        if let Some(index) = self.matches.iter().position(|r| *r == range) {
            self.match_index = index;
        }
        self.sync_col();
        cx.notify();
    }

    fn search_open_action(&mut self, _: &SearchOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.search_open = true;
        self.recompute_matches(cx);
        let handle = self.query_input.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    fn search_close_action(
        &mut self,
        _: &SearchClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_open = false;
        self.matches.clear();
        let handle = self.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    fn search_next(&mut self, _: &SearchNext, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            self.search_open_action(&SearchOpen, window, cx);
            return;
        }
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        if let Some(range) = nmd_engine::find_next(&self.doc, self.sel.head, &query) {
            self.select_match(range, cx);
        }
    }

    fn search_prev(&mut self, _: &SearchPrev, window: &mut Window, cx: &mut Context<Self>) {
        if !self.search_open {
            self.search_open_action(&SearchOpen, window, cx);
            return;
        }
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        if let Some(range) = nmd_engine::find_prev(&self.doc, self.sel.head, &query) {
            self.select_match(range, cx);
        }
    }

    fn replace_current_action(
        &mut self,
        _: &ReplaceCurrent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.query_input.read(cx).content();
        let replacement = self.replace_input.read(cx).content();
        let now = self.now();
        nmd_engine::replace_current(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            now,
        );
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        if let Some(range) = nmd_engine::find_next(&self.doc, self.sel.head, &query) {
            self.select_match(range, cx);
        }
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn replace_all_action(
        &mut self,
        _: &ReplaceAll,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let query = self.query_input.read(cx).content();
        let replacement = self.replace_input.read(cx).content();
        let now = self.now();
        nmd_engine::replace_all(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            now,
        );
        self.mark_dirty();
        self.schedule_autosave(cx);
        self.matches.clear();
        self.match_index = 0;
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn jump_from_preview(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(line) = self.preview_entries.iter().position(|(origin, height)| {
            event.position.y >= origin.y && event.position.y <= origin.y + *height
        }) else {
            return;
        };
        self.commit_mark();
        self.sel = Selection::collapsed(self.doc.line_start(line.min(self.doc.line_count() - 1)));
        self.sync_col();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    /// 大纲条目：标题层级、文本（剥离 # 标记）、块起始偏移。
    fn outline_entries(&self) -> Vec<(u8, String, usize)> {
        let mut out = Vec::new();
        for (index, block) in self.doc.blocks().iter().enumerate() {
            if let BlockKind::Heading { level } = &block.kind {
                let text = self.doc.block_text(index);
                let stripped = text.trim_start_matches('#').trim_start().to_string();
                out.push((*level, stripped, block.start));
            }
        }
        out
    }

    fn jump_to_heading(&mut self, offset: usize, cx: &mut Context<Self>) {
        self.commit_mark();
        self.sel = Selection::collapsed(offset);
        self.sync_col();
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
                        <= entry.origin.y + entry.height + px(LINE_GAP / 2.)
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
        let theme = theme_for_mode(self.settings.theme_mode, window.appearance());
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
        let match_count = self.matches.len();
        let match_label = if match_count == 0 {
            "无匹配".to_string()
        } else {
            format!("{}/{}", self.match_index + 1, match_count)
        };
        let block_label = self
            .doc
            .block_at(self.sel.head.min(self.doc.len_bytes()))
            .map_or_else(|| "—".to_string(), |b| (b + 1).to_string());
        let char_count = self.doc.char_count();
        let status = if self.sel.is_empty() {
            format!(
                "行 {}/{} · 列 {} · 块 {}/{} · {} 字",
                line + 1,
                self.doc.line_count(),
                self.desired_col,
                block_label,
                self.doc.block_count(),
                char_count,
            )
        } else {
            format!(
                "行 {}/{} · 已选 {selection_len} 字符 · 块 {}/{} · {} 字",
                line + 1,
                self.doc.line_count(),
                block_label,
                self.doc.block_count(),
                char_count,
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
            // 设置面板
            .children(self.show_settings.then(|| {
                settings_panel(
                    &theme,
                    &self.settings,
                    &self.query_input,
                    &self.replace_input,
                    &self.ai_endpoint_input,
                    &self.ai_model_input,
                    &self.ai_key_input,
                    cx,
                )
            }))
            // 查找匹配逐帧重算（查询/文档变化自动生效）
            .children(self.search_open.then(|| {
                self.recompute_matches(cx);
                search_bar(
                    &theme,
                    &self.query_input,
                    &self.replace_input,
                    &match_label,
                    cx,
                )
            }))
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
                                        cx.listener(Self::export_html_button),
                                    )
                                    .child("HTML"),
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
                                        cx.listener(Self::export_pdf_button),
                                    )
                                    .child("PDF"),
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
                                        cx.listener(Self::export_docx_button),
                                    )
                                    .child("DOCX"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(if self.ai_busy {
                                        rgb(theme.blue)
                                    } else {
                                        rgb(theme.muted)
                                    })
                                    .text_sm()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                            this.ai_busy = true;
                                            let context = this.doc.text_slice(0..this.sel.head.min(this.doc.len_bytes()));
                                            cx.emit(EditorEvent::AiContinue(context));
                                            cx.notify();
                                        }),
                                    )
                                    .child(if self.ai_busy { "AI 思考中…" } else { "AI 续写" }),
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
                                        cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                            let range = this.sel.range();
                                            if range.is_empty() { return; }
                                            this.ai_busy = true;
                                            let selected = this.doc.text_slice(range);
                                            cx.emit(EditorEvent::AiPolish(selected));
                                            cx.notify();
                                        }),
                                    )
                                    .child("AI 润色"),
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
                                        cx.listener(Self::toggle_outline),
                                    )
                                    .child("大纲"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(if self.show_settings {
                                        rgb(theme.blue)
                                    } else {
                                        rgb(theme.muted)
                                    })
                                    .text_sm()
                                    .hover(|style| style.text_color(rgb(theme.fg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::toggle_settings),
                                    )
                                    .child("设置"),
                            )
                            .child(
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_md()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(if self.preview_mode {
                                        rgb(theme.blue)
                                    } else {
                                        rgb(theme.muted)
                                    })
                                    .text_sm()
                                    .hover(|style| style.text_color(rgb(theme.fg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::toggle_preview_button),
                                    )
                                    .child("预览"),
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
            // 编辑区 + 文件夹树 + 大纲面板（横排；编辑区 flex_1 占剩余宽度）
            .child(
                div()
                    .flex()
                    .flex_row()
                    .gap_3()
                    .flex_1()
                    .min_h_0()
                    .children(self.workspace_dir.as_ref().map(|dir| {
                        workspace_tree(&theme, dir, &self.workspace_files, cx)
                    }))
                    .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .id("editor-scroll")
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
                    .on_action(cx.listener(Self::export_html_action))
                    .on_action(cx.listener(Self::export_pdf_action))
                    .on_action(cx.listener(Self::export_docx_action))
                    .on_action(cx.listener(Self::open_folder_action))
                    .on_action(cx.listener(Self::close_tab_action))
                    .on_action(cx.listener(Self::toggle_preview_action))
                    .on_action(cx.listener(Self::search_open_action))
                    .on_action(cx.listener(Self::search_next))
                    .on_action(cx.listener(Self::search_prev))
                    .on_action(cx.listener(Self::search_close_action))
                    .on_action(cx.listener(Self::replace_current_action))
                    .on_action(cx.listener(Self::replace_all_action))
                    .on_action(cx.listener(Self::toggle_bold))
                    .on_action(cx.listener(Self::toggle_italic))
                    .on_action(cx.listener(Self::ai_continue_action))
                    .on_action(cx.listener(Self::ai_polish_action))
                    .on_key_down(cx.listener(Self::on_key_down))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                    .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
                    .p_4()
                    .rounded_md()
                    .bg(rgb(theme.surface))
                    .text_size(px(self.settings.base_font_size))
                    .child(BlocksElement {
                        view: cx.entity(),
                    }),
                )
            .children(self.preview_mode.then(|| {
                div()
                    .id("preview-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .rounded_md()
                    .bg(rgb(theme.surface))
                    .p_4()
                    .text_size(px(16.))
                    .on_mouse_down(MouseButton::Left, cx.listener(Self::jump_from_preview))
                    .child(PreviewPane {
                        view: cx.entity(),
                    })
            }))
            .children(self.show_outline.then(|| {
                outline_panel(&theme, &self.outline_entries(), cx)
            })),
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
    underlays: Vec<PaintQuad>, // 代码块底色 / 选区 / 勾选框 / 表格底（先画）
    overlays: Vec<PaintQuad>,  // 分割线 / 引用条 / 强调条 / 表格线 / 光标
    table_rows: Vec<TableRowPaint>,
    images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)>,
}

/// 表格一行的绘制数据（网格线与单元格文本在 paint 阶段绘制）。
struct TableRowPaint {
    row_bounds: Bounds<Pixels>,
    cells: Vec<String>,
    alignments: Vec<nmd_core::TableAlignment>,
    is_header: bool,
    /// 分隔行标记（M2 表格编辑用）。
    #[allow(dead_code)]
    separator_row: bool,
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
                let base = f32::from(view.doc.block_at(ls).map_or(base_size, |index| {
                    block_font_size(&view.doc.block(index).kind, base_size)
                })) * 1.45;
                // 图片行：用缓存里的已显示高度估算（未加载时按默认行高）
                match view.doc.block_at(ls) {
                    Some(index)
                        if matches!(view.doc.block(index).kind, BlockKind::Image { .. }) =>
                    {
                        let url = match &view.doc.block(index).kind {
                            BlockKind::Image { url, .. } => {
                                resolve_image_url(
                                    url,
                                    view.path.as_ref().and_then(|p| p.parent()),
                                )
                            }
                            _ => String::new(),
                        };
                        view.image_cache.get(&url).and_then(|c| c.as_ref()).map_or(
                            base + LINE_GAP,
                            |(_, _, h)| *h as f32 * 1.0 + LINE_GAP + 4.0,
                        )
                    }
                    _ => base + LINE_GAP,
                }
            })
            .sum();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(total).into();
        (window.request_layout(style, [], cx), ())
    }

    #[allow(unused_assignments, unused_mut)]
    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (theme, settings) = {
            let view = self.view.read(cx);
            let theme = theme_for_mode(view.settings.theme_mode, window.appearance());
            (theme, view.settings.clone())
        };
        // 读取视图状态（Document 克隆廉价：rope 为 Arc）
        let (doc, sel, marked_range, mut rendered, rendered_dirty, doc_dir, mut image_cache, preview_mode, matches, match_index) = {
            let view = self.view.read(cx);
            (
                view.doc.clone(),
                view.sel,
                view.marked_range.clone(),
                view.rendered.clone(),
                view.rendered_dirty,
                view.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)),
                view.image_cache.clone(),
                view.preview_mode,
                view.matches.clone(),
                view.match_index,
            )
        };
        let view_state_doc_dir = doc_dir;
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
        let mut table_rows: Vec<TableRowPaint> = Vec::new();
        let mut images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)> = Vec::new();
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let syntect_theme_name = syntect_theme_name(dark);
        let mut code_highlighter: Option<syntect::easy::HighlightLines> = None;
        let mut prev_code_block: Option<usize> = None;
        let mut y = bounds.origin.y;

        for line in 0..doc.line_count() {
            let line_start = doc.line_start(line);
            let line_end = doc.line_end(line);
            let block = doc.block_at(line_start);
            // 预览模式：左栏全部源码态（渲染交给右侧预览面板）
            let is_source = preview_mode
                || block.is_none_or(|index| {
                    Some(index) == active_block
                        || matches!(doc.block(index).kind, BlockKind::CodeBlock { .. })
                });

            let kind = block.map(|index| doc.block(index).kind.clone());
            let is_active = block.is_some() && block == active_block;

            let font_size = kind
                .as_ref()
                .map_or(base_size, |kind| block_font_size(kind, base_size));
            let _indent = block_indent(kind.as_ref(), is_source);
            let base_line_h = line_height_of(font_size);

            // 各类型的行内容与行高
            let mut line_h = base_line_h;
            let mut shaped: Option<ShapedLine> = None;
            let _entry_kind = kind.clone();

            if is_source {
                // 源码态：源行 + 行内辅助色（表格/图片/分割线行也显示源码）
                let text = doc.text_slice(line_start..line_end);
                let is_code = matches!(kind.as_ref(), Some(BlockKind::CodeBlock { .. }));
                let runs = if is_code {
                    // 代码块：块首换高亮器，行进式高亮（跨行状态保留）
                    let index = block.unwrap();
                    if prev_code_block != Some(index) {
                        let lang = match kind.as_ref() {
                            Some(BlockKind::CodeBlock { info }) => info.as_deref(),
                            _ => None,
                        };
                        code_highlighter = Some(syntect::easy::HighlightLines::new(
                            code_syntax(lang),
                            &theme_set().themes[syntect_theme_name],
                        ));
                        prev_code_block = Some(index);
                    }
                    code_highlighter
                        .as_mut()
                        .map(|hl| code_line_runs(hl, &text, &theme, &settings.mono_font))
                        .unwrap_or_default()
                } else {
                    code_highlighter = None;
                    prev_code_block = None;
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
                    let (font, color, _indent) = line_visual(
                        &theme,
                        kind.as_ref(),
                        is_active,
                        base_font.clone(),
                        &settings.mono_font,
                    );
                    let runs = runs_from_spans(&theme, &text, &spans, font, color, 0, &settings.mono_font);
                    let mut runs = runs;
                    if let Some(marked) = &marked_range {
                        apply_mark_underline(&theme, &mut runs, &text, marked, line_start);
                    }
                    runs
                };
                let indent = block_indent(kind.as_ref(), true);
                let origin = point(bounds.origin.x + px(indent), y);
                let width = bounds.size.width - px(indent);
                shaped = Some(
                    window
                        .text_system()
                        .shape_line(SharedString::from(text), font_size, &runs, None),
                );
                entries.push(LineEntry {
                    shaped,
                    origin,
                    width,
                    font_size,
                    height: line_h,
                    kind: kind.clone(),
                });
                y += line_h + px(LINE_GAP);
                continue;
            }

            match kind.as_ref() {
                Some(BlockKind::Table { .. }) => {
                    // 表格渲染态：本行 = 表格的一行，网格在 paint 阶段绘制
                    let index = block.unwrap();
                    let table = doc.block(index);
                    let first_line = doc.line_of(table.start);
                    let row = line - first_line;
                    let text = doc.text_slice(line_start..line_end);
                    let cells = split_table_cells(&text);
                    if let Some(alignments) = table_alignments(&kind).cloned() {
                        table_rows.push(TableRowPaint {
                            row_bounds: Bounds::new(
                                point(bounds.origin.x, y),
                                size(bounds.size.width, base_line_h),
                            ),
                            cells,
                            alignments,
                            is_header: row == 0,
                            separator_row: row == 1,
                        });
                    }
                    entries.push(LineEntry {
                        shaped: None,
                        origin: point(bounds.origin.x, y),
                        width: bounds.size.width,
                        font_size,
                        height: base_line_h,
                        kind: kind.clone(),
                    });
                    y += base_line_h + px(LINE_GAP);
                }
                Some(BlockKind::Image { alt, url }) => {
                    // 图片渲染态：加载（带缓存）+ 等比缩放到可用宽度
                    let img_key = resolve_image_url(url, view_state_doc_dir.as_deref());
                    let cached = cached_image(&mut image_cache, &img_key);
                    match &cached {
                        Some((render_image, src_w, src_h)) => {
                            let avail = bounds.size.width - px(12.);
                            let max_h = px(320.);
                            let scale = (f32::from(avail) / *src_w as f32)
                                .min(f32::from(max_h) / *src_h as f32)
                                .min(1.0);
                            let disp_w = px(*src_w as f32 * scale);
                            let disp_h = px(*src_h as f32 * scale);
                            let origin = point(bounds.origin.x + px(6.), y);
                            images.push((
                                render_image.clone(),
                                Bounds::new(origin, size(disp_w, disp_h)),
                            ));
                            entries.push(LineEntry {
                                shaped: None,
                                origin,
                                width: disp_w,
                                font_size,
                                height: disp_h,
                                kind: kind.clone(),
                            });
                            y += disp_h + px(LINE_GAP);
                        }
                        None => {
                            // 加载失败：绘制占位行
                            let placeholder = format!("🖼 无法加载图片：{alt}（{url}）");
                            let runs = vec![TextRun {
                                len: placeholder.len(),
                                font: base_font.clone(),
                                color: rgb(theme.muted).into(),
                                background_color: None,
                                underline: None,
                                strikethrough: None,
                            }];
                            shaped = Some(
                                window.text_system().shape_line(
                                    SharedString::from(placeholder),
                                    font_size,
                                    &runs,
                                    None,
                                ),
                            );
                            entries.push(LineEntry {
                                shaped,
                                origin: point(bounds.origin.x, y),
                                width: bounds.size.width,
                                font_size,
                                height: line_h,
                                kind: kind.clone(),
                            });
                            y += line_h + px(LINE_GAP);
                        }
                    }
                }
                Some(BlockKind::ThematicBreak) => {
                    // 渲染态分割线：横线由块级图形绘制；行占位
                    entries.push(LineEntry {
                        shaped: None,
                        origin: point(bounds.origin.x, y),
                        width: bounds.size.width,
                        font_size,
                        height: base_line_h,
                        kind: kind.clone(),
                    });
                    y += base_line_h + px(LINE_GAP);
                }
                _ => {
                    // 其余块渲染态：剥离标记的排版行（原逻辑）
                    let index = block.unwrap();
                    let block_info = doc.block(index);
                    let first_line = doc.line_of(block_info.start);
                    let last_line =
                        doc.line_of(block_info.end.saturating_sub(1).max(block_info.start));
                    let line_in_block = line - first_line;
                    let source_count = last_line - first_line + 1;
                    let rendered_lines: Vec<&str> = rendered
                        .get(index)
                        .map(|r| r.lines().collect())
                        .unwrap_or_default();
                    if rendered_lines.len() == source_count
                        && let Some(content) = rendered_lines.get(line_in_block)
                    {
                        let line_off: usize = rendered
                            .get(index)
                            .map(|r| {
                                r.text.split('\n').take(line_in_block).map(|l| l.len() + 1).sum()
                            })
                            .unwrap_or(0);
                        let spans = rendered
                            .get(index)
                            .map(|r| spans_for_line(&r.spans, line_off, line_off + content.len()))
                            .unwrap_or_default();
                        let (font, color, indent) = line_visual(
                            &theme,
                            kind.as_ref(),
                            false,
                            base_font.clone(),
                            &settings.mono_font,
                        );
                        let origin = point(bounds.origin.x + px(indent), y);
                        let width = bounds.size.width - px(indent);
                        let prefix = item_prefix(&kind, line == first_line);
                        let full_text = format!("{prefix}{content}");
                        let runs = runs_from_spans(
                            &theme,
                            &full_text,
                            &spans,
                            font,
                            color,
                            prefix.len(),
                            &settings.mono_font,
                        );
                        shaped = Some(
                            window.text_system().shape_line(
                                SharedString::from(full_text),
                                font_size,
                                &runs,
                                None,
                            ),
                        );
                        entries.push(LineEntry {
                            shaped,
                            origin,
                            width,
                            font_size,
                            height: line_h,
                            kind: kind.clone(),
                        });
                        // 任务列表勾选框（首行；框贴编辑区左缘）
                        if line == first_line
                            && let Some(BlockKind::ListItem(nmd_core::ListMarker::Task {
                                checked,
                                ..
                            })) = kind.as_ref()
                        {
                            let box_size = px(14.);
                            let box_y = origin.y + (line_h - box_size) / 2.;
                            let box_bounds = Bounds::new(
                                point(bounds.origin.x + px(8.), box_y),
                                size(box_size, box_size),
                            );
                            if *checked {
                                underlays.push(fill(box_bounds, rgb(theme.blue)));
                            } else {
                                underlays.push(fill(box_bounds, rgb(theme.checkbox_unchecked)));
                            }
                        }
                        y += line_h + px(LINE_GAP);
                    } else {
                        // 行数不一致兜底：源码态
                        let text = doc.text_slice(line_start..line_end);
                        shaped = Some(
                            window.text_system().shape_line(
                                SharedString::from(text.clone()),
                                font_size,
                                &[TextRun {
                                    len: text.len(),
                                    font: base_font.clone(),
                                    color: rgb(theme.fg).into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }],
                                None,
                            ),
                        );
                        entries.push(LineEntry {
                            shaped,
                            origin: point(bounds.origin.x, y),
                            width: bounds.size.width,
                            font_size,
                            height: line_h,
                            kind: kind.clone(),
                        });
                        y += line_h + px(LINE_GAP);
                    }
                }
            }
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
                        size(px(x1 - f32::from(x0)), entry.height),
                    ),
                    rgb(theme.selection),
                ));
            }
        }

        // 查找匹配高亮（当前匹配蓝、其余黄）
        if !matches.is_empty() {
            for (index, match_range) in matches.iter().enumerate() {
                for (line, entry) in entries.iter().enumerate() {
                    let ls = doc.line_start(line);
                    let le = ls + entry.shaped.as_ref().map_or(0, |shaped| shaped.len());
                    let start = match_range.start.max(ls);
                    let end = match_range.end.min(le);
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
                    let color = if index == match_index {
                        rgba(0x89b4fa70)
                    } else {
                        rgba(0xe5c07b40)
                    };
                    underlays.push(fill(
                        Bounds::new(
                            point(entry.origin.x + x0, entry.origin.y),
                            size(px(x1 - f32::from(x0)), entry.height),
                        ),
                        color,
                    ));
                }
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
                    size(px(2.), entry.height),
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
        self.view.update(cx, |view, _| {
            view.image_cache = image_cache;
        });

        PrepaintState {
            entries,
            underlays,
            overlays,
            table_rows,
            images,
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
                    .paint(entry.origin, entry.height, window, cx)
                    .unwrap();
            }
        }
        for quad in prepaint.overlays.drain(..) {
            window.paint_quad(quad);
        }
        // 表格网格 + 单元格文本
        let theme = {
            let view = self.view.read(cx);
            theme_of_window(window, &view.settings)
        };
        for row in &prepaint.table_rows {
            paint_table_row(row, window, cx, &theme);
        }
        for (image, bounds) in &prepaint.images {
            let _ = window.paint_image(*bounds, Corners::default(), image.clone(), 0, false);
        }

        let entries = std::mem::take(&mut prepaint.entries);
        self.view.update(cx, |view, _cx| {
            view.entries = entries;
        });
    }
}

/// paint 阶段取主题（与 prepaint 同源：设置覆盖 + 窗口外观）。
fn theme_of_window(window: &Window, settings: &UiSettings) -> Theme {
    theme_for_mode(settings.theme_mode, window.appearance())
}

/// 表格单行绘制：底色、网格线、单元格文本（v1 单行截断，不换行）。
fn paint_table_row(row: &TableRowPaint, window: &mut Window, cx: &mut App, theme: &Theme) {
    let bounds = row.row_bounds;
    let line_h = bounds.size.height;
    let columns = row.alignments.len().max(1);
    let col_w = bounds.size.width / columns as f32;

    // 表头底色
    if row.is_header {
        window.paint_quad(fill(bounds, rgb(theme.body_bg)));
    }

    // 单元格文本
    let font = gpui::font("Noto Sans CJK SC");
    let mut font = font;
    if row.is_header {
        font.weight = gpui::FontWeight(700.);
    }
    for (col, cell) in row.cells.iter().enumerate().take(columns) {
        let x = bounds.left() + col_w * col as f32 + px(8.);
        let run = TextRun {
            len: cell.len(),
            font: font.clone(),
            color: rgb(theme.fg).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let shaped = window.text_system().shape_line(
            SharedString::from(cell.clone()),
            px(15.),
            &[run],
            Some(col_w - px(16.)),
        );
        // 对齐：v1 统一左对齐（列宽 = 均分；Center/Right 的偏移在 M2 精化）
        let _ = row.alignments.get(col);
        shaped
            .paint(point(x, bounds.top() + px(4.)), line_h, window, cx)
            .unwrap();
    }

    // 网格线：列分隔 + 行分隔
    for col in 1..columns {
        let x = bounds.left() + col_w * col as f32;
        window.paint_quad(fill(
            Bounds::new(point(x, bounds.top()), size(px(1.), line_h)),
            rgb(theme.overlay),
        ));
    }
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.left(), bounds.bottom() - px(1.)),
            size(bounds.size.width, px(1.)),
        ),
        rgb(theme.overlay),
    ));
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

/// 行的视觉样式：字体、颜色、缩进（块级图形由第二遍统一绘制）。
#[allow(clippy::type_complexity)]
fn line_visual(
    theme: &Theme,
    kind: Option<&BlockKind>,
    is_active: bool,
    base_font: gpui::Font,
    mono_font: &str,
) -> (gpui::Font, gpui::Hsla, f32) {
    let color = if is_active {
        rgb(theme.fg).into()
    } else {
        rgb(theme.muted).into()
    };
    match kind {
        Some(BlockKind::Heading { .. }) => {
            let mut font = base_font;
            font.weight = gpui::FontWeight(700.);
            (font, rgb(theme.fg).into(), 0.)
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
        Some(BlockKind::ListItem(_)) => (base_font, color, 16.),
        _ => (base_font, color, 0.),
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
            font.family = mono_font.to_string().into();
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

/// 表格行切分单元格：去掉首尾空段，逐格 trim。
fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    let inner = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let inner = inner.strip_suffix('|').unwrap_or(inner);
    inner
        .split('|')
        .map(|cell| cell.trim().to_string())
        .collect()
}

/// 从块类型取表格对齐（非表格返回 None）。
fn table_alignments(kind: &Option<BlockKind>) -> Option<&Vec<nmd_core::TableAlignment>> {
    match kind.as_ref()? {
        BlockKind::Table { alignments } => Some(alignments),
        _ => None,
    }
}

/// 解析图片 url 到加载键：绝对路径 / file:// / 相对文档目录 / 工作目录。
fn resolve_image_url(url: &str, doc_dir: Option<&Path>) -> String {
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

/// 加载并解码图片（带缓存；失败缓存 None 避免重复 IO）。
fn load_image(cache: &mut ImageCache, key: &str) -> Option<(Arc<gpui::RenderImage>, u32, u32)> {
    if let Some(hit) = cache.get(key) {
        return hit.clone();
    }
    let loaded = (|| {
        let bytes = std::fs::read(key).ok()?;
        let format = image::ImageFormat::from_path(key).ok()?;
        let decoded = image::load_from_memory_with_format(&bytes, format).ok()?;
        let mut buffer = decoded.into_rgba8();
        let (w, h) = (buffer.width(), buffer.height());
        // RGBA → BGRA（gpui 渲染管线要求）
        for pixel in buffer.as_chunks_mut::<4>().0 {
            pixel.swap(0, 2);
        }
        let frame = image::Frame::new(buffer);
        let render_image = gpui::RenderImage::new(smallvec::smallvec![frame]);
        Some((std::sync::Arc::new(render_image), w, h))
    })();
    cache.insert(key.to_string(), loaded.clone());
    loaded
}

/// 视图缓存的便捷入口（委托 load_image）。
fn cached_image(cache: &mut ImageCache, key: &str) -> Option<(Arc<gpui::RenderImage>, u32, u32)> {
    load_image(cache, key)
}



/// 大纲面板：标题层级缩进，点击跳转到对应块（光标进入即激活编辑态）。
fn outline_panel(
    theme: &Theme,
    entries: &[(u8, String, usize)],
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let rows: Vec<gpui::AnyElement> = if entries.is_empty() {
        vec![div()
            .px_3()
            .py_1()
            .text_sm()
            .text_color(rgb(theme.muted))
            .child("（暂无标题 —— 用 # 开头的行生成大纲）")
            .into_any_element()]
    } else {
        entries
            .iter()
            .map(|(level, text, offset)| {
                let indent = px((*level as f32 - 1.) * 14.);
                let entry = *offset;
                let text_color = if *level == 1 {
                    rgb(theme.fg)
                } else {
                    rgb(theme.muted)
                };
                div()
                    .id(SharedString::from(format!("outline-{}", entry)))
                    .pl(indent)
                    .pr_2()
                    .py_0p5()
                    .rounded_md()
                    .text_size(px(15.))
                    .text_color(text_color)
                    .hover(|style| style.bg(rgb(theme.body_bg)))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            this.jump_to_heading(entry, cx);
                        }),
                    )
                    .child(text.clone())
                    .into_any_element()
            })
            .collect()
    };
    div()
        .w(px(224.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_2()
        .rounded_md()
        .bg(rgb(theme.surface))
        .id("outline-scroll")
        .overflow_y_scroll()
        .children(rows)
        .into_any_element()
}

// ---------------------------------------------------------------------------
// PreviewPane：双栏预览右栏（全文渲染态；源行 1:1 映射，点击跳转）
// ---------------------------------------------------------------------------

struct PreviewPane {
    view: Entity<BlockPrototype>,
}

struct PreviewPrepaintState {
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>,
    overlays: Vec<PaintQuad>,
    table_rows: Vec<TableRowPaint>,
    images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)>,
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
        let view = self.view.read(cx);
        let count = view.doc.line_count();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let total: f32 = (0..count)
            .map(|line| {
                let ls = view.doc.line_start(line);
                match view.doc.block_at(ls) {
                    Some(index)
                        if matches!(view.doc.block(index).kind, BlockKind::Image { .. }) =>
                    {
                        let url = match &view.doc.block(index).kind {
                            BlockKind::Image { url, .. } => resolve_image_url(
                                url,
                                view.path.as_ref().and_then(|p| p.parent()),
                            ),
                            _ => String::new(),
                        };
                        view.image_cache.get(&url).and_then(|c| c.as_ref()).map_or(
                            f32::from(base_size) * 1.45 + LINE_GAP,
                            |(_, _, h)| *h as f32 + LINE_GAP,
                        )
                    }
                    _ => f32::from(base_size) * 1.45 + LINE_GAP,
                }
            })
            .sum();
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = px(total).into();
        (window.request_layout(style, [], cx), ())
    }

    #[allow(unused_assignments, unused_mut)]
    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let (settings, theme) = {
            let view = self.view.read(cx);
            let theme = theme_for_mode(view.settings.theme_mode, window.appearance());
            (view.settings.clone(), theme)
        };
        let (doc, mut rendered, rendered_dirty, doc_dir, mut image_cache) = {
            let view = self.view.read(cx);
            (
                view.doc.clone(),
                view.rendered.clone(),
                view.rendered_dirty,
                view.path.as_ref().and_then(|p| p.parent().map(Path::to_path_buf)),
                view.image_cache.clone(),
            )
        };
        let base_font = window.text_style().font();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());

        let cache_stale = rendered_dirty || rendered.len() != doc.block_count();
        if cache_stale {
            rendered = doc
                .blocks()
                .iter()
                .enumerate()
                .map(|(index, block)| match &block.kind {
                    BlockKind::CodeBlock { .. } => RenderedInline::default(),
                    _ => parse_inline(&doc.block_text(index)).1,
                })
                .collect();
        }
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let syntect_theme_name = syntect_theme_name(dark);
        let mut code_highlighter: Option<syntect::easy::HighlightLines> = None;
        let mut prev_code_block: Option<usize> = None;

        let mut entries = Vec::with_capacity(doc.line_count());
        let mut underlays = Vec::new();
        let mut overlays = Vec::new();
        let mut table_rows: Vec<TableRowPaint> = Vec::new();
        let mut images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)> = Vec::new();
        let mut y = bounds.origin.y;

        for line in 0..doc.line_count() {
            let line_start = doc.line_start(line);
            let line_end = doc.line_end(line);
            let block = doc.block_at(line_start);
            let font_size = block
                .as_ref()
                .map_or(base_size, |index| {
                    block_font_size(&doc.block(*index).kind, base_size)
                });
            let base_line_h = line_height_of(font_size);
            let mut line_h = base_line_h;
            let mut shaped: Option<ShapedLine> = None;

            let Some(index) = block else {
                // 分隔空行
                entries.push(LineEntry {
                    shaped: None,
                    origin: point(bounds.origin.x, y),
                    width: bounds.size.width,
                    font_size,
                    height: base_line_h,
                    kind: None,
                });
                y += base_line_h + px(LINE_GAP);
                if line_end >= doc.len_bytes() {
                    break;
                }
                continue;
            };
            let block_info = doc.block(index);
            let first_line = doc.line_of(block_info.start);
            let line_in_block = line - first_line;
            let kind = block_info.kind.clone();

            match &kind {
                BlockKind::CodeBlock { info } => {
                    if prev_code_block != Some(index) {
                        code_highlighter = Some(syntect::easy::HighlightLines::new(
                            code_syntax(info.as_deref()),
                            &theme_set().themes[syntect_theme_name],
                        ));
                        prev_code_block = Some(index);
                    }
                    let text = doc.text_slice(line_start..line_end);
                    let runs = code_highlighter
                        .as_mut()
                        .map(|hl| code_line_runs(hl, &text, &theme, &settings.mono_font))
                        .unwrap_or_default();
                    shaped = Some(
                        window.text_system().shape_line(
                            SharedString::from(text),
                            font_size,
                            &runs,
                            None,
                        ),
                    );
                }
                BlockKind::ThematicBreak => {
                    overlays.push(fill(
                        Bounds::new(
                            point(bounds.origin.x + px(4.), y + base_line_h / 2.),
                            size(bounds.size.width - px(8.), px(1.)),
                        ),
                        rgb(theme.overlay),
                    ));
                }
                BlockKind::Table { alignments } => {
                    let text = doc.text_slice(line_start..line_end);
                    table_rows.push(TableRowPaint {
                        row_bounds: Bounds::new(
                            point(bounds.origin.x, y),
                            size(bounds.size.width, base_line_h),
                        ),
                        cells: split_table_cells(&text),
                        alignments: alignments.clone(),
                        is_header: line_in_block == 0,
                        separator_row: line_in_block == 1,
                    });
                }
                BlockKind::Image { alt, url } => {
                    if line_in_block == 0 {
                        let key = resolve_image_url(url, doc_dir.as_deref());
                        match cached_image(&mut image_cache, &key) {
                            Some((render_image, src_w, src_h)) => {
                                let avail = bounds.size.width - px(12.);
                                let max_h = px(320.);
                                let scale = (f32::from(avail) / src_w as f32)
                                    .min(f32::from(max_h) / src_h as f32)
                                    .min(1.0);
                                let disp_w = px(src_w as f32 * scale);
                                let disp_h = px(src_h as f32 * scale);
                                line_h = disp_h;
                                images.push((
                                    render_image.clone(),
                                    Bounds::new(
                                        point(bounds.origin.x + px(6.), y),
                                        size(disp_w, disp_h),
                                    ),
                                ));
                            }
                            None => {
                                let placeholder = format!("🖼 无法加载图片：{alt}（{url}）");
                                let runs = vec![TextRun {
                                    len: placeholder.len(),
                                    font: base_font.clone(),
                                    color: rgb(theme.muted).into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }];
                                shaped = Some(
                                    window.text_system().shape_line(
                                        SharedString::from(placeholder),
                                        font_size,
                                        &runs,
                                        None,
                                    ),
                                );
                            }
                        }
                    }
                }
                _ => {
                    // 段落/标题/列表/引用：渲染态文本
                    let rendered_lines: Vec<&str> = rendered
                        .get(index)
                        .map(|r| r.lines().collect())
                        .unwrap_or_default();
                    let source_count =
                        doc.line_of(block_info.end.saturating_sub(1).max(block_info.start))
                            - first_line
                            + 1;
                    if rendered_lines.len() == source_count
                        && let Some(content) = rendered_lines.get(line_in_block)
                    {
                        let line_off: usize = rendered
                            .get(index)
                            .map(|r| {
                                r.text.split('\n').take(line_in_block).map(|l| l.len() + 1).sum()
                            })
                            .unwrap_or(0);
                        let spans = rendered
                            .get(index)
                            .map(|r| spans_for_line(&r.spans, line_off, line_off + content.len()))
                            .unwrap_or_default();
                        let (font, color, _indent) = line_visual(
                            &theme,
                            Some(&kind),
                            false,
                            base_font.clone(),
                            &settings.mono_font,
                        );
                        let prefix = item_prefix(&Some(kind.clone()), line_in_block == 0);
                        let full_text = format!("{prefix}{content}");
                        let runs = runs_from_spans(
                            &theme,
                            &full_text,
                            &spans,
                            font,
                            color,
                            prefix.len(),
                            &settings.mono_font,
                        );
                        shaped = Some(
                            window.text_system().shape_line(
                                SharedString::from(full_text),
                                font_size,
                                &runs,
                                None,
                            ),
                        );
                    }
                }
            }

            entries.push(LineEntry {
                shaped,
                origin: point(bounds.origin.x, y),
                width: bounds.size.width,
                font_size,
                height: line_h,
                kind: Some(kind),
            });
            y += line_h + px(LINE_GAP);
        }

        // 缓存写回
        self.view.update(cx, |view, _| {
            view.preview_entries = entries
                .iter()
                .map(|entry| (entry.origin, entry.height))
                .collect();
            if cache_stale {
                view.rendered = rendered;
                view.rendered_dirty = false;
            }
            view.image_cache = image_cache;
        });

        PreviewPrepaintState {
            entries,
            underlays,
            overlays,
            table_rows,
            images,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let theme = {
            let view = self.view.read(cx);
            theme_of_window(window, &view.settings)
        };
        for quad in prepaint.underlays.drain(..) {
            window.paint_quad(quad);
        }
        for row in &prepaint.table_rows {
            paint_table_row(row, window, cx, &theme);
        }
        for entry in &prepaint.entries {
            if let Some(shaped) = &entry.shaped {
                shaped.paint(entry.origin, entry.height, window, cx).unwrap();
            }
        }
        for (image, bounds) in &prepaint.images {
            let _ = window.paint_image(*bounds, Corners::default(), image.clone(), 0, false);
        }
        for quad in prepaint.overlays.drain(..) {
            window.paint_quad(quad);
        }
    }
}

/// 查找替换栏：查询/替换输入框 + 匹配计数 + 导航/替换按钮。
#[allow(clippy::too_many_arguments)]
fn search_bar(
    theme: &Theme,
    query_input: &Entity<TextInput>,
    replace_input: &Entity<TextInput>,
    match_label: &str,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    fn small_button(
        theme: &Theme,
        label: &str,
        handler: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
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
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    handler(this, event, window, cx);
                }),
            )
            .child(label.to_string())
            .into_any_element()
    }

    div()
        .flex()
        .flex_row()
        .gap_2()
        .items_center()
        .child(query_input.clone())
        .child(
            div()
                .px_2()
                .text_sm()
                .text_color(rgb(theme.muted))
                .min_w(px(64.))
                .child(match_label.to_string()),
        )
        .child(small_button(theme, "↑", |this, _, window, cx| {
            this.search_prev(&SearchPrev, window, cx)
        }, cx))
        .child(small_button(theme, "↓", |this, _, window, cx| {
            this.search_next(&SearchNext, window, cx)
        }, cx))
        .child(replace_input.clone())
        .child(small_button(theme, "替换", |this, _, window, cx| {
            this.replace_current_action(&ReplaceCurrent, window, cx)
        }, cx))
        .child(small_button(theme, "全部替换", |this, _, window, cx| {
            this.replace_all_action(&ReplaceAll, window, cx)
        }, cx))
        .child(small_button(theme, "×", |this, _, window, cx| {
            this.search_close_action(&SearchClose, window, cx)
        }, cx))
        .into_any_element()
}



/// 设置面板：字体/字号/主题 + AI 参数（TextInput），含保存按钮。
#[allow(clippy::too_many_arguments)]
fn settings_panel(
    theme: &Theme,
    settings: &UiSettings,
    _query_input: &Entity<TextInput>,
    _replace_input: &Entity<TextInput>,
    ai_endpoint_input: &Entity<TextInput>,
    ai_model_input: &Entity<TextInput>,
    ai_key_input: &Entity<TextInput>,
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let _ = cx;
    // 初始化 AI 输入框为当前设置值（仅首次显示时同步）
    let ep = settings.ai_endpoint.clone();
    let model = settings.ai_model.clone();
    ai_endpoint_input.update(cx, move |input, cx_inner| {
        if input.content().is_empty() {
            input.set_content(ep, cx_inner);
        }
    });
    ai_model_input.update(cx, move |input, cx_inner| {
        if input.content().is_empty() {
            input.set_content(model, cx_inner);
        }
    });

    fn setting_row(
        theme: &Theme,
        label: &str,
        value_element: gpui::AnyElement,
    ) -> gpui::AnyElement {
        div()
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .py_1()
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(theme.fg))
                    .child(label.to_string()),
            )
            .child(value_element)
            .into_any_element()
    }

    fn cycle_value(
        theme: &Theme,
        value: String,
        on_click: impl Fn(
            &mut BlockPrototype,
            &MouseDownEvent,
            &mut Window,
            &mut Context<BlockPrototype>,
        ) + 'static,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(rgb(theme.body_bg))
            .text_sm()
            .text_color(rgb(theme.blue))
            .hover(|style| style.text_color(rgb(theme.fg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    on_click(this, event, window, cx);
                }),
            )
            .child(value)
            .into_any_element()
    }

    fn text_input_row(
        theme: &Theme,
        label: &str,
        input: &Entity<TextInput>,
        cx: &mut Context<BlockPrototype>,
    ) -> gpui::AnyElement {
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .py_1()
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(label.to_string()),
            )
            .child(input.clone())
            .into_any_element()
    }

    let size_value = format!("{:.0} px", settings.base_font_size);

    div()
        .id("settings-scroll")
        .w(px(380.))
        .max_h(px(480.))
        .flex()
        .flex_col()
        .gap_1()
        .p_3()
        .rounded_md()
        .bg(rgb(theme.surface))
        .border_1()
        .border_color(rgb(theme.overlay))
        .shadow_lg()
        // 标题
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("外观"),
        )
        // 字体设置
        .child(setting_row(
            theme,
            "正文字体",
            cycle_value(
                theme,
                settings.body_font.clone(),
                |this, event, window, cx| this.cycle_body_font(event, window, cx),
                cx,
            ),
        ))
        .child(setting_row(
            theme,
            "等宽字体",
            cycle_value(
                theme,
                settings.mono_font.clone(),
                |this, event, window, cx| this.cycle_mono_font(event, window, cx),
                cx,
            ),
        ))
        // 字号步进
        .child(setting_row(
            theme,
            "字号",
            div()
                .flex()
                .flex_row()
                .gap_1()
                .items_center()
                .child(
                    div()
                        .px_2()
                        .rounded_md()
                        .bg(rgb(theme.body_bg))
                        .text_color(rgb(theme.blue))
                        .text_sm()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                this.font_size_down(event, window, cx);
                            }),
                        )
                        .child("−"),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(theme.fg))
                        .child(size_value),
                )
                .child(
                    div()
                        .px_2()
                        .rounded_md()
                        .bg(rgb(theme.body_bg))
                        .text_color(rgb(theme.blue))
                        .text_sm()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                this.font_size_up(event, window, cx);
                            }),
                        )
                        .child("＋"),
                )
                .into_any_element(),
        ))
        // 主题
        .child(setting_row(
            theme,
            "主题",
            cycle_value(
                theme,
                settings.theme_mode.label().to_string(),
                |this, event, window, cx| this.cycle_theme(event, window, cx),
                cx,
            ),
        ))
        // 分隔线
        .child(
            div()
                .h(px(1.))
                .bg(rgb(theme.overlay))
                .my_2(),
        )
        // AI 设置标题
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child("AI 辅助写作（OpenAI 兼容端点）"),
        )
        // AI 参数 TextInput
        .child(text_input_row(theme, "API 端点", ai_endpoint_input, cx))
        .child(text_input_row(theme, "模型名", ai_model_input, cx))
        .child(text_input_row(theme, "API 密钥", ai_key_input, cx))
        // 保存 AI 设置按钮
        .child(
            div()
                .flex()
                .flex_row()
                .justify_end()
                .py_1()
                .child(
                    div()
                        .px_3()
                        .py_1()
                        .rounded_md()
                        .bg(rgb(theme.blue))
                        .text_color(rgb(theme.bg))
                        .text_sm()
                        .hover(|style| style.opacity(0.85))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                                // 从 TextInput 读值并写入设置
                                let endpoint = this.ai_endpoint_input.read(cx).content();
                                let model = this.ai_model_input.read(cx).content();
                                let key = this.ai_key_input.read(cx).content();
                                this.settings.ai_endpoint = endpoint;
                                this.settings.ai_model = model;
                                this.settings.ai_api_key = key;
                                cx.emit(EditorEvent::SettingsChanged);
                                this.set_note(Some("AI 设置已保存".into()), cx);
                                cx.notify();
                            }),
                        )
                        .child("保存 AI 设置"),
                ),
        )
        .into_any_element()
}


/// 工作区文件夹树：目录标题 + .md 文件列表（相对路径显示），点击打开。
fn workspace_tree(
    theme: &Theme,
    dir: &Path,
    files: &[PathBuf],
    cx: &mut Context<BlockPrototype>,
) -> gpui::AnyElement {
    let dir_label = dir
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dir.to_string_lossy().into_owned());

    let rows: Vec<gpui::AnyElement> = files
        .iter()
        .map(|path| {
            let rel = path
                .strip_prefix(dir)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| path.to_string_lossy().into_owned());
            let depth = rel.matches('/').count() as f32;
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let entry = path.clone();
            div()
                .id(SharedString::from(format!("ws-{}", entry.display())))
                .pl(px(8. + depth * 14.))
                .pr_2()
                .py_0p5()
                .rounded_md()
                .text_sm()
                .text_color(rgb(theme.fg))
                .hover(|style| style.bg(rgb(theme.body_bg)))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                        this.open_recent(entry.clone(), cx);
                    }),
                )
                .child(name)
                .into_any_element()
        })
        .collect();

    div()
        .w(px(200.))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .gap_0p5()
        .p_2()
        .rounded_md()
        .bg(rgb(theme.surface))
        .child(
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .pb_1()
                .child(format!("📁 {dir_label}")),
        )
        .children(rows)
        .into_any_element()
}

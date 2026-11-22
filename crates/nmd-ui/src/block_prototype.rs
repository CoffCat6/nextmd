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
    MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render, SharedString, Style,
    TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine, actions, div, fill,
    prelude::*, rgb,
};
use nmd_core::{
    BlockKind, Document, InlineSpan, InlineStyle, RenderedInline, inline::parse_inline,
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
        ReplaceAll, ExportPdf, ExportDocx, OpenFolder, CloseTab, TogglePerf,
        Heading1, Heading2, Heading3, Heading4, Heading5, Heading6, BodyText,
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
    /// 立即落盘一份内容（关闭脏标签前抢救：恢复快照总是写，有路径则保存）。
    SaveSnapshot {
        path: Option<std::path::PathBuf>,
        content: String,
    },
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
    /// 打开设置窗口。
    SettingsWindow,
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
    /// 快照时是否有未保存修改（切换标签须保留；关闭脏标签前先落盘）。
    pub dirty: bool,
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

pub fn syntax_set() -> &'static syntect::parsing::SyntaxSet {
    SYNTAX_SET.get_or_init(syntect::parsing::SyntaxSet::load_defaults_newlines)
}

pub fn theme_set() -> &'static syntect::highlighting::ThemeSet {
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
    /// 渲染态缓存：按 (块 revision, 起止偏移) 校验命中（Phase 1 按块失效）。
    rendered: Vec<RenderedEntry>,
    /// 图片缓存：url → 解码结果（None = 加载失败）。加载改异步（Step G）。
    image_cache: ImageCache,
    /// 图片异步加载中去重集合。
    image_loading: std::collections::HashSet<String>,
    /// 图片缓存版本：异步加载完成 +1，触发行高表重建。
    image_version: u64,
    /// 代码块高亮缓存：(起止偏移, revision, 暗色) → 逐行 runs。
    code_runs_cache: HashMap<CodeRunsKey, Vec<Vec<TextRun>>>,
    /// 行高表（按全文行号；edit_epoch/字号/图片版本/宽度 变化时重建）。
    line_heights: Vec<f32>,
    /// 行高前缀和：prefix[i] = Σ heights[..i]，prefix[n] = 总高。
    line_prefix: Vec<f32>,
    /// 每块的首末行号（与块映射对齐；视口内块定位用）。
    block_spans: Vec<(usize, usize)>,
    /// 行高表签名：任一分量变化即重建。
    heights_sig: (u64, f32, u64, f32),
    /// 逻辑行视觉行数（wrap 后；编辑日志增量维护，Phase 2-G1）。
    visual_counts: Vec<u32>,
    /// 预览面板视觉行数（宽度不同独立维护）。
    preview_counts: Vec<u32>,
    /// 视觉行数布局签名（内容宽 + 设置代次；变化 → 全量重算）。
    counts_sig: (f32, u64),
    preview_counts_sig: (f32, u64),
    /// 设置代次（字体/字号变化 → 视觉行数全量重算）。
    settings_gen: u64,
    /// 总内容高度（缓存；request_layout 直读，不再逐行求和）。
    total_height: f32,
    /// 编辑器区最近一次内容宽度（图片等比缩放依赖）。
    editor_width: f32,
    /// 滚动控制（虚拟化视口读取与光标跟随）。
    scroll_handle: gpui::ScrollHandle,
    /// 光标变化 → 下帧渲染时滚入视口（Phase 2-G2）。
    scroll_caret: bool,
    /// 编辑区视口高度（prepaint 从 content_mask 记录）。
    viewport_h: f32,
    /// 帧耗时统计（F12 开关显示）。
    perf: Perf,
    /// 大纲缓存（edit_epoch 变化时重建）。
    outline: Vec<(u8, String, usize)>,
    outline_epoch: u64,
    /// 预览面板的独立行高表（图片缩放宽度与编辑区不同）。
    preview_heights: Vec<f32>,
    preview_prefix: Vec<f32>,
    preview_total: f32,
    preview_spans: Vec<(usize, usize)>,
    preview_sig: (u64, f32, u64, f32),
    /// 预览 entries 的首行号（虚拟化后只含可视行）。
    preview_entries_base: usize,
    /// entries 的首行号：entries[i] 对应全文行 entries_base + i（虚拟化后
    /// 只缓存可视行）。
    entries_base: usize,
    /// 渲染态任务勾选框命中区（块索引；每帧随 prepaint 重写）。
    task_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
    /// 每行布局缓存（prepaint/paint 阶段刷新，仅可视行）。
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

/// 渲染态缓存条目：(块 revision, 起止偏移, 内容)。起止偏移参与校验：
/// 块仅平移时偏移变化 → 未命中 → 可视时重解析，保证缓存 Sound。
#[derive(Debug, Clone)]
struct RenderedEntry {
    revision: u64,
    start: usize,
    end: usize,
    rendered: RenderedInline,
}

/// 代码块高亮缓存键：(起止偏移, revision, 暗色)。
type CodeRunsKey = (usize, usize, u64, bool);

/// 帧耗时统计（F12 overlay）。
#[derive(Debug, Default, Clone, Copy)]
struct Perf {
    show: bool,
    layout_us: f64,
    prepaint_us: f64,
    paint_us: f64,
    /// prepaint 指数平滑均值（抖动观测用）。
    prepaint_ema_us: f64,
    visible_lines: usize,
    total_lines: usize,
}

/// 一行的布局与绘制信息（wrap 后：一行 = N 个视觉行，Phase 2-G1）。
struct LineEntry {
    /// wrap 布局（无文本行 None；代码块 wrap_width=None 不换行）。
    wrapped: Option<WrappedLine>,
    /// 文本绘制起点（含类型缩进）。
    origin: Point<Pixels>,
    /// 可用宽度（总宽 - 缩进；换行宽度）。
    width: Pixels,
    font_size: Pixels,
    /// 视觉行距（字号×1.45 + LINE_GAP；rows 间距与行高表一致）。
    row_h: f32,
    /// 逻辑行总高（视觉行数 × row_h；图片行 = 图片显示高度）。
    height: Pixels,
    /// 所属块类型。
    #[allow(dead_code)]
    kind: Option<BlockKind>,
    /// 渲染行的映射信息（源码态行 / 无文本行为 None）。渲染态行的
    /// 点击与选区/匹配高亮经其中的源偏移映射精确换算（Phase 2-G3）。
    rendered_row: Option<RenderedRowInfo>,
}

/// 逻辑行的视觉行字节区间（按 wrap 边界切分）。
fn wrapped_row_ranges(wrapped: &WrappedLine) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = 0usize;
    for boundary in wrapped.wrap_boundaries() {
        let idx = wrapped.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
        out.push((start, idx));
        start = idx;
    }
    out.push((start, wrapped.len()));
    out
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
            image_cache: HashMap::new(),
            image_loading: std::collections::HashSet::new(),
            image_version: 0,
            code_runs_cache: HashMap::new(),
            line_heights: Vec::new(),
            line_prefix: vec![0.0],
            block_spans: Vec::new(),
            heights_sig: (u64::MAX, 0.0, 0, 0.0), // 首帧强制重建
            total_height: 0.0,
            visual_counts: Vec::new(),
            preview_counts: Vec::new(),
            counts_sig: (0.0, 0),
            preview_counts_sig: (0.0, 0),
            settings_gen: 0,
            editor_width: 0.0,
            scroll_handle: gpui::ScrollHandle::new(),
            scroll_caret: false,
            viewport_h: 600.0,
            perf: Perf::default(),
            outline: Vec::new(),
            outline_epoch: u64::MAX,
            preview_heights: Vec::new(),
            preview_prefix: vec![0.0],
            preview_total: 0.0,
            preview_spans: Vec::new(),
            preview_sig: (u64::MAX, 0.0, 0, 0.0),
            preview_entries_base: 0,
            entries_base: 0,
            task_boxes: Vec::new(),
            entries: Vec::new(),
            path: None,
            recents: Vec::new(),
            show_recents: false,
            show_outline: true,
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
        self.scroll_caret = true;
    }

    /// 组词中移动光标时，preedit 文本保留为普通文本。
    fn commit_mark(&mut self) {
        self.marked_range = None;
    }

    /// 编辑后钩子：渲染缓存按块 revision 自动失效，此处仅处理需即时
    /// 联动的派生状态（搜索匹配重算，原在 render 内每帧执行——Step F）。
    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        if self.search_open {
            self.recompute_matches(cx);
        }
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
        // 整体替换文档：派生缓存全部失效
        self.rendered.clear();
        self.code_runs_cache.clear();
        self.image_cache.clear();
        self.image_loading.clear();
        self.image_version += 1;
        self.heights_sig = (u64::MAX, 0.0, 0, 0.0);
        self.preview_sig = (u64::MAX, 0.0, 0, 0.0);
        self.visual_counts.clear();
        self.preview_counts.clear();
        self.counts_sig = (0.0, self.settings_gen);
        self.preview_counts_sig = (0.0, self.settings_gen);
        self.outline_epoch = u64::MAX;
        self.entries.clear();
        self.dirty = false;
        self.save_generation += 1; // 取消在途自动保存
        self.sync_col();
        cx.notify();
    }

    /// 视觉行数同步（wrap 布局核心，Phase 2-G1）：编辑日志逐条
    /// splice + 重算波及行；宽度/设置代次变化全量重算。
    /// `preview` 选择预览面板的独立状态（宽度不同、行数独立）。
    fn apply_edit_log_to_layout(
        &mut self,
        log: &nmd_core::EditLog,
        window: &mut Window,
        base_size: f32,
        preview: bool,
    ) {
        let width = if preview {
            f32::from(px(self.editor_width)) * 0.5 // 预览面板约半宽，prepaint 校正
        } else {
            self.editor_width
        };
        let (sig, counts) = if preview {
            (self.preview_counts_sig, &mut self.preview_counts)
        } else {
            (self.counts_sig, &mut self.visual_counts)
        };
        let new_sig = (width, self.settings_gen);
        let theme = theme_for_mode(self.settings.theme_mode, gpui::WindowAppearance::Light);
        let mono_font = self.settings.mono_font.clone();

        if sig != new_sig || log.overflow {
            // 全量重算（打开文档/缩放/设置变化的一次性成本）
            counts.clear();
            counts.reserve(self.doc.line_count());
            let base_font = window.text_style().font();
            for line in 0..self.doc.line_count() {
                let active_block = self.doc.block_at(self.sel.head.min(self.doc.len_bytes()));
                let count = line_visual_count(
                    &self.doc,
                    &self.rendered,
                    &theme,
                    &mono_font,
                    base_font.clone(),
                    active_block,
                    line,
                    window,
                    base_size,
                    width,
                );
                counts.push(count);
            }
            if preview {
                self.preview_counts_sig = new_sig;
            } else {
                self.counts_sig = new_sig;
            }
            return;
        }
        if log.records.is_empty() {
            return;
        }
        let active_block = self.doc.block_at(self.sel.head.min(self.doc.len_bytes()));
        let base_font = window.text_style().font();
        for record in &log.records {
            // 行数 splice（记录坐标 = 该编辑完成后的坐标，逐条应用即同步）
            match record.line_delta.cmp(&0) {
                std::cmp::Ordering::Greater => {
                    let at = record.first_line.min(counts.len());
                    counts.splice(at..at, vec![1u32; record.line_delta as usize]);
                }
                std::cmp::Ordering::Less => {
                    let start = record.first_line.min(counts.len());
                    let end = (start + (-record.line_delta) as usize).min(counts.len());
                    counts.splice(start..end, []);
                }
                std::cmp::Ordering::Equal => {}
            }
            // 重算波及行
            let last = record.last_line.min(self.doc.line_count().saturating_sub(1));
            for line in record.first_line..=last {
                if line < counts.len() {
                    counts[line] = line_visual_count(
                        &self.doc,
                        &self.rendered,
                        &theme,
                        &mono_font,
                        base_font.clone(),
                        active_block,
                        line,
                        window,
                        base_size,
                        width,
                    );
                }
            }
        }
        counts.resize(self.doc.line_count(), 1);
    }

    /// 光标滚入视口（Phase 2-G2）：内容坐标 = 行高前缀 + wrap 行内偏移；
    /// 视口 = [−offset.y, −offset.y + 视口高]。仅越界时滚动，不干扰用户。
    fn scroll_caret_into_view(&mut self) {
        let len = self.doc.len_bytes();
        let head = self.sel.head.min(len);
        let line = self.doc.line_of(head);
        let Some(&line_top) = self.line_prefix.get(line) else {
            return;
        };
        let mut content_y = line_top;
        let mut text_h = f32::from(px(18.)) * 1.45;
        // 视觉行内偏移（wrap）：用上一帧 entries 近似（差一帧可接受）
        if let Some(entry) = line
            .checked_sub(self.entries_base)
            .and_then(|index| self.entries.get(index))
        {
            if let Some(wrapped) = &entry.wrapped {
                let local = head - self.doc.line_start(line);
                if let Some(pos) =
                    wrapped.position_for_index(local, px(entry.row_h))
                {
                    content_y += f32::from(pos.y);
                }
            }
            text_h = f32::from(entry.font_size) * 1.45;
        }
        let viewport_h = self.viewport_h.max(60.0);
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let view_top = -offset_y;
        let view_bottom = view_top + viewport_h;
        if (content_y < view_top) || (content_y + text_h > view_bottom) {
            let target = if content_y < view_top {
                content_y
            } else {
                content_y + text_h - viewport_h
            };
            self.scroll_handle
                .set_offset(point(px(0.), px(-target)));
        }
    }

    /// 行高表同步（脏检测：edit_epoch/字号/图片版本/宽度任一变化 →
    /// O(行数) 纯算术重建；request_layout 直读 total，不再逐行求和）。
    fn sync_heights(&mut self, base_size: f32) {
        let sig = (
            self.doc.edit_epoch(),
            base_size,
            self.image_version,
            self.editor_width,
        );
        if sig == self.heights_sig && self.line_heights.len() == self.doc.line_count() {
            return;
        }
        let doc_dir = self
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let table = rebuild_heights(
            &self.doc,
            &self.visual_counts,
            &self.image_cache,
            doc_dir.as_deref(),
            base_size,
            self.editor_width,
        );
        self.line_heights = table.heights;
        self.line_prefix = table.prefix;
        self.block_spans = table.spans;
        self.total_height = table.total;
        self.heights_sig = sig;
    }

    /// 预览面板行高表（图片缩放宽度与编辑区不同 → 独立表）。
    fn sync_preview_heights(&mut self, base_size: f32, width: f32) {
        let sig = (self.doc.edit_epoch(), base_size, self.image_version, width);
        if sig == self.preview_sig && self.preview_heights.len() == self.doc.line_count() {
            return;
        }
        let doc_dir = self
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let table = rebuild_heights(
            &self.doc,
            &self.preview_counts,
            &self.image_cache,
            doc_dir.as_deref(),
            base_size,
            width,
        );
        self.preview_heights = table.heights;
        self.preview_prefix = table.prefix;
        self.preview_spans = table.spans;
        self.preview_total = table.total;
        self.preview_sig = sig;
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
        self.scroll_caret = true;
        cx.notify();
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        commands::move_down(&self.doc, &mut self.sel, self.desired_col, false);
        self.scroll_caret = true;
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
        self.scroll_caret = true;
        cx.notify();
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        commands::move_down(&self.doc, &mut self.sel, self.desired_col, true);
        self.scroll_caret = true;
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
        self.scroll_caret = true;
        cx.notify();
    }

    // ---- 编辑 ----

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::backspace(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn delete_forward(&mut self, _: &DeleteForward, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::enter(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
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
            self.mark_dirty(cx);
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
            self.mark_dirty(cx);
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
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        cx.notify();
    }

    fn toggle_italic(&mut self, _: &ToggleItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::wrap_selection(&mut self.doc, &mut self.sel, &mut self.history, "*", "*", now);
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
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
        cx.emit(EditorEvent::SettingsWindow);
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

    /// 当前文档的标签快照（含未保存状态）。
    fn current_snapshot(&self) -> TabSnapshot {
        TabSnapshot {
            path: self.path.clone(),
            content: self.doc.to_markdown(),
            cursor: self.sel.head.min(self.doc.len_bytes()),
            dirty: self.dirty,
        }
    }

    /// 新建标签：把当前文档快照入栈并切换到新内容。
    pub fn new_tab_with(&mut self, path: Option<&Path>, content: &str, cx: &mut Context<Self>) {
        // 快照当前标签
        let snapshot = self.current_snapshot();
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
            dirty: false,
        });
        self.active_tab = self.tabs.len() - 1;
        cx.notify();
    }

    /// 切换标签：快照当前 → 恢复目标（脏标记随快照保留）。
    pub fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        // 快照当前
        self.tabs[self.active_tab] = self.current_snapshot();
        // 恢复目标
        let target = self.tabs[index].clone();
        self.set_document(target.path.as_deref(), &target.content, cx);
        self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
        self.dirty = target.dirty;
        self.active_tab = index;
        self.sync_col();
        cx.notify();
    }

    /// 关闭标签：移除快照；若只剩一个标签则清空为未命名。
    /// 被关闭的标签若有未保存修改，先发 SaveSnapshot 抢救落盘。
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let (content, path, dirty) = if index == self.active_tab {
            (
                self.doc.to_markdown(),
                self.path.clone(),
                self.dirty,
            )
        } else {
            let tab = &self.tabs[index];
            (tab.content.clone(), tab.path.clone(), tab.dirty)
        };
        if dirty {
            cx.emit(EditorEvent::SaveSnapshot { path, content });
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

    /// 应用设置（设置窗口调用；即时生效）。
    pub fn apply_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        self.settings_gen += 1;
        cx.notify();
    }

    pub fn set_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        self.settings_gen += 1;
        cx.notify();
    }

    pub fn settings(&self) -> &UiSettings {
        &self.settings
    }

    fn toggle_preview_action(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_mode = !self.preview_mode;
        cx.notify();
    }

    /// 帧耗时 overlay 开关（F12；Phase 1 度量先行）。
    fn toggle_perf(&mut self, _: &TogglePerf, _: &mut Window, cx: &mut Context<Self>) {
        self.perf.show = !self.perf.show;
        cx.notify();
    }

    // ---- 标题级别（Ctrl+1..6 / Ctrl+0，Typora 行为） ----

    fn heading_1(&mut self, _: &Heading1, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(1, cx);
    }

    fn heading_2(&mut self, _: &Heading2, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(2, cx);
    }

    fn heading_3(&mut self, _: &Heading3, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(3, cx);
    }

    fn heading_4(&mut self, _: &Heading4, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(4, cx);
    }

    fn heading_5(&mut self, _: &Heading5, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(5, cx);
    }

    fn heading_6(&mut self, _: &Heading6, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(6, cx);
    }

    fn body_text(&mut self, _: &BodyText, _: &mut Window, cx: &mut Context<Self>) {
        self.set_heading_level(0, cx);
    }

    /// 把当前行转为 ATX 标题（level 0 = 段落）。已是该级别时回段落
    /// （toggle）；仅作用于标题/段落/空行，列表引用代码块不动。
    fn set_heading_level(&mut self, level: u8, cx: &mut Context<Self>) {
        self.commit_mark();
        let head = self.sel.head.min(self.doc.len_bytes());
        let line = self.doc.line_of(head);
        let ls = self.doc.line_start(line);
        let le = self.doc.line_end(line);
        let text = self.doc.text_slice(ls..le);
        let hashes = text.bytes().take_while(|&b| b == b'#').count();
        let is_heading = (1..=6).contains(&hashes)
            && (text.len() == hashes || text.as_bytes()[hashes] == b' ');
        if !is_heading
            && !matches!(
                self.doc.block_kind_at(head),
                Some(BlockKind::Paragraph) | None
            )
        {
            return;
        }
        let content_start = if is_heading {
            let mut idx = hashes;
            if text[idx..].starts_with(' ') {
                idx += 1;
            }
            idx
        } else {
            0
        };
        // 同级别再按一次 → 回段落
        let level = if is_heading && hashes == level as usize && level > 0 {
            0
        } else {
            level
        };
        let new_prefix = if level == 0 {
            String::new()
        } else {
            format!("{} ", "#".repeat(level as usize))
        };
        if !is_heading && level == 0 {
            return;
        }
        let now = self.now();
        let cursor_in_prefix = head < ls + content_start;
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            ls..ls + content_start,
            &new_prefix,
            now,
        );
        if cursor_in_prefix {
            self.sel = Selection::collapsed(ls + new_prefix.len());
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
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
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.matches.clear();
        self.match_index = 0;
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn jump_from_preview(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.preview_entries.iter().position(|(origin, height)| {
            event.position.y >= origin.y && event.position.y <= origin.y + *height
        }) else {
            return;
        };
        let line = self.preview_entries_base + index;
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
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.stop_propagation();
        cx.notify();
    }

    // ---- 鼠标 ----

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // 渲染态任务勾选框：点击即切换（Typora 行为，走事务可撤销）
        if let Some(&(_, block_index)) = self
            .task_boxes
            .iter()
            .rev()
            .find(|(b, _)| b.contains(&event.position))
        {
            self.toggle_task_box(block_index, cx);
            window.focus(&self.focus.clone());
            return;
        }
        let Some(line) = self.hit_line(event.position) else {
            return;
        };
        let offset = self.offset_at_point_in_line(event.position, line);
        self.commit_mark();
        // 双击选词 / 三击选行（Typora/主流编辑器行为）
        if event.click_count == 2 {
            let start = cursor::word_left(&self.doc, offset);
            let end = cursor::word_right(&self.doc, start);
            self.sel = Selection { anchor: start, head: end };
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
    fn toggle_task_box(&mut self, block_index: usize, cx: &mut Context<Self>) {
        let block = self.doc.block(block_index);
        let line = self.doc.line_of(block.start);
        let line_start = self.doc.line_start(line);
        let line_end = self.doc.line_end(line);
        let text = self.doc.text_slice(line_start..line_end);
        let Some(bracket_rel) = text.find("[ ]").or_else(|| text.find("[x]")) else {
            return;
        };
        let pos = line_start + bracket_rel + 1; // '[' 后的状态字节
        let replacement = if text[bracket_rel + 1..].starts_with('x') {
            " "
        } else {
            "x"
        };
        let cursor_before = self.sel;
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            pos..pos + 1,
            replacement,
            now,
        );
        self.sel = cursor_before; // 光标留在原处
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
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
            .map(|index| self.entries_base + index)
    }

    /// 点击 → 全局偏移。源码态行按源文本直接换算；渲染态行经
    /// `RenderedRowInfo` 的源偏移映射精确换算（Phase 2-G3，替代旧的
    /// "源行首 + 前缀 + 渲染列" 近似方案，行内标记不再引入漂移）。
    fn offset_at_point_in_line(&self, position: Point<Pixels>, line: usize) -> usize {
        let line_start = self.doc.line_start(line);
        let line_len = self.doc.line_end(line) - line_start;
        let Some(entry) = line
            .checked_sub(self.entries_base)
            .and_then(|index| self.entries.get(index))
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
            let content_index = (local - row.prefix_len)
                .min(row.content_len.saturating_sub(1));
            let source_rel = row.map.get(content_index).map_or(0, |&v| v as usize);
            return (row.block_start + source_rel).min(line_start + line_len);
        }
        line_start + local.min(line_len)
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
        self.mark_dirty(cx);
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
        self.mark_dirty(cx);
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
        let entry0 = start_line
            .checked_sub(self.entries_base)
            .and_then(|index| self.entries.get(index))?;
        let entry1 = end_line
            .checked_sub(self.entries_base)
            .and_then(|index| self.entries.get(index))?;
        let wrapped0 = entry0.wrapped.as_ref()?;
        let pitch = px(entry0.row_h);
        // wrap 后：start/end 可能落在不同视觉行，y 随行号
        let pos0 =
            wrapped0.position_for_index(range.start - self.doc.line_start(start_line), pitch)?;
        let pos1 = if start_line == end_line {
            wrapped0.position_for_index(range.end - self.doc.line_start(start_line), pitch)
        } else {
            entry1.wrapped.as_ref().and_then(|wrapped| {
                wrapped.position_for_index(range.end - self.doc.line_start(end_line), pitch)
            })
        };
        let text_h = line_height_of(entry0.font_size);
        let p1 = pos1.unwrap_or(point(px(f32::from(entry1.width)), pos0.y));
        Some(Bounds::from_corners(
            point(entry0.origin.x + pos0.x, entry0.origin.y + pos0.y),
            point(entry1.origin.x + p1.x, entry0.origin.y + pos0.y + text_h),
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
        // 派生缓存同步：编辑日志 → 视觉行数（wrap 布局）→ 行高表
        let edit_log = self.doc.take_edit_log();
        self.apply_edit_log_to_layout(&edit_log, window, self.settings.base_font_size, false);
        self.apply_edit_log_to_layout(&edit_log, window, self.settings.base_font_size, true);
        self.sync_heights(self.settings.base_font_size);
        // 光标滚入视口（行高表已同步，几何最新；每帧至多一次）
        if self.scroll_caret {
            self.scroll_caret = false;
            self.scroll_caret_into_view();
        }
        if self.outline_epoch != self.doc.edit_epoch() {
            self.outline = self.outline_entries();
            self.outline_epoch = self.doc.edit_epoch();
        }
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
                        // 查找匹配逐帧重算（查询/文档变化自动生效）
            .children(self.search_open.then(|| {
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
                                    .text_color(rgb(theme.muted))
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
                    .track_scroll(&self.scroll_handle)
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
                    .on_action(cx.listener(Self::toggle_perf))
                    .on_action(cx.listener(Self::heading_1))
                    .on_action(cx.listener(Self::heading_2))
                    .on_action(cx.listener(Self::heading_3))
                    .on_action(cx.listener(Self::heading_4))
                    .on_action(cx.listener(Self::heading_5))
                    .on_action(cx.listener(Self::heading_6))
                    .on_action(cx.listener(Self::body_text))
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
                outline_panel(&theme, &self.outline, cx)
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
    /// 本帧首个可视行（虚拟化后 entries 只含可视行，写回 entries_base 用）。
    base_line: usize,
    entries: Vec<LineEntry>,
    underlays: Vec<PaintQuad>, // 代码块底色 / 选区 / 勾选框 / 表格底（先画）
    overlays: Vec<PaintQuad>,  // 分割线 / 引用条 / 强调条 / 表格线 / 光标
    table_rows: Vec<TableRowPaint>,
    images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)>,
    /// 任务勾选框命中区（块索引）。
    task_boxes: Vec<(Bounds<Pixels>, usize)>,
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

/// 单个逻辑行的视觉行数（真实字体属性 shaping；wrap 宽 = 内容宽 - 缩进）。
/// 代码块不换行（恒 1，与 Typora 一致）；空行 1。颜色不影响布局，
/// runs 仅字体属性参与换行计算。
#[allow(clippy::too_many_arguments)]
fn line_visual_count(
    doc: &Document,
    rendered_cache: &[RenderedEntry],
    theme: &Theme,
    mono_font: &str,
    base_font: gpui::Font,
    active_block: Option<usize>,
    line: usize,
    window: &mut Window,
    base_size: f32,
    content_width: f32,
) -> u32 {
    let line_start = doc.line_start(line);
    let line_end = doc.line_end(line);
    let Some(block_index) = doc.block_at(line_start) else {
        return 1;
    };
    let block = doc.block(block_index);
    if matches!(block.kind, BlockKind::CodeBlock { .. }) {
        return 1;
    }
    let font_size = block_font_size(&block.kind, px(base_size));
    let is_active = Some(block_index) == active_block;
    let (text, runs, indent) = if is_active {
        // 源码态行：源行文本 + 行内辅助跨度（仅字体属性参与）
        let text = doc.text_slice(line_start..line_end);
        let block_start = block.start;
        let spans = spans_for_line(
            &parse_inline(&doc.block_text(block_index)).0,
            line_start - block_start,
            line_end - block_start,
        );
        let (font, color, indent) =
            line_visual(theme, Some(&block.kind), true, base_font.clone(), mono_font);
        let runs =
            runs_from_spans(theme, &text, &spans, font, color, 0, mono_font);
        (text, runs, indent)
    } else {
        // 渲染态行：前缀 + 剥离标记的内容
        let rev = doc.block_revision(block_index);
        let first_line_of_block = doc.line_of(block.start);
        let line_in_block = line - first_line_of_block;
        let parsed_owned;
        let rendered = match rendered_cache.get(block_index) {
            Some(entry)
                if entry.revision == rev
                    && entry.start == block.start
                    && entry.end == block.end =>
            {
                &entry.rendered
            }
            _ => {
                parsed_owned = parse_inline(&doc.block_text(block_index)).1;
                &parsed_owned
            }
        };
        let content = rendered.text.split('\n').nth(line_in_block).unwrap_or("");
        let line_off: usize = rendered
            .text
            .split('\n')
            .take(line_in_block)
            .map(|l| l.len() + 1)
            .sum();
        let kind_kind = block.kind.clone();
        let prefix = item_prefix(&Some(kind_kind), line_in_block == 0);
        let full_text = format!("{prefix}{content}");
        let spans = spans_for_line(&rendered.spans, line_off, line_off + content.len());
        let (font, color, indent) =
            line_visual(theme, Some(&block.kind), false, base_font.clone(), mono_font);
        let runs = runs_from_spans(
            theme,
            &full_text,
            &spans,
            font,
            color,
            prefix.len(),
            mono_font,
        );
        (full_text, runs, indent)
    };
    if text.is_empty() {
        return 1;
    }
    let wrap_width = px((content_width - indent).max(40.0));
    let shaped = window.text_system().shape_text(
        SharedString::from(text),
        font_size,
        &runs,
        Some(wrap_width),
        None,
    );
    shaped
        .ok()
        .and_then(|lines| lines.first().map(|w| (w.wrap_boundaries().len() + 1) as u32))
        .unwrap_or(1)
}

/// 行高表：行高、前缀和、每块行跨、总高（编辑/字号/图片/宽度变化时重建）。
struct HeightTable {
    heights: Vec<f32>,
    /// prefix[i] = Σ_{k<i} (heights[k] + LINE_GAP)；prefix[n] = 总高。
    prefix: Vec<f32>,
    /// 每块 (首行, 末行)，与块映射对齐（可视块定位用）。
    spans: Vec<(usize, usize)>,
    total: f32,
}

/// 重建行高表（O(行数) 纯算术，无逐行块二分）。高度规则与 prepaint 一致：
/// 块行 = block_font_size × 1.45（图片行为缩放后显示高），块间空行 =
/// base × 1.45，每行后加 LINE_GAP——与旧逐帧累加布局逐像素等价。
#[allow(clippy::needless_range_loop)] // 行号同时索引 heights 与 counts（长度可不等）
fn rebuild_heights(
    doc: &Document,
    counts: &[u32],
    image_cache: &ImageCache,
    doc_dir: Option<&Path>,
    base_size: f32,
    avail_width: f32,
) -> HeightTable {
    let line_count = doc.line_count();
    let mut heights = vec![0.0f32; line_count];
    let mut spans = Vec::with_capacity(doc.block_count());
    // 视觉行高 = 字号×1.45，每视觉行后加 LINE_GAP；逻辑行高 = 行数×行距
    let blank_pitch = base_size * 1.45 + LINE_GAP;
    for block in doc.blocks().iter() {
        let first_line = doc.line_of(block.start);
        let last_line = doc.line_of(block.end.saturating_sub(1).max(block.start));
        spans.push((first_line, last_line));
        let font = f32::from(block_font_size(&block.kind, px(base_size)));
        let pitch = font * 1.45 + LINE_GAP;
        if let BlockKind::Image { url, .. } = &block.kind {
            let key = resolve_image_url(url, doc_dir);
            let h = image_cache
                .get(&key)
                .and_then(|c| c.as_ref())
                .map_or(font * 1.45, |(_, w, h)| {
                    let avail = (avail_width - 12.0).max(60.0);
                    let scale = (avail / *w as f32).min(320.0 / *h as f32).min(1.0);
                    *h as f32 * scale
                });
            heights[first_line] = h;
            for line in first_line + 1..=last_line {
                heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * pitch;
            }
        } else {
            for line in first_line..=last_line {
                heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * pitch;
            }
        }
    }
    // 块前空行（首块之前含文档首空行）与尾部空行
    let mut cursor = 0usize;
    for &(first_line, last_line) in &spans {
        for line in cursor..first_line.min(line_count) {
            heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * blank_pitch;
        }
        cursor = last_line + 1;
    }
    for line in cursor..line_count {
        heights[line] = counts.get(line).copied().unwrap_or(1) as f32 * blank_pitch;
    }
    let mut prefix = Vec::with_capacity(line_count + 1);
    let mut acc = 0.0f32;
    for &h in &heights {
        prefix.push(acc);
        acc += h + LINE_GAP;
    }
    prefix.push(acc);
    HeightTable {
        heights,
        prefix,
        spans,
        total: acc,
    }
}

/// 首个底边超过 top 的行（prefix[i+1] > top；prefix 长 n+1）。
fn first_visible_line(prefix: &[f32], top: f32) -> usize {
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
fn end_visible_line(prefix: &[f32], bottom: f32) -> usize {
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
struct RenderedRowInfo {
    /// 所属块的源起始偏移。
    block_start: usize,
    /// 该行内容长度（渲染字节）。
    content_len: usize,
    /// 行首前缀（圆点/编号）占用的 entry 文本字节。
    prefix_len: usize,
    /// 该行渲染字节的源偏移映射（块相对；content_len 个）。
    map: Vec<u32>,
}

/// 当前块的渲染态行（每帧每块构建一次，替代旧每行 O(块行数) 重切分）。
struct RenderedBlock {
    index: usize,
    /// 每渲染行：(内容, 已裁剪到该行的跨度, 行起始在渲染文本中的偏移)。
    lines: Vec<(String, Vec<InlineSpan>, usize)>,
}

fn build_rendered_block(index: usize, text: &str, spans: &[InlineSpan]) -> RenderedBlock {
    let mut lines = Vec::new();
    let mut offset = 0usize;
    for line in text.split('\n') {
        let end = offset + line.len();
        let line_spans = spans_for_line(spans, offset, end);
        lines.push((line.to_string(), line_spans, offset));
        offset = end + 1; // 跳过 '\n'
    }
    RenderedBlock { index, lines }
}

/// 解码图片文件为 gpui 渲染图（后台线程执行；RGBA→BGRA 供渲染管线）。
fn decode_image_bytes(key: &str) -> Option<(Arc<gpui::RenderImage>, u32, u32)> {
    let bytes = std::fs::read(key).ok()?;
    let format = image::ImageFormat::from_path(key).ok()?;
    let decoded = image::load_from_memory_with_format(&bytes, format).ok()?;
    let mut buffer = decoded.into_rgba8();
    let (w, h) = (buffer.width(), buffer.height());
    for pixel in buffer.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let frame = image::Frame::new(buffer);
    Some((
        Arc::new(gpui::RenderImage::new(smallvec::smallvec![frame])),
        w,
        h,
    ))
}

/// 帧耗时 overlay（F12 开关；调试用，绘制在编辑区左上角）。
fn paint_perf_overlay(
    view: &Entity<BlockPrototype>,
    bounds: Bounds<Pixels>,
    window: &mut Window,
    cx: &mut App,
    theme: &Theme,
) {
    let perf = view.read(cx).perf;
    let line1 = format!(
        "layout {:.0}µs · prepaint {:.0}µs (ema {:.0}) · paint {:.0}µs",
        perf.layout_us, perf.prepaint_us, perf.prepaint_ema_us, perf.paint_us,
    );
    let line2 = format!("可视行 {}/{} · 帧预算 16667µs", perf.visible_lines, perf.total_lines);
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
    let shaped1 = window.text_system().shape_line(
        SharedString::from(line1),
        px(12.),
        &runs1,
        None,
    );
    let shaped2 = window.text_system().shape_line(
        SharedString::from(line2),
        px(12.),
        &runs2,
        None,
    );
    let panel_w = px(340.).min(bounds.size.width);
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
        self.view.update(cx, |view, _| view.perf.layout_us = us);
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
        let base_font = window.text_style().font();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let syntect_theme_name = syntect_theme_name(dark);
        let width = f32::from(bounds.size.width);
        let focused = self.view.read(cx).focus.is_focused(window);

        // 宽度/图片版本变化 → 视觉行数与行高表重建（编辑日志消费已在
        // render() 完成；此处补窗口缩放与图片加载完成两类）
        {
            let view = self.view.read(cx);
            let stale = view.heights_sig
                != (view.doc.edit_epoch(), f32::from(base_size), view.image_version, width)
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
                    view.sync_heights(f32::from(base_size));
                    view.sync_preview_heights(f32::from(base_size), f32::from(bounds.size.width) * 0.5);
                });
            }
        }

        // ---- 主借用段：全程只读视图（不再 clone Document/渲染缓存） ----
        let (entries, underlays, overlays, table_rows, images, task_boxes, base_line,
             visible_lines, total_lines, rendered_updates, code_updates, image_requests,
             viewport_h) = {
            let view = self.view.read(cx);
            let doc = &view.doc;
            let sel = view.sel;
            let marked_range = view.marked_range.clone();
            let preview_mode = view.preview_mode;
            let matches = &view.matches;
            let match_index = view.match_index;
            let theme = theme_for_mode(view.settings.theme_mode, window.appearance());
            let mono_font = view.settings.mono_font.clone();
            let doc_dir = view
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let image_cache = &view.image_cache;
            let rendered_cache = &view.rendered;
            let code_cache = &view.code_runs_cache;
            let heights = &view.line_heights;
            let prefix = &view.line_prefix;
            let spans = &view.block_spans;
            let active_block = doc.block_at(sel.head.min(doc.len_bytes()));
            let selection = sel.range();
            // 活动块的源码辅助跨度（仅一个块，逐帧解析可接受）
            let active_source_spans: Vec<InlineSpan> =
                active_block.map_or(Vec::new(), |index| parse_inline(&doc.block_text(index)).0);

            let mut rendered_updates: Vec<(usize, RenderedEntry)> = Vec::new();
            let mut code_updates: Vec<(CodeRunsKey, Vec<Vec<TextRun>>)> = Vec::new();
            let mut image_requests: Vec<String> = Vec::new();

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
            let mut images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)> = Vec::new();
            let mut task_boxes: Vec<(Bounds<Pixels>, usize)> = Vec::new();
            // 当前块的渲染态行（跨行复用；每帧每块构建一次而非每行一次）
            let mut rendered_block: Option<RenderedBlock> = None;
            // 本帧新算的代码块 runs（整块一次，行进复用，块尾统一入缓存）
            let mut pending_code: Option<(CodeRunsKey, Vec<Vec<TextRun>>)> = None;

            for line in first_line..last_line {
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
                // 视觉行距（含行间隙）；逻辑行高 = 视觉行数 × 行距
                let row_h = f32::from(font_size) * 1.45 + LINE_GAP;
                let y = bounds.origin.y + px(prefix[line]);
                let line_h = heights.get(line).copied().unwrap_or(row_h);
                let mut wrapped: Option<WrappedLine> = None;

                if is_source {
                    // 源码态：源行 + 行内辅助色（表格/图片/分割线行也显示源码）
                    let text = doc.text_slice(line_start..line_end);
                    let is_code = matches!(kind.as_ref(), Some(BlockKind::CodeBlock { .. }));
                    let runs = if is_code {
                        // 代码块：整块 runs 按 (区间, revision, 暗色) 缓存；
                        // 未命中时从块首行起算（保留跨行高亮状态）
                        let index = block.unwrap();
                        let binfo = doc.block(index);
                        let rev = doc.block_revision(index);
                        let key = (binfo.start, binfo.end, rev, dark);
                        let first_line_of_block = doc.line_of(binfo.start);
                        let line_runs = match code_cache.get(&key) {
                            Some(block_runs) => {
                                block_runs.get(line - first_line_of_block).cloned()
                            }
                            None => {
                                let block_runs = match &pending_code {
                                    Some((pk, runs)) if *pk == key => {
                                        Some(runs.clone())
                                    }
                                    _ => {
                                        let text = doc.block_text(index);
                                        let lang = match &binfo.kind {
                                            BlockKind::CodeBlock { info } => info.as_deref(),
                                            _ => None,
                                        };
                                        let mut hl = syntect::easy::HighlightLines::new(
                                            code_syntax(lang),
                                            &theme_set().themes[syntect_theme_name],
                                        );
                                        let all: Vec<Vec<TextRun>> = text
                                            .split('\n')
                                            .map(|l| {
                                                code_line_runs(&mut hl, l, &theme, &mono_font)
                                            })
                                            .collect();
                                        pending_code = Some((key, all.clone()));
                                        Some(all)
                                    }
                                };
                                block_runs.and_then(|runs| {
                                    runs.get(line - first_line_of_block).cloned()
                                })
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
                        let (font, color, _indent) = line_visual(
                            &theme,
                            kind.as_ref(),
                            is_active,
                            base_font.clone(),
                            &mono_font,
                        );
                        let runs =
                            runs_from_spans(&theme, &text, &spans, font, color, 0, &mono_font);
                        let mut runs = runs;
                        if let Some(marked) = &marked_range {
                            apply_mark_underline(&theme, &mut runs, &text, marked, line_start);
                        }
                        runs
                    };
                    let indent = block_indent(kind.as_ref(), true);
                    let origin = point(bounds.origin.x + px(indent), y);
                    let width = bounds.size.width - px(indent);
                    // 源码行换行；代码块不换行（Typora 行为）
                    let wrap_width = (!is_code).then(|| width.max(px(40.)));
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
                        // 表格渲染态：本行 = 表格的一行，网格在 paint 阶段绘制
                        let index = block.unwrap();
                        let table = doc.block(index);
                        let first_line_of_block = doc.line_of(table.start);
                        let row = line - first_line_of_block;
                        let text = doc.text_slice(line_start..line_end);
                        let cells = split_table_cells(&text);
                        if let Some(alignments) = table_alignments(&kind).cloned() {
                            table_rows.push(TableRowPaint {
                                row_bounds: Bounds::new(
                                    point(bounds.origin.x, y),
                                    size(bounds.size.width, px(line_h)),
                                ),
                                cells,
                                alignments,
                                is_header: row == 0,
                                separator_row: row == 1,
                            });
                        }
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
                    Some(BlockKind::Image { alt, url }) => {
                        // 图片渲染态：缓存命中即画；未加载 → 占位行 + 异步解码
                        let img_key = resolve_image_url(url, doc_dir.as_deref());
                        match image_cache.get(&img_key) {
                            Some(Some((render_image, src_w, src_h))) => {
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
                                    wrapped: None,
                                    origin,
                                    width: disp_w,
                                    font_size,
                                    row_h,
                                    height: disp_h,
                                    kind: kind.clone(),
                                    rendered_row: None,
                                });
                            }
                            Some(None) => {
                                // 加载失败：绘制占位行
                                let placeholder =
                                    format!("🖼 无法加载图片：{alt}（{url}）");
                                let runs = vec![TextRun {
                                    len: placeholder.len(),
                                    font: base_font.clone(),
                                    color: rgb(theme.muted).into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }];
                                wrapped = window
                                    .text_system()
                                    .shape_text(
                                        SharedString::from(placeholder),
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
                            None => {
                                // 首见：占位 + 异步解码请求（写回段统一 spawn）
                                let placeholder = format!("🖼 加载中：{alt}（{url}）");
                                let runs = vec![TextRun {
                                    len: placeholder.len(),
                                    font: base_font.clone(),
                                    color: rgb(theme.muted).into(),
                                    background_color: None,
                                    underline: None,
                                    strikethrough: None,
                                }];
                                wrapped = window
                                    .text_system()
                                    .shape_text(
                                        SharedString::from(placeholder),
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
                                image_requests.push(img_key);
                            }
                        }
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
                    _ => {
                        // 其余块渲染态：剥离标记的排版行
                        let index = block.unwrap();
                        let block_info = doc.block(index);
                        let first_line_of_block = doc.line_of(block_info.start);
                        let last_line_of_block = doc
                            .line_of(block_info.end.saturating_sub(1).max(block_info.start));
                        let line_in_block = line - first_line_of_block;
                        let source_count = last_line_of_block - first_line_of_block + 1;

                        // 每块构建一次渲染行（缓存按 (revision, 起止) 校验）
                        let need_rebuild = rendered_block
                            .as_ref()
                            .is_none_or(|rb| rb.index != index);
                        if need_rebuild {
                            let rev = doc.block_revision(index);
                            let cached = rendered_cache.get(index).is_some_and(|entry| {
                                entry.revision == rev
                                    && entry.start == block_info.start
                                    && entry.end == block_info.end
                            });
                            let inline = if cached {
                                let entry = &rendered_cache[index];
                                build_rendered_block(
                                    index,
                                    &entry.rendered.text,
                                    &entry.rendered.spans,
                                )
                            } else {
                                let parsed = parse_inline(&doc.block_text(index)).1;
                                rendered_updates.push((
                                    index,
                                    RenderedEntry {
                                        revision: rev,
                                        start: block_info.start,
                                        end: block_info.end,
                                        rendered: parsed.clone(),
                                    },
                                ));
                                build_rendered_block(index, &parsed.text, &parsed.spans)
                            };
                            rendered_block = Some(inline);
                        }

                        if let Some(rb) = rendered_block.as_ref()
                            && rb.lines.len() == source_count
                            && let Some((content, spans, line_off)) = rb.lines.get(line_in_block)
                        {
                            // 本帧新解析（缓存未命中）时从 rendered_updates 取映射
                            let fresh_map = rendered_updates.iter().rev().find_map(|(idx, e)| {
                                (*idx == index).then(|| {
                                    e.rendered.source_map
                                        [*line_off..*line_off + rb.lines[line_in_block].0.len()]
                                        .to_vec()
                                })
                            });
                            // 行映射信息（精确点击/选区高亮，Phase 2-G3）
                            let cached_map = rendered_cache
                                .get(index)
                                .filter(|entry| {
                                    entry.revision == doc.block_revision(index)
                                        && entry.start == block_info.start
                                        && entry.end == block_info.end
                                })
                                .map(|entry| {
                                    entry.rendered.source_map
                                        [*line_off..*line_off + content.len()]
                                        .to_vec()
                                });
                            let rendered_row = cached_map.or(fresh_map).map(|map| {
                                RenderedRowInfo {
                                    block_start: block_info.start,
                                    content_len: content.len(),
                                    prefix_len: 0, // 占位，下方按 prefix 修正
                                    map,
                                }
                            });
                            let (font, color, indent) = line_visual(
                                &theme,
                                kind.as_ref(),
                                false,
                                base_font.clone(),
                                &mono_font,
                            );
                            let origin = point(bounds.origin.x + px(indent), y);
                            let width = bounds.size.width - px(indent);
                            let prefix_text = item_prefix(&kind, line == first_line_of_block);
                            let full_text = format!("{prefix_text}{content}");
                            let runs = runs_from_spans(
                                &theme,
                                &full_text,
                                spans,
                                font,
                                color,
                                prefix_text.len(),
                                &mono_font,
                            );
                            let rendered_row = rendered_row.map(|mut row| {
                                row.prefix_len = prefix_text.len();
                                row
                            });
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
                            // 任务列表勾选框（首行；框贴编辑区左缘）
                            if line == first_line_of_block
                                && let Some(BlockKind::ListItem(
                                    nmd_core::ListMarker::Task { checked, .. },
                                )) = kind.as_ref()
                            {
                                let box_size = 14.0f32;
                                let box_y = origin.y + px((row_h - box_size) / 2.);
                                let box_bounds = Bounds::new(
                                    point(bounds.origin.x + px(8.), box_y),
                                    size(px(box_size), px(box_size)),
                                );
                                if *checked {
                                    underlays.push(fill(box_bounds, rgb(theme.blue)));
                                } else {
                                    underlays.push(fill(
                                        box_bounds,
                                        rgb(theme.checkbox_unchecked),
                                    ));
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

            // 块级图形（代码块底色、引用条、分割线、活动块强调条）——仅可视块
            let lo_blk = spans.partition_point(|&(_, last)| last < first_line);
            let hi_blk = spans.partition_point(|&(first, _)| first >= last_line);
            for (index, &(first_line_of_block, last_line_of_block)) in spans
                .iter()
                .enumerate()
                .skip(lo_blk)
                .take(hi_blk.saturating_sub(lo_blk))
            {
                let block = doc.block(index);
                let top = bounds.origin.y + px(prefix[first_line_of_block]);
                let bottom = top + px(heights[last_line_of_block]);
                match &block.kind {
                    BlockKind::CodeBlock { .. } => underlays.push(fill(
                        Bounds::new(
                            point(bounds.origin.x, top),
                            size(bounds.size.width, bottom - top),
                        ),
                        rgb(theme.code_bg),
                    )),
                    BlockKind::Quote => overlays.push(fill(
                        Bounds::new(
                            point(bounds.origin.x + px(6.), top),
                            size(px(2.), bottom - top),
                        ),
                        rgb(theme.quote_bar),
                    )),
                    BlockKind::ThematicBreak => overlays.push(fill(
                        Bounds::new(
                            point(
                                bounds.origin.x + px(4.),
                                top + px(heights[first_line_of_block]) / 2.,
                            ),
                            size(bounds.size.width - px(8.), px(1.)),
                        ),
                        rgb(theme.overlay),
                    )),
                    _ => {}
                }
                if Some(index) == active_block {
                    overlays.push(fill(
                        Bounds::new(
                            point(bounds.origin.x - px(8.), top),
                            size(px(2.), bottom - top),
                        ),
                        rgb(theme.accent_bar),
                    ));
                }
            }

            // 选区高亮：逐视觉行绘制。源码行选区 = 源偏移直映射；渲染行经
            // source_map 换算为 entry 文本偏移后按 wrap 边界分片（Phase 2-G3）
            if !selection.is_empty() {
                for (i, entry) in entries.iter().enumerate() {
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
                        let content_src_end =
                            row.map.last().map_or(0, |&v| v as usize + 1);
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
                        (selection.start.saturating_sub(ls), selection.end.min(le) - ls)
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
                        let row_y = entry.origin.y + px(entry.row_h * row_ix as f32);
                        underlays.push(fill(
                            Bounds::new(
                                point(entry.origin.x + px(x0), row_y),
                                size(px(x1 - x0), px(f32::from(entry.font_size) * 1.45)),
                            ),
                            rgb(theme.selection),
                        ));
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
                        let entry_range: (usize, usize) =
                            if let Some(row) = &entry.rendered_row {
                                let content_src_start =
                                    row.map.first().map_or(0, |&v| v as usize);
                                let content_src_end =
                                    row.map.last().map_or(0, |&v| v as usize + 1);
                                let c0 = if match_range.start <= content_src_start {
                                    0
                                } else {
                                    row.map
                                        .partition_point(|&v| (v as usize) < match_range.start)
                                };
                                let c1 = if match_range.end >= content_src_end {
                                    row.content_len
                                } else {
                                    row.map
                                        .partition_point(|&v| (v as usize) < match_range.end)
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
                            let row_y =
                                entry.origin.y + px(entry.row_h * row_ix as f32);
                            let color = if k == match_index {
                                rgba(0x89b4fa70)
                            } else {
                                rgba(0xe5c07b40)
                            };
                            underlays.push(fill(
                                Bounds::new(
                                    point(entry.origin.x + px(x0), row_y),
                                    size(px(x1 - x0), px(f32::from(entry.font_size) * 1.45)),
                                ),
                                color,
                            ));
                        }
                        k += 1;
                    }
                }
            }

            // 光标（塌缩点；光标所在块恒为源码态，wrap 后经
            // position_for_index 定位到视觉行内）
            if focused && sel.is_empty() {
                let cursor_line = doc.line_of(sel.head.min(doc.len_bytes()));
                if cursor_line >= first_line
                    && cursor_line < last_line
                    && let Some(entry) = entries.get(cursor_line - first_line)
                    && let Some(wrapped) = &entry.wrapped
                {
                    let local = sel.head - doc.line_start(cursor_line);
                    if let Some(pos) = wrapped.position_for_index(local, px(entry.row_h)) {
                        let text_h = f32::from(entry.font_size) * 1.45;
                        overlays.push(fill(
                            Bounds::new(
                                point(entry.origin.x + pos.x, entry.origin.y + pos.y),
                                size(px(2.), px(text_h)),
                            ),
                            rgb(theme.blue),
                        ));
                    }
                }
            }

            let visible_lines = entries.len();
            (
                entries,
                underlays,
                overlays,
                table_rows,
                images,
                task_boxes,
                first_line,
                visible_lines,
                line_count,
                rendered_updates,
                code_updates,
                image_requests,
                viewport_h,
            )
        };

        // ---- 写回段：借用已释放 ----
        let prepaint_us = t0.elapsed().as_secs_f64() * 1e6;
        self.view.update(cx, |view, cx| {
            // 渲染态缓存回填（仅本帧可视且过期的块；长度随块映射对齐）
            if !rendered_updates.is_empty() {
                view.rendered.truncate(view.doc.block_count());
                if view.rendered.len() < view.doc.block_count() {
                    view.rendered.resize_with(view.doc.block_count(), || RenderedEntry {
                        revision: u64::MAX,
                        start: usize::MAX,
                        end: usize::MAX,
                        rendered: RenderedInline::default(),
                    });
                }
                for (index, entry) in rendered_updates {
                    if index < view.rendered.len() {
                        view.rendered[index] = entry;
                    }
                }
            }
            // 代码高亮缓存回填（粗粒度 GC 防无界增长）
            if !code_updates.is_empty() {
                if view.code_runs_cache.len() > 512 {
                    view.code_runs_cache.clear();
                }
                view.code_runs_cache.extend(code_updates);
            }
            // 图片异步解码：占位先上屏，完成后 bump image_version 触发重建
            for key in image_requests {
                if view.image_loading.insert(key.clone()) {
                    let bg = cx.background_executor().clone();
                    cx.spawn(async move |view, cx| {
                        let decoded = {
                            let decode_key = key.clone();
                            bg.spawn(async move { decode_image_bytes(&decode_key) })
                                .await
                        };
                        let _ = view.update(cx, |view, cx| {
                            view.image_loading.remove(&key);
                            view.image_cache.insert(key.clone(), decoded);
                            view.image_version += 1;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            view.perf.prepaint_us = prepaint_us;
            view.perf.prepaint_ema_us = view.perf.prepaint_ema_us * 0.9 + prepaint_us * 0.1;
            view.perf.visible_lines = visible_lines;
            view.perf.total_lines = total_lines;
            view.viewport_h = viewport_h;
        });

        PrepaintState {
            base_line,
            entries,
            underlays,
            overlays,
            table_rows,
            images,
            task_boxes,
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
        let (focus_handle, perf_show) = {
            let view = self.view.read(cx);
            (view.focus.clone(), view.perf.show)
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
            if let Some(wrapped) = &entry.wrapped {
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

        // 帧耗时 overlay（F12 开关）
        if perf_show {
            paint_perf_overlay(&self.view, bounds, window, cx, &theme);
        }

        let entries = std::mem::take(&mut prepaint.entries);
        let base_line = prepaint.base_line;
        let task_boxes = std::mem::take(&mut prepaint.task_boxes);
        let paint_us = t0.elapsed().as_secs_f64() * 1e6;
        self.view.update(cx, |view, _| {
            view.entries = entries;
            view.entries_base = base_line;
            view.task_boxes = task_boxes;
            view.perf.paint_us = paint_us;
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
    let col_w = (bounds.size.width / columns as f32).max(px(60.));

    // 行底色：表头深色，数据行交替（斑马纹）
    if row.is_header {
        window.paint_quad(fill(bounds, rgb(theme.body_bg)));
    } else {
        window.paint_quad(fill(bounds, rgb(theme.surface)));
    }

    // 单元格文本（加 padding，超出截断）
    let font = gpui::font("Noto Sans CJK SC");
    let mut font = font;
    if row.is_header {
        font.weight = gpui::FontWeight(700.);
    }
    let cell_pad = px(6.);
    for (col, cell) in row.cells.iter().enumerate().take(columns) {
        let x = bounds.left() + col_w * col as f32 + cell_pad;
        let cell_w = col_w - cell_pad * 2.0;
        let run = TextRun {
            len: cell.len(),
            font: font.clone(),
            color: rgb(theme.fg).into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        if cell_w > px(10.) {
            let shaped = window.text_system().shape_line(
                SharedString::from(cell.clone()),
                px(14.),
                &[run],
                Some(cell_w),
            );
            shaped
                .paint(point(x, bounds.top() + px(5.)), line_h, window, cx)
                .unwrap();
        }
    }

    // 网格线：列分隔（粗 1px）+ 行分隔（底边 1.5px，表头行 2px）
    let line_w = if row.is_header { px(2.) } else { px(1.) };
    for col in 1..columns {
        let x = bounds.left() + col_w * col as f32;
        window.paint_quad(fill(
            Bounds::new(point(x, bounds.top()), size(px(1.), line_h)),
            rgb(theme.overlay),
        ));
    }
    window.paint_quad(fill(
        Bounds::new(
            point(bounds.left(), bounds.bottom() - line_w),
            size(bounds.size.width, line_w),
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
        Some(BlockKind::ListItem(nmd_core::ListMarker::Task { .. })) if !is_source => 36.,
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
        let base_font = window.text_style().font();
        let base_size = window.text_style().font_size.to_pixels(window.rem_size());
        let dark = matches!(
            window.appearance(),
            gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
        );
        let syntect_theme_name = syntect_theme_name(dark);
        let width = f32::from(bounds.size.width);
        {
            let view = self.view.read(cx);
            let stale = view.preview_sig
                != (view.doc.edit_epoch(), f32::from(base_size), view.image_version, width)
                || view.preview_heights.len() != view.doc.line_count();
            if stale {
                self.view.update(cx, |view, _| {
                    view.sync_preview_heights(f32::from(base_size), width);
                });
            }
        }

        let (entries, underlays, overlays, table_rows, images, base_line, rendered_updates,
             code_updates, image_requests) = {
            let view = self.view.read(cx);
            let doc = &view.doc;
            let theme = theme_for_mode(view.settings.theme_mode, window.appearance());
            let mono_font = view.settings.mono_font.clone();
            let doc_dir = view
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            let image_cache = &view.image_cache;
            let rendered_cache = &view.rendered;
            let code_cache = &view.code_runs_cache;
            let heights = &view.preview_heights;
            let prefix = &view.preview_prefix;

            let mut rendered_updates: Vec<(usize, RenderedEntry)> = Vec::new();
            let mut code_updates: Vec<(CodeRunsKey, Vec<Vec<TextRun>>)> = Vec::new();
            let mut image_requests: Vec<String> = Vec::new();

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
            let underlays = Vec::new();
            let mut overlays = Vec::new();
            let mut table_rows: Vec<TableRowPaint> = Vec::new();
            let mut images: Vec<(Arc<gpui::RenderImage>, Bounds<Pixels>)> = Vec::new();
            let mut rendered_block: Option<RenderedBlock> = None;
            let mut pending_code: Option<(CodeRunsKey, Vec<Vec<TextRun>>)> = None;

            for line in first_line..last_line {
                let line_start = doc.line_start(line);
                let line_end = doc.line_end(line);
                let block = doc.block_at(line_start);
                let font_size = block
                    .as_ref()
                    .map_or(base_size, |index| {
                        block_font_size(&doc.block(*index).kind, base_size)
                    });
                let row_h = f32::from(font_size) * 1.45 + LINE_GAP;
                let y = bounds.origin.y + px(prefix[line]);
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
                    BlockKind::CodeBlock { info } => {
                        let rev = doc.block_revision(index);
                        let key = (block_info.start, block_info.end, rev, dark);
                        let line_runs = match code_cache.get(&key) {
                            Some(block_runs) => block_runs.get(line_in_block).cloned(),
                            None => {
                                let block_runs = match &pending_code {
                                    Some((pk, runs)) if *pk == key => Some(runs.clone()),
                                    _ => {
                                        let text = doc.block_text(index);
                                        let mut hl = syntect::easy::HighlightLines::new(
                                            code_syntax(info.as_deref()),
                                            &theme_set().themes[syntect_theme_name],
                                        );
                                        let all: Vec<Vec<TextRun>> = text
                                            .split('\n')
                                            .map(|l| {
                                                code_line_runs(&mut hl, l, &theme, &mono_font)
                                            })
                                            .collect();
                                        pending_code = Some((key, all.clone()));
                                        Some(all)
                                    }
                                };
                                block_runs.and_then(|runs| runs.get(line_in_block).cloned())
                            }
                        };
                        let text = doc.text_slice(line_start..line_end);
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
                    BlockKind::ThematicBreak => {
                        overlays.push(fill(
                            Bounds::new(
                                point(bounds.origin.x + px(4.), y + px(line_h) / 2.),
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
                                size(bounds.size.width, px(line_h)),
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
                            match image_cache.get(&key) {
                                Some(Some((render_image, src_w, src_h))) => {
                                    let avail = bounds.size.width - px(12.);
                                    let max_h = px(320.);
                                    let scale = (f32::from(avail) / *src_w as f32)
                                        .min(f32::from(max_h) / *src_h as f32)
                                        .min(1.0);
                                    let disp_w = px(*src_w as f32 * scale);
                                    let disp_h = px(*src_h as f32 * scale);
                                    images.push((
                                        render_image.clone(),
                                        Bounds::new(
                                            point(bounds.origin.x + px(6.), y),
                                            size(disp_w, disp_h),
                                        ),
                                    ));
                                }
                                Some(None) => {
                                    let placeholder =
                                        format!("🖼 无法加载图片：{alt}（{url}）");
                                    let runs = vec![TextRun {
                                        len: placeholder.len(),
                                        font: base_font.clone(),
                                        color: rgb(theme.muted).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    }];
                                    wrapped = window
                                        .text_system()
                                        .shape_text(
                                            SharedString::from(placeholder),
                                            font_size,
                                            &runs,
                                            Some(bounds.size.width.max(px(40.))),
                                            None,
                                        )
                                        .ok()
                                        .and_then(|lines| lines.into_iter().next());
                                }
                                None => {
                                    let placeholder =
                                        format!("🖼 加载中：{alt}（{url}）");
                                    let runs = vec![TextRun {
                                        len: placeholder.len(),
                                        font: base_font.clone(),
                                        color: rgb(theme.muted).into(),
                                        background_color: None,
                                        underline: None,
                                        strikethrough: None,
                                    }];
                                    wrapped = window
                                        .text_system()
                                        .shape_text(
                                            SharedString::from(placeholder),
                                            font_size,
                                            &runs,
                                            Some(bounds.size.width.max(px(40.))),
                                            None,
                                        )
                                        .ok()
                                        .and_then(|lines| lines.into_iter().next());
                                    image_requests.push(key);
                                }
                            }
                        }
                    }
                    _ => {
                        // 段落/标题/列表/引用：渲染态文本（wrap）
                        let need_rebuild = rendered_block
                            .as_ref()
                            .is_none_or(|rb| rb.index != index);
                        if need_rebuild {
                            let rev = doc.block_revision(index);
                            let cached = rendered_cache.get(index).is_some_and(|entry| {
                                entry.revision == rev
                                    && entry.start == block_info.start
                                    && entry.end == block_info.end
                            });
                            let inline = if cached {
                                let entry = &rendered_cache[index];
                                build_rendered_block(
                                    index,
                                    &entry.rendered.text,
                                    &entry.rendered.spans,
                                )
                            } else {
                                let parsed = parse_inline(&doc.block_text(index)).1;
                                rendered_updates.push((
                                    index,
                                    RenderedEntry {
                                        revision: rev,
                                        start: block_info.start,
                                        end: block_info.end,
                                        rendered: parsed.clone(),
                                    },
                                ));
                                build_rendered_block(index, &parsed.text, &parsed.spans)
                            };
                            rendered_block = Some(inline);
                        }
                        if let Some(rb) = rendered_block.as_ref()
                            && let Some((content, spans, _line_off)) = rb.lines.get(line_in_block)
                        {
                            let (font, color, _indent) = line_visual(
                                &theme,
                                Some(&kind),
                                false,
                                base_font.clone(),
                                &mono_font,
                            );
                            let prefix_text =
                                item_prefix(&Some(kind.clone()), line_in_block == 0);
                            let full_text = format!("{prefix_text}{content}");
                            let runs = runs_from_spans(
                                &theme,
                                &full_text,
                                spans,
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
                                    Some(bounds.size.width.max(px(40.))),
                                    None,
                                )
                                .ok()
                                .and_then(|lines| lines.into_iter().next());
                        }
                    }
                }

                entries.push(LineEntry {
                    wrapped,
                    origin: point(bounds.origin.x, y),
                    width: bounds.size.width,
                    font_size,
                    row_h,
                    height: px(line_h),
                    kind: Some(kind),
                    rendered_row: None,
                });
            }
            if let Some(pending) = pending_code {
                code_updates.push(pending);
            }

            (
                entries,
                underlays,
                overlays,
                table_rows,
                images,
                first_line,
                rendered_updates,
                code_updates,
                image_requests,
            )
        };

        // 写回：渲染/高亮缓存 + 预览行几何 + 图片异步解码
        self.view.update(cx, |view, cx| {
            if !rendered_updates.is_empty() {
                view.rendered.truncate(view.doc.block_count());
                if view.rendered.len() < view.doc.block_count() {
                    view.rendered.resize_with(view.doc.block_count(), || RenderedEntry {
                        revision: u64::MAX,
                        start: usize::MAX,
                        end: usize::MAX,
                        rendered: RenderedInline::default(),
                    });
                }
                for (index, entry) in rendered_updates {
                    if index < view.rendered.len() {
                        view.rendered[index] = entry;
                    }
                }
            }
            if !code_updates.is_empty() {
                if view.code_runs_cache.len() > 512 {
                    view.code_runs_cache.clear();
                }
                view.code_runs_cache.extend(code_updates);
            }
            for key in image_requests {
                if view.image_loading.insert(key.clone()) {
                    let bg = cx.background_executor().clone();
                    cx.spawn(async move |view, cx| {
                        let decoded = {
                            let decode_key = key.clone();
                            bg.spawn(async move { decode_image_bytes(&decode_key) })
                                .await
                        };
                        let _ = view.update(cx, |view, cx| {
                            view.image_loading.remove(&key);
                            view.image_cache.insert(key.clone(), decoded);
                            view.image_version += 1;
                            cx.notify();
                        });
                    })
                    .detach();
                }
            }
            view.preview_entries = entries
                .iter()
                .map(|entry| (entry.origin, entry.height))
                .collect();
            view.preview_entries_base = base_line;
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
            if let Some(wrapped) = &entry.wrapped {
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

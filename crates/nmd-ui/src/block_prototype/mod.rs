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

use crate::text_input::{TabNext, TextInput, TextInputChanged, TextInputSubmitted};
use crate::theme::{Theme, UiSettings, theme_for_mode};
use gpui::{
    App, Bounds, ClipboardEntry, ClipboardItem, Context, Corner, Corners, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, ExternalPaths, FocusHandle,
    Focusable, GlobalElementId, ImageFormat, InspectorElementId, KeyDownEvent, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point, Render,
    SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
    actions, anchored, deferred, div, fill, point, prelude::*, px, relative, rgb, rgba, size,
};
use nmd_ai::AiConfig;
use nmd_core::{
    BlockKind, Document, InlineSpan, InlineStyle, RenderedInline, inline::parse_inline,
};
use nmd_engine::{History, Selection, commands, cursor};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

actions!(
    block_editor,
    [
        Backspace,
        DeleteForward,
        Enter,
        Left,
        Right,
        Up,
        Down,
        Home,
        End,
        PageUp,
        PageDown,
        WordLeft,
        WordRight,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectHome,
        SelectEnd,
        SelectPageUp,
        SelectPageDown,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Copy,
        Cut,
        Paste,
        Undo,
        Redo,
        Save,
        SaveAs,
        Open,
        New,
        ToggleBold,
        ToggleItalic,
        ToggleInlineCode,
        ToggleStrikethrough,
        ToggleHighlight,
        InsertLink,
        InsertCodeBlock,
        ToggleBulletList,
        ToggleOrderedList,
        ToggleTaskList,
        ToggleQuote,
        MoveLineUp,
        MoveLineDown,
        DuplicateLine,
        ExportHtml,
        TogglePreview,
        ToggleSourceMode,
        SearchOpen,
        SearchNext,
        SearchPrev,
        SearchClose,
        ReplaceCurrent,
        ReplaceAll,
        ExportPdf,
        ExportDocx,
        OpenFolder,
        CloseTab,
        TogglePerf,
        Heading1,
        Heading2,
        Heading3,
        Heading4,
        Heading5,
        Heading6,
        BodyText,
        Indent,
        Outdent,
        ToggleSidebar,
        OpenSettings,
        NextTab,
        PrevTab,
        QuickOpen,
        CommandPalette,
        WorkspaceSearchOpen,
    ]
);

actions!(block_editor, [AiContinue, AiPolish, AiCustomOpen]);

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
    /// Ctrl+Shift+S：另存为。
    SaveAsRequested,
    /// Ctrl+O：打开文件。
    OpenRequested,
    /// Ctrl+N：新建文档。
    NewRequested,
    /// 点击最近文件条目或拖入文件：打开指定路径。
    OpenPath(std::path::PathBuf),
    /// 拖入目录：打开为工作区文件夹。
    OpenDirPath(std::path::PathBuf),
    /// 清空最近文件历史（同步清理磁盘持久化）。
    ClearRecents,
    /// 打开文件夹（工作区）。
    OpenFolder,
    /// 导出 HTML（app 层决定路径并写盘）。
    ExportHtml,
    /// 按定制参数导出 HTML。
    ExportHtmlCustom { include_toc: bool, light_only: bool },
    /// 导出 PDF（typst 编译，app 层后台执行）。
    ExportPdf,
    /// 按定制参数导出 PDF。
    ExportPdfCustom {
        paper: &'static str,
        margin_cm: f32,
        font_pt: f32,
        page_numbers: bool,
    },
    /// 设置变更（app 层持久化到 settings.json）。
    SettingsChanged,
    /// 导出 DOCX（docx-rs 嵌入）。
    ExportDocx,
    /// AI 续写（携带光标前上下文文本）。
    AiContinue(String),
    /// AI 润色（携带选区文本）。
    AiPolish(String),
    /// AI 自定义指令模板（翻译/摘要/精简等）。
    AiCustom { instruction: String, input: String },
    /// 打开设置窗口。
    SettingsWindow,
    /// Ctrl+Click 在系统浏览器中打开超链接。
    OpenUrl(String),
    /// 请求从磁盘重载当前外部已修改的文档。
    ReloadRequested,
    /// 确认保存并关闭窗口（带路径的脏文档先落盘后关窗）。
    SaveAndCloseWindow(Vec<(PathBuf, String)>),
    /// 直接关闭窗口（已全部保存或用户选择放弃更改）。
    CloseWindow,
}

impl gpui::EventEmitter<EditorEvent> for BlockPrototype {}

/// 标签快照：切换标签时暂存当前文档状态（含独立撤销栈与滚动位置）。
#[derive(Debug, Clone)]
pub struct TabSnapshot {
    pub path: Option<PathBuf>,
    pub content: String,
    pub cursor: usize,
    /// 快照时是否有未保存修改（切换标签须保留；关闭脏标签前确认/落盘）。
    pub dirty: bool,
    pub history: History,
    pub scroll_y: f32,
    pub disk_mtime: Option<std::time::SystemTime>,
}

/// 对外暴露的可序列化单个标签会话快照。
#[derive(Debug, Clone)]
pub struct UiSessionTab {
    pub path: Option<PathBuf>,
    pub content: String,
    pub cursor: usize,
    pub scroll_y: f32,
    pub dirty: bool,
}

/// 对外暴露的工作区与面板完整会话快照（供 app 层持久化与恢复）。
#[derive(Debug, Clone)]
pub struct UiSessionSnapshot {
    pub tabs: Vec<UiSessionTab>,
    pub active_tab: usize,
    pub workspace_dir: Option<PathBuf>,
    pub sidebar_open: bool,
    pub sidebar_tab: SidebarTab,
    pub preview_mode: bool,
    pub expanded_folders: Vec<PathBuf>,
}

/// AI 流式预览（Ghost Text）状态：未正式写入文档前以斜体灰显呈现，`Tab` 采纳 / `Esc` 放弃。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiGhostState {
    pub at: usize,
    pub text: String,
    pub replace_range: Option<Range<usize>>,
    pub streaming: bool,
}

/// 未保存关闭确认目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingClose {
    Tab(usize),
    Window,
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
        let fallback = render_helpers::cached_italic_fallback_for_family(mono_font);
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
            render_helpers::push_runs_with_italic_fallback(
                &mut runs,
                text,
                font,
                rgb(hex).into(),
                None,
                None,
                None,
                true,
                fallback.as_ref(),
            );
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
/// 侧边栏当前激活的选项卡。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SidebarTab {
    #[default]
    Files,
    Search,
    Outline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkspaceSearchHit {
    pub path: PathBuf,
    pub line: usize,
    pub preview: String,
    pub offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct BacklinkHit {
    pub path: PathBuf,
    pub offset: usize,
    pub snippet: String,
}

#[derive(Debug, Clone, Copy)]
struct WikiMenuState {
    trigger_offset: usize,
    selected: usize,
}

/// 顶部菜单栏分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCategory {
    File,
    Edit,
    Format,
    View,
}

impl MenuCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::File => "文件",
            Self::Edit => "编辑",
            Self::Format => "格式",
            Self::View => "查看",
        }
    }
}

/// 菜单栏二级子菜单分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubMenuCategory {
    Recents,
    Export,
}

/// 右键上下文菜单分类。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ContextMenuKind {
    Editor {
        in_table: bool,
        has_selection: bool,
        math_latex: Option<String>,
        in_code_block: Option<usize>,
        image_block: Option<(String, String, String)>,
    },
    SidebarFile {
        path: PathBuf,
    },
    SidebarDir {
        path: PathBuf,
    },
    Tab {
        index: usize,
    },
}

/// 外部注入的数学公式光栅化器：`(latex, dark_mode, base_font_size, is_inline) -> Option<(RenderImage, width_px, height_px)>`。
pub type MathRenderer =
    Arc<dyn Fn(&str, bool, f32, bool) -> Option<(Arc<gpui::RenderImage>, u32, u32)> + Send + Sync>;

/// 数学公式渲染缓存：`(latex_body, dark_mode, is_inline) -> Option<(RenderImage, w, h)>`。
pub type MathCache = HashMap<(String, bool, bool), Option<(Arc<gpui::RenderImage>, u32, u32)>>;

pub struct BlockPrototype {
    doc: Document,
    history: History,
    focus: FocusHandle,
    sel: Selection,
    /// ↑/↓ 跨行时的期望列（字符数；水平移动/输入后刷新）。
    desired_col: usize,
    /// ↑/↓ 跨视觉折行时的期望像素 X 坐标（仅连续纵向移动期间维持）。
    desired_x: Option<f32>,
    /// IME 组词区间（全局字节偏移）。
    marked_range: Option<Range<usize>>,
    /// 鼠标拖选中。
    is_selecting: bool,
    /// 渲染态缓存：按 (块 revision, 起止偏移) 校验命中（RefCell 包裹，prepaint 增量更新）。
    rendered: RefCell<Vec<RenderedEntry>>,
    /// 图片缓存：url → 解码结果（None = 加载失败）。加载改异步（Step G）。
    image_cache: ImageCache,
    /// 图片异步加载中去重集合。
    image_loading: RefCell<HashSet<String>>,
    /// 数学公式渲染回调（app 层注入 Typst+resvg 渲染器）。
    math_renderer: Option<MathRenderer>,
    /// 数学公式渲染缓存：(公式正文, 暗色主题) → 光栅结果。
    math_cache: MathCache,
    /// 数学公式后台渲染去重集合。
    math_loading: RefCell<HashSet<(String, bool, bool)>>,
    /// 图片/公式缓存版本：异步加载完成 +1，触发行高表重建。
    image_version: u64,
    /// 代码块高亮缓存：(起止偏移, revision, 暗色) → 逐行 runs。
    code_runs_cache: RefCell<HashMap<CodeRunsKey, Vec<Vec<TextRun>>>>,
    /// 行高表（按全文行号；edit_epoch/字号/图片版本/宽度 变化时重建）。
    line_heights: Vec<f32>,
    /// 行高前缀和：prefix[i] = Σ heights[..i]，prefix[n] = 总高。
    line_prefix: Vec<f32>,
    /// 每块的首末行号（与块映射对齐；视口内块定位用）。
    block_spans: Vec<(usize, usize)>,
    /// 行高表签名：任一分量变化即重建。
    heights_sig: (u64, f32, u64, f32, Option<usize>, bool, u64),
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
    editor_scrollbar: crate::scrollbar::ScrollbarState,
    /// 双栏预览滚动控制（跟随编辑区同步滚动，G9）。
    preview_scroll_handle: gpui::ScrollHandle,
    preview_scrollbar: crate::scrollbar::ScrollbarState,
    /// 侧边栏滚动控制。
    sidebar_scroll_handle: gpui::ScrollHandle,
    sidebar_scrollbar: crate::scrollbar::ScrollbarState,
    /// 顶部标签栏横向滚动控制。
    tabs_scroll_handle: gpui::ScrollHandle,
    tabs_scrollbar: crate::scrollbar::ScrollbarState,
    /// 浮层列表通用滚动控制（QuickOpen / CommandPalette / SlashMenu / WikiMenu）。
    popup_scroll_handle: gpui::ScrollHandle,
    popup_scrollbar: crate::scrollbar::ScrollbarState,
    /// 光标变化 → 下帧渲染时滚入视口（Phase 2-G2）。
    scroll_caret: bool,
    /// 大纲等显式跳转时将目标行对齐到视口顶部，而非仅滚入可视范围边缘。
    scroll_caret_align_top: bool,
    /// 编辑区视口高度（prepaint 从 content_mask 记录）。
    viewport_h: Cell<f32>,
    /// 帧耗时统计（F12 开关显示）。
    perf: Cell<Perf>,
    /// 大纲缓存（edit_epoch 变化时重建）。
    outline: Vec<(u8, String, usize)>,
    outline_epoch: u64,
    /// 预览面板的独立行高表（图片缩放宽度与编辑区不同）。
    preview_heights: Vec<f32>,
    preview_prefix: Vec<f32>,
    preview_total: f32,
    preview_spans: Vec<(usize, usize)>,
    preview_sig: (u64, f32, u64, f32, u64),
    /// 点击测试缓存（paint 刷新，鼠标命中直读，不触发 cx.notify）。
    hit_test: RefCell<HitTestCache>,
    /// 预览面板行几何缓存（点击跳转源行用；PreviewPane paint/prepaint 刷新）。
    preview_hit_test: RefCell<PreviewHitTestCache>,
    /// 侧边栏抽屉展开状态。
    sidebar_open: bool,
    /// 侧边栏当前激活标签。
    sidebar_tab: SidebarTab,
    /// 工作区已展开文件夹集合。
    expanded_folders: HashSet<PathBuf>,
    // ---- 文件状态（持久化动作由 app 层经 EditorEvent 执行） ----
    /// 当前文档路径（未命名文档为 None）。
    path: Option<std::path::PathBuf>,
    /// 最近文件（app 层注入）。
    recents: Vec<std::path::PathBuf>,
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
    /// AI 流式预览 Ghost Text 状态。
    ai_ghost: Option<AiGhostState>,
    /// AI 请求取消令牌（Esc / 切换文档 / 弃用时置 true）。
    ai_cancel: Arc<AtomicBool>,
    /// 工作区文件名过滤输入框。
    workspace_filter_input: Entity<TextInput>,
    /// 工作区全局正文搜索输入框。
    workspace_search_input: Entity<TextInput>,
    /// 工作区全局搜索是否区分大小写。
    workspace_search_case: bool,
    /// 工作区全局搜索命中条目缓存。
    workspace_search_hits: Vec<WorkspaceSearchHit>,
    /// 工作区全局搜索后台代次。
    workspace_search_gen: u64,
    /// 当前笔记的反向链接缓存。
    backlinks: Vec<BacklinkHit>,
    /// 反向链接后台扫描代次。
    backlinks_gen: u64,
    /// 侧边栏大纲被折叠的父标题 `block_start` 偏移集合。
    collapsed_outline_headings: HashSet<usize>,
    /// `[[Wiki 双链]]` 输入补全浮层状态。
    wiki_menu: Option<WikiMenuState>,
    /// 跨文件跳转待落地偏移 `(目标路径, 字节偏移)`。
    pending_jump_offset: Option<(PathBuf, usize)>,
    /// 双栏预览模式：左编辑态全源码，右渲染态全文。
    preview_mode: bool,
    /// 纯源码编辑模式（Ctrl+E）：全部块以源码态呈现，不隐藏围栏或表格标记。
    source_mode: bool,
    /// 查找替换栏展开中。
    search_open: bool,
    /// 查找区分大小写。
    search_case_sensitive: bool,
    /// 查找全词匹配。
    search_whole_word: bool,
    /// 查找使用正则表达式。
    search_regex: bool,
    /// 搜索词输入框。
    query_input: Entity<TextInput>,
    /// 替换词输入框。
    replace_input: Entity<TextInput>,
    /// 全文匹配区间（渲染帧内随查询/文档重算）。
    matches: Vec<Range<usize>>,
    /// 当前匹配序号。
    match_index: usize,
    /// 距上次落盘有修改。
    dirty: bool,
    /// 当前文档已知磁盘修改时间（外部变更监测用）。
    disk_mtime: Option<std::time::SystemTime>,
    /// 磁盘文件已被外部程序修改的提示标记。
    external_modified: bool,
    /// 待确认关闭弹窗（关闭脏标签/脏窗口）。
    pending_close: Option<PendingClose>,
    /// 用户确认后放行关窗（绕过二次拦截）。
    allow_window_close: bool,
    /// 自动保存防抖代次：每次编辑 +1，只有最新代次的定时器生效。
    save_generation: u64,
    /// 顶栏提示（如"已从崩溃快照恢复"）。
    note: Option<String>,
    /// 状态栏短暂提示自动清除代次。
    note_gen: u64,
    /// 分栏同步滚动时记录上一次编辑区 Y 偏移（用于判别滚动发起方）。
    last_editor_scroll_y: Cell<f32>,
    /// 分栏同步滚动时记录上一次预览区 Y 偏移（用于判别滚动发起方）。
    last_preview_scroll_y: Cell<f32>,
    /// 当前激活的菜单栏分类（文件、编辑、格式、查看；None = 无菜单展开）。
    pub active_menu: Option<MenuCategory>,
    /// 当前激活的二级子菜单（如最近文件列表、导出格式列表；None = 无二级菜单展开）。
    pub active_submenu: Option<SubMenuCategory>,
    /// 右键上下文菜单状态（种类 + 窗口坐标）。
    pub active_context_menu: Option<(ContextMenuKind, Point<Pixels>)>,
    /// 侧边栏正在内联重命名的文件路径。
    renaming_path: Option<PathBuf>,
    /// 侧边栏重命名输入框。
    rename_input: Entity<TextInput>,
    /// Ctrl+K 快速文件切换浮层是否展开。
    quick_open: bool,
    /// Ctrl+K 快速文件切换输入框。
    quick_open_input: Entity<TextInput>,
    /// Ctrl+K 候选高亮索引。
    quick_open_selected: usize,
    /// `/` 斜杠命令浮层状态。
    slash_menu: Option<SlashMenuState>,
    /// 全局命令面板（F1 / Ctrl+Shift+Space）是否展开。
    command_palette: bool,
    /// 全局命令面板输入框。
    command_palette_input: Entity<TextInput>,
    /// 全局命令面板候选高亮索引。
    command_palette_selected: usize,
    /// AI 自定义指令弹窗开关。
    ai_prompt_open: bool,
    /// AI 自定义指令输入框。
    ai_prompt_input: Entity<TextInput>,
    /// 导出配置弹窗是否展开。
    export_dialog_open: bool,
    /// 导出配置参数状态。
    export_dialog_state: ExportDialogState,
    /// 最近点击“复制”的代码块 `(块索引, 起始时间戳)`（用于弹出/回落动画反馈）。
    copied_code_block: Option<(usize, std::time::Instant)>,
    /// 复制提示动画任务代次（新点击自动作废旧定时器）。
    copied_anim_gen: u64,
    /// 当前鼠标悬浮中的代码块复制按钮索引。
    hovered_copy_block: Option<usize>,
    /// 当前鼠标悬停的超链接或双链目标（用于手型指针与状态栏预览）。
    hovered_link: Option<String>,
    /// 当前鼠标悬停的已渲染数学公式 LaTeX 源码（用于状态栏提示）。
    hovered_math: Option<String>,
    /// 格式菜单交互式表格行列选择器悬停行列 `(row, col)`。
    table_grid_hover: Option<(usize, usize)>,
    /// 表格悬浮工具栏是否整体折叠为紧凑徽标。
    table_toolbar_collapsed: bool,
    /// 表格悬浮工具栏是否展开「更多」抽屉面板。
    table_toolbar_more: bool,
    /// 代码块语言选择器浮层 `(块索引, 窗口锚点)`。
    code_lang_picker: Option<(usize, Point<Pixels>)>,
    /// 图片全屏 Lightbox 预览状态。
    lightbox_image: Option<LightboxImage>,
    /// 悬停链接的丰富预览摘要（用于编辑器右下角浮动提示卡片）。
    hovered_link_preview: Option<String>,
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

/// 渲染表格单元格命中测试区域与对应源文档偏移。
#[derive(Clone)]
struct TableCellHit {
    bounds: Bounds<Pixels>,
    offset: usize,
    wrapped: Option<WrappedLine>,
    text_origin: Point<Pixels>,
    cell_line_h: Pixels,
    cell_w: Pixels,
    alignment: nmd_core::TableAlignment,
    is_active: bool,
    src_start: usize,
    src_end: usize,
}

/// 命中测试与鼠标交互几何缓存（RefCell 包裹，paint 写入，命中时直读，不触发 cx.notify）。
#[derive(Default)]
struct HitTestCache {
    entries_base: usize,
    entries: Vec<LineEntry>,
    task_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
    table_cells: Vec<TableCellHit>,
    code_copy_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
    code_lang_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
    image_boxes: Vec<ImageHitBox>,
    math_boxes: Vec<MathHitBox>,
}

/// Slash `/` 块命令菜单状态。
#[derive(Debug, Clone, Copy)]
struct SlashMenuState {
    trigger_offset: usize,
    selected: usize,
}

/// 图片全屏 Lightbox 预览数据。
#[derive(Clone)]
pub(super) struct LightboxImage {
    pub(super) image: Arc<gpui::RenderImage>,
    pub(super) url: String,
    pub(super) alt: String,
    pub(super) src_w: u32,
    pub(super) src_h: u32,
}

/// 预览面板命中测试几何缓存（RefCell 包裹，预览 paint/prepaint 写入，不触发 cx.notify）。
#[derive(Default)]
struct PreviewHitTestCache {
    preview_entries_base: usize,
    preview_entries: Vec<(Point<Pixels>, Pixels)>,
    preview_code_copy_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
}

impl BlockPrototype {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query_input = cx.new(|cx| TextInput::new("查找…", cx));
        let replace_input = cx.new(|cx| TextInput::new("替换为…", cx));
        let workspace_filter_input = cx.new(|cx| TextInput::new("筛选工作区文件…", cx));
        let workspace_search_input = cx.new(|cx| TextInput::new("搜索工作区正文…", cx));
        let quick_open_input = cx.new(|cx| TextInput::new("输入文件名快速切换…", cx));
        let command_palette_input = cx.new(|cx| TextInput::new("搜索命令或快捷键…", cx));
        let ai_prompt_input = cx
            .new(|cx| TextInput::new("输入指令（如：转为 LaTeX 公式 / 整理成表格 / 英译中）…", cx));

        cx.subscribe(&query_input, |this, _, _: &TextInputChanged, cx| {
            if this.search_open {
                this.recompute_matches(cx);
                cx.notify();
            }
        })
        .detach();

        cx.subscribe(&workspace_filter_input, |_, _, _: &TextInputChanged, cx| {
            cx.notify();
        })
        .detach();

        cx.subscribe(
            &workspace_search_input,
            |this, _, _: &TextInputChanged, cx| {
                this.trigger_workspace_search(cx);
                cx.notify();
            },
        )
        .detach();

        cx.subscribe(&quick_open_input, |this, _, _: &TextInputChanged, cx| {
            this.quick_open_selected = 0;
            cx.notify();
        })
        .detach();

        cx.subscribe(&quick_open_input, |this, _, _: &TextInputSubmitted, cx| {
            this.confirm_quick_open(cx);
        })
        .detach();

        cx.subscribe(
            &command_palette_input,
            |this, _, _: &TextInputChanged, cx| {
                this.command_palette_selected = 0;
                cx.notify();
            },
        )
        .detach();

        cx.subscribe(
            &command_palette_input,
            |this, _, _: &TextInputSubmitted, cx| {
                this.confirm_command_palette_no_window(cx);
            },
        )
        .detach();

        cx.subscribe(&ai_prompt_input, |this, _, _: &TextInputSubmitted, cx| {
            let instr = this.ai_prompt_input.read(cx).content();
            this.submit_ai_custom_instruction(&instr, None, cx);
        })
        .detach();

        Self {
            doc: Document::from_markdown(
                "# 树莓派烘焙手记\n\n周末试了**冷萃版**司康，配方来自[烘焙笔记](https://example.com)。\n\n- 面团冷藏 30 分钟\n- [ ] 预热烤箱到 200°C\n- [x] 称量干料\n\n> 烘焙的关键是`耐心`，其次才是配方。\n\n```rust\nlet oven = Oven::preheat(200);\n```\n\n下周计划：改用 ~~低筋面粉~~ 高筋面粉，\n观察成品组织。",
            ),
            history: History::new(),
            focus: cx.focus_handle(),
            sel: Selection::collapsed(0),
            desired_col: 0,
            desired_x: None,
            marked_range: None,
            is_selecting: false,
            rendered: RefCell::new(Vec::new()),
            image_cache: HashMap::new(),
            image_loading: RefCell::new(HashSet::new()),
            math_renderer: None,
            math_cache: HashMap::new(),
            math_loading: RefCell::new(HashSet::new()),
            image_version: 0,
            code_runs_cache: RefCell::new(HashMap::new()),
            line_heights: Vec::new(),
            line_prefix: vec![0.0],
            block_spans: Vec::new(),
            heights_sig: (u64::MAX, 0.0, 0, 0.0, None, false, u64::MAX), // 首帧强制重建
            total_height: 0.0,
            visual_counts: Vec::new(),
            preview_counts: Vec::new(),
            counts_sig: (0.0, 0),
            preview_counts_sig: (0.0, 0),
            settings_gen: 0,
            editor_width: 0.0,
            scroll_handle: gpui::ScrollHandle::new(),
            editor_scrollbar: crate::scrollbar::ScrollbarState::new(),
            preview_scroll_handle: gpui::ScrollHandle::new(),
            preview_scrollbar: crate::scrollbar::ScrollbarState::new(),
            sidebar_scroll_handle: gpui::ScrollHandle::new(),
            sidebar_scrollbar: crate::scrollbar::ScrollbarState::new(),
            tabs_scroll_handle: gpui::ScrollHandle::new(),
            tabs_scrollbar: crate::scrollbar::ScrollbarState::new(),
            popup_scroll_handle: gpui::ScrollHandle::new(),
            popup_scrollbar: crate::scrollbar::ScrollbarState::new(),
            scroll_caret: false,
            scroll_caret_align_top: false,
            viewport_h: Cell::new(600.0),
            perf: Cell::new(Perf::default()),
            outline: Vec::new(),
            outline_epoch: u64::MAX,
            preview_heights: Vec::new(),
            preview_prefix: vec![0.0],
            preview_total: 0.0,
            preview_spans: Vec::new(),
            preview_sig: (u64::MAX, 0.0, 0, 0.0, u64::MAX),
            hit_test: RefCell::new(HitTestCache::default()),
            preview_hit_test: RefCell::new(PreviewHitTestCache::default()),
            sidebar_open: true,
            sidebar_tab: SidebarTab::Files,
            expanded_folders: HashSet::new(),
            path: None,
            recents: Vec::new(),
            workspace_dir: None,
            workspace_files: Vec::new(),
            tabs: Vec::new(),
            active_tab: 0,
            workspace: WorkspaceUi::default(),
            ai_busy: false,
            ai_ghost: None,
            ai_cancel: Arc::new(AtomicBool::new(false)),
            workspace_filter_input,
            workspace_search_input,
            workspace_search_case: false,
            workspace_search_hits: Vec::new(),
            workspace_search_gen: 0,
            backlinks: Vec::new(),
            backlinks_gen: 0,
            collapsed_outline_headings: HashSet::new(),
            wiki_menu: None,
            pending_jump_offset: None,
            settings: UiSettings::default(),
            preview_mode: false,
            source_mode: false,
            search_open: false,
            search_case_sensitive: true,
            search_whole_word: false,
            search_regex: false,
            query_input,
            replace_input,
            matches: Vec::new(),
            match_index: 0,
            dirty: false,
            disk_mtime: None,
            external_modified: false,
            pending_close: None,
            allow_window_close: false,
            save_generation: 0,
            note: None,
            note_gen: 0,
            last_editor_scroll_y: Cell::new(0.0),
            last_preview_scroll_y: Cell::new(0.0),
            active_menu: None,
            active_submenu: None,
            active_context_menu: None,
            renaming_path: None,
            rename_input: cx.new(|cx| TextInput::new("新文件名…", cx)),
            quick_open: false,
            quick_open_input,
            quick_open_selected: 0,
            slash_menu: None,
            command_palette: false,
            command_palette_input,
            command_palette_selected: 0,
            ai_prompt_open: false,
            ai_prompt_input,
            export_dialog_open: false,
            export_dialog_state: ExportDialogState::default(),
            copied_code_block: None,
            copied_anim_gen: 0,
            hovered_copy_block: None,
            hovered_link: None,
            hovered_math: None,
            table_grid_hover: None,
            table_toolbar_collapsed: false,
            table_toolbar_more: false,
            code_lang_picker: None,
            lightbox_image: None,
            hovered_link_preview: None,
        }
    }

    // ---- 状态一致性 ----

    fn sync_col(&mut self) {
        self.desired_col = cursor::col_of(&self.doc, self.sel.head);
        self.desired_x = None;
        self.scroll_caret = true;
    }

    fn clear_stale_ghost(&mut self) {
        if self.ai_ghost.take().is_some() {
            self.ai_busy = false;
        }
    }

    /// 组词中移动光标时，preedit 文本保留为普通文本。
    fn commit_mark(&mut self) {
        self.marked_range = None;
    }

    /// 编辑后钩子：渲染缓存按块 revision 自动失效，此处仅处理需即时
    /// 联动的派生状态（搜索匹配重算 + 清理失效 Ghost Text）。
    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        self.clear_stale_ghost();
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

    pub fn disk_mtime(&self) -> Option<std::time::SystemTime> {
        self.disk_mtime
    }

    pub fn external_modified(&self) -> bool {
        self.external_modified
    }

    pub fn set_external_modified(&mut self, changed: bool, cx: &mut Context<Self>) {
        if self.external_modified != changed {
            self.external_modified = changed;
            cx.notify();
        }
    }

    pub fn update_workspace_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.workspace_files != files {
            self.workspace_files = files;
            cx.notify();
        }
    }

    fn read_disk_mtime(path: Option<&Path>) -> Option<std::time::SystemTime> {
        path.and_then(|p| std::fs::metadata(p).ok()?.modified().ok())
    }

    pub fn set_math_renderer(&mut self, renderer: MathRenderer) {
        self.math_renderer = Some(renderer);
        self.math_cache.clear();
        self.math_loading.borrow_mut().clear();
        self.image_version += 1;
    }

    pub fn ai_cancel_token(&self) -> Arc<AtomicBool> {
        self.ai_cancel.clone()
    }

    /// 打开/新建/恢复：整体替换文档。
    pub fn set_document(
        &mut self,
        path: Option<&std::path::Path>,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        self.ai_cancel.store(true, Ordering::Relaxed);
        self.doc = Document::from_markdown(content);
        self.path = path.map(std::path::PathBuf::from);
        self.disk_mtime = Self::read_disk_mtime(path);
        self.external_modified = false;
        self.ai_ghost = None;
        self.ai_busy = false;
        self.history = History::new();
        self.sel = Selection::collapsed(0);
        self.desired_col = 0;
        self.desired_x = None;
        self.marked_range = None;
        // 整体替换文档：派生缓存全部失效
        self.rendered.borrow_mut().clear();
        self.code_runs_cache.borrow_mut().clear();
        self.image_cache.clear();
        self.image_loading.borrow_mut().clear();
        self.image_version += 1;
        self.heights_sig = (u64::MAX, 0.0, 0, 0.0, None, false, u64::MAX);
        self.preview_sig = (u64::MAX, 0.0, 0, 0.0, u64::MAX);
        self.visual_counts.clear();
        self.preview_counts.clear();
        self.counts_sig = (0.0, self.settings_gen);
        self.preview_counts_sig = (0.0, self.settings_gen);
        self.outline_epoch = u64::MAX;
        self.collapsed_outline_headings.clear();
        self.wiki_menu = None;
        self.hit_test.borrow_mut().entries.clear();
        self.hit_test.borrow_mut().task_boxes.clear();
        self.hit_test.borrow_mut().table_cells.clear();
        self.preview_hit_test.borrow_mut().preview_entries.clear();
        self.dirty = false;
        self.save_generation += 1; // 取消在途自动保存
        self.sync_col();
        if let Some((target_path, jump_off)) = self.pending_jump_offset.take()
            && self.path.as_deref() == Some(target_path.as_path())
        {
            let clamped = jump_off.min(self.doc.len_bytes());
            self.sel = Selection::collapsed(clamped);
            self.sync_col();
            self.scroll_caret = true;
            self.scroll_caret_align_top = true;
        }
        if !self.tabs.is_empty() {
            let slot = self.active_tab.min(self.tabs.len() - 1);
            self.tabs[slot] = TabSnapshot {
                path: path.map(std::path::PathBuf::from),
                content: content.to_string(),
                cursor: self.sel.head,
                dirty: false,
                history: History::new(),
                scroll_y: 0.0,
                disk_mtime: self.disk_mtime,
            };
            self.active_tab = slot;
        }
        if self.sidebar_tab == SidebarTab::Outline {
            self.refresh_backlinks(cx);
        }
        cx.notify();
    }

    /// 视觉行数同步（wrap 布局核心，Phase 2-G1）：编辑日志逐条
    /// splice + 重算波及行；宽度/设置代次变化全量重算。
    /// `preview` 选择预览面板的独立状态（宽度不同、行数独立）。
    fn apply_edit_log_to_layout(
        &mut self,
        log: &nmd_core::EditLog,
        _window: &mut Window,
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

        if sig != new_sig || log.overflow {
            // 全量快速算术重算
            let code_wrap = !preview && self.settings.code_wrap;
            counts.clear();
            counts.reserve(self.doc.line_count());
            for line in 0..self.doc.line_count() {
                let count =
                    line_visual_count_with_code_wrap(&self.doc, line, base_size, width, code_wrap);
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
        for record in &log.records {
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
            let last = record
                .last_line
                .min(self.doc.line_count().saturating_sub(1));
            let code_wrap = !preview && self.settings.code_wrap;
            for line in record.first_line..=last {
                if line < counts.len() {
                    counts[line] = line_visual_count_with_code_wrap(
                        &self.doc, line, base_size, width, code_wrap,
                    );
                }
            }
        }
        counts.resize(self.doc.line_count(), 1);
    }

    /// 光标滚入视口（Phase 2-G2）：内容坐标 = 行高前缀 + wrap 行内偏移；
    /// 视口 = [−offset.y, −offset.y + 视口高]。`align_top` 为真时将目标对齐到视口顶部。
    fn scroll_caret_into_view(&mut self, align_top: bool) {
        let len = self.doc.len_bytes();
        let head = self.sel.head.min(len);
        let line = self.doc.line_of(head);
        let Some(&line_top) = self.line_prefix.get(line) else {
            return;
        };
        let mut content_y = line_top;
        let lh_scale = self.settings.line_height.max(1.0);
        let mut text_h = f32::from(px(18.)) * lh_scale;
        // 视觉行内偏移（wrap）：用上一帧 entries 近似（差一帧可接受）
        {
            let ht = self.hit_test.borrow();
            if let Some(entry) = line
                .checked_sub(ht.entries_base)
                .and_then(|index| ht.entries.get(index))
            {
                if let Some(wrapped) = &entry.wrapped {
                    let local = head - self.doc.line_start(line);
                    if let Some(pos) = wrapped.position_for_index(local, px(entry.row_h)) {
                        content_y += f32::from(pos.y);
                    }
                }
                text_h = f32::from(entry.font_size) * lh_scale;
            }
        }
        let viewport_h = self.viewport_h.get().max(60.0);
        let max_scroll = (self.total_height - viewport_h).max(0.0);
        let offset_y = f32::from(self.scroll_handle.offset().y);
        let view_top = -offset_y;
        if align_top && !self.settings.typewriter_scroll {
            let target = (content_y - 24.0).clamp(0.0, max_scroll);
            self.scroll_handle.set_offset(point(px(0.), px(-target)));
            return;
        }
        if self.settings.typewriter_scroll {
            let target = (content_y - viewport_h * 0.42).clamp(0.0, max_scroll);
            if (target - view_top).abs() > 2.0 {
                self.scroll_handle.set_offset(point(px(0.), px(-target)));
            }
            return;
        }
        let view_bottom = view_top + viewport_h;
        if (content_y < view_top) || (content_y + text_h > view_bottom) {
            let target = if content_y < view_top {
                content_y
            } else {
                content_y + text_h - viewport_h
            }
            .clamp(0.0, max_scroll);
            self.scroll_handle.set_offset(point(px(0.), px(-target)));
        }
    }

    /// 行高表同步（脏检测：edit_epoch/字号/图片版本/宽度/设置任一变化 →
    /// O(行数) 纯算术重建；request_layout 直读 total，不再逐行求和）。
    fn sync_heights(&mut self, base_size: f32) {
        let active_block = self.doc.block_at(self.sel.head.min(self.doc.len_bytes()));
        let all_source = self.preview_mode || self.source_mode;
        let sig = (
            self.doc.edit_epoch(),
            base_size,
            self.image_version,
            self.editor_width,
            active_block,
            all_source,
            self.settings_gen,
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
            &self.math_cache,
            doc_dir.as_deref(),
            base_size,
            self.editor_width,
            active_block,
            !all_source,
            self.settings.line_height,
        );
        self.line_heights = table.heights;
        self.line_prefix = table.prefix;
        self.block_spans = table.spans;
        self.total_height = table.total;
        self.heights_sig = sig;
    }

    /// 预览面板行高表（图片缩放宽度与编辑区不同 → 独立表）。
    fn sync_preview_heights(&mut self, base_size: f32, width: f32) {
        let sig = (
            self.doc.edit_epoch(),
            base_size,
            self.image_version,
            width,
            self.settings_gen,
        );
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
            &self.math_cache,
            doc_dir.as_deref(),
            base_size,
            width,
            None,
            true,
            self.settings.line_height,
        );
        self.preview_heights = table.heights;
        self.preview_prefix = table.prefix;
        self.preview_spans = table.spans;
        self.preview_total = table.total;
        self.preview_sig = sig;
    }

    /// 保存成功后回写路径并清除脏标记。
    pub fn set_path(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.disk_mtime = Self::read_disk_mtime(Some(&path));
        self.external_modified = false;
        self.path = Some(path);
        self.dirty = false;
        cx.notify();
    }

    /// 保存并迁移临时图片资源后更新路径与文档正文（保持光标位置并刷新缓存）。
    pub fn apply_saved_migration(
        &mut self,
        path: std::path::PathBuf,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        if self.content() != content {
            let saved_cursor = self.sel.head;
            self.set_document(Some(&path), content, cx);
            let clamped = saved_cursor.min(self.doc.len_bytes());
            self.sel = Selection::collapsed(clamped);
            if !self.tabs.is_empty() {
                let slot = self.active_tab.min(self.tabs.len() - 1);
                self.tabs[slot].cursor = clamped;
            }
            self.sync_col();
            cx.notify();
        } else {
            self.set_path(path, cx);
        }
    }

    pub fn set_saved(&mut self, cx: &mut Context<Self>) {
        self.disk_mtime = Self::read_disk_mtime(self.path.as_deref());
        self.external_modified = false;
        self.dirty = false;
        cx.notify();
    }

    pub fn refresh_disk_mtime(&mut self) {
        self.disk_mtime = Self::read_disk_mtime(self.path.as_deref());
        self.external_modified = false;
    }

    /// 外部文件更新后重载当前标签页内容。
    pub fn reload_current_from_disk(&mut self, path: &Path, content: &str, cx: &mut Context<Self>) {
        if self.path.as_deref() != Some(path) {
            return;
        }
        let cursor = self.sel.head;
        self.set_document(Some(path), content, cx);
        let len = self.doc.len_bytes();
        self.sel = Selection::collapsed(cursor.min(len));
        self.sync_col();
        self.set_note(Some("已从磁盘重新加载".into()), cx);
    }

    pub fn set_note(&mut self, note: Option<String>, cx: &mut Context<Self>) {
        self.note = note.clone();
        self.note_gen = self.note_gen.wrapping_add(1);
        let gen_id = self.note_gen;
        if let Some(msg) = note
            && !msg.contains("失败")
            && !msg.contains("正在")
        {
            let bg = cx.background_executor().clone();
            cx.spawn(async move |view, cx| {
                bg.timer(std::time::Duration::from_secs(3)).await;
                let _ = view.update(cx, |this, cx| {
                    if this.note_gen == gen_id {
                        this.note = None;
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    pub fn set_recents(&mut self, paths: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        self.recents = paths;
        cx.notify();
    }

    /// 每次编辑后调用：标记脏 + 按设置的防抖延迟触发自动保存（0 = 仅手动保存）。
    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.save_generation += 1;
        let delay_ms = self.settings.autosave_delay_ms;
        if delay_ms == 0 {
            return;
        }
        let generation = self.save_generation;
        cx.spawn(async move |view, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(delay_ms))
                .await;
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

    fn in_grid_table(&self) -> bool {
        !self.source_mode
            && matches!(
                self.doc
                    .block_kind_at(self.sel.head.min(self.doc.len_bytes())),
                Some(BlockKind::Table { .. })
            )
    }

    fn left(&mut self, _: &Left, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_left(&self.doc, &mut self.sel, false) {
            commands::move_left(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    fn right(&mut self, _: &Right, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_right(&self.doc, &mut self.sel, false) {
            commands::move_right(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    /// 基于 `hit_test` 视觉行几何进行像素 X 对齐的上下行移动；若行在视口缓存外则回退 `desired_col`。
    fn move_vertical(&mut self, delta: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_mark();
        let head = self.sel.head.min(self.doc.len_bytes());
        let cur_line = self.doc.line_of(head);
        let cur_ls = self.doc.line_start(cur_line);

        if self.in_grid_table() && !extend {
            // 若单元格本身存在多视觉行折行且仍在单元格内部移动，则沿视觉 X 坐标折行上下移动；
            // 跨出当前单元格边界时由引擎按逻辑列跳转相邻数据行/表头（跳过分隔行）。
            let stay_in_wrapped_cell = {
                let ht = self.hit_test.borrow();
                ht.entries
                    .get(cur_line.wrapping_sub(ht.entries_base))
                    .and_then(|entry| {
                        let wrapped = entry.wrapped.as_ref()?;
                        let bounds = commands::table_cell_editable_bounds(&self.doc, head)?;
                        let local = head.saturating_sub(bounds.0).min(wrapped.len());
                        let pos = wrapped.position_for_index(local, px(entry.row_h))?;
                        let rows = wrapped_row_ranges(wrapped).len() as isize;
                        let cur_row = if entry.row_h > 0.0 {
                            (f32::from(pos.y) / entry.row_h).round() as isize
                        } else {
                            0
                        };
                        let next_row = cur_row + delta;
                        (next_row >= 0 && next_row < rows).then(|| {
                            let target_x = self
                                .desired_x
                                .unwrap_or_else(|| f32::from(entry.origin.x + pos.x));
                            let y = entry.origin.y + px((next_row as f32 + 0.5) * entry.row_h);
                            let idx = wrapped
                                .closest_index_for_position(
                                    point(px(target_x) - entry.origin.x, y - entry.origin.y),
                                    px(entry.row_h),
                                )
                                .unwrap_or_else(|i| i);
                            (target_x, (bounds.0 + idx).min(bounds.1))
                        })
                    })
            };
            if let Some((target_x, new_head)) = stay_in_wrapped_cell {
                self.desired_x = Some(target_x);
                self.sel = Selection::collapsed(new_head);
                self.desired_col = cursor::col_of(&self.doc, self.sel.head);
                self.scroll_caret = true;
                cx.notify();
                return;
            }
            if commands::table_move_vertical_row(&self.doc, &mut self.sel, delta, false) {
                self.sync_col();
                self.scroll_caret = true;
                cx.notify();
                return;
            }
        }

        enum VerticalPlan {
            Hit(f32, usize, Point<Pixels>),
            Fallback,
        }

        let plan = {
            let ht = self.hit_test.borrow();
            let entry = cur_line
                .checked_sub(ht.entries_base)
                .and_then(|idx| ht.entries.get(idx));
            if let Some(entry) = entry
                && let Some(wrapped) = &entry.wrapped
            {
                let local = if let Some(row) = &entry.rendered_row {
                    let c_idx = row
                        .map
                        .partition_point(|&v| row.block_start + (v as usize) < head)
                        .min(row.content_len);
                    row.prefix_len + c_idx
                } else {
                    head.saturating_sub(cur_ls)
                };
                if let Some(pos) = wrapped.position_for_index(local, px(entry.row_h)) {
                    let target_x = self
                        .desired_x
                        .unwrap_or_else(|| f32::from(entry.origin.x + pos.x));
                    let rows = wrapped_row_ranges(wrapped).len() as isize;
                    let cur_row = if entry.row_h > 0.0 {
                        (f32::from(pos.y) / entry.row_h).round() as isize
                    } else {
                        0
                    };
                    let next_row = cur_row + delta;
                    if next_row >= 0 && next_row < rows {
                        let y = entry.origin.y + px((next_row as f32 + 0.5) * entry.row_h);
                        VerticalPlan::Hit(target_x, cur_line, point(px(target_x), y))
                    } else {
                        let target_line = cur_line as isize + delta;
                        if target_line >= 0 && (target_line as usize) < self.doc.line_count() {
                            let tl = target_line as usize;
                            if let Some(adj) = tl
                                .checked_sub(ht.entries_base)
                                .and_then(|idx| ht.entries.get(idx))
                                && let Some(adj_wrapped) = &adj.wrapped
                            {
                                let adj_rows = wrapped_row_ranges(adj_wrapped).len().max(1);
                                let adj_row = if delta < 0 { adj_rows - 1 } else { 0 };
                                let y = adj.origin.y + px((adj_row as f32 + 0.5) * adj.row_h);
                                VerticalPlan::Hit(target_x, tl, point(px(target_x), y))
                            } else {
                                VerticalPlan::Fallback
                            }
                        } else {
                            VerticalPlan::Fallback
                        }
                    }
                } else {
                    VerticalPlan::Fallback
                }
            } else {
                VerticalPlan::Fallback
            }
        };

        match plan {
            VerticalPlan::Hit(target_x, target_line, target_pt) => {
                self.desired_x = Some(target_x);
                let new_head = self.offset_at_point_in_line(target_pt, target_line);
                if extend {
                    self.sel.head = new_head;
                } else {
                    self.sel = Selection::collapsed(new_head);
                }
                self.desired_col = cursor::col_of(&self.doc, self.sel.head);
            }
            VerticalPlan::Fallback => {
                if delta < 0 {
                    commands::move_up(&self.doc, &mut self.sel, self.desired_col, extend);
                } else {
                    commands::move_down(&self.doc, &mut self.sel, self.desired_col, extend);
                }
            }
        }
        // 所见即所得模式下：↑/↓ 若落入表格分隔行（第 1 行 `| --- |`），自动越过到对应数据行/表头
        if !self.source_mode
            && !self.preview_mode
            && !extend
            && let Some(b_idx) = self.doc.block_at(self.sel.head.min(self.doc.len_bytes()))
            && matches!(self.doc.block(b_idx).kind, BlockKind::Table { .. })
        {
            let b = self.doc.block(b_idx);
            let first_line = self.doc.line_of(b.start);
            let last_line = self.doc.line_of(b.end.saturating_sub(1).max(b.start));
            let cur_after = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
            if cur_after == first_line + 1 {
                let col = commands::table_cell_col_at(
                    &self
                        .doc
                        .text_slice(self.doc.line_start(cur_line)..self.doc.line_end(cur_line)),
                    self.sel.head.saturating_sub(self.doc.line_start(cur_line)),
                )
                .unwrap_or(0);
                let target_line = if delta < 0 {
                    first_line
                } else {
                    (first_line + 2).min(last_line)
                };
                let tls = self.doc.line_start(target_line);
                let tle = self.doc.line_end(target_line);
                let ttext = self.doc.text_slice(tls..tle);
                self.sel =
                    Selection::collapsed(tls + commands::table_cell_caret_offset(&ttext, col));
            }
        }
        self.scroll_caret = true;
        cx.notify();
    }

    fn move_page(&mut self, dir: isize, extend: bool, cx: &mut Context<Self>) {
        self.commit_mark();
        let line_count = self.doc.line_count();
        if line_count == 0 {
            return;
        }
        let cur_line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let jump_h = (self.viewport_h.get().max(240.0) * 0.85).max(120.0);
        let target_line = if self.line_prefix.len() > line_count {
            let cur_y = self.line_prefix[cur_line];
            if dir < 0 {
                let target_y = (cur_y - jump_h).max(0.0);
                self.line_prefix
                    .partition_point(|&p| p <= target_y)
                    .saturating_sub(1)
                    .min(cur_line.saturating_sub(1))
            } else {
                let target_y = (cur_y + jump_h).min(self.total_height);
                self.line_prefix
                    .partition_point(|&p| p < target_y)
                    .max((cur_line + 1).min(line_count - 1))
                    .min(line_count - 1)
            }
        } else {
            let approx_lines = (jump_h / 28.0).round() as isize;
            (cur_line as isize + dir * approx_lines).clamp(0, (line_count - 1) as isize) as usize
        };
        let target_offset = self.doc.offset_at_col(target_line, self.desired_col);
        if extend {
            self.sel.head = target_offset;
        } else {
            self.sel = Selection::collapsed(target_offset);
        }
        self.scroll_caret = true;
        cx.notify();
    }

    fn up(&mut self, _: &Up, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            if count > 0 {
                state.selected = if state.selected == 0 {
                    count - 1
                } else {
                    state.selected - 1
                };
                self.wiki_menu = Some(state);
                cx.notify();
                return;
            }
        }
        if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count > 0 {
                state.selected = if state.selected == 0 {
                    count - 1
                } else {
                    state.selected - 1
                };
                self.slash_menu = Some(state);
                cx.notify();
                return;
            }
        }
        self.move_vertical(-1, false, cx);
    }

    fn down(&mut self, _: &Down, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            if count > 0 {
                state.selected = (state.selected + 1) % count;
                self.wiki_menu = Some(state);
                cx.notify();
                return;
            }
        }
        if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count > 0 {
                state.selected = (state.selected + 1) % count;
                self.slash_menu = Some(state);
                cx.notify();
                return;
            }
        }
        self.move_vertical(1, false, cx);
    }

    fn page_up(&mut self, _: &PageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(-1, false, cx);
    }

    fn page_down(&mut self, _: &PageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(1, false, cx);
    }

    fn select_page_up(&mut self, _: &SelectPageUp, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(-1, true, cx);
    }

    fn select_page_down(&mut self, _: &SelectPageDown, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_menu = None;
        self.move_page(1, true, cx);
    }

    fn home(&mut self, _: &Home, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_home(&self.doc, &mut self.sel, false) {
            commands::move_home(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    fn end(&mut self, _: &End, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_end(&self.doc, &mut self.sel, false) {
            commands::move_end(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    fn word_left(&mut self, _: &WordLeft, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table() || !commands::table_move_word_left(&self.doc, &mut self.sel, false)
        {
            commands::move_word_left(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    fn word_right(&mut self, _: &WordRight, _: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        if !self.in_grid_table()
            || !commands::table_move_word_right(&self.doc, &mut self.sel, false)
        {
            commands::move_word_right(&self.doc, &mut self.sel, false);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_left(&mut self, _: &SelectLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_left(&self.doc, &mut self.sel, true) {
            commands::move_left(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_right(&mut self, _: &SelectRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_right(&self.doc, &mut self.sel, true) {
            commands::move_right(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_up(&mut self, _: &SelectUp, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(-1, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, _: &mut Window, cx: &mut Context<Self>) {
        self.move_vertical(1, true, cx);
    }

    fn select_home(&mut self, _: &SelectHome, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_home(&self.doc, &mut self.sel, true) {
            commands::move_home(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_end(&mut self, _: &SelectEnd, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_end(&self.doc, &mut self.sel, true) {
            commands::move_end(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_word_left(&self.doc, &mut self.sel, true)
        {
            commands::move_word_left(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_word_right(&mut self, _: &SelectWordRight, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_move_word_right(&self.doc, &mut self.sel, true)
        {
            commands::move_word_right(&self.doc, &mut self.sel, true);
        }
        self.sync_col();
        cx.notify();
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if !self.in_grid_table() || !commands::table_select_all(&self.doc, &mut self.sel) {
            commands::select_all(&self.doc, &mut self.sel);
        }
        self.scroll_caret = true;
        cx.notify();
    }

    // ---- 编辑 ----

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        if !self.in_grid_table()
            || !commands::table_backspace(&mut self.doc, &mut self.sel, &mut self.history, now)
        {
            commands::smart_backspace(&mut self.doc, &mut self.sel, &mut self.history, now);
        }
        self.sync_slash_menu();
        self.sync_wiki_menu();
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn delete_forward(&mut self, _: &DeleteForward, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        if !self.in_grid_table()
            || !commands::table_delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now)
        {
            commands::delete_forward(&mut self.doc, &mut self.sel, &mut self.history, now);
        }
        self.sync_slash_menu();
        self.sync_wiki_menu();
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_wiki_menu(Some(window), cx) {
            return;
        }
        if self.confirm_slash_menu(Some(window), cx) {
            return;
        }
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

    // ---- 行内标记与块格式快捷键 ----

    fn apply_inline_pair(
        &mut self,
        prefix: &str,
        suffix: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::wrap_or_insert_pair(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            prefix,
            suffix,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn toggle_bold(&mut self, _: &ToggleBold, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_inline_pair("**", "**", window, cx);
    }

    fn toggle_italic(&mut self, _: &ToggleItalic, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_inline_pair("*", "*", window, cx);
    }

    fn toggle_inline_code(
        &mut self,
        _: &ToggleInlineCode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("`", "`", window, cx);
    }

    fn toggle_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("~~", "~~", window, cx);
    }

    fn toggle_highlight(
        &mut self,
        _: &ToggleHighlight,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_inline_pair("==", "==", window, cx);
    }

    fn insert_link_action(&mut self, _: &InsertLink, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        commands::insert_link(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn insert_code_block_action(
        &mut self,
        _: &InsertCodeBlock,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::insert_code_block(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn apply_line_prefix(
        &mut self,
        mode: commands::LinePrefixMode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::toggle_line_prefix(&mut self.doc, &mut self.sel, &mut self.history, mode, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn toggle_bullet_list(
        &mut self,
        _: &ToggleBulletList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Bullet, window, cx);
    }

    fn toggle_ordered_list(
        &mut self,
        _: &ToggleOrderedList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Ordered, window, cx);
    }

    fn toggle_task_list(
        &mut self,
        _: &ToggleTaskList,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.apply_line_prefix(commands::LinePrefixMode::Task, window, cx);
    }

    fn toggle_quote(&mut self, _: &ToggleQuote, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_line_prefix(commands::LinePrefixMode::Quote, window, cx);
    }

    fn move_line_up_action(&mut self, _: &MoveLineUp, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_mark();
        let now = self.now();
        if commands::move_lines_up(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn move_line_down_action(
        &mut self,
        _: &MoveLineDown,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        if commands::move_lines_down(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn duplicate_line_action(
        &mut self,
        _: &DuplicateLine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.commit_mark();
        let now = self.now();
        commands::duplicate_lines(&mut self.doc, &mut self.sel, &mut self.history, now);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    // ---- AI 辅助写作 ----

    fn ai_continue_action(&mut self, _: &AiContinue, _: &mut Window, cx: &mut Context<Self>) {
        if self.ai_busy {
            return;
        }
        self.ai_busy = true;
        let context = self
            .doc
            .text_slice(0..self.sel.head.min(self.doc.len_bytes()));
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

    fn ai_custom_action(&mut self, instruction: &str, use_selection: bool, cx: &mut Context<Self>) {
        if self.ai_busy || instruction.trim().is_empty() {
            return;
        }
        let input = if use_selection {
            let range = self.sel.range();
            if range.is_empty() {
                return;
            }
            self.doc.text_slice(range)
        } else {
            self.doc
                .text_slice(0..self.sel.head.min(self.doc.len_bytes()))
        };
        self.ai_busy = true;
        cx.emit(EditorEvent::AiCustom {
            instruction: instruction.to_string(),
            input,
        });
        cx.notify();
    }

    fn ai_custom_open_action(
        &mut self,
        _: &AiCustomOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.quick_open = false;
        self.command_palette = false;
        self.ai_prompt_open = !self.ai_prompt_open;
        if self.ai_prompt_open {
            self.ai_prompt_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.ai_prompt_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn submit_ai_custom_instruction(
        &mut self,
        instruction: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let trimmed = instruction.trim();
        self.ai_prompt_open = false;
        if !trimmed.is_empty() {
            let has_sel = !self.sel.is_empty();
            self.ai_custom_action(trimmed, has_sel, cx);
        }
        if let Some(w) = window {
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn confirm_export_dialog(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        self.export_dialog_open = false;
        let st = self.export_dialog_state;
        match st.format {
            ExportFormat::Html => cx.emit(EditorEvent::ExportHtmlCustom {
                include_toc: st.html_include_toc,
                light_only: st.html_light_only,
            }),
            ExportFormat::Pdf => cx.emit(EditorEvent::ExportPdfCustom {
                paper: st.pdf_paper,
                margin_cm: st.pdf_margin_cm,
                font_pt: st.pdf_font_pt,
                page_numbers: st.pdf_page_numbers,
            }),
            ExportFormat::Docx => cx.emit(EditorEvent::ExportDocx),
        }
        if let Some(w) = window {
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    pub fn ai_target_info(&self) -> (usize, Option<Range<usize>>) {
        let len = self.doc.len_bytes();
        let range = self.sel.range();
        if range.is_empty() {
            (self.sel.head.min(len), None)
        } else {
            (
                range.end.min(len),
                Some(range.start.min(len)..range.end.min(len)),
            )
        }
    }

    /// 启动 AI 流式 Ghost Text 预览。
    pub fn start_ai_ghost(
        &mut self,
        at: usize,
        replace_range: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        self.ai_cancel.store(true, Ordering::Relaxed);
        self.ai_cancel = Arc::new(AtomicBool::new(false));
        let at = at.min(self.doc.len_bytes());
        self.ai_busy = true;
        self.ai_ghost = Some(AiGhostState {
            at,
            text: String::new(),
            replace_range,
            streaming: true,
        });
        self.note = Some("AI 生成中…（Tab 采纳 / Esc 放弃）".into());
        cx.notify();
    }

    /// 追加 AI 流式切片到 Ghost Text（仅在预览仍处于激活态时追加）。
    pub fn append_ai_ghost(&mut self, chunk: &str, cx: &mut Context<Self>) {
        if let Some(ghost) = self.ai_ghost.as_mut() {
            ghost.text.push_str(chunk);
            cx.notify();
        }
    }

    /// 标记 AI 流式输出完成，保持 Ghost Text 等待用户按 `Tab` 采纳或 `Esc` 放弃。
    pub fn finish_ai_ghost(&mut self, cx: &mut Context<Self>) {
        self.ai_busy = false;
        if let Some(ghost) = self.ai_ghost.as_mut() {
            ghost.streaming = false;
            if ghost.text.trim().is_empty() {
                self.ai_ghost = None;
                self.note = None;
            } else {
                self.note = Some("AI 建议就绪：按 Tab 采纳 / Esc 放弃".into());
            }
        }
        cx.notify();
    }

    /// 按 `Tab` 采纳当前 Ghost Text（合并为单次可撤销事务）。
    pub fn accept_ai_ghost(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(ghost) = self.ai_ghost.take() else {
            return false;
        };
        self.ai_busy = false;
        self.note = None;
        if ghost.text.is_empty() {
            cx.notify();
            return true;
        }
        let now = self.now();
        if let Some(range) = ghost.replace_range {
            let len = self.doc.len_bytes();
            let clamped = range.start.min(len)..range.end.min(len);
            commands::replace_range(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                clamped,
                &ghost.text,
                now,
            );
        } else {
            let at = ghost.at.min(self.doc.len_bytes());
            self.sel = Selection::collapsed(at);
            commands::insert_text(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                &ghost.text,
                now,
            );
        }
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
        true
    }

    /// 按 `Esc` 放弃当前 Ghost Text 并取消在途网络请求。
    pub fn discard_ai_ghost(&mut self, cx: &mut Context<Self>) -> bool {
        self.ai_cancel.store(true, Ordering::Relaxed);
        if self.ai_ghost.take().is_some() {
            self.ai_busy = false;
            self.note = None;
            cx.notify();
            true
        } else {
            false
        }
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
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            range,
            text,
            now,
        );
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

    fn save_as(&mut self, _: &SaveAs, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::SaveAsRequested);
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

    fn export_docx_action(&mut self, _: &ExportDocx, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::ExportDocx);
    }

    fn open_settings_action(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::SettingsWindow);
    }

    fn toggle_sidebar_button(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    pub fn set_active_menu(&mut self, menu: Option<MenuCategory>, cx: &mut Context<Self>) {
        self.active_menu = menu;
        self.active_submenu = None;
        self.active_context_menu = None;
        cx.notify();
    }

    fn dismiss_overlays(&mut self) {
        self.active_menu = None;
        self.active_submenu = None;
        self.active_context_menu = None;
        self.slash_menu = None;
        self.wiki_menu = None;
        self.table_grid_hover = None;
        self.table_toolbar_more = false;
        self.code_lang_picker = None;
    }

    /// 跳转到指定块并将目标对齐到视口顶部。
    pub fn jump_to_block(&mut self, block_index: usize, cx: &mut Context<Self>) {
        if block_index < self.doc.block_count() {
            let start = self.doc.block(block_index).start;
            self.jump_to_offset(start, cx);
        }
    }

    /// 跳转到文档字节偏移（大纲条目等按偏移索引使用）并将目标对齐到视口顶部。
    pub fn jump_to_offset(&mut self, offset: usize, cx: &mut Context<Self>) {
        let clamped = offset.min(self.doc.len_bytes());
        self.commit_mark();
        self.sel = Selection::collapsed(clamped);
        self.sync_col();
        self.scroll_caret = true;
        self.scroll_caret_align_top = true;
        cx.notify();
    }

    fn new_workspace_file(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(dir) = self.workspace_dir.clone() {
            self.new_workspace_file_in(&dir, cx);
        } else {
            cx.emit(EditorEvent::NewRequested);
        }
    }

    fn new_workspace_file_in(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let mut idx = 0;
        let file_path = loop {
            let name = if idx == 0 {
                "未命名.md".to_string()
            } else {
                format!("未命名-{idx}.md")
            };
            let p = dir.join(&name);
            if !p.exists() {
                break p;
            }
            idx += 1;
        };
        if let Err(err) = std::fs::write(&file_path, "# 未命名\n\n") {
            self.set_note(Some(format!("新建文件失败：{err}")), cx);
            return;
        }
        self.expanded_folders.insert(dir.to_path_buf());
        self.refresh_workspace();
        self.new_tab_with(Some(&file_path), "# 未命名\n\n", cx);
    }

    fn new_workspace_folder_in(&mut self, dir: &Path, cx: &mut Context<Self>) {
        let mut idx = 0;
        let folder_path = loop {
            let name = if idx == 0 {
                "新建文件夹".to_string()
            } else {
                format!("新建文件夹-{idx}")
            };
            let p = dir.join(&name);
            if !p.exists() {
                break p;
            }
            idx += 1;
        };
        if let Err(err) = std::fs::create_dir_all(&folder_path) {
            self.set_note(Some(format!("新建文件夹失败：{err}")), cx);
            return;
        }
        // 放入占位笔记，使空目录也在侧栏文件树立即可见并可直接编辑
        let note_path = folder_path.join("未命名.md");
        let _ = std::fs::write(&note_path, "# 未命名\n\n");
        self.expanded_folders.insert(dir.to_path_buf());
        self.expanded_folders.insert(folder_path);
        self.refresh_workspace();
        self.new_tab_with(Some(&note_path), "# 未命名\n\n", cx);
    }

    fn begin_rename(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let initial = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        self.renaming_path = Some(path);
        self.rename_input.update(cx, |input, cx| {
            input.set_content(initial, cx);
            input.focus(window);
        });
        cx.notify();
    }

    fn cancel_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.renaming_path = None;
        window.focus(&self.focus.clone());
        cx.notify();
    }

    fn confirm_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(old_path) = self.renaming_path.take() else {
            return;
        };
        let new_name = self.rename_input.read(cx).content().trim().to_string();
        if new_name.is_empty() || new_name.contains(['/', '\\']) {
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        let Some(parent) = old_path.parent() else {
            return;
        };
        let mut target = parent.join(&new_name);
        if target.extension().is_none() {
            target.set_extension("md");
        }
        if target == old_path {
            window.focus(&self.focus.clone());
            cx.notify();
            return;
        }
        if target.exists() {
            self.set_note(Some("目标文件名已存在".into()), cx);
            window.focus(&self.focus.clone());
            return;
        }
        if let Err(err) = std::fs::rename(&old_path, &target) {
            self.set_note(Some(format!("重命名失败：{err}")), cx);
            window.focus(&self.focus.clone());
            return;
        }
        if self.path.as_deref() == Some(old_path.as_path()) {
            self.path = Some(target.clone());
        }
        for tab in &mut self.tabs {
            if tab.path.as_deref() == Some(old_path.as_path()) {
                tab.path = Some(target.clone());
            }
        }
        self.refresh_workspace();
        window.focus(&self.focus.clone());
        cx.notify();
    }

    fn duplicate_workspace_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(parent) = path.parent() else {
            return;
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "笔记".to_string());
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_else(|| "md".to_string());
        let mut idx = 1usize;
        let dest = loop {
            let candidate = if idx == 1 {
                parent.join(format!("{stem}-副本.{ext}"))
            } else {
                parent.join(format!("{stem}-副本-{idx}.{ext}"))
            };
            if !candidate.exists() {
                break candidate;
            }
            idx += 1;
        };
        match std::fs::copy(path, &dest) {
            Ok(_) => {
                self.refresh_workspace();
                if let Ok(content) = std::fs::read_to_string(&dest) {
                    self.new_tab_with(Some(&dest), &content, cx);
                }
            }
            Err(err) => self.set_note(Some(format!("创建副本失败：{err}")), cx),
        }
    }

    fn delete_workspace_file(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Err(err) = std::fs::remove_file(path) {
            self.set_note(Some(format!("删除文件失败：{err}")), cx);
            return;
        }
        if let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path))
        {
            // 文件已物理删除：直接清掉脏标记避免抢救写回已删文件
            if tab_idx == self.active_tab {
                self.dirty = false;
            } else {
                self.tabs[tab_idx].dirty = false;
            }
            self.close_tab(tab_idx, cx);
        } else if self.path.as_deref() == Some(path) {
            self.dirty = false;
            self.set_document(None, "", cx);
        }
        self.refresh_workspace();
        cx.notify();
    }

    fn refresh_workspace(&mut self) {
        if let Some(dir) = self.workspace_dir.clone() {
            let mut files = Vec::new();
            scan_markdown_files(&dir, &mut files);
            files.sort();
            self.workspace_files = files;
        }
    }

    fn refresh_workspace_button(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.refresh_workspace();
        cx.notify();
    }

    /// pub 接口：app 层启动时注入设置。
    /// 打开工作区：注入目录与文件列表。
    pub fn set_workspace(&mut self, dir: PathBuf, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.expanded_folders.insert(dir.clone());
        self.workspace_dir = Some(dir);
        self.workspace_files = files;
        self.workspace.show_tree = true;
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Files;
        cx.notify();
    }

    pub fn workspace_dir(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    /// 当前文档的标签快照（含独立撤销栈与滚动位置）。
    fn current_snapshot(&self) -> TabSnapshot {
        TabSnapshot {
            path: self.path.clone(),
            content: self.doc.to_markdown(),
            cursor: self.sel.head.min(self.doc.len_bytes()),
            dirty: self.dirty,
            history: self.history.clone(),
            scroll_y: f32::from(self.scroll_handle.offset().y),
            disk_mtime: self.disk_mtime,
        }
    }

    /// 新建或切换标签：若路径已在标签中则直接切换聚焦；若当前为空白未修改文档则就地替换；否则新建标签。
    pub fn new_tab_with(&mut self, path: Option<&Path>, content: &str, cx: &mut Context<Self>) {
        // 1. 如果该路径已在某个已有标签中打开，直接切换过去，避免重复创建相同标签
        if let Some(target_path) = path
            && let Some(slot) = self
                .tabs
                .iter()
                .position(|t| t.path.as_deref() == Some(target_path))
        {
            self.switch_tab(slot, cx);
            return;
        }

        // 2. 如果当前仅有一个未命名且无任何修改的初始空白标签，直接就地载入该文档
        let is_empty_initial =
            self.tabs.len() <= 1 && self.path.is_none() && !self.dirty && self.doc.is_empty();
        if is_empty_initial {
            self.set_document(path, content, cx);
            let snap = TabSnapshot {
                path: path.map(PathBuf::from),
                content: content.to_string(),
                cursor: 0,
                dirty: false,
                history: History::new(),
                scroll_y: 0.0,
                disk_mtime: self.disk_mtime,
            };
            if self.tabs.is_empty() {
                self.tabs.push(snap);
            } else {
                self.tabs[0] = snap;
            }
            self.active_tab = 0;
            self.scroll_handle.set_offset(point(px(0.), px(0.)));
            cx.notify();
            return;
        }

        // 正常新建标签：快照当前标签并切换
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
            history: History::new(),
            scroll_y: 0.0,
            disk_mtime: self.disk_mtime,
        });
        self.active_tab = self.tabs.len() - 1;
        self.scroll_handle.set_offset(point(px(0.), px(0.)));
        cx.notify();
    }

    /// 切换标签：快照当前 → 恢复目标（保留脏标记、撤销栈与滚动位置）。
    pub fn switch_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() || index == self.active_tab {
            return;
        }
        // 快照当前（仅当 active_tab 有效时）
        if self.active_tab < self.tabs.len() {
            self.tabs[self.active_tab] = self.current_snapshot();
        }
        // 恢复目标
        let target = self.tabs[index].clone();
        self.set_document(target.path.as_deref(), &target.content, cx);
        self.disk_mtime = target
            .disk_mtime
            .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
        self.history = target.history;
        self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
        self.dirty = target.dirty;
        self.active_tab = index;
        self.sync_col();
        self.scroll_caret = false;
        self.scroll_handle
            .set_offset(point(px(0.), px(target.scroll_y)));
        cx.notify();
    }

    /// 请求关闭标签：若有未保存修改则弹出确认对话框，否则直接关闭。
    pub fn close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() {
            return;
        }
        let dirty = if index == self.active_tab {
            self.dirty
        } else {
            self.tabs[index].dirty
        };
        if dirty {
            self.pending_close = Some(PendingClose::Tab(index));
            cx.notify();
            return;
        }
        self.force_close_tab(index, cx);
    }

    /// 无确认直接移除标签（非脏标签关闭、确认保存/放弃或物理删除文件时调用）。
    pub fn force_close_tab(&mut self, index: usize, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        if index >= self.tabs.len() {
            return;
        }
        let is_active = index == self.active_tab;
        self.tabs.remove(index);

        if self.tabs.is_empty() {
            self.set_document(None, "", cx);
            self.active_tab = 0;
            self.dirty = false;
            self.scroll_handle.set_offset(point(px(0.), px(0.)));
        } else if is_active {
            // 被关闭的是当前正在编辑的标签，直接恢复相邻标签，避免对已关闭标签的反向快照
            let next = if index >= self.tabs.len() {
                self.tabs.len() - 1
            } else {
                index
            };
            let target = self.tabs[next].clone();
            self.set_document(target.path.as_deref(), &target.content, cx);
            self.disk_mtime = target
                .disk_mtime
                .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
            self.history = target.history;
            self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
            self.dirty = target.dirty;
            self.active_tab = next;
            self.sync_col();
            self.scroll_caret = false;
            self.scroll_handle
                .set_offset(point(px(0.), px(target.scroll_y)));
        } else {
            // 被关闭的是后台非活动标签
            if index < self.active_tab {
                self.active_tab = self.active_tab.saturating_sub(1);
            }
        }
        cx.notify();
    }

    /// 批量关闭除指定标签之外的其余未修改标签。
    pub fn close_other_tabs(&mut self, keep_idx: usize, cx: &mut Context<Self>) {
        let mut skipped_dirty = 0usize;
        for i in (0..self.tabs.len()).rev() {
            if i == keep_idx {
                continue;
            }
            let dirty = if i == self.active_tab {
                self.dirty
            } else {
                self.tabs[i].dirty
            };
            if dirty {
                skipped_dirty += 1;
            } else {
                self.force_close_tab(i, cx);
            }
        }
        if skipped_dirty > 0 {
            self.set_note(Some(format!("已保留 {skipped_dirty} 个未保存标签页")), cx);
        }
    }

    /// 批量关闭指定标签右侧的所有未修改标签。
    pub fn close_tabs_to_right(&mut self, idx: usize, cx: &mut Context<Self>) {
        let mut skipped_dirty = 0usize;
        for i in ((idx + 1)..self.tabs.len()).rev() {
            let dirty = if i == self.active_tab {
                self.dirty
            } else {
                self.tabs[i].dirty
            };
            if dirty {
                skipped_dirty += 1;
            } else {
                self.force_close_tab(i, cx);
            }
        }
        if skipped_dirty > 0 {
            self.set_note(
                Some(format!("右侧有 {skipped_dirty} 个未保存标签页未关闭")),
                cx,
            );
        }
    }

    /// 窗口关闭拦截入口：若无未保存内容返回 `true` 放行，否则弹窗确认并返回 `false`。
    pub fn request_window_close(&mut self, cx: &mut Context<Self>) -> bool {
        if self.allow_window_close {
            return true;
        }
        let any_dirty = self.dirty
            || self
                .tabs
                .iter()
                .enumerate()
                .any(|(i, tab)| i != self.active_tab && tab.dirty);
        if !any_dirty {
            return true;
        }
        self.pending_close = Some(PendingClose::Window);
        cx.notify();
        false
    }

    fn confirm_pending_close_save(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        match pending {
            PendingClose::Tab(idx) => {
                if idx >= self.tabs.len() {
                    return;
                }
                let is_active = idx == self.active_tab;
                let (path, content) = if is_active {
                    (self.path.clone(), self.doc.to_markdown())
                } else {
                    (self.tabs[idx].path.clone(), self.tabs[idx].content.clone())
                };
                if let Some(path) = path {
                    cx.emit(EditorEvent::SaveSnapshot {
                        path: Some(path),
                        content,
                    });
                    self.force_close_tab(idx, cx);
                } else {
                    if !is_active {
                        self.switch_tab(idx, cx);
                    }
                    cx.emit(EditorEvent::SaveAsRequested);
                }
            }
            PendingClose::Window => {
                let mut to_save: Vec<(PathBuf, String)> = Vec::new();
                let mut first_untitled: Option<usize> = None;
                for (i, tab) in self.tabs.iter().enumerate() {
                    let (dirty, path, content) = if i == self.active_tab {
                        (self.dirty, self.path.clone(), self.doc.to_markdown())
                    } else {
                        (tab.dirty, tab.path.clone(), tab.content.clone())
                    };
                    if dirty {
                        if let Some(p) = path {
                            to_save.push((p, content));
                        } else if first_untitled.is_none() {
                            first_untitled = Some(i);
                        }
                    }
                }
                if self.tabs.is_empty() && self.dirty {
                    if let Some(p) = self.path.clone() {
                        to_save.push((p, self.doc.to_markdown()));
                    } else {
                        first_untitled = Some(0);
                    }
                }
                if let Some(idx) = first_untitled {
                    if !self.tabs.is_empty() && idx != self.active_tab {
                        self.switch_tab(idx, cx);
                    }
                    cx.emit(EditorEvent::SaveAsRequested);
                    return;
                }
                self.allow_window_close = true;
                self.dirty = false;
                for tab in &mut self.tabs {
                    tab.dirty = false;
                }
                cx.emit(EditorEvent::SaveAndCloseWindow(to_save));
            }
        }
        cx.notify();
    }

    fn confirm_pending_close_discard(&mut self, cx: &mut Context<Self>) {
        let Some(pending) = self.pending_close.take() else {
            return;
        };
        match pending {
            PendingClose::Tab(idx) => {
                self.force_close_tab(idx, cx);
            }
            PendingClose::Window => {
                self.allow_window_close = true;
                self.dirty = false;
                for tab in &mut self.tabs {
                    tab.dirty = false;
                }
                cx.emit(EditorEvent::CloseWindow);
            }
        }
        cx.notify();
    }

    fn cancel_pending_close(&mut self, cx: &mut Context<Self>) {
        self.pending_close = None;
        cx.notify();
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

    pub fn recents(&self) -> &[PathBuf] {
        &self.recents
    }

    pub fn workspace_dir_path(&self) -> Option<&Path> {
        self.workspace_dir.as_deref()
    }

    /// 导出当前编辑器完整会话快照（多标签 + 工作区 + 侧栏与预览开关状态）。
    pub fn export_session(&self) -> UiSessionSnapshot {
        let mut tabs: Vec<UiSessionTab> = Vec::with_capacity(self.tabs.len().max(1));
        if self.tabs.is_empty() {
            let cur = self.current_snapshot();
            tabs.push(UiSessionTab {
                path: cur.path,
                content: cur.content,
                cursor: cur.cursor,
                scroll_y: cur.scroll_y,
                dirty: cur.dirty,
            });
        } else {
            for (i, tab) in self.tabs.iter().enumerate() {
                if i == self.active_tab {
                    let cur = self.current_snapshot();
                    tabs.push(UiSessionTab {
                        path: cur.path,
                        content: cur.content,
                        cursor: cur.cursor,
                        scroll_y: cur.scroll_y,
                        dirty: cur.dirty,
                    });
                } else {
                    tabs.push(UiSessionTab {
                        path: tab.path.clone(),
                        content: tab.content.clone(),
                        cursor: tab.cursor,
                        scroll_y: tab.scroll_y,
                        dirty: tab.dirty,
                    });
                }
            }
        }
        UiSessionSnapshot {
            tabs,
            active_tab: self.active_tab,
            workspace_dir: self.workspace_dir.clone(),
            sidebar_open: self.sidebar_open,
            sidebar_tab: self.sidebar_tab,
            preview_mode: self.preview_mode,
            expanded_folders: self.expanded_folders.iter().cloned().collect(),
        }
    }

    /// 从持久化会话快照恢复多标签、工作区文件夹与面板状态。
    pub fn restore_session(
        &mut self,
        session: UiSessionSnapshot,
        workspace_files: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_open = session.sidebar_open;
        self.sidebar_tab = session.sidebar_tab;
        self.preview_mode = session.preview_mode;
        self.expanded_folders.clear();
        for dir in session.expanded_folders {
            if dir.is_dir() {
                self.expanded_folders.insert(dir);
            }
        }
        if let Some(ws_dir) = session.workspace_dir
            && ws_dir.is_dir()
        {
            self.expanded_folders.insert(ws_dir.clone());
            self.workspace_dir = Some(ws_dir);
            self.workspace_files = workspace_files;
            self.workspace.show_tree = true;
        }
        if !session.tabs.is_empty() {
            self.tabs = session
                .tabs
                .into_iter()
                .map(|t| {
                    let mtime = Self::read_disk_mtime(t.path.as_deref());
                    TabSnapshot {
                        path: t.path,
                        content: t.content,
                        cursor: t.cursor,
                        dirty: t.dirty,
                        history: History::new(),
                        scroll_y: t.scroll_y,
                        disk_mtime: mtime,
                    }
                })
                .collect();
            let slot = session.active_tab.min(self.tabs.len() - 1);
            let target = self.tabs[slot].clone();
            self.set_document(target.path.as_deref(), &target.content, cx);
            self.disk_mtime = target
                .disk_mtime
                .or_else(|| Self::read_disk_mtime(target.path.as_deref()));
            self.sel = Selection::collapsed(target.cursor.min(self.doc.len_bytes()));
            self.dirty = target.dirty;
            self.active_tab = slot;
            self.tabs[slot].dirty = target.dirty;
            self.tabs[slot].cursor = self.sel.head;
            self.tabs[slot].scroll_y = target.scroll_y;
            self.sync_col();
            self.scroll_caret = false;
            self.scroll_handle
                .set_offset(point(px(0.), px(target.scroll_y)));
        }
        cx.notify();
    }

    fn sync_input_themes(&self, cx: &mut Context<Self>) {
        let mode = self.settings.theme_mode;
        self.query_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.replace_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.workspace_filter_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.workspace_search_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.rename_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.quick_open_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.command_palette_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
        self.ai_prompt_input
            .update(cx, |i, cx| i.set_theme_mode(mode, cx));
    }

    /// 应用设置（设置窗口调用；即时生效并通知持久化）。
    pub fn apply_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        self.settings_gen += 1;
        self.sync_input_themes(cx);
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    pub fn set_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        self.settings = settings;
        self.settings_gen += 1;
        self.sync_input_themes(cx);
        cx.notify();
    }

    pub fn settings(&self) -> &UiSettings {
        &self.settings
    }

    fn toggle_preview_action(&mut self, _: &TogglePreview, _: &mut Window, cx: &mut Context<Self>) {
        self.preview_mode = !self.preview_mode;
        cx.notify();
    }

    fn toggle_source_mode_action(
        &mut self,
        _: &ToggleSourceMode,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.source_mode = !self.source_mode;
        let msg = if self.source_mode {
            "已切换纯源码视图"
        } else {
            "已切换所见即所得视图"
        };
        self.set_note(Some(msg.into()), cx);
    }

    /// 帧耗时 overlay 开关（F12；Phase 1 度量先行）。
    fn toggle_perf(&mut self, _: &TogglePerf, _: &mut Window, cx: &mut Context<Self>) {
        let mut p = self.perf.get();
        p.show = !p.show;
        self.perf.set(p);
        cx.notify();
    }

    fn toggle_sidebar_action(&mut self, _: &ToggleSidebar, _: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        cx.notify();
    }

    fn next_tab_action(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1 {
            let next = (self.active_tab + 1) % self.tabs.len();
            self.switch_tab(next, cx);
        }
    }

    fn prev_tab_action(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        if self.tabs.len() > 1 {
            let prev = if self.active_tab == 0 {
                self.tabs.len() - 1
            } else {
                self.active_tab - 1
            };
            self.switch_tab(prev, cx);
        }
    }

    fn quick_open_action(&mut self, _: &QuickOpen, window: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        self.quick_open = !self.quick_open;
        self.quick_open_selected = 0;
        if self.quick_open {
            self.quick_open_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.quick_open_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn quick_open_candidates(&self, cx: &App) -> Vec<PathBuf> {
        let query = self
            .quick_open_input
            .read(cx)
            .content()
            .trim()
            .to_lowercase();
        let mut candidates: Vec<PathBuf> = Vec::new();
        for p in self.workspace_files.iter().chain(self.recents.iter()) {
            if !candidates.contains(p)
                && (query.is_empty() || p.to_string_lossy().to_lowercase().contains(&query))
            {
                candidates.push(p.clone());
            }
        }
        candidates.truncate(12);
        candidates
    }

    fn confirm_quick_open(&mut self, cx: &mut Context<Self>) {
        let candidates = self.quick_open_candidates(cx);
        if let Some(path) = candidates
            .get(self.quick_open_selected)
            .or_else(|| candidates.first())
        {
            let target = path.clone();
            self.quick_open = false;
            cx.emit(EditorEvent::OpenPath(target));
        } else {
            self.quick_open = false;
        }
        cx.notify();
    }

    fn command_palette_action(
        &mut self,
        _: &CommandPalette,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.quick_open = false;
        self.command_palette = !self.command_palette;
        self.command_palette_selected = 0;
        if self.command_palette {
            self.command_palette_input
                .update(cx, |i, cx| i.set_content("", cx));
            self.command_palette_input.read(cx).focus(window);
        } else {
            window.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn command_palette_candidates(&self, cx: &App) -> Vec<&'static PaletteCommand> {
        let query = self.command_palette_input.read(cx).content();
        filter_palette_commands(&query)
    }

    fn confirm_command_palette_no_window(&mut self, cx: &mut Context<Self>) {
        self.confirm_command_palette(None, cx);
    }

    fn confirm_command_palette(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let candidates = self.command_palette_candidates(cx);
        let chosen = candidates
            .get(self.command_palette_selected)
            .or_else(|| candidates.first())
            .map(|c| c.id);
        self.command_palette = false;
        if let Some(id) = chosen {
            self.execute_palette_command(id, window, cx);
        } else if let Some(w) = window {
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn execute_palette_command(
        &mut self,
        id: &str,
        mut window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        match id {
            "quick_open" => {
                if let Some(w) = window.as_deref_mut() {
                    self.quick_open_action(&QuickOpen, w, cx);
                } else {
                    self.quick_open = true;
                    self.quick_open_selected = 0;
                }
            }
            "search" => {
                if let Some(w) = window.as_deref_mut() {
                    self.search_open_action(&SearchOpen, w, cx);
                } else {
                    self.search_open = true;
                }
            }
            "workspace_search" => {
                if let Some(w) = window.as_deref_mut() {
                    self.workspace_search_open_action(&WorkspaceSearchOpen, w, cx);
                } else {
                    self.sidebar_open = true;
                    self.sidebar_tab = SidebarTab::Search;
                    self.trigger_workspace_search(cx);
                }
            }
            "toggle_preview" => {
                self.preview_mode = !self.preview_mode;
                self.sync_preview_heights(self.settings.base_font_size, self.editor_width);
            }
            "toggle_source" => {
                self.source_mode = !self.source_mode;
            }
            "toggle_code_wrap" => {
                self.toggle_code_wrap(cx);
            }
            "toggle_sidebar" => {
                self.sidebar_open = !self.sidebar_open;
            }
            "open_settings" => cx.emit(EditorEvent::SettingsWindow),
            "insert_math" => {
                let now = self.now();
                commands::insert_text(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    "$$\n\n$$",
                    now,
                );
                self.sel = Selection::collapsed(self.sel.head.saturating_sub(3));
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "insert_table" => {
                let now = self.now();
                let snippet = "| 列 1 | 列 2 | 列 3 |\n| --- | --- | --- |\n|  |  |  |";
                let start = self.sel.range().start;
                commands::insert_text(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    snippet,
                    now,
                );
                self.sel = Selection::collapsed(start + 2);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "table_insert_row_above"
            | "table_insert_row_below"
            | "table_insert_col_left"
            | "table_insert_col_right"
            | "table_move_row_up"
            | "table_move_row_down"
            | "table_move_col_left"
            | "table_move_col_right"
            | "table_duplicate_row"
            | "table_clear_cell"
            | "table_delete_row"
            | "table_delete_col"
            | "table_format"
            | "table_delete" => {
                let action: fn(
                    &mut Document,
                    &mut Selection,
                    &mut History,
                    std::time::Instant,
                ) -> bool = match id {
                    "table_insert_row_above" => commands::table_insert_row_above,
                    "table_insert_row_below" => commands::table_insert_row_below,
                    "table_insert_col_left" => commands::table_insert_col_left,
                    "table_insert_col_right" => commands::table_insert_col_right,
                    "table_move_row_up" => commands::table_move_row_up,
                    "table_move_row_down" => commands::table_move_row_down,
                    "table_move_col_left" => commands::table_move_col_left,
                    "table_move_col_right" => commands::table_move_col_right,
                    "table_duplicate_row" => commands::table_duplicate_row,
                    "table_clear_cell" => commands::table_clear_cell,
                    "table_delete_row" => commands::table_delete_current_row,
                    "table_delete_col" => commands::table_delete_current_col,
                    "table_format" => commands::table_format,
                    _ => commands::table_delete_table,
                };
                let now = self.now();
                if action(&mut self.doc, &mut self.sel, &mut self.history, now) {
                    self.mark_dirty(cx);
                    self.schedule_autosave(cx);
                    self.sync_col();
                }
            }
            "table_copy" => {
                let head = self.sel.head.min(self.doc.len_bytes());
                if let Some(range) = commands::table_block_range(&self.doc, head) {
                    let md = self.doc.text_slice(range);
                    if !md.is_empty() {
                        cx.write_to_clipboard(ClipboardItem::new_string(md));
                        self.set_note(Some("已复制整张表格 Markdown".into()), cx);
                    }
                }
            }
            "insert_code" => {
                let now = self.now();
                commands::insert_code_block(&mut self.doc, &mut self.sel, &mut self.history, now);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "insert_link" => {
                let now = self.now();
                commands::insert_link(&mut self.doc, &mut self.sel, &mut self.history, now);
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.sync_col();
            }
            "ai_continue" => {
                if !self.ai_busy {
                    self.ai_busy = true;
                    let context = self
                        .doc
                        .text_slice(0..self.sel.head.min(self.doc.len_bytes()));
                    cx.emit(EditorEvent::AiContinue(context));
                }
            }
            "ai_polish" => {
                let range = self.sel.range();
                if !self.ai_busy && !range.is_empty() {
                    self.ai_busy = true;
                    let selected = self.doc.text_slice(range);
                    cx.emit(EditorEvent::AiPolish(selected));
                }
            }
            "ai_custom" => {
                if let Some(w) = window.as_deref_mut() {
                    self.ai_custom_open_action(&AiCustomOpen, w, cx);
                } else {
                    self.ai_prompt_open = true;
                }
            }
            "export_html" => cx.emit(EditorEvent::ExportHtml),
            "export_pdf" => cx.emit(EditorEvent::ExportPdf),
            "export_docx" => cx.emit(EditorEvent::ExportDocx),
            "export_options" => {
                self.export_dialog_open = true;
            }
            "save" => cx.emit(EditorEvent::SaveRequested),
            "new_doc" => cx.emit(EditorEvent::NewRequested),
            "open_folder" => cx.emit(EditorEvent::OpenFolder),
            _ => {}
        }
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            if !self.search_open && !self.quick_open {
                w.focus(&self.focus.clone());
            }
        }
    }

    fn can_trigger_slash_at(&self, offset: usize) -> bool {
        if !self.sel.is_empty() {
            return false;
        }
        let check_at = offset.min(self.doc.len_bytes());
        if matches!(
            self.doc.block_kind_at(check_at),
            Some(BlockKind::CodeBlock { .. } | BlockKind::MathBlock)
        ) {
            return false;
        }
        if offset == 0 {
            return true;
        }
        let prev = cursor::left(&self.doc, offset);
        self.doc
            .text_slice(prev..offset)
            .chars()
            .next()
            .is_some_and(|c| c == '\n' || c.is_whitespace())
    }

    fn slash_query(&self) -> Option<String> {
        let state = self.slash_menu?;
        let head = self.sel.head;
        if !self.sel.is_empty()
            || state.trigger_offset >= self.doc.len_bytes()
            || head <= state.trigger_offset
            || self.doc.line_of(head) != self.doc.line_of(state.trigger_offset)
        {
            return None;
        }
        if self
            .doc
            .text_slice(state.trigger_offset..state.trigger_offset + 1)
            != "/"
        {
            return None;
        }
        let q = self.doc.text_slice(state.trigger_offset + 1..head);
        if q.contains('\n') || q.len() > 32 || q.contains(' ') {
            return None;
        }
        Some(q)
    }

    fn sync_slash_menu(&mut self) {
        if self.slash_menu.is_some() && self.slash_query().is_none() {
            self.slash_menu = None;
        } else if let Some(mut state) = self.slash_menu {
            let count = self.slash_candidates().len();
            if count == 0 {
                state.selected = 0;
            } else {
                state.selected = state.selected.min(count - 1);
            }
            self.slash_menu = Some(state);
        }
    }

    fn slash_candidates(&self) -> Vec<&'static SlashItem> {
        let Some(query) = self.slash_query() else {
            return Vec::new();
        };
        filter_slash_items(&query)
    }

    fn confirm_slash_menu(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
        let candidates = self.slash_candidates();
        let Some(state) = self.slash_menu else {
            return false;
        };
        let Some(item) = candidates
            .get(state.selected)
            .or_else(|| candidates.first())
        else {
            self.slash_menu = None;
            return false;
        };
        self.apply_slash_item_inner(item.id, window, cx);
        true
    }

    fn apply_slash_item(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.apply_slash_item_inner(id, Some(window), cx);
    }

    fn apply_slash_item_inner(
        &mut self,
        id: &str,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(state) = self.slash_menu.take() else {
            return;
        };
        let replace_end = self
            .sel
            .head
            .max(state.trigger_offset + 1)
            .min(self.doc.len_bytes());
        let (snippet, rel_cursor) = slash_snippet(id);
        self.commit_mark();
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            state.trigger_offset..replace_end,
            snippet,
            now,
        );
        let new_head = (state.trigger_offset + rel_cursor).min(self.doc.len_bytes());
        self.sel = Selection::collapsed(new_head);
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn slash_anchor_point(&self) -> Point<Pixels> {
        let Some(state) = self.slash_menu else {
            return point(px(120.), px(120.));
        };
        let line = self
            .doc
            .line_of(state.trigger_offset.min(self.doc.len_bytes()));
        let ls = self.doc.line_start(line);
        let ht = self.hit_test.borrow();
        if let Some(entry) = line
            .checked_sub(ht.entries_base)
            .and_then(|idx| ht.entries.get(idx))
            && let Some(wrapped) = &entry.wrapped
            && let Some(pos) =
                wrapped.position_for_index(state.trigger_offset.saturating_sub(ls), px(entry.row_h))
        {
            let x = f32::from(entry.origin.x + pos.x).max(24.0);
            let y = f32::from(entry.origin.y + pos.y + px(entry.row_h))
                .clamp(48.0, (self.viewport_h.get() - 220.0).max(80.0));
            return point(px(x), px(y));
        }
        point(px(120.), px(120.))
    }

    fn workspace_search_open_action(
        &mut self,
        _: &WorkspaceSearchOpen,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.dismiss_overlays();
        self.sidebar_open = true;
        self.sidebar_tab = SidebarTab::Search;
        self.workspace_search_input.read(cx).focus(window);
        self.trigger_workspace_search(cx);
        cx.notify();
    }

    fn trigger_workspace_search(&mut self, cx: &mut Context<Self>) {
        let query = self.workspace_search_input.read(cx).content();
        let trimmed = query.trim().to_string();
        if trimmed.is_empty() {
            self.workspace_search_gen = self.workspace_search_gen.wrapping_add(1);
            self.workspace_search_hits.clear();
            return;
        }
        self.workspace_search_gen = self.workspace_search_gen.wrapping_add(1);
        let gen_id = self.workspace_search_gen;
        let files = self.workspace_files.clone();
        let case_sensitive = self.workspace_search_case;
        let current_override = self.path.clone().map(|p| (p, self.doc.to_markdown()));
        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let hits = bg
                .spawn(async move {
                    let mut out = Vec::new();
                    for path in files {
                        if out.len() >= 200 {
                            break;
                        }
                        let text = if let Some((ref cur_p, ref cur_txt)) = current_override
                            && cur_p == &path
                        {
                            cur_txt.clone()
                        } else {
                            match std::fs::read_to_string(&path) {
                                Ok(s) => s,
                                Err(_) => continue,
                            }
                        };
                        search_text_lines_into(
                            &path,
                            &text,
                            &trimmed,
                            case_sensitive,
                            200 - out.len(),
                            &mut out,
                        );
                    }
                    out
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.workspace_search_gen == gen_id {
                    this.workspace_search_hits = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn refresh_backlinks(&mut self, cx: &mut Context<Self>) {
        let Some(cur_path) = self.path.clone() else {
            self.backlinks.clear();
            return;
        };
        let Some(target_stem) = cur_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
        else {
            self.backlinks.clear();
            return;
        };
        self.backlinks_gen = self.backlinks_gen.wrapping_add(1);
        let gen_id = self.backlinks_gen;
        let files = self.workspace_files.clone();
        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let hits = bg
                .spawn(async move {
                    let mut out = Vec::new();
                    for path in files {
                        if path == cur_path {
                            continue;
                        }
                        let Ok(text) = std::fs::read_to_string(&path) else {
                            continue;
                        };
                        collect_backlinks_in_text(&path, &text, &target_stem, &mut out);
                    }
                    out
                })
                .await;
            let _ = view.update(cx, |this, cx| {
                if this.backlinks_gen == gen_id {
                    this.backlinks = hits;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn open_file_at_offset(&mut self, path: PathBuf, offset: usize, cx: &mut Context<Self>) {
        if self.path.as_deref() == Some(path.as_path()) {
            self.jump_to_offset(offset, cx);
            return;
        }
        if let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.path.as_deref() == Some(path.as_path()))
        {
            self.switch_tab(tab_idx, cx);
            self.jump_to_offset(offset, cx);
            return;
        }
        self.pending_jump_offset = Some((path.clone(), offset));
        cx.emit(EditorEvent::OpenPath(path));
    }

    /// 大纲 ScrollSpy 锚点：若当前光标处于可视范围内，优先跟随光标章节；
    /// 否则自动跟随当前视口顶部所在章节。
    fn outline_scroll_anchor_offset(&self) -> usize {
        let len = self.doc.len_bytes();
        let head = self.sel.head.min(len);
        let line_count = self.doc.line_count();
        if line_count == 0 || self.line_prefix.len() <= line_count {
            return head;
        }
        let scroll_top = (-f32::from(self.scroll_handle.offset().y)).max(0.0);
        let viewport_h = self.viewport_h.get().max(120.0);
        let first_vis = first_visible_line(&self.line_prefix, scroll_top).min(line_count - 1);
        let end_vis = end_visible_line(&self.line_prefix, scroll_top + viewport_h);
        let cur_line = self.doc.line_of(head);
        if cur_line >= first_vis && cur_line < end_vis {
            head
        } else {
            self.doc.line_start(first_vis)
        }
    }

    fn can_trigger_wiki_at(&self, offset: usize) -> bool {
        if !self.sel.is_empty() || offset == 0 {
            return false;
        }
        let check_at = offset.min(self.doc.len_bytes());
        if matches!(
            self.doc.block_kind_at(check_at),
            Some(BlockKind::CodeBlock { .. } | BlockKind::MathBlock)
        ) {
            return false;
        }
        let prev = cursor::left(&self.doc, offset);
        self.doc.text_slice(prev..offset) == "["
    }

    fn wiki_query(&self) -> Option<String> {
        let state = self.wiki_menu?;
        let head = self.sel.head;
        if !self.sel.is_empty()
            || state.trigger_offset + 2 > self.doc.len_bytes()
            || head < state.trigger_offset + 2
            || self.doc.line_of(head) != self.doc.line_of(state.trigger_offset)
        {
            return None;
        }
        if self
            .doc
            .text_slice(state.trigger_offset..state.trigger_offset + 2)
            != "[["
        {
            return None;
        }
        let q = self.doc.text_slice(state.trigger_offset + 2..head);
        if q.contains('\n') || q.contains(']') || q.len() > 64 {
            return None;
        }
        Some(q)
    }

    fn wiki_candidates(&self) -> Vec<String> {
        let Some(query) = self.wiki_query() else {
            return Vec::new();
        };
        let q = query.trim().to_lowercase();
        let mut out = Vec::new();
        for p in &self.workspace_files {
            if self.path.as_ref() == Some(p) {
                continue;
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str())
                && (q.is_empty() || stem.to_lowercase().contains(&q))
                && !out.iter().any(|existing: &String| existing == stem)
            {
                out.push(stem.to_string());
                if out.len() >= 12 {
                    break;
                }
            }
        }
        out
    }

    fn sync_wiki_menu(&mut self) {
        if self.wiki_menu.is_some() && self.wiki_query().is_none() {
            self.wiki_menu = None;
        } else if let Some(mut state) = self.wiki_menu {
            let count = self.wiki_candidates().len();
            state.selected = if count == 0 {
                0
            } else {
                state.selected.min(count - 1)
            };
            self.wiki_menu = Some(state);
        }
    }

    fn confirm_wiki_menu(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) -> bool {
        let candidates = self.wiki_candidates();
        let Some(state) = self.wiki_menu else {
            return false;
        };
        let Some(chosen) = candidates
            .get(state.selected)
            .or_else(|| candidates.first())
            .cloned()
        else {
            self.wiki_menu = None;
            return false;
        };
        self.apply_wiki_item(&chosen, window, cx);
        true
    }

    fn apply_wiki_item(&mut self, stem: &str, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let Some(state) = self.wiki_menu.take() else {
            return;
        };
        let mut replace_end = self
            .sel
            .head
            .max(state.trigger_offset + 2)
            .min(self.doc.len_bytes());
        // 若智能配对已自动补全了尾部 `]]`，一并覆盖以避免生成 `[[note]]]]`
        if replace_end + 2 <= self.doc.len_bytes()
            && self.doc.text_slice(replace_end..replace_end + 2) == "]]"
        {
            replace_end += 2;
        }
        let replacement = format!("[[{stem}]]");
        self.commit_mark();
        let now = self.now();
        commands::replace_range(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            state.trigger_offset..replace_end,
            &replacement,
            now,
        );
        self.sel = Selection::collapsed(
            (state.trigger_offset + replacement.len()).min(self.doc.len_bytes()),
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        if let Some(w) = window {
            w.invalidate_character_coordinates();
            w.focus(&self.focus.clone());
        }
        cx.notify();
    }

    fn wiki_anchor_point(&self) -> Point<Pixels> {
        let Some(state) = self.wiki_menu else {
            return point(px(120.), px(120.));
        };
        let line = self
            .doc
            .line_of(state.trigger_offset.min(self.doc.len_bytes()));
        let ls = self.doc.line_start(line);
        let ht = self.hit_test.borrow();
        if let Some(entry) = line
            .checked_sub(ht.entries_base)
            .and_then(|idx| ht.entries.get(idx))
            && let Some(wrapped) = &entry.wrapped
            && let Some(pos) =
                wrapped.position_for_index(state.trigger_offset.saturating_sub(ls), px(entry.row_h))
        {
            let x = f32::from(entry.origin.x + pos.x).max(24.0);
            let y = f32::from(entry.origin.y + pos.y + px(entry.row_h))
                .clamp(48.0, (self.viewport_h.get() - 220.0).max(80.0));
            return point(px(x), px(y));
        }
        point(px(120.), px(120.))
    }

    fn apply_table_command(
        &mut self,
        action: fn(&mut Document, &mut Selection, &mut History, std::time::Instant) -> bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        if action(&mut self.doc, &mut self.sel, &mut self.history, now) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.focus(&self.focus.clone());
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn apply_table_alignment(
        &mut self,
        align: commands::TableAlignment,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let now = self.now();
        if commands::table_toggle_alignment(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            align,
            now,
        ) {
            self.mark_dirty(cx);
            self.schedule_autosave(cx);
            self.sync_col();
            window.focus(&self.focus.clone());
            window.invalidate_character_coordinates();
            cx.notify();
        }
    }

    fn copy_current_table(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let head = self.sel.head.min(self.doc.len_bytes());
        if let Some(range) = commands::table_block_range(&self.doc, head) {
            let md = self.doc.text_slice(range);
            if !md.is_empty() {
                cx.write_to_clipboard(ClipboardItem::new_string(md));
                self.set_note(Some("已复制整张表格 Markdown".into()), cx);
            }
        }
        window.focus(&self.focus.clone());
    }

    fn copy_code_block(&mut self, block_index: usize, cx: &mut Context<Self>) {
        if block_index >= self.doc.block_count() {
            return;
        }
        let raw = self.doc.block_text(block_index);
        let mut lines: Vec<&str> = raw.lines().collect();
        if lines
            .first()
            .is_some_and(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~"))
        {
            lines.remove(0);
        }
        if lines
            .last()
            .is_some_and(|l| l.trim_start().starts_with("```") || l.trim_start().starts_with("~~~"))
        {
            lines.pop();
        }
        let code = lines.join("\n");
        cx.write_to_clipboard(ClipboardItem::new_string(code));
        let start = std::time::Instant::now();
        self.copied_code_block = Some((block_index, start));
        self.copied_anim_gen = self.copied_anim_gen.wrapping_add(1);
        let anim_gen = self.copied_anim_gen;
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            // 弹出过渡帧（0..230ms）
            while start.elapsed().as_millis() < 230 {
                bg.timer(std::time::Duration::from_millis(16)).await;
                let keep_going = view
                    .update(cx, |this, cx| {
                        if this.copied_anim_gen != anim_gen {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            // 稳定保持期（不轮询）
            let hold = std::time::Duration::from_millis(1500).saturating_sub(start.elapsed());
            if !hold.is_zero() {
                bg.timer(hold).await;
            }
            // 淡出回落帧（1500..1820ms）
            while start.elapsed().as_millis() < 1820 {
                bg.timer(std::time::Duration::from_millis(16)).await;
                let keep_going = view
                    .update(cx, |this, cx| {
                        if this.copied_anim_gen != anim_gen {
                            return false;
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep_going {
                    return;
                }
            }
            let _ = view.update(cx, |this, cx| {
                if this.copied_anim_gen == anim_gen {
                    this.copied_code_block = None;
                    cx.notify();
                }
            });
        })
        .detach();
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

    fn indent_action(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        if self.confirm_wiki_menu(Some(window), cx) {
            return;
        }
        if self.confirm_slash_menu(Some(window), cx) {
            return;
        }
        if self.accept_ai_ghost(window, cx) {
            return;
        }
        let now = std::time::Instant::now();
        let spaces = self.settings.tab_spaces.max(1) as usize;
        nmd_engine::commands::indent_with(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            spaces,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn outdent_action(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let spaces = self.settings.tab_spaces.max(1) as usize;
        nmd_engine::commands::outdent_with(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            spaces,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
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
        let is_heading =
            (1..=6).contains(&hashes) && (text.len() == hashes || text.as_bytes()[hashes] == b' ');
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

    // ---- 查找替换 ----
    fn search_options(&self) -> nmd_engine::SearchOptions {
        nmd_engine::SearchOptions {
            case_sensitive: self.search_case_sensitive,
            whole_word: self.search_whole_word,
            use_regex: self.search_regex,
        }
    }

    fn recompute_matches(&mut self, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).content();
        let opts = self.search_options();
        self.matches = if self.search_open && !query.is_empty() {
            nmd_engine::find_all_with_search(&self.doc, &query, opts)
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
        self.scroll_caret = true;
        cx.notify();
    }

    fn toggle_search_case(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.search_case_sensitive = !self.search_case_sensitive;
        self.recompute_matches(cx);
        cx.notify();
    }

    fn toggle_search_whole_word(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.search_whole_word = !self.search_whole_word;
        self.recompute_matches(cx);
        cx.notify();
    }

    fn toggle_search_regex(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.search_regex = !self.search_regex;
        self.recompute_matches(cx);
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
        if self.pending_close.is_some() {
            self.cancel_pending_close(cx);
            return;
        }
        if self.discard_ai_ghost(cx) {
            return;
        }
        if self.renaming_path.is_some() {
            self.cancel_rename(window, cx);
            return;
        }
        if self.lightbox_image.take().is_some() {
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.code_lang_picker.take().is_some() {
            cx.notify();
            return;
        }
        if self.wiki_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.slash_menu.take().is_some() {
            cx.notify();
            return;
        }
        if self.command_palette {
            self.command_palette = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.export_dialog_open {
            self.export_dialog_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.ai_prompt_open {
            self.ai_prompt_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.quick_open {
            self.quick_open = false;
            let handle = self.focus_handle(cx);
            window.focus(&handle);
            cx.notify();
            return;
        }
        if self.active_menu.is_some()
            || self.active_submenu.is_some()
            || self.active_context_menu.is_some()
        {
            self.dismiss_overlays();
            cx.notify();
            return;
        }
        self.search_open = false;
        self.matches.clear();
        let handle = self.focus_handle(cx);
        window.focus(&handle);
        cx.notify();
    }

    fn search_next(&mut self, _: &SearchNext, window: &mut Window, cx: &mut Context<Self>) {
        if self.export_dialog_open {
            self.confirm_export_dialog(Some(window), cx);
            return;
        }
        if self.ai_prompt_open {
            let instr = self.ai_prompt_input.read(cx).content();
            self.submit_ai_custom_instruction(&instr, Some(window), cx);
            return;
        }
        if self.command_palette {
            self.confirm_command_palette(Some(window), cx);
            return;
        }
        if self.quick_open {
            self.confirm_quick_open(cx);
            return;
        }
        if self.renaming_path.is_some() {
            self.confirm_rename(window, cx);
            return;
        }
        if !self.search_open {
            self.search_open_action(&SearchOpen, window, cx);
            return;
        }
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        let opts = self.search_options();
        if let Some(range) =
            nmd_engine::find_next_with_search(&self.doc, self.sel.head, &query, opts)
        {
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
        let opts = self.search_options();
        if let Some(range) =
            nmd_engine::find_prev_with_search(&self.doc, self.sel.head, &query, opts)
        {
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
        let opts = self.search_options();
        let now = self.now();
        nmd_engine::replace_current_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.recompute_matches(cx);
        let query = self.query_input.read(cx).content();
        if let Some(range) =
            nmd_engine::find_next_with_search(&self.doc, self.sel.head, &query, opts)
        {
            self.select_match(range, cx);
        }
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn replace_all_action(&mut self, _: &ReplaceAll, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.query_input.read(cx).content();
        let replacement = self.replace_input.read(cx).content();
        let opts = self.search_options();
        let now = self.now();
        nmd_engine::replace_all_with_search(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &query,
            &replacement,
            opts,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.matches.clear();
        self.match_index = 0;
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn jump_from_preview(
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
        let Some(index) = pht.preview_entries.iter().position(|(origin, height)| {
            event.position.y >= origin.y && event.position.y <= origin.y + *height
        }) else {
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

    /// 大纲条目：标题层级、文本（剥离 ATX # 与 Setext 底线）、块起始偏移。
    fn outline_entries(&self) -> Vec<(u8, String, usize)> {
        let mut out = Vec::new();
        for (index, block) in self.doc.blocks().iter().enumerate() {
            if let BlockKind::Heading { level } = &block.kind {
                let text = self.doc.block_text(index);
                let first_line = text.lines().next().unwrap_or("");
                let stripped = first_line.trim_start_matches('#').trim().to_string();
                out.push((*level, stripped, block.start));
            }
        }
        out
    }

    fn open_recent(&mut self, path: std::path::PathBuf, cx: &mut Context<Self>) {
        self.dismiss_overlays();
        cx.emit(EditorEvent::OpenPath(path));
    }

    // ---- 剪贴板与文件拖放 ----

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

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        if let Some(text) = item.text() {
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

    fn paste_clipboard_image(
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
        self.commit_mark();
        let now = self.now();
        commands::paste(
            &mut self.doc,
            &mut self.sel,
            &mut self.history,
            &snippet,
            now,
        );
        self.mark_dirty(cx);
        self.schedule_autosave(cx);
        self.clamp_sel();
        self.sync_col();
        window.invalidate_character_coordinates();
        cx.notify();
    }

    fn handle_external_drop(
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
                self.commit_mark();
                let now = self.now();
                commands::paste(
                    &mut self.doc,
                    &mut self.sel,
                    &mut self.history,
                    &snippet,
                    now,
                );
                self.mark_dirty(cx);
                self.schedule_autosave(cx);
                self.clamp_sel();
                self.sync_col();
                window.invalidate_character_coordinates();
                cx.notify();
            }
        }
    }

    /// 直输字符（拉丁/数字/标点）；有键位绑定的按键不会走到这里。
    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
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
        } else if trigger_wiki {
            self.slash_menu = None;
            self.wiki_menu = Some(WikiMenuState {
                trigger_offset: wiki_at,
                selected: 0,
            });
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

    fn table_cell_hit_at(&self, position: Point<Pixels>) -> Option<(usize, usize, usize)> {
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

    fn table_cell_offset_at(&self, position: Point<Pixels>) -> Option<usize> {
        self.table_cell_hit_at(position).map(|(off, _, _)| off)
    }

    fn math_hit_at(&self, position: Point<Pixels>) -> Option<(usize, String)> {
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

    fn current_math_latex(&self) -> Option<String> {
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

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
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
            if let Some(url) =
                nmd_core::inline::link_url_at(&b_text, offset.saturating_sub(b.start))
            {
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
    fn toggle_task_box(&mut self, block_index: usize, cx: &mut Context<Self>) {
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

    fn build_link_preview(&self, link: &str) -> String {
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

    fn toggle_code_wrap(&mut self, cx: &mut Context<Self>) {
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

    fn set_code_block_lang(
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
            commands::replace_range(
                &mut self.doc,
                &mut self.sel,
                &mut self.history,
                ls..le,
                &new_line,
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

    fn open_image_lightbox_by_key(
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

    fn hit_test_link_at(&self, position: Point<Pixels>) -> Option<String> {
        let ht = self.hit_test.borrow();
        let entry_idx = ht.entries.iter().position(|entry| {
            position.y >= entry.origin.y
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
        nmd_core::inline::link_url_at(&b_text, offset.saturating_sub(b.start))
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_editor_right_click(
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

    fn hit_line(&self, position: Point<Pixels>) -> Option<usize> {
        let ht = self.hit_test.borrow();
        ht.entries
            .iter()
            .position(|entry| {
                position.y >= entry.origin.y - px(LINE_GAP / 2.)
                    && position.y <= entry.origin.y + entry.height + px(LINE_GAP / 2.)
            })
            .or(if ht.entries.is_empty() {
                None
            } else if position.y < ht.entries[0].origin.y {
                Some(0)
            } else {
                Some(ht.entries.len() - 1)
            })
            .map(|index| ht.entries_base + index)
    }

    /// 点击 → 全局偏移。源码态行按源文本直接换算；渲染态行经
    /// `RenderedRowInfo` 的源偏移映射精确换算（Phase 2-G3，替代旧的
    /// "源行首 + 前缀 + 渲染列" 近似方案，行内标记不再引入漂移）。
    fn offset_at_point_in_line(&self, position: Point<Pixels>, line: usize) -> usize {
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
            let align_top = std::mem::take(&mut self.scroll_caret_align_top);
            self.scroll_caret_into_view(align_top);
        }
        if self.preview_mode {
            let ed_y = f32::from(self.scroll_handle.offset().y);
            let pv_y = f32::from(self.preview_scroll_handle.offset().y);
            let editor_max = (self.total_height - self.viewport_h.get()).max(1.0);
            let preview_max = (self.preview_total - self.viewport_h.get()).max(1.0);
            if (ed_y - self.last_editor_scroll_y.get()).abs() > 1.5 {
                let target_pv = sync_scroll_offset(ed_y, editor_max, preview_max);
                self.preview_scroll_handle
                    .set_offset(point(px(0.), px(target_pv)));
                self.last_editor_scroll_y.set(ed_y);
                self.last_preview_scroll_y.set(target_pv);
            } else if (pv_y - self.last_preview_scroll_y.get()).abs() > 1.5 {
                let target_ed = sync_scroll_offset(pv_y, preview_max, editor_max);
                self.scroll_handle.set_offset(point(px(0.), px(target_ed)));
                self.last_editor_scroll_y.set(target_ed);
                self.last_preview_scroll_y.set(pv_y);
            }
        }
        if self.outline_epoch != self.doc.edit_epoch() {
            self.outline = self.outline_entries();
            self.outline_epoch = self.doc.edit_epoch();
        }
        let line = self.doc.line_of(self.sel.head.min(self.doc.len_bytes()));
        let selection_len = self.sel.range().count();
        let file_label = format!(
            "{}{}",
            self.path.as_ref().map_or("未命名".into(), |p| p
                .file_name()
                .map_or("未命名".into(), |n| n.to_string_lossy().into_owned())),
            if self.dirty { " ●" } else { "" },
        );
        let note = self.note.clone();
        let query_text = self.query_input.read(cx).content();
        let regex_invalid = self.search_regex && !nmd_engine::is_valid_regex(&query_text);
        let head = self.sel.head.min(self.doc.len_bytes());
        let in_table = matches!(self.doc.block_kind_at(head), Some(BlockKind::Table { .. }));
        let active_table_align = in_table
            .then(|| commands::table_current_alignment(&self.doc, head))
            .flatten();
        let active_table_summary = in_table
            .then(|| commands::table_cursor_summary(&self.doc, head))
            .flatten();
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
        let read_mins = char_count.div_ceil(400).max(1);
        let status = if self.sel.is_empty() {
            format!(
                "行 {}/{} · 列 {} · 块 {}/{} · {} 字 · 约 {} 分钟",
                line + 1,
                self.doc.line_count(),
                self.desired_col,
                block_label,
                self.doc.block_count(),
                char_count,
                read_mins,
            )
        } else {
            format!(
                "行 {}/{} · 已选 {selection_len} 字符 · 块 {}/{} · {} 字 · 约 {} 分钟",
                line + 1,
                self.doc.line_count(),
                block_label,
                self.doc.block_count(),
                char_count,
                read_mins,
            )
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(theme.bg))
            .text_color(rgb(theme.fg))
            .on_drop(cx.listener(Self::handle_external_drop))
            .on_action(cx.listener(Self::save))
            .on_action(cx.listener(Self::save_as))
            .on_action(cx.listener(Self::open))
            .on_action(cx.listener(Self::new_doc))
            .on_action(cx.listener(Self::export_html_action))
            .on_action(cx.listener(Self::export_pdf_action))
            .on_action(cx.listener(Self::export_docx_action))
            .on_action(cx.listener(Self::open_folder_action))
            .on_action(cx.listener(Self::close_tab_action))
            .on_action(cx.listener(Self::next_tab_action))
            .on_action(cx.listener(Self::prev_tab_action))
            .on_action(cx.listener(Self::quick_open_action))
            .on_action(cx.listener(Self::command_palette_action))
            .on_action(cx.listener(Self::ai_custom_open_action))
            .on_action(cx.listener(Self::workspace_search_open_action))
            .on_action(cx.listener(Self::toggle_preview_action))
            .on_action(cx.listener(Self::toggle_source_mode_action))
            .on_action(cx.listener(Self::toggle_sidebar_action))
            .on_action(cx.listener(Self::open_settings_action))
            .on_action(cx.listener(Self::search_open_action))
            .on_action(cx.listener(Self::search_next))
            .on_action(cx.listener(Self::search_prev))
            .on_action(cx.listener(Self::search_close_action))
            .on_action(cx.listener(Self::replace_current_action))
            .on_action(cx.listener(Self::replace_all_action))
            .on_action(cx.listener(Self::toggle_perf))
            // 搜索栏
            .children(self.search_open.then(|| {
                search_bar(
                    &theme,
                    &self.query_input,
                    &self.replace_input,
                    &match_label,
                    self.search_case_sensitive,
                    self.search_whole_word,
                    self.search_regex,
                    regex_invalid,
                    cx,
                )
            }))
            // 顶部导航栏（极简 Typora 风格带下拉菜单栏）
            .child(
                div()
                    .h(px(38.))
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .px_3()
                    .bg(rgb(theme.surface))
                    .border_b_1()
                    .border_color(rgb(theme.overlay))
                    // 左侧：侧栏切换 + 菜单栏（文件、编辑、格式、查看）
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_row()
                            .gap_1p5()
                            .items_center()
                            .child(
                                div()
                                    .px_2()
                                    .py_1()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .text_xs()
                                    .bg(if self.sidebar_open {
                                        rgb(theme.body_bg)
                                    } else {
                                        rgb(theme.surface)
                                    })
                                    .text_color(if self.sidebar_open {
                                        rgb(theme.fg)
                                    } else {
                                        rgb(theme.muted)
                                    })
                                    .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::toggle_sidebar_button),
                                    )
                                    .child("☰ 侧栏"),
                            )
                            .child(render_menu_button(
                                MenuCategory::File,
                                self.active_menu,
                                self.active_submenu,
                                &self.recents,
                                self.table_grid_hover,
                                &theme,
                                cx,
                            ))
                            .child(render_menu_button(
                                MenuCategory::Edit,
                                self.active_menu,
                                self.active_submenu,
                                &self.recents,
                                self.table_grid_hover,
                                &theme,
                                cx,
                            ))
                            .child(render_menu_button(
                                MenuCategory::Format,
                                self.active_menu,
                                self.active_submenu,
                                &self.recents,
                                self.table_grid_hover,
                                &theme,
                                cx,
                            ))
                            .child(render_menu_button(
                                MenuCategory::View,
                                self.active_menu,
                                self.active_submenu,
                                &self.recents,
                                self.table_grid_hover,
                                &theme,
                                cx,
                            )),
                    )
                    // 中间：当前文件名与状态提示
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .font_weight(gpui::FontWeight(600.))
                                    .text_sm()
                                    .text_color(rgb(theme.fg))
                                    .child(file_label),
                            )
                            .children(self.external_modified.then(|| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .bg(rgb(theme.body_bg))
                                    .border_1()
                                    .border_color(rgb(theme.blue))
                                    .text_color(rgb(theme.blue))
                                    .text_xs()
                                    .hover(|s| s.bg(rgb(theme.overlay)))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(EditorEvent::ReloadRequested);
                                        }),
                                    )
                                    .child("文件已被外部修改 · 点击重载")
                            }))
                            .children(note.map(|text| {
                                div()
                                    .px_2()
                                    .py_0p5()
                                    .rounded_sm()
                                    .bg(rgb(theme.body_bg))
                                    .text_color(rgb(theme.blue))
                                    .text_xs()
                                    .child(text)
                            })),
                    )
                    // 右侧：命令面板入口（F1）
                    .child(
                        div().flex_1().flex().justify_end().child(
                            div()
                                .px_2()
                                .py_1()
                                .rounded_sm()
                                .cursor_pointer()
                                .text_xs()
                                .text_color(rgb(theme.muted))
                                .hover(|s| s.text_color(rgb(theme.fg)).bg(rgb(theme.body_bg)))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, window, cx| {
                                        this.command_palette_action(&CommandPalette, window, cx);
                                    }),
                                )
                                .child("⌘ 命令 (F1)"),
                        ),
                    ),
            )
            // 菜单或右键菜单展开时的外部点击遮罩（优先级 10，菜单 20，右键菜单 30）
            .children(
                (self.active_menu.is_some() || self.active_context_menu.is_some()).then(|| {
                    let top_offset = if self.active_context_menu.is_some() {
                        px(0.)
                    } else {
                        px(38.)
                    };
                    deferred(
                        div()
                            .absolute()
                            .top(top_offset)
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _, cx| {
                                    this.dismiss_overlays();
                                    cx.notify();
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(|this, _, _, cx| {
                                    this.dismiss_overlays();
                                    cx.notify();
                                }),
                            ),
                    )
                    .with_priority(10)
                }),
            )
            .children(self.active_context_menu.clone().map(|(kind, pos)| {
                deferred(
                    anchored()
                        .anchor(Corner::TopLeft)
                        .position(pos)
                        .child(render_context_menu(&kind, &theme, cx)),
                )
                .with_priority(30)
            }))
            .children(self.quick_open.then(|| {
                let candidates = self.quick_open_candidates(cx);
                let selected_idx = if candidates.is_empty() {
                    0
                } else {
                    self.quick_open_selected.min(candidates.len() - 1)
                };
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_start()
                        .justify_center()
                        .pt(px(72.))
                        .bg(rgba(theme.modal_backdrop))
                        .occlude()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, _, window, cx| {
                                this.quick_open = false;
                                window.focus(&this.focus.clone());
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w(px(480.))
                                .p_3()
                                .rounded_lg()
                                .bg(rgb(theme.surface))
                                .border_1()
                                .border_color(rgb(theme.overlay))
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap_2()
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                                    let count = this.quick_open_candidates(cx).len();
                                    if count == 0 {
                                        return;
                                    }
                                    match event.keystroke.key.as_str() {
                                        "down" => {
                                            this.quick_open_selected =
                                                (this.quick_open_selected + 1) % count;
                                            cx.notify();
                                        }
                                        "up" => {
                                            this.quick_open_selected =
                                                if this.quick_open_selected == 0 {
                                                    count - 1
                                                } else {
                                                    this.quick_open_selected - 1
                                                };
                                            cx.notify();
                                        }
                                        _ => {}
                                    }
                                }))
                                .child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(theme.muted))
                                        .child("快速切换文件（↑/↓ 选择 · Enter 打开 · Esc 取消）"),
                                )
                                .child(self.quick_open_input.clone())
                                .child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .max_h(px(300.))
                                        .child(
                                            div()
                                                .id("quick-open-list-scroll")
                                                .w_full()
                                                .max_h(px(300.))
                                                .overflow_y_scroll()
                                                .track_scroll(&self.popup_scroll_handle)
                                                .on_scroll_wheel(cx.listener(|_, _, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.notify();
                                                }))
                                                .flex()
                                                .flex_col()
                                                .gap_1()
                                                .children(if candidates.is_empty() {
                                                    vec![
                                                        div()
                                                            .px_2()
                                                            .py_2()
                                                            .text_sm()
                                                            .text_color(rgb(theme.muted))
                                                            .child("没有匹配的工作区或最近文件")
                                                            .into_any_element(),
                                                    ]
                                                } else {
                                                    candidates
                                                        .into_iter()
                                                        .enumerate()
                                                        .map(|(idx, path)| {
                                                            let active = idx == selected_idx;
                                                            let name = path
                                                                .file_name()
                                                                .map(|n| {
                                                                    n.to_string_lossy().into_owned()
                                                                })
                                                                .unwrap_or_else(|| {
                                                                    path.to_string_lossy()
                                                                        .into_owned()
                                                                });
                                                            let full =
                                                                path.to_string_lossy().into_owned();
                                                            div()
                                                                .px_2()
                                                                .py_1p5()
                                                                .rounded_md()
                                                                .cursor_pointer()
                                                                .flex()
                                                                .flex_col()
                                                                .bg(rgb(if active {
                                                                    theme.overlay
                                                                } else {
                                                                    theme.surface
                                                                }))
                                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                                .on_mouse_down(
                                                                    MouseButton::Left,
                                                                    cx.listener(
                                                                        move |this, _, window, cx| {
                                                                            this.quick_open = false;
                                                                            window.focus(
                                                                                &this.focus.clone(),
                                                                            );
                                                                            cx.emit(EditorEvent::OpenPath(
                                                                                path.clone(),
                                                                            ));
                                                                            cx.notify();
                                                                        },
                                                                    ),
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
                                                                        .child(full),
                                                                )
                                                                .into_any_element()
                                                        })
                                                        .collect()
                                                }),
                                        )
                                        .child(crate::scrollbar::Scrollbar::vertical(
                                            self.popup_scroll_handle.clone(),
                                            self.popup_scrollbar.clone(),
                                            &theme,
                                        )),
                                ),
                        ),
                )
                .with_priority(55)
            }))
            .children(self.slash_menu.map(|state| {
                let items = self.slash_candidates();
                let anchor = self.slash_anchor_point();
                render_slash_menu(
                    &theme,
                    &items,
                    state.selected,
                    anchor,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.wiki_menu.map(|state| {
                let items = self.wiki_candidates();
                let anchor = self.wiki_anchor_point();
                render_wiki_menu(
                    &theme,
                    &items,
                    state.selected,
                    anchor,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.code_lang_picker.map(|(block_index, anchor)| {
                render_code_lang_picker(&theme, block_index, anchor, cx)
            }))
            .children(
                self.lightbox_image
                    .as_ref()
                    .map(|lb| render_image_lightbox(&theme, lb, cx)),
            )
            .children(self.command_palette.then(|| {
                let cmds = self.command_palette_candidates(cx);
                render_command_palette(
                    &theme,
                    &self.command_palette_input,
                    &cmds,
                    self.command_palette_selected,
                    &self.popup_scroll_handle,
                    &self.popup_scrollbar,
                    cx,
                )
            }))
            .children(self.ai_prompt_open.then(|| {
                render_ai_prompt_modal(&theme, &self.ai_prompt_input, !self.sel.is_empty(), cx)
            }))
            .children(
                self.export_dialog_open
                    .then(|| render_export_dialog(&theme, self.export_dialog_state, cx)),
            )
            .children(self.pending_close.as_ref().map(|pending| {
                let message = match pending {
                    PendingClose::Tab(idx) => {
                        let name = self
                            .tabs
                            .get(*idx)
                            .and_then(|t| t.path.as_ref())
                            .or_else(|| {
                                (*idx == self.active_tab)
                                    .then_some(&self.path)
                                    .and_then(|p| p.as_ref())
                            })
                            .and_then(|p| p.file_name())
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| "未命名".into());
                        format!("文档「{name}」有未保存的修改，是否保存后再关闭？")
                    }
                    PendingClose::Window => {
                        "当前存在未保存的文档修改，是否在退出前保存？".to_string()
                    }
                };
                deferred(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .bg(rgba(theme.modal_backdrop))
                        .occlude()
                        .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|_, _, _, cx| cx.stop_propagation()),
                        )
                        .child(
                            div()
                                .w(px(400.))
                                .p_5()
                                .rounded_lg()
                                .bg(rgb(theme.surface))
                                .border_1()
                                .border_color(rgb(theme.overlay))
                                .shadow_lg()
                                .flex()
                                .flex_col()
                                .gap_4()
                                .child(
                                    div()
                                        .text_base()
                                        .font_weight(gpui::FontWeight(600.))
                                        .text_color(rgb(theme.fg))
                                        .child("未保存更改确认"),
                                )
                                .child(div().text_sm().text_color(rgb(theme.muted)).child(message))
                                .child(
                                    div()
                                        .flex()
                                        .flex_row()
                                        .justify_end()
                                        .gap_2()
                                        .child(
                                            div()
                                                .px_3()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .text_sm()
                                                .bg(rgb(theme.body_bg))
                                                .text_color(rgb(theme.muted))
                                                .hover(|s| s.text_color(rgb(theme.fg)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.cancel_pending_close(cx);
                                                    }),
                                                )
                                                .child("取消"),
                                        )
                                        .child(
                                            div()
                                                .px_3()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .text_sm()
                                                .bg(rgb(theme.body_bg))
                                                .text_color(rgb(theme.fg))
                                                .hover(|s| s.bg(rgb(theme.overlay)))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.confirm_pending_close_discard(cx);
                                                    }),
                                                )
                                                .child("放弃更改"),
                                        )
                                        .child(
                                            div()
                                                .px_3()
                                                .py_1p5()
                                                .rounded_md()
                                                .cursor_pointer()
                                                .text_sm()
                                                .bg(rgb(theme.blue))
                                                .text_color(rgb(0xffffff))
                                                .on_mouse_down(
                                                    MouseButton::Left,
                                                    cx.listener(|this, _, _, cx| {
                                                        this.confirm_pending_close_save(cx);
                                                    }),
                                                )
                                                .child("保存并关闭"),
                                        ),
                                ),
                        ),
                )
                .with_priority(50)
            }))
            // 中间工作区（侧边栏抽屉 + 编辑预览区）
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_1()
                    .min_h_0()
                    .children(self.sidebar_open.then(|| {
                        let outline_anchor = self.outline_scroll_anchor_offset();
                        sidebar_drawer(
                            &theme,
                            self.sidebar_tab,
                            self.workspace_dir.as_deref(),
                            &self.workspace_files,
                            &self.workspace_filter_input,
                            &self.expanded_folders,
                            &self.outline,
                            &self.collapsed_outline_headings,
                            outline_anchor,
                            &self.backlinks,
                            &self.workspace_search_input,
                            self.workspace_search_case,
                            &self.workspace_search_hits,
                            self.path.as_deref(),
                            self.renaming_path.as_deref(),
                            &self.rename_input,
                            &self.sidebar_scroll_handle,
                            &self.sidebar_scrollbar,
                            cx,
                        )
                    }))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .min_h_0()
                            .children((self.tabs.len() > 1).then(|| {
                                tabs_bar(
                                    &theme,
                                    &self.tabs,
                                    self.active_tab,
                                    &self.tabs_scroll_handle,
                                    &self.tabs_scrollbar,
                                    cx,
                                )
                            }))
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .flex_1()
                                    .min_h_0()
                                    .child(
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_h_0()
                                            .min_w_0()
                                            .child(
                                                div()
                                                    .size_full()
                                                    .id("editor-scroll")
                                                    .overflow_y_scroll()
                                                    .track_scroll(&self.scroll_handle)
                                                    .on_scroll_wheel(
                                                        cx.listener(|_, _, _, cx| cx.notify()),
                                                    )
                                                    .key_context("BlockEditor")
                                                    .track_focus(&self.focus)
                                                    .cursor(
                                                        if self.hovered_copy_block.is_some()
                                                            || self.hovered_link.is_some()
                                                        {
                                                            CursorStyle::PointingHand
                                                        } else {
                                                            CursorStyle::IBeam
                                                        },
                                                    )
                                                    .on_action(cx.listener(Self::backspace))
                                                    .on_action(cx.listener(Self::delete_forward))
                                                    .on_action(cx.listener(Self::enter))
                                                    .on_action(cx.listener(Self::left))
                                                    .on_action(cx.listener(Self::right))
                                                    .on_action(cx.listener(Self::up))
                                                    .on_action(cx.listener(Self::down))
                                                    .on_action(cx.listener(Self::home))
                                                    .on_action(cx.listener(Self::end))
                                                    .on_action(cx.listener(Self::page_up))
                                                    .on_action(cx.listener(Self::page_down))
                                                    .on_action(cx.listener(Self::word_left))
                                                    .on_action(cx.listener(Self::word_right))
                                                    .on_action(cx.listener(Self::select_left))
                                                    .on_action(cx.listener(Self::select_right))
                                                    .on_action(cx.listener(Self::select_up))
                                                    .on_action(cx.listener(Self::select_down))
                                                    .on_action(cx.listener(Self::select_home))
                                                    .on_action(cx.listener(Self::select_end))
                                                    .on_action(cx.listener(Self::select_page_up))
                                                    .on_action(cx.listener(Self::select_page_down))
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
                                                    .on_action(
                                                        cx.listener(Self::export_html_action),
                                                    )
                                                    .on_action(cx.listener(Self::export_pdf_action))
                                                    .on_action(
                                                        cx.listener(Self::export_docx_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::open_folder_action),
                                                    )
                                                    .on_action(cx.listener(Self::close_tab_action))
                                                    .on_action(
                                                        cx.listener(Self::toggle_preview_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(
                                                            Self::toggle_source_mode_action,
                                                        ),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::toggle_sidebar_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::search_open_action),
                                                    )
                                                    .on_action(cx.listener(Self::search_next))
                                                    .on_action(cx.listener(Self::search_prev))
                                                    .on_action(
                                                        cx.listener(Self::search_close_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::replace_current_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::replace_all_action),
                                                    )
                                                    .on_action(cx.listener(Self::toggle_perf))
                                                    .on_action(cx.listener(Self::heading_1))
                                                    .on_action(cx.listener(Self::heading_2))
                                                    .on_action(cx.listener(Self::heading_3))
                                                    .on_action(cx.listener(Self::heading_4))
                                                    .on_action(cx.listener(Self::heading_5))
                                                    .on_action(cx.listener(Self::heading_6))
                                                    .on_action(cx.listener(Self::body_text))
                                                    .on_action(cx.listener(Self::indent_action))
                                                    .on_action(cx.listener(Self::outdent_action))
                                                    .on_action(cx.listener(Self::toggle_bold))
                                                    .on_action(cx.listener(Self::toggle_italic))
                                                    .on_action(
                                                        cx.listener(Self::toggle_inline_code),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::toggle_strikethrough),
                                                    )
                                                    .on_action(cx.listener(Self::toggle_highlight))
                                                    .on_action(
                                                        cx.listener(Self::insert_link_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::insert_code_block_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::toggle_bullet_list),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::toggle_ordered_list),
                                                    )
                                                    .on_action(cx.listener(Self::toggle_task_list))
                                                    .on_action(cx.listener(Self::toggle_quote))
                                                    .on_action(
                                                        cx.listener(Self::move_line_up_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::move_line_down_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::duplicate_line_action),
                                                    )
                                                    .on_action(
                                                        cx.listener(Self::ai_continue_action),
                                                    )
                                                    .on_action(cx.listener(Self::ai_polish_action))
                                                    .on_key_down(cx.listener(Self::on_key_down))
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(Self::on_mouse_down),
                                                    )
                                                    .on_mouse_down(
                                                        MouseButton::Right,
                                                        cx.listener(Self::on_editor_right_click),
                                                    )
                                                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                                                    .on_mouse_up(
                                                        MouseButton::Left,
                                                        cx.listener(Self::on_mouse_up),
                                                    )
                                                    .on_mouse_up_out(
                                                        MouseButton::Left,
                                                        cx.listener(Self::on_mouse_up),
                                                    )
                                                    .bg(rgb(theme.bg))
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .flex()
                                                            .justify_center()
                                                            .child(
                                                                div()
                                                                    .w_full()
                                                                    .max_w(if self.preview_mode {
                                                                        px(self
                                                                            .settings
                                                                            .editor_max_width
                                                                            .min(820.0))
                                                                    } else {
                                                                        px(self
                                                                            .settings
                                                                            .editor_max_width)
                                                                    })
                                                                    .px_8()
                                                                    .py_6()
                                                                    .text_size(px(self
                                                                        .settings
                                                                        .base_font_size))
                                                                    .child(BlocksElement {
                                                                        view: cx.entity(),
                                                                    }),
                                                            ),
                                                    ),
                                            )
                                            .child(crate::scrollbar::Scrollbar::vertical(
                                                self.scroll_handle.clone(),
                                                self.editor_scrollbar.clone(),
                                                &theme,
                                            ))
                                            .children(in_table.then(|| {
                                                panels::table_floating_toolbar(
                                                    &theme,
                                                    active_table_align,
                                                    active_table_summary,
                                                    self.table_toolbar_collapsed,
                                                    self.table_toolbar_more,
                                                    cx,
                                                )
                                            }))
                                            .children(self.hovered_link_preview.as_ref().map(
                                                |preview| {
                                                    div()
                                                        .absolute()
                                                        .bottom_2()
                                                        .right_4()
                                                        .max_w(px(420.))
                                                        .px_2p5()
                                                        .py_1()
                                                        .rounded_md()
                                                        .bg(rgb(theme.surface))
                                                        .border_1()
                                                        .border_color(rgb(theme.overlay))
                                                        .shadow_md()
                                                        .text_xs()
                                                        .text_color(rgb(theme.fg))
                                                        .truncate()
                                                        .child(preview.clone())
                                                },
                                            )),
                                    )
                                    .children(self.preview_mode.then(|| {
                                        div()
                                            .relative()
                                            .flex_1()
                                            .min_h_0()
                                            .min_w_0()
                                            .bg(rgb(theme.surface))
                                            .border_l_1()
                                            .border_color(rgb(theme.overlay))
                                            .child(
                                                div()
                                                    .id("preview-scroll")
                                                    .track_scroll(&self.preview_scroll_handle)
                                                    .on_scroll_wheel(
                                                        cx.listener(|_, _, _, cx| cx.notify()),
                                                    )
                                                    .size_full()
                                                    .overflow_y_scroll()
                                                    .on_mouse_down(
                                                        MouseButton::Left,
                                                        cx.listener(Self::jump_from_preview),
                                                    )
                                                    .on_mouse_move(cx.listener(Self::on_mouse_move))
                                                    .cursor(if self.hovered_copy_block.is_some() {
                                                        CursorStyle::PointingHand
                                                    } else {
                                                        CursorStyle::Arrow
                                                    })
                                                    .child(
                                                        div()
                                                            .w_full()
                                                            .flex()
                                                            .justify_center()
                                                            .child(
                                                                div()
                                                                    .w_full()
                                                                    .max_w(px(self
                                                                        .settings
                                                                        .editor_max_width
                                                                        .min(820.0)))
                                                                    .px_8()
                                                                    .py_6()
                                                                    .text_size(px(self
                                                                        .settings
                                                                        .base_font_size))
                                                                    .child(PreviewPane {
                                                                        view: cx.entity(),
                                                                    }),
                                                            ),
                                                    ),
                                            )
                                            .child(crate::scrollbar::Scrollbar::vertical(
                                                self.preview_scroll_handle.clone(),
                                                self.preview_scrollbar.clone(),
                                                &theme,
                                            ))
                                    })),
                            ),
                    ),
            )
            // 底部状态栏（极简 24px 高度）
            .child(
                div()
                    .h(px(24.))
                    .w_full()
                    .flex()
                    .flex_row()
                    .justify_between()
                    .items_center()
                    .px_3()
                    .bg(rgb(theme.surface))
                    .border_t_1()
                    .border_color(rgb(theme.overlay))
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(div().child(status))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .children(self.hovered_link.as_ref().map(|link| {
                                let display = link.strip_prefix("wiki:").map_or_else(
                                    || format!("Ctrl+点击打开：{link}"),
                                    |t| format!("Ctrl+点击打开：[[{t}]]"),
                                );
                                div()
                                    .max_w(px(360.))
                                    .truncate()
                                    .text_color(rgb(theme.blue))
                                    .child(display)
                            }))
                            .children(
                                self.hovered_link
                                    .is_none()
                                    .then_some(self.hovered_math.as_ref())
                                    .flatten()
                                    .map(|latex| {
                                        div()
                                            .max_w(px(320.))
                                            .truncate()
                                            .text_color(rgb(theme.blue))
                                            .child(format!("∑ 点击编辑公式：{latex}"))
                                    }),
                            )
                            .child(div().child(ime_backend()))
                            .child(div().child("UTF-8")),
                    ),
            )
    }
}

mod editor_element;
mod ime;
mod menu;
mod palette;
mod panels;
mod preview;
mod render_helpers;

pub use editor_element::block_vertical_margins;
#[cfg(test)]
use editor_element::line_visual_count;
use editor_element::{
    BlocksElement, RenderedBlock, RenderedRowInfo, TableRowPaint, build_rendered_block,
    decode_image_bytes, end_visible_line, first_visible_line, line_visual_count_with_code_wrap,
    rebuild_heights,
};
use menu::{render_context_menu, render_menu_button};
use palette::{
    ExportDialogState, ExportFormat, PaletteCommand, SlashItem, filter_palette_commands,
    filter_slash_items, render_ai_prompt_modal, render_code_lang_picker, render_command_palette,
    render_export_dialog, render_image_lightbox, render_slash_menu, render_wiki_menu,
    slash_snippet,
};
pub use panels::scan_markdown_files;
use panels::{search_bar, sidebar_drawer, tabs_bar};
use preview::{PreviewPane, resolve_image_url, split_table_cells, table_alignments};
use render_helpers::{
    CodeCopyBadge, ImageHitBox, MathHitBox, MathPreviewCard, PaintedImage, apply_mark_underline,
    block_font_size, block_indent, build_code_block_card, build_math_block_card,
    build_math_preview_card, build_quote_card, build_thematic_break_quads, centered_line_band,
    ensure_italic_fallback, extract_math_formula, highlight_code_block, image_block_display_height,
    is_fence_line, item_prefix, line_visual, paint_clipped_entry, paint_clipped_entry_opt,
    paint_code_copy_badge, paint_code_copy_badge_with_lang, paint_images, paint_math_preview_card,
    paint_table_row, paint_task_checkmarks, place_inline_math_images, prepaint_image_block,
    prepaint_math_block_line, prepare_rendered_line_with_inline_math, runs_from_spans,
    shape_plain_styled_line, spans_for_line, spawn_math_requests, theme_of_window,
};

/// 按滚动比例将一侧面板滚动位置映射为另一侧面板目标偏移（`max_*` 为正滚动范围）。
fn sync_scroll_offset(changed_offset: f32, max_a: f32, max_b: f32) -> f32 {
    if max_a <= 1.0 || max_b <= 1.0 {
        return 0.0;
    }
    let ratio = (-changed_offset / max_a).clamp(0.0, 1.0);
    -ratio * max_b
}

fn search_text_lines_into(
    path: &Path,
    text: &str,
    query: &str,
    case_sensitive: bool,
    limit: usize,
    out: &mut Vec<WorkspaceSearchHit>,
) {
    if query.is_empty() || limit == 0 {
        return;
    }
    let needle_lower = (!case_sensitive).then(|| query.to_lowercase());
    let mut byte_offset = 0usize;
    for (line_idx, raw_line) in text.split('\n').enumerate() {
        let matched = if let Some(ref nl) = needle_lower {
            raw_line.to_lowercase().contains(nl.as_str())
        } else {
            raw_line.contains(query)
        };
        if matched {
            let preview = raw_line.trim().chars().take(100).collect::<String>();
            out.push(WorkspaceSearchHit {
                path: path.to_path_buf(),
                line: line_idx,
                preview: if preview.is_empty() {
                    "(空行)".into()
                } else {
                    preview
                },
                offset: byte_offset,
            });
            if out.len() >= limit {
                break;
            }
        }
        byte_offset += raw_line.len() + 1;
    }
}

fn collect_backlinks_in_text(
    path: &Path,
    text: &str,
    target_stem: &str,
    out: &mut Vec<BacklinkHit>,
) {
    for (range, target) in nmd_core::inline::scan_wiki_links(text) {
        let link_stem = target.trim().strip_suffix(".md").unwrap_or(target.trim());
        if link_stem.eq_ignore_ascii_case(target_stem) || link_stem == target_stem {
            let line_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
            let line_end = text[range.end..]
                .find('\n')
                .map_or(text.len(), |i| range.end + i);
            out.push(BacklinkHit {
                path: path.to_path_buf(),
                offset: range.start,
                snippet: text[line_start..line_end].trim().to_string(),
            });
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_menu_category_labels() {
        assert_eq!(MenuCategory::File.label(), "文件");
        assert_eq!(MenuCategory::Edit.label(), "编辑");
        assert_eq!(MenuCategory::Format.label(), "格式");
        assert_eq!(MenuCategory::View.label(), "查看");
    }

    #[test]
    fn test_menu_category_equality() {
        assert_eq!(MenuCategory::File, MenuCategory::File);
        assert_ne!(MenuCategory::File, MenuCategory::Edit);
        let cat = MenuCategory::Format;
        assert_eq!(cat, MenuCategory::Format);
    }

    #[test]
    fn test_submenu_category_equality() {
        assert_eq!(SubMenuCategory::Recents, SubMenuCategory::Recents);
        assert_ne!(SubMenuCategory::Recents, SubMenuCategory::Export);
        let cat = SubMenuCategory::Export;
        assert_eq!(cat, SubMenuCategory::Export);
    }

    #[test]
    fn test_highlight_code_block_isolates_fences() {
        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Light,
            gpui::WindowAppearance::Light,
        );
        let src = "```rust\nlet x = 1;\n```";
        let runs = highlight_code_block(src, Some("rust"), false, &theme, "monospace");
        assert_eq!(runs.len(), 3);
        let fence_sum: usize = runs[0].iter().map(|r| r.len).sum();
        assert_eq!(fence_sum, "```rust".len());
        assert_eq!(runs[0].len(), 2);
        assert_eq!(runs[0][0].color, rgb(theme.muted).into());
        assert_eq!(runs[0][1].color, rgb(theme.blue).into());
        let close_sum: usize = runs[2].iter().map(|r| r.len).sum();
        assert_eq!(close_sum, "```".len());
        assert_eq!(runs[2][0].color, rgb(theme.muted).into());
    }

    #[test]
    fn test_copy_feedback_anim_easing_lifecycle() {
        let t0 = std::time::Instant::now();
        let state = Some((3, t0));
        // 其它块不触发动画
        assert!(
            render_helpers::copy_feedback_anim(
                state,
                1,
                t0 + std::time::Duration::from_millis(100)
            )
            .is_none()
        );
        // 弹出阶段进度递增
        let (p_early, pop_early) =
            render_helpers::copy_feedback_anim(state, 3, t0 + std::time::Duration::from_millis(80))
                .unwrap();
        assert!(p_early > 0.0 && p_early < 1.0);
        assert!(pop_early < 0.0);
        // 保持阶段稳定为 1.0
        assert_eq!(
            render_helpers::copy_feedback_anim(
                state,
                3,
                t0 + std::time::Duration::from_millis(600)
            ),
            Some((1.0, 0.0))
        );
        // 淡出阶段递减并最终结束
        let (p_exit, _) = render_helpers::copy_feedback_anim(
            state,
            3,
            t0 + std::time::Duration::from_millis(1650),
        )
        .unwrap();
        assert!(p_exit > 0.0 && p_exit < 1.0);
        assert!(
            render_helpers::copy_feedback_anim(
                state,
                3,
                t0 + std::time::Duration::from_millis(1850)
            )
            .is_none()
        );
    }

    #[test]
    fn test_sync_scroll_offset_clamps_ratio() {
        assert!((sync_scroll_offset(-100.0, 200.0, 400.0) + 200.0).abs() < 1e-4);
        assert!((sync_scroll_offset(10.0, 200.0, 400.0) - 0.0).abs() < 1e-4);
        assert!((sync_scroll_offset(-500.0, 200.0, 400.0) + 400.0).abs() < 1e-4);
        assert_eq!(sync_scroll_offset(-50.0, 0.0, 400.0), 0.0);
    }

    #[test]
    fn test_callout_detection_and_highlight_run() {
        assert_eq!(
            render_helpers::detect_callout_kind("> [!TIP]\n> helpful hint"),
            Some(render_helpers::CalloutKind::Tip)
        );
        assert_eq!(
            render_helpers::detect_callout_kind("> [!warning] Watch out"),
            Some(render_helpers::CalloutKind::Warning)
        );
        assert_eq!(render_helpers::detect_callout_kind("> plain quote"), None);

        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Light,
            gpui::WindowAppearance::Light,
        );
        let spans = vec![InlineSpan {
            range: 0..4,
            style: InlineStyle {
                highlight: true,
                ..Default::default()
            },
        }];
        let runs = runs_from_spans(
            &theme,
            "mark",
            &spans,
            gpui::font("sans"),
            rgb(theme.fg).into(),
            0,
            "mono",
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(
            runs[0].background_color,
            Some(rgba(theme.highlight_bg).into())
        );
    }

    #[test]
    fn test_outline_entries_store_byte_offsets_beyond_block_count() {
        let md = "# Top\n\nLong paragraph padding text for testing offset > block_count.\n\n## Deep Heading\n\nBody";
        let doc = Document::from_markdown(md);
        assert!(doc.block_count() < md.len());
        let expected_offset = md.find("## Deep Heading").unwrap();
        assert!(expected_offset > doc.block_count());
        let heading_idx = doc.block_at(expected_offset).unwrap();
        assert_eq!(doc.block(heading_idx).start, expected_offset);
    }

    #[test]
    fn test_height_table_and_viewport_binary_search() {
        let md = "# Title\n\n```rust\nlet a = 1;\n```\n\nTrailing paragraph";
        let doc = Document::from_markdown(md);
        let counts = vec![1u32; doc.line_count()];
        let imgs = ImageCache::new();
        let maths = MathCache::new();

        // WYSIWYG 模式下非活动代码块隐藏闭合围栏行（末行高度为 0）
        let wysiwyg = rebuild_heights(
            &doc, &counts, &imgs, &maths, None, 18.0, 800.0, None, true, 1.45,
        );
        assert_eq!(wysiwyg.heights.len(), doc.line_count());
        assert_eq!(wysiwyg.prefix.len(), doc.line_count() + 1);
        assert_eq!(wysiwyg.heights[4], 0.0, "闭合围栏行应被折叠");

        // 纯源码模式（hide_code_fences = false）所有围栏行均保留高度
        let source = rebuild_heights(
            &doc, &counts, &imgs, &maths, None, 18.0, 800.0, None, false, 1.45,
        );
        assert!(source.heights[4] > 0.0, "源码模式闭合围栏应保留行高");

        // 视口二分查找验证
        assert_eq!(first_visible_line(&source.prefix, 0.0), 0);
        let mid_y = source.prefix[3] + 1.0;
        let first = first_visible_line(&source.prefix, mid_y);
        assert_eq!(first, 3);
        let end = end_visible_line(&source.prefix, source.prefix[5]);
        assert_eq!(end, 5);
    }

    #[test]
    fn test_line_visual_count_wraps_paragraph_but_not_code() {
        let long_line = "word ".repeat(60);
        let md = format!("{long_line}\n\n```rust\n{long_line}\n```");
        let doc = Document::from_markdown(&md);
        assert!(line_visual_count(&doc, 0, 18.0, 400.0) > 1);
        assert_eq!(line_visual_count(&doc, 3, 18.0, 400.0), 1);
    }

    #[test]
    fn test_inline_math_spans_and_block_line_extraction() {
        let (_, rendered) = parse_inline("第一行 $a^2$\n第二行 $b^2 + c^2$");
        let rb = build_rendered_block(0, &rendered.text, &rendered.spans, &rendered.inline_maths);
        assert_eq!(rb.lines.len(), 2);
        assert_eq!(rb.lines[0].3.len(), 1);
        assert_eq!(rb.lines[0].3[0].1, "a^2");
        assert_eq!(rb.lines[1].3.len(), 1);
        assert_eq!(rb.lines[1].3[0].1, "b^2 + c^2");

        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Light,
            gpui::WindowAppearance::Light,
        );
        let spans = vec![InlineSpan {
            range: 0..3,
            style: InlineStyle {
                math: true,
                ..Default::default()
            },
        }];
        let runs = runs_from_spans(
            &theme,
            "a^2",
            &spans,
            gpui::font("sans"),
            rgb(theme.fg).into(),
            0,
            "mono",
        );
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].font.style, gpui::FontStyle::Italic);
        assert_eq!(runs[0].color, rgb(theme.blue).into());
        assert_eq!(runs[0].background_color, None);
    }

    #[test]
    fn test_centered_band_aligns_with_row_center() {
        let row_h = 16.0 * 1.45 + LINE_GAP;
        let (y_off, band_h) = render_helpers::centered_band_for_glyphs(19.0, px(16.0), 1.45, row_h);
        assert!((band_h - 21.0).abs() < 1e-4);
        assert!(((y_off + band_h * 0.5) - row_h * 0.5).abs() < 1e-4);

        // Fallback when glyph ascent+descent is zero (e.g. empty/unshaped metrics)
        let (y_fb, h_fb) = render_helpers::centered_band_for_glyphs(0.0, px(16.0), 1.45, row_h);
        assert!((h_fb - 16.0 * 1.45).abs() < 1e-4);
        assert!((y_fb - LINE_GAP * 0.5).abs() < 1e-4);
    }

    #[test]
    fn test_slash_and_palette_filtering() {
        let math_items = filter_slash_items("math");
        assert!(math_items.iter().any(|i| i.id == "math_block"));
        let (snippet, cursor) = slash_snippet("math_block");
        assert_eq!(snippet, "$$\n\n$$");
        assert_eq!(cursor, 3);

        let pdf_cmds = filter_palette_commands("pdf");
        assert!(pdf_cmds.iter().any(|c| c.id == "export_pdf"));
    }

    #[test]
    fn test_workspace_search_and_backlinks() {
        let mut hits = Vec::new();
        search_text_lines_into(
            Path::new("notes/a.md"),
            "# 标题\n这是 NextMD 笔记\n另一行 nextmd 测试",
            "NextMD",
            false,
            10,
            &mut hits,
        );
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].line, 1);
        assert_eq!(hits[1].line, 2);

        let mut bls = Vec::new();
        collect_backlinks_in_text(
            Path::new("notes/b.md"),
            "参考 [[项目计划]] 的详细说明",
            "项目计划",
            &mut bls,
        );
        assert_eq!(bls.len(), 1);
        assert!(bls[0].snippet.contains("[[项目计划]]"));
    }

    #[test]
    fn test_italic_fallback_resolution_for_cjk_and_serif_fonts() {
        let fb = render_helpers::pick_italic_fallback_with_probe(
            "Noto Sans CJK SC",
            "Maple Mono NF CN",
            |family, require_cjk| {
                matches!(
                    (family, require_cjk),
                    ("Noto Sans", false) | ("Maple Mono NF CN", _)
                )
            },
        );
        assert_eq!(fb.latin_family, "Noto Sans");
        assert_eq!(fb.cjk_family, "Maple Mono NF CN");
        assert_eq!(fb.mono_family, "Maple Mono NF CN");

        let serif_fb = render_helpers::pick_italic_fallback_with_probe(
            "Noto Serif CJK SC",
            "Maple Mono NF CN",
            |family, require_cjk| {
                matches!(
                    (family, require_cjk),
                    ("Noto Serif", false) | ("Noto Sans", false) | ("Maple Mono NF CN", _)
                )
            },
        );
        assert_eq!(serif_fb.latin_family, "Noto Serif");
        assert_eq!(serif_fb.cjk_family, "Maple Mono NF CN");

        let native_fb = render_helpers::pick_italic_fallback_with_probe(
            "Maple Mono NF CN",
            "Maple Mono NF CN",
            |family, _| family == "Maple Mono NF CN",
        );
        assert_eq!(native_fb.latin_family, "Maple Mono NF CN");
        assert_eq!(native_fb.cjk_family, "Maple Mono NF CN");
    }

    #[test]
    fn test_push_runs_with_italic_fallback_splits_latin_and_cjk_cleanly() {
        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Light,
            gpui::WindowAppearance::Light,
        );
        let fb = render_helpers::ItalicFontFallback {
            latin_family: "Noto Sans".into(),
            cjk_family: "Maple Mono NF CN".into(),
            mono_family: "Maple Mono NF CN".into(),
        };
        let mut font = gpui::font("Noto Sans CJK SC");
        font.weight = gpui::FontWeight(700.);
        font.style = gpui::FontStyle::Italic;

        let text = "Hello 世界!";
        let mut runs = Vec::new();
        render_helpers::push_runs_with_italic_fallback(
            &mut runs,
            text,
            font,
            rgb(theme.fg).into(),
            None,
            None,
            None,
            false,
            Some(&fb),
        );
        assert_eq!(runs.len(), 3);
        assert_eq!(runs[0].len, "Hello ".len());
        assert_eq!(runs[0].font.family.as_ref(), "Noto Sans");
        assert_eq!(runs[0].font.style, gpui::FontStyle::Italic);
        assert_eq!(runs[0].font.weight, gpui::FontWeight(700.));

        assert_eq!(runs[1].len, "世界".len());
        assert_eq!(runs[1].font.family.as_ref(), "Maple Mono NF CN");
        assert_eq!(runs[1].font.style, gpui::FontStyle::Italic);
        assert_eq!(runs[1].font.weight, gpui::FontWeight(700.));

        assert_eq!(runs[2].len, 1);
        assert_eq!(runs[2].font.family.as_ref(), "Noto Sans");
        assert_eq!(runs.iter().map(|r| r.len).sum::<usize>(), text.len());
    }
}

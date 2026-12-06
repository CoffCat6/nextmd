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
use crate::theme::{Theme, UiSettings, theme_for_settings};
use gpui::{
    AnyElement, App, Bounds, ClipboardEntry, ClipboardItem, Context, Corner, Corners, CursorStyle,
    Element, ElementId, ElementInputHandler, Entity, EntityInputHandler, ExternalPaths,
    FocusHandle, Focusable, GlobalElementId, ImageFormat, InspectorElementId, KeyDownEvent,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    Render, SharedString, Style, TextAlign, TextRun, UTF16Selection, UnderlineStyle, Window,
    WrappedLine, actions, anchored, deferred, div, fill, point, prelude::*, px, relative, rgb,
    rgba, size,
};
use nmd_ai::AiConfig;
use nmd_core::{
    BlockKind, Document, ImageSize, InlineSpan, InlineStyle, RenderedInline,
    inline::{parse_inline, parse_inline_with_defs},
};
use nmd_engine::{History, Rewrites, Selection, commands, cursor};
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
        ToggleInlineMath,
        InsertMathBlock,
        InsertImage,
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
        ReopenClosedTab,
        ZoomIn,
        ZoomOut,
        ZoomReset,
        GotoLine,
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
    /// 防抖期满且不再有编辑：执行自动保存（有路径写盘，未命名文档写恢复快照）。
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
    /// 查询提交（关闭查找栏或执行替换）：app 层持久化到搜索历史缓存。
    SearchQuerySubmitted(String),
    /// 拖入目录：打开为工作区文件夹。
    OpenDirPath(std::path::PathBuf),
    /// 工作区跨文件替换：把这些文件的内容（LF 换行）写回磁盘。写回之后 app 层调用
    /// [`BlockPrototype::workspace_replace_written`]，带上同样的查找词与替换词。
    ReplaceInFiles {
        query: String,
        replacement: String,
        files: Vec<ReplaceFilePlan>,
    },
    /// 清空最近文件历史（同步清理磁盘持久化）。
    ClearRecents,
    /// 打开文件夹（工作区）。
    OpenFolder,
    /// 导出 HTML（app 层决定路径并写盘）。
    ExportHtml,
    /// 按定制参数导出 HTML。
    ExportHtmlCustom {
        include_toc: bool,
        light_only: bool,
        custom_css: String,
    },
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
    /// AI 续写（携带光标前/后上下文文本；后文仅供衔接参考）。
    AiContinue { before: String, after: String },
    /// AI 润色（携带选区文本）。
    AiPolish(String),
    /// AI 自定义指令模板（翻译/摘要/精简等）。
    AiCustom { instruction: String, input: String },
    /// 打开设置窗口。
    SettingsWindow,
    /// Ctrl+Click 在系统浏览器中打开超链接。
    OpenUrl(String),
    /// 从菜单/面板发起插入本地图片选择框。
    InsertImageRequested,
    /// 在系统文件管理器中定位显示指定文件/文件夹。
    RevealPath(PathBuf),
    /// 请求从磁盘重载当前外部已修改的文档。
    ReloadRequested,
    /// 确认保存并关闭窗口（带路径的脏文档先落盘后关窗）。
    SaveAndCloseWindow(Vec<(PathBuf, String)>),
    /// 列出某个文档的本地历史；app 层读出后调用
    /// [`BlockPrototype::set_history_entries`]。
    HistoryList { path: PathBuf },
    /// 读出一份历史全文；app 层读出后调用 [`BlockPrototype::show_history_version`]。
    HistoryRead { path: PathBuf, id: String },
    /// 给一份内容留底（跨文件替换、载入外部修改、恢复历史版本之前）。
    HistoryKeep {
        path: PathBuf,
        content: String,
        source: SnapshotSource,
    },
    /// 删除一份历史，之后 app 层重新送来列表。
    HistoryDelete { path: PathBuf, id: String },
    /// 清空某个文档的本地历史，之后 app 层重新送来列表。
    HistoryClear { path: PathBuf },
    /// 把正在预览的历史版本另存为一个文件。
    HistorySaveAs { content: String },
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

/// 标签拖拽重排状态。
///
/// 实现取向：不依赖 gpui 的 drag preview（需要额外 Entity），而是按下时记住
/// 起始 X 与来源标签序号，鼠标移动超过阈值就与相邻标签交换位置。对「调整标签
/// 顺序」这个目标，逐格交换的手感与 VS Code 一致，且不引入新的渲染路径。
#[derive(Debug, Clone, Copy)]
pub struct TabDrag {
    /// 拖起的标签序号（随每次交换同步更新）。
    pub index: usize,
    /// 按下时的窗口 X 坐标。
    pub origin_x: f32,
}

/// 已关闭标签的可恢复快照（`Ctrl+Shift+T` 用）。///
/// 刻意不带 `History`：撤销栈体量大（1000 事务 / 64 MiB 预算），
/// 为「关错了想找回来」这一低频场景长期持有不划算；恢复后是新文档的
/// 干净撤销栈，正文与光标位置完整还原。
#[derive(Debug, Clone)]
pub struct ClosedTab {
    pub path: Option<PathBuf>,
    pub content: String,
    pub cursor: usize,
    pub scroll_y: f32,
    pub dirty: bool,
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
    pub source_mode: bool,
    pub expanded_folders: Vec<PathBuf>,
    pub collapsed_headings: Vec<usize>,
}

/// AI 流式预览（Ghost Text）状态：未正式写入文档前以斜体灰显呈现，`Tab` 采纳 / `Esc` 放弃。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiGhostState {
    pub at: usize,
    pub text: String,
    pub replace_range: Option<Range<usize>>,
    pub streaming: bool,
    /// 润色场景的原选区文本（完成时与 text 做词级 diff 高亮变化段）。
    pub orig_selection: Option<String>,
    /// 改动区间（相对 ghost.text 的字节偏移；润色完成后由 diff 计算）。
    pub changed_spans: Vec<Range<usize>>,
}

/// 未保存关闭 / 危险操作确认目标。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PendingClose {
    Tab(usize),
    Window,
    /// 工作区文件删除确认（携带待删除路径）。
    DeleteFile(PathBuf),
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

/// 自动保存的最长等待：从第一处未保存的编辑（或上一次自动保存）算起，
/// 一直不停手也最多这么久就落盘一次，不会因为一直在输入而无限期推后。
const AUTOSAVE_MAX_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// 最长等待已到时的最短间隔：把同一帧里的几次编辑并成一次保存。
const AUTOSAVE_MIN_WAIT: std::time::Duration = std::time::Duration::from_millis(50);

/// 自动保存还要等多久：距最后一次编辑 `debounce`，但从第一处未保存的编辑起
/// 已经过了 `elapsed` 时，最多再等到 [`AUTOSAVE_MAX_WAIT`]。
pub(crate) fn autosave_wait(
    elapsed: std::time::Duration,
    debounce: std::time::Duration,
) -> std::time::Duration {
    debounce
        .min(AUTOSAVE_MAX_WAIT.saturating_sub(elapsed))
        .max(AUTOSAVE_MIN_WAIT)
}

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
    /// 标签面板：聚合工作区所有 `#tag`，点击列出含该标签的笔记。
    Tags,
    /// 历史面板：当前文档的本地历史（保存、跨文件替换、载入外部修改前的留底）。
    History,
}

impl SidebarTab {
    /// 可在会话快照里持久化/恢复的稳定名字（新增变体不会让旧会话失效）。
    pub fn name(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Search => "search",
            Self::Outline => "outline",
            Self::Tags => "tags",
            Self::History => "history",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "search" => Self::Search,
            "outline" => Self::Outline,
            "tags" => Self::Tags,
            "history" => Self::History,
            _ => Self::Files,
        }
    }
}

/// 本地历史在什么时机留的底。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotSource {
    /// 自动保存。
    Autosave,
    /// 手动保存（含关闭脏标签前的抢救落盘）。
    Save,
    /// 工作区跨文件替换写盘之前。
    Replace,
    /// 放弃内存里的内容、载入外部修改之前。
    Reload,
    /// 恢复另一个历史版本之前。
    Restore,
}

impl SnapshotSource {
    /// 界面上的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Autosave => crate::locale::tr("自动保存", "Autosave"),
            Self::Save => crate::locale::tr("手动保存", "Manual save"),
            Self::Replace => crate::locale::tr("跨文件替换前", "Before replace"),
            Self::Reload => crate::locale::tr("载入外部修改前", "Before reload"),
            Self::Restore => crate::locale::tr("恢复历史版本前", "Before restore"),
        }
    }

    /// 快照文件名里的简短标记。
    pub fn file_tag(self) -> &'static str {
        match self {
            Self::Autosave => "auto",
            Self::Save => "save",
            Self::Replace => "replace",
            Self::Reload => "reload",
            Self::Restore => "restore",
        }
    }

    /// 从快照文件名里的标记还原。
    pub fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "auto" => Some(Self::Autosave),
            "save" => Some(Self::Save),
            "replace" => Some(Self::Replace),
            "reload" => Some(Self::Reload),
            "restore" => Some(Self::Restore),
            _ => None,
        }
    }
}

/// 一份本地历史：某个文档在某一时刻的全文。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryEntry {
    /// 存储里唯一的名字，读取、删除时用它。
    pub id: String,
    pub saved_at: std::time::SystemTime,
    pub source: SnapshotSource,
    /// 全文的字节数。
    pub bytes: usize,
    /// 全文开头的几百个字，供侧栏预览。
    pub preview: String,
    /// 留底时刻的显示文本（本地时间）。
    pub when: String,
    /// 全文内容的摘要（十六进制）：内容没变就不必再存一份。
    pub digest: String,
}

/// 图片缩放拖拽的状态。
#[derive(Debug, Clone)]
struct ImageResize {
    /// 图片块在正文里的字节范围。
    src_range: std::ops::Range<usize>,
    /// 按下缩放柄时的指针位置。
    anchor: gpui::Point<Pixels>,
    /// 按下时图片的显示尺寸。
    start: (f32, f32),
    /// 原图像素尺寸（按比例补齐另一侧）。
    natural: (u32, u32),
}

/// 侧栏里正在预览的历史版本。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryVersion {
    pub id: String,
    pub content: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct WorkspaceSearchHit {
    pub path: PathBuf,
    pub line: usize,
    pub preview: String,
    pub offset: usize,
}

/// 跨文件替换中一个文件的新内容（LF 换行）与替换次数。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplaceFilePlan {
    pub path: PathBuf,
    pub text: String,
    pub count: usize,
    /// 生成方案时文件内容（LF 换行）的字节数；写回前据此确认文件没有被别处改过。
    pub before: usize,
}

/// 待确认的工作区跨文件替换方案：确认后当前文档走编辑命令，其余文件由 app 层写回。
pub(super) struct WorkspaceReplacePlan {
    pub query: String,
    pub replacement: String,
    pub files: Vec<ReplaceFilePlan>,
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

/// 菜单栏与上下文菜单的二级子菜单分类。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubMenuCategory {
    Recents,
    Export,
    Heading,
    Insert,
    Table,
    Ai,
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

/// 外部注入的数学公式光栅化器：`(latex, fg_rgb, base_font_size, is_inline) -> Option<(RenderImage, width_px, height_px)>`。
pub type MathRenderer =
    Arc<dyn Fn(&str, u32, f32, bool) -> Option<(Arc<gpui::RenderImage>, u32, u32)> + Send + Sync>;

/// 数学公式缓存键：`(latex_body, fg_rgb, font_size_tenths, is_inline)`。
pub type MathCacheKey = (String, u32, u32, bool);

/// 数学公式渲染缓存：`(latex_body, fg_rgb, font_size_tenths, is_inline) -> Option<(RenderImage, w, h)>`。
pub type MathCache = HashMap<MathCacheKey, Option<(Arc<gpui::RenderImage>, u32, u32)>>;

/// 标题块的显示文本：首行去掉前导 `#` 与首尾空白。
fn heading_text(block_text: &str) -> String {
    block_text
        .lines()
        .next()
        .unwrap_or("")
        .trim_start_matches('#')
        .trim()
        .to_string()
}

/// 表格布局缓存键：`(表格文本内容哈希, avail_w_tenths, font_tenths)`。
pub type TableLayoutKey = (u64, u32, u32);

/// 活动块源码跨度缓存：`(block_idx, block_revision, start, end, spans)`。
type ActiveSpansCache = Option<(usize, u64, usize, usize, Vec<InlineSpan>)>;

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
    /// 数学公式渲染缓存：(公式正文, 前景色, 字号×10, 是否行内) → 光栅结果。
    math_cache: MathCache,
    /// 数学公式后台渲染去重集合。
    math_loading: RefCell<HashSet<MathCacheKey>>,
    /// 图片/公式缓存版本：异步加载完成 +1，触发行高表重建。
    image_version: u64,
    /// Mermaid 图：源码与亮暗 → 光栅化结果（`Err` 是可直接展示的错误说明）。
    diagram_cache: RefCell<HashMap<DiagramKey, DiagramOutcome>>,
    /// 正在后台渲染的图（避免同一张图重复提交）。
    diagram_loading: RefCell<HashSet<DiagramKey>>,
    /// 代码块高亮缓存：(起止偏移, revision, 暗色) → 逐行 runs。
    code_runs_cache: RefCell<HashMap<CodeRunsKey, Vec<Vec<TextRun>>>>,
    /// 活动块源码行内跨度缓存（避免光标在长块内移动时逐帧重解析）。
    active_spans_cache: RefCell<ActiveSpansCache>,
    /// 表格双阶段列宽缓存（共享给行高表、主编辑区与预览面板）。
    table_layout_cache: RefCell<HashMap<TableLayoutKey, crate::table_layout::TableLayout>>,
    /// 大纲标题文本缓存 `(块修订, 块字节长, 文本)`，与大纲条目顺序对齐。
    outline_texts: RefCell<Vec<(u64, usize, String)>>,
    /// 行高表（按全文行号；edit_epoch/字号/图片版本/宽度 变化时重建）。
    line_heights: Vec<f32>,
    /// 行高前缀和：prefix[i] = Σ heights[..i]，prefix[n] = 总高。
    line_prefix: Vec<f32>,
    /// 每块的首末行号（与块映射对齐；视口内块定位用）。
    block_spans: Vec<(usize, usize)>,
    /// 行高表签名：任一分量变化即重建。
    heights_sig: (u64, f32, u64, f32, Option<usize>, bool, u64, u64, u32, u64),
    /// 逻辑行视觉行数（wrap 后；编辑日志增量维护，Phase 2-G1）。
    /// 初值来自字符宽度估算；行进入可视区后由 prepaint 用真实折行数校正。
    visual_counts: Vec<u32>,
    /// 预览面板视觉行数（宽度不同独立维护）。
    preview_counts: Vec<u32>,
    /// 视觉行数校正代次：真实折行数写回 `visual_counts` / `preview_counts` 后 +1，
    /// 让两张行高表的脏检测失效并重建。
    counts_gen: u64,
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
    /// 活动表格在视口中的锚点 `(rel_top, right_pad, vp_w, vp_h)`（悬浮工具条动态定位）。
    active_table_anchor: Cell<Option<(f32, f32, f32, f32)>>,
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
    preview_sig: (u64, f32, u64, f32, u64, u64, u32, u64),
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
    /// 多标签快照（路径 + 内容 + 光标 + 各自独立的撤销栈；快照式切换）。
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
    /// AI 请求代号：每次发起新请求 +1，后台回调据此丢弃过期请求的事件。
    ai_generation: u64,
    /// 工作区文件名过滤输入框。
    workspace_filter_input: Entity<TextInput>,
    /// 工作区全局正文搜索输入框。
    workspace_search_input: Entity<TextInput>,
    /// 工作区全局搜索是否区分大小写。
    workspace_search_case: bool,
    /// 工作区全局搜索：全词匹配（与文档内查找同一语义）。
    workspace_search_whole_word: bool,
    /// 工作区全局搜索：正则表达式（与文档内查找同一语义）。
    workspace_search_regex: bool,
    /// 上次搜索是否触及命中上限（用于提示「请细化关键词」）。
    workspace_search_limited: bool,
    /// 工作区全文索引（会话内缓存；搜索与反链共用，避免每次全量读盘）。
    workspace_index: std::sync::Arc<std::sync::Mutex<crate::workspace_index::WorkspaceIndex>>,
    /// 标签面板聚合结果（标签 → 文件+次数），由 `refresh_tag_index` 填充。
    tag_index: Vec<(String, Vec<(PathBuf, usize)>)>,
    /// 标签面板当前选中的标签。
    selected_tag: Option<String>,
    /// 标签面板过滤输入框。
    tags_filter_input: Entity<TextInput>,
    /// 标签索引后台代次。
    tag_index_gen: u64,
    /// 工作区全局搜索命中条目缓存。
    workspace_search_hits: Vec<WorkspaceSearchHit>,
    /// 工作区全局搜索后台代次。
    workspace_search_gen: u64,
    /// 工作区跨文件替换的替换词输入框。
    workspace_replace_input: Entity<TextInput>,
    /// 工作区搜索抽屉里是否展开替换栏。
    workspace_replace_open: bool,
    /// 点「全部替换」后生成、等用户确认的替换方案。
    workspace_replace_plan: Option<WorkspaceReplacePlan>,
    /// 上一次跨文件替换的结果提示。
    workspace_replace_note: Option<String>,
    /// 跨文件替换已在当前文档里完成的 `(文件数, 替换次数)`，等其余文件写回后并入结果提示。
    workspace_replace_local: (usize, usize),
    /// 当前笔记的反向链接缓存。
    backlinks: Vec<BacklinkHit>,
    /// 反向链接后台扫描代次。
    backlinks_gen: u64,
    /// 侧边栏大纲被折叠的父标题 `block_start` 偏移集合（同时驱动正文折叠）。
    collapsed_outline_headings: HashSet<usize>,
    /// 正文折叠代次：任一标题折叠切换 +1，触发行高表重建。
    fold_version: u64,
    /// `[[Wiki 双链]]` 输入补全浮层状态。
    wiki_menu: Option<WikiMenuState>,
    /// 跨文件跳转待落地偏移 `(目标路径, 字节偏移)`。
    pending_jump_offset: Option<(PathBuf, usize)>,
    /// 跨文件跳转待落地的标题锚点 `(目标路径, 标题 slug)`。
    pending_anchor: Option<(PathBuf, String)>,
    /// 已关闭标签栈（`Ctrl+Shift+T` 恢复用，后关先开，上限 20 条）。
    closed_tabs: Vec<ClosedTab>,
    /// 标签拖拽重排状态（按下后水平拖动超过阈值即交换相邻标签）。
    tab_drag: Option<TabDrag>,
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
    /// 替换时按匹配形态保留大小写。
    search_preserve_case: bool,
    /// 选区内查找作用域（None = 全文档）。
    search_scope: Option<Range<usize>>,
    /// 查询历史（当前会话 + 持久化回灌，↑/↓ 循环）。
    search_history: Vec<String>,
    /// 历史导航当前下标（None = 未进入历史）。
    search_history_idx: Option<usize>,
    /// 进入历史前的原始输入（下翻到头时还原）。
    search_history_draft: Option<String>,
    /// 替换前的文档长度快照（作用域端点差值校正用）。
    pre_edit_len: usize,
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
    /// 关窗流程中等待依次另存为剩余无路径脏标签。
    pending_window_close_after_save: bool,
    /// 自动保存防抖代次：每次编辑 +1，只有最新代次的定时器生效。
    save_generation: u64,
    /// 第一处未保存的编辑（或上一次自动保存）的时刻：自动保存最长只推后这么久。
    dirty_since: Option<std::time::Instant>,
    /// 侧栏「历史」页：当前文档的本地历史（最新在前），以及它们属于哪个文档。
    history_entries: Vec<HistoryEntry>,
    history_doc: Option<PathBuf>,
    /// 侧栏里正在预览的历史版本。
    history_preview: Option<HistoryVersion>,
    /// 正在拖动缩放柄的图片：源偏移范围、拖拽起点与图片当时的显示尺寸。
    image_resize: Option<ImageResize>,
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
    /// `Ctrl+G` 跳转到行浮层是否展开。
    goto_line_open: bool,
    /// `Ctrl+G` 行号输入框。
    goto_line_input: Entity<TextInput>,
    /// `/` 斜杠命令浮层状态。
    slash_menu: Option<SlashMenuState>,
    /// 全局命令面板（F1 / Ctrl+Shift+Space）是否展开。
    command_palette: bool,
    /// 全局命令面板输入框。
    command_palette_input: Entity<TextInput>,
    /// 全局命令面板候选高亮索引。
    command_palette_selected: usize,
    /// 通过无窗口回调（如 TextInputSubmitted）关闭浮层后，下一帧渲染归还编辑器焦点。
    pending_focus_editor: bool,
    /// AI 自定义指令弹窗开关。
    ai_prompt_open: bool,
    /// AI 自定义指令输入框。
    ai_prompt_input: Entity<TextInput>,
    /// 导出配置弹窗是否展开。
    export_dialog_open: bool,
    /// 导出配置参数状态。
    export_dialog_state: ExportDialogState,
    /// HTML 导出附加自定义 CSS 输入框。
    html_custom_css_input: Entity<TextInput>,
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

/// Mermaid 图的缓存键：`(源码, 暗色)`。
pub(super) type DiagramKey = (String, bool);

/// Mermaid 图的光栅化结果；`Err` 是可以直接显示给用户的错误说明。
pub(super) type DiagramOutcome = Result<(Arc<gpui::RenderImage>, u32, u32), String>;

/// Mermaid 图缓存：`(源码, 暗色) → 光栅图或错误说明`。
pub(super) type DiagramCache = HashMap<DiagramKey, DiagramOutcome>;

/// 渲染态缓存条目：(块 revision, 起止偏移, 内容)。起止偏移参与校验：
/// 块仅平移时偏移变化 → 未命中 → 可视时重解析，保证缓存 Sound。
#[derive(Debug, Clone)]
struct RenderedEntry {
    revision: u64,
    start: usize,
    end: usize,
    /// 文档级定义索引指纹（见 `nmd_core::defs::DocDefs::render_sig`）。
    /// 新增/删除一行 `[ref]: url` 或脚注定义会改变行内渲染结果，但**不会**
    /// 改变引用块的 revision——键必须带上它，否则读到过期缓存。
    defs_sig: u64,
    rendered: RenderedInline,
}

/// 代码块高亮缓存键：(起止偏移, revision, 暗色)。
type CodeRunsKey = (usize, usize, u64, bool);

/// 帧耗时统计（F12 overlay）。
#[derive(Debug, Default, Clone, Copy)]
struct Perf {
    show: bool,
    /// 编辑区已完成排版的帧序号（自动测量用来确认窗口确实在重绘）。
    frame: u64,
    /// `render()` 里派生缓存同步（编辑日志 → 视觉行数 → 行高表 → 大纲）的耗时。
    render_us: f64,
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
    footnote_boxes: Vec<FootnoteHitBox>,
    footnote_back_boxes: Vec<FootnoteBackHitBox>,
    /// 目录块各行的命中区（点击跳到对应标题）。
    toc_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
    /// 本帧画出的代码块内行号（无窗口测试据此核对行号是否按围栏跳过）。
    code_numbers: Vec<crate::block_prototype::editor_element::CodeLineNumber>,
}

#[cfg(test)]
impl BlockPrototype {
    /// 本帧画出的代码块内行号个数。
    pub(super) fn painted_code_lines(&self) -> usize {
        self.hit_test.borrow().code_numbers.len()
    }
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
    /// 目录块各行的命中区（点击跳到对应标题）。
    toc_boxes: Vec<(gpui::Bounds<Pixels>, usize)>,
}

impl BlockPrototype {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let query_input = cx.new(|cx| TextInput::new("查找…", cx));
        let replace_input = cx.new(|cx| TextInput::new("替换为…", cx));
        let workspace_filter_input = cx.new(|cx| TextInput::new("筛选工作区文件…", cx));
        let workspace_search_input = cx.new(|cx| TextInput::new("搜索工作区正文…", cx));
        let workspace_replace_input = cx.new(|cx| TextInput::new("替换为…", cx));
        let tags_filter_input = cx.new(|cx| TextInput::new("过滤标签…", cx));
        let quick_open_input = cx.new(|cx| TextInput::new("输入文件名快速切换…", cx));
        let goto_line_input = cx.new(|cx| TextInput::new("行号（如 42）…", cx));
        let command_palette_input = cx.new(|cx| TextInput::new("搜索命令或快捷键…", cx));
        let ai_prompt_input = cx
            .new(|cx| TextInput::new("输入指令（如：转为 LaTeX 公式 / 整理成表格 / 英译中）…", cx));
        let html_custom_css_input =
            cx.new(|cx| TextInput::new("自定义 CSS（可选，如 body { font-size: 18px; }）", cx));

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

        // 替换词改动后，之前算好的方案作废
        cx.subscribe(
            &workspace_replace_input,
            |this, _, _: &TextInputChanged, cx| {
                this.workspace_replace_plan = None;
                this.workspace_replace_note = None;
                cx.notify();
            },
        )
        .detach();

        // 替换词输入框里按回车等同于点「全部替换」
        cx.subscribe(
            &workspace_replace_input,
            |this, _, _: &TextInputSubmitted, cx| this.plan_workspace_replace(cx),
        )
        .detach();

        cx.subscribe(&tags_filter_input, |_, _, _: &TextInputChanged, cx| {
            cx.notify();
        })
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

        cx.subscribe(&goto_line_input, |this, _, _: &TextInputSubmitted, cx| {
            this.submit_goto_line_no_window(cx);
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
            diagram_cache: RefCell::new(HashMap::new()),
            diagram_loading: RefCell::new(HashSet::new()),
            math_renderer: None,
            math_cache: HashMap::new(),
            math_loading: RefCell::new(HashSet::new()),
            image_version: 0,
            code_runs_cache: RefCell::new(HashMap::new()),
            active_spans_cache: RefCell::new(None),
            table_layout_cache: RefCell::new(HashMap::new()),
            outline_texts: RefCell::new(Vec::new()),
            line_heights: Vec::new(),
            line_prefix: vec![0.0],
            block_spans: Vec::new(),
            heights_sig: (u64::MAX, 0.0, 0, 0.0, None, false, u64::MAX, 0, 0, 0), // 首帧强制重建
            total_height: 0.0,
            visual_counts: Vec::new(),
            preview_counts: Vec::new(),
            counts_gen: 0,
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
            active_table_anchor: Cell::new(None),
            perf: Cell::new(Perf::default()),
            outline: Vec::new(),
            outline_epoch: u64::MAX,
            preview_heights: Vec::new(),
            preview_prefix: vec![0.0],
            preview_total: 0.0,
            preview_spans: Vec::new(),
            preview_sig: (u64::MAX, 0.0, 0, 0.0, u64::MAX, 0, 0, 0),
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
            ai_generation: 0,
            workspace_filter_input,
            workspace_search_input,
            workspace_search_case: false,
            workspace_search_whole_word: false,
            workspace_search_regex: false,
            workspace_search_limited: false,
            workspace_index: std::sync::Arc::new(std::sync::Mutex::new(
                crate::workspace_index::WorkspaceIndex::default(),
            )),
            tag_index: Vec::new(),
            selected_tag: None,
            tags_filter_input,
            tag_index_gen: 0,
            workspace_search_hits: Vec::new(),
            workspace_search_gen: 0,
            workspace_replace_input,
            workspace_replace_open: false,
            workspace_replace_plan: None,
            workspace_replace_note: None,
            workspace_replace_local: (0, 0),
            backlinks: Vec::new(),
            backlinks_gen: 0,
            collapsed_outline_headings: HashSet::new(),
            fold_version: 0,
            wiki_menu: None,
            pending_jump_offset: None,
            pending_anchor: None,
            closed_tabs: Vec::new(),
            tab_drag: None,
            settings: UiSettings::default(),
            preview_mode: false,
            source_mode: false,
            search_open: false,
            search_case_sensitive: true,
            search_whole_word: false,
            search_regex: false,
            search_preserve_case: false,
            search_scope: None,
            search_history: Vec::new(),
            search_history_idx: None,
            search_history_draft: None,
            pre_edit_len: 0,
            query_input,
            replace_input,
            matches: Vec::new(),
            match_index: 0,
            dirty: false,
            disk_mtime: None,
            external_modified: false,
            pending_close: None,
            allow_window_close: false,
            pending_window_close_after_save: false,
            save_generation: 0,
            dirty_since: None,
            history_entries: Vec::new(),
            history_doc: None,
            history_preview: None,
            image_resize: None,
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
            goto_line_open: false,
            goto_line_input,
            slash_menu: None,
            command_palette: false,
            command_palette_input,
            command_palette_selected: 0,
            pending_focus_editor: false,
            ai_prompt_open: false,
            ai_prompt_input,
            export_dialog_open: false,
            export_dialog_state: ExportDialogState::default(),
            html_custom_css_input,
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

    /// 当前 AI 请求代号（发起新请求时递增；后台回调比对以丢弃过期事件）。
    pub fn ai_generation(&self) -> u64 {
        self.ai_generation
    }

    /// 打开/新建/恢复：整体替换文档。
    pub fn set_document(
        &mut self,
        path: Option<&std::path::Path>,
        content: &str,
        cx: &mut Context<Self>,
    ) {
        self.ai_cancel.store(true, Ordering::Relaxed);
        // 换行归一（跨平台适配 §3.2）：内存统一 LF，写盘时按文件现状还原
        let content = &nmd_core::normalize_to_lf(content);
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
        *self.active_spans_cache.borrow_mut() = None;
        self.table_layout_cache.borrow_mut().clear();
        // 换文档后所有块的修订都从 0 重新计起，旧文本缓存不能再命中
        self.outline_texts.borrow_mut().clear();
        self.image_cache.clear();
        self.image_loading.borrow_mut().clear();
        self.diagram_cache.borrow_mut().clear();
        self.diagram_loading.borrow_mut().clear();
        self.image_version += 1;
        self.fold_version += 1;
        self.heights_sig = (u64::MAX, 0.0, 0, 0.0, None, false, u64::MAX, 0, 0, 0);
        self.preview_sig = (u64::MAX, 0.0, 0, 0.0, u64::MAX, 0, 0, 0);
        self.visual_counts.clear();
        self.preview_counts.clear();
        self.counts_sig = (0.0, self.settings_gen);
        self.preview_counts_sig = (0.0, self.settings_gen);
        self.outline_epoch = u64::MAX;
        self.collapsed_outline_headings.clear();
        self.search_scope = None;
        self.search_history_idx = None;
        self.search_history_draft = None;
        self.pre_edit_len = 0;
        self.wiki_menu = None;
        self.active_table_anchor.set(None);
        self.hit_test.borrow_mut().entries.clear();
        self.hit_test.borrow_mut().task_boxes.clear();
        self.hit_test.borrow_mut().table_cells.clear();
        self.hit_test.borrow_mut().toc_boxes.clear();
        self.preview_hit_test.borrow_mut().preview_entries.clear();
        self.dirty = false;
        self.dirty_since = None;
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
        // `[[笔记#小节]]`：文档装载后按 slug 定位到对应标题
        if let Some((target_path, slug)) = self.pending_anchor.take()
            && self.path.as_deref() == Some(target_path.as_path())
        {
            if let Some(offset) = self.heading_offset_for_slug(&slug) {
                self.sel = Selection::collapsed(offset.min(self.doc.len_bytes()));
                self.sync_col();
                self.scroll_caret = true;
                self.scroll_caret_align_top = true;
            } else {
                let msg = format!("目标笔记中未找到标题：{slug}");
                self.note = Some(msg);
            }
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
        if self.sidebar_tab == SidebarTab::History {
            self.refresh_history(cx);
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

    /// 行高表同步（脏检测：edit_epoch/字号/图片版本/宽度/设置/折叠/主题前景色任一变化 →
    /// O(行数) 纯算术重建；request_layout 直读 total，不再逐行求和）。
    fn sync_heights(&mut self, base_size: f32, math_fg: u32) {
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
            self.fold_version,
            math_fg,
            self.counts_gen,
        );
        if sig == self.heights_sig && self.line_heights.len() == self.doc.line_count() {
            return;
        }
        let doc_dir = self
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let active_line = Some(
            self.doc
                .line_of(self.sel.head.min(self.doc.len_bytes().saturating_sub(1))),
        );
        let hidden_lines =
            fold_hidden_lines(&self.doc, &self.collapsed_outline_headings, active_line);
        let table = rebuild_heights(
            &self.doc,
            &self.visual_counts,
            &self.image_cache,
            &self.math_cache,
            &self.table_layout_cache,
            &self.diagram_cache.borrow(),
            doc_dir.as_deref(),
            base_size,
            self.editor_width,
            active_block,
            !all_source,
            self.settings.line_height,
            &hidden_lines,
            math_fg,
        );
        self.line_heights = table.heights;
        self.line_prefix = table.prefix;
        self.block_spans = table.spans;
        self.total_height = table.total;
        self.heights_sig = sig;
    }

    /// 预览面板行高表（图片缩放宽度与编辑区不同 → 独立表）。
    fn sync_preview_heights(&mut self, base_size: f32, width: f32, math_fg: u32) {
        let sig = (
            self.doc.edit_epoch(),
            base_size,
            self.image_version,
            width,
            self.settings_gen,
            self.fold_version,
            math_fg,
            self.counts_gen,
        );
        if sig == self.preview_sig && self.preview_heights.len() == self.doc.line_count() {
            return;
        }
        let doc_dir = self
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        let active_line = Some(
            self.doc
                .line_of(self.sel.head.min(self.doc.len_bytes().saturating_sub(1))),
        );
        let hidden_lines =
            fold_hidden_lines(&self.doc, &self.collapsed_outline_headings, active_line);
        let table = rebuild_heights(
            &self.doc,
            &self.preview_counts,
            &self.image_cache,
            &self.math_cache,
            &self.table_layout_cache,
            &self.diagram_cache.borrow(),
            doc_dir.as_deref(),
            base_size,
            width,
            None,
            true,
            self.settings.line_height,
            &hidden_lines,
            math_fg,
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
        self.dirty_since = None;
        cx.notify();
    }

    /// 切换标题节的正文折叠（大纲面板树折叠与 Alt+Click 共用同一状态；
    /// 光标进入折叠区时由 `fold_hidden_lines` 自动排除实现"进入即展开"）。
    pub fn toggle_fold(&mut self, block_start: usize, cx: &mut Context<Self>) {
        if !self.collapsed_outline_headings.remove(&block_start) {
            self.collapsed_outline_headings.insert(block_start);
        }
        self.fold_version += 1;
        cx.notify();
    }

    /// app 层启动时回灌持久化的查询历史。
    pub fn set_search_history(&mut self, history: Vec<String>) {
        self.search_history = history;
        self.search_history_idx = None;
        self.search_history_draft = None;
    }

    /// 保存并迁移临时图片资源后更新路径与文档正文。
    ///
    /// 迁移只把正文里的临时路径改写成 `assets/` 相对路径，撤销栈按同一规则同步
    /// （[`History::remap`]），光标跟着改写处平移，所以保存不必丢掉撤销历史。
    /// 改写规则与正文对不上（理论上不该发生）时退回清空撤销栈。
    pub fn apply_saved_migration(
        &mut self,
        path: std::path::PathBuf,
        content: &str,
        rewrites: &Rewrites,
        cx: &mut Context<Self>,
    ) {
        if self.content() != content {
            let (head, anchor) = (
                rewrites.shift(self.sel.head),
                rewrites.shift(self.sel.anchor),
            );
            let mut history = std::mem::take(&mut self.history);
            if rewrites.apply_to(&self.doc.to_markdown()) != content
                || !history.remap(&self.doc, rewrites)
            {
                history = History::new();
            }
            self.set_document(Some(&path), content, cx);
            self.history = history.clone();
            let limit = self.doc.len_bytes();
            let (head, anchor) = (head.min(limit), anchor.min(limit));
            self.sel = Selection { head, anchor };
            if !self.tabs.is_empty() {
                let slot = self.active_tab.min(self.tabs.len() - 1);
                self.tabs[slot].cursor = head;
                self.tabs[slot].history = history;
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
        self.dirty_since = None;
        // 刚写盘：索引里的旧内容必须失效（否则搜索仍看到保存前的版本）
        if let Some(path) = self.path.clone()
            && let Ok(mut index) = self.workspace_index.lock()
        {
            index.invalidate(&path);
        }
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
        // 内存里的内容就要被放弃：先留一份底，之后还能从「历史」里找回来
        if self.doc.to_markdown() != nmd_core::normalize_to_lf(content) {
            cx.emit(EditorEvent::HistoryKeep {
                path: path.to_path_buf(),
                content: self.doc.to_markdown(),
                source: SnapshotSource::Reload,
            });
        }
        // 外部改动已落盘：让索引重读该文件
        if let Ok(mut index) = self.workspace_index.lock() {
            index.invalidate(path);
        }
        self.set_document(Some(path), content, cx);
        let len = self.doc.len_bytes();
        self.sel = Selection::collapsed(cursor.min(len));
        self.sync_col();
        self.set_note(Some("已从磁盘重新加载".into()), cx);
    }

    /// 最近一帧的序号与四段耗时：`(帧序号, render, request_layout, prepaint, paint)`，
    /// 耗时单位为微秒。`render` 是 `render()` 里派生缓存同步（行高表重建）的时间，
    /// 只看编辑区三段会漏掉它。供自动测量（`NMD_PERF_PROBE`）读取，正常使用不受影响。
    pub fn perf_frame(&self) -> (u64, f64, f64, f64, f64) {
        let perf = self.perf.get();
        (
            perf.frame,
            perf.render_us,
            perf.layout_us,
            perf.prepaint_us,
            perf.paint_us,
        )
    }

    /// 请求编辑区重绘，不改动任何状态。供自动测量确认窗口确实在绘制：
    /// 被完全遮挡的窗口不会重绘，帧序号不会前进。
    pub fn request_editor_repaint(&self, window: &mut Window) {
        window.refresh();
    }

    /// 把编辑区滚动到纵向偏移 `y`（内容坐标，像素）并请求重绘。供自动测量使用。
    pub fn scroll_editor_to(&mut self, y: f32, cx: &mut Context<Self>) {
        self.scroll_handle
            .set_offset(point(px(0.), px(-y.max(0.0))));
        cx.notify();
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
    /// 一直有编辑时也不会无限期推后：从第一处未保存的编辑算起最多等
    /// [`AUTOSAVE_MAX_WAIT`]（见 [`autosave_wait`]）。
    fn schedule_autosave(&mut self, cx: &mut Context<Self>) {
        self.dirty = true;
        self.save_generation += 1;
        let delay_ms = self.settings.autosave_delay_ms;
        if delay_ms == 0 {
            return;
        }
        // 用执行器的时钟而不是 `Instant::now()`：测试里它跟着模拟时钟走
        let now = cx.background_executor().now();
        let since = *self.dirty_since.get_or_insert(now);
        let wait = autosave_wait(
            now.saturating_duration_since(since),
            std::time::Duration::from_millis(delay_ms),
        );
        let generation = self.save_generation;
        cx.spawn(async move |view, cx| {
            cx.background_executor().timer(wait).await;
            view.update(cx, |view, cx| {
                // 期间又有编辑 → 本代次作废，由最新代次的定时器接管
                if view.save_generation == generation {
                    view.dirty = true;
                    view.save_generation += 1; // 防止重复触发
                    // 最长等待从这次自动保存重新算起：未命名文档只写恢复快照、仍是「脏」的，
                    // 不能每敲一下就再写一遍
                    view.dirty_since = Some(cx.background_executor().now());
                    cx.emit(EditorEvent::AutosaveDue);
                }
            })
            .ok();
        })
        .detach();
    }

    fn sync_input_themes(&self, cx: &mut Context<Self>) {
        // 多主题注册表：按设置的主题 id + 当前系统外观解析完整主题注入输入框
        let theme = crate::theme::theme_for_settings(&self.settings, cx.window_appearance());
        self.query_input.update(cx, |i, cx| i.set_theme(theme, cx));
        self.replace_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.workspace_filter_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.workspace_search_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.workspace_replace_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.rename_input.update(cx, |i, cx| i.set_theme(theme, cx));
        self.quick_open_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.command_palette_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
        self.ai_prompt_input
            .update(cx, |i, cx| i.set_theme(theme, cx));
    }

    /// 应用设置（设置窗口调用；即时生效并通知持久化）。
    pub fn apply_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        crate::locale::set_language(settings.language);
        self.settings = settings;
        self.settings_gen += 1;
        self.sync_input_themes(cx);
        cx.emit(EditorEvent::SettingsChanged);
        cx.notify();
    }

    pub fn set_settings(&mut self, settings: UiSettings, cx: &mut Context<Self>) {
        crate::locale::set_language(settings.language);
        self.settings = settings;
        self.settings_gen += 1;
        self.sync_input_themes(cx);
        cx.notify();
    }

    pub fn settings(&self) -> &UiSettings {
        &self.settings
    }

    /// 大纲条目：标题层级、文本（剥离 ATX # 与 Setext 底线）、块起始偏移。
    pub(super) fn outline_entries(&self) -> Vec<(u8, String, usize)> {
        // 标题偏移随每次编辑平移，条目每次重算；文本按「块修订 + 块长」复用，
        // 没被改动的标题不重新取文本（取文本要按块切 rope，标题多时是笔帧内开销）
        let mut out = Vec::new();
        let mut texts: Vec<(u64, usize, String)> = Vec::new();
        let mut cached = self.outline_texts.borrow_mut();
        for (index, block) in self.doc.blocks().iter().enumerate() {
            if let BlockKind::Heading { level } = &block.kind {
                let revision = self.doc.block_revision(index);
                let len = block.end - block.start;
                let text = match cached.get(out.len()) {
                    Some(&(rev, text_len, ref text)) if rev == revision && text_len == len => {
                        text.clone()
                    }
                    _ => heading_text(&self.doc.block_text(index)),
                };
                out.push((*level, text.clone(), block.start));
                texts.push((revision, len, text));
            }
        }
        *cached = texts;
        out
    }

    /// 按锚点 slug 查标题块的起始偏移（文档内 `[文本](#小节)` 跳转用）。
    ///
    /// slug 与重复标题序号都走 `nmd_core::slug`，与导出层（HTML 的 `id`、
    /// PDF 的 typst label）保持完全一致，避免「编辑器能跳、导出件跳不到」。
    pub fn heading_offset_for_slug(&self, slug: &str) -> Option<usize> {
        let target = slug.trim();
        if target.is_empty() {
            return None;
        }
        let mut used = HashMap::new();
        for (_, text, start) in self.outline_entries() {
            if nmd_core::slug::assign_unique_slug(&text, &mut used) == target {
                return Some(start);
            }
        }
        None
    }
}

mod actions;
mod ai_bridge;
mod editor_element;
/// 供界面测试读取菜单文案的翻译结果。
#[cfg(test)]
pub(crate) fn menu_i18n_for_test(zh: &'static str) -> &'static str {
    menu_i18n::menu_en(zh)
}

#[cfg(test)]
mod headless_tests;
mod history_panel;
mod ime;
mod interaction;
mod layout;
mod menu;
mod menu_i18n;
mod overlays;
mod palette;
mod panels;
mod preview;
mod render_helpers;
mod search_ui;
mod tabs_workspace;
mod view;
mod workspace_replace;

pub use editor_element::block_vertical_margins;
#[cfg(test)]
use editor_element::line_visual_count;
use editor_element::{
    BlocksElement, PreparedTableCell, RenderedBlock, RenderedRowInfo, TableRowPaint,
    build_rendered_block, decode_image_bytes, end_visible_line, first_visible_line,
    fold_hidden_lines, line_visual_count_with_code_wrap, mermaid_source, rebuild_heights,
    row_count_drives_height, wrapped_row_count,
};
use history_panel::{HistoryPanel, history_view};
use layout::{
    LIST_DEPTH_STEP, TASK_BOX_LEFT, TASK_BOX_SIZE, block_indent, code_gutter_width,
    definition_line, extract_math_formula, footnote_number_for, image_block_display_height,
    is_fence_line, item_prefix, quote_depth_of_line, spans_for_line,
};
use menu::{MenuBarState, render_context_menu, render_menu_button};
use palette::{
    ExportDialogState, ExportFormat, PaletteCommand, SlashItem, filter_palette_commands,
    filter_slash_items, render_ai_prompt_modal, render_code_lang_picker, render_command_palette,
    render_export_dialog, render_goto_line_dialog, render_image_lightbox, render_slash_menu,
    render_wiki_menu, slash_snippet,
};
pub use panels::scan_markdown_files;
use panels::{WorkspaceReplaceControls, search_bar, sidebar_drawer, tabs_bar};
use preview::{PreviewPane, resolve_image_url, split_table_cells, table_alignments};
use render_helpers::{
    CodeCopyBadge, FootnoteBackHitBox, FootnoteHitBox, ImageHitBox, MathHitBox, MathPreviewCard,
    PaintedImage, TocRowPaint, apply_mark_underline, block_font_size, build_code_block_card,
    build_list_container_quads, build_math_block_card, build_math_preview_card,
    build_quote_card_for_block, build_thematic_break_quads, cached_table_layout,
    caret_color_for_offset, centered_band_for_glyphs, centered_line_band, ensure_italic_fallback,
    hidden_line_entry, highlight_code_block, image_handle_bounds, line_visual, math_cache_key,
    math_font_tenths, paint_clipped_entry, paint_clipped_entry_opt, paint_code_copy_badge,
    paint_code_copy_badge_with_lang, paint_images, paint_math_preview_card, paint_table_row,
    paint_task_checkmarks, paint_toc_rows, place_footnote_refs, place_inline_images,
    place_inline_math_images, prepaint_image_block, prepaint_math_block_line, prepaint_table_row,
    prepare_rendered_line_with_inline_math, runs_from_spans, shape_ghost_line, shape_toc_rows,
    spawn_diagram_requests, spawn_image_requests, spawn_math_requests, store_code_cache_updates,
    theme_of_window, toc_row_count,
};

/// 按滚动比例将一侧面板滚动位置映射为另一侧面板目标偏移（`max_*` 为正滚动范围）。
fn sync_scroll_offset(changed_offset: f32, max_a: f32, max_b: f32) -> f32 {
    if max_a <= 1.0 || max_b <= 1.0 {
        return 0.0;
    }
    let ratio = (-changed_offset / max_a).clamp(0.0, 1.0);
    -ratio * max_b
}

/// 在一个文件的文本里收集工作区搜索命中（每行最多一条，按行号升序）。
///
/// 匹配语义复用 `nmd_engine::find_all_in_text`——与文档内 `Ctrl+F` 完全一致
/// （大小写 / 全词 / 正则），避免「同一关键词文档内搜得到、工作区搜不到」。
fn collect_search_hits(
    path: &Path,
    text: &str,
    query: &str,
    opts: &nmd_engine::SearchOptions,
    limit: usize,
    out: &mut Vec<WorkspaceSearchHit>,
) {
    if query.is_empty() || out.len() >= limit {
        return;
    }
    let matches = nmd_engine::find_all_in_text(text, query, opts);
    if matches.is_empty() {
        return;
    }
    // 行首偏移表：把命中偏移折成行号（二分）
    let mut line_starts = vec![0usize];
    for (idx, ch) in text.char_indices() {
        if ch == '\n' {
            line_starts.push(idx + 1);
        }
    }
    let mut last_line: Option<usize> = None;
    for m in matches {
        if out.len() >= limit {
            return;
        }
        let line = line_starts
            .partition_point(|&start| start <= m.start)
            .saturating_sub(1);
        // 同一行只报第一次命中，避免一行里 20 个词撑满列表
        if last_line == Some(line) {
            continue;
        }
        last_line = Some(line);
        let line_start = line_starts[line];
        let line_end = text[line_start..]
            .find('\n')
            .map_or(text.len(), |pos| line_start + pos);
        let raw_line = &text[line_start..line_end];
        let preview = raw_line.trim().chars().take(100).collect::<String>();
        out.push(WorkspaceSearchHit {
            path: path.to_path_buf(),
            line,
            preview: if preview.is_empty() {
                "(空行)".into()
            } else {
                preview
            },
            offset: line_start,
        });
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

/// `Ctrl+G` 输入解析：`"42"` → `(42, None)`，`"42:8"` → `(42, Some(8))`。
///
/// 行、列都是 1 起（用户直觉）；非法输入返回 `None`，由调用方给提示。
pub fn parse_goto_line_input(raw: &str) -> Option<(usize, Option<usize>)> {
    let text = raw.trim();
    if text.is_empty() {
        return None;
    }
    let (line_part, col_part) = match text.split_once(':') {
        Some((l, c)) => (l.trim(), Some(c.trim())),
        None => (text, None),
    };
    let line = line_part.parse::<usize>().ok().filter(|n| *n > 0)?;
    let col = match col_part {
        Some(c) => Some(c.parse::<usize>().ok().filter(|n| *n > 0)?),
        None => None,
    };
    Some((line, col))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_goto_line_accepts_line_and_line_col() {
        assert_eq!(parse_goto_line_input("42"), Some((42, None)));
        assert_eq!(parse_goto_line_input("  7 "), Some((7, None)));
        assert_eq!(parse_goto_line_input("42:8"), Some((42, Some(8))));
        assert_eq!(parse_goto_line_input("1:1"), Some((1, Some(1))));
    }

    #[test]
    fn parse_goto_line_rejects_invalid_input() {
        assert_eq!(parse_goto_line_input(""), None);
        assert_eq!(parse_goto_line_input("   "), None);
        assert_eq!(parse_goto_line_input("abc"), None);
        assert_eq!(parse_goto_line_input("0"), None, "行号从 1 起");
        assert_eq!(parse_goto_line_input("0:5"), None);
        assert_eq!(parse_goto_line_input("5:0"), None, "列号从 1 起");
        assert_eq!(parse_goto_line_input("5:x"), None);
        assert_eq!(parse_goto_line_input("-3"), None);
    }

    #[test]
    fn zoom_bounds_and_step_are_documented_contract() {
        // 与设置窗口的 clamp 区间一致（12..=28），Ctrl+= / Ctrl+- 单步 1px
        let mut size = 18.0f32;
        size = (size + 1.0).clamp(12.0, 28.0);
        assert_eq!(size, 19.0);
        let mut size = 28.0f32;
        size = (size + 1.0).clamp(12.0, 28.0);
        assert_eq!(size, 28.0, "不得超出设置窗口允许的最大字号");
        let mut size = 12.0f32;
        size = (size - 1.0).clamp(12.0, 28.0);
        assert_eq!(size, 12.0, "不得低于设置窗口允许的最小字号");
    }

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
        assert_ne!(SubMenuCategory::Table, SubMenuCategory::Insert);
        assert_ne!(SubMenuCategory::Heading, SubMenuCategory::Ai);
        let cat = SubMenuCategory::Table;
        assert_eq!(cat, SubMenuCategory::Table);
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
            layout::detect_callout_kind("> [!TIP]\n> helpful hint"),
            Some(layout::CalloutKind::Tip)
        );
        assert_eq!(
            layout::detect_callout_kind("> [!warning] Watch out"),
            Some(layout::CalloutKind::Warning)
        );
        assert_eq!(layout::detect_callout_kind("> plain quote"), None);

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
    fn anchor_slug_lookup_matches_export_slugs() {
        // 与导出层共用 nmd_core::slug，保证锚点 id 一致
        let md = "# 快速开始\n\n## 安装 步骤\n\n正文\n\n## 快速开始\n\n重复标题\n";
        // 标题块偏移
        let first = md.find("# 快速开始").unwrap();
        let second = md.find("## 快速开始").unwrap();
        assert!(first < second);
        // 用 slugify + 序号语义直接断言
        assert_eq!(nmd_core::slug::slugify_heading("快速开始"), "快速开始");
        assert_eq!(nmd_core::slug::slugify_heading("安装 步骤"), "安装-步骤");
        assert!(first < second);
        // heading_offset_for_slug 需要 BlockPrototype 实例，这里用等价逻辑校验
        let mut used = std::collections::HashMap::new();
        let slugs: Vec<String> = ["快速开始", "安装 步骤", "快速开始"]
            .iter()
            .map(|t| nmd_core::slug::assign_unique_slug(t, &mut used))
            .collect();
        assert_eq!(slugs, vec!["快速开始", "安装-步骤", "快速开始-2"]);
    }

    #[test]
    fn test_fold_hidden_lines_and_rebuild() {
        let md = "# 标题\n\n第一节正文\n\n## 子节\n\n子节正文\n\n## 另一节\n\n另一节正文\n### 深层\n深层正文";
        let doc = Document::from_markdown(md);
        let h1 = doc
            .blocks()
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 1 }))
            .unwrap()
            .start;
        let line_of = |needle: &str| doc.line_of(md.find(needle).unwrap());
        let sub = md.find("子节正文").unwrap();

        // 折叠 H1：隐藏其后所有行（从标题行的下一行起，到文末）
        let hidden = fold_hidden_lines(&doc, &HashSet::from([h1]), None);
        assert!(hidden.contains(&line_of("第一节正文")));
        assert!(hidden.contains(&line_of("子节正文")));
        assert_eq!(hidden.len(), doc.line_count() - 1);

        // 折叠 H2"子节"：隐藏到下一个 H2 之前
        let h2 = doc
            .blocks()
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 2 }) && b.start > sub)
            .map(|b| b.start)
            .unwrap_or(0);
        let h2_child = doc
            .blocks()
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 2 }) && b.start < sub)
            .unwrap()
            .start;
        let hidden = fold_hidden_lines(&doc, &HashSet::from([h2_child]), None);
        assert!(hidden.contains(&line_of("子节正文")));
        assert!(!hidden.contains(&line_of("另一节正文")));

        // 光标在折叠区内 → 该节不隐藏（进入即展开）
        let active = Some(line_of("子节正文"));
        let hidden = fold_hidden_lines(&doc, &HashSet::from([h2_child, h2]), active);
        assert!(!hidden.contains(&line_of("子节正文")));

        // 折叠接通行高表：隐藏行高度归零、前缀和坍缩、总高变小
        let counts = vec![1u32; doc.line_count()];
        let imgs = ImageCache::new();
        let maths = MathCache::new();
        let mut full = rebuild_heights(
            &doc,
            &counts,
            &imgs,
            &maths,
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            18.0,
            800.0,
            None,
            true,
            1.45,
            &HashSet::new(),
            0xcdd6f4,
        );
        let folded = rebuild_heights(
            &doc,
            &counts,
            &imgs,
            &maths,
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            18.0,
            800.0,
            None,
            true,
            1.45,
            &fold_hidden_lines(&doc, &HashSet::from([h1]), None),
            0xcdd6f4,
        );
        assert!(folded.total < full.total);
        assert_eq!(folded.heights[line_of("第一节正文")], 0.0);
        assert!(full.total > 0.0);
        let _ = &mut full;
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
            &doc,
            &counts,
            &imgs,
            &maths,
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            18.0,
            800.0,
            None,
            true,
            1.45,
            &HashSet::new(),
            0xcdd6f4,
        );
        assert_eq!(wysiwyg.heights.len(), doc.line_count());
        assert_eq!(wysiwyg.prefix.len(), doc.line_count() + 1);
        assert_eq!(wysiwyg.heights[4], 0.0, "闭合围栏行应被折叠");

        // 纯源码模式（hide_code_fences = false）所有围栏行均保留高度
        let source = rebuild_heights(
            &doc,
            &counts,
            &imgs,
            &maths,
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            18.0,
            800.0,
            None,
            false,
            1.45,
            &HashSet::new(),
            0xcdd6f4,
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
        let rb = build_rendered_block(
            0,
            &rendered.text,
            &rendered.spans,
            &rendered.inline_maths,
            &rendered.inline_images,
            &rendered.footnote_refs,
        );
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
    fn workspace_search_honours_whole_word_and_regex() {
        let text = "dog1 dog2 猫dog 狗\n另一行 dog\n";
        let whole = |q: &str, opts: nmd_engine::SearchOptions| {
            let mut hits = Vec::new();
            collect_search_hits(Path::new("a.md"), text, q, &opts, 50, &mut hits);
            hits
        };
        // 全词：`dog` 只命中独立单词，不命中 dog1/dog2/猫dog
        let ww = whole(
            "dog",
            nmd_engine::SearchOptions {
                whole_word: true,
                ..Default::default()
            },
        );
        assert_eq!(ww.len(), 1, "只剩第 2 行的独立 dog");
        assert_eq!(ww[0].line, 1);

        // 正则：`dog\d` 命中 dog1/dog2
        let re = whole(
            r"dog\d",
            nmd_engine::SearchOptions {
                use_regex: true,
                ..Default::default()
            },
        );
        assert_eq!(re.len(), 1, "同一行只报一条");
        assert_eq!(re[0].line, 0);
    }

    #[test]
    fn workspace_search_reports_line_offset_for_jump() {
        let text = "第一行\n第二行有 needle\n第三行\n";
        let mut hits = Vec::new();
        collect_search_hits(
            Path::new("a.md"),
            text,
            "needle",
            &nmd_engine::SearchOptions::default(),
            10,
            &mut hits,
        );
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].line, 1);
        assert_eq!(
            hits[0].offset,
            text.find("第二行").unwrap(),
            "偏移应指向行首，便于打开后正确定位"
        );
    }

    #[test]
    fn workspace_search_respects_limit() {
        let text = (0..10)
            .map(|i| format!("line {i} match\n"))
            .collect::<String>();
        let mut hits = Vec::new();
        collect_search_hits(
            Path::new("a.md"),
            &text,
            "match",
            &nmd_engine::SearchOptions::default(),
            3,
            &mut hits,
        );
        assert_eq!(hits.len(), 3, "必须遵守上限");
    }

    #[test]
    fn test_workspace_search_and_backlinks() {
        let mut hits = Vec::new();
        collect_search_hits(
            Path::new("notes/a.md"),
            "# 标题\n这是 NextMD 笔记\n另一行 nextmd 测试",
            "NextMD",
            &nmd_engine::SearchOptions {
                case_sensitive: false,
                ..Default::default()
            },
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

    #[test]
    fn test_caret_color_and_hidden_line_entry_alignment() {
        let theme = crate::theme::theme_for_mode(
            crate::theme::ThemeMode::Dark,
            gpui::WindowAppearance::Dark,
        );
        let (spans, _) = parse_inline("前缀 $a+b$ 后缀");
        assert_eq!(
            caret_color_for_offset(&theme, false, &spans, 0),
            rgb(theme.blue)
        );
        assert_eq!(
            caret_color_for_offset(&theme, false, &spans, 8),
            rgb(theme.fg)
        );
        assert_eq!(caret_color_for_offset(&theme, true, &[], 0), rgb(theme.fg));

        let placeholder = hidden_line_entry(point(px(10.), px(20.)), px(400.), px(16.), 1.5);
        assert_eq!(placeholder.height, px(0.));
        assert!(placeholder.wrapped.is_none());
        assert!((placeholder.row_h - (16.0 * 1.5 + LINE_GAP)).abs() < 1e-4);

        let md = "```rust\nlet x = 1;\n```\n\n$$\nx^2\n$$";
        let doc = Document::from_markdown(md);
        let counts = vec![1u32; doc.line_count()];
        let math_block_idx = doc
            .blocks()
            .iter()
            .position(|b| matches!(b.kind, BlockKind::MathBlock))
            .expect("should have MathBlock");
        let table = rebuild_heights(
            &doc,
            &counts,
            &ImageCache::new(),
            &MathCache::new(),
            &RefCell::new(HashMap::new()),
            &HashMap::new(),
            None,
            18.0,
            800.0,
            Some(math_block_idx),
            true,
            1.45,
            &HashSet::new(),
            theme.fg,
        );
        assert_eq!(table.heights[2], 0.0, "前置代码块闭合围栏应为零高");
        assert!(
            table.heights[5] > 0.0,
            "活动公式块内容行应保留正行高以便绘制光标"
        );
        // 即使第 2 行为零高，为所有逻辑行保留占位条目后下标仍与行号 1:1 对齐
        assert_eq!(table.heights.len(), doc.line_count());
    }

    #[test]
    fn relative_display_path_strips_workspace_and_falls_back() {
        assert_eq!(
            tabs_workspace::relative_display_path(
                Path::new("/tmp/vault/sub/note.md"),
                Some(Path::new("/tmp/vault"))
            ),
            "sub/note.md"
        );
        assert_eq!(
            tabs_workspace::relative_display_path(
                Path::new("/other/place/readme.md"),
                Some(Path::new("/tmp/vault"))
            ),
            "readme.md"
        );
    }

    #[test]
    fn hit_line_gap_picks_nearest_line_never_jumps_to_bottom() {
        // 模拟存在块前 top_margin 死区（第 0 行 100..126，第 1 行因 24px top_margin 从 160..210，
        // 之后还有下方 overscan 行 2..10 直到 600）：点击隙缝 y=148 必须命中第 1 行，而非末行 10
        let entries = [
            (100.0, 26.0),
            (160.0, 50.0),
            (0.0, 0.0), // 零高隐藏行应跳过
            (220.0, 26.0),
            (550.0, 26.0),
        ];
        // 直接命中第 0 行
        assert_eq!(
            interaction::find_line_index_by_y(entries.iter().copied(), 110.0, LINE_GAP * 0.5),
            Some(0)
        );
        // 落入第 0 行底(126)与第 1 行顶(160)之间的 top_margin 死区，靠近第 1 行 → 返回 1（不跳末行 4）
        assert_eq!(
            interaction::find_line_index_by_y(entries.iter().copied(), 148.0, LINE_GAP * 0.5),
            Some(1)
        );
        // 落入第 0 行底下方偏上 → 返回 0
        assert_eq!(
            interaction::find_line_index_by_y(entries.iter().copied(), 138.0, LINE_GAP * 0.5),
            Some(0)
        );
        // 高于首行 → 返回首个有效行 0
        assert_eq!(
            interaction::find_line_index_by_y(entries.iter().copied(), 20.0, LINE_GAP * 0.5),
            Some(0)
        );
        // 真正低于末行 → 返回末个有效行 4
        assert_eq!(
            interaction::find_line_index_by_y(entries.iter().copied(), 620.0, LINE_GAP * 0.5),
            Some(4)
        );
    }
}

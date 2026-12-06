//! 主题系统（M1 W12：亮暗跟随系统；M3 多主题注册表 + 深浅分别可选）。
//!
//! 主题 = 一组语义色 token（计划书 6.2），组件只引用 token 不硬编码。
//! 分层原则：
//! - `bg`: 主编辑画布底色（亮色纸张纯白 `#ffffff`，暗色护眼深岩灰 `#1b1d26`）
//! - `surface`: 外围面板 / 顶栏 / 侧栏 / 预览栏 / 菜单底色（与 `bg` 拉开微弱层次）
//! - `body_bg`: 控件 / 悬浮态 / 输入框 / 徽章底色（在 `surface` 与 `bg` 上均保持清晰区分）
//! - `code_bg`: 代码块 / 公式块专属浅/深色卡片底色
//! - 带透明度后缀的 token（`selection` / `search_match*` / `accent_bar` / `quote_bar` /
//!   `checkbox_unchecked` / `modal_backdrop`）均采用 `0xRRGGBBAA` 格式，**必须经 `gpui::rgba()` 使用**。

use gpui::WindowAppearance;

/// 语义色 token 集。
/// - 纯色 token 为 `0x00RRGGBB`，经 `gpui::rgb()` 使用；
/// - 半透明阴影/遮罩/高亮 token 为 `0xRRGGBBAA`，经 `rgba()` 使用。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// 主编辑画布与窗口底色（`rgb`）。
    pub bg: u32,
    /// 侧栏、导航栏、预览栏、浮动菜单底色（`rgb`）。
    pub surface: u32,
    /// 控件、输入框、悬浮按钮背景色（`rgb`）。
    pub body_bg: u32,
    /// 主文字前景色（`rgb`）。
    pub fg: u32,
    /// 弱化文字、引用与占位符颜色（`rgb`）。
    pub muted: u32,
    /// 主题强调色：光标、链接、激活项（`rgb`）。
    pub blue: u32,
    /// 成功色、行内代码（`rgb`）。
    pub green: u32,
    /// 错误 / 警示色（`rgb`）。
    pub red: u32,
    /// 1px 分割线与细边框（`rgb`）。
    pub overlay: u32,
    /// 文本选区半透明背景阴影（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub selection: u32,
    /// 查找匹配半透明背景高亮（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub search_match: u32,
    /// 当前查找匹配高亮（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub search_match_active: u32,
    /// 代码块与数学公式块底色（`rgb`）。
    pub code_bg: u32,
    /// 活动块强调条与未保存圆点（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub accent_bar: u32,
    /// 引用竖条（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub quote_bar: u32,
    /// `==文本高亮==` 半透明荧光底色（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub highlight_bg: u32,
    /// 未勾选任务框描边（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub checkbox_unchecked: u32,
    /// 模态弹窗背景遮罩（`0xRRGGBBAA`，经 `rgba()` 使用）。
    pub modal_backdrop: u32,
}

/// 内置主题条目：`id` 供设置持久化，`dark` 标记亮暗族。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThemeEntry {
    pub id: &'static str,
    pub name: &'static str,
    pub dark: bool,
    pub theme: Theme,
}

// ---------------------------------------------------------------------------
// 暗色主题（7 套）
// ---------------------------------------------------------------------------

/// 暗色默认（Tokyo Night — 深邃靛蓝低对比刺眼感）。
const TOKYO_NIGHT: Theme = Theme {
    bg: 0x1b1d26,
    surface: 0x14161d,
    body_bg: 0x252836,
    fg: 0xe2e8f0,
    muted: 0x8b949e,
    blue: 0x7aa2f7,
    green: 0x7ee787,
    red: 0xf7768e,
    overlay: 0x2d3242,
    selection: 0x7aa2f740,
    search_match: 0xe0af6840,
    search_match_active: 0x7aa2f768,
    code_bg: 0x12141c,
    accent_bar: 0x7aa2f799,
    quote_bar: 0x6b728088,
    highlight_bg: 0xe0af6848,
    checkbox_unchecked: 0x6b728070,
    modal_backdrop: 0x00000070,
};

const DRACULA: Theme = Theme {
    bg: 0x282a36,
    surface: 0x21222c,
    body_bg: 0x343746,
    fg: 0xf8f8f2,
    muted: 0x9294b0,
    blue: 0xbd93f9,
    green: 0x50fa7b,
    red: 0xff5555,
    overlay: 0x44475a,
    selection: 0xbd93f944,
    search_match: 0xf1fa8c40,
    search_match_active: 0xbd93f966,
    code_bg: 0x1e1f29,
    accent_bar: 0xbd93f999,
    quote_bar: 0x6272a488,
    highlight_bg: 0xf1fa8c55,
    checkbox_unchecked: 0x6272a066,
    modal_backdrop: 0x00000078,
};

const NORD: Theme = Theme {
    bg: 0x2e3440,
    surface: 0x292e39,
    body_bg: 0x3b4252,
    fg: 0xeceff4,
    muted: 0xa7b1c2,
    blue: 0x88c0d0,
    green: 0xa3be8c,
    red: 0xbf616a,
    overlay: 0x434c5e,
    selection: 0x88c0d040,
    search_match: 0xebcb8b40,
    search_match_active: 0x88c0d066,
    code_bg: 0x272c36,
    accent_bar: 0x88c0d099,
    quote_bar: 0x7b88a188,
    highlight_bg: 0xebcb8b4d,
    checkbox_unchecked: 0x7b88a170,
    modal_backdrop: 0x00000070,
};

const ONE_DARK: Theme = Theme {
    bg: 0x282c34,
    surface: 0x21252b,
    body_bg: 0x3a3f4b,
    fg: 0xd7dae0,
    muted: 0x828997,
    blue: 0x61afef,
    green: 0x98c379,
    red: 0xe06c75,
    overlay: 0x3e4451,
    selection: 0x61afef3d,
    search_match: 0xe5c07b40,
    search_match_active: 0x61afef66,
    code_bg: 0x1e222a,
    accent_bar: 0x61afef99,
    quote_bar: 0x5c637088,
    highlight_bg: 0xe5c07b4d,
    checkbox_unchecked: 0x5c637066,
    modal_backdrop: 0x00000070,
};

const GRUVBOX_DARK: Theme = Theme {
    bg: 0x282828,
    surface: 0x1d2021,
    body_bg: 0x3c3836,
    fg: 0xebdbb2,
    muted: 0x928374,
    blue: 0x83a598,
    green: 0xb8bb26,
    red: 0xfb4934,
    overlay: 0x504945,
    selection: 0x83a5983d,
    search_match: 0xfe801940,
    search_match_active: 0x83a59866,
    code_bg: 0x1a1918,
    accent_bar: 0x83a59899,
    quote_bar: 0x92837488,
    highlight_bg: 0xfabd2f55,
    checkbox_unchecked: 0x92837470,
    modal_backdrop: 0x00000070,
};

const ROSE_PINE: Theme = Theme {
    bg: 0x191724,
    surface: 0x16141e,
    body_bg: 0x26233a,
    fg: 0xe0def4,
    muted: 0x908caa,
    blue: 0xc4a7e7,
    green: 0x9ccfd8,
    red: 0xeb6f92,
    overlay: 0x403d52,
    selection: 0xc4a7e73d,
    search_match: 0xf6c17740,
    search_match_active: 0xc4a7e766,
    code_bg: 0x121018,
    accent_bar: 0xc4a7e799,
    quote_bar: 0x908caa88,
    highlight_bg: 0xf6c17750,
    checkbox_unchecked: 0x908caa70,
    modal_backdrop: 0x00000075,
};

const CATPPUCCIN_MOCHA: Theme = Theme {
    bg: 0x1e1e2e,
    surface: 0x181825,
    body_bg: 0x313244,
    fg: 0xcdd6f4,
    muted: 0xa6adc8,
    blue: 0x89b4fa,
    green: 0xa6e3a1,
    red: 0xf38ba8,
    overlay: 0x45475a,
    selection: 0x89b4fa3d,
    search_match: 0xf9e2af40,
    search_match_active: 0x89b4fa66,
    code_bg: 0x11111b,
    accent_bar: 0x89b4fa99,
    quote_bar: 0x9399b288,
    highlight_bg: 0xf9e2af55,
    checkbox_unchecked: 0x9399b270,
    modal_backdrop: 0x00000075,
};

// ---------------------------------------------------------------------------
// 亮色主题（6 套）
// ---------------------------------------------------------------------------

/// 亮色默认（Crisp Paper — Typora 风格纯净纸张与中性灰工作台）。
const CRISP_PAPER: Theme = Theme {
    bg: 0xffffff,
    surface: 0xf4f5f7,
    body_bg: 0xe6e8ee,
    fg: 0x1f2328,
    muted: 0x656d76,
    blue: 0x2563eb,
    green: 0x1a7f37,
    red: 0xd1242f,
    overlay: 0xd8dce3,
    selection: 0x2563eb33,
    search_match: 0xf59e0b42,
    search_match_active: 0x2563eb55,
    code_bg: 0xf1f3f7,
    accent_bar: 0x2563eb99,
    quote_bar: 0x8c959f88,
    highlight_bg: 0xfef08a8c,
    checkbox_unchecked: 0x8c959f66,
    modal_backdrop: 0x0f172a45,
};

const CATPPUCCIN_LATTE: Theme = Theme {
    bg: 0xeff1f5,
    surface: 0xe6e9ef,
    body_bg: 0xdce0e8,
    fg: 0x4c4f69,
    muted: 0x7c7f93,
    blue: 0x1e66f5,
    green: 0x40a02b,
    red: 0xd20f39,
    overlay: 0xccd0da,
    selection: 0x1e66f52e,
    search_match: 0xdf8e1d40,
    search_match_active: 0x1e66f555,
    code_bg: 0xe6e9ef,
    accent_bar: 0x1e66f599,
    quote_bar: 0x8c8fa188,
    highlight_bg: 0xdf8e1d59,
    checkbox_unchecked: 0x8c8fa166,
    modal_backdrop: 0x4c4f6940,
};

const SOLARIZED_LIGHT: Theme = Theme {
    bg: 0xfdf6e3,
    surface: 0xeee8d5,
    body_bg: 0xe6e0cd,
    fg: 0x586e75,
    muted: 0x93a1a1,
    blue: 0x268bd2,
    green: 0x859900,
    red: 0xdc322f,
    overlay: 0xdcd7c1,
    selection: 0x268bd233,
    search_match: 0xb5890040,
    search_match_active: 0x268bd255,
    code_bg: 0xeee8d5,
    accent_bar: 0x268bd299,
    quote_bar: 0x93a1a188,
    highlight_bg: 0xb5890055,
    checkbox_unchecked: 0x93a1a166,
    modal_backdrop: 0x07362940,
};

const ONE_LIGHT: Theme = Theme {
    bg: 0xffffff,
    surface: 0xf2f3f5,
    body_bg: 0xe4e6eb,
    fg: 0x383a42,
    muted: 0xa0a1a7,
    blue: 0x4078f2,
    green: 0x50a14f,
    red: 0xe45649,
    overlay: 0xdcdfe4,
    selection: 0x4078f233,
    search_match: 0xc1840140,
    search_match_active: 0x4078f255,
    code_bg: 0xf2f2f2,
    accent_bar: 0x4078f299,
    quote_bar: 0xa0a1a788,
    highlight_bg: 0xf5e6a88c,
    checkbox_unchecked: 0xa0a1a766,
    modal_backdrop: 0x383a4240,
};

const GRUVBOX_LIGHT: Theme = Theme {
    bg: 0xfbf1c7,
    surface: 0xf2e5bc,
    body_bg: 0xe9dcab,
    fg: 0x3c3836,
    muted: 0x7c6f64,
    blue: 0x076678,
    green: 0x79740e,
    red: 0x9d0006,
    overlay: 0xd5c4a1,
    selection: 0x07667833,
    search_match: 0xb5761440,
    search_match_active: 0x07667855,
    code_bg: 0xebdbb2,
    accent_bar: 0x07667899,
    quote_bar: 0x7c6f6488,
    highlight_bg: 0xfabd2f7a,
    checkbox_unchecked: 0x7c6f6466,
    modal_backdrop: 0x3c383640,
};

const ROSE_PINE_DAWN: Theme = Theme {
    bg: 0xfffaf3,
    surface: 0xfaf4ed,
    body_bg: 0xf2e9e1,
    fg: 0x575279,
    muted: 0x625c80,
    blue: 0x907aa9,
    green: 0x286983,
    red: 0xb4637a,
    overlay: 0xe5dfcc,
    selection: 0x907aa933,
    search_match: 0xea9d3440,
    search_match_active: 0x907aa955,
    code_bg: 0xf2e9e1,
    accent_bar: 0x907aa999,
    quote_bar: 0x625c8088,
    highlight_bg: 0xea9d3455,
    checkbox_unchecked: 0x625c8066,
    modal_backdrop: 0x57527940,
};

/// 内置主题注册表（设置窗口下拉的数据源；id 用于持久化，勿改已有 id）。
pub const THEMES: &[ThemeEntry] = &[
    // ---- 暗色族 ----
    ThemeEntry {
        id: "tokyo-night",
        name: "Tokyo Night",
        dark: true,
        theme: TOKYO_NIGHT,
    },
    ThemeEntry {
        id: "catppuccin-mocha",
        name: "Catppuccin Mocha",
        dark: true,
        theme: CATPPUCCIN_MOCHA,
    },
    ThemeEntry {
        id: "dracula",
        name: "Dracula",
        dark: true,
        theme: DRACULA,
    },
    ThemeEntry {
        id: "nord",
        name: "Nord",
        dark: true,
        theme: NORD,
    },
    ThemeEntry {
        id: "one-dark",
        name: "One Dark",
        dark: true,
        theme: ONE_DARK,
    },
    ThemeEntry {
        id: "gruvbox-dark",
        name: "Gruvbox Dark",
        dark: true,
        theme: GRUVBOX_DARK,
    },
    ThemeEntry {
        id: "rose-pine",
        name: "Rosé Pine",
        dark: true,
        theme: ROSE_PINE,
    },
    // ---- 亮色族 ----
    ThemeEntry {
        id: "crisp-paper",
        name: "Crisp Paper",
        dark: false,
        theme: CRISP_PAPER,
    },
    ThemeEntry {
        id: "catppuccin-latte",
        name: "Catppuccin Latte",
        dark: false,
        theme: CATPPUCCIN_LATTE,
    },
    ThemeEntry {
        id: "solarized-light",
        name: "Solarized Light",
        dark: false,
        theme: SOLARIZED_LIGHT,
    },
    ThemeEntry {
        id: "one-light",
        name: "One Light",
        dark: false,
        theme: ONE_LIGHT,
    },
    ThemeEntry {
        id: "gruvbox-light",
        name: "Gruvbox Light",
        dark: false,
        theme: GRUVBOX_LIGHT,
    },
    ThemeEntry {
        id: "rose-pine-dawn",
        name: "Rosé Pine Dawn",
        dark: false,
        theme: ROSE_PINE_DAWN,
    },
];

/// 暗色/亮色族默认主题 id（设置缺省与未知 id 回退）。
pub const DEFAULT_DARK_THEME_ID: &str = "tokyo-night";
pub const DEFAULT_LIGHT_THEME_ID: &str = "crisp-paper";

/// 按持久化 id 查找主题条目。
pub fn theme_by_id(id: &str) -> Option<&'static ThemeEntry> {
    THEMES.iter().find(|entry| entry.id == id)
}

/// 按持久化 id 取主题；未知 id 时按 `dark` 回退到对应族默认。
pub fn theme_by_id_or_default(id: &str, dark: bool) -> Theme {
    theme_by_id(id)
        .map(|entry| entry.theme)
        .unwrap_or(if dark { TOKYO_NIGHT } else { CRISP_PAPER })
}

/// 主题模式（设置面板可覆盖）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub const ALL: [ThemeMode; 3] = [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark];

    pub fn label(&self) -> &'static str {
        match self {
            ThemeMode::System => "跟随系统",
            ThemeMode::Light => "亮色",
            ThemeMode::Dark => "暗色",
        }
    }

    /// 从设置存储的字符串解析（system/light/dark）。
    pub fn from_name(name: &str) -> ThemeMode {
        match name {
            "light" => ThemeMode::Light,
            "dark" => ThemeMode::Dark,
            _ => ThemeMode::System,
        }
    }

    pub fn next(self) -> ThemeMode {
        match self {
            ThemeMode::System => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
            ThemeMode::Dark => ThemeMode::System,
        }
    }

    /// 解析当前模式与窗口系统外观组合后的实际暗色标志。
    pub fn is_dark(self, appearance: WindowAppearance) -> bool {
        match self {
            ThemeMode::System => {
                matches!(
                    appearance,
                    WindowAppearance::Dark | WindowAppearance::VibrantDark
                )
            }
            ThemeMode::Light => false,
            ThemeMode::Dark => true,
        }
    }
}

/// 按设置（模式 + 深浅主题 id）与窗口外观解析实际主题。
pub fn theme_for_settings(settings: &UiSettings, appearance: WindowAppearance) -> Theme {
    let dark = settings.theme_mode.is_dark(appearance);
    if dark {
        theme_by_id_or_default(&settings.theme_dark_id, true)
    } else {
        theme_by_id_or_default(&settings.theme_light_id, false)
    }
}

/// 旧接口（默认主题）：按窗口外观选择各族默认——`TextInput` 等仅持有
/// 模式信息的轻量组件，以及未知设置回退时使用。
pub fn theme_for(appearance: WindowAppearance) -> Theme {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => TOKYO_NIGHT,
        _ => CRISP_PAPER,
    }
}

/// 兼容入口：仅以模式 + 外观选择默认主题（不感知自定义主题 id）。
pub fn theme_for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Theme {
    match mode {
        ThemeMode::System => theme_for(appearance),
        ThemeMode::Light => CRISP_PAPER,
        ThemeMode::Dark => TOKYO_NIGHT,
    }
}

/// 正文字体候选（与 app 层 settings.rs 候选一致；设置窗口字体下拉内置置顶项）。
pub const BODY_FONT_CANDIDATES: [&str; 4] = [
    "Noto Sans CJK SC",
    "LXGW WenKai Screen",
    "WenQuanYi Zen Hei",
    "Maple Mono NF CN",
];

/// 等宽字体候选。
pub const MONO_FONT_CANDIDATES: [&str; 3] = [
    "Maple Mono NF CN",
    "Noto Sans Mono CJK SC",
    "DejaVu Sans Mono",
];

/// 设置面板的字号范围（与 app 层 settings.rs 一致）。
pub const FONT_SIZE_MIN_UI: f32 = 12.0;
pub const FONT_SIZE_MAX_UI: f32 = 28.0;

/// UI 侧设置快照（app 层注入/持久化）。
#[derive(Debug, Clone, PartialEq)]
pub struct UiSettings {
    pub body_font: String,
    pub mono_font: String,
    pub base_font_size: f32,
    /// 正文行高倍率（如 1.35 / 1.45 / 1.65 / 1.85）。
    pub line_height: f32,
    /// 编辑区最大版心宽度（px，如 760 / 920 / 1140）。
    pub editor_max_width: f32,
    pub theme_mode: ThemeMode,
    /// 跟随系统/强制暗色时使用的主题 id（见 `THEMES`）。
    pub theme_dark_id: String,
    /// 亮色模式下使用的主题 id（见 `THEMES`）。
    pub theme_light_id: String,
    /// 自动保存防抖毫秒（0 = 关闭自动保存，仅手动 Ctrl+S 落盘）。
    pub autosave_delay_ms: u64,
    /// Tab / Shift+Tab 缩进空格数（2 或 4）。
    pub tab_spaces: u8,
    /// 专注模式：淡化非当前光标所在块的文字。
    pub focus_mode: bool,
    /// 打字机滚动：编辑与移动光标时保持当前行居中。
    pub typewriter_scroll: bool,
    /// 代码块是否自动换行（默认 true：长行折行，不出现需要左右拖动的超长行）。
    pub code_wrap: bool,
    /// 启动时自动恢复上次会话（工作区/标签页/窗口几何）。
    pub restore_session: bool,
    /// 在版心左侧显示行号栏（默认关闭；不影响布局与点击命中）。
    pub show_line_numbers: bool,
    /// 用户改过的快捷键：命令 id → 键位串（空串表示解绑）。未出现的用默认键位。
    pub keybindings: crate::keymap::Overrides,
    /// 界面语言（中文 / English）。
    pub language: crate::locale::Language,
    pub ai_endpoint: String,
    pub ai_model: String,
    pub ai_api_key: String,
    /// AI 采样随机度（0.0 ~ 1.5）。
    pub ai_temperature: f32,
    /// 附加 AI 系统写作要求。
    pub ai_custom_system: String,
    /// 续写/生成 max_tokens（64 ~ 2048，润色按选区长度自适应放大）。
    pub ai_max_tokens: u32,
    /// 续写上下文截断（字符数）：光标前（200 ~ 8000）。
    pub ai_context_before: u32,
    /// 续写上下文截断（字符数）：光标后（0 ~ 2000，仅供衔接参考）。
    pub ai_context_after: u32,
    /// 用户保存的 AI 服务档案（endpoint + model 组合；密钥不在档案内）。
    pub ai_profiles: Vec<AiProfile>,
}

/// AI 服务档案：endpoint + model 组合的命名快照（密钥沿用当前 secret）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiProfile {
    pub name: String,
    pub endpoint: String,
    pub model: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            body_font: "Noto Sans CJK SC".into(),
            mono_font: "Maple Mono NF CN".into(),
            base_font_size: 18.0,
            line_height: 1.45,
            editor_max_width: 920.0,
            theme_mode: ThemeMode::System,
            theme_dark_id: DEFAULT_DARK_THEME_ID.into(),
            theme_light_id: DEFAULT_LIGHT_THEME_ID.into(),
            autosave_delay_ms: 800,
            tab_spaces: 2,
            focus_mode: false,
            typewriter_scroll: false,
            code_wrap: true,
            restore_session: true,
            show_line_numbers: false,
            keybindings: Default::default(),
            language: crate::locale::Language::Chinese,
            ai_endpoint: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_api_key: String::new(),
            ai_temperature: 0.5,
            ai_custom_system: String::new(),
            ai_max_tokens: 512,
            ai_context_before: 2000,
            ai_context_after: 400,
            ai_profiles: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_are_distinct() {
        assert_eq!(theme_for(WindowAppearance::Dark).bg, TOKYO_NIGHT.bg);
        assert_eq!(theme_for(WindowAppearance::Light).bg, CRISP_PAPER.bg);
        assert_ne!(TOKYO_NIGHT.bg, CRISP_PAPER.bg);
        assert_ne!(TOKYO_NIGHT.fg, CRISP_PAPER.fg);
    }

    #[test]
    fn alpha_tokens_keep_translucent_rgba_channels() {
        for entry in THEMES {
            let theme = entry.theme;
            let sel = gpui::rgba(theme.selection);
            assert!(
                sel.a > 0.1 && sel.a < 0.45,
                "{} selection 应为温和半透明：a={}",
                entry.name,
                sel.a
            );

            let quote = gpui::rgba(theme.quote_bar);
            assert!(quote.a > 0.3 && quote.a < 0.8, "{}", entry.name);

            let hl = gpui::rgba(theme.highlight_bg);
            assert!(hl.a > 0.15 && sel.a < 0.75, "{}", entry.name);

            let accent = gpui::rgba(theme.accent_bar);
            assert!(accent.a > 0.4 && accent.a < 0.9, "{}", entry.name);
        }
    }

    #[test]
    fn registry_ids_unique_and_families_complete() {
        let mut ids: Vec<_> = THEMES.iter().map(|e| e.id).collect();
        ids.sort_unstable();
        let len = ids.len();
        ids.dedup();
        assert_eq!(ids.len(), len, "主题 id 不得重复");
        assert!(THEMES.iter().any(|e| e.dark), "缺暗色主题");
        assert!(THEMES.iter().any(|e| !e.dark), "缺亮色主题");
        // 默认 id 必须能命中
        assert_eq!(
            theme_by_id(DEFAULT_DARK_THEME_ID).unwrap().id,
            DEFAULT_DARK_THEME_ID
        );
        assert_eq!(
            theme_by_id(DEFAULT_LIGHT_THEME_ID).unwrap().id,
            DEFAULT_LIGHT_THEME_ID
        );
    }

    #[test]
    fn theme_for_settings_respects_ids_and_mode() {
        let mut settings = UiSettings {
            theme_dark_id: "dracula".into(),
            theme_light_id: "solarized-light".into(),
            ..Default::default()
        };

        // 强制模式直接取对应族设置的主题
        settings.theme_mode = ThemeMode::Dark;
        assert_eq!(
            theme_for_settings(&settings, WindowAppearance::Light).bg,
            DRACULA.bg
        );
        settings.theme_mode = ThemeMode::Light;
        assert_eq!(
            theme_for_settings(&settings, WindowAppearance::Light).bg,
            SOLARIZED_LIGHT.bg
        );
        // 跟随系统：按外观取对应族
        settings.theme_mode = ThemeMode::System;
        assert_eq!(
            theme_for_settings(&settings, WindowAppearance::Dark).bg,
            DRACULA.bg
        );
        assert_eq!(
            theme_for_settings(&settings, WindowAppearance::Light).bg,
            SOLARIZED_LIGHT.bg
        );

        // 未知 id 回退族默认
        settings.theme_dark_id = "不存在的主题".into();
        assert_eq!(
            theme_for_settings(&settings, WindowAppearance::Dark).bg,
            TOKYO_NIGHT.bg
        );
    }

    #[test]
    fn surface_hierarchy_is_well_ordered() {
        // 亮色：纸张纯白 bg > 边栏 surface > 代码卡 code_bg > 控件 body_bg
        const {
            assert!(
                CRISP_PAPER.bg > CRISP_PAPER.surface
                    && CRISP_PAPER.surface > CRISP_PAPER.code_bg
                    && CRISP_PAPER.code_bg > CRISP_PAPER.body_bg
            )
        };
        // 暗色：控件 body_bg > 纸张 bg > 凹陷边栏 surface > 代码卡 code_bg
        const {
            assert!(
                TOKYO_NIGHT.body_bg > TOKYO_NIGHT.bg
                    && TOKYO_NIGHT.bg > TOKYO_NIGHT.surface
                    && TOKYO_NIGHT.surface > TOKYO_NIGHT.code_bg
            )
        };
        assert!(!ThemeMode::Light.is_dark(WindowAppearance::Dark));
        assert!(ThemeMode::Dark.is_dark(WindowAppearance::Light));
        // 其余主题的层次合理性（运行时校验：暗色 body>bg>surface，亮色 bg>surface）
        for entry in THEMES {
            let t = entry.theme;
            if entry.dark {
                assert!(
                    t.body_bg > t.bg && t.bg > t.surface,
                    "{} 层次失序",
                    entry.name
                );
            } else {
                assert!(t.bg > t.surface, "{} 层次失序", entry.name);
            }
        }
    }
}

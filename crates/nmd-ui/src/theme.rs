//! 主题系统（M1 W12：亮暗跟随系统；M3 提供深度定制）。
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
/// - 半透明阴影/遮罩/高亮 token 为 `0xRRGGBBAA`，经 `gpui::rgba()` 使用。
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

/// 暗色主题（Midnight Slate — 深邃柔和低对比刺眼感）。
const MOCHA: Theme = Theme {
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

/// 亮色主题（Crisp Paper — Typora 风格纯净纸张与中性灰工作台）。
const LATTE: Theme = Theme {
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

/// 按主题模式与窗口外观选择主题。
pub fn theme_for_mode(mode: ThemeMode, appearance: WindowAppearance) -> Theme {
    match mode {
        ThemeMode::System => theme_for(appearance),
        ThemeMode::Light => LATTE,
        ThemeMode::Dark => MOCHA,
    }
}

/// 按窗口外观选择主题。
pub fn theme_for(appearance: WindowAppearance) -> Theme {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => MOCHA,
        _ => LATTE,
    }
}

/// 正文字体候选（与 app 层 settings.rs 候选一致）。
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
    /// 自动保存防抖毫秒（0 = 关闭自动保存，仅手动 Ctrl+S 落盘）。
    pub autosave_delay_ms: u64,
    /// Tab / Shift+Tab 缩进空格数（2 或 4）。
    pub tab_spaces: u8,
    /// 专注模式：淡化非当前光标所在块的文字。
    pub focus_mode: bool,
    /// 打字机滚动：编辑与移动光标时保持当前行居中。
    pub typewriter_scroll: bool,
    /// 代码块是否自动换行（默认 false，保持水平紧凑展示）。
    pub code_wrap: bool,
    /// 启动时自动恢复上次会话（工作区/标签页/窗口几何）。
    pub restore_session: bool,
    pub ai_endpoint: String,
    pub ai_model: String,
    pub ai_api_key: String,
    /// AI 采样随机度（0.0 ~ 1.2）。
    pub ai_temperature: f32,
    /// 附加 AI 系统写作要求。
    pub ai_custom_system: String,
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
            autosave_delay_ms: 800,
            tab_spaces: 2,
            focus_mode: false,
            typewriter_scroll: false,
            code_wrap: false,
            restore_session: true,
            ai_endpoint: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_api_key: String::new(),
            ai_temperature: 0.5,
            ai_custom_system: String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dark_and_light_are_distinct() {
        assert_eq!(theme_for(WindowAppearance::Dark).bg, MOCHA.bg);
        assert_eq!(theme_for(WindowAppearance::Light).bg, LATTE.bg);
        assert_ne!(MOCHA.bg, LATTE.bg);
        assert_ne!(MOCHA.fg, LATTE.fg);
    }

    #[test]
    fn alpha_tokens_keep_translucent_rgba_channels() {
        for theme in [MOCHA, LATTE] {
            let sel = gpui::rgba(theme.selection);
            assert!(
                sel.a > 0.1 && sel.a < 0.45,
                "selection 应为温和半透明：a={}",
                sel.a
            );
            assert!(
                sel.b > sel.g,
                "selection 主色调应为蓝靛色，而非错位绿色：{sel:?}"
            );

            let quote = gpui::rgba(theme.quote_bar);
            assert!(quote.a > 0.3 && quote.a < 0.8);

            let hl = gpui::rgba(theme.highlight_bg);
            assert!(hl.a > 0.15 && hl.a < 0.75);

            let accent = gpui::rgba(theme.accent_bar);
            assert!(accent.a > 0.4 && accent.a < 0.9);
            assert!(accent.b > accent.g);
        }
    }

    #[test]
    fn surface_hierarchy_is_well_ordered() {
        // 亮色：纸张纯白 bg > 边栏 surface > 代码卡 code_bg > 控件 body_bg
        const {
            assert!(
                LATTE.bg > LATTE.surface
                    && LATTE.surface > LATTE.code_bg
                    && LATTE.code_bg > LATTE.body_bg
            )
        };
        // 暗色：控件 body_bg > 纸张 bg > 凹陷边栏 surface > 代码卡 code_bg
        const {
            assert!(
                MOCHA.body_bg > MOCHA.bg
                    && MOCHA.bg > MOCHA.surface
                    && MOCHA.surface > MOCHA.code_bg
            )
        };
        assert!(!ThemeMode::Light.is_dark(WindowAppearance::Dark));
        assert!(ThemeMode::Dark.is_dark(WindowAppearance::Light));
    }
}

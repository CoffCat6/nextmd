//! 主题系统（M1 W12：亮暗跟随系统；M3 提供深度定制）。
//!
//! 主题 = 一组语义色 token（计划书 6.2），组件只引用 token 不硬编码。
//! 亮色用 Catppuccin Latte，暗色用 Mocha——两套同构 token，跟随
//! `window.appearance()` 逐帧读取，系统切换时自动生效。

use gpui::WindowAppearance;

/// 语义色 token 集（u32 为 RGB hex，经 `rgb()` 转 Hsla 使用）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    /// 窗口底色。
    pub bg: u32,
    /// 编辑区面板底色。
    pub surface: u32,
    /// 控件底色（徽章/输入框）。
    pub body_bg: u32,
    /// 主文字。
    pub fg: u32,
    /// 弱化文字。
    pub muted: u32,
    /// 强调色（光标/链接/勾选）。
    pub blue: u32,
    /// 成功色（后端徽章/代码文字）。
    pub green: u32,
    /// 分割线/引用条。
    pub overlay: u32,
    /// 选区高亮（带 alpha）。
    pub selection: u32,
    /// 代码块底色。
    pub code_bg: u32,
    /// 活动块强调条（带 alpha）。
    pub accent_bar: u32,
    /// 引用竖条（带 alpha）。
    pub quote_bar: u32,
    /// 未勾选框（带 alpha）。
    pub checkbox_unchecked: u32,
}

/// 暗色主题（Catppuccin Mocha）。
const MOCHA: Theme = Theme {
    bg: 0x181825,
    surface: 0x1e1e2e,
    body_bg: 0x313244,
    fg: 0xcdd6f4,
    muted: 0x9399b2,
    blue: 0x89b4fa,
    green: 0xa6e3a1,
    overlay: 0x6c7086,
    selection: 0x89b4fa30,
    code_bg: 0x11111b,
    accent_bar: 0x89b4fa60,
    quote_bar: 0x6c708680,
    checkbox_unchecked: 0x6c708640,
};

/// 亮色主题（Catppuccin Latte）。
const LATTE: Theme = Theme {
    bg: 0xdce0e8,
    surface: 0xeff1f5,
    body_bg: 0xccd0da,
    fg: 0x4c4f69,
    muted: 0x6c6f85,
    blue: 0x1e66f5,
    green: 0x40a02b,
    overlay: 0x9ca0b0,
    selection: 0x1e66f530,
    code_bg: 0xe6e9ef,
    accent_bar: 0x1e66f560,
    quote_bar: 0x9ca0b080,
    checkbox_unchecked: 0x9ca0b040,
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
    pub theme_mode: ThemeMode,
    pub ai_endpoint: String,
    pub ai_model: String,
    pub ai_api_key: String,
}

impl Default for UiSettings {
    fn default() -> Self {
        Self {
            body_font: "Noto Sans CJK SC".into(),
            mono_font: "Maple Mono NF CN".into(),
            base_font_size: 18.0,
            theme_mode: ThemeMode::System,
            ai_endpoint: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_api_key: String::new(),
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
}

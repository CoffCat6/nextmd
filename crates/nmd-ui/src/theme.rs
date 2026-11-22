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

/// 按窗口外观选择主题。
pub fn theme_for(appearance: WindowAppearance) -> Theme {
    match appearance {
        WindowAppearance::Dark | WindowAppearance::VibrantDark => MOCHA,
        _ => LATTE,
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

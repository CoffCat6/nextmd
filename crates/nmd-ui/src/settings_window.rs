//! 设置窗口（独立窗口，非编辑器内嵌面板）。
//!
//! 从编辑器"设置"按钮打开；包含外观（字体/字号/主题）和 AI 参数
//! （endpoint/model/key）两组设置。变更即时生效并经
//! `EditorEvent::SettingsChanged` 持久化到 app 层。

use std::path::PathBuf;

use gpui::{
    div, font, px, rgb, App, Context, CursorStyle, Entity, FocusHandle, Focusable, MouseButton,
    MouseDownEvent, Render, Window, WindowBounds, WindowOptions, prelude::*, size,
};
use crate::theme::{Theme, ThemeMode, UiSettings, theme_for_mode};

use crate::text_input::TextInput;

/// 设置窗口视图。
pub struct SettingsWindow {
    settings: UiSettings,
    editor: Entity<crate::block_prototype::BlockPrototype>,
    focus: FocusHandle,
    endpoint_input: Entity<TextInput>,
    model_input: Entity<TextInput>,
    key_input: Entity<TextInput>,
}

impl SettingsWindow {
    pub fn new(editor: Entity<crate::block_prototype::BlockPrototype>, cx: &mut Context<Self>) -> Self {
        let settings = editor.read(cx).settings().clone();
        let ep = settings.ai_endpoint.clone();
        let model = settings.ai_model.clone();
        let key = settings.ai_api_key.clone();
        let endpoint_input = cx.new(|cx| {
            let mut input = TextInput::new("https://api.openai.com/v1", cx);
            input.set_content(ep, cx);
            input
        });
        let model_input = cx.new(|cx| {
            let mut input = TextInput::new("gpt-4o-mini", cx);
            input.set_content(model, cx);
            input
        });
        let key_input = cx.new(|cx| {
            let mut input = TextInput::new("sk-…", cx);
            input.set_content(key, cx);
            input
        });
        Self {
            settings,
            editor,
            focus: cx.focus_handle(),
            endpoint_input,
            model_input,
            key_input,
        }
    }

    fn save_ai_settings(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let endpoint = self.endpoint_input.read(cx).content();
        let model = self.model_input.read(cx).content();
        let key = self.key_input.read(cx).content();
        self.settings.ai_endpoint = endpoint;
        self.settings.ai_model = model;
        self.settings.ai_api_key = key;
        // 同步到编辑器实体
        self.editor.update(cx, |view, cx| {
            view.apply_settings(self.settings.clone(), cx);
        });
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.editor.update(cx, |view, cx| {
            view.apply_settings(self.settings.clone(), cx);
        });
        cx.notify();
    }

    fn cycle_body_font(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let candidates = &crate::theme::BODY_FONT_CANDIDATES;
        let pos = candidates
            .iter()
            .position(|f| *f == self.settings.body_font)
            .map_or(0, |p| (p + 1) % candidates.len());
        self.settings.body_font = candidates[pos].into();
        self.apply_settings(cx);
    }

    fn cycle_mono_font(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let candidates = &crate::theme::MONO_FONT_CANDIDATES;
        let pos = candidates
            .iter()
            .position(|f| *f == self.settings.mono_font)
            .map_or(0, |p| (p + 1) % candidates.len());
        self.settings.mono_font = candidates[pos].into();
        self.apply_settings(cx);
    }

    fn font_size_up(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.settings.base_font_size =
            (self.settings.base_font_size + 1.0).clamp(12.0, 28.0);
        self.apply_settings(cx);
    }

    fn font_size_down(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.settings.base_font_size =
            (self.settings.base_font_size - 1.0).clamp(12.0, 28.0);
        self.apply_settings(cx);
    }

    fn cycle_theme(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.settings.theme_mode = self.settings.theme_mode.next();
        self.apply_settings(cx);
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for_mode(self.settings.theme_mode, window.appearance());
        let size_value = format!("{:.0} px", self.settings.base_font_size);

        let bg = rgb(theme.bg);
        let surface = rgb(theme.surface);
        let body_bg = rgb(theme.body_bg);
        let fg = rgb(theme.fg);
        let muted = rgb(theme.muted);
        let blue = rgb(theme.blue);
        let overlay = rgb(theme.overlay);

        let section_title = |text: &str| {
            div()
                .text_xs()
                .text_color(muted)
                .pb_1()
                .pt_2()
                .child(text.to_string())
        };

        let setting_row = |label: &str, value_element: gpui::Div| {
            div()
                .flex()
                .flex_row()
                .justify_between()
                .items_center()
                .py_1()
                .child(div().text_sm().text_color(fg).child(label.to_string()))
                .child(value_element)
        };

        let cycle_btn = |label: String| {
            div()
                .px_2()
                .py_0p5()
                .rounded_md()
                .bg(body_bg)
                .text_sm()
                .text_color(blue)
                .child(label)
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_6()
            .bg(bg)
            .text_color(fg)
            .font_family(self.settings.body_font.clone())
            // 标题
            .child(
                div()
                    .text_lg()
                    .child("设置")
                    .pb_2()
                    .border_b_1()
                    .border_color(overlay),
            )
            // 外观
            .child(section_title("外观"))
            .child(setting_row(
                "正文字体",
                cycle_btn(self.settings.body_font.clone()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::cycle_body_font),
                ),
            ))
            .child(setting_row(
                "等宽字体",
                cycle_btn(self.settings.mono_font.clone()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::cycle_mono_font),
                ),
            ))
            .child(setting_row(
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
                            .bg(body_bg)
                            .text_color(blue)
                            .text_sm()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(Self::font_size_down),
                            ),
                    )
                    .child("−")
                    .child(
                        div()
                            .text_sm()
                            .text_color(fg)
                            .child(size_value),
                    )
                    .child(
                        div()
                            .px_2()
                            .rounded_md()
                            .bg(body_bg)
                            .text_color(blue)
                            .text_sm()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(Self::font_size_up),
                            ),
                    )
                    .child("＋"),
            ))
            .child(setting_row(
                "主题",
                cycle_btn(self.settings.theme_mode.label().to_string()).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(Self::cycle_theme),
                ),
            ))
            // AI 参数
            .child(section_title("AI 辅助写作（OpenAI 兼容端点）"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div().text_xs().text_color(muted).child("API 端点"),
                    )
                    .child(self.endpoint_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(muted).child("模型名"))
                    .child(self.model_input.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div().text_xs().text_color(muted).child("API 密钥"),
                    )
                    .child(self.key_input.clone()),
            )
            // 保存按钮
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .pt_2()
                    .child(
                        div()
                            .px_4()
                            .py_1()
                            .rounded_md()
                            .bg(blue)
                            .text_color(rgb(theme.bg))
                            .text_sm()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(Self::save_ai_settings),
                            ),
                    )
                    .child("保存 AI 设置"),
            )
    }
}

/// 打开设置窗口（app 层调用）。
pub fn open_settings_window(
    editor: &Entity<crate::block_prototype::BlockPrototype>,
    cx: &mut App,
) {
    let bounds = gpui::Bounds::centered(
        None,
        size(px(420.), px(560.)),
        cx,
    );
    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(gpui::TitlebarOptions {
                title: Some("NextMD · 设置".into()),
                ..Default::default()
            }),
            ..Default::default()
        },
        |_, cx| cx.new(|cx| SettingsWindow::new(editor.clone(), cx)),
    )
    .unwrap();
}

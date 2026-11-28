//! 设置窗口（独立分栏窗口，非编辑器内嵌面板）。
//!
//! 从编辑器"查看 / 编辑 -> 偏好设置"打开；采用左侧分类导航 + 右侧可滚动面板布局：
//! - 外观与排版：主题模式、正文字体/等宽字体（快捷候选 + 自定义输入）、字号、行高、版心宽
//! - 编辑与习惯：自动保存延迟、缩进空格数、专注模式、打字机滚动、会话恢复开关
//! - AI 写作：OpenAI / DeepSeek / Ollama / OpenRouter 一键预设、端点/模型/密钥、温度与自定义提示词
//! - 快捷键与关于：常用快捷键速查表、配置路径复制与版本信息

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, MouseButton, MouseDownEvent, Render, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, rgb, rgba, size,
};

use crate::text_input::{TabNext, TextInput};
use crate::theme::{
    BODY_FONT_CANDIDATES, FONT_SIZE_MAX_UI, FONT_SIZE_MIN_UI, MONO_FONT_CANDIDATES, Theme,
    ThemeMode, UiSettings, theme_for_mode,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum SettingsTab {
    #[default]
    Appearance,
    Editor,
    Ai,
    Shortcuts,
}

impl SettingsTab {
    const ALL: [SettingsTab; 4] = [
        SettingsTab::Appearance,
        SettingsTab::Editor,
        SettingsTab::Ai,
        SettingsTab::Shortcuts,
    ];

    fn label(self) -> &'static str {
        match self {
            SettingsTab::Appearance => "外观与排版",
            SettingsTab::Editor => "编辑与习惯",
            SettingsTab::Ai => "AI 辅助写作",
            SettingsTab::Shortcuts => "快捷键与关于",
        }
    }
}

/// 常用 AI 服务提供商预设。
struct AiPreset {
    name: &'static str,
    endpoint: &'static str,
    model: &'static str,
}

const AI_PRESETS: [AiPreset; 4] = [
    AiPreset {
        name: "OpenAI",
        endpoint: "https://api.openai.com/v1",
        model: "gpt-4o-mini",
    },
    AiPreset {
        name: "DeepSeek",
        endpoint: "https://api.deepseek.com/v1",
        model: "deepseek-chat",
    },
    AiPreset {
        name: "Ollama 本地",
        endpoint: "http://localhost:11434/v1",
        model: "qwen2.5:7b",
    },
    AiPreset {
        name: "OpenRouter",
        endpoint: "https://openrouter.ai/api/v1",
        model: "openai/gpt-4o-mini",
    },
];

/// 设置窗口视图。
pub struct SettingsWindow {
    settings: UiSettings,
    editor: Entity<crate::block_prototype::BlockPrototype>,
    focus: FocusHandle,
    active_tab: SettingsTab,
    body_font_input: Entity<TextInput>,
    mono_font_input: Entity<TextInput>,
    endpoint_input: Entity<TextInput>,
    model_input: Entity<TextInput>,
    key_input: Entity<TextInput>,
    system_prompt_input: Entity<TextInput>,
    key_masked: bool,
    test_status: Option<(bool, String)>,
    scroll_handle: gpui::ScrollHandle,
    scrollbar: crate::scrollbar::ScrollbarState,
}

impl SettingsWindow {
    pub fn new(
        editor: Entity<crate::block_prototype::BlockPrototype>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = editor.read(cx).settings().clone();
        let mode = settings.theme_mode;
        let bf = settings.body_font.clone();
        let mf = settings.mono_font.clone();
        let ep = settings.ai_endpoint.clone();
        let model = settings.ai_model.clone();
        let key = settings.ai_api_key.clone();
        let sys = settings.ai_custom_system.clone();

        let make_input =
            |placeholder: &'static str, value: String, masked: bool, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = TextInput::new(placeholder, cx);
                    input.set_content(value, cx);
                    input.set_theme_mode(mode, cx);
                    if masked {
                        input.set_masked(true, cx);
                    }
                    input
                })
            };

        Self {
            settings,
            editor,
            focus: cx.focus_handle(),
            active_tab: SettingsTab::Appearance,
            body_font_input: make_input("Noto Sans CJK SC", bf, false, cx),
            mono_font_input: make_input("Maple Mono NF CN", mf, false, cx),
            endpoint_input: make_input("https://api.openai.com/v1", ep, false, cx),
            model_input: make_input("gpt-4o-mini", model, false, cx),
            key_input: make_input("sk-…", key, true, cx),
            system_prompt_input: make_input("可选：如「请用简洁中文输出」", sys, false, cx),
            key_masked: true,
            test_status: None,
            scroll_handle: gpui::ScrollHandle::new(),
            scrollbar: crate::scrollbar::ScrollbarState::new(),
        }
    }

    fn cycle_input_focus(&mut self, _: &TabNext, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_tab {
            SettingsTab::Appearance => {
                if self.body_font_input.focus_handle(cx).is_focused(window) {
                    self.mono_font_input.read(cx).focus(window);
                } else {
                    self.body_font_input.read(cx).focus(window);
                }
            }
            SettingsTab::Ai => {
                if self.endpoint_input.focus_handle(cx).is_focused(window) {
                    self.model_input.read(cx).focus(window);
                } else if self.model_input.focus_handle(cx).is_focused(window) {
                    self.key_input.read(cx).focus(window);
                } else if self.key_input.focus_handle(cx).is_focused(window) {
                    self.system_prompt_input.read(cx).focus(window);
                } else {
                    self.endpoint_input.read(cx).focus(window);
                }
            }
            _ => {}
        }
    }

    fn sync_input_themes(&self, cx: &mut Context<Self>) {
        let mode = self.settings.theme_mode;
        for input in [
            &self.body_font_input,
            &self.mono_font_input,
            &self.endpoint_input,
            &self.model_input,
            &self.key_input,
            &self.system_prompt_input,
        ] {
            input.update(cx, |i, cx| i.set_theme_mode(mode, cx));
        }
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.sync_input_themes(cx);
        self.editor.update(cx, |view, cx| {
            view.apply_settings(self.settings.clone(), cx);
        });
        cx.notify();
    }

    fn sync_text_inputs_to_settings(&mut self, cx: &App) {
        let body_font = self.body_font_input.read(cx).content().trim().to_string();
        if !body_font.is_empty() {
            self.settings.body_font = body_font;
        }
        let mono_font = self.mono_font_input.read(cx).content().trim().to_string();
        if !mono_font.is_empty() {
            self.settings.mono_font = mono_font;
        }
        self.settings.ai_endpoint = self.endpoint_input.read(cx).content().trim().to_string();
        self.settings.ai_model = self.model_input.read(cx).content().trim().to_string();
        self.settings.ai_api_key = self.key_input.read(cx).content().trim().to_string();
        self.settings.ai_custom_system = self
            .system_prompt_input
            .read(cx)
            .content()
            .trim()
            .to_string();
    }

    fn save_all_settings(&mut self, cx: &mut Context<Self>) {
        self.sync_text_inputs_to_settings(cx);
        self.test_status = Some((true, "已保存全部设置".into()));
        self.apply_settings(cx);
    }

    fn reset_editor_defaults(&mut self, cx: &mut Context<Self>) {
        let def = UiSettings::default();
        self.settings.body_font = def.body_font.clone();
        self.settings.mono_font = def.mono_font.clone();
        self.settings.base_font_size = def.base_font_size;
        self.settings.line_height = def.line_height;
        self.settings.editor_max_width = def.editor_max_width;
        self.settings.theme_mode = def.theme_mode;
        self.settings.autosave_delay_ms = def.autosave_delay_ms;
        self.settings.tab_spaces = def.tab_spaces;
        self.settings.focus_mode = def.focus_mode;
        self.settings.typewriter_scroll = def.typewriter_scroll;
        self.settings.restore_session = def.restore_session;
        self.body_font_input
            .update(cx, |i, cx| i.set_content(def.body_font, cx));
        self.mono_font_input
            .update(cx, |i, cx| i.set_content(def.mono_font, cx));
        self.test_status = Some((true, "已恢复默认排版与编辑偏好".into()));
        self.apply_settings(cx);
    }

    fn toggle_key_visibility(
        &mut self,
        _: &MouseDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.key_masked = !self.key_masked;
        let masked = self.key_masked;
        self.key_input.update(cx, |input, cx| {
            input.set_masked(masked, cx);
        });
        cx.notify();
    }

    fn apply_ai_preset(&mut self, preset: &AiPreset, cx: &mut Context<Self>) {
        self.settings.ai_endpoint = preset.endpoint.into();
        self.settings.ai_model = preset.model.into();
        self.endpoint_input
            .update(cx, |i, cx| i.set_content(preset.endpoint, cx));
        self.model_input
            .update(cx, |i, cx| i.set_content(preset.model, cx));
        self.test_status = Some((true, format!("已填入 {} 默认端点与模型", preset.name)));
        self.apply_settings(cx);
    }

    fn test_ai_connection(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let config = nmd_ai::AiConfig {
            endpoint: self.endpoint_input.read(cx).content(),
            model: self.model_input.read(cx).content(),
            api_key: self.key_input.read(cx).content(),
        };
        self.test_status = Some((true, "正在测试连接…".into()));
        cx.notify();

        let bg = cx.background_executor().clone();
        cx.spawn(async move |view, cx| {
            let res = bg
                .spawn(async move {
                    let msg = nmd_ai::ChatMessage {
                        role: "user".into(),
                        content: "Reply OK".into(),
                    };
                    nmd_ai::chat(&config, &[msg])
                })
                .await;
            let status = match res {
                Ok(reply) => {
                    let short: String = reply.trim().chars().take(24).collect();
                    (true, format!("连接成功：{short}"))
                }
                Err(err) => (false, format!("连接失败：{err}")),
            };
            let _ = view.update(cx, |this, cx| {
                this.test_status = Some(status);
                cx.notify();
            });
        })
        .detach();
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

fn config_dir_hint() -> String {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|h| std::path::PathBuf::from(h).join(".config"))
                .unwrap_or_else(|| std::path::PathBuf::from(".config"))
        });
    base.join("nextmd").to_string_lossy().into_owned()
}

fn chip_button(label: impl Into<String>, active: bool, theme: &Theme) -> gpui::Div {
    let mut d = div()
        .px_2p5()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .text_xs()
        .border_1()
        .border_color(rgb(if active { theme.blue } else { theme.overlay }))
        .bg(if active {
            rgba(theme.selection)
        } else {
            rgb(theme.body_bg)
        })
        .text_color(rgb(if active { theme.blue } else { theme.fg }));
    if active {
        d = d.font_weight(gpui::FontWeight(600.));
    }
    d.child(label.into())
}

fn setting_section_title(text: &str, theme: &Theme) -> gpui::Div {
    div()
        .text_sm()
        .font_weight(gpui::FontWeight(600.))
        .text_color(rgb(theme.fg))
        .pb_1()
        .border_b_1()
        .border_color(rgb(theme.overlay))
        .child(text.to_string())
}

fn setting_row(
    label: &str,
    desc: Option<&str>,
    right: gpui::AnyElement,
    theme: &Theme,
) -> gpui::Div {
    let mut left = div().flex().flex_col().gap_0p5().child(
        div()
            .text_sm()
            .text_color(rgb(theme.fg))
            .child(label.to_string()),
    );
    if let Some(d) = desc {
        left = left.child(
            div()
                .text_xs()
                .text_color(rgb(theme.muted))
                .child(d.to_string()),
        );
    }
    div()
        .flex()
        .flex_row()
        .justify_between()
        .items_center()
        .gap_3()
        .py_1p5()
        .child(left)
        .child(right)
}

fn toggle_switch_row(
    label: &str,
    desc: &str,
    enabled: bool,
    theme: &Theme,
    on_click: impl Fn(&mut SettingsWindow, &MouseDownEvent, &mut Window, &mut Context<SettingsWindow>)
    + 'static,
    cx: &mut Context<SettingsWindow>,
) -> gpui::Div {
    let pill = chip_button(if enabled { "已开启" } else { "已关闭" }, enabled, theme)
        .on_mouse_down(MouseButton::Left, cx.listener(on_click));
    setting_row(label, Some(desc), pill.into_any_element(), theme)
}

fn shortcut_row(keys: &str, desc: &str, theme: &Theme) -> gpui::Div {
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
                .child(desc.to_string()),
        )
        .child(
            div()
                .px_2()
                .py_0p5()
                .rounded_sm()
                .bg(rgb(theme.body_bg))
                .border_1()
                .border_color(rgb(theme.overlay))
                .text_xs()
                .text_color(rgb(theme.blue))
                .child(keys.to_string()),
        )
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = theme_for_mode(self.settings.theme_mode, window.appearance());
        let bg = rgb(theme.bg);
        let surface = rgb(theme.surface);
        let body_bg = rgb(theme.body_bg);
        let fg = rgb(theme.fg);
        let muted = rgb(theme.muted);
        let blue = rgb(theme.blue);
        let green = rgb(theme.green);
        let overlay = rgb(theme.overlay);

        let nav_items: Vec<gpui::AnyElement> = SettingsTab::ALL
            .into_iter()
            .map(|tab| {
                let active = self.active_tab == tab;
                let mut item = div()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .cursor_pointer()
                    .text_sm()
                    .bg(if active { body_bg } else { surface })
                    .text_color(if active { blue } else { fg })
                    .hover(|s| s.bg(body_bg));
                if active {
                    item = item
                        .border_l_2()
                        .border_color(blue)
                        .font_weight(gpui::FontWeight(600.));
                }
                item.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        this.test_status = None;
                        this.scroll_handle.set_offset(gpui::point(px(0.), px(0.)));
                        cx.notify();
                    }),
                )
                .child(tab.label())
                .into_any_element()
            })
            .collect();

        let content: gpui::AnyElement = match self.active_tab {
            SettingsTab::Appearance => {
                let size_value = format!("{:.0} px", self.settings.base_font_size);
                let theme_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(ThemeMode::ALL.into_iter().map(|mode| {
                        chip_button(mode.label(), self.settings.theme_mode == mode, &theme)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.theme_mode = mode;
                                    this.apply_settings(cx);
                                }),
                            )
                    }))
                    .into_any_element();

                let body_font_chips = div().flex().flex_row().flex_wrap().gap_1p5().children(
                    BODY_FONT_CANDIDATES.into_iter().map(|font| {
                        chip_button(font, self.settings.body_font == font, &theme).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.settings.body_font = font.into();
                                this.body_font_input
                                    .update(cx, |i, cx| i.set_content(font, cx));
                                this.apply_settings(cx);
                            }),
                        )
                    }),
                );

                let mono_font_chips = div().flex().flex_row().flex_wrap().gap_1p5().children(
                    MONO_FONT_CANDIDATES.into_iter().map(|font| {
                        chip_button(font, self.settings.mono_font == font, &theme).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.settings.mono_font = font.into();
                                this.mono_font_input
                                    .update(cx, |i, cx| i.set_content(font, cx));
                                this.apply_settings(cx);
                            }),
                        )
                    }),
                );

                let font_size_ctrl = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .items_center()
                    .child(chip_button(" − ", false, &theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.settings.base_font_size = (this.settings.base_font_size - 1.0)
                                .clamp(FONT_SIZE_MIN_UI, FONT_SIZE_MAX_UI);
                            this.apply_settings(cx);
                        }),
                    ))
                    .child(
                        div()
                            .min_w(px(46.))
                            .text_center()
                            .text_sm()
                            .child(size_value),
                    )
                    .child(chip_button(" ＋ ", false, &theme).on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.settings.base_font_size = (this.settings.base_font_size + 1.0)
                                .clamp(FONT_SIZE_MIN_UI, FONT_SIZE_MAX_UI);
                            this.apply_settings(cx);
                        }),
                    ))
                    .into_any_element();

                let lh_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(
                        [
                            ("紧凑 1.35", 1.35f32),
                            ("标准 1.45", 1.45),
                            ("舒适 1.65", 1.65),
                            ("宽松 1.85", 1.85),
                        ]
                        .into_iter()
                        .map(|(label, val)| {
                            let active = (self.settings.line_height - val).abs() < 0.03;
                            chip_button(label, active, &theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.line_height = val;
                                    this.apply_settings(cx);
                                }),
                            )
                        }),
                    )
                    .into_any_element();

                let width_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(
                        [
                            ("窄屏 760", 760.0f32),
                            ("标准 920", 920.0),
                            ("宽屏 1140", 1140.0),
                        ]
                        .into_iter()
                        .map(|(label, val)| {
                            let active = (self.settings.editor_max_width - val).abs() < 10.0;
                            chip_button(label, active, &theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.editor_max_width = val;
                                    this.apply_settings(cx);
                                }),
                            )
                        }),
                    )
                    .into_any_element();

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(setting_section_title("主题与文字排版", &theme))
                    .child(setting_row(
                        "外观主题",
                        Some("切换全局暗/亮色主题"),
                        theme_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "基础字号",
                        Some("正文基准字号，标题按比例缩放"),
                        font_size_ctrl,
                        &theme,
                    ))
                    .child(setting_row(
                        "正文行高",
                        Some("调整段落与代码行的垂直行距"),
                        lh_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "版心最大宽度",
                        Some("单栏编辑区居中最大宽度"),
                        width_chips,
                        &theme,
                    ))
                    .child(setting_section_title("正文字体与等宽字体", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("正文字体（点击预设或输入系统字体名）"),
                            )
                            .child(body_font_chips)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .items_center()
                                    .child(self.body_font_input.clone())
                                    .child(chip_button("应用", false, &theme).on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            let v = this
                                                .body_font_input
                                                .read(cx)
                                                .content()
                                                .trim()
                                                .to_string();
                                            if !v.is_empty() {
                                                this.settings.body_font = v;
                                                this.apply_settings(cx);
                                            }
                                        }),
                                    )),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child("代码与等宽字体"))
                            .child(mono_font_chips)
                            .child(
                                div()
                                    .flex()
                                    .flex_row()
                                    .gap_2()
                                    .items_center()
                                    .child(self.mono_font_input.clone())
                                    .child(chip_button("应用", false, &theme).on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            let v = this
                                                .mono_font_input
                                                .read(cx)
                                                .content()
                                                .trim()
                                                .to_string();
                                            if !v.is_empty() {
                                                this.settings.mono_font = v;
                                                this.apply_settings(cx);
                                            }
                                        }),
                                    )),
                            ),
                    )
                    .into_any_element()
            }
            SettingsTab::Editor => {
                let autosave_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(
                        [
                            ("仅手动", 0u64),
                            ("0.8 秒", 800),
                            ("2 秒", 2000),
                            ("5 秒", 5000),
                        ]
                        .into_iter()
                        .map(|(label, ms)| {
                            chip_button(label, self.settings.autosave_delay_ms == ms, &theme)
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.settings.autosave_delay_ms = ms;
                                        this.apply_settings(cx);
                                    }),
                                )
                        }),
                    )
                    .into_any_element();

                let tab_chips =
                    div()
                        .flex()
                        .flex_row()
                        .gap_1p5()
                        .children([("2 空格", 2u8), ("4 空格", 4)].into_iter().map(
                            |(label, sp)| {
                                chip_button(label, self.settings.tab_spaces == sp, &theme)
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(move |this, _, _, cx| {
                                            this.settings.tab_spaces = sp;
                                            this.apply_settings(cx);
                                        }),
                                    )
                            },
                        ))
                        .into_any_element();

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(setting_section_title("编辑与保存行为", &theme))
                    .child(setting_row(
                        "自动保存频率",
                        Some("停止输入后自动写入磁盘与恢复快照"),
                        autosave_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "缩进宽度（Tab）",
                        Some("列表或文本块按 Tab/Shift+Tab 的空格数"),
                        tab_chips,
                        &theme,
                    ))
                    .child(setting_section_title("沉浸写作与启动记忆", &theme))
                    .child(toggle_switch_row(
                        "专注写作模式",
                        "柔和淡化非当前光标所在块的文本，聚焦当下编辑区",
                        self.settings.focus_mode,
                        &theme,
                        |this, _, _, cx| {
                            this.settings.focus_mode = !this.settings.focus_mode;
                            this.apply_settings(cx);
                        },
                        cx,
                    ))
                    .child(toggle_switch_row(
                        "打字机居中滚动",
                        "输入与上下移动光标时尽量让当前行处于视口居中位置",
                        self.settings.typewriter_scroll,
                        &theme,
                        |this, _, _, cx| {
                            this.settings.typewriter_scroll = !this.settings.typewriter_scroll;
                            this.apply_settings(cx);
                        },
                        cx,
                    ))
                    .child(toggle_switch_row(
                        "启动时恢复上次会话",
                        "重新打开软件时自动恢复工作区、标签列表与窗口尺寸",
                        self.settings.restore_session,
                        &theme,
                        |this, _, _, cx| {
                            this.settings.restore_session = !this.settings.restore_session;
                            this.apply_settings(cx);
                        },
                        cx,
                    ))
                    .into_any_element()
            }
            SettingsTab::Ai => {
                let presets =
                    div()
                        .flex()
                        .flex_row()
                        .flex_wrap()
                        .gap_1p5()
                        .children(AI_PRESETS.iter().map(|preset| {
                            let active = self.settings.ai_endpoint == preset.endpoint
                                && self.settings.ai_model == preset.model;
                            chip_button(preset.name, active, &theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.apply_ai_preset(preset, cx);
                                }),
                            )
                        }));

                let temp_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(
                        [("严谨 0.2", 0.2f32), ("平衡 0.5", 0.5), ("创意 0.7", 0.7)]
                            .into_iter()
                            .map(|(label, temp)| {
                                let active = (self.settings.ai_temperature - temp).abs() < 0.05;
                                chip_button(label, active, &theme).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.settings.ai_temperature = temp;
                                        this.apply_settings(cx);
                                    }),
                                )
                            }),
                    )
                    .into_any_element();

                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(setting_section_title("OpenAI 兼容服务预设", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("点击快速填入常用服务端点与默认模型"),
                            )
                            .child(presets),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(div().text_xs().text_color(muted).child("API 端点"))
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
                                div()
                                    .flex()
                                    .flex_row()
                                    .justify_between()
                                    .items_center()
                                    .child(div().text_xs().text_color(muted).child(
                                        "API 密钥（独立 0600 文件存储，不写入 settings.json）",
                                    ))
                                    .child(
                                        chip_button(
                                            if self.key_masked { "显示" } else { "隐藏" },
                                            false,
                                            &theme,
                                        )
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(Self::toggle_key_visibility),
                                        ),
                                    ),
                            )
                            .child(self.key_input.clone()),
                    )
                    .child(setting_row(
                        "采样温度",
                        Some("数值越低续写越稳健，越高越发散"),
                        temp_chips,
                        &theme,
                    ))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("附加写作要求（System Hint）"),
                            )
                            .child(self.system_prompt_input.clone()),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_end()
                            .gap_2()
                            .pt_1()
                            .child(
                                div()
                                    .px_3()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(body_bg)
                                    .text_color(fg)
                                    .text_sm()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(Self::test_ai_connection),
                                    )
                                    .child("测试连接"),
                            )
                            .child(
                                div()
                                    .px_4()
                                    .py_1()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .bg(blue)
                                    .text_color(rgb(theme.bg))
                                    .text_sm()
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| this.save_all_settings(cx)),
                                    )
                                    .child("保存 AI 设置"),
                            ),
                    )
                    .into_any_element()
            }
            SettingsTab::Shortcuts => {
                let cfg_path = config_dir_hint();
                let cfg_copy = cfg_path.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(setting_section_title("文件与工作区", &theme))
                    .child(shortcut_row(
                        "Ctrl+N / Ctrl+O",
                        "新建文档 / 打开文件",
                        &theme,
                    ))
                    .child(shortcut_row("Ctrl+K", "快速切换工作区/最近文件", &theme))
                    .child(shortcut_row(
                        "Ctrl+Tab / Ctrl+Shift+Tab",
                        "切换下一/上一标签页",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+S / Ctrl+Shift+S",
                        "保存 / 另存为",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+P / Ctrl+\\",
                        "分栏预览 / 切换侧边栏",
                        &theme,
                    ))
                    .child(setting_section_title("排版、搜索与 AI", &theme))
                    .child(shortcut_row(
                        "Ctrl+1..6 / Ctrl+0",
                        "1–6 级标题 / 恢复正文",
                        &theme,
                    ))
                    .child(shortcut_row("Ctrl+B / Ctrl+I", "加粗 / 斜体", &theme))
                    .child(shortcut_row("Ctrl+F", "查找替换（支持全词与正则）", &theme))
                    .child(shortcut_row(
                        "Ctrl+Click",
                        "打开超链接或 [[双链笔记]]",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+J / Ctrl+Shift+J",
                        "AI 续写 / 选区润色（Tab 采纳）",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+Shift+P / E / D",
                        "导出 PDF / HTML / DOCX",
                        &theme,
                    ))
                    .child(setting_section_title("关于与配置位置", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .gap_2()
                            .py_1()
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_0p5()
                                    .child(
                                        div().text_sm().child("NextMD · GPU 加速 Markdown 编辑器"),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(muted)
                                            .child(format!("配置目录：{cfg_path}")),
                                    ),
                            )
                            .child(chip_button("复制路径", false, &theme).on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        cfg_copy.clone(),
                                    ));
                                    this.test_status = Some((true, "已复制配置目录路径".into()));
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element()
            }
        };

        div()
            .size_full()
            .on_action(cx.listener(Self::cycle_input_focus))
            .flex()
            .flex_row()
            .bg(bg)
            .text_color(fg)
            .font_family(self.settings.body_font.clone())
            // 左侧分类导航
            .child(
                div()
                    .w(px(164.))
                    .h_full()
                    .p_3()
                    .bg(surface)
                    .border_r_1()
                    .border_color(overlay)
                    .flex()
                    .flex_col()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .child(
                                div()
                                    .px_3()
                                    .py_2()
                                    .text_base()
                                    .font_weight(gpui::FontWeight(600.))
                                    .child("偏好设置"),
                            )
                            .children(nav_items),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .pt_2()
                            .border_t_1()
                            .border_color(overlay)
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_center()
                                    .text_xs()
                                    .bg(body_bg)
                                    .text_color(muted)
                                    .hover(|s| s.text_color(fg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| {
                                            this.reset_editor_defaults(cx)
                                        }),
                                    )
                                    .child("恢复默认排版"),
                            )
                            .child(
                                div()
                                    .px_2p5()
                                    .py_1p5()
                                    .rounded_md()
                                    .cursor_pointer()
                                    .text_center()
                                    .text_xs()
                                    .bg(blue)
                                    .text_color(rgb(theme.bg))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| this.save_all_settings(cx)),
                                    )
                                    .child("保存全部设置"),
                            ),
                    ),
            )
            // 右侧可滚动配置面板
            .child(
                div()
                    .flex_1()
                    .h_full()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div()
                                    .id("settings-scroll-body")
                                    .size_full()
                                    .overflow_y_scroll()
                                    .track_scroll(&self.scroll_handle)
                                    .on_scroll_wheel(cx.listener(|_, _, _, cx| cx.notify()))
                                    .p_6()
                                    .child(content),
                            )
                            .child(crate::scrollbar::Scrollbar::vertical(
                                self.scroll_handle.clone(),
                                self.scrollbar.clone(),
                                &theme,
                            )),
                    )
                    .children(self.test_status.as_ref().map(|(ok, msg)| {
                        div()
                            .px_6()
                            .py_2()
                            .border_t_1()
                            .border_color(overlay)
                            .bg(surface)
                            .text_xs()
                            .text_color(if *ok { green } else { rgb(theme.red) })
                            .child(msg.clone())
                    })),
            )
    }
}

/// 打开设置窗口（app 层调用）。
pub fn open_settings_window(editor: &Entity<crate::block_prototype::BlockPrototype>, cx: &mut App) {
    let bounds = gpui::Bounds::centered(None, size(px(700.), px(560.)), cx);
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
    .ok();
}

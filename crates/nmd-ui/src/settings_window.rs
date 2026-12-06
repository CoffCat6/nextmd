//! 设置窗口（独立分栏窗口，非编辑器内嵌面板）。
//!
//! 从编辑器"查看 / 编辑 -> 偏好设置"打开；采用左侧分类导航 + 右侧可滚动面板布局：
//! - 外观与排版：主题模式、正文字体/等宽字体（快捷候选 + 自定义输入）、字号、行高、版心宽
//! - 编辑与习惯：自动保存延迟、缩进空格数、专注模式、打字机滚动、会话恢复开关
//! - AI 写作：OpenAI / DeepSeek / Ollama / OpenRouter 一键预设、端点/模型/密钥、温度与自定义提示词
//! - 快捷键与关于：常用快捷键速查表、配置路径复制与版本信息

use gpui::{
    App, Context, Entity, FocusHandle, Focusable, MouseButton, MouseDownEvent, Render,
    SharedString, Window, WindowBounds, WindowOptions, deferred, div, prelude::*, px, relative,
    rgb, rgba, size,
};

use crate::text_input::{TabNext, TextInput};
use crate::theme::{
    FONT_SIZE_MAX_UI, FONT_SIZE_MIN_UI, Theme, ThemeMode, UiSettings, theme_for_settings,
};

/// 下拉控件标识（同一时刻至多展开一个）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DropdownId {
    ThemeDark,
    ThemeLight,
    BodyFont,
    MonoFont,
}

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
    /// 当前展开的下拉（主题深/浅、字体正文/等宽）。
    open_dropdown: Option<DropdownId>,
    /// 字体下拉共用的过滤输入框。
    font_filter: Entity<TextInput>,
    /// 系统字体族清单（打开设置窗口时枚举一次，排序去重）。
    font_families: Vec<String>,
    endpoint_input: Entity<TextInput>,
    model_input: Entity<TextInput>,
    key_input: Entity<TextInput>,
    system_prompt_input: Entity<TextInput>,
    key_masked: bool,
    test_status: Option<(bool, String)>,
    scroll_handle: gpui::ScrollHandle,
    scrollbar: crate::scrollbar::ScrollbarState,
    /// 正在录制新键位的命令 id（按下目标组合键后写入覆盖值）。
    recording: Option<&'static str>,
}

impl SettingsWindow {
    pub fn new(
        editor: Entity<crate::block_prototype::BlockPrototype>,
        cx: &mut Context<Self>,
    ) -> Self {
        let settings = editor.read(cx).settings().clone();
        let resolved_theme = crate::theme::theme_for_settings(&settings, cx.window_appearance());
        let ep = settings.ai_endpoint.clone();
        let model = settings.ai_model.clone();
        let key = settings.ai_api_key.clone();
        let sys = settings.ai_custom_system.clone();

        let make_input =
            |placeholder: &'static str, value: String, masked: bool, cx: &mut Context<Self>| {
                cx.new(|cx| {
                    let mut input = TextInput::new(placeholder, cx);
                    input.set_content(value, cx);
                    input.set_theme(resolved_theme, cx);
                    if masked {
                        input.set_masked(true, cx);
                    }
                    input
                })
            };

        // 系统字体族枚举（一次；下拉展示，过滤输入实时筛选）
        let mut font_families = cx.text_system().all_font_names();
        // 保证当前设置值在清单中（未安装的自定义字体也能回显）
        for current in [&settings.body_font, &settings.mono_font] {
            if !font_families.iter().any(|f| f == current) {
                font_families.push(current.clone());
            }
        }
        font_families.sort_by_key(|a| a.to_lowercase());
        font_families.dedup();
        let font_filter = make_input("输入以过滤字体…", String::new(), false, cx);

        Self {
            settings,
            editor,
            focus: cx.focus_handle(),
            active_tab: SettingsTab::Appearance,
            open_dropdown: None,
            font_filter,
            font_families,
            endpoint_input: make_input("https://api.openai.com/v1", ep, false, cx),
            model_input: make_input("gpt-4o-mini", model, false, cx),
            key_input: make_input("sk-…", key, true, cx),
            system_prompt_input: make_input("可选：如「请用简洁中文输出」", sys, false, cx),
            key_masked: true,
            test_status: None,
            scroll_handle: gpui::ScrollHandle::new(),
            scrollbar: crate::scrollbar::ScrollbarState::new(),
            recording: None,
        }
    }

    fn cycle_input_focus(&mut self, _: &TabNext, window: &mut Window, cx: &mut Context<Self>) {
        match self.active_tab {
            SettingsTab::Appearance => {
                self.font_filter.read(cx).focus(window);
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
        let theme = crate::theme::theme_for_settings(&self.settings, cx.window_appearance());
        for input in [
            &self.font_filter,
            &self.endpoint_input,
            &self.model_input,
            &self.key_input,
            &self.system_prompt_input,
        ] {
            input.update(cx, |i, cx| i.set_theme(theme, cx));
        }
    }

    /// 录制界面收到按键：写入覆盖值并把焦点从输入框移开（避免输入法继续吞键）。
    fn capture_recorded_key(
        &mut self,
        event: &gpui::KeyDownEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(command) = self.recording else {
            return;
        };
        // Esc 取消录制；只按修饰键不录
        if event.keystroke.key == "escape" {
            self.recording = None;
            cx.notify();
            return;
        }
        if matches!(
            event.keystroke.key.as_str(),
            "control" | "alt" | "shift" | "super" | "win" | "cmd" | "fn"
        ) {
            return;
        }
        let keys = crate::keymap::keystroke_to_keys(&event.keystroke);
        if let Err(err) = crate::keymap::validate_keys(&keys) {
            self.test_status = Some((false, err));
            cx.notify();
            return;
        }
        self.settings
            .keybindings
            .insert(command.to_string(), keys.clone());
        self.recording = None;
        // 落盘并让编辑器立刻用新键位：与手动改设置同一条路
        self.apply_settings(cx);
        let conflicts = crate::keymap::conflicts(&self.settings.keybindings);
        let message = match conflicts.iter().find(|c| c.commands.contains(&command)) {
            Some(conflict) => format!(
                "已把「{}」改为 {keys}，但它与「{}」冲突",
                crate::keymap::spec(command).map_or(command, |spec| spec.label),
                conflict
                    .commands
                    .iter()
                    .filter(|id| **id != command)
                    .filter_map(|id| crate::keymap::spec(id).map(|spec| spec.label))
                    .collect::<Vec<_>>()
                    .join("、")
            ),
            None => format!(
                "已把「{}」改为 {keys}",
                crate::keymap::spec(command).map_or(command, |spec| spec.label)
            ),
        };
        self.test_status = Some((true, message));
        cx.notify();
    }

    /// 切换界面语言并立即生效（菜单、右键菜单与设置页文案随之刷新）。
    fn set_language(&mut self, language: crate::locale::Language, cx: &mut Context<Self>) {
        self.settings.language = language;
        // apply_settings 会把语言写进编辑器设置（全局生效）并触发重绘
        self.apply_settings(cx);
    }

    /// 当前生效的键位（显示用）：覆盖值或默认值；`None` = 已解绑。
    fn keys_for(&self, id: &str) -> Option<String> {
        crate::keymap::resolved_keys(id, &self.settings.keybindings)
    }

    fn apply_settings(&mut self, cx: &mut Context<Self>) {
        self.sync_input_themes(cx);
        self.editor.update(cx, |view, cx| {
            view.apply_settings(self.settings.clone(), cx);
        });
        cx.notify();
    }

    fn sync_text_inputs_to_settings(&mut self, cx: &App) {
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
        self.settings.theme_dark_id = def.theme_dark_id.clone();
        self.settings.theme_light_id = def.theme_light_id.clone();
        self.settings.autosave_delay_ms = def.autosave_delay_ms;
        self.settings.tab_spaces = def.tab_spaces;
        self.settings.focus_mode = def.focus_mode;
        self.settings.typewriter_scroll = def.typewriter_scroll;
        self.settings.restore_session = def.restore_session;
        self.test_status = Some((true, "已恢复默认排版与编辑偏好".into()));
        self.apply_settings(cx);
    }

    /// 展开/收起一个下拉（展开字体下拉时清空过滤输入）。
    fn toggle_dropdown(&mut self, id: DropdownId, cx: &mut Context<Self>) {
        if self.open_dropdown == Some(id) {
            self.open_dropdown = None;
        } else {
            if matches!(id, DropdownId::BodyFont | DropdownId::MonoFont) {
                self.font_filter.update(cx, |i, cx| i.set_content("", cx));
            }
            self.open_dropdown = Some(id);
        }
        cx.notify();
    }

    fn close_dropdown(&mut self, cx: &mut Context<Self>) {
        if self.open_dropdown.take().is_some() {
            cx.notify();
        }
    }

    /// 下拉按钮（当前值 + 展开箭头；由调用方包进 relative 容器）。
    fn dropdown_button(
        &self,
        id: DropdownId,
        label: &str,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let expanded = self.open_dropdown == Some(id);
        div()
            .min_w(px(230.))
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(rgb(theme.body_bg))
            .text_color(rgb(theme.fg))
            .border_1()
            .border_color(if expanded {
                rgb(theme.blue)
            } else {
                rgb(theme.overlay)
            })
            .hover(|s| s.border_color(rgb(theme.blue)))
            .flex()
            .flex_row()
            .justify_between()
            .items_center()
            .gap_2()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.toggle_dropdown(id, cx)),
            )
            .child(div().flex_1().truncate().child(label.to_string()))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(theme.muted))
                    .child(if expanded { "▲" } else { "▼" }),
            )
            .into_any_element()
    }

    /// 下拉弹出列表（滚动容器；由调用方包进 relative 容器并传入行元素）。
    fn dropdown_popup(
        &self,
        id: DropdownId,
        rows: Vec<gpui::AnyElement>,
        list_id: &'static str,
        width: f32,
        max_h: f32,
        theme: &Theme,
    ) -> Option<gpui::AnyElement> {
        let open = self.open_dropdown == Some(id);
        open.then(|| {
            deferred(
                div()
                    .absolute()
                    .top(relative(1.0))
                    .left_0()
                    .w(px(width))
                    .rounded_md()
                    .bg(rgb(theme.surface))
                    .border_1()
                    .border_color(rgb(theme.overlay))
                    .shadow_lg()
                    .p_1()
                    .child(
                        div()
                            .id(list_id)
                            .max_h(px(max_h))
                            .overflow_y_scroll()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .children(rows),
                    ),
            )
            .with_priority(45)
            .into_any_element()
        })
    }

    /// 主题下拉的一行：名称 + bg/fg/强调色三色预览卡。
    fn theme_row(
        &self,
        entry: &'static crate::theme::ThemeEntry,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::AnyElement {
        let active = match entry.dark {
            true => self.settings.theme_dark_id == entry.id,
            false => self.settings.theme_light_id == entry.id,
        };
        div()
            .id(SharedString::from(format!("theme-row-{}", entry.id)))
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .px_2p5()
            .py_1p5()
            .rounded_md()
            .cursor_pointer()
            .text_sm()
            .bg(if active {
                rgba(theme.selection)
            } else {
                rgb(theme.surface)
            })
            .text_color(rgb(theme.fg))
            .hover(|s| s.bg(rgb(theme.body_bg)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    if entry.dark {
                        this.settings.theme_dark_id = entry.id.into();
                    } else {
                        this.settings.theme_light_id = entry.id.into();
                    }
                    this.open_dropdown = None;
                    this.apply_settings(cx);
                }),
            )
            .child(
                // 三色预览：底色画布 + 文字色点 + 强调色点
                div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .child(
                        div()
                            .size(px(14.))
                            .rounded(px(3.))
                            .bg(rgb(entry.theme.bg))
                            .border_1()
                            .border_color(rgb(theme.overlay)),
                    )
                    .child(div().size(px(14.)).rounded(px(3.)).bg(rgb(entry.theme.fg)))
                    .child(
                        div()
                            .size(px(14.))
                            .rounded(px(3.))
                            .bg(rgb(entry.theme.blue)),
                    ),
            )
            .child(div().flex_1().truncate().child(entry.name))
            .when(active, |row| {
                row.child(div().text_xs().text_color(rgb(theme.blue)).child("✓"))
            })
            .into_any_element()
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

    /// 应用已保存档案：一键切换 endpoint + 模型（密钥沿用当前 secret）。
    fn apply_ai_profile(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(profile) = self.settings.ai_profiles.get(index).cloned() else {
            return;
        };
        self.settings.ai_endpoint = profile.endpoint.clone();
        self.settings.ai_model = profile.model.clone();
        self.endpoint_input
            .update(cx, |i, cx| i.set_content(profile.endpoint, cx));
        self.model_input
            .update(cx, |i, cx| i.set_content(profile.model, cx));
        self.test_status = Some((true, format!("已切换到档案「{}」", profile.name)));
        self.apply_settings(cx);
    }

    /// 把当前 endpoint + 模型保存为档案（同名/同组合覆盖，上限 8 个）。
    fn save_ai_profile(&mut self, _: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let endpoint = self.endpoint_input.read(cx).content().trim().to_string();
        let model = self.model_input.read(cx).content().trim().to_string();
        if endpoint.is_empty() || model.is_empty() {
            self.test_status = Some((false, "端点与模型均不能为空，无法保存档案".into()));
            cx.notify();
            return;
        }
        let name = model.clone();
        if let Some(existing) = self
            .settings
            .ai_profiles
            .iter_mut()
            .find(|p| p.name == name || (p.endpoint == endpoint && p.model == model))
        {
            existing.endpoint = endpoint;
            existing.model = model;
        } else {
            if self.settings.ai_profiles.len() >= 8 {
                self.settings.ai_profiles.remove(0);
            }
            self.settings.ai_profiles.push(crate::theme::AiProfile {
                name,
                endpoint,
                model,
            });
        }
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
    nmd_platform::config_dir().to_string_lossy().into_owned()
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
        let theme = theme_for_settings(&self.settings, window.appearance());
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
                let language_chips = div().flex().flex_row().gap_1p5().children(
                    [
                        crate::locale::Language::Chinese,
                        crate::locale::Language::English,
                    ]
                    .into_iter()
                    .map(|language| {
                        chip_button(language.label(), self.settings.language == language, &theme)
                            .debug_selector(move || format!("language-{}", language.name()))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.set_language(language, cx);
                                }),
                            )
                    }),
                );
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

                // 字体清单按过滤输入实时筛选（最多展示 200 行，滚动查看）
                let font_query = self.font_filter.read(cx).content().to_lowercase();
                let families: Vec<String> = self
                    .font_families
                    .iter()
                    .filter(|f| f.to_lowercase().contains(&font_query))
                    .take(200)
                    .cloned()
                    .collect();
                let body_font_rows: Vec<gpui::AnyElement> = families
                    .iter()
                    .enumerate()
                    .map(|(idx, family)| {
                        let family = family.clone();
                        let family_for_listener = family.clone();
                        let active = self.settings.body_font == family;
                        div()
                            .id(("font-row-body", idx))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .text_sm()
                            .bg(if active {
                                rgba(theme.selection)
                            } else {
                                rgb(theme.surface)
                            })
                            .text_color(rgb(theme.fg))
                            .hover(|s| s.bg(rgb(theme.body_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.body_font = family_for_listener.clone();
                                    this.open_dropdown = None;
                                    this.apply_settings(cx);
                                }),
                            )
                            .child(div().flex_1().truncate().child(family))
                            .when(active, |row| {
                                row.child(div().text_xs().text_color(rgb(theme.blue)).child("✓"))
                            })
                            .into_any_element()
                    })
                    .collect();
                let mono_font_rows: Vec<gpui::AnyElement> = families
                    .iter()
                    .enumerate()
                    .map(|(idx, family)| {
                        let family = family.clone();
                        let family_for_listener = family.clone();
                        let active = self.settings.mono_font == family;
                        div()
                            .id(("font-row-mono", idx))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .px_2p5()
                            .py_1p5()
                            .rounded_md()
                            .cursor_pointer()
                            .text_sm()
                            .bg(if active {
                                rgba(theme.selection)
                            } else {
                                rgb(theme.surface)
                            })
                            .text_color(rgb(theme.fg))
                            .hover(|s| s.bg(rgb(theme.body_bg)))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, _, _, cx| {
                                    this.settings.mono_font = family_for_listener.clone();
                                    this.open_dropdown = None;
                                    this.apply_settings(cx);
                                }),
                            )
                            .child(div().flex_1().truncate().child(family))
                            .when(active, |row| {
                                row.child(div().text_xs().text_color(rgb(theme.blue)).child("✓"))
                            })
                            .into_any_element()
                    })
                    .collect();
                let dark_theme_rows: Vec<gpui::AnyElement> = crate::theme::THEMES
                    .iter()
                    .filter(|entry| entry.dark)
                    .map(|entry| self.theme_row(entry, &theme, cx))
                    .collect();
                let light_theme_rows: Vec<gpui::AnyElement> = crate::theme::THEMES
                    .iter()
                    .filter(|entry| !entry.dark)
                    .map(|entry| self.theme_row(entry, &theme, cx))
                    .collect();
                let body_font_popup = self.dropdown_popup(
                    DropdownId::BodyFont,
                    body_font_rows,
                    "font-list-body",
                    300.,
                    260.,
                    &theme,
                );
                let mono_font_popup = self.dropdown_popup(
                    DropdownId::MonoFont,
                    mono_font_rows,
                    "font-list-mono",
                    300.,
                    260.,
                    &theme,
                );
                let dark_theme_popup = self.dropdown_popup(
                    DropdownId::ThemeDark,
                    dark_theme_rows,
                    "theme-list-dark",
                    280.,
                    280.,
                    &theme,
                );
                let light_theme_popup = self.dropdown_popup(
                    DropdownId::ThemeLight,
                    light_theme_rows,
                    "theme-list-light",
                    280.,
                    280.,
                    &theme,
                );

                let body_font_dropdown = div()
                    .relative()
                    .child(self.dropdown_button(
                        DropdownId::BodyFont,
                        &self.settings.body_font,
                        &theme,
                        cx,
                    ))
                    .children(body_font_popup)
                    .into_any_element();
                let mono_font_dropdown = div()
                    .relative()
                    .child(self.dropdown_button(
                        DropdownId::MonoFont,
                        &self.settings.mono_font,
                        &theme,
                        cx,
                    ))
                    .children(mono_font_popup)
                    .into_any_element();
                let dark_theme_dropdown = div()
                    .relative()
                    .child(
                        self.dropdown_button(
                            DropdownId::ThemeDark,
                            crate::theme::theme_by_id(&self.settings.theme_dark_id)
                                .map(|e| e.name)
                                .unwrap_or(self.settings.theme_dark_id.as_str()),
                            &theme,
                            cx,
                        ),
                    )
                    .children(dark_theme_popup)
                    .into_any_element();
                let light_theme_dropdown = div()
                    .relative()
                    .child(
                        self.dropdown_button(
                            DropdownId::ThemeLight,
                            crate::theme::theme_by_id(&self.settings.theme_light_id)
                                .map(|e| e.name)
                                .unwrap_or(self.settings.theme_light_id.as_str()),
                            &theme,
                            cx,
                        ),
                    )
                    .children(light_theme_popup)
                    .into_any_element();
                // 字体过滤输入框仅在字体下拉展开时展示
                let font_filter_box = div()
                    .relative()
                    .child(self.font_filter.clone())
                    .children(
                        matches!(
                            self.open_dropdown,
                            Some(DropdownId::BodyFont) | Some(DropdownId::MonoFont)
                        )
                        .then(|| {
                            div()
                                .mt_1()
                                .text_xs()
                                .text_color(rgb(theme.muted))
                                .child(format!(
                                    "共 {} 个系统字体，输入实时过滤",
                                    self.font_families.len()
                                ))
                        }),
                    )
                    .into_any_element();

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
                    .child(setting_section_title("界面语言 / Language", &theme))
                    .child(setting_row(
                        "界面语言",
                        Some("切换后立即生效；菜单与快捷键页跟随"),
                        language_chips.into_any_element(),
                        &theme,
                    ))
                    .child(setting_section_title("主题与文字排版", &theme))
                    .child(setting_row(
                        "模式",
                        Some("跟随系统 / 强制亮色 / 强制暗色"),
                        theme_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "暗色主题",
                        Some("暗色模式下使用的配色（含跟随系统时系统为深色的情形）"),
                        dark_theme_dropdown,
                        &theme,
                    ))
                    .child(setting_row(
                        "亮色主题",
                        Some("亮色模式下使用的配色"),
                        light_theme_dropdown,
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
                    .child(setting_section_title("字体", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("正文字体（系统全部字体，输入实时过滤）"),
                            )
                            .child(font_filter_box)
                            .child(body_font_dropdown),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(muted)
                                    .child("代码与等宽字体（同一过滤清单）"),
                            )
                            .child(mono_font_dropdown),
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
                    .child(toggle_switch_row(
                        "显示行号栏",
                        "在版心左侧显示文档行号，代码块里另外显示块内行号",
                        self.settings.show_line_numbers,
                        &theme,
                        |this, _, _, cx| {
                            this.settings.show_line_numbers = !this.settings.show_line_numbers;
                            this.apply_settings(cx);
                        },
                        cx,
                    ))
                    .child(toggle_switch_row(
                        "代码块自动换行",
                        "关闭后长代码行不折行（放进代码块卡片里裁掉右侧）",
                        self.settings.code_wrap,
                        &theme,
                        |this, _, _, cx| {
                            this.settings.code_wrap = !this.settings.code_wrap;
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

                let token_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children([256u32, 512, 1024, 2048].into_iter().map(|tokens| {
                        let active = self.settings.ai_max_tokens == tokens;
                        chip_button(tokens.to_string().as_str(), active, &theme).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.settings.ai_max_tokens = tokens;
                                this.apply_settings(cx);
                            }),
                        )
                    }))
                    .into_any_element();

                let ctx_before_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children([1000u32, 2000, 4000, 8000].into_iter().map(|chars| {
                        let active = self.settings.ai_context_before == chars;
                        chip_button(chars.to_string().as_str(), active, &theme).on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                this.settings.ai_context_before = chars;
                                this.apply_settings(cx);
                            }),
                        )
                    }))
                    .into_any_element();

                let ctx_after_chips = div()
                    .flex()
                    .flex_row()
                    .gap_1p5()
                    .children(
                        [("关", 0u32), ("200", 200), ("400", 400), ("800", 800)]
                            .into_iter()
                            .map(|(label, chars)| {
                                let active = self.settings.ai_context_after == chars;
                                chip_button(label, active, &theme).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.settings.ai_context_after = chars;
                                        this.apply_settings(cx);
                                    }),
                                )
                            }),
                    )
                    .into_any_element();

                let profiles_row = div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .gap_1p5()
                    .children(
                        self.settings
                            .ai_profiles
                            .iter()
                            .enumerate()
                            .map(|(idx, p)| {
                                let label = format!("{} ({})", p.name, p.model);
                                let active = self.settings.ai_endpoint == p.endpoint
                                    && self.settings.ai_model == p.model;
                                chip_button(&label, active, &theme).on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _, _, cx| {
                                        this.apply_ai_profile(idx, cx);
                                    }),
                                )
                            }),
                    )
                    .child(
                        chip_button("＋ 保存当前为档案", false, &theme)
                            .on_mouse_down(MouseButton::Left, cx.listener(Self::save_ai_profile)),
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
                    .child(setting_row(
                        "生成长度 max_tokens",
                        Some("单次生成的 token 上限；润色会按选区长度自适应放大"),
                        token_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "续写上下文（光标前）",
                        Some("送入模型的光标前文本字符数上限"),
                        ctx_before_chips,
                        &theme,
                    ))
                    .child(setting_row(
                        "续写上下文（光标后）",
                        Some("附带的光标后文本字符数，帮助衔接且不重复"),
                        ctx_after_chips,
                        &theme,
                    ))
                    .child(setting_section_title("我的 AI 档案", &theme))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1p5()
                            .child(div().text_xs().text_color(muted).child(
                                "保存常用 endpoint + 模型组合，点击一键切换；密钥沿用当前保存",
                            ))
                            .child(profiles_row),
                    )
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
                // 可自定义的命令表：按分组列出，点键位进入录制，冲突实时标红
                let mut rows: Vec<gpui::AnyElement> = Vec::new();
                let conflicts = crate::keymap::conflicts(&self.settings.keybindings);
                let mut last_category = "";
                for command in crate::keymap::COMMANDS {
                    if command.category != last_category {
                        last_category = command.category;
                        rows.push(
                            setting_section_title(command.display_category(), &theme)
                                .into_any_element(),
                        );
                    }
                    let keys = self.keys_for(command.id);
                    let recording = self.recording == Some(command.id);
                    let conflicted = conflicts
                        .iter()
                        .any(|conflict| conflict.commands.contains(&command.id));
                    let id = command.id;
                    let mut badge = div()
                        .debug_selector(move || format!("keymap-{id}-keys"))
                        .px_2()
                        .py_0p5()
                        .rounded_sm()
                        .border_1()
                        .min_w(px(96.))
                        .text_center()
                        .text_xs()
                        .cursor_pointer();
                    badge = if recording {
                        badge
                            .bg(rgba(theme.selection))
                            .border_color(blue)
                            .text_color(blue)
                    } else if conflicted {
                        badge
                            .bg(rgb(theme.body_bg))
                            .border_color(rgb(theme.red))
                            .text_color(rgb(theme.red))
                    } else {
                        badge
                            .bg(rgb(theme.body_bg))
                            .border_color(overlay)
                            .text_color(blue)
                    };
                    let bound = keys.is_some();
                    let label = if recording {
                        "按下新键位…（Esc 取消）".to_string()
                    } else {
                        keys.clone().unwrap_or_else(|| "未绑定".to_string())
                    };
                    let note = if command.note.is_empty() {
                        command.display_label().to_string()
                    } else {
                        crate::locale::tr2(
                            "{}（{}）",
                            "{} ({})",
                            command.display_label(),
                            command.note,
                        )
                    };
                    rows.push(
                        div()
                            .debug_selector(move || format!("keymap-{}", command.id))
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .py_1()
                            .child(div().flex_1().text_sm().text_color(fg).child(note))
                            .child(
                                div().flex().flex_row().gap_1().items_center().child(
                                    badge
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, window, cx| {
                                                this.recording = Some(id);
                                                // 焦点移到窗口根部：之后的按键由 capture_recorded_key 接住
                                                window.blur();
                                                this.test_status = Some((
                                                    true,
                                                    "按下要绑定的组合键（Esc 取消）".to_string(),
                                                ));
                                                cx.notify();
                                            }),
                                        )
                                        .child(label),
                                ),
                            )
                            .when(bound, |row| {
                                let id = command.id;
                                row.child(
                                    div()
                                        .px_1p5()
                                        .py_0p5()
                                        .rounded_sm()
                                        .text_xs()
                                        .cursor_pointer()
                                        .text_color(muted)
                                        .hover(|s| s.text_color(fg))
                                        .on_mouse_down(
                                            MouseButton::Left,
                                            cx.listener(move |this, _, _, cx| {
                                                this.settings
                                                    .keybindings
                                                    .insert(id.to_string(), String::new());
                                                this.apply_settings(cx);
                                                this.test_status =
                                                    Some((true, "已解绑该快捷键".to_string()));
                                                cx.notify();
                                            }),
                                        )
                                        .child("解绑"),
                                )
                            })
                            .into_any_element(),
                    );
                }
                let reset_keys = div()
                    .px_2p5()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .text_xs()
                    .text_color(muted)
                    .hover(|s| s.text_color(fg))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, _, cx| {
                            this.settings.keybindings.clear();
                            this.apply_settings(cx);
                            this.test_status = Some((true, "已恢复默认键位".to_string()));
                            cx.notify();
                        }),
                    )
                    .child("全部恢复默认");
                let cfg_path = config_dir_hint();
                let cfg_copy = cfg_path.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2p5()
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .justify_between()
                            .items_center()
                            .child(setting_section_title("快捷键（点键位可重新录入）", &theme))
                            .child(reset_keys),
                    )
                    .children(rows)
                    .child(setting_section_title("固定键位（不可修改）", &theme))
                    .child(shortcut_row(
                        "Ctrl+N / Ctrl+O",
                        "新建文档 / 打开文件",
                        &theme,
                    ))
                    .child(shortcut_row("Ctrl+K", "快速切换工作区/最近文件", &theme))
                    .child(shortcut_row(
                        "Ctrl+Tab / Ctrl+Shift+Tab",
                        "切换下一/上一标签页（标签可拖拽重排）",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+W / Ctrl+Shift+T",
                        "关闭当前标签 / 恢复刚关闭的标签",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+G",
                        "跳转到指定行（42 或 42:8 行:列）",
                        &theme,
                    ))
                    .child(shortcut_row(
                        "Ctrl+= / Ctrl+- / Ctrl+Shift+0",
                        "放大 / 缩小 / 重置字号",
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
                    .child(shortcut_row(
                        "Ctrl+Shift+C / M",
                        "插入代码块 / 数学公式块（Alt+M 行内公式，$$+Enter 自动补全）",
                        &theme,
                    ))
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
            .relative()
            .size_full()
            .on_action(cx.listener(Self::cycle_input_focus))
            .on_key_down(cx.listener(Self::capture_recorded_key))
            .flex()
            .flex_row()
            .bg(bg)
            .text_color(fg)
            .font_family(self.settings.body_font.clone())
            // 下拉展开时的点击遮罩（priority 40 < 弹窗 45，弹窗保持可点）
            .children(self.open_dropdown.is_some().then(|| {
                deferred(div().absolute().inset_0().occlude().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, _, cx| this.close_dropdown(cx)),
                ))
                .with_priority(40)
                .into_any_element()
            }))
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

#[cfg(test)]
mod keymap_ui_tests {
    //! 快捷键页的无窗口测试：列表渲染、点击进入录制、冲突与解绑。

    use super::*;
    use gpui::{AppContext, TestAppContext, VisualTestContext};

    fn open_shortcuts_tab(cx: &mut TestAppContext) -> (Entity<SettingsWindow>, VisualTestContext) {
        let (window, test_cx) = cx.add_window_view(|_, cx| {
            let editor = cx.new(crate::block_prototype::BlockPrototype::new);
            let mut settings = SettingsWindow::new(editor, cx);
            settings.active_tab = SettingsTab::Shortcuts;
            settings
        });
        // 借出的是测试上下文的 `&mut`：克隆一份自己持有
        let mut visual = test_cx.clone();
        draw(&mut visual);
        (window, visual)
    }

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear());
        cx.run_until_parked();
    }

    fn bounds(
        cx: &mut VisualTestContext,
        name: &'static str,
    ) -> Option<gpui::Bounds<gpui::Pixels>> {
        cx.debug_bounds(name)
    }

    #[gpui::test]
    fn shortcuts_tab_lists_every_customizable_command(cx: &mut TestAppContext) {
        // apply_settings 会写全局界面语言：与语言用例串行
        let _guard = crate::locale::test_lock();
        let (_window, mut cx) = open_shortcuts_tab(cx);
        for command in crate::keymap::COMMANDS {
            // 选择器是动态拼的：逐条查，避免借用逃逸
            let row = bounds(&mut cx, leak(format!("keymap-{}", command.id)))
                .unwrap_or_else(|| panic!("快捷键页缺少 {} 这一行", command.id));
            let badge = bounds(&mut cx, leak(format!("keymap-{}-keys", command.id)))
                .unwrap_or_else(|| panic!("{} 没有键位按钮", command.id));
            assert!(row.size.height > gpui::px(8.));
            assert!(
                badge.origin.x > row.origin.x,
                "{} 的键位按钮应排在名字右边",
                command.id
            );
        }
    }

    /// 测试里用的选择器是拼出来的：`debug_bounds` 要 `&'static str`，这里泄漏一份。
    fn leak(name: String) -> &'static str {
        Box::leak(name.into_boxed_str())
    }

    #[gpui::test]
    fn clicking_a_binding_starts_recording(cx: &mut TestAppContext) {
        // apply_settings 会写全局界面语言：与语言用例串行
        let _guard = crate::locale::test_lock();
        let (window, mut cx) = open_shortcuts_tab(cx);
        // 点第一行（「保存」）：窗口只有一屏高，下面的行要滚动才看得到
        let badge = bounds(&mut cx, "keymap-save-keys").expect("保存应有键位按钮");
        cx.simulate_click(badge.center(), Default::default());
        draw(&mut cx);
        let (recording, settings) =
            window.read_with(&cx, |this, _| (this.recording, this.settings.clone()));
        assert_eq!(recording, Some("save"));
        assert_eq!(
            crate::keymap::resolved_keys("save", &settings.keybindings).as_deref(),
            Some("secondary-s"),
            "还没按键时保持原键位"
        );
    }

    #[gpui::test]
    fn unbinding_a_command_removes_only_its_keys(cx: &mut TestAppContext) {
        // apply_settings 会写全局界面语言：与语言用例串行
        let _guard = crate::locale::test_lock();
        let (window, mut cx) = open_shortcuts_tab(cx);
        cx.update(|_, cx| {
            window.update(cx, |this, cx| {
                this.settings
                    .keybindings
                    .insert("bold".into(), String::new());
                this.apply_settings(cx);
            })
        });
        let settings = window.read_with(&cx, |this, _| this.settings.clone());
        assert_eq!(
            crate::keymap::resolved_keys("bold", &settings.keybindings),
            None
        );
        assert_eq!(
            crate::keymap::resolved_keys("italic", &settings.keybindings).as_deref(),
            Some("secondary-i"),
            "只影响这一条命令"
        );
    }

    #[gpui::test]
    fn conflicts_are_reported_after_a_duplicate_binding(cx: &mut TestAppContext) {
        // apply_settings 会写全局界面语言：与语言用例串行
        let _guard = crate::locale::test_lock();
        let (window, mut cx) = open_shortcuts_tab(cx);
        cx.update(|_, cx| {
            window.update(cx, |this, cx| {
                this.settings
                    .keybindings
                    .insert("bold".into(), "secondary-i".into());
                this.apply_settings(cx);
            })
        });
        let conflicts = window.read_with(&cx, |this, _| {
            crate::keymap::conflicts(&this.settings.keybindings)
        });
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].commands, vec!["bold", "italic"]);
    }
}

#[cfg(test)]
mod language_ui_tests {
    //! 界面语言切换的无窗口测试：点 English 后菜单文案与设置项跟着变。

    use super::*;
    use crate::locale::{Language, language, set_language};
    use gpui::{AppContext, TestAppContext, VisualTestContext};

    fn draw(cx: &mut VisualTestContext) {
        cx.update(|window, cx| window.draw(cx).clear());
        cx.run_until_parked();
    }

    fn open_settings(cx: &mut TestAppContext) -> (Entity<SettingsWindow>, VisualTestContext) {
        let (window, test_cx) = cx.add_window_view(|_, cx| {
            let editor = cx.new(crate::block_prototype::BlockPrototype::new);
            SettingsWindow::new(editor, cx)
        });
        let mut visual = test_cx.clone();
        draw(&mut visual);
        (window, visual)
    }

    #[gpui::test]
    fn switching_language_applies_immediately(cx: &mut TestAppContext) {
        let _guard = crate::locale::test_lock();
        set_language(Language::Chinese);
        let (window, mut cx) = open_settings(cx);
        // 两个语言选项都渲染出来。点击改为直接调用同一方法：不同平台的窗口尺寸与
        // 滚动位置会让坐标点击不稳定，而这条用例要验的是语言切换本身。
        assert!(cx.debug_bounds("language-zh").is_some(), "应有中文选项");
        assert!(cx.debug_bounds("language-en").is_some(), "应有英文选项");

        window.update(&mut cx, |this, cx| this.set_language(Language::English, cx));
        draw(&mut cx);
        let settings = window.read_with(&cx, |this, _| this.settings.clone());
        assert_eq!(settings.language, Language::English);
        assert_eq!(language(), Language::English);
        assert_eq!(crate::block_prototype::menu_i18n_for_test("保存"), "Save");

        // 切回中文
        window.update(&mut cx, |this, cx| this.set_language(Language::Chinese, cx));
        assert_eq!(language(), Language::Chinese);
        assert_eq!(crate::block_prototype::menu_i18n_for_test("保存"), "保存");
    }
}

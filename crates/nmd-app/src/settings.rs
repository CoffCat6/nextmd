//! 设置持久化（计划书 P1：设置面板——字体、主题）。
//!
//! 非敏感设置存储于 `~/.config/nextmd/settings.json`（serde_json）；
//! `ai_api_key` 独立存储于 `$XDG_DATA_HOME/nextmd/secret`（Unix 权限 `0600`），
//! 永不以明文落盘在 `settings.json` 中（并自动迁移旧版明文密钥）。

use std::fs;
use std::path::{Path, PathBuf};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

use serde::{Deserialize, Serialize};

/// 用户设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// 正文字体族。
    pub body_font: String,
    /// 等宽字体族（代码块/行内代码）。
    pub mono_font: String,
    /// 基础字号（px，正文；标题按比例缩放）。
    pub base_font_size: f32,
    /// 行高倍率。
    pub line_height: f32,
    /// 编辑区最大版心宽度（px）。
    pub editor_max_width: f32,
    /// 主题覆盖：system / light / dark。
    pub theme_override: String,
    /// 暗色族主题 id（见 nmd-ui theme::THEMES）。
    #[serde(default = "default_theme_dark")]
    pub theme_dark: String,
    /// 亮色族主题 id（见 nmd-ui theme::THEMES）。
    #[serde(default = "default_theme_light")]
    pub theme_light: String,
    /// 自动保存防抖毫秒（0 = 关闭）。
    pub autosave_delay_ms: u64,
    /// 列表/段落缩进空格数（2 或 4）。
    pub tab_spaces: u8,
    /// 专注模式开关。
    pub focus_mode: bool,
    /// 打字机滚动开关。
    pub typewriter_scroll: bool,
    /// 代码块自动换行开关（默认开启：长行折行）。
    #[serde(default = "default_true")]
    pub code_wrap: bool,
    /// 启动时是否恢复上次会话。
    pub restore_session: bool,
    /// 是否显示行号栏（默认关闭）。
    #[serde(default)]
    pub show_line_numbers: bool,
    /// 用户改过的快捷键：命令 id → 键位串（空串表示解绑）。
    #[serde(default)]
    pub keybindings: std::collections::BTreeMap<String, String>,
    /// 界面语言：`zh` / `en`（空或未知按中文）。
    #[serde(default)]
    pub language: String,
    /// AI API 端点。
    pub ai_endpoint: String,
    /// AI 模型名。
    pub ai_model: String,
    /// AI API 密钥（反序列化兼容旧配置文件，序列化跳过；独立保存在 secret 文件）。
    #[serde(default, skip_serializing)]
    pub ai_api_key: String,
    /// AI 采样随机度。
    pub ai_temperature: f32,
    /// 附加 AI 系统写作要求。
    pub ai_custom_system: String,
    /// 续写/生成 max_tokens。
    #[serde(default = "default_ai_max_tokens")]
    pub ai_max_tokens: u32,
    /// 续写上下文截断（光标前，字符数）。
    #[serde(default = "default_ai_context_before")]
    pub ai_context_before: u32,
    /// 续写上下文截断（光标后，字符数）。
    #[serde(default = "default_ai_context_after")]
    pub ai_context_after: u32,
    /// 用户保存的 AI 服务档案（endpoint + model；密钥不在档案内）。
    #[serde(default)]
    pub ai_profiles: Vec<ProfileEntry>,
    /// 设置结构版本（迁移链依据；缺失视为 v1 旧格式）。
    #[serde(default = "default_settings_version")]
    pub version: u32,
}

/// 当前设置结构版本。字段新增默认向后兼容；破坏性变更时在此挂迁移函数。
pub const SETTINGS_VERSION: u32 = 2;

/// 反序列化默认：旧格式文件无 version 字段，视为 v1（当前版本新写文件总是显式带版本）。
fn default_settings_version() -> u32 {
    1
}

/// 档案持久化条目。
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ProfileEntry {
    pub name: String,
    pub endpoint: String,
    pub model: String,
}

fn default_ai_max_tokens() -> u32 {
    512
}
fn default_ai_context_before() -> u32 {
    2000
}
fn default_ai_context_after() -> u32 {
    400
}
fn default_true() -> bool {
    true
}
fn default_theme_dark() -> String {
    "tokyo-night".into()
}
fn default_theme_light() -> String {
    "crisp-paper".into()
}

/// 平台默认正文字体（跨平台适配 D7）：缺字体时由渲染回退链兜底。
fn default_body_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "PingFang SC"
    } else if cfg!(target_os = "windows") {
        "Microsoft YaHei"
    } else {
        "Noto Sans CJK SC"
    }
}

/// 平台默认等宽字体（跨平台适配 D7）。
fn default_mono_font() -> &'static str {
    if cfg!(target_os = "macos") {
        "Menlo"
    } else if cfg!(target_os = "windows") {
        "Cascadia Code"
    } else {
        "Maple Mono NF CN"
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            body_font: default_body_font().into(),
            mono_font: default_mono_font().into(),
            base_font_size: 18.0,
            line_height: 1.45,
            editor_max_width: 920.0,
            theme_override: "system".into(),
            theme_dark: default_theme_dark(),
            theme_light: default_theme_light(),
            autosave_delay_ms: 800,
            tab_spaces: 2,
            focus_mode: false,
            typewriter_scroll: false,
            code_wrap: true,
            restore_session: true,
            show_line_numbers: false,
            keybindings: Default::default(),
            language: "zh".to_string(),
            ai_endpoint: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_api_key: String::new(),
            ai_temperature: 0.5,
            ai_custom_system: String::new(),
            ai_max_tokens: default_ai_max_tokens(),
            ai_context_before: default_ai_context_before(),
            ai_context_after: default_ai_context_after(),
            ai_profiles: Vec::new(),
            version: SETTINGS_VERSION,
        }
    }
}

impl Settings {
    /// 转换为 UI 层设置快照。
    pub fn to_ui(&self) -> nmd_ui::theme::UiSettings {
        nmd_ui::theme::UiSettings {
            body_font: self.body_font.clone(),
            mono_font: self.mono_font.clone(),
            base_font_size: self.base_font_size.clamp(12.0, 28.0),
            line_height: self.line_height.clamp(1.2, 2.2),
            editor_max_width: self.editor_max_width.clamp(640.0, 1400.0),
            theme_mode: nmd_ui::theme::ThemeMode::from_name(&self.theme_override),
            theme_dark_id: self.theme_dark.clone(),
            theme_light_id: self.theme_light.clone(),
            autosave_delay_ms: self.autosave_delay_ms,
            tab_spaces: if self.tab_spaces >= 4 { 4 } else { 2 },
            focus_mode: self.focus_mode,
            typewriter_scroll: self.typewriter_scroll,
            code_wrap: self.code_wrap,
            restore_session: self.restore_session,
            show_line_numbers: self.show_line_numbers,
            keybindings: self.keybindings.clone().into_iter().collect(),
            language: nmd_ui::locale::Language::from_name(&self.language),
            ai_endpoint: self.ai_endpoint.clone(),
            ai_model: self.ai_model.clone(),
            ai_api_key: self.ai_api_key.clone(),
            // 上限与 nmd-ai::commands 的请求侧 clamp(0.0, 1.5) 保持一致
            ai_temperature: self.ai_temperature.clamp(0.0, 1.5),
            ai_custom_system: self.ai_custom_system.clone(),
            ai_max_tokens: self.ai_max_tokens.clamp(64, 2048),
            ai_context_before: self.ai_context_before.clamp(200, 8000),
            ai_context_after: self.ai_context_after.clamp(0, 2000),
            ai_profiles: self
                .ai_profiles
                .iter()
                .map(|p| nmd_ui::theme::AiProfile {
                    name: p.name.clone(),
                    endpoint: p.endpoint.clone(),
                    model: p.model.clone(),
                })
                .collect(),
        }
    }

    /// 从 UI 层设置快照回写持久化结构。
    pub fn from_ui(ui: &nmd_ui::theme::UiSettings) -> Self {
        Self {
            body_font: ui.body_font.clone(),
            mono_font: ui.mono_font.clone(),
            base_font_size: ui.base_font_size,
            line_height: ui.line_height,
            editor_max_width: ui.editor_max_width,
            theme_override: match ui.theme_mode {
                nmd_ui::theme::ThemeMode::Light => "light".into(),
                nmd_ui::theme::ThemeMode::Dark => "dark".into(),
                nmd_ui::theme::ThemeMode::System => "system".into(),
            },
            theme_dark: ui.theme_dark_id.clone(),
            theme_light: ui.theme_light_id.clone(),
            autosave_delay_ms: ui.autosave_delay_ms,
            tab_spaces: ui.tab_spaces,
            focus_mode: ui.focus_mode,
            typewriter_scroll: ui.typewriter_scroll,
            code_wrap: ui.code_wrap,
            restore_session: ui.restore_session,
            show_line_numbers: ui.show_line_numbers,
            language: ui.language.name().to_string(),
            keybindings: ui
                .keybindings
                .iter()
                .map(|(id, keys)| (id.clone(), keys.clone()))
                .collect(),
            ai_endpoint: ui.ai_endpoint.clone(),
            ai_model: ui.ai_model.clone(),
            ai_api_key: ui.ai_api_key.clone(),
            ai_temperature: ui.ai_temperature,
            ai_custom_system: ui.ai_custom_system.clone(),
            ai_max_tokens: ui.ai_max_tokens,
            ai_context_before: ui.ai_context_before,
            ai_context_after: ui.ai_context_after,
            ai_profiles: ui
                .ai_profiles
                .iter()
                .map(|p| ProfileEntry {
                    name: p.name.clone(),
                    endpoint: p.endpoint.clone(),
                    model: p.model.clone(),
                })
                .collect(),
            version: SETTINGS_VERSION,
        }
    }
}

/// 配置目录（委托 nmd-platform 的平台约定，Linux 为 `$XDG_CONFIG_HOME/nextmd`）。
pub fn config_dir() -> PathBuf {
    nmd_platform::config_dir()
}

/// 密钥目录（委托 nmd-platform 的平台约定，Linux 为 `$XDG_DATA_HOME/nextmd`）。
pub fn secret_dir() -> PathBuf {
    nmd_platform::data_dir()
}

/// 读取设置；缺失/损坏回退默认，并读取/迁移隔离密钥文件。
pub fn load_settings() -> Settings {
    load_settings_in_with_secret(&config_dir(), &secret_dir())
}

/// 保存设置（明文 JSON 与 `0600` 密钥文件分开落盘）。
pub fn save_settings(settings: &Settings) -> std::io::Result<()> {
    save_settings_in_with_secret(&config_dir(), &secret_dir(), settings)
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

fn secret_file(dir: &Path) -> PathBuf {
    dir.join("secret")
}

fn write_secret_file(dir: &Path, key: &str) -> std::io::Result<()> {
    let target = secret_file(dir);
    let trimmed = key.trim();
    if trimmed.is_empty() {
        match fs::remove_file(&target) {
            Ok(()) => return Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    fs::create_dir_all(dir)?;
    #[cfg(unix)]
    let _ = fs::set_permissions(dir, fs::Permissions::from_mode(0o700));
    let tmp = dir.join("secret.tmp");
    fs::write(&tmp, trimmed)?;
    #[cfg(unix)]
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600))?;
    fs::rename(&tmp, target)
}

fn write_settings_json(dir: &Path, settings: &Settings) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(settings)?;
    crate::storage::atomic_write_bytes(&settings_file(dir), json.as_bytes())
}

#[allow(dead_code)]
pub(crate) fn load_settings_in(dir: &Path) -> Settings {
    load_settings_in_with_secret(dir, dir)
}

#[allow(dead_code)]
pub(crate) fn save_settings_in(dir: &Path, settings: &Settings) -> std::io::Result<()> {
    save_settings_in_with_secret(dir, dir, settings)
}

pub(crate) fn load_settings_in_with_secret(config: &Path, secret: &Path) -> Settings {
    let raw = fs::read_to_string(settings_file(config)).ok();
    let parsed = raw
        .as_deref()
        .and_then(|text| serde_json::from_str::<Settings>(text).ok());
    let mut settings = match (parsed, raw.as_deref()) {
        (Some(s), _) => s,
        // 解析失败（损坏/字段类型变更）：备份原文后回退默认，不再静默丢弃用户痕迹
        (None, Some(text)) if !text.trim().is_empty() => {
            let _ = fs::write(settings_file(config).with_extension("bak"), text);
            Settings::default()
        }
        _ => Settings::default(),
    };

    // 版本迁移链：低于当前版本时标准化字段并重写（未来破坏性变更在此挂迁移函数）
    if settings.version < SETTINGS_VERSION {
        settings.version = SETTINGS_VERSION;
        let _ = write_settings_json(config, &settings);
    }

    let legacy_key = std::mem::take(&mut settings.ai_api_key);
    let sec_path = secret_file(secret);
    if let Ok(stored) = fs::read_to_string(&sec_path) {
        let trimmed = stored.trim();
        if !trimmed.is_empty() {
            settings.ai_api_key = trimmed.to_string();
        }
    }
    // 兼容迁移：旧版本将密钥明文保存在 settings.json 中，读取后转存到 0600 密钥文件并重写净化 JSON。
    if settings.ai_api_key.is_empty() && !legacy_key.trim().is_empty() {
        settings.ai_api_key = legacy_key.trim().to_string();
        let _ = write_secret_file(secret, &settings.ai_api_key);
        let _ = write_settings_json(config, &settings);
    } else if !legacy_key.is_empty() && fs::read_to_string(&sec_path).is_ok() {
        // 若密钥已在新文件，仍清理旧 settings.json 残留的明文字段。
        let _ = write_settings_json(config, &settings);
    }

    settings
}

pub(crate) fn save_settings_in_with_secret(
    config: &Path,
    secret: &Path,
    settings: &Settings,
) -> std::io::Result<()> {
    write_settings_json(config, settings)?;
    write_secret_file(secret, &settings.ai_api_key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("nextmd-settings-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip_and_secret_file_permissions() {
        let cfg = temp_dir("roundtrip-cfg");
        let sec = temp_dir("roundtrip-sec");
        let settings = Settings {
            body_font: "LXGW WenKai Screen".into(),
            base_font_size: 20.0,
            theme_override: "dark".into(),
            ai_api_key: "sk-secret-test-key".into(),
            ..Default::default()
        };
        save_settings_in_with_secret(&cfg, &sec, &settings).unwrap();

        let raw_json = fs::read_to_string(cfg.join("settings.json")).unwrap();
        assert!(
            !raw_json.contains("sk-secret-test-key"),
            "API key 不得明文落盘在 settings.json 中"
        );
        #[cfg(unix)]
        {
            let mode = fs::metadata(sec.join("secret"))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "secret 文件权限应为 0600");
        }
        assert_eq!(load_settings_in_with_secret(&cfg, &sec), settings);
    }

    #[test]
    fn corrupt_settings_file_backs_up_and_falls_back_to_defaults() {
        let cfg = temp_dir("corrupt-cfg");
        let sec = temp_dir("corrupt-sec");
        fs::write(cfg.join("settings.json"), "{ broken json !!!").unwrap();

        let loaded = load_settings_in_with_secret(&cfg, &sec);
        assert_eq!(loaded, Settings::default(), "损坏文件应回退默认");
        // 原文备份保留（用户痕迹不丢）
        let backup = fs::read_to_string(cfg.join("settings.bak")).unwrap();
        assert_eq!(backup, "{ broken json !!!");
    }

    #[test]
    fn legacy_settings_file_gets_version_stamp() {
        let cfg = temp_dir("version-cfg");
        let sec = temp_dir("version-sec");
        // 旧版 settings.json（无 version 字段，v1 格式）
        fs::write(
            cfg.join("settings.json"),
            r#"{"body_font":"Old Font","base_font_size":16.0}"#,
        )
        .unwrap();

        let loaded = load_settings_in_with_secret(&cfg, &sec);
        assert_eq!(loaded.body_font, "Old Font");
        assert_eq!(loaded.version, SETTINGS_VERSION, "应补版本戳");
        // 已重写为带版本的规范 JSON
        let raw = fs::read_to_string(cfg.join("settings.json")).unwrap();
        assert!(raw.contains("\"version\": 2"), "应回写版本化 JSON：{raw}");
    }

    #[test]
    fn migrates_legacy_plaintext_key_to_secret_file() {
        let cfg = temp_dir("migrate-cfg");
        let sec = temp_dir("migrate-sec");
        fs::write(
            cfg.join("settings.json"),
            r#"{"body_font":"TestFont","ai_api_key":"sk-legacy-plain"}"#,
        )
        .unwrap();

        let loaded = load_settings_in_with_secret(&cfg, &sec);
        assert_eq!(loaded.ai_api_key, "sk-legacy-plain");
        assert_eq!(loaded.body_font, "TestFont");

        let rewritten = fs::read_to_string(cfg.join("settings.json")).unwrap();
        assert!(!rewritten.contains("sk-legacy-plain"));
        assert_eq!(
            fs::read_to_string(sec.join("secret")).unwrap(),
            "sk-legacy-plain"
        );
        // 兼容旧配置补全扩展默认值并支持双向 UI 转换
        assert!((loaded.line_height - 1.45).abs() < 1e-4);
        assert!(loaded.restore_session);
        let ui = loaded.to_ui();
        assert_eq!(Settings::from_ui(&ui).body_font, "TestFont");
    }

    #[test]
    fn missing_file_falls_back_to_default() {
        let dir = temp_dir("missing");
        assert_eq!(load_settings_in(&dir), Settings::default());
    }

    #[test]
    fn corrupt_file_falls_back_to_default() {
        let dir = temp_dir("corrupt");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("settings.json"), "{ 不是 json").unwrap();
        assert_eq!(load_settings_in(&dir), Settings::default());
    }
}

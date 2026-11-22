//! 设置持久化（计划书 P1：设置面板——字体、主题）。
//!
//! 存储于 `~/.config/nextmd/settings.json`（serde_json）；缺失字段
//! 回退默认值，解析失败整体回退默认。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 用户设置。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// 正文字体族。
    pub body_font: String,
    /// 等宽字体族（代码块/行内代码）。
    pub mono_font: String,
    /// 基础字号（px，正文；标题按比例缩放）。
    pub base_font_size: f32,
    /// 主题覆盖：system / light / dark。
    pub theme_override: String,
    /// AI API 端点。
    pub ai_endpoint: String,
    /// AI 模型名。
    pub ai_model: String,
    /// AI API 密钥。
    pub ai_api_key: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            body_font: "Noto Sans CJK SC".into(),
            mono_font: "Maple Mono NF CN".into(),
            base_font_size: 18.0,
            theme_override: "system".into(),
            ai_endpoint: "https://api.openai.com/v1".into(),
            ai_model: "gpt-4o-mini".into(),
            ai_api_key: String::new(),
        }
    }
}

/// 配置目录（`$XDG_CONFIG_HOME/nextmd`）。
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::var_os("HOME")
                .map(|h| PathBuf::from(h).join(".config"))
                .unwrap_or_else(|| PathBuf::from(".config"))
        });
    base.join("nextmd")
}

/// 读取设置；缺失/损坏回退默认。
pub fn load_settings() -> Settings {
    load_settings_in(&config_dir())
}

/// 保存设置。
pub fn save_settings(settings: &Settings) -> std::io::Result<()> {
    save_settings_in(&config_dir(), settings)
}

fn settings_file(dir: &Path) -> PathBuf {
    dir.join("settings.json")
}

pub(crate) fn load_settings_in(dir: &Path) -> Settings {
    fs::read_to_string(settings_file(dir))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub(crate) fn save_settings_in(dir: &Path, settings: &Settings) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let json = serde_json::to_string_pretty(settings)?;
    let tmp = dir.join("settings.json.tmp");
    fs::write(&tmp, json)?;
    fs::rename(&tmp, settings_file(dir))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "nextmd-settings-test-{tag}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn roundtrip() {
        let dir = temp_dir("roundtrip");
        let mut settings = Settings::default();
        settings.body_font = "LXGW WenKai Screen".into();
        settings.base_font_size = 20.0;
        settings.theme_override = "dark".into();
        save_settings_in(&dir, &settings).unwrap();
        assert_eq!(load_settings_in(&dir), settings);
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

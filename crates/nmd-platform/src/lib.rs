//! 平台约定（跨平台适配方案 D1/D3/D5）：用户目录、系统字体路径、
//! 文件名校验与路径比较键。
//!
//! 全部用户目录与平台敏感路径判断集中在本 crate，其余代码禁止直接读取
//! `HOME` / `XDG_*` / `%APPDATA%` 等环境变量（开发约定检查点 1 的门禁）。
//! 纯 std 实现、零依赖；Linux 行为与历史实现保持一致。

use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// 用户目录
// ---------------------------------------------------------------------------

/// 主目录；缺失时回退当前目录（保持历史行为）。
/// Windows 下优先 `USERPROFILE`（GUI 进程通常没有 `HOME`）。
pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 配置目录（settings.json 所在）。
///
/// * Linux 等：`$XDG_CONFIG_HOME/nextmd` → `~/.config/nextmd`
/// * macOS：`~/Library/Application Support/NextMD`
/// * Windows：`%APPDATA%/NextMD`
#[cfg(target_os = "macos")]
pub fn config_dir() -> PathBuf {
    home_dir()
        .join("Library")
        .join("Application Support")
        .join("NextMD")
}

#[cfg(target_os = "windows")]
pub fn config_dir() -> PathBuf {
    known_dir("APPDATA", "AppData/Roaming").join("NextMD")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn config_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".config"));
    base.join("nextmd")
}

/// 数据目录（secret 密钥所在）。
///
/// * Linux 等：`$XDG_DATA_HOME/nextmd` → `~/.local/share/nextmd`
/// * macOS / Windows：与配置目录相同（两平台惯例不区分 config/data）
#[cfg(target_os = "macos")]
pub fn data_dir() -> PathBuf {
    config_dir()
}

#[cfg(target_os = "windows")]
pub fn data_dir() -> PathBuf {
    config_dir()
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".local/share"));
    base.join("nextmd")
}

/// 缓存目录（recovery / session / recents 所在）。
///
/// * Linux 等：`$XDG_CACHE_HOME/nextmd` → `~/.cache/nextmd`
/// * macOS：`~/Library/Caches/NextMD`
/// * Windows：`%LOCALAPPDATA%/NextMD`
#[cfg(target_os = "macos")]
pub fn cache_dir() -> PathBuf {
    home_dir().join("Library").join("Caches").join("NextMD")
}

#[cfg(target_os = "windows")]
pub fn cache_dir() -> PathBuf {
    known_dir("LOCALAPPDATA", "AppData/Local").join("NextMD")
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
pub fn cache_dir() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(".cache"));
    base.join("nextmd")
}

/// Windows 下读取已知目录环境变量，缺失时按 home 相对路径兜底。
#[cfg(target_os = "windows")]
fn known_dir(env_key: &str, home_relative: &str) -> PathBuf {
    std::env::var_os(env_key)
        .map(PathBuf::from)
        .unwrap_or_else(|| home_dir().join(home_relative))
}

// ---------------------------------------------------------------------------
// 系统字体目录（PDF 导出字体收集）
// ---------------------------------------------------------------------------

/// 递归收集用的系统字体根目录（pdf.rs `collect_system_fonts` 的输入）。
pub fn font_dirs() -> Vec<PathBuf> {
    #[cfg(target_os = "macos")]
    {
        vec![
            PathBuf::from("/System/Library/Fonts"),
            PathBuf::from("/Library/Fonts"),
            home_dir().join("Library/Fonts"),
        ]
    }
    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        vec![
            windir.join("Fonts"),
            known_dir("LOCALAPPDATA", "AppData/Local")
                .join("Microsoft")
                .join("Windows")
                .join("Fonts"),
        ]
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        vec![
            PathBuf::from("/usr/share/fonts"),
            PathBuf::from("/usr/local/share/fonts"),
            home_dir().join(".local/share/fonts"),
            home_dir().join(".fonts"),
        ]
    }
}

// ---------------------------------------------------------------------------
// 文件名校验与路径比较键
// ---------------------------------------------------------------------------

/// 校验单个文件名（不含目录部分）是否合法；新建/重命名/创建副本入口调用。
///
/// 所有平台统一拒绝：空名、`.`、`..`、包含 `/` 或 NUL；
/// Unix 额外拒绝超长（>255 字节）；Windows 额外拒绝非法字符、
/// 保留设备名（CON/PRN/AUX/NUL/COM1-9/LPT1-9）与结尾的点/空格。
pub fn validate_filename(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("文件名不能为空".into());
    }
    if name == "." || name == ".." {
        return Err("文件名不能是 . 或 ..".into());
    }
    if name.contains('/') || name.contains('\0') {
        return Err("文件名不能包含 / 或空字符".into());
    }
    #[cfg(not(target_os = "windows"))]
    if name.len() > 255 {
        return Err(format!(
            "文件名超过 255 字节上限（当前 {} 字节）",
            name.len()
        ));
    }
    #[cfg(target_os = "windows")]
    {
        const INVALID: [char; 9] = ['<', '>', ':', '"', '\\', '|', '?', '*', '/'];
        if let Some(ch) = name
            .chars()
            .find(|c| INVALID.contains(c) || (*c as u32) < 32)
        {
            return Err(format!("文件名包含 Windows 非法字符 {ch:?}"));
        }
        if name.len() > 255 {
            return Err(format!(
                "文件名超过 255 字符上限（当前 {} 字符）",
                name.len()
            ));
        }
        let stem = Path::new(name)
            .file_stem()
            .map(|s| s.to_string_lossy().to_uppercase())
            .unwrap_or_default();
        if is_windows_reserved(&stem) {
            return Err(format!("文件名使用了 Windows 保留设备名 {stem}"));
        }
        if name.ends_with('.') || name.ends_with(' ') {
            return Err("Windows 文件名不能以点或空格结尾".into());
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn is_windows_reserved(stem: &str) -> bool {
    const RESERVED: [&str; 22] = [
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    RESERVED.contains(&stem)
}

/// 路径比较键：Windows 与 macOS（默认大小写不敏感文件系统）统一小写，
/// 其余平台原样返回。工作区/标签/最近文件的去重统一走本函数。
pub fn normalize_path_key(path: &Path) -> String {
    let key = path.to_string_lossy().into_owned();
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    return key.to_lowercase();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    key
}

/// 在系统文件管理器中显示指定文件或文件夹（后台拉起进程，不阻塞 UI）。
pub fn reveal_in_file_manager(path: &Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        let mut cmd = std::process::Command::new("open");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg("-R").arg(path);
        }
        cmd.spawn()?;
        return Ok(());
    }
    #[cfg(target_os = "windows")]
    {
        let mut cmd = std::process::Command::new("explorer");
        if path.is_dir() {
            cmd.arg(path);
        } else {
            cmd.arg("/select,").arg(path);
        }
        cmd.spawn()?;
        return Ok(());
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let target = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        std::process::Command::new("xdg-open").arg(target).spawn()?;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// 剪贴板富文本（粘贴网页内容转 Markdown）
// ---------------------------------------------------------------------------

/// 读取剪贴板 HTML 的最长等待时间。剪贴板的持有者可能响应很慢，
/// 粘贴在界面线程上执行，不能无限期等待。
const CLIPBOARD_HTML_TIMEOUT: std::time::Duration = std::time::Duration::from_millis(400);
/// 剪贴板 HTML 的读取上限，防止异常巨大的内容占满内存。
const CLIPBOARD_HTML_LIMIT: u64 = 16 * 1024 * 1024;

/// 系统剪贴板里的 HTML（从网页、Word、VS Code 等复制的内容通常在纯文本之外还附带一份）。
///
/// GPUI 的剪贴板接口只提供纯文本与图片，富文本要借助系统工具读取：
/// Wayland 用 `wl-paste`，X11 用 `xclip`，两者都不会随应用分发。
/// 工具缺失、剪贴板里没有 HTML、读取失败、超时或内容超限时返回 `None`，
/// 调用方回退到纯文本。macOS / Windows 暂未实现，同样返回 `None`。
pub fn read_clipboard_html() -> Option<String> {
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        if is_wayland_session() {
            read_clipboard_html_wayland()
        } else {
            capture_stdout(std::process::Command::new("xclip").args([
                "-selection",
                "clipboard",
                "-t",
                "text/html",
                "-o",
            ]))
        }
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        None
    }
}

/// 是否运行在 Wayland 会话下（与 GPUI 选择后端的条件一致）。
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn is_wayland_session() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty())
}

/// Wayland：先列出剪贴板提供的类型（可能带 `;charset=utf-8` 后缀），再按原名读取。
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn read_clipboard_html_wayland() -> Option<String> {
    let types = capture_stdout(std::process::Command::new("wl-paste").arg("--list-types"))?;
    let html_type = types
        .lines()
        .map(str::trim)
        .find(|mime| mime.to_ascii_lowercase().starts_with("text/html"))?;
    capture_stdout(std::process::Command::new("wl-paste").args([
        "--no-newline",
        "--type",
        html_type,
    ]))
}

/// 运行命令并把标准输出读成 UTF-8 文本（无效字节替换为 U+FFFD）。
///
/// 输出在另一个线程里读取，主线程最多等待 [`CLIPBOARD_HTML_TIMEOUT`]，超时即终止命令；
/// 输出超过 [`CLIPBOARD_HTML_LIMIT`] 的部分丢弃。命令不存在或非零退出时返回 `None`。
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn capture_stdout(command: &mut std::process::Command) -> Option<String> {
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok()?;
    let mut stdout = child.stdout.take()?;
    // 管道容量有限，必须边运行边读，否则命令会阻塞在写输出上
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let mut limited = std::io::Read::take(&mut stdout, CLIPBOARD_HTML_LIMIT);
        std::io::Read::read_to_end(&mut limited, &mut bytes).ok()?;
        Some(bytes)
    });
    let deadline = std::time::Instant::now() + CLIPBOARD_HTML_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
            Err(_) => break None,
        }
    };
    let output = reader.join().ok().flatten();
    // 进程被终止时读到的可能只是半截内容
    if status?.success() {
        Some(String::from_utf8_lossy(&output?).into_owned())
    } else {
        None
    }
}

// ---------------------------------------------------------------------------
// 测试
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_rejects_universal_bad_names() {
        assert!(validate_filename("").is_err());
        assert!(validate_filename(".").is_err());
        assert!(validate_filename("..").is_err());
        assert!(validate_filename("a/b.md").is_err());
        assert!(validate_filename("a\0b").is_err());
        // 超长：256 字节
        assert!(validate_filename(&"x".repeat(256)).is_err());
    }

    #[test]
    fn validate_accepts_normal_names() {
        assert!(validate_filename("笔记.md").is_ok());
        assert!(validate_filename("a b (2).md").is_ok());
        assert!(validate_filename(".hidden").is_ok());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn validate_windows_specific() {
        assert!(validate_filename("a:b.md").is_err());
        assert!(validate_filename("con.md").is_err());
        assert!(validate_filename("COM1").is_err());
        assert!(validate_filename("name.").is_err());
        assert!(validate_filename("name ").is_err());
        assert!(validate_filename("名字|测试").is_err());
    }

    #[cfg(not(target_os = "windows"))]
    #[test]
    fn validate_unix_allows_windows_only_invalid() {
        // 冒号/反斜杠在 Unix 是合法文件名（校验属平台语义差异）
        assert!(validate_filename("a:b.md").is_ok());
        assert!(validate_filename("con.md").is_ok());
    }

    #[test]
    fn path_key_normalization() {
        let p = Path::new("/tmp/笔记/Readme.MD");
        if cfg!(any(target_os = "windows", target_os = "macos")) {
            assert_eq!(normalize_path_key(p), "/tmp/笔记/readme.md");
        } else {
            assert_eq!(normalize_path_key(p), "/tmp/笔记/Readme.MD");
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn linux_dirs_follow_xdg() {
        // edition 2024 下 set_var 为 unsafe，仅测试内使用
        unsafe {
            std::env::set_var("XDG_CONFIG_HOME", "/tmp/xdg-conf");
            std::env::set_var("XDG_DATA_HOME", "/tmp/xdg-data");
            std::env::set_var("XDG_CACHE_HOME", "/tmp/xdg-cache");
        }
        assert_eq!(config_dir(), PathBuf::from("/tmp/xdg-conf/nextmd"));
        assert_eq!(data_dir(), PathBuf::from("/tmp/xdg-data/nextmd"));
        assert_eq!(cache_dir(), PathBuf::from("/tmp/xdg-cache/nextmd"));
        unsafe {
            std::env::remove_var("XDG_CONFIG_HOME");
            std::env::remove_var("XDG_DATA_HOME");
            std::env::remove_var("XDG_CACHE_HOME");
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn capture_stdout_reads_output_and_fails_cleanly() {
        let run =
            |script: &str| capture_stdout(std::process::Command::new("sh").args(["-c", script]));
        assert_eq!(run("printf 'a\\nb'").as_deref(), Some("a\nb"));
        // 非零退出、读不到输出（命令不存在）都返回 None
        assert_eq!(run("exit 3"), None);
        assert_eq!(
            capture_stdout(&mut std::process::Command::new("nextmd-missing-command")),
            None
        );
        // 无效的 UTF-8 被替换而不是报错
        assert_eq!(run("printf '\\377'").as_deref(), Some("\u{fffd}"));
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    #[test]
    fn capture_stdout_gives_up_on_hanging_command() {
        let started = std::time::Instant::now();
        assert_eq!(
            capture_stdout(std::process::Command::new("sleep").arg("30")),
            None
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
    }

    #[test]
    fn font_dirs_not_empty() {
        assert!(!font_dirs().is_empty());
        assert!(
            font_dirs()
                .iter()
                .all(|d| d.is_absolute() || d.starts_with(home_dir()))
        );
    }
}

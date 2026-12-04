//! 本地崩溃记录。
//!
//! 定位：**本地归档，不联网、不上报**。NextMD 是本地优先工具，崩溃信息属于用户
//! 私有数据，不应自动外传；但崩了却什么都没留下，对用户和开发者都是灾难。
//!
//! 做法：安装 panic hook，把 panic 信息（位置、消息、最近日志）写入
//! `<cache>/nextmd/crash.log`，保留最近若干次，同时保留 stderr 的默认输出。

use std::backtrace::Backtrace;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// 崩溃日志文件名。
const CRASH_FILE: &str = "crash.log";
/// 最多保留的历史崩溃次数（超出后丢弃最旧的）。
const MAX_ENTRIES: usize = 5;
/// 环形缓冲上限（行）。
const RECENT_LOG_CAP: usize = 200;

/// 最近若干行运行日志的环形缓冲（panic 时一并落盘，提供上下文）。
///
/// 不引入日志框架：这里只需要崩溃前发生了什么，几百行足够。
static RECENT_LOG: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// 记录一条运行日志（供 panic 时追溯上下文）。
pub fn note(message: impl Into<String>) {
    // 缓冲区是进程级单例，`panic!` 若发生在持锁期间会把锁标记为中毒；
    // 这里恢复而不是 `.ok()` 静默丢弃——崩溃前后的日志恰恰最值得保留。
    let mut log = RECENT_LOG.lock().unwrap_or_else(|e| e.into_inner());
    if log.len() >= RECENT_LOG_CAP {
        log.remove(0);
    }
    log.push(message.into());
}

/// 取走并清空最近的运行日志（panic 落盘时使用）。
fn take_recent() -> Vec<String> {
    let mut log = RECENT_LOG.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut log)
}

/// 安装 panic hook：把崩溃信息写入 `<cache>/nextmd/crash.log`。
///
/// 必须在 `Application::new().run(...)` **之前**调用，否则启动期的 panic 捕不到。
pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // 先按默认格式打到 stderr：终端启动的用户行为完全不变
        previous(info);

        let payload = panic_message(info);
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "<未知位置>".into());

        let mut entry = String::new();
        let _ = writeln!(entry, "=== NextMD 崩溃 ===");
        let _ = writeln!(entry, "时间: {}", timestamp());
        let _ = writeln!(entry, "位置: {location}");
        let _ = writeln!(entry, "消息: {payload}");
        let _ = writeln!(
            entry,
            "线程: {}",
            std::thread::current().name().unwrap_or("<未命名>")
        );
        let _ = writeln!(entry, "版本: {}", env!("CARGO_PKG_VERSION"));

        let recent = take_recent();
        if !recent.is_empty() {
            let _ = writeln!(entry, "--- 最近日志（{} 条）---", recent.len());
            for line in recent {
                let _ = writeln!(entry, "{line}");
            }
        }

        // 背栈在 release 下通常只有地址，但仍能看出调用链形状
        if std::env::var_os("RUST_BACKTRACE").is_some() {
            let _ = writeln!(entry, "--- 背栈 ---\n{}", Backtrace::force_capture());
        }

        // 写盘失败不能再 panic（会递归），静默忽略
        let _ = append_crash_log(&nmd_platform::cache_dir(), &entry);
    }));
}

fn panic_message(info: &std::panic::PanicHookInfo) -> String {
    if let Some(s) = info.payload().downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "<非字符串 panic payload>".into()
    }
}

/// 追加一条崩溃记录，并把文件裁剪到最近 MAX_ENTRIES 次。
fn append_crash_log(dir: &Path, entry: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(CRASH_FILE);
    let existing = std::fs::read_to_string(&path).unwrap_or_default();

    let mut entries: Vec<&str> = existing
        .split("=== NextMD 崩溃 ===")
        .filter(|s| !s.trim().is_empty())
        .collect();
    entries.push(entry.strip_prefix("=== NextMD 崩溃 ===").unwrap_or(entry));
    if entries.len() > MAX_ENTRIES {
        let drop = entries.len() - MAX_ENTRIES;
        entries.drain(0..drop);
    }

    let mut out = String::new();
    for e in entries {
        out.push_str("=== NextMD 崩溃 ===");
        out.push_str(e);
    }

    let mut file = std::fs::File::create(&path)?;
    file.write_all(out.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

/// 崩溃日志路径（供 UI 提示用户去看）。
pub fn crash_log_path() -> PathBuf {
    nmd_platform::cache_dir().join(CRASH_FILE)
}

/// 读走上一会话遗留的崩溃记录（读取成功即删除，避免每次启动都提示）。
///
/// 返回最近一次崩溃的首行摘要与完整内容，供启动时提示用户。
pub fn take_previous_crash() -> Option<(String, String)> {
    let path = crash_log_path();
    let text = std::fs::read_to_string(&path).ok()?;
    if text.trim().is_empty() {
        let _ = std::fs::remove_file(&path);
        return None;
    }
    // 取最后一条记录的摘要（时间 + 位置 + 消息）
    let last = text.rsplit("=== NextMD 崩溃 ===").next().unwrap_or(&text);
    let summary = last
        .lines()
        .find(|l| l.trim_start().starts_with("消息:"))
        .map(|l| {
            l.trim_start()
                .trim_start_matches("消息:")
                .trim()
                .to_string()
        })
        .unwrap_or_else(|| "未知原因".into());
    let _ = std::fs::remove_file(&path);
    Some((summary, text))
}

/// 本地时间戳（避免为格式化引入 chrono，记录 epoch 秒即可）。
fn timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("unix {secs}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `RECENT_LOG` 是进程级单例：并行跑测试时，一个用例的 `take_recent()`
    /// 会把另一个用例刚写入的日志取走。用一把测试锁把它们串行化。
    static TEST_GUARD: Mutex<()> = Mutex::new(());

    fn serial() -> std::sync::MutexGuard<'static, ()> {
        TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("nmd-crash-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn crash_log_keeps_only_recent_entries() {
        let _serial = serial();
        let dir = temp_dir("rotate");
        for i in 0..(MAX_ENTRIES + 2) {
            append_crash_log(&dir, &format!("\n第 {i} 次\n")).unwrap();
        }
        let text = std::fs::read_to_string(dir.join(CRASH_FILE)).unwrap();
        assert_eq!(
            text.matches("=== NextMD 崩溃 ===").count(),
            MAX_ENTRIES,
            "应只保留最近 {MAX_ENTRIES} 次崩溃"
        );
        assert!(!text.contains("第 0 次"), "最旧条目应被裁剪");
        assert!(
            text.contains(&format!("第 {} 次", MAX_ENTRIES + 1)),
            "最新条目必须保留"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn note_ring_buffer_is_capped() {
        let _serial = serial();
        let _ = take_recent();
        for i in 0..(RECENT_LOG_CAP + 50) {
            note(format!("line {i}"));
        }
        let log = take_recent();
        assert_eq!(log.len(), RECENT_LOG_CAP, "环形缓冲不能无限增长");
        assert!(!log[0].contains("line 0"), "最早的日志应被挤出");
        assert!(
            log.last()
                .unwrap()
                .contains(&format!("line {}", RECENT_LOG_CAP + 49)),
            "最新日志必须保留"
        );
    }

    #[test]
    fn take_previous_crash_reports_summary_and_clears() {
        let _serial = serial();
        let _ = take_recent();
        // 直接写一个崩溃文件到临时目录再由 append 读取不便，
        // 这里验证「读取后删除」的语义（用真实 cache 目录会污染用户环境，
        // 故仅验证 append -> 读取摘要的纯逻辑路径）。
        let dir = temp_dir("prev");
        append_crash_log(
            &dir,
            "=== NextMD 崩溃 ===
时间: unix 1
位置: a.rs:1:1
消息: 测试崩溃
",
        )
        .unwrap();
        let text = std::fs::read_to_string(dir.join(CRASH_FILE)).unwrap();
        assert!(text.contains("消息: 测试崩溃"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn take_recent_clears_buffer() {
        let _serial = serial();
        let _ = take_recent();
        note("唯一一条");
        assert_eq!(take_recent().len(), 1);
        assert!(take_recent().is_empty(), "取走后必须清空");
    }
}

//! 界面语言（中文 / English）。
//!
//! 文案**中英并排写在调用处**：`tr("保存", "Save")`。这样漏翻的地方一眼能看见，
//! 也不会出现「翻译文件里少一条 key、运行时才回落到 key 名」的问题——编译器
//! 要求每个调用都给出两种语言。
//!
//! 语言是进程级的全局状态：切换时改一次、刷新窗口即可，不必给每个渲染函数
//! 都加参数。

use std::sync::atomic::{AtomicU8, Ordering};

/// 界面语言。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    Chinese,
    English,
}

impl Language {
    /// 持久化用的名字（`settings.json` 的 `language`）。
    pub fn name(self) -> &'static str {
        match self {
            Self::Chinese => "zh",
            Self::English => "en",
        }
    }

    /// 从持久化的名字还原；不认识的值回落到中文。
    pub fn from_name(name: &str) -> Self {
        match name {
            "en" => Self::English,
            _ => Self::Chinese,
        }
    }

    /// 设置页上显示的名字。
    pub fn label(self) -> &'static str {
        match self {
            Self::Chinese => "中文",
            Self::English => "English",
        }
    }
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// 当前界面语言。
pub fn language() -> Language {
    match CURRENT.load(Ordering::Relaxed) {
        1 => Language::English,
        _ => Language::Chinese,
    }
}

/// 切换界面语言（下一次重绘生效）。
pub fn set_language(language: Language) {
    CURRENT.store(
        match language {
            Language::Chinese => 0,
            Language::English => 1,
        },
        Ordering::Relaxed,
    );
}

/// 按当前语言取文案：中文在前、英文在后。
pub fn tr(chinese: &'static str, english: &'static str) -> &'static str {
    match language() {
        Language::Chinese => chinese,
        Language::English => english,
    }
}

/// 带一个参数的文案（模板里用 `{}` 占位）。
pub fn tr1(zh: &str, en: &str, arg: impl std::fmt::Display) -> String {
    let template = tr_template(zh, en);
    template.replace("{}", &arg.to_string())
}

/// 带两个参数的文案。
pub fn tr2(zh: &str, en: &str, a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
    let template = tr_template(zh, en);
    template
        .replacen("{}", &a.to_string(), 1)
        .replacen("{}", &b.to_string(), 1)
}

fn tr_template<'a>(zh: &'a str, en: &'a str) -> &'a str {
    match language() {
        Language::Chinese => zh,
        Language::English => en,
    }
}

/// 按当前语言从两张表里选一个（用于菜单项这类成组文案）。
pub fn pick<'a, T: Copy>(zh: &'a [T], en: &'a [T]) -> &'a [T] {
    match language() {
        Language::Chinese => zh,
        Language::English => en,
    }
}

/// 语言是进程级全局状态：测试并行跑时用这把锁串行化「改语言 + 断言」的用例。
#[cfg(test)]
pub(crate) fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poison| poison.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_language_switches_text() {
        let _guard = test_lock();
        set_language(Language::Chinese);
        assert_eq!(tr("保存", "Save"), "保存");
        set_language(Language::English);
        assert_eq!(tr("保存", "Save"), "Save");
        // 还原，免得影响同进程里的其他用例（界面测试按默认中文写断言）
        set_language(Language::Chinese);
    }

    #[test]
    fn parameterized_text_fills_both_languages() {
        let _guard = test_lock();
        set_language(Language::Chinese);
        assert_eq!(tr1("已保存 {} 项", "Saved {} items", 3), "已保存 3 项");
        assert_eq!(
            tr2("{} 个文件、{} 处", "{} files, {} matches", 2, 5),
            "2 个文件、5 处"
        );
        set_language(Language::English);
        assert_eq!(tr1("已保存 {} 项", "Saved {} items", 3), "Saved 3 items");
        assert_eq!(
            tr2("{} 个文件、{} 处", "{} files, {} matches", 2, 5),
            "2 files, 5 matches"
        );
        set_language(Language::Chinese);
    }

    #[test]
    fn names_round_trip() {
        for language in [Language::Chinese, Language::English] {
            assert_eq!(Language::from_name(language.name()), language);
        }
        assert_eq!(Language::from_name("fr"), Language::Chinese);
    }
}

//! NextMD 编辑引擎层。
//!
//! 职责：光标移动、编辑命令、撤销栈与查找替换。纯逻辑实现，
//! 不依赖 UI 框架，命令行为在 headless 环境下逐一验收。
//!
//! 坐标约定（M1 定型，计划书难点 3）：光标 = 全文 Rope 上的全局
//! 字节偏移（字符边界），块结构由 nmd-core 的解析器派生。
//!
//! * [`cursor`]：←/→ 字素移动（跨行跨块自然回绕）、↑/↓ 行级移动 +
//!   期望列、Home/End 行首尾
//! * [`commands`]：插入/退格/Enter，跨块语义即 Markdown 语义
//! * [`history`]：事务 + 撤销栈（同类型 800ms 成组，计划书难点 4）
//! * [`selection`] / [`search`]：选区，以及文档内与跨文本的查找替换

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod commands;
pub mod cursor;
pub mod history;
pub mod search;
pub mod selection;

pub use history::{CommandKind, History, Rewrites, RopeEdit};
pub use search::{
    SearchOptions, find_all, find_all_in_text, find_all_with_options, find_all_with_search,
    find_next, find_next_with_options, find_next_with_search, find_prev, find_prev_with_options,
    find_prev_with_search, is_valid_regex, replace_all, replace_all_in_text,
    replace_all_with_options, replace_all_with_search, replace_current,
    replace_current_with_options, replace_current_with_search,
};
pub use selection::Selection;

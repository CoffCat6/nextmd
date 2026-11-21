//! NextMD 编辑引擎层。
//!
//! 职责：光标/选区状态机、键盘命令表、跨块移动/合并/拆分、
//! 撤销栈与查找替换。纯逻辑实现，不依赖 UI 框架，
//! 命令行为（含跨块边界行为）在 headless 环境下逐一验收。
//!
//! 坐标约定（计划书 4.4 / 难点 3）：全局坐标 = 块偏移 + 块内偏移；
//! W3 原型命令直接以 (块索引, 块内偏移) 定义，全局换算由 nmd-core 提供。
//! M1 补齐：事务与撤销栈、选区、查找替换。
//!
//! W3 已实现：
//! * [`cursor`]：←/→ 跨块回绕、↑/↓ 跨块 + 期望列（字符列，M1 升像素列）
//! * [`commands`]：插入/替换/Backspace 合并/Enter 拆分

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod commands;
pub mod cursor;

pub use cursor::Cursor;

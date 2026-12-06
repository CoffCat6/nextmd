//! NextMD UI 层（GPUI）。
//!
//! 职责：块渲染器（渲染态/编辑态）、编辑器视图、面板、主题系统。
//! GPUI 的所有使用被隔离在本 crate 与 nmd-app —— 上游 API 破坏性
//! 变更时只修改这一层（计划书风险表第 1 条）。
//!
//! W3 原型：[`block_prototype`] 验证"块数组 + 跨块光标 + 单焦点
//! InputHandler 路由活动块"的架构可行性。

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod block_prototype;
pub mod keymap;
pub mod locale;
pub mod scrollbar;
pub mod settings_window;
pub mod table_layout;
pub mod text_input;
pub mod theme;
pub mod workspace_index;

pub use block_prototype::{
    BlockPrototype, ContextMenuKind, EditorEvent, HistoryEntry, HistoryVersion, MenuCategory,
    SnapshotSource, SubMenuCategory,
};

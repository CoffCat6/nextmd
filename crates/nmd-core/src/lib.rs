//! NextMD 文档模型层。
//!
//! 职责：块（Block）结构、文档（Document）与全局坐标换算、
//! 块增删改原语、（M1）Rope 文本缓冲、Markdown 解析与事务。
//! 本 crate 不依赖 UI 框架与文件 IO，
//! 保证核心逻辑可 headless 单元测试（M1 起覆盖目标 ≥ 85%）。
//!
//! W3 原型状态：`Vec<Block>` + String；rope 化在 M1，接口不变。

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub mod document;

pub use document::{Block, Document};

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_defined() {
        assert!(!super::VERSION.is_empty());
    }
}

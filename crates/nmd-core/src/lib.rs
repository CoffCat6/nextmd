//! NextMD 文档模型层。
//!
//! 职责：块（Block）结构、Rope 文本缓冲、Markdown 块级/行内解析、
//! 编辑事务与撤销数据。本 crate 不依赖 UI 框架与文件 IO，
//! 保证核心逻辑可 headless 单元测试（M1 起覆盖目标 ≥ 85%）。

/// 当前版本号（供上层展示与调试使用）。
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn version_is_defined() {
        assert!(!super::VERSION.is_empty());
    }
}

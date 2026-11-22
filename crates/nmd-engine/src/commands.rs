//! 编辑命令（M1：全局坐标 + 事务记录）。
//!
//! 命令 = 文档原语调用 + 逆操作入撤销栈 + 光标更新。跨块语义即
//! Markdown 语义：Enter 插入换行（行级延续块插单个 `\n`，其余插空行
//! 分隔）、块首 Backspace 删 `\n` 使相邻块自然合并——块结构由解析器
//! 自愈，命令层无需感知块边界（对比 W3 原型的显式拆分/合并）。

use nmd_core::Document;

use crate::cursor;
use crate::history::{CommandKind, History, RopeEdit};

/// 在光标处插入文本（打字、IME 提交、粘贴共用）。
pub fn insert_text(
    doc: &mut Document,
    cursor: &mut usize,
    history: &mut History,
    text: &str,
    now: std::time::Instant,
) {
    let at = *cursor;
    let end = doc.insert(at, text);
    history.record(
        RopeEdit::Insert {
            at,
            text: text.to_string(),
        },
        CommandKind::Input,
        now,
    );
    *cursor = end;
}

/// Backspace：删除前一个字素。在行首则删除 '\n'，Markdown 层面
/// 自然实现跨块合并（`\n\n` 两次退格完成段间合并）。
pub fn backspace(
    doc: &mut Document,
    cursor: &mut usize,
    history: &mut History,
    now: std::time::Instant,
) {
    if *cursor == 0 {
        return;
    }
    let start = cursor::left(doc, *cursor);
    let removed = doc.delete(start..*cursor);
    history.record(
        RopeEdit::Delete {
            range: start..*cursor,
            text: removed,
        },
        CommandKind::Delete,
        now,
    );
    *cursor = start;
}

/// Enter：按块类型插入换行——段落/标题插空行分隔（新段落），
/// 列表项/引用/代码块插单个换行（行级延续），空行插单个换行。
pub fn enter(
    doc: &mut Document,
    cursor: &mut usize,
    history: &mut History,
    now: std::time::Instant,
) {
    let newline = match doc.block_kind_at(*cursor) {
        Some(kind) if kind.continues_with_newline() => "\n",
        Some(_) => "\n\n",
        None => "\n",
    };
    insert_text(doc, cursor, history, newline, now);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::history::History;
    use nmd_core::BlockKind;

    // 未来时刻序列：ms 单调递增即时间前进，且 duration_since 恒安全
    fn t(ms: u64) -> std::time::Instant {
        std::time::Instant::now() + std::time::Duration::from_millis(ms)
    }

    #[test]
    fn backspace_deletes_previous_grapheme() {
        let mut doc = Document::from_markdown("你好ab");
        let mut hist = History::new();
        let mut cursor = 6; // "好"之后
        backspace(&mut doc, &mut cursor, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "你ab");
        assert_eq!(cursor, 3);
        backspace(&mut doc, &mut cursor, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "ab");
        assert_eq!(cursor, 0);
        // 文档首原地不动
        backspace(&mut doc, &mut cursor, &mut hist, t(200));
        assert_eq!(doc.to_markdown(), "ab");
    }

    #[test]
    fn backspace_at_line_start_joins_blocks() {
        let mut doc = Document::from_markdown("甲段\n\n乙段");
        let mut hist = History::new();
        let mut cursor = 8; // "乙段" 行首（块首）
        backspace(&mut doc, &mut cursor, &mut hist, t(0));
        // 删掉一个 '\n' → Markdown 软换行 → 两个段落合并为一块
        assert_eq!(doc.to_markdown(), "甲段\n乙段");
        assert_eq!(doc.block_count(), 1);
        assert_eq!(cursor, 7);
        backspace(&mut doc, &mut cursor, &mut hist, t(100));
        assert_eq!(doc.to_markdown(), "甲段乙段");
        assert_eq!(cursor, 6);
        doc.check_invariants();
    }

    #[test]
    fn enter_splits_paragraph_with_blank_line() {
        let mut doc = Document::from_markdown("甲乙");
        let mut hist = History::new();
        let mut cursor = 3; // "甲"之后
        enter(&mut doc, &mut cursor, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "甲\n\n乙");
        assert_eq!(doc.block_count(), 2);
        assert_eq!(cursor, 5); // 新段行首
        doc.check_invariants();
    }

    #[test]
    fn enter_semantics_per_block_kind() {
        // 列表项：单换行
        let mut doc = Document::from_markdown("- 项");
        let mut hist = History::new();
        let mut cursor = 5; // "- 项" = 5 字节
        enter(&mut doc, &mut cursor, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "- 项\n");
        assert_eq!(cursor, 6);

        // 代码块：单换行
        let mut doc = Document::from_markdown("```\ncode\n```");
        let mut hist = History::new();
        let mut cursor = 9; // code 行内
        enter(&mut doc, &mut cursor, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "```\ncode\n\n```");
        assert_eq!(doc.block_kind_at(11), Some(&BlockKind::CodeBlock { info: None }));

        // 标题末尾：空行分隔（标题结束、新段落）
        let mut doc = Document::from_markdown("# 标题");
        let mut hist = History::new();
        let mut cursor = 8; // "# 标题" = 8 字节
        enter(&mut doc, &mut cursor, &mut hist, t(0));
        assert_eq!(doc.to_markdown(), "# 标题\n\n");
        assert_eq!(doc.block_kind_at(0), Some(&BlockKind::Heading { level: 1 }));
    }
}

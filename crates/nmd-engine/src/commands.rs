//! 编辑命令（W3 原型：改文档 + 移光标一体；M1 升级为事务 + 撤销栈）。
//!
//! 命令在 (块索引, 块内字节偏移) 坐标上定义；IME 提交与键盘直输共用
//! [`insert_text`]。区块的拆分/合并与文本编辑共用同一套光标更新语义，
//! 为 M1 的统一事务栈打底（计划书难点 4）。

use std::ops::Range;

use nmd_core::Document;

use crate::cursor::{Cursor, prev_boundary};

/// 在光标处插入文本，光标落到插入文本之后。
pub fn insert_text(doc: &mut Document, c: &mut Cursor, text: &str) {
    doc.insert_text(c.block, c.offset, text);
    c.offset += text.len();
}

/// 用 `text` 替换块内字节区间（IME 组词替换/键盘选区删除共用），
/// 光标落到替换文本之后。
pub fn replace_text(doc: &mut Document, c: &mut Cursor, range: Range<usize>, text: &str) {
    doc.delete_range(c.block, range.clone());
    doc.insert_text(c.block, range.start, text);
    c.offset = range.start + text.len();
}

/// Backspace：删除光标前一个字素；在块首则并入上一块，光标落在合并点。
pub fn backspace(doc: &mut Document, c: &mut Cursor) {
    if c.offset > 0 {
        let boundary = prev_boundary(doc.block_text(c.block), c.offset);
        doc.delete_range(c.block, boundary..c.offset);
        c.offset = boundary;
    } else if c.block > 0
        && let Some(point) = doc.merge_with_previous(c.block)
    {
        c.block -= 1;
        c.offset = point;
    }
}

/// Enter：在光标处拆分段落块，光标落到新块首。
pub fn split_block(doc: &mut Document, c: &mut Cursor) {
    let new_block = doc.split_block(c.block, c.offset);
    c.block = new_block;
    c.offset = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backspace_deletes_previous_grapheme() {
        let mut doc = Document::from_lines(&["你好ab"]);
        let mut c = Cursor::new(0, 6); // "好"之后
        backspace(&mut doc, &mut c);
        assert_eq!(doc.block_text(0), "你ab");
        assert_eq!(c, Cursor::new(0, 3));
        backspace(&mut doc, &mut c);
        assert_eq!(doc.block_text(0), "ab");
        assert_eq!(c, Cursor::new(0, 0));
        // 文档首：原地不动
        backspace(&mut doc, &mut c);
        assert_eq!(doc.block_text(0), "ab");
    }

    #[test]
    fn backspace_at_block_start_merges_into_previous() {
        let mut doc = Document::from_lines(&["ab", "中文", "cd"]);
        let mut c = Cursor::new(1, 0);
        backspace(&mut doc, &mut c);
        // 块 1 并入块 0，光标落在合并点（原"ab"长度 = 2 字节）
        assert_eq!(doc.block_text(0), "ab中文");
        assert_eq!(doc.block_count(), 2);
        assert_eq!(c, Cursor::new(0, 2));
        // 合并点继续退格：删除前一个字素 "b"（a=1,b=1,中=3,文=3）
        backspace(&mut doc, &mut c);
        assert_eq!(doc.block_text(0), "a中文");
        assert_eq!(c, Cursor::new(0, 1));
    }

    #[test]
    fn split_block_puts_cursor_at_new_block_start() {
        let mut doc = Document::from_lines(&["abcd"]);
        let mut c = Cursor::new(0, 2);
        split_block(&mut doc, &mut c);
        assert_eq!(doc.block_text(0), "ab");
        assert_eq!(doc.block_text(1), "cd");
        assert_eq!(c, Cursor::new(1, 0));

        // 拆分后继续 Enter 会不断生成空块
        split_block(&mut doc, &mut c);
        assert_eq!(doc.block_count(), 3);
        assert_eq!(doc.block_text(1), "");
    }

    #[test]
    fn insert_text_advances_cursor_by_bytes() {
        let mut doc = Document::from_lines(&[""]);
        let mut c = Cursor::new(0, 0);
        insert_text(&mut doc, &mut c, "你");
        assert_eq!(doc.block_text(0), "你");
        assert_eq!(c, Cursor::new(0, 3));
        insert_text(&mut doc, &mut c, "好");
        assert_eq!(doc.block_text(0), "你好");
        assert_eq!(c, Cursor::new(0, 6));
    }

    #[test]
    fn replace_text_updates_cursor() {
        let mut doc = Document::from_lines(&["你好"]);
        let mut c = Cursor::new(0, 3);
        replace_text(&mut doc, &mut c, 0..3, "Hello");
        assert_eq!(doc.block_text(0), "Hello好");
        assert_eq!(c, Cursor::new(0, 5));
    }
}

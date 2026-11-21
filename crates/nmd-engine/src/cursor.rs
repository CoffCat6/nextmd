//! 光标与跨块移动（W3 原型）。
//!
//! 坐标 = (块索引, 块内字节偏移)。所有移动命令是纯函数：
//! 只计算新光标，不改文档（改文档的命令见 [`crate::commands`]）。
//!
//! 行为对齐 Typora：
//! * ← 在块首 → 移到上一块末尾；→ 在块尾 → 移到下一块开头
//! * ↑/↓ 跨块并记忆"期望列"（W3 用字符数；M1 升级为像素列）
//! * 边界处不再移动（不跳窗口、不折叠块）

use nmd_core::Document;
use unicode_segmentation::UnicodeSegmentation;

/// 光标：块索引 + 块内字节偏移。
///
/// 不变量：offset 必须落在字符边界上。引擎的所有命令都维持该不变量；
/// UI 层（IME UTF-16 换算、点击命中）负责把外部偏移换算到边界后传入。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub block: usize,
    pub offset: usize,
}

impl Cursor {
    pub fn new(block: usize, offset: usize) -> Self {
        Self { block, offset }
    }

    /// 把越界光标钳回文档范围内。
    pub fn clamp(&self, doc: &Document) -> Self {
        let block = self.block.min(doc.block_count().saturating_sub(1));
        let offset = self.offset.min(doc.block_len(block));
        Self { block, offset }
    }
}

/// offset 前一个字素边界（无前置内容时为 0）。
pub(crate) fn prev_boundary(text: &str, offset: usize) -> usize {
    text[..offset]
        .graphemes(true)
        .next_back()
        .map_or(0, |g| offset - g.len())
}

/// offset 后一个字素边界（无后续内容时为 len）。
pub(crate) fn next_boundary(text: &str, offset: usize) -> usize {
    text[offset..]
        .graphemes(true)
        .next()
        .map_or(text.len(), |g| offset + g.len())
}

/// 当前光标的列（字符数）。视图用它维护跨块上下移动的"期望列"。
pub fn col_of(doc: &Document, c: Cursor) -> usize {
    doc.block_text(c.block)[..c.offset].chars().count()
}

/// 列（字符数）→ 块内字节偏移；超出行宽时钳到行尾。
fn col_to_offset(text: &str, col: usize) -> usize {
    for (seen, (index, _)) in text.char_indices().enumerate() {
        if seen == col {
            return index;
        }
    }
    text.len()
}

fn to_col(doc: &Document, block: usize, col: usize) -> Cursor {
    let text = doc.block_text(block);
    let max = text.chars().count();
    Cursor::new(block, col_to_offset(text, col.min(max)))
}

/// ←：块内退一个字素；块首跨到上一块末尾；文档首则原地不动。
pub fn left(doc: &Document, c: Cursor) -> Cursor {
    if c.offset > 0 {
        Cursor::new(c.block, prev_boundary(doc.block_text(c.block), c.offset))
    } else if c.block > 0 {
        Cursor::new(c.block - 1, doc.block_len(c.block - 1))
    } else {
        c
    }
}

/// →：块内进一个字素；块尾跨到下一块开头；文档末则原地不动。
pub fn right(doc: &Document, c: Cursor) -> Cursor {
    if c.offset < doc.block_len(c.block) {
        Cursor::new(c.block, next_boundary(doc.block_text(c.block), c.offset))
    } else if c.block + 1 < doc.block_count() {
        Cursor::new(c.block + 1, 0)
    } else {
        c
    }
}

/// ↑：移到上一块，尽量保持期望列；已在首块则原地不动。
pub fn up(doc: &Document, c: Cursor, target_col: usize) -> Cursor {
    if c.block == 0 {
        c
    } else {
        to_col(doc, c.block - 1, target_col)
    }
}

/// ↓：移到下一块，尽量保持期望列；已在末块则原地不动。
pub fn down(doc: &Document, c: Cursor, target_col: usize) -> Cursor {
    if c.block + 1 >= doc.block_count() {
        c
    } else {
        to_col(doc, c.block + 1, target_col)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::from_lines(&["ab", "中文cd", "xyz"])
    }

    #[test]
    fn left_and_right_wrap_across_blocks() {
        let d = doc();
        // →：块 0 尾 → 块 1 首
        let c = right(&d, Cursor::new(0, 2));
        assert_eq!(c, Cursor::new(1, 0));
        // ←：块 1 首 → 块 0 尾
        let c = left(&d, c);
        assert_eq!(c, Cursor::new(0, 2));

        // 文档边界不越界
        assert_eq!(left(&d, Cursor::new(0, 0)), Cursor::new(0, 0));
        assert_eq!(right(&d, Cursor::new(2, 3)), Cursor::new(2, 3));
    }

    #[test]
    fn left_right_respect_graphemes() {
        let d = doc(); // 块 1 "中文cd"：中=0..3 文=3..6
        assert_eq!(left(&d, Cursor::new(1, 6)), Cursor::new(1, 3));
        assert_eq!(right(&d, Cursor::new(1, 0)), Cursor::new(1, 3));
    }

    #[test]
    fn up_down_keep_desired_column_in_chars() {
        let d = doc(); // 块 1 "中文cd"：col 1 = "中" 之后 = 字节 3
        // 块 0 (0,1) col=1 ↓ → 块 1 字节 3
        assert_eq!(down(&d, Cursor::new(0, 1), 1), Cursor::new(1, 3));
        // 块 2 (2,0) col=0 ↑ → 块 1 字节 0
        assert_eq!(up(&d, Cursor::new(2, 0), 0), Cursor::new(1, 0));
        // 期望列超出目标块行宽：钳到行尾（"中文cd" = 8 字节）
        assert_eq!(down(&d, Cursor::new(0, 0), 99), Cursor::new(1, 8));
        // 块边界不动
        assert_eq!(up(&d, Cursor::new(0, 0), 0), Cursor::new(0, 0));
        assert_eq!(down(&d, Cursor::new(2, 1), 0), Cursor::new(2, 1));
    }

    #[test]
    fn col_conversion_roundtrip() {
        let d = doc();
        // (1,6) = "中文" 之后 → col 2
        assert_eq!(col_of(&d, Cursor::new(1, 6)), 2);
        // clamp 修正非法块/偏移（块 1 "xyz" 3 字节）
        assert_eq!(Cursor::new(9, 99).clamp(&d), Cursor::new(2, 3));
    }
}

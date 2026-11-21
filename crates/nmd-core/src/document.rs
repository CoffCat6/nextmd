//! 块级文档模型（W3 原型：`Vec<Block>` + String，rope 化在 M1）。
//!
//! 坐标抽象（计划书 4.4 / 难点 3）：全局偏移 = Σ 前序块长 + 块内偏移。
//! 跨块命令在引擎层以 (块索引, 块内偏移) 定义；全局坐标换算由本模块提供。
//! M1 引入 rope 后保持接口不变、替换实现。

use std::ops::Range;

/// 文档中的一个块。W3 仅有段落文本；块类型（标题/列表/代码块…）在 M1 引入。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub text: String,
}

impl Block {
    pub fn new(text: impl Into<String>) -> Self {
        Self { text: text.into() }
    }

    pub fn len(&self) -> usize {
        self.text.len()
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }
}

/// 有序块数组即文档。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    pub blocks: Vec<Block>,
}

impl Document {
    pub fn from_lines(lines: &[&str]) -> Self {
        Self {
            blocks: lines.iter().map(|line| Block::new(*line)).collect(),
        }
    }

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    pub fn block_text(&self, index: usize) -> &str {
        &self.blocks[index].text
    }

    pub fn block_len(&self, index: usize) -> usize {
        self.blocks[index].len()
    }

    /// 在块内 (index, offset) 处插入文本。offset 必须落在字符边界。
    pub fn insert_text(&mut self, index: usize, offset: usize, text: &str) {
        debug_assert!(index < self.blocks.len());
        debug_assert!(self.blocks[index].text.is_char_boundary(offset));
        self.blocks[index].text.insert_str(offset, text);
    }

    /// 删除块内字节区间。区间端点必须落在字符边界。
    pub fn delete_range(&mut self, index: usize, range: Range<usize>) {
        debug_assert!(index < self.blocks.len());
        let text = &mut self.blocks[index].text;
        debug_assert!(text.is_char_boundary(range.start));
        debug_assert!(text.is_char_boundary(range.end));
        text.replace_range(range, "");
    }

    /// 在 (index, offset) 处把一个段落块拆成两块，返回新（后）块的索引。
    pub fn split_block(&mut self, index: usize, offset: usize) -> usize {
        debug_assert!(index < self.blocks.len());
        debug_assert!(self.blocks[index].text.is_char_boundary(offset));
        let tail = self.blocks[index].text[offset..].to_owned();
        self.blocks[index].text.truncate(offset);
        self.blocks.insert(index + 1, Block::new(tail));
        index + 1
    }

    /// 与上一块合并（Backspace 在块首），返回合并点（原上一块长度）；
    /// 首块没有上一块，返回 None。
    pub fn merge_with_previous(&mut self, index: usize) -> Option<usize> {
        if index == 0 {
            return None;
        }
        let point = self.blocks[index - 1].len();
        let removed = self.blocks.remove(index);
        self.blocks[index - 1].text.push_str(&removed.text);
        Some(point)
    }

    // ---- 全局坐标换算（W3 验证目标：统一抽象可用） ----

    /// 全文档总字节数。
    pub fn global_len(&self) -> usize {
        self.blocks.iter().map(Block::len).sum()
    }

    /// (块索引, 块内偏移) → 全局偏移。
    pub fn to_global(&self, block: usize, offset: usize) -> usize {
        self.blocks[..block].iter().map(Block::len).sum::<usize>() + offset
    }

    /// 全局偏移 → (块索引, 块内偏移)；超出文档末尾时钳制到末块末尾。
    pub fn from_global(&self, global: usize) -> (usize, usize) {
        let mut acc = 0;
        for (index, block) in self.blocks.iter().enumerate() {
            if global < acc + block.len() {
                return (index, global - acc);
            }
            acc += block.len();
        }
        match self.blocks.len() {
            0 => (0, 0),
            n => (n - 1, self.blocks[n - 1].len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_and_merge_roundtrip() {
        let mut doc = Document::from_lines(&["ab cd", "ef"]);
        let new = doc.split_block(0, 2); // "ab" | " cd"（空格归后块）
        assert_eq!(new, 1);
        assert_eq!(doc.block_text(0), "ab");
        assert_eq!(doc.block_text(1), " cd");
        assert_eq!(doc.block_text(2), "ef");

        // 合并回 block 0，合并点 = 原块 0 长度
        let point = doc.merge_with_previous(1).unwrap();
        assert_eq!(point, 2);
        assert_eq!(doc.block_text(0), "ab cd");
        assert_eq!(doc.block_text(1), "ef");

        // 首块不可合并
        assert!(doc.merge_with_previous(0).is_none());
    }

    #[test]
    fn insert_and_delete_respect_char_boundaries() {
        let mut doc = Document::from_lines(&["你好"]);
        doc.insert_text(0, 3, "a"); // “你”后插入
        assert_eq!(doc.block_text(0), "你a好");
        doc.delete_range(0, 3..4);
        assert_eq!(doc.block_text(0), "你好");
    }

    #[test]
    fn global_offset_roundtrip_with_cjk() {
        let doc = Document::from_lines(&["你好", "abc", "世界"]);
        // 你=3 字节 → 块 1 起点 = 6；中=3 字节 → 块 2 起点 = 9
        assert_eq!(doc.to_global(1, 0), 6);
        assert_eq!(doc.to_global(2, 3), 12);
        assert_eq!(doc.global_len(), 15);

        assert_eq!(doc.from_global(0), (0, 0));
        assert_eq!(doc.from_global(6), (1, 0));
        assert_eq!(doc.from_global(9), (2, 0));
        assert_eq!(doc.from_global(12), (2, 3));

        // 越界钳制到末块末尾（"世界"共 6 字节）
        assert_eq!(doc.from_global(999), (2, 6));
        // 与 to_global 互逆
        assert_eq!(doc.from_global(doc.to_global(1, 2)), (1, 2));
    }

    #[test]
    fn empty_document_has_sane_global_conversion() {
        let doc = Document::default();
        assert_eq!(doc.from_global(0), (0, 0));
        assert_eq!(doc.global_len(), 0);
    }
}

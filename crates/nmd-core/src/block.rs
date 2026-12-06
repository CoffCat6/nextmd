//! 块类型定义（P0 范围，见计划书 2.1）。
//!
//! 块映射是解析器对全文 Rope 的派生视图：块 = 一段连续源文本 + 类型。
//! 类型携带渲染所需的最小元数据；样式推导在 nmd-ui。

/// 文档中的一个块。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    /// 段落（可含多个源行，行内以单个 `\n` 连接）。
    Paragraph,
    /// ATX 标题 `#`–`######`。
    Heading { level: u8 },
    /// 列表项（每行一项；连续项行在渲染时归组，depth 为缩进层级：0 为顶层）。
    ListItem { marker: ListMarker, depth: u8 },
    /// 引用块（连续 `>` 行；源文本含 `>` 前缀）。
    Quote,
    /// 围栏代码块（源文本含首尾围栏行）。
    CodeBlock { info: Option<String> },
    /// 数学公式块（`$$ ... $$`）。
    MathBlock,
    /// 分割线。
    ThematicBreak,
    /// 目录块（单独一行的 `[TOC]` / `[目录]`）：渲染态按文档标题生成目录，点击条目跳转。
    Toc,
    /// GFM 表格（源文本含全部行；单元格在渲染时按列切分）。
    Table { alignments: Vec<TableAlignment> },
    /// 独立图片行 `![alt](url)`（渲染态加载并绘制本地图片；size 为可选尺寸标注）。
    Image {
        alt: String,
        url: String,
        size: Option<ImageSize>,
    },
    /// 原生 HTML 块（CommonMark type 1–7，如 `<div>`、`<!-- ... -->`）。
    HtmlBlock,
    /// 链接引用定义（`[label]: url "title"`）。
    LinkDef,
    /// 脚注定义块（`[^label]: 内容`）。
    FootnoteDef { label: String },
    /// YAML frontmatter（文档首行的 `---` … `---`/`...` 元信息区）。
    Frontmatter,
}

/// 图片显示尺寸标注（Typora 语法 `![alt](url =WxH)`；宽高均可省略，缺省按比例补齐）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageSize {
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// 表格列对齐（GFM 分隔行 `:---` / `:---:` / `---:`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlignment {
    None,
    Left,
    Center,
    Right,
}

/// 列表项标记。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListMarker {
    /// 无序列表：`-` / `*` / `+`。
    Bullet(char),
    /// 有序列表：序号 + `.` 或 `)`。
    Ordered { number: u32, delimiter: char },
    /// 任务列表：无序标记 + `[ ]` / `[x]`。
    Task { marker: char, checked: bool },
}

impl BlockKind {
    /// 构造顶层列表项（depth = 0）。
    pub fn list_item(marker: ListMarker) -> Self {
        BlockKind::ListItem { marker, depth: 0 }
    }

    /// 是否为"行级延续"块：在其末尾按 Enter 时只插入单个换行
    /// （代码块续行、列表新项、引用续行），其余块插入空行分隔。
    pub fn continues_with_newline(&self) -> bool {
        matches!(
            self,
            BlockKind::ListItem { .. }
                | BlockKind::Quote
                | BlockKind::CodeBlock { .. }
                | BlockKind::MathBlock
                // frontmatter 是多行键值结构，Enter 插空行会破坏 YAML 语义
                | BlockKind::Frontmatter
        )
    }

    /// 是否为"整块渲染"块：渲染态不显示源码，只画图形/内容
    /// （图片、分割线；代码块例外——始终源码态）。
    pub fn is_fully_rendered(&self) -> bool {
        matches!(self, BlockKind::Image { .. } | BlockKind::ThematicBreak)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn newline_continuation_semantics() {
        assert!(!BlockKind::Paragraph.continues_with_newline());
        assert!(!BlockKind::Heading { level: 1 }.continues_with_newline());
        assert!(BlockKind::list_item(ListMarker::Bullet('-')).continues_with_newline());
        assert!(BlockKind::Quote.continues_with_newline());
        assert!(BlockKind::CodeBlock { info: None }.continues_with_newline());
        assert!(!BlockKind::ThematicBreak.continues_with_newline());
        // frontmatter 内换行必须是单换行，否则会插空行破坏 YAML
        assert!(BlockKind::Frontmatter.continues_with_newline());
    }
}

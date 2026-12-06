//! 文档模型：全文 Rope + 块映射（计划书 4.3 数据流的核心实现）。
//!
//! 架构（M1 W4 定型）：
//! * `text: Rope` 是唯一文本事实源，坐标 = 全局字节偏移（计划书难点 3
//!   的"统一抽象"落地：不再区分文档坐标/块内坐标）。
//! * `blocks: Vec<BlockInfo>` 是解析器对 Rope 的派生视图，块 = 区间 + 类型。
//! * 编辑 = Rope 修改 → 受影响窗口整体重解析 → 拼回块映射（增量解析，
//!   见计划书 4.3"仅重解析受影响块"）。
//! * Enter/Backspace 的跨块语义即 Markdown 语义：插 `\n`/删 `\n`，
//!   结构自愈，无需维护块结构的逆操作（事务因此只需记录文本逆操作）。

use std::ops::Range;

use ropey::Rope;

use crate::block::BlockKind;
use crate::parser;

/// 块映射条目：块在全文 Rope 中的字节区间（不含块尾换行）+ 类型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockInfo {
    pub start: usize,
    pub end: usize,
    pub kind: BlockKind,
}

/// 单次编辑的波及信息（渲染层维护视觉行数缓存用，Phase 2-G1）。
///
/// 行区间为**该编辑完成后的坐标**；多次编辑按应用顺序消费，渲染层
/// 逐条 splice + 重算即可与文档状态保持一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditRecord {
    /// 编辑点（后置坐标）。
    pub offset: usize,
    /// 字节数变化（插入为正、删除为负）。
    pub byte_delta: isize,
    /// 行数变化（插入新行为正、删除为负）。
    pub line_delta: isize,
    /// 波及的首行（后置坐标，与重解析窗口一致，保守覆盖）。
    pub first_line: usize,
    /// 波及的末行（含）。
    pub last_line: usize,
}

/// 消费一次编辑日志（`Document::take_edit_log`）。
#[derive(Debug, Clone, Default)]
pub struct EditLog {
    pub records: Vec<EditRecord>,
    /// 日志溢出（批量编辑超上限）：调用方须全量重算派生缓存。
    pub overflow: bool,
}

/// 编辑日志上限（超限置 overflow，防批量替换撑爆内存）。
const EDIT_LOG_CAP: usize = 4096;

/// 文档：全文文本 + 块映射。
#[derive(Debug)]
pub struct Document {
    text: Rope,
    blocks: Vec<BlockInfo>,
    /// 行结构代次：插入或删除的文本里含换行时才递增。行内编辑不改变任何行首，
    /// [`Self::line_index`] 据此复用上一次的行首偏移表。
    line_structure_epoch: u64,
    /// 行首偏移表缓存 `(建立时的行结构代次, 表)`；表为空表示尚未建立。
    line_starts_cache: std::cell::RefCell<(u64, Vec<usize>)>,
    /// 每块的内容版本：blocks[i] 最后一次内容变更时的编辑代次。
    /// 块随窗口平移时 revision 不变（内容未变）；重解析窗口内的新块
    /// 取当前代次。渲染层据此做按块缓存失效（Phase 1，见路线文档）。
    block_revisions: Vec<u64>,
    /// 全局编辑代次：每次 insert/delete +1。渲染层据此重建
    /// 行高表/大纲等派生缓存（O(1) 脏检测）。
    edit_epoch: u64,
    /// 字数缓存（不含空白；insert/delete 增量维护）。
    char_count: usize,
    /// 编辑日志（渲染层 take 后清空；Phase 2-G1 视觉行数增量维护）。
    edit_log: Vec<EditRecord>,
    edit_log_overflow: bool,
    /// 文档级定义索引（链接引用 / 脚注）缓存。
    ///
    /// 编辑后首次读取时按 `edit_epoch` 重建一次（O(块数)），之后 O(1) 命中。
    /// 用 `Mutex` 而非 `RefCell`：保持 `Document: Send`（后台任务需要），
    /// 且读侧每次只在 prepaint 取一次引用，锁开销可忽略。
    defs_cache: std::sync::Mutex<DefsCache>,
}

/// 定义索引缓存槽（`epoch` 与 `Document::edit_epoch` 相等时有效）。
#[derive(Debug, Clone)]
struct DefsCache {
    epoch: u64,
    defs: std::sync::Arc<crate::defs::DocDefs>,
}

impl Default for DefsCache {
    fn default() -> Self {
        Self {
            // 用 u64::MAX 表示"未构建"，避免与 epoch 0 的合法缓存混淆
            epoch: u64::MAX,
            defs: std::sync::Arc::new(crate::defs::DocDefs::default()),
        }
    }
}

impl Default for Document {
    fn default() -> Self {
        Self::from_markdown("")
    }
}

/// 行索引：行首偏移表与每个块的行跨，由 [`Document::line_index`] 产出。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineIndex {
    /// 每一行的首字节偏移，升序，长度等于行数。
    pub starts: Vec<usize>,
    /// 每块 `(首行, 末行)`，与 [`Document::blocks`] 对齐。
    pub spans: Vec<(usize, usize)>,
}

impl LineIndex {
    /// 第 `line` 行的内容结束偏移（不含换行符）。内存文本统一为 LF，
    /// 所以行尾只需去掉一个换行符；与 [`Document::line_end`] 在 LF 文本上一致。
    pub fn line_end(&self, line: usize, len_bytes: usize) -> usize {
        match self.starts.get(line + 1) {
            Some(next) => next - 1,
            None => len_bytes,
        }
    }
}

/// 克隆时**不**复制定义索引缓存（它是派生数据，重建成本远低于深拷贝，
/// 且克隆后两边的 `edit_epoch` 语义各自独立）。
impl Clone for Document {
    fn clone(&self) -> Self {
        Self {
            text: self.text.clone(),
            blocks: self.blocks.clone(),
            block_revisions: self.block_revisions.clone(),
            edit_epoch: self.edit_epoch,
            char_count: self.char_count,
            edit_log: self.edit_log.clone(),
            edit_log_overflow: self.edit_log_overflow,
            defs_cache: std::sync::Mutex::new(DefsCache::default()),
            line_structure_epoch: self.line_structure_epoch,
            line_starts_cache: std::cell::RefCell::new((0, Vec::new())),
        }
    }
}

impl Document {
    /// 从 Markdown 文本构建文档。
    pub fn from_markdown(text: &str) -> Self {
        let text = Rope::from_str(text);
        let blocks = Self::build_blocks(&text);
        let block_revisions = vec![0; blocks.len()];
        let char_count = text.chars().filter(|c| !c.is_whitespace()).count();
        Self {
            text,
            blocks,
            block_revisions,
            edit_epoch: 0,
            char_count,
            edit_log: Vec::new(),
            edit_log_overflow: false,
            line_structure_epoch: 0,
            line_starts_cache: std::cell::RefCell::new((0, Vec::new())),
            defs_cache: std::sync::Mutex::new(DefsCache::default()),
        }
    }

    /// 文档级定义索引（链接引用 / 脚注引用编号）。
    ///
    /// 返回引用计数共享的只读快照：调用方可以把它随块文本一起带进
    /// `parse_inline_with_defs`，无需反复查询 `Document`。
    /// 编辑后首次调用会重建索引（O(块数)），之后同代次内为 O(1)。
    pub fn defs(&self) -> std::sync::Arc<crate::defs::DocDefs> {
        let mut cache = self
            .defs_cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if cache.epoch != self.edit_epoch {
            let blocks = &self.blocks;
            let text = &self.text;
            let defs = crate::defs::DocDefs::build(blocks, |range| {
                let start = text.byte_to_char(range.start);
                let end = text.byte_to_char(range.end);
                text.slice(start..end).to_string()
            });
            cache.epoch = self.edit_epoch;
            cache.defs = std::sync::Arc::new(defs);
        }
        std::sync::Arc::clone(&cache.defs)
    }

    fn build_blocks(text: &Rope) -> Vec<BlockInfo> {
        let full = text.to_string();
        parser::parse_blocks(&full)
            .into_iter()
            .map(|(range, kind)| BlockInfo {
                start: range.start,
                end: range.end,
                kind,
            })
            .collect()
    }

    /// 全文文本（Markdown 序列化即 Rope 本身）。
    pub fn to_markdown(&self) -> String {
        self.text.to_string()
    }

    /// 字数（不含空白字符；状态栏统计用。缓存值，insert/delete 增量维护，
    /// 渲染层每帧读取不再触发全文扫描）。
    pub fn char_count(&self) -> usize {
        // frontmatter 是元信息，不计入字数/阅读时长（Obsidian 行为）。
        self.char_count
            .saturating_sub(self.frontmatter_char_count())
    }

    /// frontmatter 块内的非空白字符数（无 frontmatter 时为 0）。
    pub fn frontmatter_char_count(&self) -> usize {
        let Some(block) = self
            .blocks
            .first()
            .filter(|b| matches!(b.kind, BlockKind::Frontmatter))
        else {
            return 0;
        };
        let start = self.text.byte_to_char(block.start);
        let end = self.text.byte_to_char(block.end);
        self.text
            .slice(start..end)
            .chars()
            .filter(|c| !c.is_whitespace())
            .count()
    }

    /// 全局编辑代次（每次 insert/delete +1；渲染层脏检测用）。
    pub fn edit_epoch(&self) -> u64 {
        self.edit_epoch
    }

    /// 取走编辑日志（渲染层在每帧渲染开头消费一次）。
    pub fn take_edit_log(&mut self) -> EditLog {
        EditLog {
            records: std::mem::take(&mut self.edit_log),
            overflow: std::mem::replace(&mut self.edit_log_overflow, false),
        }
    }

    /// 记录一次编辑的波及信息（行区间为后置坐标）。
    fn push_edit_record(&mut self, record: EditRecord) {
        if self.edit_log.len() >= EDIT_LOG_CAP {
            self.edit_log.clear();
            self.edit_log_overflow = true;
            return;
        }
        self.edit_log.push(record);
    }

    /// 块 i 的内容版本（与 edit_epoch 同源；按块缓存失效用）。
    pub fn block_revision(&self, index: usize) -> u64 {
        self.block_revisions
            .get(index)
            .copied()
            .unwrap_or(self.edit_epoch)
    }

    pub fn len_bytes(&self) -> usize {
        self.text.len_bytes()
    }

    pub fn is_empty(&self) -> bool {
        self.text.len_bytes() == 0
    }

    // ---- 文本访问 ----

    /// 全文文本切片（字节区间，须落在字符边界）。
    pub fn text_slice(&self, range: Range<usize>) -> String {
        let start = self.text.byte_to_char(range.start);
        let end = self.text.byte_to_char(range.end);
        self.text.slice(start..end).to_string()
    }

    /// 从字节偏移 `start` 起取至多 `max_chars` 个字符（字符安全，
    /// 供 AI 续写截取光标后文等场景；start 须落在字符边界）。
    pub fn text_after(&self, start: usize, max_chars: usize) -> String {
        let start_char = self.text.byte_to_char(start);
        let end_char = (start_char + max_chars).min(self.text.len_chars());
        self.text.slice(start_char..end_char).to_string()
    }

    // ---- 行访问（光标行级移动的基础） ----

    /// offset 所在行号（0 起）。
    pub fn line_of(&self, offset: usize) -> usize {
        self.text.byte_to_line(offset)
    }

    /// 行首字节偏移。
    pub fn line_start(&self, line: usize) -> usize {
        self.text.line_to_byte(line)
    }

    /// 每个块的行跨 `(首行, 末行)`，与 [`Self::blocks`] 对齐。等价于对每块各做两次
    /// [`Self::line_of`]，见 [`Self::line_index`]。
    pub fn block_line_spans(&self) -> Vec<(usize, usize)> {
        self.line_index().spans
    }

    /// 行索引：行首偏移表 + 每个块的行跨（与 [`Self::blocks`] 对齐）。
    ///
    /// 行高表每次编辑都会整表重建，这两样是它仅有的「与全文规模成正比」的前置工作：
    ///
    /// * 行跨等价于对每块各做两次 [`Self::line_of`]，这里改为一次线性归并；
    /// * 行首表需要扫一遍全文找换行符，但只有增删了换行它才会变，所以按
    ///   行结构代次缓存——普通的行内键入直接复用上一次的结果。
    pub fn line_index(&self) -> LineIndex {
        let mut cache = self.line_starts_cache.borrow_mut();
        if cache.0 != self.line_structure_epoch || cache.1.is_empty() {
            cache.0 = self.line_structure_epoch;
            cache.1 = self.scan_line_starts();
        }
        let starts = &cache.1;
        // 块按字节升序且互不重叠，行号只增不减：一次线性归并
        let mut spans = Vec::with_capacity(self.blocks.len());
        let mut li = 0usize;
        for block in &self.blocks {
            while li + 1 < starts.len() && starts[li + 1] <= block.start {
                li += 1;
            }
            let first_line = li;
            let end_off = block.end.saturating_sub(1).max(block.start);
            while li + 1 < starts.len() && starts[li + 1] <= end_off {
                li += 1;
            }
            spans.push((first_line, li));
        }
        LineIndex {
            starts: starts.clone(),
            spans,
        }
    }

    /// 行首偏移表（升序，长度 = 行数）。逐块找换行符做一次线性扫描；不用
    /// `Rope::lines()`，它每取一行都要重新定位一次。末尾换行之后没有新行
    /// （与 `byte_to_line` 一致）。
    fn scan_line_starts(&self) -> Vec<usize> {
        let len = self.text.len_bytes();
        let mut starts = Vec::with_capacity(self.text.len_lines());
        starts.push(0);
        let mut offset = 0usize;
        for chunk in self.text.chunks() {
            for (pos, _) in chunk.match_indices('\n') {
                let next = offset + pos + 1;
                if next < len {
                    starts.push(next);
                }
            }
            offset += chunk.len();
        }
        starts
    }

    /// `offset` 处的单个字节；越界返回 `None`。
    pub fn byte_at(&self, offset: usize) -> Option<u8> {
        (offset < self.text.len_bytes()).then(|| self.text.byte(offset))
    }

    /// 区间内文本的内容哈希（逐块读取，不拼接、不拷贝）。渲染层拿它给「只由内容
    /// 决定的结果」（如表格列宽协商）做缓存键：在文档前部编辑会把后面所有块的
    /// 字节偏移一起平移，按偏移做键等于每次编辑都失效，按内容做键则不受影响。
    pub fn text_hash(&self, range: Range<usize>) -> u64 {
        use std::hash::Hasher;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        for chunk in self.text.byte_slice(range).chunks() {
            hasher.write(chunk.as_bytes());
        }
        hasher.finish()
    }

    /// 行内容结束偏移（不含换行符）。全文末尾没有换行时即 len。
    pub fn line_end(&self, line: usize) -> usize {
        let next_start = self.text.line_to_byte(line + 1);
        let mut end = next_start;
        while end > self.text.line_to_byte(line) {
            let prev = end - 1;
            match self.text.byte(prev) {
                b'\n' | b'\r' => end = prev,
                _ => break,
            }
        }
        end
    }

    /// 总行数（≥ 1）。
    pub fn line_count(&self) -> usize {
        self.text.len_lines()
    }

    /// 行内列（字符数）。
    pub fn col_of(&self, offset: usize) -> usize {
        let line = self.line_of(offset);
        self.text_slice(self.line_start(line)..offset)
            .chars()
            .count()
    }

    /// 行首 + 列（字符数）→ 全局偏移；列超出行宽时钳到行尾。
    pub fn offset_at_col(&self, line: usize, col: usize) -> usize {
        let start = self.line_start(line);
        let end = self.line_end(line);
        for (seen, (index, _)) in self.text_slice(start..end).char_indices().enumerate() {
            if seen == col {
                return start + index;
            }
        }
        end
    }

    // ---- 块访问 ----

    pub fn block_count(&self) -> usize {
        self.blocks.len()
    }

    pub fn block(&self, index: usize) -> &BlockInfo {
        &self.blocks[index]
    }

    pub fn blocks(&self) -> &[BlockInfo] {
        &self.blocks
    }

    /// 块文本（不含块尾换行）。
    pub fn block_text(&self, index: usize) -> String {
        let block = &self.blocks[index];
        self.text_slice(block.start..block.end)
    }

    /// offset 所在块（含块尾位置：光标停在块尾仍归属该块）；不在任何块中返回 None。
    pub fn block_at(&self, offset: usize) -> Option<usize> {
        self.blocks
            .binary_search_by(|b| {
                if offset < b.start {
                    std::cmp::Ordering::Greater
                } else if offset > b.end {
                    std::cmp::Ordering::Less
                } else {
                    std::cmp::Ordering::Equal
                }
            })
            .ok()
    }

    /// offset 所在块类型；光标在空行（分隔区）时返回 None。
    pub fn block_kind_at(&self, offset: usize) -> Option<&BlockKind> {
        self.block_at(offset).map(|index| &self.blocks[index].kind)
    }

    /// 最后一个 start ≤ offset 的块（用于把空行上的光标归属到邻近块）。
    pub fn block_before(&self, offset: usize) -> Option<usize> {
        match self.blocks.binary_search_by(|b| b.start.cmp(&offset)) {
            Ok(index) => Some(index),
            Err(insert_at) => insert_at.checked_sub(1),
        }
    }

    // ---- 编辑（全局字节偏移；字符边界由调用方保证） ----

    /// 在 offset 处插入文本，返回插入的结束偏移。
    pub fn insert(&mut self, offset: usize, text: &str) -> usize {
        self.edit_epoch += 1;
        if text.contains('\n') {
            self.line_structure_epoch += 1;
        }
        self.char_count += text.chars().filter(|c| !c.is_whitespace()).count();
        let char_offset = self.text.byte_to_char(offset);
        self.text.insert(char_offset, text);
        let line_delta = text.matches('\n').count() as isize;
        self.reparse_around(offset, text.len() as isize, line_delta);
        offset + text.len()
    }

    /// 删除字节区间，返回被删除的文本（供事务记录逆操作）。
    pub fn delete(&mut self, range: Range<usize>) -> String {
        self.edit_epoch += 1;
        let removed = self.text_slice(range.clone());
        if removed.contains('\n') {
            self.line_structure_epoch += 1;
        }
        self.char_count = self
            .char_count
            .saturating_sub(removed.chars().filter(|c| !c.is_whitespace()).count());
        let start = self.text.byte_to_char(range.start);
        let end = self.text.byte_to_char(range.end);
        self.text.remove(start..end);
        let line_delta = -(removed.matches('\n').count() as isize);
        self.reparse_around(range.start, -(removed.len() as isize), line_delta);
        removed
    }

    /// 受影响窗口整体重解析（计划书 4.3"仅重解析受影响块"）。
    ///
    /// * `offset`：编辑点（新文本坐标）；`delta`：文本字节数变化（插入为正、删除为负）。
    /// * 窗口 = 编辑触及行所在的块 ± 1 块，文本范围必须覆盖编辑行实际内容
    ///   与窗口内块的旧边界平移后的新位置。
    /// * 窗口之外的块结构未变，仅整体平移 delta。
    /// * ± 1 块的安全边界吸收类型翻转（如行首敲 `#` 让段落变标题）、
    ///   相邻块的合并/分裂；窗口内是完整块，围栏状态自洽。
    fn reparse_around(&mut self, offset: usize, delta: isize, line_delta: isize) {
        let len = self.text.len_bytes();
        let offset = offset.min(len);
        if len == 0 {
            // 空文档（如删空全文）：块映射清空，但仍要记录编辑——渲染层的
            // 增量行缓存（visual_counts splice）依赖 EditLog，提前 return 会
            // 让这次编辑对布局静默失效。
            self.blocks.clear();
            self.block_revisions.clear();
            self.push_edit_record(EditRecord {
                offset: 0,
                byte_delta: delta,
                line_delta,
                first_line: 0,
                last_line: 0,
            });
            return;
        }
        let start_line = self.text.byte_to_line(offset);
        // 编辑影响的另一端：位移量决定波及的行范围（删除后行合并）
        let end_offset = (offset as isize + delta.abs()).max(0) as usize;
        let end_line = self.text.byte_to_line(end_offset.min(len));
        let start_line_byte = self.text.line_to_byte(start_line);
        let end_line_byte = self.text.line_to_byte(end_line);

        let lo_block = self
            .block_at(start_line_byte)
            .or_else(|| self.block_before(start_line_byte));
        let hi_block = self
            .block_at(end_line_byte)
            .or_else(|| self.block_before(end_line_byte));

        let lo = lo_block.map_or(0, |index| index.saturating_sub(1));
        let hi = match hi_block {
            Some(index) => (index + 1).min(self.blocks.len().saturating_sub(1)),
            // 编辑行在所有块之后（尾部空行区）：窗口延伸到最后一块
            None => self.blocks.len().saturating_sub(1),
        };
        // frontmatter 是「文档头状态」块：它的存在与闭合取决于文档首行，
        // 而编辑点可能远在文末（例如在末尾补写 `---` 闭合行，或在首行删掉
        // `---`）。因此只要文档头看起来是 frontmatter 候选（或当前首块就是
        // Frontmatter），就必须把重解析窗口从块 0 开始，否则块 0 永远不更新。
        let head_is_fm_candidate = self
            .text
            .line(0)
            .to_string()
            .trim_end_matches([' ', '\t', '\r', '\n'])
            == "---";
        let head_block_is_fm = matches!(
            self.blocks.first().map(|b| &b.kind),
            Some(BlockKind::Frontmatter)
        );
        let lo = if head_is_fm_candidate || head_block_is_fm {
            0
        } else {
            lo
        };
        let window_start = if lo == 0 {
            self.blocks
                .first()
                .map_or(start_line_byte, |b| b.start.min(start_line_byte))
        } else {
            start_line_byte
        };
        self.push_edit_record(EditRecord {
            offset,
            byte_delta: delta,
            line_delta,
            first_line: start_line,
            last_line: end_line,
        });
        self.reparse_span(lo, hi, delta, window_start, self.line_end(end_line));
    }

    /// 重解析 [lo, hi] 块区间并拼回映射；窗口文本至少覆盖
    /// [window_start, window_end]（编辑触及的区域），并把窗口外的
    /// 块区间整体平移 delta。
    fn reparse_span(
        &mut self,
        lo: usize,
        hi: usize,
        delta: isize,
        window_start: usize,
        window_end: usize,
    ) {
        if self.blocks.is_empty() {
            self.blocks = Self::build_blocks(&self.text);
            self.block_revisions = vec![self.edit_epoch; self.blocks.len()];
            return;
        }
        let len = self.text.len_bytes();
        let lo = lo.min(self.blocks.len() - 1);
        let mut hi = hi.min(self.blocks.len() - 1);
        let start = window_start.min(self.blocks[lo].start);
        // 旧块边界随编辑平移后再取并集（插入把块尾推远、删除把它拉近）
        let shifted_end = (self.blocks[hi].end as isize + delta).clamp(0, len as isize) as usize;
        let mut end = shifted_end.max(window_end).min(len);

        let to_blocks = |start: usize, window: &str| {
            parser::parse_blocks(window)
                .into_iter()
                .map(|(range, kind)| BlockInfo {
                    start: start + range.start,
                    end: start + range.end,
                    kind,
                })
                .collect::<Vec<BlockInfo>>()
        };
        let window = self.text_slice(start..end);
        let mut parsed = to_blocks(start, &window);

        // 未闭合围栏向下吞并：窗口末块若是未闭合的 CodeBlock 或 MathBlock，
        // 其后全部文本都属于该块（围栏只会向下传播）——把 hi 扩到末块并延伸
        // 窗口到文末重新解析，否则窗口外的旧块会成为吞并残留。
        if let Some(last) = parsed.last() {
            let unclosed = match &last.kind {
                BlockKind::CodeBlock { .. } => {
                    let block_text = &window[last.start - start..last.end - start];
                    !parser::is_code_block_closed(block_text)
                }
                BlockKind::MathBlock => {
                    let block_text = &window[last.start - start..last.end - start];
                    let trimmed = block_text.trim();
                    let single_line = !block_text.contains('\n')
                        && trimmed.starts_with("$$")
                        && trimmed.ends_with("$$")
                        && trimmed.len() > 4;
                    let multi_closed = block_text.contains('\n')
                        && block_text
                            .rsplit('\n')
                            .next()
                            .is_some_and(parser::is_closing_math);
                    !(single_line || multi_closed)
                }
                BlockKind::HtmlBlock => {
                    let block_text = &window[last.start - start..last.end - start];
                    if !parser::is_html_block_closed(block_text) {
                        true
                    } else if last.end == end && end < len {
                        // Type 6/7 HTML 块遇空行闭合；若紧邻下一行非空，需扩展吞并
                        let tail = self.text_slice(end..len.min(end + 256));
                        tail.strip_prefix('\n').is_some_and(|after_nl| {
                            let next_line = after_nl.split('\n').next().unwrap_or("");
                            !next_line.trim_matches([' ', '\t']).is_empty()
                        })
                    } else {
                        false
                    }
                }
                _ => false,
            };
            if unclosed {
                hi = self.blocks.len() - 1;
                if end < len {
                    end = len;
                    let window = self.text_slice(start..end);
                    parsed = to_blocks(start, &window);
                }
            }
        }

        let parsed_len = parsed.len();
        splice_replace(&mut self.blocks, lo, hi, &mut parsed);
        // 新块取当前代次；窗口外旧块 revision 随 splice 平移保持不变
        self.block_revisions
            .splice(lo..=hi, vec![self.edit_epoch; parsed_len]);
        // 窗口外的旧块结构未变，仅随文本整体平移；
        // splice 后它们从 lo + parsed_len 处开始
        for block in &mut self.blocks[lo + parsed_len..] {
            block.start = (block.start as isize + delta).clamp(0, len as isize) as usize;
            block.end = (block.end as isize + delta).clamp(0, len as isize) as usize;
        }
        // 防御性修复：窗口解析可能吞并了窗口外旧块（如围栏吸收），
        // 平移后的残留块须收回前一块之后，区间重叠属于映射损坏。
        let tail_start = lo + parsed_len;
        if tail_start > 0 {
            let mut write = tail_start;
            let mut prev_end = self.blocks[tail_start - 1].end;
            for read in tail_start..self.blocks.len() {
                if self.blocks[read].end <= prev_end {
                    continue; // 整块被吞并：丢弃
                }
                if self.blocks[read].start < prev_end {
                    self.blocks[read].start = prev_end;
                }
                prev_end = self.blocks[read].end;
                self.blocks.swap(write, read);
                self.block_revisions.swap(write, read);
                write += 1;
            }
            self.blocks.truncate(write);
            self.block_revisions.truncate(write);
        }
    }

    // ---- 不变量（测试与调试） ----

    /// 校验块映射与文本一致（区间升序不重叠、间隙仅换行、与全文解析等价）。
    pub fn check_invariants(&self) {
        let mut cursor = 0;
        for block in &self.blocks {
            assert!(block.start >= cursor, "块区间乱序");
            assert!(block.end >= block.start && block.end <= self.text.len_bytes());
            for byte in cursor..block.start {
                assert!(
                    // 空白行本身不产生块，可能以空格/Tab 混入间隙（parser 把
                    // 纯空白行当空行处理），不能只允许换行。
                    self.text.byte(byte).is_ascii_whitespace(),
                    "块间分隔必须是空白字符（换行/空格/Tab）"
                );
            }
            cursor = block.end;
        }
        let rebuilt = Self::build_blocks(&self.text);
        assert_eq!(self.blocks, rebuilt, "块映射与全文解析不一致");
    }
}

fn splice_replace(blocks: &mut Vec<BlockInfo>, lo: usize, hi: usize, parsed: &mut Vec<BlockInfo>) {
    blocks.splice(lo..=hi, parsed.drain(..));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::block::ListMarker;

    fn kinds(doc: &Document) -> Vec<BlockKind> {
        doc.blocks().iter().map(|b| b.kind.clone()).collect()
    }

    #[test]
    fn from_markdown_and_roundtrip() {
        let source =
            "# 标题\n\n段落一\n段落二\n\n- 项 A\n- 项 B\n\n```\ncode\n```\n\n> 引用\n\n---\n";
        let doc = Document::from_markdown(source);
        assert_eq!(doc.to_markdown(), source);
        assert_eq!(
            kinds(&doc),
            vec![
                BlockKind::Heading { level: 1 },
                BlockKind::Paragraph,
                BlockKind::list_item(ListMarker::Bullet('-')),
                BlockKind::list_item(ListMarker::Bullet('-')),
                BlockKind::CodeBlock { info: None },
                BlockKind::Quote,
                BlockKind::ThematicBreak,
            ]
        );
        doc.check_invariants();
    }

    #[test]
    fn insert_newlines_then_type_splits_paragraph() {
        let mut doc = Document::from_markdown("你好世界");
        // 末尾 Enter：插入 "\n\n"，光标落在空行上（空行不产生块）
        let end = doc.insert(12, "\n\n");
        assert_eq!(end, 14);
        assert_eq!(kinds(&doc), vec![BlockKind::Paragraph]);
        assert_eq!(doc.to_markdown(), "你好世界\n\n");
        // 在空行上输入 → 新段落出现
        doc.insert(end, "新段");
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::Paragraph]
        );
        doc.check_invariants();
    }

    #[test]
    fn delete_newline_merges_paragraphs() {
        let mut doc = Document::from_markdown("甲段\n\n乙段");
        // 块 0 = 0..6（甲段），分隔换行在 6、7
        doc.delete(6..7);
        assert_eq!(kinds(&doc), vec![BlockKind::Paragraph]);
        assert_eq!(doc.to_markdown(), "甲段\n乙段");
        // 再删一个换行 → 完全拼接
        doc.delete(6..7);
        assert_eq!(doc.to_markdown(), "甲段乙段");
        doc.check_invariants();
    }

    #[test]
    fn typing_hash_at_line_start_turns_paragraph_into_heading() {
        let mut doc = Document::from_markdown("正文");
        doc.insert(0, "# ");
        assert_eq!(kinds(&doc), vec![BlockKind::Heading { level: 1 }]);
        doc.check_invariants();
    }

    #[test]
    fn editing_inside_fence_keeps_fence_intact() {
        let mut doc = Document::from_markdown("```\n第一行\n```");
        // 在代码块内部第一行行尾插入文本（"第一行" = 4..13）
        doc.insert(13, "插入");
        assert_eq!(kinds(&doc), vec![BlockKind::CodeBlock { info: None }]);
        assert_eq!(doc.to_markdown(), "```\n第一行插入\n```");
        doc.check_invariants();
    }

    #[test]
    fn blank_line_cursor_then_typing_creates_paragraph() {
        let mut doc = Document::from_markdown("上段\n\n");
        // 光标在尾部空行（无块区域）
        assert_eq!(doc.block_at(doc.len_bytes()), None);
        doc.insert(doc.len_bytes(), "下段");
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::Paragraph]
        );
        doc.check_invariants();
    }

    #[test]
    fn line_navigation_helpers() {
        let doc = Document::from_markdown("第一行\n第二行");
        assert_eq!(doc.line_count(), 2);
        assert_eq!(doc.line_of(4), 0);
        assert_eq!(doc.line_of(5), 0); // 字节 5 在"一"字中间，仍在第 0 行
        assert_eq!(doc.line_of(10), 1);
        assert_eq!(doc.line_end(0), 9); // "第一行" = 9 字节
        assert_eq!(doc.col_of(13), 1); // 第(10..13) 之后 = 1 字符
        assert_eq!(doc.offset_at_col(1, 1), 13);
        assert_eq!(doc.offset_at_col(1, 99), doc.line_end(1));
    }

    #[test]
    fn edit_before_later_blocks_shifts_their_ranges() {
        let mut doc = Document::from_markdown("第一段\n\n第二段\n\n第三段");
        doc.insert(0, "补"); // 在首块行首插入
        doc.check_invariants(); // 不变量校验含"块映射 == 全文解析"
        // 首块变标题，其余块仍为段落
        doc.insert(0, "# ");
        doc.check_invariants();
        assert_eq!(doc.block(0).kind, BlockKind::Heading { level: 1 });
        assert_eq!(doc.block_text(doc.block_count() - 1), "第三段");
        doc.delete(0..3);
        doc.check_invariants();
    }

    #[test]
    fn block_at_inclusive_end_and_empty_document() {
        let doc = Document::from_markdown("甲乙");
        assert_eq!(doc.block_at(6), Some(0)); // 块尾（含）
        assert_eq!(doc.block_at(7), None);

        let mut empty = Document::default();
        assert!(empty.is_empty());
        assert_eq!(empty.block_count(), 0);
        empty.insert(0, "新内容");
        assert_eq!(kinds(&empty), vec![BlockKind::Paragraph]);
    }

    #[test]
    fn reparse_matches_full_parse_after_sequence_of_edits() {
        let mut doc = Document::from_markdown("# 标题\n\n正文");
        doc.insert(doc.len_bytes(), "\n\n- 新项");
        doc.insert(0, "## ");
        doc.delete(0..3); // 删掉 "## "
        doc.insert(doc.len_bytes(), "尾巴");
        doc.delete(0..1); // 删掉 "#"，标题降级为段落
        doc.check_invariants();
    }

    // ---- 围栏的向下传播（增量窗口 bug 回归，见 docs/现状分析与重构路线.md F1/F2）----

    #[test]
    fn delete_closing_fence_absorbs_following_blocks() {
        let mut doc = Document::from_markdown("A\n\n```\nB\n```\nC\n\nD");
        // 删除关闭围栏行 → 其后文本全部并入未闭合代码块
        doc.delete(9..13);
        doc.check_invariants();
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::CodeBlock { info: None },]
        );
    }

    #[test]
    fn insert_unclosed_fence_absorbs_following_blocks() {
        let mut doc = Document::from_markdown("甲段\n\n乙段\n\n丙段");
        // 空行行首插入未闭合围栏 → 乙丙两段全部并入代码块
        doc.insert(7, "```");
        doc.check_invariants();
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::CodeBlock { info: None },]
        );
    }

    #[test]
    fn edit_before_closed_code_block_keeps_map_exact() {
        // 闭合代码块前的编辑不得误触发吞并扩展（映射须与全文解析一致）
        let mut doc = Document::from_markdown("甲\n\n```\ncode\n```\n\n乙");
        doc.insert(0, "前缀");
        doc.check_invariants();
        assert_eq!(
            kinds(&doc),
            vec![
                BlockKind::Paragraph,
                BlockKind::CodeBlock { info: None },
                BlockKind::Paragraph,
            ]
        );
    }

    #[test]
    fn delete_opening_fence_degrades_block_to_paragraph() {
        let mut doc = Document::from_markdown("甲\n\n```\ncode");
        // 删除开启围栏行（未闭合块）→ 内容行降级为独立段落
        doc.delete(5..9);
        doc.check_invariants();
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::Paragraph]
        );
    }

    // ---- 渲染层增量缓存支撑（Phase 1，见 docs/现状分析与重构路线.md）----

    #[test]
    fn edit_epoch_and_char_count_are_incremental() {
        let mut doc = Document::from_markdown("甲乙丙");
        let epoch0 = doc.edit_epoch();
        assert_eq!(doc.char_count(), 3);
        doc.insert(9, "丁戊"); // +2 字
        assert_eq!(doc.edit_epoch(), epoch0 + 1);
        assert_eq!(doc.char_count(), 5);
        doc.delete(0..3); // 删 "甲"
        assert_eq!(doc.char_count(), 4);
        doc.insert(0, "  \n"); // 仅空白：字数不变
        assert_eq!(doc.char_count(), 4);
        // 缓存值与全文重扫一致
        let expected = doc
            .to_markdown()
            .chars()
            .filter(|c| !c.is_whitespace())
            .count();
        assert_eq!(doc.char_count(), expected);
    }

    #[test]
    fn block_revisions_track_window_edits() {
        let mut doc = Document::from_markdown("第一段\n\n第二段\n\n第三段\n\n第四段\n\n第五段");
        assert!((0..doc.block_count()).all(|i| doc.block_revision(i) == 0));
        // 编辑第三段：窗口 ±1 内的块 revision 前进，窗外块保持不变
        let mid = doc.len_bytes() / 2;
        doc.insert(mid, "插入");
        let changed: Vec<usize> = (0..doc.block_count())
            .filter(|&i| doc.block_revision(i) > 0)
            .collect();
        assert!(!changed.is_empty());
        assert_eq!(doc.block_revision(0), 0, "首块在窗口外，revision 不变");
        let last = doc.block_count() - 1;
        assert_eq!(doc.block_revision(last), 0, "尾块在窗口外，revision 不变");
        for &i in &changed {
            assert!(i > 0 && i < last, "变更块应集中在窗口内：{changed:?}");
        }
        doc.check_invariants();
    }

    #[test]
    fn unclosed_math_and_setext_keep_invariants() {
        let mut doc = Document::from_markdown("甲段\n\n$$\na+b\n$$\n\n乙段");
        // 删掉关闭 $$ 行 → 末块吞并乙段，不变量必须成立
        doc.delete(10..13);
        doc.check_invariants();
        // Setext 升级与回退
        let mut doc2 = Document::from_markdown("标题正文\n\n后段");
        doc2.insert(12, "\n===");
        doc2.check_invariants();
    }

    #[test]
    fn delete_all_text_still_records_edit_log() {
        let mut doc = Document::from_markdown("甲段\n\n乙段\n\n丙段");
        let removed = doc.delete(0..doc.len_bytes());
        assert_eq!(removed, "甲段\n\n乙段\n\n丙段");
        assert!(doc.is_empty());
        assert!(doc.blocks.is_empty());
        // 全清编辑必须进 EditLog，否则渲染层增量行缓存会静默漏掉
        let log = doc.take_edit_log();
        assert_eq!(log.records.len(), 1);
        assert!(log.records[0].line_delta < 0);
        assert_eq!(log.records[0].first_line, 0);
        assert_eq!(log.records[0].last_line, 0);
    }

    #[test]
    fn insert_into_empty_document_records_edit_log() {
        let mut doc = Document::from_markdown("");
        doc.insert(0, "hello");
        assert_eq!(doc.block_count(), 1);
        let log = doc.take_edit_log();
        assert_eq!(log.records.len(), 1);
    }

    // ---- 行跨与内容哈希（渲染层行高表重建用） ----

    #[test]
    fn block_line_spans_match_per_block_lookups() {
        let cases = [
            "",
            "只有一段",
            "甲段\n\n# 标题\n\n- 项一\n- 项二\n\n```rust\nfn main() {}\n```\n\n> 引用\n> 续行\n\n",
            "\n\n\n前导空行后的段落\n\n",
            "末尾没有换行的段落",
            "表格\n| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n",
        ];
        for text in cases {
            let doc = Document::from_markdown(text);
            let spans = doc.block_line_spans();
            assert_eq!(spans.len(), doc.blocks().len());
            for (block, &(first, last)) in doc.blocks().iter().zip(&spans) {
                assert_eq!(first, doc.line_of(block.start), "首行，文本 {text:?}");
                assert_eq!(
                    last,
                    doc.line_of(block.end.saturating_sub(1).max(block.start)),
                    "末行，文本 {text:?}"
                );
            }
        }
    }

    #[test]
    fn line_index_tracks_edits() {
        let mut doc = Document::from_markdown("甲\n乙\n\n丙");
        // 行首表连续两次取的是同一份缓存；增删换行后才重扫
        let check = |doc: &Document| {
            let index = doc.line_index();
            assert_eq!(index.starts.len(), doc.line_count());
            for line in 0..doc.line_count() {
                assert_eq!(index.starts[line], doc.line_start(line), "第 {line} 行行首");
                assert_eq!(
                    index.line_end(line, doc.len_bytes()),
                    doc.line_end(line),
                    "第 {line} 行行尾"
                );
            }
            assert_eq!(index.spans.len(), doc.blocks().len());
            for (block, &(first, last)) in doc.blocks().iter().zip(&index.spans) {
                assert_eq!(first, doc.line_of(block.start));
                assert_eq!(
                    last,
                    doc.line_of(block.end.saturating_sub(1).max(block.start))
                );
            }
        };
        check(&doc);
        let cache = doc.line_starts_cache.borrow().1.clone();
        doc.insert(doc.len_bytes(), "尾");
        // 纯行内编辑：行结构代次没变，行首表必须是复用的那一份
        assert_eq!(doc.line_starts_cache.borrow().1, cache);
        check(&doc);
        doc.insert(0, "新行\n");
        // 增删换行后下一次取行索引必须重扫（缓存是惰性重建的）
        doc.line_index();
        assert_ne!(doc.line_starts_cache.borrow().1, cache);
        check(&doc);
        assert_eq!(doc.delete(0.."新行\n".len()), "新行\n");
        check(&doc);
        // 「甲」占 3 个字节，换行符在第 3 字节
        assert_eq!(doc.byte_at(0), Some("甲".as_bytes()[0]));
        assert_eq!(doc.byte_at(3), Some(b'\n'));
        assert_eq!(doc.byte_at(doc.len_bytes()), None);
    }

    #[test]
    fn text_hash_follows_content_not_position() {
        let table = "| 甲 | 乙 |\n|---|---|\n| 1 | 2 |\n";
        let before = Document::from_markdown(table).text_hash(0..table.len());
        // 同样的表格挪到文档后面：字节偏移变了，内容哈希不变
        let shifted = format!("{}\n\n{table}", "前面多出来的段落");
        let start = shifted.len() - table.len();
        assert_eq!(
            Document::from_markdown(&shifted).text_hash(start..shifted.len()),
            before
        );
        // 内容变了，哈希随之变化
        let changed = table.replace("| 1 |", "| 3 |");
        assert_ne!(
            Document::from_markdown(&changed).text_hash(0..changed.len()),
            before
        );
    }

    // ---- frontmatter ----

    #[test]
    fn frontmatter_is_its_own_block_and_roundtrips() {
        let src = "---\ntitle: 我的笔记\ntags: [a, b]\n---\n\n# 真标题\n\n正文\n";
        let doc = Document::from_markdown(src);
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        assert!(matches!(doc.block(1).kind, BlockKind::Heading { level: 1 }));
        assert_eq!(doc.to_markdown(), src);
        doc.check_invariants();
    }

    #[test]
    fn frontmatter_requires_doc_start() {
        // 前有空行 → 不是 frontmatter，退回「分割线 + Setext」既有行为
        let doc = Document::from_markdown("\n---\ntitle: x\n---\n");
        assert!(!matches!(doc.block(0).kind, BlockKind::Frontmatter));
        doc.check_invariants();
    }

    #[test]
    fn unclosed_frontmatter_falls_back_to_normal_parsing() {
        let src = "---\ntitle: 未闭合\n\n正文仍然可见\n";
        let doc = Document::from_markdown(src);
        assert!(
            !doc.blocks()
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Frontmatter)),
            "未闭合时不得吞并全文"
        );
        // 正文块必须仍然存在
        assert!(doc.block_count() >= 2);
        doc.check_invariants();
    }

    #[test]
    fn frontmatter_accepts_three_dots_terminator() {
        let src = "---\ntitle: x\n...\n\n正文\n";
        let doc = Document::from_markdown(src);
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        doc.check_invariants();
    }

    #[test]
    fn closing_frontmatter_at_end_of_document() {
        let src = "---\ntitle: x\n---";
        let doc = Document::from_markdown(src);
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        assert_eq!(doc.block_count(), 1);
        doc.check_invariants();
    }

    #[test]
    fn edit_inside_frontmatter_keeps_block_type() {
        let mut doc = Document::from_markdown("---\ntitle: 标题\n---\n\n正文\n");
        // 在 title 值里打字
        let at = doc.text_slice(0..doc.len_bytes()).find("标题").unwrap() + "标题".len();
        doc.insert(at, "改");
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        doc.check_invariants();
    }

    #[test]
    fn appending_closing_fence_converts_document_head_to_frontmatter() {
        // 起初未闭合（退化为分割线+段落），在末尾补 `---` 后应变为 frontmatter
        let mut doc = Document::from_markdown("---\ntitle: 标题\n\n正文\n");
        assert!(
            !doc.blocks()
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Frontmatter))
        );
        let at = doc.len_bytes();
        doc.insert(at, "---\n");
        assert!(
            matches!(doc.block(0).kind, BlockKind::Frontmatter),
            "补上闭合行后块 0 必须是 Frontmatter"
        );
        doc.check_invariants();
    }

    #[test]
    fn deleting_closing_fence_reverts_frontmatter() {
        let mut doc = Document::from_markdown("---\ntitle: 标题\n---\n\n正文\n");
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        // 删掉闭合行（含其后的换行）
        let closing = doc.text_slice(0..doc.len_bytes()).rfind("\n---\n").unwrap() + 1;
        doc.delete(closing..closing + 4);
        assert!(
            !doc.blocks()
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Frontmatter)),
            "闭合行删除后应退回普通解析"
        );
        doc.check_invariants();
    }

    #[test]
    fn editing_first_line_away_from_dashes_removes_frontmatter() {
        let mut doc = Document::from_markdown("---\ntitle: 标题\n---\n\n正文\n");
        assert!(matches!(doc.block(0).kind, BlockKind::Frontmatter));
        doc.delete(0..3); // 删掉首行的 `---`
        assert!(
            !doc.blocks()
                .iter()
                .any(|b| matches!(b.kind, BlockKind::Frontmatter))
        );
        doc.check_invariants();
    }

    #[test]
    fn frontmatter_does_not_count_towards_char_count() {
        let with_fm = Document::from_markdown("---\ntitle: 标题\ntags: [a]\n---\n\n正文\n");
        let without_fm = Document::from_markdown("正文\n");
        assert_eq!(
            with_fm.char_count(),
            without_fm.char_count(),
            "frontmatter 不应计入字数"
        );
        assert!(with_fm.frontmatter_char_count() > 0);
        assert_eq!(without_fm.frontmatter_char_count(), 0);
    }

    #[test]
    fn check_invariants_allows_whitespace_only_blank_lines() {
        // 纯空格/Tab 行是空行：不产生块、留在块间隙里，不变量必须接受
        let doc = Document::from_markdown("甲段\n   \n乙段");
        doc.check_invariants();
        assert_eq!(
            kinds(&doc),
            vec![BlockKind::Paragraph, BlockKind::Paragraph]
        );
        let doc2 = Document::from_markdown("# 标题\n\t\n正文");
        doc2.check_invariants();
    }
}

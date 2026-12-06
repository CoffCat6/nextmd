//! 撤销栈与事务（计划书 4.3 / 难点 4）。
//!
//! 架构收益：块结构完全由文本派生，事务只需记录 **文本逆操作**
//! （Rope 插入/删除 + 被删文本），撤销时逆序应用逆操作 + 增量重解析，
//! 块结构自愈，无需维护块级的逆操作。
//!
//! 成组策略（计划书难点 4）：同类型命令 800ms 内连续发生合并为一个
//! 事务；类型切换或超时开启新事务。Input（打字/IME 提交）与
//! Delete（退格）成组，保证"一次 Ctrl+Z 撤掉一句话而不是一个字"。

use std::time::{Duration, Instant};

use nmd_core::Document;

/// 同类型命令的成组时间窗。
const GROUP_WINDOW: Duration = Duration::from_millis(800);
/// 撤销栈事务数量上限，避免长时间会话内存无界增长。
const MAX_UNDO_TXS: usize = 1000;
/// 撤销栈文本字节上限（64 MB）。
const MAX_UNDO_BYTES: usize = 64 * 1024 * 1024;

/// 文档被原地改写时的同步信息（见 [`History::remap`]）。
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Rewrites {
    /// 改写前文档里每处改写的 `(起始, 旧长度, 新长度)`：按起始升序、互不重叠。
    pub splices: Vec<(usize, usize, usize)>,
    /// 「旧文本 → 新文本」。旧文本后面紧跟文本结束、空白或 [`Self::stops`] 之一才算一处改写，
    /// 这样 `a.png` 不会误中 `a.pngx`。
    pub pairs: Vec<(String, String)>,
    /// 旧文本之后标志着它结束的字符。
    pub stops: Vec<char>,
}

impl Rewrites {
    /// 是否没有任何改写。
    pub fn is_empty(&self) -> bool {
        self.splices.is_empty()
    }

    /// 把一段改写前的文本按改写规则换成改写后的文本。
    pub fn apply_to(&self, text: &str) -> String {
        let hits = find_hits(text, 0, self, &|at| text[at..].chars().next());
        replace_hits(text, 0, &hits, self)
    }

    /// 把改写前文档里的偏移换算到改写后；落在改写区间内部的偏移对齐到区间末尾。
    pub fn shift(&self, offset: usize) -> usize {
        let mut delta = 0isize;
        for &(start, old_len, new_len) in &self.splices {
            if offset <= start {
                break;
            }
            if offset < start + old_len {
                return (start as isize + delta).max(0) as usize + new_len;
            }
            delta += new_len as isize - old_len as isize;
        }
        (offset as isize + delta).max(0) as usize
    }
}

/// 文档里的一处改写：旧文本的位置与长度、改写后的长度差。
#[derive(Debug, Clone, Copy)]
struct Hit {
    start: usize,
    old_len: usize,
    delta: isize,
    /// 对应 [`Rewrites::pairs`] 的下标。
    pair: usize,
}

/// 找出 `text`（文档从 `at` 开始的一段）里的全部改写处；`next` 给出文档里某个偏移
/// 之后的第一个字符（停在一段文本的末尾时也要能判断后面是不是停字符）。
fn find_hits(
    text: &str,
    at: usize,
    rewrites: &Rewrites,
    next: &impl Fn(usize) -> Option<char>,
) -> Vec<Hit> {
    let mut hits = Vec::new();
    for (pair, (old, new)) in rewrites.pairs.iter().enumerate() {
        let mut from = 0usize;
        while let Some(rel) = text[from..].find(old.as_str()) {
            let m = from + rel;
            let (start, end) = (at + m, at + m + old.len());
            // 下一次从旧文本首字之后找起：同前缀的更长文件名不算命中，但更远处还可能有
            from = m + old.chars().next().map_or(1, char::len_utf8);
            let stops = |c: char| c.is_whitespace() || rewrites.stops.contains(&c);
            let free = hits
                .iter()
                .all(|h: &Hit| h.start + h.old_len <= start || h.start >= end);
            if next(end).is_none_or(stops) && free {
                hits.push(Hit {
                    start,
                    old_len: old.len(),
                    delta: new.len() as isize - old.len() as isize,
                    pair,
                });
            }
        }
    }
    hits.sort_by_key(|h| h.start);
    hits
}

/// 把 `text`（文档从 `at` 开始的一段）里的改写处换成新文本；`hits` 是其中全部改写处。
fn replace_hits(text: &str, at: usize, hits: &[Hit], rewrites: &Rewrites) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for h in hits {
        out.push_str(&text[cursor..h.start - at]);
        out.push_str(&rewrites.pairs[h.pair].1);
        cursor = h.start - at + h.old_len;
    }
    out.push_str(&text[cursor..]);
    out
}

/// 文档里 `at` 处的字符（已是末尾时为 `None`）。
fn char_after(doc: &Document, at: usize) -> Option<char> {
    let first = doc.byte_at(at)?;
    let len = match first {
        0x00..=0x7F => 1,
        0xC0..=0xDF => 2,
        0xE0..=0xEF => 3,
        _ => 4,
    };
    let mut buf = [first, 0, 0, 0];
    for (i, slot) in buf.iter_mut().enumerate().skip(1).take(len - 1) {
        *slot = doc.byte_at(at + i)?;
    }
    std::str::from_utf8(&buf[..len]).ok()?.chars().next()
}

/// 把偏移退到字符边界上。
fn floor_boundary(doc: &Document, mut at: usize) -> usize {
    while doc.byte_at(at).is_some_and(|b| b & 0xC0 == 0x80) {
        at -= 1;
    }
    at
}

/// 把偏移进到字符边界上。
fn ceil_boundary(doc: &Document, mut at: usize) -> usize {
    while doc.byte_at(at).is_some_and(|b| b & 0xC0 == 0x80) {
        at += 1;
    }
    at
}

/// 撤回一条前向编辑；编辑记录与文档内容对不上时返回 `false`。
fn rewind(edit: &RopeEdit, doc: &mut Document) -> bool {
    match edit {
        RopeEdit::Insert { at, text } => {
            let end = at + text.len();
            end <= doc.len_bytes() && doc.text_slice(*at..end) == *text && {
                doc.delete(*at..end);
                true
            }
        }
        RopeEdit::Delete { range, text } => {
            if range.start > doc.len_bytes() {
                return false;
            }
            doc.insert(range.start, text);
            true
        }
    }
}

/// 重放器（[`History::remap`] 用）：`old` 是原始文档（旧坐标），`new` 是同一文档按
/// 改写规则改写后的样子（新坐标），`hits` 记着 `old` 里每一处会被改写的地方。
struct Replay<'a> {
    rewrites: &'a Rewrites,
    old: Document,
    new: Document,
    hits: Vec<Hit>,
}

impl<'a> Replay<'a> {
    fn new(base: &Document, rewrites: &'a Rewrites) -> Self {
        let text = base.to_markdown();
        Self {
            rewrites,
            old: base.clone(),
            new: Document::from_markdown(&rewrites.apply_to(&text)),
            hits: find_hits(&text, 0, rewrites, &|at| text[at..].chars().next()),
        }
    }

    /// 旧文档里的偏移 → 新文档里的偏移（偏移不能落在一处改写中间）。
    fn map(&self, offset: usize) -> usize {
        let mut delta = 0isize;
        for h in &self.hits {
            if h.start + h.old_len > offset {
                break;
            }
            delta += h.delta;
        }
        (offset as isize + delta) as usize
    }

    /// 按旧坐标把一批事务依次重放，返回它们在新文档里的形态。
    fn run(&mut self, txs: Vec<Transaction>) -> Option<Vec<Transaction>> {
        let mut out = Vec::with_capacity(txs.len());
        for tx in txs {
            let mut edits = Vec::with_capacity(tx.edits.len());
            for edit in &tx.edits {
                edits.extend(self.edit(edit)?);
            }
            if !edits.is_empty() {
                out.push(Transaction { edits });
            }
        }
        Some(out)
    }

    /// 把一条前向编辑（旧坐标）应用到两份文档上，返回它在新文档里的形态。
    fn edit(&mut self, edit: &RopeEdit) -> Option<Vec<RopeEdit>> {
        // 触及范围 [a, b)（旧坐标）、放进去的新文本 `text`、被删掉的 `removed`
        let (a, b, text, removed) = match edit {
            RopeEdit::Insert { at, text } => (*at, *at, text.as_str(), ""),
            RopeEdit::Delete { range, text } => (range.start, range.end, "", text.as_str()),
        };
        // 触及范围前后各留一个「最长旧文本」的余量：这里面的改写处都可能受这次编辑影响
        let pad = self
            .rewrites
            .pairs
            .iter()
            .map(|(old, _)| old.len())
            .max()
            .unwrap_or(0);
        let lo = floor_boundary(&self.old, a.saturating_sub(pad.saturating_sub(1)));
        let hi = ceil_boundary(&self.old, (b + pad + 4).min(self.old.len_bytes()));
        let touches = |h: &Hit| h.start < hi && h.start + h.old_len > lo;
        let near_old = self.hits.iter().any(touches);
        // 旧文档照原样前进，再看新文档里同一带有没有（新出现的）改写处
        edit.apply(&mut self.old);
        let dl = text.len() as isize - (b - a) as isize;
        let slice = self.old.text_slice(lo..(hi as isize + dl) as usize);
        let fresh = find_hits(&slice, lo, self.rewrites, &|at| char_after(&self.old, at));

        // 一处改写都沾不上：新文档里只是同样的编辑平移到新位置
        if !near_old && fresh.is_empty() {
            let (x0, x1) = (self.map(a), self.map(b));
            let out = match edit {
                RopeEdit::Insert { text, .. } => {
                    self.new.insert(x0, text);
                    RopeEdit::Insert {
                        at: x0,
                        text: text.clone(),
                    }
                }
                RopeEdit::Delete { text, .. } => {
                    self.new.delete(x0..x1);
                    RopeEdit::Delete {
                        range: x0..x1,
                        text: text.clone(),
                    }
                }
            };
            for h in &mut self.hits {
                if h.start >= b {
                    h.start = (h.start as isize + dl) as usize;
                }
            }
            return Some(vec![out]);
        }

        // 沾上了：把「触及范围 + 所有沾边的改写处」整体当作一个窗口，新文档里把窗口
        // 换成「窗口内容改写之后」的样子。窗口用旧文档坐标表示；新文本在旧坐标里占的是
        // 空区间（插入）或原来的 [a, b)（删除），所以它到新文档坐标的右界是 w1 + dl。
        // 紧贴边界的改写处也算沾边：紧跟其后插入、或删掉它的停字符，都会让它不再成立。
        let added = text.len();
        let (mut w0, mut w1) = (a, b);
        loop {
            let before = (w0, w1);
            let w1n = (w1 as isize + dl) as usize;
            for h in &self.hits {
                if h.start <= w1 && h.start + h.old_len >= w0 {
                    w0 = w0.min(h.start);
                    w1 = w1.max(h.start + h.old_len);
                }
            }
            for h in &fresh {
                if h.start <= w1n && h.start + h.old_len >= w0 {
                    let end = (h.start + h.old_len) as isize;
                    let start = if h.start >= a + added {
                        (h.start as isize - dl) as usize
                    } else {
                        h.start.min(a)
                    };
                    w0 = w0.min(start);
                    w1 = w1.max((end - dl).max(b as isize) as usize);
                }
            }
            if before == (w0, w1) {
                break;
            }
        }
        let w1n = (w1 as isize + dl) as usize;
        let old_win = format!(
            "{}{}{}",
            self.old.text_slice(w0..a),
            if added > 0 { "" } else { removed },
            self.old.text_slice(a + added..w1n)
        );
        let kept: Vec<Hit> = self
            .hits
            .iter()
            .copied()
            .filter(|h| h.start >= w0 && h.start + h.old_len <= w1)
            .collect();
        let r_old = replace_hits(&old_win, w0, &kept, self.rewrites);
        let new_win = self.old.text_slice(w0..w1n);
        let fresh: Vec<Hit> = fresh
            .iter()
            .copied()
            .filter(|h| h.start >= w0 && h.start + h.old_len <= w1n)
            .collect();
        let r_new = replace_hits(&new_win, w0, &fresh, self.rewrites);
        let (x0, x1) = (self.map(w0), self.map(w1));
        // 新文档里的窗口内容应当正是「旧窗口内容改写之后」的样子，否则说明重放已经对不上
        if self.new.text_slice(x0..x1) != r_old {
            return None;
        }
        self.new.delete(x0..x1);
        self.new.insert(x0, &r_new);
        // 窗口里的旧改写处作废，换成新文本里的；窗口后面的整体平移
        self.hits
            .retain(|h| h.start + h.old_len < w0 || h.start > w1);
        for h in &mut self.hits {
            if h.start > w1 {
                h.start = (h.start as isize + dl) as usize;
            }
        }
        self.hits.extend(fresh);
        self.hits.sort_by_key(|h| h.start);
        let mut out = Vec::new();
        if x0 < x1 {
            out.push(RopeEdit::Delete {
                range: x0..x1,
                text: r_old,
            });
        }
        if !r_new.is_empty() {
            out.push(RopeEdit::Insert {
                at: x0,
                text: r_new,
            });
        }
        Some(out)
    }
}

/// 命令类型（成组依据）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandKind {
    /// 打字、IME 提交、Enter、自动配对。
    Input,
    /// 退格、删除。
    Delete,
    /// 粘贴：内容往往比一次键入大得多，不该和随后的打字并成一个事务。
    Paste,
    /// 行内与块级格式切换：加粗、斜体、链接、标题、列表、引用。
    Format,
    /// 表格结构操作：增删行列、对齐、整表选择后的改写。
    Table,
    /// 查找替换：单处或全部。
    Replace,
    /// 其它成批改写：任务勾选、代码块语言、行移动与复制、采纳 AI 续写、插入片段。
    Edit,
}

/// 单条文本编辑（前向）。删除记录被删文本，逆操作因此自包含。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RopeEdit {
    Insert {
        at: usize,
        text: String,
    },
    Delete {
        range: std::ops::Range<usize>,
        text: String,
    },
}

impl RopeEdit {
    fn inverse(&self) -> RopeEdit {
        match self {
            RopeEdit::Insert { at, text } => RopeEdit::Delete {
                range: *at..*at + text.len(),
                text: text.clone(),
            },
            RopeEdit::Delete { range, text } => RopeEdit::Insert {
                at: range.start,
                text: text.clone(),
            },
        }
    }

    /// 应用到文档，返回编辑后的光标锚点（插入末尾 / 删除起点）。
    fn apply(&self, doc: &mut Document) -> usize {
        match self {
            RopeEdit::Insert { at, text } => doc.insert(*at, text),
            RopeEdit::Delete { range, text: _ } => {
                doc.delete(range.clone());
                range.start
            }
        }
    }
}

/// 事务：一批按前向顺序应用的文本编辑。
#[derive(Debug, Clone, Default)]
pub struct Transaction {
    edits: Vec<RopeEdit>,
}

impl Transaction {
    fn byte_size(&self) -> usize {
        self.edits
            .iter()
            .map(|e| match e {
                RopeEdit::Insert { text, .. } | RopeEdit::Delete { text, .. } => text.len(),
            })
            .sum()
    }
}

/// 撤销栈。
#[derive(Debug, Clone, Default)]
pub struct History {
    /// 撤销栈（同 crate 的 search 模块也需操作事务）。
    pub(crate) undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    last_group: Option<(CommandKind, Instant)>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记录一条编辑；符合成组条件时并入栈顶事务。
    pub fn record(&mut self, edit: RopeEdit, kind: CommandKind, now: Instant) {
        self.record_batch(vec![edit], kind, now);
    }

    /// 记录一批编辑（如 IME 提交 = 删 preedit + 插最终文本），整批并入
    /// 同一事务，保证撤销的原子性。
    pub fn record_batch(&mut self, edits: Vec<RopeEdit>, kind: CommandKind, now: Instant) {
        // 有重做分支时，新编辑使其失效（标准编辑器语义）
        self.redo.clear();
        let grouped = self.last_group.is_some_and(|(last_kind, at)| {
            last_kind == kind && now.duration_since(at) <= GROUP_WINDOW
        });
        match (grouped, self.undo.last_mut()) {
            (true, Some(tx)) => tx.edits.extend(edits),
            _ => self.undo.push(Transaction { edits }),
        }
        self.enforce_budget();
        self.last_group = Some((kind, now));
    }

    /// 超出事务数或字节预算时从栈底淘汰最旧事务（至少保留最新 1 条）。
    fn enforce_budget(&mut self) {
        if self.undo.len() > MAX_UNDO_TXS {
            let excess = self.undo.len() - MAX_UNDO_TXS;
            self.undo.drain(..excess);
        }
        let mut total: usize = self.undo.iter().map(Transaction::byte_size).sum();
        while total > MAX_UNDO_BYTES && self.undo.len() > 1 {
            let removed = self.undo.remove(0);
            total = total.saturating_sub(removed.byte_size());
        }
    }

    /// 撤销一个事务，返回新的光标锚点。
    pub fn undo(&mut self, doc: &mut Document) -> Option<usize> {
        let tx = self.undo.pop()?;
        let mut anchor = None;
        for edit in tx.edits.iter().rev() {
            anchor = Some(edit.inverse().apply(doc));
        }
        self.redo.push(tx);
        self.last_group = None;
        anchor
    }

    /// 重做一个事务，返回新的光标锚点。
    pub fn redo(&mut self, doc: &mut Document) -> Option<usize> {
        let tx = self.redo.pop()?;
        let mut anchor = None;
        for edit in &tx.edits {
            anchor = Some(edit.apply(doc));
        }
        self.undo.push(tx);
        anchor
    }

    /// 文档被原地改写后同步撤销栈（保存时把临时图片迁进 `assets/` 就属于这种情况），
    /// 使撤销/重做恢复出来的一直是改写后的内容，而不是又变回已经不存在的旧路径。
    ///
    /// 做法：在文档副本上把撤销栈、重做栈全部撤回到最初的状态，再按原始编辑**从头重放**
    /// 一遍——一路是原文档（旧坐标），一路是改写后的文档（新坐标）。碰不到任何改写处的
    /// 编辑只是位置平移；沾上的（插入了会被改写的文本、删改把它拆开或拼起来）则换成
    /// 「删掉旧片段 + 插入改写后的片段」。`doc` 是改写**前**的文档。
    ///
    /// 返回 `false` 表示无法保证一致（编辑记录与文档内容对不上），调用方应当清空撤销栈。
    pub fn remap(&mut self, doc: &Document, rewrites: &Rewrites) -> bool {
        let original = doc.to_markdown();
        let undo = std::mem::take(&mut self.undo);
        let redo = std::mem::take(&mut self.redo);
        self.last_group = None;
        // 重做栈的事务是从「撤销栈全部撤掉」的状态出发的另一条分支
        let mut base = doc.clone();
        for tx in undo.iter().rev() {
            for edit in tx.edits.iter().rev() {
                if !rewind(edit, &mut base) {
                    return false;
                }
            }
        }
        let redone = Replay::new(&base, rewrites).run({
            let mut redo = redo;
            redo.reverse();
            redo
        });
        let mut replay = Replay::new(&base, rewrites);
        let (Some(redone), Some(undone)) = (redone, replay.run(undo)) else {
            return false;
        };
        // 重放到最后应当正好是：原文档，以及按改写规则改写后的原文档
        if replay.old.to_markdown() != original
            || replay.new.to_markdown() != rewrites.apply_to(&original)
        {
            return false;
        }
        self.undo = undone;
        self.redo = redone;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Selection;

    // 未来时刻序列：ms 单调递增即时间前进，且 duration_since 恒安全
    fn t(ms: u64) -> Instant {
        Instant::now() + Duration::from_millis(ms)
    }

    #[test]
    fn paste_and_formatting_are_undone_as_their_own_transactions() {
        let mut doc = Document::from_markdown("甲段");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(6);
        // 粘贴后立刻接着打字：两件事都在 800ms 内，但不该并成一个撤销事务
        crate::commands::paste(&mut doc, &mut sel, &mut hist, "【粘贴】", t(100));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙", t(200));
        assert_eq!(doc.to_markdown(), "甲段【粘贴】乙");
        assert_eq!(hist.undo.len(), 2);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲段【粘贴】");
        let anchor = hist.undo(&mut doc).expect("还有一次撤销");
        assert_eq!(doc.to_markdown(), "甲段");
        let mut sel = Selection::collapsed(anchor);
        // 连续键入仍然成组：三次键入一次撤销
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "一", t(300));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "二", t(500));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "三", t(700));
        assert_eq!(doc.to_markdown(), "甲段一二三");
        assert_eq!(hist.undo.len(), 1);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲段");
    }

    #[test]
    fn format_and_replace_commands_do_not_group_with_typing() {
        let mut doc = Document::from_markdown("甲");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(3);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙", t(100));
        crate::commands::toggle_line_prefix(
            &mut doc,
            &mut sel,
            &mut hist,
            crate::commands::LinePrefixMode::Bullet,
            t(200),
        );
        assert_eq!(doc.to_markdown(), "- 甲乙");
        // 键入与格式切换各自成事务：先撤掉列表标记，再撤掉键入
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲乙");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲");
        // 全部替换自成一个事务
        let mut sel = Selection::collapsed(3);
        crate::search::replace_all_with_search(
            &mut doc,
            &mut sel,
            &mut hist,
            "甲",
            "丙",
            crate::SearchOptions::default(),
            t(300),
        );
        assert_eq!(doc.to_markdown(), "丙");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "甲");
    }

    /// 临时图片迁移那类改写：旧路径 → 新路径，后面必须紧跟停字符才算一处。
    fn link_rewrites() -> Rewrites {
        Rewrites {
            pairs: vec![(TMP_PATH.to_string(), NEW_PATH.to_string())],
            stops: vec![')', '"', '\'', '<', '>'],
            ..Rewrites::default()
        }
    }

    const TMP_PATH: &str = "/tmp/nextmd-assets/a.png";
    const NEW_PATH: &str = "assets/a.png";
    const TMP_LINK: &str = "![](/tmp/nextmd-assets/a.png)";
    const NEW_LINK: &str = "![](assets/a.png)";

    fn insert(at: usize, text: &str) -> RopeEdit {
        RopeEdit::Insert {
            at,
            text: text.to_string(),
        }
    }

    #[test]
    fn rewrites_follow_the_text_and_respect_stops() {
        let rw = link_rewrites();
        // 同一路径出现多次都改写；`a.pngx` 是另一个文件名，不能被 `a.png` 误中
        assert_eq!(
            rw.apply_to(&format!("{TMP_LINK} {TMP_PATH}x {TMP_PATH}")),
            format!("{NEW_LINK} {TMP_PATH}x {NEW_PATH}")
        );
        // 光标换算：落在改写区间内部的对齐到区间末尾，停在区间起点上的不动
        let rw = Rewrites {
            splices: vec![(5, 10, 2), (20, 3, 4)],
            ..Rewrites::default()
        };
        assert_eq!(
            (rw.shift(0), rw.shift(5), rw.shift(7), rw.shift(10)),
            (0, 5, 7, 7)
        );
        assert_eq!((rw.shift(20), rw.shift(25)), (12, 18));
    }

    #[test]
    fn remap_keeps_undo_working_after_an_in_place_rewrite() {
        // 粘贴图片后接着打字，保存时图片迁进 assets/
        let mut hist = History::new();
        hist.record(insert(0, TMP_LINK), CommandKind::Paste, t(100));
        hist.record(insert(29, " 甲"), CommandKind::Input, t(200));
        let doc = Document::from_markdown(&format!("{TMP_LINK} 甲"));
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(&format!("{NEW_LINK} 甲"));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), NEW_LINK);
        // 再撤销图片也没了，而不是变回临时路径
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "");
        hist.redo(&mut doc);
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), format!("{NEW_LINK} 甲"));
    }

    #[test]
    fn remap_joins_a_link_split_across_transactions() {
        // `![](` 是打出来的，路径是粘贴的：改写处横跨两个事务
        let mut hist = History::new();
        hist.record(insert(0, "![]("), CommandKind::Input, t(100));
        hist.record(
            insert(4, "/tmp/nextmd-assets/a.png)"),
            CommandKind::Paste,
            t(200),
        );
        hist.record(insert(29, " 甲"), CommandKind::Input, t(300));
        let doc = Document::from_markdown(&format!("{TMP_LINK} 甲"));
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(&format!("{NEW_LINK} 甲"));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), NEW_LINK);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "![](");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "");
        for _ in 0..3 {
            hist.redo(&mut doc);
        }
        assert_eq!(doc.to_markdown(), format!("{NEW_LINK} 甲"));
    }

    #[test]
    fn remap_joins_a_link_by_deleting_what_split_it() {
        // 路径中间原来夹着一段别的内容，删掉之后两半拼成了临时路径
        let mut hist = History::new();
        hist.record(insert(0, "![](/tmp/nextmd-"), CommandKind::Input, t(100));
        hist.record(insert(16, "XXX"), CommandKind::Input, t(200));
        hist.record(insert(19, "assets/a.png)"), CommandKind::Input, t(300));
        hist.record(
            RopeEdit::Delete {
                range: 16..19,
                text: "XXX".to_string(),
            },
            CommandKind::Delete,
            t(1000),
        );
        let doc = Document::from_markdown(TMP_LINK);
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(NEW_LINK);
        // 撤销那次删除：回到「拼起来之前」，改写也随之消失
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "![](/tmp/nextmd-XXXassets/a.png)");
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), NEW_LINK);
    }

    #[test]
    fn remap_undoes_back_to_the_rewritten_state() {
        // 图片之后紧接着多打了一个字符：临时路径不再成立，但撤销那一下应当回到改写后的图片
        let mut hist = History::new();
        hist.record(insert(0, TMP_PATH), CommandKind::Paste, t(100));
        hist.record(insert(24, "x"), CommandKind::Input, t(1000));
        let doc = Document::from_markdown(&format!("{TMP_PATH}x"));
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(&format!("{TMP_PATH}x"));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), NEW_PATH);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "");
    }

    #[test]
    fn remap_when_the_rewrite_sits_before_older_edits() {
        // 先打的字在后、图片插在最前面：更早的事务里图片还不存在，偏移不能跟着动
        let mut hist = History::new();
        hist.record(insert(0, "abc"), CommandKind::Input, t(100));
        hist.record(insert(0, TMP_LINK), CommandKind::Paste, t(1000));
        hist.record(insert(32, "z"), CommandKind::Input, t(2000));
        let doc = Document::from_markdown(&format!("{TMP_LINK}abcz"));
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(&format!("{NEW_LINK}abcz"));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), format!("{NEW_LINK}abc"));
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "abc");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "");
        for _ in 0..3 {
            hist.redo(&mut doc);
        }
        assert_eq!(doc.to_markdown(), format!("{NEW_LINK}abcz"));
    }

    #[test]
    fn remap_keeps_the_redo_branch() {
        // 同一张图片粘了两次，又撤销了一次：重做栈里的那条也要跟着改写
        let mut hist = History::new();
        hist.record(insert(0, TMP_LINK), CommandKind::Paste, t(100));
        hist.record(insert(0, TMP_LINK), CommandKind::Paste, t(1000));
        let mut doc = Document::from_markdown(&format!("{TMP_LINK}{TMP_LINK}"));
        hist.undo(&mut doc);
        assert!(hist.remap(&doc, &link_rewrites()));
        let mut doc = Document::from_markdown(NEW_LINK);
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "");
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), NEW_LINK);
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), format!("{NEW_LINK}{NEW_LINK}"));
    }

    #[test]
    fn remap_rewrites_deleted_text_and_shifts_offsets() {
        let mut hist = History::new();
        hist.record(insert(23, "乙"), CommandKind::Input, t(100));
        hist.record(
            RopeEdit::Delete {
                range: 16..19,
                text: "甲".to_string(),
            },
            CommandKind::Delete,
            t(1000),
        );
        let doc = Document::from_markdown("开头旧文本  丙乙");
        let rw = Rewrites {
            pairs: vec![("旧文本".to_string(), "新".to_string())],
            ..Rewrites::default()
        };
        assert!(hist.remap(&doc, &rw));
        let mut doc = Document::from_markdown("开头新  丙乙");
        // 删掉的「甲」撤销时原样放回（位置已经平移）
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "开头新 甲 丙乙");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "开头新 甲 丙");
        hist.redo(&mut doc);
        hist.redo(&mut doc);
        assert_eq!(doc.to_markdown(), "开头新  丙乙");
    }

    #[test]
    fn remap_refuses_when_edits_do_not_match_the_document() {
        // 编辑记录与文档内容对不上：不能带着错位的偏移继续用
        let mut hist = History::new();
        hist.record(insert(0, "x"), CommandKind::Input, t(100));
        let doc = Document::from_markdown("y");
        assert!(!hist.remap(&doc, &link_rewrites()));
        assert!(hist.undo.is_empty() && hist.redo.is_empty());
        // 撤销栈、重做栈本来就是空的：无事可做，也不算失败
        assert!(hist.remap(&doc, &link_rewrites()));
    }

    #[test]
    fn undo_redo_roundtrip_restores_text() {
        let mut doc = Document::from_markdown("甲段");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(6);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙段", t(100));
        assert_eq!(doc.to_markdown(), "甲段乙段");
        assert_eq!(hist.undo(&mut doc), Some(6));
        assert_eq!(doc.to_markdown(), "甲段");
        assert_eq!(hist.redo(&mut doc), Some(12));
        assert_eq!(doc.to_markdown(), "甲段乙段");
    }

    #[test]
    fn grouping_same_kind_within_window() {
        let mut doc = Document::from_markdown("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "你", t(0));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "好", t(500));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "吗", t(799));
        // 800ms 窗口内同类型 → 一个事务，一次撤销全撤
        assert_eq!(hist.undo(&mut doc), Some(0));
        assert_eq!(doc.to_markdown(), "");
        assert_eq!(hist.redo(&mut doc), Some(9));
        assert_eq!(doc.to_markdown(), "你好吗");
    }

    #[test]
    fn kind_switch_and_timeout_start_new_transaction() {
        let mut doc = Document::from_markdown("ab");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(2);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "x", t(0));
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(100)); // 类型切换
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "y", t(200));
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "z", t(1200)); // 超时
        assert_eq!(doc.to_markdown(), "abyz");
        // 四个事务：[x 输入] [x 退格] [y 输入] [z 输入（超时）]
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "aby");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "ab");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "abx");
        hist.undo(&mut doc);
        assert_eq!(doc.to_markdown(), "ab");
    }

    #[test]
    fn backspace_group_undoes_word() {
        let mut doc = Document::from_markdown("中文ab");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(8); // "ab" 末尾（中=3 文=3 a=1 b=1）
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(0));
        crate::commands::backspace(&mut doc, &mut sel, &mut hist, t(300));
        assert_eq!(doc.to_markdown(), "中文");
        assert_eq!(sel.head, 6);
        // 撤销把锚点回写给光标（UI 层同此约定）
        sel = Selection::collapsed(hist.undo(&mut doc).unwrap());
        assert_eq!(doc.to_markdown(), "中文ab");
        assert_eq!(sel.head, 8);
    }

    #[test]
    fn new_edit_clears_redo_branch() {
        let mut doc = Document::from_markdown("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "甲", t(0));
        sel = Selection::collapsed(hist.undo(&mut doc).unwrap()); // 撤销锚点回写光标
        assert!(hist.can_redo());
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "乙", t(100));
        assert!(!hist.can_redo());
        assert_eq!(doc.to_markdown(), "乙");
    }

    #[test]
    fn undo_across_structural_edit_restores_blocks() {
        let mut doc = Document::from_markdown("一段");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(6);
        // Enter（Input）拆成两段 + 空行
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "\n\n", t(0));
        assert_eq!(doc.block_count(), 1); // 尾部空行不产生块
        crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "二段", t(100));
        assert_eq!(doc.block_count(), 2);
        hist.undo(&mut doc); // 撤"二段"
        assert_eq!(doc.block_count(), 1);
        hist.undo(&mut doc); // 撤"\n\n"，块结构自愈
        assert_eq!(doc.to_markdown(), "一段");
        assert_eq!(doc.block_count(), 1);
        doc.check_invariants();
    }

    #[test]
    fn undo_stack_respects_max_transaction_cap() {
        let mut doc = Document::from_markdown("");
        let mut hist = History::new();
        let mut sel = Selection::collapsed(0);
        let base = Instant::now();
        for i in 0..(MAX_UNDO_TXS + 50) {
            // 相邻编辑间隔超过 GROUP_WINDOW，产生独立事务
            let ts = base + Duration::from_millis((i as u64 + 1) * 1000);
            crate::commands::insert_text(&mut doc, &mut sel, &mut hist, "a", ts);
        }
        assert_eq!(hist.undo.len(), MAX_UNDO_TXS);
    }
}

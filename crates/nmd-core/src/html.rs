//! HTML → Markdown 转换（粘贴网页、Word 等富文本内容时使用）。
//!
//! 只还原 HTML 里常见的**结构**：标题、段落、强调、链接、图片、行内代码、
//! 代码块、有序 / 无序 / 任务列表、引用、表格、分割线。样式、脚本、注释与
//! 未知标签一律丢弃，但标签里的文字保留。
//!
//! 设计取向是容错优先于完整：输入来自各种程序的剪贴板，会有未闭合标签、
//! 带命名空间前缀的标签（Word 的 `o:p`）和条件注释，解析器从不报错，
//! 尽力输出可读的 Markdown。HTML 里没有任何可转换的结构时返回 `None`，
//! 调用方据此回退到纯文本。

use std::fmt::Write as _;

/// 把 HTML 片段转成 Markdown。
///
/// HTML 里没有可转换的结构（只有纯文字、`<meta>`、`<span>` 之类）时返回 `None`，
/// 此时直接使用纯文本更准确。
pub fn html_to_markdown(html: &str) -> Option<String> {
    let mut converter = Converter::fresh();
    for token in tokenize(html) {
        match token {
            Token::Text(text) => converter.text(&text),
            Token::Tag(tag) => converter.tag(&tag),
        }
    }
    converter.finish()
}

/// 一段 Markdown 是否只有行内内容（粗体、链接、行内代码等）而没有块级结构。
pub fn is_inline_fragment(markdown: &str) -> bool {
    use pulldown_cmark::{Event, Options, Parser, Tag};
    let mut depth = 0usize;
    let mut paragraphs = 0usize;
    for event in Parser::new_ext(markdown, Options::all()) {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    if !matches!(tag, Tag::Paragraph) {
                        return false;
                    }
                    paragraphs += 1;
                }
                depth += 1;
            }
            Event::End(_) => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    paragraphs == 1
}

/// 把 HTML 转换结果插入文档时实际写入的文本；`before` / `after` 是选区前后
/// 同一行上的文字。
///
/// * 只有行内格式：原样插入选区处，与前后文字连成一句
/// * 含有标题、列表、表格等块级结构：前后各空一行，选区前后的文字各成一段。
///   只隔一个换行的话，`#`、`- ` 这些标记会粘连在文字上而失去作用，
///   段落也会和前后的文字并成同一段
pub fn markdown_for_paste(markdown: &str, before: &str, after: &str) -> String {
    let markdown = markdown.trim_end();
    if is_inline_fragment(markdown) {
        return markdown.to_string();
    }
    let lead = if before.trim().is_empty() { "" } else { "\n\n" };
    let tail = if after.trim().is_empty() { "" } else { "\n\n" };
    format!("{lead}{markdown}{tail}")
}

// ---------------------------------------------------------------------------
// 词法：把 HTML 切成「文字片段」与「标签」
// ---------------------------------------------------------------------------

/// 解析出的一个开始或结束标签。
struct Tag {
    name: String,
    closing: bool,
    attrs: Vec<(String, String)>,
}

impl Tag {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }
}

enum Token {
    Text(String),
    Tag(Tag),
}

/// 切分 HTML。孤立的 `<`（未转义的小于号）按文字处理。
fn tokenize(html: &str) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut rest = html;
    while let Some(lt) = rest.find('<') {
        if lt > 0 {
            tokens.push(Token::Text(decode_entities(&rest[..lt])));
        }
        let tail = &rest[lt..];
        if tail.starts_with("<!--") {
            rest = &tail[tail.find("-->").map_or(tail.len(), |end| end + 3)..];
        } else if tail.starts_with("<!") || tail.starts_with("<?") {
            rest = &tail[tail.find('>').map_or(tail.len(), |end| end + 1)..];
        } else if tail[1..]
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '/')
        {
            let end = find_tag_end(tail);
            if let Some(tag) = parse_tag(&tail[1..end]) {
                tokens.push(Token::Tag(tag));
            }
            rest = &tail[end + 1..];
        } else {
            tokens.push(Token::Text("<".to_string()));
            rest = &tail[1..];
        }
    }
    if !rest.is_empty() {
        tokens.push(Token::Text(decode_entities(rest)));
    }
    tokens
}

/// 找到标签结束的 `>` 下标，引号内的 `>` 不算。找不到时取末尾。
fn find_tag_end(tag: &str) -> usize {
    let mut quote = None;
    for (index, c) in tag.char_indices().skip(1) {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c == '>' => return index,
            None => {}
        }
    }
    tag.len().saturating_sub(1)
}

/// 解析 `<` 与 `>` 之间的内容：`/p`、`a href="x" data-flag` 等。
fn parse_tag(src: &str) -> Option<Tag> {
    let src = src.trim().trim_end_matches('/');
    let (closing, src) = src.strip_prefix('/').map_or((false, src), |s| (true, s));
    let name_end = src.find(char::is_whitespace).unwrap_or(src.len());
    if name_end == 0 {
        return None;
    }
    let mut attrs = Vec::new();
    let mut rest = &src[name_end..];
    while !rest.trim_start().is_empty() {
        rest = rest.trim_start();
        let key_end = rest
            .find(|c: char| c.is_whitespace() || c == '=')
            .unwrap_or(rest.len());
        let key = &rest[..key_end];
        rest = &rest[key_end..];
        let mut value = String::new();
        if let Some(after_eq) = rest.strip_prefix('=') {
            let after_eq = after_eq.trim_start();
            match after_eq.chars().next().filter(|c| *c == '"' || *c == '\'') {
                Some(quote) => {
                    let body = &after_eq[1..];
                    let end = body.find(quote).unwrap_or(body.len());
                    value = decode_entities(&body[..end]);
                    rest = body[end..].strip_prefix(quote).unwrap_or(&body[end..]);
                }
                None => {
                    let end = after_eq.find(char::is_whitespace).unwrap_or(after_eq.len());
                    value = decode_entities(&after_eq[..end]);
                    rest = &after_eq[end..];
                }
            }
        }
        if !key.is_empty() {
            attrs.push((key.to_ascii_lowercase(), value));
        }
    }
    Some(Tag {
        name: src[..name_end].to_ascii_lowercase(),
        closing,
        attrs,
    })
}

/// 解码常见 HTML 实体：命名实体与十进制 / 十六进制数字实体。
///
/// 不间断空格（`&nbsp;`）保留为 U+00A0；不认识的实体原样保留。
fn decode_entities(text: &str) -> String {
    if !text.contains('&') {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(end) = tail[1..].find(';').map(|end| end + 1) else {
            out.push_str(tail);
            return out;
        };
        let body = &tail[1..end];
        let decoded = match body {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some('\u{a0}'),
            "ensp" => Some('\u{2002}'),
            "emsp" => Some('\u{2003}'),
            "hellip" => Some('…'),
            "mdash" => Some('—'),
            "ndash" => Some('–'),
            "laquo" => Some('«'),
            "raquo" => Some('»'),
            "ldquo" => Some('“'),
            "rdquo" => Some('”'),
            "lsquo" => Some('‘'),
            "rsquo" => Some('’'),
            "copy" => Some('©'),
            "reg" => Some('®'),
            "times" => Some('×'),
            "middot" => Some('·'),
            _ => body.strip_prefix('#').and_then(|digits| {
                digits
                    .strip_prefix(['x', 'X'])
                    .map_or_else(
                        || digits.parse().ok(),
                        |hex| u32::from_str_radix(hex, 16).ok(),
                    )
                    .and_then(char::from_u32)
            }),
        };
        match decoded {
            Some(c) => out.push(c),
            None => out.push_str(&tail[..=end]),
        }
        rest = &tail[end + 1..];
    }
    out.push_str(rest);
    out
}

// ---------------------------------------------------------------------------
// 文本工具
// ---------------------------------------------------------------------------

/// 是否属于可折叠的空白。不间断空格（U+00A0）有排版含义，不折叠。
fn is_collapsible_space(c: char) -> bool {
    c.is_whitespace() && c != '\u{a0}'
}

/// 把文字按「空白段 / 非空白段」交替切分，每段带上「是否为空白」。
fn split_whitespace_runs(text: &str) -> impl Iterator<Item = (bool, &str)> {
    let mut rest = text;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        let is_space = rest.chars().next().is_some_and(is_collapsible_space);
        let end = rest
            .char_indices()
            .find(|(_, c)| is_collapsible_space(*c) != is_space)
            .map_or(rest.len(), |(index, _)| index);
        let (piece, tail) = rest.split_at(end);
        rest = tail;
        Some((is_space, piece))
    })
}

/// 字符 `ch` 在文字里最长的连续个数。
fn longest_run(text: &str, ch: char) -> usize {
    text.split(|c| c != ch).map(str::len).max().unwrap_or(0)
}

/// 转义正文里会被当成 Markdown 语法的字符。
///
/// `at_line_start`：这段文字位于行首（紧随列表 / 引用前缀），此时还要处理
/// 会开启新块的写法：`#`、`>`、`- `、`1. ` 等。
fn escape_text(text: &str, at_line_start: bool, in_table: bool) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        let leading = at_line_start && index == 0;
        match c {
            '\\' | '*' | '_' | '`' | '[' | ']' | '<' | '~' => {
                out.push('\\');
                out.push(c);
            }
            '|' if in_table => out.push_str("\\|"),
            '#' | '>' | '+' | '-' | '=' if leading => {
                out.push('\\');
                out.push(c);
            }
            '0'..='9' if leading => {
                // 「1. 」「1) 」开头的文字会被当成有序列表：转义分隔符
                let digits = chars.iter().take_while(|c| c.is_ascii_digit()).count();
                let separator = chars.get(digits).filter(|c| matches!(c, '.' | ')'));
                let starts_list =
                    separator.is_some() && matches!(chars.get(digits + 1), Some(' ') | None);
                for &digit in &chars[..digits] {
                    out.push(digit);
                }
                if let Some(separator) = separator {
                    if starts_list {
                        out.push('\\');
                    }
                    out.push(*separator);
                }
                index += digits + usize::from(separator.is_some());
                continue;
            }
            _ => out.push(c),
        }
        index += 1;
    }
    out
}

/// 链接目标里的空格与括号在 Markdown 链接里有特殊含义。
fn escape_url(url: &str) -> String {
    url.trim()
        .replace(' ', "%20")
        .replace('(', "\\(")
        .replace(')', "\\)")
}

/// 链接标题：非空时输出带前导空格的 `"标题"`。
/// `<img>` 的 `width` / `height` 属性 → Markdown 尺寸标注 ` =WxH`（没有则空串）。
/// 只认纯数字（`600px` 之类的写法留给浏览器默认尺寸）；只有一个且宽高比未知时
/// 只写那一侧，交给解析时按原图比例补齐。
fn image_size_annotation(tag: &Tag) -> String {
    let pixels = |name: &str| tag.attr(name).and_then(|v| v.trim().parse::<u32>().ok());
    match (pixels("width"), pixels("height")) {
        (None, None) => String::new(),
        (w, h) => format!(
            " ={}x{}",
            w.map(|v| v.to_string()).unwrap_or_default(),
            h.map(|v| v.to_string()).unwrap_or_default()
        ),
    }
}

fn format_title(title: &str) -> String {
    let title = title.trim();
    if title.is_empty() {
        String::new()
    } else {
        format!(" \"{}\"", title.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// `class="language-x"` 或 `class="lang-x"` 里的语言名。
fn language_class(tag: &Tag) -> String {
    tag.attr("class")
        .unwrap_or("")
        .split_whitespace()
        .find_map(|class| {
            class
                .strip_prefix("language-")
                .or_else(|| class.strip_prefix("lang-"))
        })
        .unwrap_or("")
        .to_string()
}

/// 元素是否声明了保留空白的样式（`white-space: pre`）。VS Code 等程序复制的
/// 代码没有 `<pre>`，而是靠这个样式保持缩进。
fn is_preformatted(tag: &Tag) -> bool {
    tag.attr("style").is_some_and(|style| {
        style
            .split_once("white-space")
            .is_some_and(|(_, rest)| rest.trim_start_matches([':', ' ']).starts_with("pre"))
    })
}

// ---------------------------------------------------------------------------
// 转换：基于状态机的流式输出
// ---------------------------------------------------------------------------

/// 一个打开的列表：有序或无序、下一个列表项的序号，以及它是在第几层引用里打开的。
struct List {
    ordered: bool,
    next: usize,
    quote: usize,
}

struct Cell {
    buf: String,
}

/// 代码块状态：围栏语言、开启它的元素名（用于配对结束标签）与原文缓冲。
struct Pre {
    lang: String,
    opener: String,
    /// 开启元素内部同名元素的嵌套层数，用来配对正确的结束标签。
    nested: usize,
    buf: String,
}

struct Link {
    href: String,
    title: String,
    buf: String,
}

#[derive(Default)]
struct Table {
    rows: Vec<Vec<Cell>>,
    row: Vec<Cell>,
    caption: String,
}

struct Converter {
    out: String,
    /// 当前行还没有任何内容，等待下一个块开始。
    fresh: bool,
    /// 刚结束一个块：下一个块开始前先补一个空行。
    after_block: bool,
    /// 下一个块要紧接前一个块（同一列表的相邻项、列表项里直接出现的子列表），不空行。
    no_blank: bool,
    /// 上一个文字片段以空白结尾，遇到下一段文字前需要补一个空格。
    pending_space: bool,
    /// 当前行（或单元格、链接文字）是否已写入内容：其后要补空格，文字不再按行首转义。
    line_text: bool,
    list: Vec<List>,
    quote: usize,
    /// 上一个有内容的行所在的引用层级，其后的引用闭合会让它跟着变浅。
    /// 两个块之间的空行只带它与当前层级中较浅的那层标记。
    quote_floor: usize,
    /// 刚写入的硬换行符在输出里的位置：其后的内容为空时把它撤掉。
    break_at: Option<usize>,
    /// 当前列表项是否还没写入任何内容：决定项内首个段落是否另起一行。
    item_fresh: bool,
    pre: Option<Pre>,
    /// 行内代码的内容缓冲。
    code: Option<String>,
    link: Option<Link>,
    /// 按打开顺序记录尚未闭合的行内标记，块结束时统一闭合。
    inline: Vec<&'static str>,
    table: Option<Table>,
    /// 正在跳过内容的元素名（script、style 等）。
    skip: Option<String>,
    /// 是否见过可转换的结构；全都没有时整体返回 `None`。
    structured: bool,
}

impl Converter {
    fn fresh() -> Self {
        Self {
            out: String::new(),
            fresh: true,
            after_block: false,
            no_blank: false,
            pending_space: false,
            line_text: false,
            list: Vec::new(),
            quote: 0,
            quote_floor: 0,
            break_at: None,
            item_fresh: false,
            pre: None,
            code: None,
            link: None,
            inline: Vec::new(),
            table: None,
            skip: None,
            structured: false,
        }
    }

    /// 文字与行内标记的写入位置：表格单元格 → 链接文字 → 正文。
    fn sink(&mut self) -> &mut String {
        if let Some(table) = self.table.as_mut() {
            if let Some(cell) = table.row.last_mut() {
                return &mut cell.buf;
            }
            return &mut table.caption;
        }
        match self.link.as_mut() {
            Some(link) => &mut link.buf,
            None => &mut self.out,
        }
    }

    fn in_table_cell(&self) -> bool {
        self.table.as_ref().is_some_and(|t| !t.row.is_empty())
    }

    fn text(&mut self, text: &str) {
        if self.skip.is_some() {
            return;
        }
        if let Some(pre) = self.pre.as_mut() {
            pre.buf.push_str(text);
            return;
        }
        for (is_space, piece) in split_whitespace_runs(text) {
            if let Some(code) = self.code.as_mut() {
                // 行内代码内部的空格原样保留（连续空白折叠为一个）
                code.push_str(if is_space { " " } else { piece });
                continue;
            }
            if is_space {
                self.pending_space = true;
                continue;
            }
            self.ensure_line();
            self.emit_pending_space();
            let escaped = escape_text(piece, !self.line_text, self.in_table_cell());
            self.sink().push_str(&escaped);
            self.wrote_text();
            self.item_fresh = false;
        }
    }

    fn tag(&mut self, tag: &Tag) {
        if let Some(skipping) = &self.skip {
            if tag.closing && tag.name == *skipping {
                self.skip = None;
            }
            return;
        }
        if !tag.closing {
            match tag.name.as_str() {
                "script" | "style" | "head" | "title" | "noscript" | "template" | "svg"
                | "math" => {
                    self.skip = Some(tag.name.clone());
                    return;
                }
                _ => {}
            }
        }
        // 带命名空间前缀的标签（Word 的 `o:p`、`w:sdt`）不表达结构
        if tag.name.contains(':') {
            return;
        }
        match tag.name.as_str() {
            _ if self.pre.is_some() => self.tag_inside_pre(tag),
            "br" => self.line_break(),
            "hr" => {
                self.begin_line(false);
                self.out.push_str("---");
                self.end_block();
                self.structured = true;
            }
            "img" => self.image(tag),
            "input" => self.checkbox(tag),
            "a" if !tag.closing && self.link.is_none() => self.open_link(tag),
            "a" if tag.closing => self.close_link(),
            "strong" | "b" => self.inline_marker(tag.closing, "**"),
            "em" | "i" => self.inline_marker(tag.closing, "*"),
            "del" | "s" | "strike" => self.inline_marker(tag.closing, "~~"),
            "code" if !tag.closing && self.code.is_none() => {
                self.ensure_line();
                self.emit_pending_space();
                self.code = Some(String::new());
            }
            "code" if tag.closing => self.close_code(),
            "pre" if !tag.closing => self.open_pre(tag),
            "div" if !tag.closing && is_preformatted(tag) => self.open_pre(tag),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.begin_line(false);
                if tag.closing {
                    self.end_block();
                } else {
                    let level = tag.name[1..].parse::<usize>().unwrap_or(1);
                    self.out.push_str(&"#".repeat(level.clamp(1, 6)));
                    self.out.push(' ');
                    self.structured = true;
                }
            }
            "p" | "figcaption" | "dd" | "dt" | "summary" if self.table.is_none() => {
                if tag.closing {
                    if tag.name == "dt" {
                        self.inline_marker(true, "**");
                    }
                    self.end_block();
                } else {
                    // 列表项内的首个段落直接接在列表标记后面
                    if self.item_fresh {
                        self.item_fresh = false;
                    } else {
                        self.begin_line(false);
                    }
                    if tag.name == "dt" {
                        self.inline_marker(false, "**");
                    }
                    self.structured = true;
                }
            }
            "ul" | "ol" => {
                if tag.closing {
                    self.list.pop();
                    self.end_block();
                    // 相邻列表项之间不空行的约定到此为止
                    self.no_blank = false;
                } else {
                    let tight = !self.fresh;
                    self.end_block();
                    self.no_blank = tight;
                    let start = tag.attr("start").and_then(|start| start.parse().ok());
                    self.list.push(List {
                        ordered: tag.name == "ol",
                        next: start.unwrap_or(1),
                        quote: self.quote,
                    });
                    self.structured = true;
                }
            }
            "li" => {
                if tag.closing {
                    self.end_block();
                    self.no_blank = true;
                } else {
                    // 上一个列表项没有闭合标签就开了新项：同样按相邻项处理
                    if !self.fresh {
                        self.end_block();
                        self.no_blank = true;
                    }
                    self.begin_line(true);
                    let marker = match self.list.last_mut() {
                        Some(list) if list.ordered => {
                            let number = list.next;
                            list.next += 1;
                            format!("{number}. ")
                        }
                        _ => "- ".to_string(),
                    };
                    self.out.push_str(&marker);
                    self.item_fresh = true;
                    self.structured = true;
                }
            }
            "blockquote" => {
                if tag.closing {
                    self.quote = self.quote.saturating_sub(1);
                } else {
                    self.quote += 1;
                    self.structured = true;
                }
                self.quote_floor = self.quote_floor.min(self.quote);
                self.end_block();
            }
            "table" => {
                self.end_block();
                if tag.closing {
                    if let Some(table) = self.table.take() {
                        self.render_table(table);
                    }
                } else {
                    self.table = Some(Table::default());
                    self.structured = true;
                }
            }
            "tr" if !tag.closing && self.table.is_some() => {
                if let Some(table) = self.table.as_mut() {
                    table.rows.push(std::mem::take(&mut table.row));
                }
            }
            "td" | "th" if !tag.closing && self.table.is_some() => {
                if let Some(table) = self.table.as_mut() {
                    table.row.push(Cell { buf: String::new() });
                }
                self.line_text = false;
            }
            "td" | "th" if tag.closing => self.close_inline_markers(),
            "div" | "section" | "article" | "header" | "footer" | "main" | "nav" | "aside"
            | "figure" | "details" | "body" | "html" | "dl" | "fieldset" | "form" => {
                self.end_block();
            }
            _ => {}
        }
    }

    /// 代码块内部的标签：不改变结构，只识别语言标记与行边界。
    fn tag_inside_pre(&mut self, tag: &Tag) {
        let Some(pre) = self.pre.as_mut() else {
            return;
        };
        if tag.name == pre.opener {
            if tag.closing {
                if pre.nested == 0 {
                    self.close_pre();
                } else {
                    pre.nested -= 1;
                }
            } else {
                pre.nested += 1;
                self.push_pre_line_break();
            }
            return;
        }
        if !tag.closing {
            // 代码块内部的 div / p / li 各占一行（VS Code 复制的代码就是这种写法）
            if matches!(tag.name.as_str(), "div" | "p" | "li") {
                self.push_pre_line_break();
            } else if tag.name == "code" && pre.lang.is_empty() {
                pre.lang = language_class(tag);
            }
        }
    }

    fn push_pre_line_break(&mut self) {
        if let Some(pre) = self.pre.as_mut()
            && !pre.buf.is_empty()
            && !pre.buf.ends_with('\n')
        {
            pre.buf.push('\n');
        }
    }

    // ---- 行内元素 ----

    fn image(&mut self, tag: &Tag) {
        let alt = tag.attr("alt").unwrap_or("").trim();
        self.ensure_line();
        self.emit_pending_space();
        match tag.attr("src").filter(|src| !src.is_empty()) {
            Some(src) => {
                let title = tag.attr("title").map_or(String::new(), format_title);
                let alt = alt.replace('[', "\\[").replace(']', "\\]");
                // 网页里的图片常带 width/height 属性：保留成 `=WxH` 标注，粘贴后尺寸不变
                let size = image_size_annotation(tag);
                let _ = write!(
                    self.sink(),
                    "![{}]({}{}{})",
                    alt,
                    escape_url(src),
                    size,
                    title
                );
                self.wrote_text();
            }
            None if !alt.is_empty() => {
                let text = escape_text(alt, !self.line_text, self.in_table_cell());
                self.sink().push_str(&text);
                self.wrote_text();
            }
            None => {}
        }
        self.structured = true;
        self.item_fresh = false;
    }

    /// 列表项开头的复选框：把 `- ` 换成 `- [ ] ` 或 `- [x] `。
    fn checkbox(&mut self, tag: &Tag) {
        if !self.item_fresh || tag.attr("type") != Some("checkbox") {
            return;
        }
        let checked = tag.attr("checked").is_some();
        if self.out.ends_with("- ") {
            self.out.truncate(self.out.len() - 2);
        }
        let _ = write!(self.out, "- [{}] ", if checked { "x" } else { " " });
        self.wrote_text();
        self.structured = true;
    }

    fn open_link(&mut self, tag: &Tag) {
        self.ensure_line();
        self.emit_pending_space();
        self.link = Some(Link {
            href: tag.attr("href").unwrap_or("").trim().to_string(),
            title: tag.attr("title").map_or(String::new(), format_title),
            buf: String::new(),
        });
    }

    fn close_link(&mut self) {
        let Some(link) = self.link.take() else {
            return;
        };
        let mut text = link.buf.trim().to_string();
        if text.is_empty() {
            text = link.href.clone();
        }
        let scheme = link.href.split([':', '/', '?', '#']).next().unwrap_or("");
        let unsafe_link = link.href.is_empty() || scheme.eq_ignore_ascii_case("javascript");
        if unsafe_link {
            self.sink().push_str(&text);
        } else {
            let _ = write!(
                self.sink(),
                "[{}]({}{})",
                text,
                escape_url(&link.href),
                link.title
            );
            self.structured = true;
        }
        self.wrote_text();
        self.item_fresh = false;
    }

    fn inline_marker(&mut self, closing: bool, marker: &'static str) {
        self.ensure_line();
        self.emit_pending_space();
        if !closing {
            self.inline.push(marker);
            self.sink().push_str(marker);
            self.wrote_text();
            self.structured = true;
            return;
        }
        // 标签交错时只闭合请求的这一对；内层未闭合的标记留到块结束时补上，
        // 避免 `***` 这样含义不明的相邻标记
        if let Some(position) = self.inline.iter().rposition(|open| *open == marker) {
            self.inline.remove(position);
            self.sink().push_str(marker);
            self.wrote_text();
        }
    }

    fn close_code(&mut self) {
        let Some(code) = self.code.take() else {
            return;
        };
        let fence = "`".repeat((longest_run(&code, '`') + 1).max(1));
        // 两端是空格时 Markdown 会各去掉一个，首尾有空格或反引号时用空格垫开
        if code.starts_with(['`', ' ']) || code.ends_with(['`', ' ']) {
            let _ = write!(self.sink(), "{fence} {code} {fence}");
        } else {
            let _ = write!(self.sink(), "{fence}{code}{fence}");
        }
        self.wrote_text();
        self.structured = true;
    }

    // ---- 代码块 ----

    fn open_pre(&mut self, tag: &Tag) {
        self.end_block();
        self.pre = Some(Pre {
            lang: language_class(tag),
            opener: tag.name.clone(),
            nested: 0,
            buf: String::new(),
        });
        self.structured = true;
    }

    fn close_pre(&mut self) {
        let Some(pre) = self.pre.take() else {
            return;
        };
        let body = pre.buf.trim_matches('\n').to_string();
        let fence = "`".repeat((longest_run(&body, '`') + 1).max(3));
        self.begin_line(false);
        let _ = write!(self.out, "{fence}{}", pre.lang);
        for line in body.split('\n') {
            self.continue_line();
            self.out.push_str(line.trim_end());
        }
        self.continue_line();
        self.out.push_str(&fence);
        self.end_block();
    }

    fn line_break(&mut self) {
        if self.pre.is_some() {
            self.push_pre_line_break();
        } else if self.code.is_some() || self.link.is_some() || self.in_table_cell() {
            // 行内代码、链接文字与表格单元格里不能换行，用空格代替
            self.text(" ");
        } else if self.line_text {
            // 硬换行：行尾加反斜杠
            self.break_at = Some(self.out.len());
            self.out.push('\\');
            self.continue_line();
            self.pending_space = false;
        } else if let Some(at) = self.break_at.take() {
            // 空行上的换行：撤掉上一行末尾的硬换行符，改为结束当前块
            self.out.truncate(at);
            self.end_block();
        }
    }

    // ---- 块与行的组织 ----

    /// 当前行内容的前缀：引用外的列表缩进 + 引用标记 + 引用内的列表缩进。
    ///
    /// `skip_item_indent`：这是列表项的标记行，自身所在的那一层列表不缩进。
    fn push_prefix(&mut self, skip_item_indent: bool) {
        let quote = self.quote;
        let mut outer = 0usize;
        let mut inner = 0usize;
        for list in &self.list {
            if list.quote < quote {
                outer += 1;
            } else {
                inner += 1;
            }
        }
        if skip_item_indent {
            inner = inner.saturating_sub(1);
        }
        let prefix = format!(
            "{}{}{}",
            "  ".repeat(outer),
            "> ".repeat(quote),
            "  ".repeat(inner)
        );
        self.out.push_str(&prefix);
    }

    /// 开始新的一行（新块）。`skip_item_indent` 的含义见 [`Self::push_prefix`]。
    fn begin_line(&mut self, skip_item_indent: bool) {
        let no_blank = self.no_blank;
        self.end_block();
        if self.after_block && !self.out.is_empty() && !no_blank {
            // 上一行已以换行结尾，这里补出空行。引用内部的空行也要带引用标记，
            // 否则引用会被空行截断
            let quote = self.quote.min(self.quote_floor);
            if quote > 0 {
                self.out.push_str(&"> ".repeat(quote - 1));
                self.out.push('>');
            }
            self.out.push('\n');
        }
        self.push_prefix(skip_item_indent);
        self.fresh = false;
        self.line_text = false;
        self.after_block = false;
    }

    /// 在当前块内换行并补上前缀，使续行仍属于同一个列表项或引用。
    fn continue_line(&mut self) {
        self.out.push('\n');
        self.push_prefix(false);
        self.line_text = false;
    }

    /// 直接写在引用、列表等容器里的文字没有块元素包裹：先开始一行，补上引用标记。
    fn ensure_line(&mut self) {
        if self.fresh && self.table.is_none() {
            self.begin_line(false);
        }
    }

    /// 当前行有了内容：之后的文字不再按行首处理；后面的空行沿用这一行的引用层级。
    fn wrote_text(&mut self) {
        self.line_text = true;
        self.quote_floor = self.quote;
        self.break_at = None;
    }

    fn end_block(&mut self) {
        self.close_inline_markers();
        self.line_text = false;
        if self.fresh {
            return;
        }
        while self.out.ends_with([' ', '\n']) {
            self.out.pop();
        }
        // 块末尾的硬换行符后面没有下一行，留着会被当成普通字符
        if self.break_at == self.out.len().checked_sub(1) {
            self.out.pop();
        }
        self.break_at = None;
        self.out.push('\n');
        self.fresh = true;
        self.after_block = true;
        self.no_blank = false;
        self.pending_space = false;
        self.item_fresh = false;
    }

    fn close_inline_markers(&mut self) {
        let unclosed: Vec<_> = self.inline.drain(..).rev().collect();
        for marker in unclosed {
            self.sink().push_str(marker);
        }
    }

    fn emit_pending_space(&mut self) {
        if !self.pending_space {
            return;
        }
        self.pending_space = false;
        if self.line_text {
            self.sink().push(' ');
        }
    }

    fn finish(&mut self) -> Option<String> {
        self.close_pre();
        self.link = None;
        self.code = None;
        self.end_block();
        if let Some(table) = self.table.take() {
            self.render_table(table);
        }
        if !self.structured {
            return None;
        }
        let out = self.out.trim().to_string();
        (!out.is_empty()).then(|| format!("{out}\n"))
    }

    /// 渲染表格：首行作为表头，单元格里的换行与竖线做相应处理。
    fn render_table(&mut self, table: Table) {
        let Table {
            mut rows,
            row,
            caption,
        } = table;
        if !row.is_empty() {
            rows.push(row);
        }
        let rows: Vec<Vec<Cell>> = rows.into_iter().filter(|row| !row.is_empty()).collect();
        if rows.is_empty() {
            return;
        }
        let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
        let cell = |cell: Option<&Cell>| {
            cell.map_or(String::new(), |cell| {
                cell.buf.replace('\n', " ").trim().to_string()
            })
        };
        if !caption.trim().is_empty() {
            self.begin_line(false);
            let caption = escape_text(caption.trim(), true, false);
            self.out.push_str(&caption);
            self.end_block();
        }
        for (index, row) in rows.iter().enumerate() {
            if index == 0 {
                self.begin_line(false);
            } else {
                self.continue_line();
            }
            self.out.push_str("| ");
            for column in 0..columns {
                if column > 0 {
                    self.out.push_str(" | ");
                }
                self.out.push_str(&cell(row.get(column)));
            }
            self.out.push_str(" |");
            if index == 0 {
                self.continue_line();
                self.out.push_str("| ");
                for column in 0..columns {
                    if column > 0 {
                        self.out.push_str(" | ");
                    }
                    self.out.push_str("---");
                }
                self.out.push_str(" |");
            }
        }
        self.end_block();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn convert(html: &str) -> String {
        html_to_markdown(html).expect("应识别出可转换的结构")
    }

    #[test]
    fn headings_paragraphs_and_inline_styles() {
        assert_eq!(
            convert(
                "<h2>标题</h2><p>段落 <strong>粗体</strong> 与 <em>斜体</em>、<s>删除</s>。</p>"
            ),
            "## 标题\n\n段落 **粗体** 与 *斜体*、~~删除~~。\n"
        );
        // h7 不是标题：没有结构可转换
        assert_eq!(html_to_markdown("<h7>越界级别</h7>"), None);
    }

    #[test]
    fn links_and_images() {
        assert_eq!(
            convert(r#"<a href="https://example.com/a?b=1&amp;c=2" title='说 "明"'>示例</a>"#),
            "[示例](https://example.com/a?b=1&c=2 \"说 \\\"明\\\"\")\n"
        );
        // 空链接文字回退为地址；javascript: 链接只保留文字
        assert_eq!(
            convert(r#"<a href="https://e.test"></a>"#),
            "[https://e.test](https://e.test)\n"
        );
        // javascript: 链接只保留文字，等于纯文本，因此返回 None
        assert_eq!(
            html_to_markdown(r#"<a href="javascript:alert(1)">点我</a>"#),
            None
        );
        // 地址里的空格与括号
        assert_eq!(
            convert(r#"<a href="https://e.test/a b(1)">x</a>"#),
            "[x](https://e.test/a%20b\\(1\\))\n"
        );
        assert_eq!(
            convert(r#"<img src="a.png" alt="[图] 注">"#),
            "![\\[图\\] 注](a.png)\n"
        );
        // 没有 src 时保留 alt 文字
        assert_eq!(convert(r#"<img alt="说明文字">"#), "说明文字\n");
        // width/height 属性保留成尺寸标注；`600px` 这种带单位的写法不认
        assert_eq!(
            convert(r#"<img src="a.png" width="600" height="300">"#),
            "![](a.png =600x300)\n"
        );
        assert_eq!(
            convert(r#"<img src="a.png" width="600">"#),
            "![](a.png =600x)\n"
        );
        assert_eq!(
            convert(r#"<img src="a.png" width="600px" height="50%">"#),
            "![](a.png)\n"
        );
        // 有标题时尺寸在前、标题在后（解析顺序：先剥标题，再读尺寸）
        assert_eq!(
            convert(r#"<img src="a.png" title="图注" width="200">"#),
            "![](a.png =200x \"图注\")\n"
        );
    }

    #[test]
    fn inline_code_keeps_backticks_inside() {
        assert_eq!(
            convert("<p>用 <code>ls -l</code> 查看</p>"),
            "用 `ls -l` 查看\n"
        );
        assert_eq!(convert("<p><code>a ` b</code></p>"), "``a ` b``\n");
        // 首尾的空格用同样的方式保留下来（Markdown 会去掉紧贴反引号的一对空格）
        assert_eq!(convert("<p>a <code> b </code> c</p>"), "a `  b  ` c\n");
    }

    #[test]
    fn lists_nesting_and_tasks() {
        assert_eq!(
            convert("<ul><li>一</li><li>二<ul><li>二点一</li></ul></li></ul>"),
            "- 一\n- 二\n  - 二点一\n"
        );
        assert_eq!(
            convert("<ol start=\"3\"><li>丙</li><li>丁</li></ol>"),
            "3. 丙\n4. 丁\n"
        );
        assert_eq!(
            convert(
                "<ul><li><input type=\"checkbox\" checked>已完成</li><li><input type=\"checkbox\">未完成</li></ul>"
            ),
            "- [x] 已完成\n- [ ] 未完成\n"
        );
        // 列表项里的多个段落：第二段缩进到列表项内
        assert_eq!(
            convert("<ul><li><p>第一段</p><p>第二段</p></li></ul>"),
            "- 第一段\n\n  第二段\n"
        );
    }

    #[test]
    fn blockquote_and_lists_inside_it() {
        assert_eq!(
            convert("<blockquote><p>引用</p><blockquote><p>嵌套</p></blockquote></blockquote>"),
            "> 引用\n>\n> > 嵌套\n"
        );
        assert_eq!(
            convert("<blockquote><ul><li>项<ul><li>子项</li></ul></li></ul></blockquote>"),
            "> - 项\n>   - 子项\n"
        );
        // 列表项里的引用：先缩进，再写引用标记
        assert_eq!(
            convert("<ul><li>项<blockquote><p>引用</p></blockquote></li></ul>"),
            "- 项\n\n  > 引用\n"
        );
        // 空行只带前后两个块共有的引用层数
        assert_eq!(
            convert("<blockquote><blockquote><p>内</p></blockquote><p>外</p></blockquote>"),
            "> > 内\n>\n> 外\n"
        );
        assert_eq!(
            convert("<blockquote>内<blockquote>更深</blockquote></blockquote>"),
            "> 内\n>\n> > 更深\n"
        );
        // 引用结束后另起一个引用：中间是普通空行
        assert_eq!(
            convert("<blockquote><p>一</p></blockquote><blockquote><p>二</p></blockquote>"),
            "> 一\n\n> 二\n"
        );
        assert_eq!(
            convert("<hr><blockquote><p>引用</p></blockquote>"),
            "---\n\n> 引用\n"
        );
        // 列表之后的其他块之间同样空一行
        assert_eq!(
            convert("<ul><li>项<ol><li>子</li></ol></li></ul><p>段</p>"),
            "- 项\n  1. 子\n\n段\n"
        );
    }

    #[test]
    fn code_blocks() {
        assert_eq!(
            convert(
                "<pre><code class=\"language-rust\">fn main() {\n    let x = 1 &lt; 2;\n}\n</code></pre>"
            ),
            "```rust\nfn main() {\n    let x = 1 < 2;\n}\n```\n"
        );
        // 内容里有反引号时加长围栏
        assert_eq!(
            convert("<pre><code>包含 ``` 反引号</code></pre>"),
            "````\n包含 ``` 反引号\n````\n"
        );
        // VS Code 复制的代码：没有 pre，靠 white-space: pre 保留缩进，每行一个 div
        assert_eq!(
            convert(
                "<div style=\"white-space: pre;\"><div><span>fn main() {</span></div><div>    run();</div></div>"
            ),
            "```\nfn main() {\n    run();\n```\n"
        );
    }

    #[test]
    fn tables() {
        assert_eq!(
            convert(
                "<table><caption>销量</caption><tr><th>名称</th><th>数量</th></tr><tr><td>甲|乙</td><td>3</td></tr></table>"
            ),
            "销量\n\n| 名称 | 数量 |\n| --- | --- |\n| 甲\\|乙 | 3 |\n"
        );
        // 只有一行的表格也能输出合法的表头与分隔行
        assert_eq!(
            convert("<table><tr><td>甲</td><td>乙</td></tr></table>"),
            "| 甲 | 乙 |\n| --- | --- |\n"
        );
    }

    #[test]
    fn whitespace_entities_and_line_breaks() {
        assert_eq!(
            convert("<p>  多个   空白\n与换行  </p>"),
            "多个 空白 与换行\n"
        );
        assert_eq!(convert("<p>甲<br>乙</p>"), "甲\\\n乙\n");
        // 段落末尾的 <br> 与连写的 <br><br> 不留下行尾的反斜杠
        assert_eq!(convert("<p>甲<br></p>"), "甲\n");
        assert_eq!(convert("<p>甲<br><br>乙</p>"), "甲\n\n乙\n");
        assert_eq!(convert("<ul><li>甲<br><br>乙</li></ul>"), "- 甲\n\n  乙\n");
        // 不间断空格保留，实体解码
        assert_eq!(
            convert("<p>a&nbsp;b &copy; 2026 &#20013;&#x6587;</p>"),
            "a\u{a0}b © 2026 中文\n"
        );
        assert_eq!(
            decode_entities("&unknown; &amp; &#xZZ;"),
            "&unknown; & &#xZZ;"
        );
    }

    #[test]
    fn discards_scripts_styles_comments_and_namespaced_tags() {
        assert_eq!(
            convert(
                "<meta charset=\"utf-8\"><style>p{color:red}</style><!-- 注释 --><p class=MsoNormal><span style='font-size:12pt'>Word 段落</span><o:p></o:p></p><script>alert(1)</script>"
            ),
            "Word 段落\n"
        );
        // 未闭合的 script 一直跳到结尾
        assert_eq!(
            convert("<p>前</p><script>var a = '<p>不是段落</p>';"),
            "前\n"
        );
    }

    #[test]
    fn returns_none_without_structure() {
        assert_eq!(html_to_markdown("纯文字"), None);
        assert_eq!(
            html_to_markdown("<meta charset=\"utf-8\"><span>只是样式</span>"),
            None
        );
        assert_eq!(html_to_markdown("<div>单个 div</div>"), None);
        assert_eq!(html_to_markdown(""), None);
    }

    #[test]
    fn escapes_markdown_syntax_in_plain_text() {
        assert_eq!(
            convert("<p>a*b_c [d] `e` &lt;f&gt; \\g</p>"),
            // 行内的 `>` 不会被当成引用，不需要转义
            "a\\*b\\_c \\[d\\] \\`e\\` \\<f> \\\\g\n"
        );
        // 行首会被当成块语法的写法
        assert_eq!(convert("<p># 不是标题</p>"), "\\# 不是标题\n");
        assert_eq!(convert("<p>- 不是列表</p>"), "\\- 不是列表\n");
        assert_eq!(convert("<p>1. 不是列表</p>"), "1\\. 不是列表\n");
        // 行内的不受影响
        assert_eq!(convert("<p>数量 - 3 与 1. 5</p>"), "数量 - 3 与 1. 5\n");
        // 行内代码、链接、粗体之后开头的空格是多余的前导空白
        assert_eq!(
            convert("<p><a href=\"u\"> 链接</a> 文字</p>"),
            "[链接](u) 文字\n"
        );
        assert_eq!(convert("<p><em>斜体</em> 文字</p>"), "*斜体* 文字\n");
        // 行内代码之后的空格照常保留
        assert_eq!(
            convert("<p>文字 <code>代码</code> 后文</p>"),
            "文字 `代码` 后文\n"
        );
        // 列表项、引用前缀之后仍按行首处理
        assert_eq!(
            convert("<ul><li>1. 不是子列表</li></ul>"),
            "- 1\\. 不是子列表\n"
        );
        assert_eq!(
            convert("<blockquote>2) 不是列表</blockquote>"),
            "> 2\\) 不是列表\n"
        );
        // 硬换行之后的新行同样按行首处理
        assert_eq!(convert("<p>甲<br># 不是标题</p>"), "甲\\\n\\# 不是标题\n");
    }

    #[test]
    fn paste_wraps_block_structure_onto_whole_lines() {
        // 行内格式直接插在文字中间
        assert_eq!(
            markdown_for_paste("加 **粗体** 与 `代码`\n", "前文 ", " 后文"),
            "加 **粗体** 与 `代码`"
        );
        // 块级结构前后各空一行；空行上不多补换行
        let blocks = "## 标题\n\n- 一\n- 二\n";
        assert_eq!(markdown_for_paste(blocks, "", ""), "## 标题\n\n- 一\n- 二");
        assert_eq!(
            markdown_for_paste(blocks, "前文", ""),
            "\n\n## 标题\n\n- 一\n- 二"
        );
        assert_eq!(
            markdown_for_paste(blocks, "", "后文"),
            "## 标题\n\n- 一\n- 二\n\n"
        );
        assert_eq!(
            markdown_for_paste(blocks, "前", "后"),
            "\n\n## 标题\n\n- 一\n- 二\n\n"
        );
        // 只有行首空白等同于行首；硬换行的多行段落仍按行内处理
        assert_eq!(
            markdown_for_paste(blocks, "  ", "\t"),
            "## 标题\n\n- 一\n- 二"
        );
        assert!(!is_inline_fragment(blocks));
        assert!(!is_inline_fragment("| a | b |\n| --- | --- |\n"));
        assert!(is_inline_fragment("甲\\\n乙\n"));
    }

    /// 用 Markdown 解析器读回转换结果，按顺序记录元素与文字。
    fn outline(markdown: &str) -> Vec<String> {
        use pulldown_cmark::{Event, Options, Parser, Tag};
        let mut outline = Vec::new();
        // 相邻的文字事件合并成一项
        let mut text = String::new();
        for event in Parser::new_ext(markdown, Options::all()) {
            let item = match event {
                Event::Start(tag) => {
                    let name = match tag {
                        Tag::Heading { .. } => "h",
                        Tag::Paragraph => "p",
                        Tag::BlockQuote(_) => "quote",
                        Tag::CodeBlock(_) => "code",
                        Tag::List(_) => "list",
                        Tag::Item => "item",
                        Tag::Table(_) => "table",
                        Tag::TableHead => "thead",
                        Tag::TableRow => "tr",
                        Tag::TableCell => "td",
                        Tag::Emphasis => "em",
                        Tag::Strong => "strong",
                        Tag::Link { .. } => "a",
                        Tag::Image { .. } => "img",
                        _ => "?",
                    };
                    format!("<{name}>")
                }
                Event::End(_) => "</>".to_string(),
                Event::Text(piece) | Event::Code(piece) => {
                    text.push_str(&piece);
                    continue;
                }
                Event::SoftBreak | Event::HardBreak => "⏎".to_string(),
                _ => continue,
            };
            if !text.is_empty() {
                outline.push(std::mem::take(&mut text));
            }
            outline.push(item);
        }
        if !text.is_empty() {
            outline.push(text);
        }
        outline
    }

    /// 转换结果的最终检验：按 Markdown 解析后得到与原 HTML 相同的结构。
    #[test]
    fn output_parses_back_to_the_same_structure() {
        assert_eq!(
            outline(&convert(
                r##"<meta charset='utf-8'><!--StartFragment--><h2>标题</h2><p>第一段，带<a href="https://e.test/p?a=1&amp;b=2">链接</a>和<strong>粗体</strong>。</p><ul><li>一</li><li>二<ol><li>2.1</li><li>2.2</li></ol></li></ul><blockquote><p>引用文字<br>第二行</p></blockquote><pre><code class="language-rust">fn main() {
    println!("hi");
}</code></pre><table><tr><th>A</th><th>B</th></tr><tr><td>1</td><td>2 * 3</td></tr></table><p>结尾 1. 不是列表</p>"##
            )),
            [
                "<h>",
                "标题",
                "</>",
                "<p>",
                "第一段，带",
                "<a>",
                "链接",
                "</>",
                "和",
                "<strong>",
                "粗体",
                "</>",
                "。",
                "</>",
                "<list>",
                "<item>",
                "一",
                "</>",
                "<item>",
                "二",
                "<list>",
                "<item>",
                "2.1",
                "</>",
                "<item>",
                "2.2",
                "</>",
                "</>",
                "</>",
                "</>",
                "<quote>",
                "<p>",
                "引用文字",
                "⏎",
                "第二行",
                "</>",
                "</>",
                "<code>",
                "fn main() {\n    println!(\"hi\");\n}\n",
                "</>",
                "<table>",
                "<thead>",
                "<td>",
                "A",
                "</>",
                "<td>",
                "B",
                "</>",
                "</>",
                "<tr>",
                "<td>",
                "1",
                "</>",
                "<td>",
                "2 * 3",
                "</>",
                "</>",
                "</>",
                "<p>",
                "结尾 1. 不是列表",
                "</>",
            ]
        );
        // 嵌套引用之间的空行留在引用内层
        assert_eq!(
            outline(&convert(
                "<blockquote><p>引用</p><blockquote><p>嵌套</p></blockquote></blockquote>"
            )),
            [
                "<quote>", "<p>", "引用", "</>", "<quote>", "<p>", "嵌套", "</>", "</>", "</>",
            ]
        );
        // 先后两个引用之间是普通空行
        assert_eq!(
            outline(&convert(
                "<blockquote><p>一</p></blockquote><blockquote><p>二</p></blockquote>"
            )),
            [
                "<quote>", "<p>", "一", "</>", "</>", "<quote>", "<p>", "二", "</>", "</>",
            ]
        );
        // 会被当成 Markdown 语法的文字保持为普通文字
        assert_eq!(
            outline(&convert("<p># 不是标题</p>")),
            ["<p>", "# 不是标题", "</>"]
        );
        assert_eq!(
            outline(&convert("<p>1. 不是列表</p>")),
            ["<p>", "1. 不是列表", "</>"]
        );
        assert_eq!(
            outline(&convert("<blockquote>2) 不是列表</blockquote>")),
            ["<quote>", "<p>", "2) 不是列表", "</>", "</>"]
        );
        assert_eq!(
            outline(&convert("<p>a*b_c [d] `e` &lt;f&gt; \\g</p>")),
            ["<p>", "a*b_c [d] `e` <f> \\g", "</>"]
        );
        // 段落末尾与连写的换行不留下反斜杠
        assert_eq!(outline(&convert("<p>甲<br></p>")), ["<p>", "甲", "</>"]);
        assert_eq!(
            outline(&convert("<p>甲<br><br>乙</p>")),
            ["<p>", "甲", "</>", "<p>", "乙", "</>"]
        );
        assert_eq!(
            outline(&convert("<ul><li>甲<br><br>乙</li></ul>")),
            [
                "<list>", "<item>", "<p>", "甲", "</>", "<p>", "乙", "</>", "</>", "</>",
            ]
        );
    }

    #[test]
    fn tolerates_broken_markup() {
        // 未闭合的标签、孤立的小于号、交错的行内标记
        // 交错时只闭合请求的标记：`</b>` 闭合粗体，未闭合的斜体在块尾补上
        assert_eq!(convert("<p><b>粗体<i>又斜</b>斜</i>"), "**粗体*又斜**斜*\n");
        assert_eq!(convert("<p>a < b</p>"), "a \\< b\n");
        assert_eq!(
            convert("<ul><li>没有闭合<li>第二项"),
            "- 没有闭合\n- 第二项\n"
        );
    }
}

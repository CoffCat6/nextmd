//! PDF 导出与公式排版渲染（typst 0.15 + typst-svg + resvg）。
//!
//! 管线：
//! - Markdown → typst 源（pulldown-cmark 事件映射，支持有序/无序/任务列表、数学公式、表格、图片占位）
//! - 系统字体全局缓存（`OnceLock` 只扫描一次字体目录，提速 20×）
//! - 块级公式 → `typst::compile` → `typst_svg::svg` → `resvg` 光栅化为 BGRA 像素供编辑器预览

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use pulldown_cmark::{CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use typst::Library;
use typst::LibraryExt;
use typst::diag::{FileError, FileResult};
use typst::ecow::eco_format;
use typst::foundations::{Bytes, Datetime};
use typst::syntax::{FileId, Source};
use typst::text::{Font, FontBook, FontInfo};
use typst::utils::LazyHash;
use typst_pdf::PdfOptions;

/// 系统字体索引：元数据全量、字形数据按需。
///
/// 为什么不全量读入字形数据：本机 600 个字体文件共 **1.5 GB**，而 Typst 的
/// `Font` 会把原始字节常驻在 `Arc` 里（`FontInner.data`）。旧实现每渲染一个
/// 公式就把这 1.5 GB 读进进程，实测空窗口 160 MB → 出现公式后 1 GB 且永不释放。
///
/// 折中方案：`FontBook`（回退匹配所需的家族/样式/coverage 元数据）仍全量建立，
/// 但每个字体只记来源路径，真正 `fs::read` 推迟到 Typst 请求某个字体时。
/// 元数据扫描本身不保留文件内容，实测 200 ms / 0 常驻增量。
struct FontIndex {
    book: FontBook,
    /// 与 `book` 索引一一对应的字体来源（加载时读取）。
    sources: Vec<FontSource>,
    /// 已实际加载的字体，按 book 索引缓存（避免同一字体重复读盘）。
    loaded: Mutex<HashMap<usize, Font>>,
    /// 每个索引的读盘次数（仅测试用，用来证明「重复加载命中缓存」）。
    #[cfg(test)]
    reads: Mutex<HashMap<usize, usize>>,
}

/// 一个字体面的来源：文件路径 + 集合内索引。
#[derive(Clone, Debug)]
struct FontSource {
    path: PathBuf,
    index: u32,
}

impl FontIndex {
    /// 取锁并**恢复中毒**状态。
    ///
    /// 字体缓存是进程级 `OnceLock`：任何在持锁时发生的 panic（包括测试断言、
    /// 渲染线程里的意外 panic）都会把锁标记为 poisoned。若像以前那样用
    /// `.ok()?` 静默返回 None，整个进程后续的公式/PDF 渲染都会永久失效——
    /// 一次局部故障升级成全局永久故障。这里取回内部数据继续工作。
    fn locked(&self) -> std::sync::MutexGuard<'_, HashMap<usize, Font>> {
        self.loaded.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// 按需加载第 `index` 个字体；读取失败返回 None（Typst 会继续回退）。
    fn font(&self, index: usize) -> Option<Font> {
        if let Some(font) = self.locked().get(&index) {
            return Some(font.clone());
        }
        let source = self.sources.get(index)?;
        let bytes = fs::read(&source.path).ok()?;
        let font = Font::new(Bytes::new(bytes), source.index)?;
        self.locked().insert(index, font.clone());
        #[cfg(test)]
        {
            let mut reads = self.reads.lock().unwrap_or_else(|e| e.into_inner());
            *reads.entry(index).or_default() += 1;
        }
        Some(font)
    }

    /// 某个索引的读盘次数（仅测试用）。
    #[cfg(test)]
    fn test_reads(&self, index: usize) -> usize {
        self.reads
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&index)
            .copied()
            .unwrap_or(0)
    }
}

static SYSTEM_FONTS: OnceLock<FontIndex> = OnceLock::new();

fn cached_system_fonts() -> &'static FontIndex {
    SYSTEM_FONTS.get_or_init(collect_system_fonts)
}

/// 将常见 LaTeX 数学表达式转为等价的 Typst 数学语法，便于内置 Typst 引擎排版。
pub fn latex_to_typst_math(latex: &str) -> String {
    let mut parser = LatexToTypst::new(latex.trim());
    parser.parse_until(StopCondition::Eof).trim().to_string()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StopCondition {
    Eof,
    Brace,
    Bracket,
    EnvEnd,
}

struct LatexToTypst<'a> {
    src: &'a str,
    pos: usize,
}

impl<'a> LatexToTypst<'a> {
    fn new(src: &'a str) -> Self {
        Self { src, pos: 0 }
    }

    fn rest(&self) -> &'a str {
        &self.src[self.pos..]
    }

    fn peek_char(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn next_char(&mut self) -> Option<char> {
        let ch = self.peek_char()?;
        self.pos += ch.len_utf8();
        Some(ch)
    }

    fn skip_ws(&mut self) {
        while let Some(c) = self.peek_char() {
            if c.is_ascii_whitespace() {
                self.pos += c.len_utf8();
            } else {
                break;
            }
        }
    }

    fn parse_until(&mut self, stop: StopCondition) -> String {
        let mut out = String::new();
        while !self.rest().is_empty() {
            if stop == StopCondition::Brace && self.peek_char() == Some('}') {
                self.pos += 1;
                break;
            }
            if stop == StopCondition::Bracket && self.peek_char() == Some(']') {
                self.pos += 1;
                break;
            }
            if stop == StopCondition::EnvEnd && self.rest().starts_with("\\end") {
                break;
            }
            self.parse_next_token(&mut out, stop);
        }
        out
    }

    fn parse_next_token(&mut self, out: &mut String, stop: StopCondition) {
        let Some(ch) = self.peek_char() else {
            return;
        };
        match ch {
            '\\' => {
                self.pos += 1;
                self.parse_command(out);
            }
            '^' | '_' => {
                self.pos += 1;
                out.push(ch);
                self.skip_ws();
                let arg = self.parse_atom();
                if arg.len() > 1 && !(arg.starts_with('(') && arg.ends_with(')')) {
                    out.push('(');
                    out.push_str(&arg);
                    out.push(')');
                } else {
                    out.push_str(&arg);
                }
            }
            '{' => {
                self.pos += 1;
                let inner = self.parse_until(StopCondition::Brace);
                out.push('(');
                out.push_str(&inner);
                out.push(')');
            }
            '}' => {
                // 未匹配的 `}` 忽略，避免 Typst 语法报错
                self.pos += 1;
            }
            'a'..='z' | 'A'..='Z' => {
                // Typst 数学模式会把连续字母如 `dx`、`mc`、`ac` 识别为未知变量；
                // 对裸英文串（非命令）按单字母拆分，同时保留常用标准函数名。
                let start = self.pos;
                while let Some(c) = self.peek_char() {
                    if c.is_ascii_alphabetic() {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                let ident = &self.src[start..self.pos];
                if is_typst_builtin_ident(ident) {
                    push_spaced_token(out, ident);
                } else {
                    for letter in ident.chars() {
                        push_spaced_token(out, &letter.to_string());
                    }
                }
            }
            '0'..='9' => {
                let start = self.pos;
                while let Some(c) = self.peek_char() {
                    if c.is_ascii_digit() || c == '.' {
                        self.pos += 1;
                    } else {
                        break;
                    }
                }
                out.push_str(&self.src[start..self.pos]);
                if matches!(self.peek_char(), Some('a'..='z' | 'A'..='Z')) {
                    out.push(' ');
                }
            }
            ',' if stop == StopCondition::EnvEnd => {
                self.pos += 1;
                out.push_str("\",\"");
            }
            _ => {
                self.pos += ch.len_utf8();
                out.push(ch);
            }
        }
    }

    /// 解析单个原子参数（用于 `^`/`_` 或单参数宏），自动处理 `{...}` 与 `\cmd`。
    fn parse_atom(&mut self) -> String {
        self.skip_ws();
        match self.peek_char() {
            Some('{') => {
                self.pos += 1;
                self.parse_until(StopCondition::Brace).trim().to_string()
            }
            Some('\\') => {
                let mut buf = String::new();
                self.pos += 1;
                self.parse_command(&mut buf);
                buf.trim().to_string()
            }
            Some(c) => {
                self.pos += c.len_utf8();
                c.to_string()
            }
            None => String::new(),
        }
    }

    /// 解析 `{...}` 分组（若无花括号则回退解析单原子）。
    fn parse_brace_or_atom(&mut self) -> String {
        self.skip_ws();
        if self.peek_char() == Some('{') {
            self.pos += 1;
            self.parse_until(StopCondition::Brace).trim().to_string()
        } else {
            self.parse_atom()
        }
    }

    /// 读取 `{...}` 内的原始文本（不做数学拆字，供 `\text` / `\begin{env}` 等使用）。
    fn read_raw_braced(&mut self) -> Option<String> {
        self.skip_ws();
        if self.peek_char() != Some('{') {
            return None;
        }
        self.pos += 1;
        let start = self.pos;
        let mut depth = 1usize;
        while let Some(c) = self.next_char() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(self.src[start..self.pos - 1].to_string());
                    }
                }
                _ => {}
            }
        }
        Some(self.src[start..].to_string())
    }

    fn parse_command(&mut self, out: &mut String) {
        let Some(first) = self.peek_char() else {
            return;
        };
        // 单字符转义符号：\\, \{, \}, \|, \,, \;, \:, \!, \ , \%
        if !first.is_ascii_alphabetic() {
            self.pos += first.len_utf8();
            match first {
                '\\' => out.push_str(" \\ "),
                '{' => out.push_str("brace.l "),
                '}' => out.push_str("brace.r "),
                '|' => out.push_str("||"),
                ',' => out.push_str(" thin "),
                ';' | ':' => out.push_str(" med "),
                '!' => {}
                ' ' => out.push_str(" space "),
                '%' => out.push_str("\\%"),
                '&' => out.push_str("\\&"),
                '#' => out.push_str("\\#"),
                '$' => out.push_str("\\$"),
                '_' => out.push_str("\\_"),
                _ => out.push(first),
            }
            return;
        }

        let cmd_start = self.pos;
        while let Some(c) = self.peek_char() {
            if c.is_ascii_alphabetic() {
                self.pos += 1;
            } else {
                break;
            }
        }
        let cmd = &self.src[cmd_start..self.pos];

        match cmd {
            "frac" | "dfrac" | "tfrac" => {
                let a = self.parse_brace_or_atom();
                let b = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("frac({a}, {b})"));
            }
            "binom" | "dbinom" | "tbinom" => {
                let n = self.parse_brace_or_atom();
                let k = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("binom({n}, {k})"));
            }
            "sqrt" => {
                self.skip_ws();
                if self.peek_char() == Some('[') {
                    self.pos += 1;
                    let deg = self.parse_until(StopCondition::Bracket);
                    let body = self.parse_brace_or_atom();
                    push_spaced_token(out, &format!("root({}, {body})", deg.trim()));
                } else {
                    let body = self.parse_brace_or_atom();
                    push_spaced_token(out, &format!("sqrt({body})"));
                }
            }
            "text" | "textrm" | "mathrm" | "mbox" => {
                if let Some(txt) = self.read_raw_braced() {
                    let escaped = txt.replace('"', "\\\"");
                    push_spaced_token(out, &format!("\"{escaped}\""));
                }
            }
            "operatorname" => {
                if let Some(txt) = self.read_raw_braced() {
                    let escaped = txt.replace('"', "\\\"");
                    push_spaced_token(out, &format!("op(\"{escaped}\")"));
                }
            }
            "mathbf" | "boldsymbol" | "bm" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("bold({arg})"));
            }
            "mathbb" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("bb({arg})"));
            }
            "mathcal" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("cal({arg})"));
            }
            "mathfrak" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("frak({arg})"));
            }
            "mathsf" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("sans({arg})"));
            }
            "mathtt" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("mono({arg})"));
            }
            "hat" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("hat({arg})"));
            }
            "bar" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("macron({arg})"));
            }
            "overline" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("overline({arg})"));
            }
            "underline" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("underline({arg})"));
            }
            "vec" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("arrow({arg})"));
            }
            "tilde" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("tilde({arg})"));
            }
            "dot" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("dot({arg})"));
            }
            "ddot" => {
                let arg = self.parse_brace_or_atom();
                push_spaced_token(out, &format!("dot.double({arg})"));
            }
            "left" | "right" => {
                self.skip_ws();
                match self.peek_char() {
                    Some('.') => {
                        self.pos += 1;
                    }
                    Some('\\') => {
                        self.pos += 1;
                        if self.peek_char() == Some('{') {
                            self.pos += 1;
                            out.push_str("brace.l ");
                        } else if self.peek_char() == Some('}') {
                            self.pos += 1;
                            out.push_str("brace.r ");
                        } else {
                            self.parse_command(out);
                        }
                    }
                    Some(c) => {
                        self.pos += c.len_utf8();
                        out.push(c);
                    }
                    None => {}
                }
            }
            "begin" => {
                let env = self.read_raw_braced().unwrap_or_default();
                let body = self.parse_until(StopCondition::EnvEnd);
                if self.rest().starts_with("\\end") {
                    self.pos += 4;
                    let _ = self.read_raw_braced();
                }
                let formatted = format_latex_env(env.trim(), &body);
                push_spaced_token(out, &formatted);
            }
            _ => {
                if let Some(mapped) = map_latex_symbol(cmd) {
                    push_spaced_token(out, mapped);
                } else {
                    push_spaced_token(out, &format!("op(\"{cmd}\")"));
                }
            }
        }
    }
}

fn push_spaced_token(out: &mut String, token: &str) {
    if !out.is_empty()
        && !out.ends_with([
            ' ', '(', '\n', '^', '_', '+', '-', '=', '<', '>', ',', ';', '&',
        ])
    {
        out.push(' ');
    }
    out.push_str(token);
}

fn is_typst_builtin_ident(ident: &str) -> bool {
    matches!(
        ident,
        "sin"
            | "cos"
            | "tan"
            | "cot"
            | "sec"
            | "csc"
            | "arcsin"
            | "arccos"
            | "arctan"
            | "sinh"
            | "cosh"
            | "tanh"
            | "log"
            | "ln"
            | "exp"
            | "lim"
            | "max"
            | "min"
            | "sup"
            | "inf"
            | "det"
            | "dim"
            | "gcd"
            | "arg"
            | "deg"
            | "Pr"
            | "mod"
    )
}

fn format_latex_env(env: &str, body: &str) -> String {
    let rows: Vec<&str> = body
        .split(" \\ ")
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .collect();
    match env {
        "pmatrix" | "bmatrix" | "Bmatrix" | "vmatrix" | "Vmatrix" | "matrix" => {
            let delim = match env {
                "pmatrix" => "\"(\"",
                "bmatrix" => "\"[\"",
                "Bmatrix" => "\"{\"",
                "vmatrix" => "\"|\"",
                "Vmatrix" => "\"||\"",
                _ => "#none",
            };
            let formatted_rows: Vec<String> = rows
                .iter()
                .map(|r| r.split('&').map(str::trim).collect::<Vec<_>>().join(", "))
                .collect();
            format!("mat(delim: {delim}, {})", formatted_rows.join("; "))
        }
        "cases" => {
            let formatted_rows: Vec<String> = rows.iter().map(|r| (*r).to_string()).collect();
            format!("cases({})", formatted_rows.join(", "))
        }
        "aligned" | "align" | "align*" | "gather" | "gather*" | "split" => rows.join(" \\ "),
        _ => body.trim().to_string(),
    }
}

fn map_latex_symbol(cmd: &str) -> Option<&'static str> {
    Some(match cmd {
        "cdot" => "dot",
        "times" => "times",
        "div" => "div",
        "pm" => "plus.minus",
        "mp" => "minus.plus",
        "leq" | "le" => "<=",
        "geq" | "ge" => ">=",
        "neq" | "ne" => "!=",
        "approx" => "approx",
        "equiv" => "equiv",
        "sim" => "tilde.op",
        "simeq" => "tilde.eq",
        "cong" => "tilde.equiv",
        "propto" => "prop",
        "ll" => "<<",
        "gg" => ">>",
        "infty" => "infinity",
        "to" | "rightarrow" => "->",
        "leftarrow" => "<-",
        "leftrightarrow" => "<->",
        "Rightarrow" => "=>",
        "Leftarrow" => "arrow.l.double",
        "Leftrightarrow" => "<=>",
        "mapsto" => "|->",
        "sum" => "sum",
        "prod" => "product",
        "coprod" => "product.co",
        "int" => "integral",
        "iint" => "integral.double",
        "iiint" => "integral.triple",
        "oint" => "integral.cont",
        "partial" => "partial",
        "nabla" => "nabla",
        "forall" => "forall",
        "exists" => "exists",
        "in" => "in",
        "notin" => "in.not",
        "subset" => "subset",
        "subseteq" => "subset.eq",
        "supset" => "supset",
        "supseteq" => "supset.eq",
        "cup" => "union",
        "cap" => "sect",
        "bigcup" => "union.big",
        "bigcap" => "sect.big",
        "emptyset" | "varnothing" => "emptyset",
        "mid" => "|",
        "perp" => "perp",
        "parallel" => "parallel",
        "angle" => "angle",
        "dots" | "ldots" => "dots.h",
        "cdots" => "dots.c",
        "vdots" => "dots.v",
        "ddots" => "dots.down",
        "sin" => "sin",
        "cos" => "cos",
        "tan" => "tan",
        "cot" => "cot",
        "sec" => "sec",
        "csc" => "csc",
        "arcsin" => "arcsin",
        "arccos" => "arccos",
        "arctan" => "arctan",
        "sinh" => "sinh",
        "cosh" => "cosh",
        "tanh" => "tanh",
        "log" => "log",
        "ln" => "ln",
        "exp" => "exp",
        "lim" => "lim",
        "limsup" => "limsup",
        "liminf" => "liminf",
        "max" => "max",
        "min" => "min",
        "sup" => "sup",
        "inf" => "inf",
        "det" => "det",
        "dim" => "dim",
        "gcd" => "gcd",
        "arg" => "arg",
        "deg" => "deg",
        "Pr" => "Pr",
        "bmod" | "pmod" => "mod",
        "alpha" => "alpha",
        "beta" => "beta",
        "gamma" => "gamma",
        "delta" => "delta",
        "epsilon" => "epsilon",
        "varepsilon" => "epsilon.alt",
        "zeta" => "zeta",
        "eta" => "eta",
        "theta" => "theta",
        "vartheta" => "theta.alt",
        "iota" => "iota",
        "kappa" => "kappa",
        "lambda" => "lambda",
        "mu" => "mu",
        "nu" => "nu",
        "xi" => "xi",
        "pi" => "pi",
        "rho" => "rho",
        "sigma" => "sigma",
        "tau" => "tau",
        "upsilon" => "upsilon",
        "phi" => "phi",
        "varphi" => "phi.alt",
        "chi" => "chi",
        "psi" => "psi",
        "omega" => "omega",
        "Gamma" => "Gamma",
        "Delta" => "Delta",
        "Theta" => "Theta",
        "Lambda" => "Lambda",
        "Xi" => "Xi",
        "Pi" => "Pi",
        "Sigma" => "Sigma",
        "Phi" => "Phi",
        "Psi" => "Psi",
        "Omega" => "Omega",
        "quad" => "quad",
        "qquad" => "wide",
        _ => return None,
    })
}

/// PDF 导出页面与排版选项。
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfExportOptions {
    pub paper: &'static str,
    pub margin_cm: f32,
    pub font_pt: f32,
    pub page_numbers: bool,
}

impl Default for PdfExportOptions {
    fn default() -> Self {
        Self {
            paper: "a4",
            margin_cm: 2.0,
            font_pt: 11.0,
            page_numbers: true,
        }
    }
}

/// Markdown → typst 源码。
pub fn markdown_to_typst(markdown: &str, image_base: Option<&Path>) -> String {
    markdown_to_typst_with_options(markdown, image_base, PdfExportOptions::default())
}

/// Markdown → typst 源码（带纸张、页边距、字号与页码选项）。
pub fn markdown_to_typst_with_options(
    markdown: &str,
    image_base: Option<&Path>,
    pdf_opts: PdfExportOptions,
) -> String {
    render_typst(markdown, image_base, pdf_opts).0
}

/// Markdown → typst 源码，同时返回**磁盘上缺失的图片**原始 URL 列表。
///
/// 找不到的图片仍会渲染成灰色占位框（保证排版不断裂），但调用方（导出 UI）
/// 应据此提醒用户「少了哪几张图」，否则只看到灰框却无从排查。
pub(crate) fn render_typst(
    markdown: &str,
    image_base: Option<&Path>,
    pdf_opts: PdfExportOptions,
) -> (String, Vec<String>) {
    let numbering = if pdf_opts.page_numbers {
        ", numbering: \"1 / 1\""
    } else {
        ""
    };
    let mut out = format!(
        "#set page(paper: \"{}\", margin: {:.1}cm{numbering})\n\
         #set text(font: (\"Noto Sans CJK SC\", \"DejaVu Sans\"), size: {:.1}pt, lang: \"zh\")\n\
         #show math.equation: set text(font: (\"STIX Two Math\", \"New Computer Modern Math\", \"Latin Modern Math\", \"DejaVu Math TeX Gyre\", \"Noto Sans Math\", \"Noto Sans CJK SC\"))\n\
         #set par(justify: true)\n\n",
        pdf_opts.paper,
        pdf_opts.margin_cm.clamp(0.8, 4.0),
        pdf_opts.font_pt.clamp(8.5, 16.0),
    );

    let options = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_DEFINITION_LIST
        | Options::ENABLE_FOOTNOTES;
    // frontmatter 是元信息，不进 PDF 正文（与 HTML/DOCX 一致）
    let (markdown, _frontmatter) = nmd_core::parser::strip_frontmatter(markdown);
    // 预扫：标题文本 → typst label（页内锚点跳转目标）与脚注定义文本
    let heading_labels = collect_heading_slugs(markdown, options);
    let footnote_defs = collect_footnote_defs(markdown);
    // 单独一行的 `[TOC]` / `[目录]` 换成 sentinel，解析到它时插入 typst 原生目录
    let markdown = crate::replace_toc_markers(markdown);
    let mut heading_index = 0usize;
    let mut list_stack: Vec<Option<u64>> = Vec::new();
    let mut pending_item = false;
    let mut in_image = false;
    // 当前标题原文缓冲（End 时追加 typst label）
    let mut in_heading_raw: Option<String> = None;
    // 磁盘上缺失的图片原始 URL（渲染为占位框，导出完成后提示用户）
    let mut missing_images: Vec<String> = Vec::new();
    // 脚注定义块深度（正文跳过，内容由 #footnote 承载）
    let mut footnote_def_depth = 0usize;
    // 正在收集的 Mermaid 源码（围着代码块的 Text 事件累积）
    let mut in_mermaid: Option<String> = None;

    for event in Parser::new_ext(&markdown, options) {
        // 脚注定义块整体跳过 + 脚注引用 → typst 原生脚注
        match event {
            Event::Start(Tag::FootnoteDefinition(_)) => {
                footnote_def_depth += 1;
                continue;
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                footnote_def_depth = footnote_def_depth.saturating_sub(1);
                continue;
            }
            _ if footnote_def_depth > 0 => continue,
            Event::FootnoteReference(label) => {
                let content = footnote_defs
                    .iter()
                    .find(|(l, _)| l == label.as_ref())
                    .map(|(_, t)| t.as_str())
                    .unwrap_or(label.as_ref());
                out.push_str(&format!("#footnote[{}]", escape_typst(content)));
                continue;
            }
            _ => {}
        }
        if pending_item && !matches!(event, Event::TaskListMarker(_)) {
            pending_item = false;
            let ordered = list_stack.last().copied().flatten().is_some();
            if matches!(event, Event::Start(Tag::Item)) {
                out.push_str(&format!("{}\n", list_marker(list_stack.len(), ordered)));
            } else {
                out.push_str(&list_marker(list_stack.len(), ordered));
            }
        }
        match event {
            Event::Start(Tag::Heading { level, .. }) => {
                in_heading_raw = Some(String::new());
                let hashes = "=".repeat(level as usize);
                out.push_str(&hashes);
                out.push(' ');
            }
            Event::End(TagEnd::Heading(_)) => {
                // 追加 typst label（页内锚点目标）：`= 标题 <slug>`。
                // 与预扫同一顺序：第 n 个标题对应第 n 个 label（重复标题已区分开）
                if in_heading_raw.take().is_some() {
                    match heading_labels.get(heading_index) {
                        Some(slug) if !slug.is_empty() => out.push_str(&format!(" <{slug}>\n")),
                        // 防御：空 label 在 typst 里不合法
                        _ => out.push('\n'),
                    }
                    heading_index += 1;
                } else {
                    out.push('\n');
                }
            }
            Event::Start(Tag::Paragraph) => {}
            Event::End(TagEnd::Paragraph) => out.push('\n'),
            Event::Start(Tag::Strong) => out.push('*'),
            Event::End(TagEnd::Strong) => out.push('*'),
            Event::Start(Tag::Emphasis) => out.push('_'),
            Event::End(TagEnd::Emphasis) => out.push('_'),
            Event::Start(Tag::Strikethrough) => out.push_str("#strike["),
            Event::End(TagEnd::Strikethrough) => out.push(']'),
            Event::Start(Tag::Link { dest_url, .. }) => {
                if let Some(target) = dest_url.strip_prefix('#') {
                    let slug = crate::export::slugify_heading(target);
                    if heading_labels.contains(&slug) {
                        // 页内锚点：typst label 引用（点击跳转到对应标题）
                        out.push_str(&format!("#link(<{slug}>)["));
                    } else {
                        // 未命中的锚点退化为强调文本（typst 对不存在的 label 编译报错）
                        out.push_str("#emph[");
                    }
                } else {
                    out.push_str(&format!("#link(\"{}\")[", escape_typst(&dest_url)));
                }
            }
            Event::End(TagEnd::Link) => out.push(']'),
            Event::Start(Tag::List(start)) => list_stack.push(start),
            Event::End(TagEnd::List(_)) => {
                list_stack.pop();
                out.push('\n');
            }
            Event::Start(Tag::Item) => {
                pending_item = true;
            }
            Event::End(TagEnd::Item) => {}
            Event::TaskListMarker(checked) => {
                pending_item = false;
                let mark = if checked { "#sym.check" } else { " " };
                out.push_str(&format!(
                    "{}#box(stroke: 1pt + black, inset: 3pt)[{mark}] ",
                    list_indent(list_stack.len())
                ));
            }
            Event::Start(Tag::BlockQuote(_)) => out.push_str("#quote["),
            Event::End(TagEnd::BlockQuote(_)) => out.push_str("]\n"),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(info))) => {
                // Mermaid 代码块：等 End 时换成图片，先只记下语言
                if nmd_diagram::is_mermaid(&info) {
                    in_mermaid = Some(String::new());
                } else {
                    out.push_str(&format!("```{}\n", escape_typst(&info)));
                }
            }
            Event::Start(Tag::CodeBlock(_)) => out.push_str("```\n"),
            Event::End(TagEnd::CodeBlock) => {
                if let Some(source) = in_mermaid.take() {
                    // typst 直接嵌 SVG（矢量，缩放不糊）；typst 只能读文件，
                    // 所以先写到临时目录
                    match nmd_diagram::render_svg(&source, false).and_then(|svg| {
                        write_temp_asset("svg", svg.as_bytes())
                            .ok_or_else(|| "临时文件写入失败".to_string())
                    }) {
                        Ok(path) => {
                            let literal = path
                                .to_string_lossy()
                                .replace('\\', "/")
                                .replace('"', "\\\"");
                            out.push_str(&format!(
                                "#figure(image(\"{literal}\", width: 100%))\n\n"
                            ));
                        }
                        Err(err) => {
                            // 渲染失败：退回代码块，源码不丢
                            out.push_str(&format!(
                                "```mermaid\n{}\n```\n\n",
                                escape_typst(&source)
                            ));
                            out.push_str(&format!("#text(fill: red)[{}]\n\n", escape_typst(&err)));
                        }
                    }
                } else {
                    out.push_str("```\n\n");
                }
            }
            Event::Start(Tag::DefinitionList) => out.push_str("#par(leading: 0.4em)[\n"),
            Event::End(TagEnd::DefinitionList) => out.push_str("]\n\n"),
            Event::Start(Tag::DefinitionListTitle) => out.push_str("#strong["),
            Event::End(TagEnd::DefinitionListTitle) => out.push_str("]\n"),
            Event::Start(Tag::DefinitionListDefinition) => {
                out.push_str("#block[#pad(left: 1.2em)[")
            }
            Event::End(TagEnd::DefinitionListDefinition) => out.push_str("]\n\n"),
            Event::Start(Tag::Table { .. }) => {
                out.push_str("#table(\n  columns: auto,\n");
            }
            Event::End(TagEnd::Table) => out.push_str(")\n\n"),
            Event::Start(Tag::TableHead) => {}
            Event::End(TagEnd::TableHead) => {}
            Event::Start(Tag::TableRow) => {}
            Event::End(TagEnd::TableRow) => {}
            Event::Start(Tag::TableCell) => out.push('['),
            Event::End(TagEnd::TableCell) => out.push_str("],"),
            Event::Rule => out.push_str("#line(length: 100%)\n\n"),
            Event::Start(Tag::Image { dest_url, .. }) => {
                in_image = true;
                let resolved = resolve_image(&dest_url, image_base);
                let resolved_path = Path::new(&resolved);
                let missing_on_disk =
                    image_base.is_some_and(|b| b.exists()) && !resolved_path.exists();
                if missing_on_disk {
                    missing_images.push(dest_url.to_string());
                    out.push_str(&format!(
                        "#rect(stroke: 0.6pt + gray, inset: 6pt)[[图片缺失: {}]]\n\n",
                        escape_typst(&dest_url)
                    ));
                } else {
                    // typst 字符串字面量只须转义 " 与 \；不能套用 markup 级
                    // 转义（# ~ % 等），否则含特殊字符的合法路径被破坏——
                    // 如 Windows 短路径 RUNNER~1 会变成 RUNNER\~1
                    let literal = resolved.replace('\\', "/").replace('"', "\\\"");
                    out.push_str(&format!("#image(\"{literal}\", width: 80%)\n\n"));
                }
            }
            Event::End(TagEnd::Image) => {
                in_image = false;
            }
            Event::Text(_) if in_image => {}
            Event::Text(t) => {
                if let Some(buf) = in_mermaid.as_mut() {
                    // 图里的文字只是 Mermaid 源码，不进正文
                    buf.push_str(&t);
                } else {
                    if let Some(buf) = in_heading_raw.as_mut() {
                        buf.push_str(&t);
                    }
                    out.push_str(&escape_typst(&t));
                }
            }
            Event::Code(t) => {
                if let Some(buf) = in_heading_raw.as_mut() {
                    buf.push_str(&t);
                }
                out.push_str(&format!("`{}`", escape_typst(&t)));
            }
            Event::InlineMath(latex) => {
                out.push('$');
                out.push_str(&latex_to_typst_math(&latex));
                out.push('$');
            }
            Event::DisplayMath(latex) => {
                out.push_str("$ ");
                out.push_str(&latex_to_typst_math(&latex));
                out.push_str(" $\n\n");
            }
            Event::SoftBreak if in_mermaid.is_some() => {}
            Event::SoftBreak => out.push('\n'),
            Event::HardBreak if in_mermaid.is_some() => out.push('\n'),
            Event::HardBreak => out.push_str(" \\ \\\n"),
            Event::Html(t) | Event::InlineHtml(t) if t.trim() == crate::TOC_SENTINEL => {
                // 目录块：typst 原生大纲（标题、层级与页码都由排版引擎给出）
                out.push_str("#outline(title: \"目录\", depth: 3)\n\n");
            }
            Event::Html(_) | Event::InlineHtml(_) => {}
            _ => {}
        }
    }
    (out, missing_images)
}

/// 预扫标题文本：按出现顺序返回 typst label（页内锚点跳转目标）。重复的标题依次
/// 追加 `-2`、`-3` 序号，与 HTML 导出的锚点 id 用同一套规则；同名 label 在 typst 里
/// 无法区分，重复标题之间的跳转会指错。
fn collect_heading_slugs(markdown: &str, options: Options) -> Vec<String> {
    let mut slugs = Vec::new();
    let mut used = std::collections::HashMap::new();
    let mut in_heading: Option<String> = None;
    for event in Parser::new_ext(markdown, options) {
        match event {
            Event::Start(Tag::Heading { .. }) => in_heading = Some(String::new()),
            Event::End(TagEnd::Heading(_)) => {
                if let Some(raw) = in_heading.take() {
                    slugs.push(nmd_core::slug::assign_unique_slug(raw.trim(), &mut used));
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if let Some(buf) = in_heading.as_mut() {
                    buf.push_str(&t);
                }
            }
            _ => {}
        }
    }
    slugs
}

/// 预扫脚注定义：`(标签, 纯文本)`——引用先于定义出现，两遍处理供 `#footnote` 使用。
fn collect_footnote_defs(markdown: &str) -> Vec<(String, String)> {
    let opts = Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_TABLES
        | Options::ENABLE_MATH
        | Options::ENABLE_FOOTNOTES;
    let mut out = Vec::new();
    let mut in_def: Option<String> = None;
    let mut buf = String::new();
    for event in Parser::new_ext(markdown, opts) {
        match event {
            Event::Start(Tag::FootnoteDefinition(name)) => {
                in_def = Some(name.to_string());
                buf.clear();
            }
            Event::End(TagEnd::FootnoteDefinition) => {
                if let Some(label) = in_def.take() {
                    out.push((label, buf.trim().to_string()));
                }
            }
            Event::Text(t) | Event::Code(t) => {
                if in_def.is_some() {
                    buf.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak if in_def.is_some() => buf.push(' '),
            _ => {}
        }
    }
    out
}

/// 列表项缩进（嵌套层级 → 前导空格）。
fn list_indent(list_depth: usize) -> String {
    "  ".repeat(list_depth.saturating_sub(1))
}

/// 列表项标记（有序 `+ `、无序 `- `）。
fn list_marker(list_depth: usize, ordered: bool) -> String {
    let prefix = if ordered { "+ " } else { "- " };
    format!("{}{prefix}", list_indent(list_depth))
}

/// 转义 typst 标记字符。
fn escape_typst(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '#' | '$' | '%' | '&' | '*' | '_' | '\\' | '[' | ']' | '~' | '@' | '\'' | '<' | '>' => {
                out.push('\\');
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    out
}

/// 图片路径解析：相对路径以文档目录为基准转为绝对路径。
/// 把数据写到一次导出用的临时目录（typst 与 docx-rs 都只能从文件读图）。
pub(crate) fn write_temp_asset(ext: &str, bytes: &[u8]) -> Option<std::path::PathBuf> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let dir = std::env::temp_dir().join("nextmd-export-assets");
    std::fs::create_dir_all(&dir).ok()?;
    let path = dir.join(format!(
        "asset-{}-{}.{ext}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::write(&path, bytes).ok()?;
    Some(path)
}

fn resolve_image(url: &str, image_base: Option<&Path>) -> String {
    let path = Path::new(url);
    let resolved = if path.is_absolute() {
        url.to_string()
    } else {
        match image_base {
            Some(base) => base.join(url).to_string_lossy().into_owned(),
            None => url.to_string(),
        }
    };
    // typst 字符串中 `` 是转义字符且路径惯例用正斜杠——Windows 的
    // 反斜杠分隔符必须归一，否则 `#image()` 在 Windows 上加载失败
    resolved.replace('\\', "/")
}

// ---------------------------------------------------------------------------
// World 实现：全局缓存系统字体 + 文件访问
// ---------------------------------------------------------------------------

/// typst 编译所需的 World 实现（复用全局字体缓存）。
pub struct TypstWorld {
    library: LazyHash<Library>,
    fonts: &'static FontIndex,
    main: LazyHash<Source>,
}

impl TypstWorld {
    /// 用给定 typst 源构建 World（复用全局系统字体缓存）。
    pub fn new(typst_source: &str) -> Self {
        let fonts = cached_system_fonts();
        let main = Source::detached(eco_format!("{typst_source}"));
        Self {
            library: LazyHash::new(Library::default()),
            fonts,
            main: LazyHash::new(main),
        }
    }
}

/// 递归建立系统字体索引（平台目录由 nmd-platform 提供，全局仅执行一次）。
///
/// 只读一次文件用于解析元数据，随后即丢弃字节；字形数据在 Typst 真正需要
/// 某个字体时才由 `FontIndex::font` 读入。这样常驻内存从 1.5 GB 降到
/// 「实际用到的几个字体」。
fn collect_system_fonts() -> FontIndex {
    let mut book = FontBook::new();
    let mut sources: Vec<FontSource> = Vec::new();
    let mut queue: Vec<PathBuf> = nmd_platform::font_dirs();
    while let Some(dir) = queue.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                queue.push(path);
                continue;
            }
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_lowercase())
                .unwrap_or_default();
            if !matches!(ext.as_str(), "ttf" | "otf" | "ttc") {
                continue;
            }
            // 跳过彩色/Emoji 字体，避免 Typst 数学/文本回退选中 SVG 位图数字导致基线错位
            let lower_name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if lower_name.contains("emoji") || lower_name.contains("colrv1") {
                continue;
            }
            let Ok(bytes) = fs::read(&path) else {
                continue;
            };
            let face_count = if ext == "ttc" {
                ttf_parser::fonts_in_collection(&bytes).unwrap_or(1)
            } else {
                1
            };
            for index in 0..face_count {
                if let Some(info) = FontInfo::new(&bytes, index) {
                    book.push(info);
                    sources.push(FontSource {
                        path: path.clone(),
                        index,
                    });
                }
            }
        }
    }
    FontIndex {
        book,
        sources,
        loaded: Mutex::new(HashMap::new()),
        #[cfg(test)]
        reads: Mutex::new(HashMap::new()),
    }
}

impl typst::World for TypstWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }

    fn book(&self) -> &LazyHash<FontBook> {
        // 借用全局静态 FontBook（仅构造一次轻量引用）
        static LAZY_BOOK: OnceLock<LazyHash<FontBook>> = OnceLock::new();
        LAZY_BOOK.get_or_init(|| LazyHash::new(self.fonts.book.clone()))
    }

    fn main(&self) -> FileId {
        self.main.id()
    }

    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main.id() {
            Ok((*self.main).clone())
        } else {
            Err(FileError::NotFound(PathBuf::from(
                id.vpath().get_with_slash(),
            )))
        }
    }

    fn file(&self, id: FileId) -> FileResult<Bytes> {
        let vpath = id.vpath().get_with_slash();
        match fs::read(vpath) {
            Ok(bytes) => Ok(Bytes::new(bytes)),
            Err(err) => Err(match err.kind() {
                std::io::ErrorKind::NotFound => FileError::NotFound(PathBuf::from(vpath)),
                std::io::ErrorKind::PermissionDenied => FileError::AccessDenied,
                _ => FileError::Other(Some(eco_format!("{}", err))),
            }),
        }
    }

    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }

    fn today(&self, _offset: Option<typst::foundations::Duration>) -> Option<Datetime> {
        None
    }
}

/// 将 LaTeX 数学公式编译为纯矢量 SVG 字符串（可指定前景色、边距与行内/块级模式；失败返回 None）。
fn render_math_svg_styled(
    latex: &str,
    display: bool,
    font_size_pt: f32,
    fg_hex: &str,
    margin: &str,
) -> Option<String> {
    let typst_expr = latex_to_typst_math(latex);
    if typst_expr.trim().is_empty() {
        return None;
    }
    let pt = font_size_pt.clamp(10.0, 24.0);
    let src = if display {
        format!(
            "#set page(width: auto, height: auto, margin: {margin}, fill: none)\n\
             #set text(size: {pt:.1}pt, fill: rgb(\"{fg_hex}\"))\n\
             #show math.equation: set text(font: (\"STIX Two Math\", \"New Computer Modern Math\", \"Latin Modern Math\", \"DejaVu Math TeX Gyre\", \"Noto Sans Math\", \"Noto Sans CJK SC\"))\n\
             $ {typst_expr} $\n"
        )
    } else {
        format!(
            "#set page(width: auto, height: auto, margin: {margin}, fill: none)\n\
             #set text(size: {pt:.1}pt, fill: rgb(\"{fg_hex}\"), top-edge: \"bounds\", bottom-edge: \"bounds\")\n\
             #show math.equation: set text(font: (\"STIX Two Math\", \"New Computer Modern Math\", \"Latin Modern Math\", \"DejaVu Math TeX Gyre\", \"Noto Sans Math\", \"Noto Sans CJK SC\"))\n\
             ${typst_expr}$\n"
        )
    };
    let world = TypstWorld::new(&src);
    let doc: typst_layout::PagedDocument = typst::compile(&world).output.ok()?;
    let page = doc.pages().first()?;
    Some(typst_svg::svg(
        page,
        &typst_svg::SvgOptions {
            render_bleed: false,
            pretty: false,
        },
    ))
}

/// 将 LaTeX 数学公式编译为纯矢量 SVG 字符串（供 HTML 导出内嵌；失败返回 None）。
pub fn render_math_svg(latex: &str, display: bool, font_size_pt: f32) -> Option<String> {
    let margin = if display { "4pt" } else { "1pt" };
    render_math_svg_styled(latex, display, font_size_pt, "#1f2430", margin)
}

fn render_math_rgba_inner(
    latex: &str,
    fg_rgb: u32,
    font_size: f32,
    display: bool,
    margin: &str,
) -> Option<(Vec<u8>, u32, u32)> {
    let fg_hex = format!("#{fg_rgb:06x}");
    let pt = (font_size * 0.85).clamp(10.0, 24.0);
    let svg_str = render_math_svg_styled(latex, display, pt, &fg_hex, margin)?;
    let tree = resvg::usvg::Tree::from_str(&svg_str, &resvg::usvg::Options::default()).ok()?;
    let sz = tree.size();
    let scale = 2.0f32;
    let pw = (sz.width() * scale).ceil().max(1.0) as u32;
    let ph = (sz.height() * scale).ceil().max(1.0) as u32;
    if pw > 4096 || ph > 2048 {
        return None;
    }
    let mut pixmap = resvg::tiny_skia::Pixmap::new(pw, ph)?;
    resvg::render(
        &tree,
        resvg::tiny_skia::Transform::from_scale(scale, scale),
        &mut pixmap.as_mut(),
    );
    let mut rgba = pixmap.take();
    // tiny_skia 输出预乘 RGBA，转为非预乘 RGBA 供上层转换 BGRA 或编码 PNG
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = 255.0 / a as f32;
            px[0] = (px[0] as f32 * af).min(255.0) as u8;
            px[1] = (px[1] as f32 * af).min(255.0) as u8;
            px[2] = (px[2] as f32 * af).min(255.0) as u8;
        }
    }
    Some((rgba, pw, ph))
}

fn render_math_bgra_inner(
    latex: &str,
    fg_rgb: u32,
    font_size: f32,
    display: bool,
    margin: &str,
) -> Option<(Vec<u8>, u32, u32)> {
    let (mut buf, pw, ph) = render_math_rgba_inner(latex, fg_rgb, font_size, display, margin)?;
    for px in buf.as_chunks_mut::<4>().0 {
        px.swap(0, 2);
    }
    Some((buf, pw, ph))
}

/// 按指定前景色将块级 LaTeX 编译为 BGRA 像素缓冲（供多主题编辑器按 `theme.fg` 渲染）。
pub fn render_math_block_bgra_colored(
    latex: &str,
    fg_rgb: u32,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    render_math_bgra_inner(latex, fg_rgb, font_size, true, "6pt")
}

/// 按指定前景色将行内 `$...$` LaTeX 编译为 BGRA 像素缓冲。
pub fn render_inline_math_bgra_colored(
    latex: &str,
    fg_rgb: u32,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    render_math_bgra_inner(latex, fg_rgb, font_size, false, "(x: 1pt, y: 2pt)")
}

/// 将 LaTeX 公式光栅化为 PNG 字节与像素宽高（供 DOCX 内嵌高清公式图片）。
pub fn render_math_png_colored(
    latex: &str,
    display: bool,
    fg_rgb: u32,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    let margin = if display { "6pt" } else { "(x: 1pt, y: 2pt)" };
    let (rgba, pw, ph) = render_math_rgba_inner(latex, fg_rgb, font_size, display, margin)?;
    let img = image::RgbaImage::from_raw(pw, ph, rgba)?;
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut out, image::ImageFormat::Png)
        .ok()?;
    Some((out.into_inner(), pw, ph))
}

/// 将块级 LaTeX 数学公式编译为 SVG 再光栅化为 BGRA 像素缓冲（用于 GPUI 渲染排版公式）。
pub fn render_math_block_bgra(
    latex: &str,
    dark: bool,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    let fg_rgb = if dark { 0xcdd6f4 } else { 0x1f2430 };
    render_math_block_bgra_colored(latex, fg_rgb, font_size)
}

/// 将行内 `$...$` LaTeX 公式编译为紧凑型 BGRA 像素缓冲（供编辑器行内排版嵌入）。
pub fn render_inline_math_bgra(
    latex: &str,
    dark: bool,
    font_size: f32,
) -> Option<(Vec<u8>, u32, u32)> {
    let fg_rgb = if dark { 0xcdd6f4 } else { 0x1f2430 };
    render_inline_math_bgra_colored(latex, fg_rgb, font_size)
}

/// Markdown → PDF 字节流（编译约数十到数百毫秒，建议后台线程调用）。
pub fn markdown_to_pdf(markdown: &str, doc_dir: Option<&Path>) -> Result<Vec<u8>, String> {
    markdown_to_pdf_with_options(markdown, doc_dir, PdfExportOptions::default())
}

pub fn markdown_to_pdf_with_options(
    markdown: &str,
    doc_dir: Option<&Path>,
    pdf_opts: PdfExportOptions,
) -> Result<Vec<u8>, String> {
    markdown_to_pdf_with_options_report(markdown, doc_dir, pdf_opts).map(|(bytes, _)| bytes)
}

/// 同 [`markdown_to_pdf_with_options`]，额外返回磁盘上缺失的图片 URL 列表。
pub fn markdown_to_pdf_with_options_report(
    markdown: &str,
    doc_dir: Option<&Path>,
    pdf_opts: PdfExportOptions,
) -> Result<(Vec<u8>, Vec<String>), String> {
    let (typst_source, missing_images) = render_typst(markdown, doc_dir, pdf_opts);
    let world = TypstWorld::new(&typst_source);
    let document = typst::compile(&world).output.map_err(|errors| {
        errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let bytes = typst_pdf::pdf(&document, &PdfOptions::default()).map_err(|errors| {
        errors
            .iter()
            .map(|e| e.message.to_string())
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    Ok((bytes, missing_images))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 字体数据必须**按需**加载：扫描 600 个字体文件时不能把字形字节留在内存里。
    ///
    /// 回归背景：旧实现 `collect_system_fonts` 对每个字体 `fs::read` 全量读入并
    /// 塞进 `Vec<Font>`，本机 1.5 GB 字体因此常驻——实测空窗口 160 MB、一旦
    /// 出现公式就涨到 1 GB 且永不释放。现改为只建元数据、按索引延迟读取。
    #[test]
    fn font_index_keeps_only_metadata() {
        let index = cached_system_fonts();
        // 元数据应覆盖系统字体的全部面（回退匹配依赖它）
        assert!(
            index.sources.len() > 10,
            "字体索引为空，字体目录扫描可能失效（{} 个源）",
            index.sources.len()
        );
        // 索引与 book 一一对应，否则 font(index) 会取错字体。
        // FontBook 未暴露 len，用最后一个索引探测边界。
        let last = index.sources.len() - 1;
        assert!(
            index.book.info(last).is_some(),
            "sources 有 {} 条但 FontBook 在 {} 处为空，按需加载会错位",
            index.sources.len(),
            last
        );
        assert!(
            index.book.info(index.sources.len()).is_none(),
            "FontBook 条目多于 sources，按需加载会错位"
        );
    }

    /// 按需加载：同一个字体只读盘一次，且能真正取出可用的 Font。
    ///
    /// 用**独立**的 FontIndex 而不是全局缓存：全局缓存与其它测试共享，
    /// 断言「已加载条数 == 1」会被并行测试干扰（此前正是此处断言 panic，
    /// 并且在持锁 panic 后毒化全局锁，导致后续公式渲染全部失败）。
    #[test]
    fn font_index_loads_lazily_and_caches() {
        let index = collect_system_fonts();
        // 找一个可加载的字体面（个别字体文件可能不被 typst 接受）。
        let Some(idx) = (0..index.sources.len()).find(|&i| index.font(i).is_some()) else {
            return; // 无字体的 CI 环境跳过
        };
        assert_eq!(index.test_reads(idx), 1, "首次加载应读盘一次");
        let first = index.font(idx).expect("应能重复取出同一字体");
        assert_eq!(index.test_reads(idx), 1, "重复加载不应再读盘");
        assert!(!first.info().family.is_empty(), "字体应带家族名");
    }

    /// 缓存锁中毒后必须恢复，而不是让整个进程的公式/PDF 渲染永久失效。
    #[test]
    fn poisoned_font_lock_is_recovered() {
        let index = FontIndex {
            book: FontBook::new(),
            sources: Vec::new(),
            loaded: Mutex::new(HashMap::new()),
            reads: Mutex::new(HashMap::new()),
        };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = index.locked();
            panic!("故意在持锁时 panic，模拟渲染线程故障");
        }));
        assert!(index.loaded.is_poisoned(), "应确实制造出中毒状态");
        assert!(index.locked().is_empty(), "中毒后仍应能取回内部数据");
        assert!(index.font(0).is_none(), "空索引取字体应安全返回 None");
    }

    #[test]
    fn heading_and_paragraph_mapping() {
        let src = markdown_to_typst("# 标题\n\n正文 **加粗** `_code_`", None);
        assert!(
            src.starts_with("#set page(paper: \"a4\""),
            "缺页面设置：{src}"
        );
        assert!(src.contains("= 标题"), "缺标题：{src}");
        assert!(src.contains("*加粗*"), "缺粗体：{src}");
    }

    #[test]
    fn typst_special_chars_escaped() {
        let src = markdown_to_typst("价格 #100 与 @用户 与 100% 可靠", None);
        assert!(src.contains("\\#100"), "缺 # 转义：{src}");
        assert!(src.contains("\\@用户"), "缺 @ 转义：{src}");
        assert!(src.contains("100\\%"), "缺 % 转义：{src}");
    }

    #[test]
    fn image_paths_resolved_to_absolute() {
        // 平台无关的绝对路径（Windows CI 同样运行）；断言统一正斜杠形式
        let base = std::env::temp_dir().join("nextmd-pdf-test-docs");
        let src = markdown_to_typst("![图](pic.png)", Some(&base));
        let expected = format!("{}/pic.png", base.to_string_lossy().replace('\\', "/"));
        assert!(src.contains(&expected), "缺绝对路径：{src}");
    }

    /// 缺失图片：仍渲染占位框，且 report 返回缺失清单（供导出 UI 提示）。
    #[test]
    fn missing_image_is_placeholder_and_reported() {
        let base = std::env::temp_dir().join(format!("nextmd-pdf-missing-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let (src, missing) =
            render_typst("![图](nope.png)", Some(&base), PdfExportOptions::default());
        assert!(src.contains("图片缺失: nope.png"), "应渲染占位框：{src}");
        assert_eq!(missing, vec!["nope.png".to_string()], "应报告缺失图片");

        // 存在的图片不应被误报
        std::fs::write(base.join("ok.png"), b"x").unwrap();
        let (_, still_missing) =
            render_typst("![图](ok.png)", Some(&base), PdfExportOptions::default());
        assert!(
            still_missing.is_empty(),
            "存在的图片不应报告缺失：{still_missing:?}"
        );
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn image_paths_keep_special_chars_unescaped() {
        // 路径处于 typst 字符串字面量中，~ % # 不得被 markup 转义破坏
        // （真实场景：Windows 短路径 RUNNER~1、目录名含 % 等）
        let base = std::env::temp_dir().join("nextmd 100% pdf~test");
        let src = markdown_to_typst("![图](pic.png)", Some(&base));
        let expected = format!("{}/pic.png", base.to_string_lossy().replace('\\', "/"));
        assert!(src.contains(&expected), "特殊字符被转义破坏路径：{src}");
    }

    #[test]
    fn table_mapping() {
        let src = markdown_to_typst("| a | b |\n| --- | --- |\n| 1 | 2 |", None);
        assert!(src.contains("#table("), "缺表格：{src}");
    }

    #[test]
    fn ordered_list_and_math_translate_to_typst() {
        let src = markdown_to_typst("1. 第一项\n2. 第二项\n\n$$\\frac{a}{b} + \\sum x_i$$", None);
        assert!(src.contains("+ 第一项"), "有序列表应映射为 +：{src}");
        assert!(
            src.contains("frac(a, b)"),
            "LaTeX \\frac 应映射为 Typst frac：{src}"
        );
        assert!(src.contains("sum"), "LaTeX \\sum 应映射为 Typst sum：{src}");
    }

    #[test]
    fn compile_smoke_produces_pdf() {
        let markdown =
            "# 中文标题\n\n正文 **加粗** 与表格：\n\n| a | b |\n| --- | --- |\n| 1 | 2 |";
        let pdf = markdown_to_pdf(markdown, None).expect("编译失败");
        assert!(pdf.starts_with(b"%PDF"), "非 PDF 输出");
        assert!(pdf.len() > 1000);
    }

    #[test]
    fn math_block_renders_nonempty_pixmap() {
        let samples = [
            r"\frac{E}{m} = c^2",
            r"E = mc^2",
            r"x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}",
            r"\int_{0}^{\infty} e^{-x^2} dx = \frac{\sqrt{\pi}}{2}",
            r"\sum_{i=1}^{n} a_{ij} + \binom{n}{k} + \sqrt[3]{x}",
            r"\mathbb{R}, \mathbf{x}, \vec{a}, \hat{y}, \bar{z}, \overline{AB}",
            r"\begin{pmatrix} 1 & 2 \\ 3 & 4 \end{pmatrix}",
            r"f(x) = \begin{cases} x^2, & x \ge 0 \\ -x, & x < 0 \end{cases}",
            r"\begin{aligned} a &= b + c \\ d &= e + f \end{aligned}",
            r"\left\{ x \in \mathbb{R} \mid x > 0 \right\}",
        ];
        for latex in samples {
            let rendered = render_math_block_bgra(latex, false, 18.0);
            let (bytes, w, h) = rendered.unwrap_or_else(|| {
                panic!(
                    "LaTeX 渲染失败：{latex} -> typst: {}",
                    latex_to_typst_math(latex)
                )
            });
            assert!(w > 5 && h > 5, "空尺寸：{latex}");
            assert_eq!(bytes.len(), (w * h * 4) as usize);
            assert!(
                bytes.iter().skip(3).step_by(4).any(|&a| a > 0),
                "应包含非透明前景像素：{latex}"
            );
        }

        for inline_latex in [r"E = mc^2", r"\frac{1}{2} + dx", r"\pi r^2"] {
            let (bytes, w, h) = render_inline_math_bgra(inline_latex, false, 18.0)
                .unwrap_or_else(|| panic!("行内公式渲染失败：{inline_latex}"));
            assert!(w > 4 && h > 4);
            assert_eq!(bytes.len(), (w * h * 4) as usize);
            assert!(bytes.iter().skip(3).step_by(4).any(|&a| a > 0));
        }

        // 回归校验：分数不应回退选中彩色 Emoji SVG 位图数字，且分子/分母纵向分布合理
        let frac_svg = render_math_svg(r"\frac{1}{2}", true, 16.0).unwrap();
        assert!(
            !frac_svg.contains("<image"),
            "分数 SVG 不应回退为 Emoji 位图：{frac_svg}"
        );
        let (_, _, ih) = render_inline_math_bgra(r"\frac{1}{2}", false, 18.0).unwrap();
        // Windows runner 缺 STIX/Noto Math 字体时兜底字体度量偏小；断言意图
        // 是防"上下裁切"回归（历史 bug 的裁切值远低于此阈值）
        let min_height = if cfg!(target_os = "windows") { 55 } else { 60 };
        assert!(ih >= min_height, "行内分数不应被上下裁切，实际高度={ih}");
    }

    #[test]
    fn task_list_checkboxes_preserve_checked_state() {
        let src = markdown_to_typst("- [x] 已完成\n- [ ] 待办", None);
        let first = src.find("#box").expect("缺勾选框");
        let second = src[first + 4..].find("#box").expect("缺第二个勾选框") + first + 4;
        assert!(
            src[first..second].contains("#sym.check"),
            "第一项应为已勾选（sym.check 视觉勾）：{src}"
        );
        assert!(
            !src[second..].contains("#sym.check"),
            "第二项应为未勾选：{src}"
        );
    }

    #[test]
    fn toc_marker_becomes_a_typst_outline() {
        let src = markdown_to_typst("# 甲\n\n[TOC]\n\n## 乙\n", None);
        assert!(src.contains("#outline(title: \"目录\", depth: 3)"), "{src}");
        assert!(!src.contains("[TOC]"), "不应留下标记原文：{src}");
        assert!(
            !src.contains(crate::TOC_SENTINEL),
            "不应留下 sentinel：{src}"
        );
        // 句中的 `[TOC]` 只是普通文字（typst 里方括号要转义）
        let inline = markdown_to_typst("见 [TOC] 一节", None);
        assert!(!inline.contains("#outline("));
        assert!(inline.contains("TOC"), "标记应作为文字保留：{inline}");
        // 围栏代码里的 `[TOC]` 是代码
        let code = markdown_to_typst("```\n[TOC]\n```\n", None);
        assert!(
            !code.contains("#outline("),
            "代码里的标记不应变成目录：{code}"
        );
        assert!(code.contains("TOC"));
    }

    #[test]
    fn definition_lists_are_bold_terms_with_indented_definitions() {
        let src = markdown_to_typst("术语甲\n: 第一条定义\n", None);
        assert!(src.contains("#strong[术语甲]"), "术语应加粗：{src}");
        assert!(src.contains("pad(left: 1.2em)"), "定义应缩进：{src}");
        assert!(src.contains("第一条定义"));
    }

    #[test]
    fn mermaid_block_becomes_an_embedded_image() {
        let src = markdown_to_typst(
            "```mermaid\nflowchart TD\n  A[开始] --> B[结束]\n```\n",
            None,
        );
        assert!(src.contains("#figure(image("), "应嵌成图：{src}");
        assert!(src.contains(".svg"), "应嵌入矢量 SVG");
        assert!(!src.contains("```mermaid"), "不应再是代码块");
        // 语法错误：退回代码块并附错误说明
        let broken = markdown_to_typst(
            "```mermaid\nflowchart TD\n  A[开始 --> B{未闭合\n```\n",
            None,
        );
        assert!(broken.contains("```mermaid"), "{broken}");
        assert!(broken.contains("Mermaid 无法渲染"), "{broken}");
    }

    #[test]
    fn duplicate_headings_get_distinct_labels() {
        let src = markdown_to_typst("# 小结\n\n[回](#小结)\n\n# 小结\n\n# 🔥\n", None);
        // 重复标题的 label 不重名；链接指向第一个
        assert!(src.contains("= 小结 <小结>"), "第一个小结：{src}");
        assert!(src.contains("= 小结 <小结-2>"), "第二个小结应带序号：{src}");
        assert!(src.contains("#link(<小结>)"), "链接：{src}");
        // 没有可用字符的标题：与 HTML 一样落到 `section`
        assert!(src.contains("= 🔥 <section>"), "无可用字符的标题：{src}");
        assert!(!src.contains("<>"), "不应出现空 label：{src}");
    }

    #[test]
    fn internal_anchors_and_footnotes_export() {
        let src = markdown_to_typst(
            "# 安装指南\n\n见 [故障排查](#故障排查) 一节。\n\n## 故障排查\n\n脚注说明[^1]。\n\n[^1]: 这是脚注正文。\n",
            None,
        );
        // 标题带 typst label
        assert!(src.contains("<安装指南>"), "标题应有 typst label：{src}");
        // 命中的页内锚点 → label 引用
        assert!(
            src.contains("#link(<故障排查>)"),
            "锚点应为 label 引用：{src}"
        );
        // 脚注 → typst 原生脚注，定义不再以字面量重复
        assert!(
            src.contains("#footnote[这是脚注正文。]"),
            "脚注应为原生脚注：{src}"
        );
        assert!(!src.contains("[^1]"), "不应保留字面脚注标记：{src}");
        // 未命中的锚点退化为强调文本（避免 typst 编译报错）
        let src2 = markdown_to_typst("[死链](#不存在的节)\n\n## 真实标题", None);
        assert!(
            src2.contains("#emph[") && !src2.contains("#link(<不存在的节>)"),
            "未命中锚点不应生成 label 引用：{src2}"
        );
    }

    #[test]
    fn custom_pdf_export_options_apply_to_preamble() {
        let typ = markdown_to_typst_with_options(
            "# 测试",
            None,
            PdfExportOptions {
                paper: "us-letter",
                margin_cm: 1.5,
                font_pt: 12.0,
                page_numbers: false,
            },
        );
        assert!(typ.contains("paper: \"us-letter\""));
        assert!(typ.contains("margin: 1.5cm"));
        assert!(typ.contains("size: 12.0pt"));
        assert!(!typ.contains("numbering:"));
    }

    #[test]
    fn frontmatter_is_not_emitted_into_typst() {
        let md = "---\ntitle: 我的笔记\ntags: [a, b]\n---\n\n= 真标题\n\n正文\n";
        let src = markdown_to_typst(md, None);
        assert!(
            !src.contains("title: 我的笔记"),
            "元信息泄漏到 typst：{src}"
        );
        assert!(!src.contains("#line(length: 100%)"), "伪分割线：{src}");
        assert!(src.contains("真标题"));
    }
}

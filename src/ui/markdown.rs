//! Markdown drawn in the terminal, with a light touch of code colouring.

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::text::{fill, span, wrap};
use crate::theme::Palette;
use crate::util;

const KEYWORDS: &[&str] = &[
    "as",
    "async",
    "await",
    "break",
    "case",
    "catch",
    "class",
    "const",
    "continue",
    "def",
    "default",
    "do",
    "done",
    "elif",
    "else",
    "enum",
    "esac",
    "export",
    "extends",
    "false",
    "fi",
    "finally",
    "fn",
    "for",
    "from",
    "func",
    "function",
    "go",
    "if",
    "impl",
    "import",
    "in",
    "interface",
    "let",
    "match",
    "mod",
    "mut",
    "new",
    "nil",
    "none",
    "not",
    "null",
    "or",
    "package",
    "private",
    "pub",
    "public",
    "raise",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "switch",
    "then",
    "this",
    "throw",
    "trait",
    "true",
    "try",
    "type",
    "use",
    "val",
    "var",
    "void",
    "when",
    "where",
    "while",
    "with",
    "yield",
    "and",
    "True",
    "False",
    "None",
    "echo",
    "local",
];

/// Colour strings, comments, numbers and common keywords of one line.
pub fn highlight(line: &str, lang: &str, p: &Palette) -> Vec<Span<'static>> {
    let base = Style::default().fg(p.fg);
    if lang == "diff" {
        let style = match line.chars().next() {
            Some('+') => base.fg(p.added).bg(p.added_bg),
            Some('-') => base.fg(p.removed).bg(p.removed_bg),
            Some('@') => base.fg(p.accent2),
            _ => base.fg(p.dim),
        };
        return vec![span(line, style)];
    }
    let hash_comments = matches!(
        lang,
        "sh" | "bash" | "zsh" | "shell" | "python" | "py" | "ruby" | "toml" | "yaml" | "yml" | "make" | "dockerfile"
    );
    let slash_comments = matches!(
        lang,
        "rust"
            | "rs"
            | "js"
            | "javascript"
            | "jsx"
            | "ts"
            | "tsx"
            | "typescript"
            | "c"
            | "cpp"
            | "go"
            | "java"
            | "kotlin"
            | "swift"
            | "css"
            | "scss"
            | "php"
            | "jsonc"
    );
    let chars: Vec<char> = line.chars().collect();
    let mut out: Vec<Span<'static>> = Vec::new();
    let mut plain = String::new();
    let mut i = 0;
    let flush = |plain: &mut String, out: &mut Vec<Span<'static>>| {
        if !plain.is_empty() {
            out.push(span(std::mem::take(plain), base));
        }
    };
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let comment = (hash_comments && c == '#' && (i == 0 || chars[i - 1].is_whitespace()))
            || (slash_comments && c == '/' && next == Some('/'))
            || (matches!(lang, "sql" | "lua" | "haskell") && c == '-' && next == Some('-'));
        if comment {
            flush(&mut plain, &mut out);
            out.push(span(chars[i..].iter().collect::<String>(), base.fg(p.thinking).add_modifier(Modifier::ITALIC)));
            return out;
        }
        // A lone quote is more often an apostrophe or a lifetime.
        let quoted = (c == '"' || c == '`' || (c == '\'' && !matches!(lang, "rust" | "rs" | "" | "text")))
            .then(|| {
                let mut j = i + 1;
                while j < chars.len() && chars[j] != c {
                    j += if chars[j] == '\\' { 2 } else { 1 };
                }
                (j < chars.len()).then_some(j)
            })
            .flatten();
        if let Some(end) = quoted {
            flush(&mut plain, &mut out);
            let text: String = chars[i..=end].iter().collect();
            let key = lang == "json" && chars[end + 1..].iter().find(|c| !c.is_whitespace()) == Some(&':');
            out.push(span(text, base.fg(if key { p.accent } else { p.accent3 })));
            i = end + 1;
        } else if c.is_alphanumeric() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            let style = if c.is_ascii_digit() {
                Some(base.fg(p.accent2))
            } else if KEYWORDS.contains(&word.as_str())
                && !matches!(lang, "" | "text" | "txt")
                // `scripts/export-session.js` is a name, not two keywords.
                && !matches!(start.checked_sub(1).map(|j| chars[j]), Some('-' | '/'))
                && !matches!(chars.get(i), Some('-' | '/'))
            {
                Some(base.fg(p.accent2).add_modifier(Modifier::BOLD))
            } else {
                None
            };
            match style {
                Some(style) => {
                    flush(&mut plain, &mut out);
                    out.push(span(word, style));
                }
                None => plain.push_str(&word),
            }
        } else {
            plain.push(c);
            i += 1;
        }
    }
    flush(&mut plain, &mut out);
    out
}

/// A block of code on the code background, wrapped without breaking words.
pub fn code_block(code: &str, lang: &str, p: &Palette, width: usize, indent: &[Span<'static>]) -> Vec<Line<'static>> {
    let bg = Style::default().bg(p.code_bg);
    let inner = width.saturating_sub(super::text::spans_width(indent));
    let mut out = Vec::new();
    let mut push = |line: Line<'static>| {
        let line = fill(line, inner, bg);
        let mut spans = indent.to_vec();
        spans.extend(line.spans);
        out.push(Line::from(spans));
    };
    if !lang.is_empty() {
        push(Line::from(span(format!(" {lang}"), bg.fg(p.faint))));
    }
    for line in util::sanitize(code.trim_end_matches('\n')).split('\n') {
        let pad = [Span::styled(" ", bg)];
        for wrapped in wrap(&highlight(line, lang, p), inner.saturating_sub(1), &pad, &pad, true) {
            push(wrapped);
        }
    }
    out
}

struct Table {
    rows: Vec<Vec<String>>,
}

impl Table {
    fn draw(&self, p: &Palette, width: usize, indent: &[Span<'static>]) -> Vec<Line<'static>> {
        let columns = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        if columns == 0 {
            return vec![];
        }
        let room = width.saturating_sub(super::text::spans_width(indent) + 3 * columns + 1).max(columns * 3);
        let mut widths: Vec<usize> = (0..columns)
            .map(|c| self.rows.iter().filter_map(|r| r.get(c)).map(|t| util::width(t)).max().unwrap_or(1).max(1))
            .collect();
        // Narrow the widest column until the table fits.
        while widths.iter().sum::<usize>() > room {
            // Cells wrap to no fewer than 4 columns, so no narrower than that.
            let Some(widest) = (0..columns).max_by_key(|&i| widths[i]).filter(|&i| widths[i] > 4) else { break };
            widths[widest] -= 1;
        }
        let border = Style::default().fg(p.border);
        let rule = |left: &str, mid: &str, right: &str| {
            let body: Vec<String> = widths.iter().map(|w| "─".repeat(w + 2)).collect();
            let mut spans = indent.to_vec();
            spans.push(span(format!("{left}{}{right}", body.join(mid)), border));
            Line::from(spans)
        };
        let mut out = vec![rule("╭", "┬", "╮")];
        for (i, row) in self.rows.iter().enumerate() {
            let style = if i == 0 {
                Style::default().fg(p.accent).add_modifier(Modifier::BOLD)
            } else {
                Style::default().fg(p.fg)
            };
            let cells: Vec<Vec<Line>> = (0..columns)
                .map(|c| {
                    let text = row.get(c).map(String::as_str).unwrap_or("");
                    wrap(&[span(text, style)], widths[c].max(4), &[], &[], false)
                })
                .collect();
            let height = cells.iter().map(Vec::len).max().unwrap_or(1);
            for h in 0..height {
                let mut spans = indent.to_vec();
                spans.push(span("│", border));
                for (c, cell) in cells.iter().enumerate() {
                    let line = cell.get(h).cloned().unwrap_or_default();
                    let used = super::text::spans_width(&line.spans);
                    spans.push(Span::raw(" "));
                    spans.extend(line.spans);
                    spans.push(Span::raw(" ".repeat(widths[c].saturating_sub(used) + 1)));
                    spans.push(span("│", border));
                }
                out.push(Line::from(spans));
            }
            if i == 0 && self.rows.len() > 1 {
                out.push(rule("├", "┼", "┤"));
            }
        }
        out.push(rule("╰", "┴", "╯"));
        out
    }
}

struct Renderer<'a> {
    p: &'a Palette,
    width: usize,
    base: Vec<Span<'static>>,
    out: Vec<Line<'static>>,
    inline: Vec<Span<'static>>,
    styles: Vec<Style>,
    lists: Vec<Option<u64>>,
    marker: Option<String>,
    quote: usize,
    code: Option<(String, String)>,
    table: Option<Table>,
    links: Vec<String>,
}

impl Renderer<'_> {
    fn style(&self) -> Style {
        self.styles.last().copied().unwrap_or_else(|| Style::default().fg(self.p.fg))
    }

    fn push_style(&mut self, change: impl FnOnce(Style) -> Style) {
        let style = change(self.style());
        self.styles.push(style);
    }

    /// The leading spans for a block at the current nesting.
    fn indent(&self) -> Vec<Span<'static>> {
        let mut spans = self.base.clone();
        for _ in 0..self.quote {
            spans.push(span("▎ ", Style::default().fg(self.p.accent2)));
        }
        if !self.lists.is_empty() {
            spans.push(Span::raw("  ".repeat(self.lists.len())));
        }
        spans
    }

    fn gap(&mut self) {
        if self.out.last().is_some_and(|l| !super::text::plain(l).trim().is_empty()) {
            let mut spans = self.base.clone();
            for _ in 0..self.quote {
                spans.push(span("▎", Style::default().fg(self.p.accent2)));
            }
            self.out.push(Line::from(spans));
        }
    }

    fn flush(&mut self) {
        if self.inline.is_empty() && self.marker.is_none() {
            return;
        }
        let inline = std::mem::take(&mut self.inline);
        let rest = self.indent();
        let first = match self.marker.take() {
            Some(marker) => {
                let mut spans = self.indent();
                // The marker hangs to the left of the item's text.
                if spans.last().is_some_and(|s| s.content.ends_with("  ")) {
                    let last = spans.pop().unwrap_or_default();
                    let keep = last.content.len().saturating_sub(util::width(&marker));
                    spans.push(Span::raw(" ".repeat(keep)));
                }
                spans.push(span(marker, Style::default().fg(self.p.accent)));
                spans
            }
            None => rest.clone(),
        };
        self.out.extend(wrap(&inline, self.width, &first, &rest, false));
    }

    fn text(&mut self, text: &str) {
        let text = util::sanitize(text);
        if let Some((_, code)) = &mut self.code {
            code.push_str(&text);
        } else if let Some(table) = &mut self.table {
            if let Some(cell) = table.rows.last_mut().and_then(|r| r.last_mut()) {
                cell.push_str(&text);
            }
        } else {
            let style = self.style();
            self.inline.push(span(text, style));
        }
    }

    fn event(&mut self, event: Event) {
        let p = self.p;
        match event {
            Event::Start(tag) => match tag {
                Tag::Heading { level, .. } => {
                    self.flush();
                    self.gap();
                    let color = match level {
                        HeadingLevel::H1 => p.accent,
                        HeadingLevel::H2 => p.accent2,
                        _ => p.accent3,
                    };
                    self.styles.push(Style::default().fg(color).add_modifier(Modifier::BOLD));
                    let marks = "▍".to_string() + if level == HeadingLevel::H1 { "▍ " } else { " " };
                    let style = self.style();
                    self.inline.push(span(marks, style));
                }
                Tag::Paragraph if self.marker.is_none() => {
                    self.flush();
                    self.gap();
                }
                Tag::BlockQuote(_) => {
                    self.flush();
                    self.gap();
                    self.quote += 1;
                    self.push_style(|s| s.fg(p.dim));
                }
                Tag::CodeBlock(kind) => {
                    self.flush();
                    self.gap();
                    let lang = match kind {
                        CodeBlockKind::Fenced(l) => l.split_whitespace().next().unwrap_or("").to_string(),
                        CodeBlockKind::Indented => String::new(),
                    };
                    self.code = Some((lang, String::new()));
                }
                Tag::List(start) => {
                    self.flush();
                    if self.lists.is_empty() {
                        self.gap();
                    }
                    self.lists.push(start);
                }
                Tag::Item => {
                    self.flush();
                    self.marker = Some(match self.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}. ", *n - 1)
                        }
                        _ => "• ".to_string(),
                    });
                }
                Tag::Table(_) => {
                    self.flush();
                    self.gap();
                    self.table = Some(Table { rows: vec![] });
                }
                Tag::TableHead | Tag::TableRow => {
                    if let Some(t) = &mut self.table {
                        t.rows.push(vec![]);
                    }
                }
                Tag::TableCell => {
                    if let Some(row) = self.table.as_mut().and_then(|t| t.rows.last_mut()) {
                        row.push(String::new());
                    }
                }
                Tag::Emphasis => self.push_style(|s| s.add_modifier(Modifier::ITALIC)),
                Tag::Strong => self.push_style(|s| s.add_modifier(Modifier::BOLD)),
                Tag::Strikethrough => self.push_style(|s| s.add_modifier(Modifier::CROSSED_OUT)),
                Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. } => {
                    self.links.push(util::sanitize(&dest_url));
                    self.push_style(|s| s.fg(p.accent).add_modifier(Modifier::UNDERLINED));
                }
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Heading(_) => {
                    self.flush();
                    self.styles.pop();
                }
                TagEnd::Paragraph | TagEnd::Item => self.flush(),
                TagEnd::BlockQuote(_) => {
                    self.flush();
                    self.quote = self.quote.saturating_sub(1);
                    self.styles.pop();
                }
                TagEnd::CodeBlock => {
                    if let Some((lang, code)) = self.code.take() {
                        let indent = self.indent();
                        self.out.extend(code_block(&code, &lang, p, self.width, &indent));
                    }
                }
                TagEnd::List(_) => {
                    self.flush();
                    self.lists.pop();
                }
                TagEnd::Table => {
                    if let Some(table) = self.table.take() {
                        let indent = self.indent();
                        self.out.extend(table.draw(p, self.width, &indent));
                    }
                }
                TagEnd::Emphasis | TagEnd::Strong | TagEnd::Strikethrough => {
                    self.styles.pop();
                }
                TagEnd::Link | TagEnd::Image => {
                    self.styles.pop();
                    if let Some(url) = self.links.pop()
                        && self.table.is_none()
                        && !self.inline.last().is_some_and(|s| url.ends_with(s.content.as_ref()))
                    {
                        self.inline.push(span(format!(" ({url})"), Style::default().fg(p.faint)));
                    }
                }
                _ => {}
            },
            Event::Text(t) => self.text(&t),
            Event::Code(t) => {
                if self.table.is_some() {
                    self.text(&t);
                } else {
                    let style = self.style().fg(p.accent3).bg(p.code_bg);
                    self.inline.push(span(util::sanitize(&t), style));
                }
            }
            Event::Html(t) | Event::InlineHtml(t) => self.text(&t),
            Event::SoftBreak => self.text(" "),
            Event::HardBreak => self.text("\n"),
            Event::Rule => {
                self.flush();
                self.gap();
                let mut spans = self.indent();
                let room = self.width.saturating_sub(super::text::spans_width(&spans));
                spans.push(span("─".repeat(room), Style::default().fg(p.border)));
                self.out.push(Line::from(spans));
            }
            Event::TaskListMarker(done) => self.text(if done { "☑ " } else { "☐ " }),
            _ => {}
        }
    }
}

pub fn render(source: &str, p: &Palette, width: usize, indent: usize) -> Vec<Line<'static>> {
    let flags = Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let mut renderer = Renderer {
        p,
        width: width.max(20),
        base: vec![Span::raw(" ".repeat(indent))],
        out: Vec::new(),
        inline: Vec::new(),
        styles: Vec::new(),
        lists: Vec::new(),
        marker: None,
        quote: 0,
        code: None,
        table: None,
        links: Vec::new(),
    };
    for event in Parser::new_ext(source, flags) {
        renderer.event(event);
    }
    renderer.flush();
    renderer.out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme;

    #[test]
    fn draws_the_common_blocks() {
        let p = Palette::new(&theme::all()[0], true);
        let md = "# T\n\ntext **b** `c`\n\n- one\n  - two\n\n1. three\n\n| a | b |\n|---|---|\n| 1 | 2 |\n\n```rs\nfn x() {}\n```\n> q";
        let text: Vec<String> = render(md, &p, 40, 0).iter().map(super::super::text::plain).collect();
        let all = text.join("\n");
        for wanted in ["▍▍ T", "text b c", "• one", "  • two", "1. three", "│ a │ b │", " fn x() {}", "▎ q"]
        {
            assert!(all.contains(wanted), "{wanted:?} in:\n{all}");
        }
    }
}

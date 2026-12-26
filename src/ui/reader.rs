//! The transcript viewer: one session as scrollable, foldable blocks.

use std::collections::HashSet;
use std::path::PathBuf;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use regex::Regex;

use super::markdown;
use super::text::{fill, plain, row, span, wrap};
use crate::theme::Palette;
use crate::transcript::{Block, Change, Kind, PromptKind, Tool, Transcript};
use crate::util;

/// Lines of output shown before a block is opened.
const PEEK: usize = 3;
const DIFF_PEEK: usize = 12;
/// Even opened, one block shows at most this many lines.
const MOST: usize = 3000;

#[derive(Default)]
pub struct Reader {
    pub path: PathBuf,
    pub title: String,
    pub transcript: Option<Transcript>,
    pub error: Option<String>,
    pub subagent: bool,

    open: HashSet<usize>,
    pub open_all: bool,
    pub hide_thinking: bool,

    pub lines: Vec<Line<'static>>,
    owner: Vec<usize>,
    pub cursor: usize,
    pub top: usize,
    pub height: usize,
    built: Option<(usize, usize)>,

    pub query: Option<Regex>,
    pub matches: Vec<usize>,
    /// Where to put the cursor once the file is read: a record and its line.
    pub goto: Option<(String, usize)>,
    /// Or the prompt typed closest to this time.
    pub goto_time: Option<i64>,
    pub follow: bool,
    pub stamp: (u64, i64),
}

impl Reader {
    pub fn new(path: PathBuf, title: String) -> Reader {
        let stamp = stamp(&path);
        Reader { path, title, stamp, ..Reader::default() }
    }

    pub fn set(&mut self, result: std::io::Result<Transcript>) {
        match result {
            Ok(t) => {
                self.transcript = Some(t);
                self.error = None;
            }
            Err(e) => self.error = Some(e.to_string()),
        }
        self.built = None;
    }

    pub fn invalidate(&mut self) {
        self.built = None;
    }

    fn block_of(&self, line: usize) -> Option<usize> {
        self.owner.get(line).copied()
    }

    pub fn block(&self) -> Option<&Block> {
        self.transcript.as_ref()?.blocks.get(self.block_of(self.cursor)?)
    }

    pub fn is_cursor_block(&self, line: usize) -> bool {
        self.block_of(line).is_some() && self.block_of(line) == self.block_of(self.cursor)
    }

    fn first_line(&self, block: usize) -> Option<usize> {
        self.owner.iter().position(|&b| b == block)
    }

    /// Lay the blocks out for a width and theme, keeping the cursor on its block.
    pub fn build(&mut self, p: &Palette, width: usize, theme: usize, height: usize, hold: bool) {
        self.height = height.max(1);
        if self.built == Some((width, theme)) || self.transcript.is_none() {
            self.settle(hold);
            return;
        }
        // A line is found again by its block and its place in it.
        let anchor = |line: usize| self.block_of(line).map(|b| (b, line - self.first_line(b).unwrap_or(line)));
        let (cursor, top) = (anchor(self.cursor), anchor(self.top));
        let screen = self.cursor.saturating_sub(self.top);
        let at_end = self.follow && self.cursor + 1 >= self.lines.len();
        // A view at the end of a session being followed stays at the end.
        let hold = hold && !(at_end && self.top + self.height >= self.lines.len());
        let mut target = self.goto.take().and_then(|(uuid, line)| self.transcript.as_ref()?.block_at(&uuid, line));
        if let Some(ts) = self.goto_time.take() {
            target = self.transcript.as_ref().and_then(|t| {
                t.blocks
                    .iter()
                    .enumerate()
                    .filter(|(_, b)| matches!(b.kind, Kind::Prompt { .. }))
                    .min_by_key(|(_, b)| (b.ts - ts).abs())
                    .map(|(i, _)| i)
            });
        }
        // What a search found may be folded away: open the block it is in.
        if let Some(block) = target
            && self.query.is_some()
            && !self.open_all
        {
            self.open.insert(block);
        }

        let mut lines = Vec::new();
        let mut owner = Vec::new();
        let transcript = self.transcript.as_ref().expect("checked above");
        let mut previous: Option<&Kind> = None;
        for (i, block) in transcript.blocks.iter().enumerate() {
            if self.hide_thinking && matches!(block.kind, Kind::Thinking { .. }) {
                continue;
            }
            // A blank line sets blocks apart; the quiet ones sit together.
            let quiet = |k: &Kind| matches!(k, Kind::Notice { .. } | Kind::Worked(_));
            if previous.is_some_and(|k| !(quiet(k) && quiet(&block.kind))) {
                lines.push(Line::default());
                owner.push(i);
            }
            previous = Some(&block.kind);
            let open = self.open_all != self.open.contains(&i);
            for line in draw(block, open, p, width, transcript.meta.cwd.as_deref()) {
                lines.push(line);
                owner.push(i);
            }
        }
        self.lines = lines;
        self.owner = owner;
        self.built = Some((width, theme));
        self.find_matches();

        if let Some(block) = target {
            if let Some(line) = self.first_line(block) {
                // Past the blank line that sets the block apart, and on to the
                // first match in it.
                let line = if plain(&self.lines[line]).is_empty() { line + 1 } else { line };
                let found = self.matches.iter().copied().find(|&m| m >= line && self.owner[m] == block);
                self.cursor = found.unwrap_or(line);
                self.top = self.cursor.saturating_sub(self.height / 3);
            }
        } else {
            let found = |(block, offset): (usize, usize)| {
                let first = self.first_line(block)?;
                let length = self.owner[first..].iter().take_while(|&&b| b == block).count();
                Some(first + offset.min(length.saturating_sub(1)))
            };
            let (cursor, top) = (cursor.and_then(found), top.and_then(found));
            if at_end {
                self.cursor = self.lines.len().saturating_sub(1);
            } else if let Some(line) = cursor {
                self.cursor = line;
                self.top = line.saturating_sub(screen);
            }
            if hold && let Some(line) = top {
                self.top = line;
            }
        }
        self.settle(hold);
    }

    /// Bring the view to the cursor, unless the mouse left it elsewhere.
    fn settle(&mut self, hold: bool) {
        if hold {
            self.cursor = self.cursor.min(self.lines.len().saturating_sub(1));
            self.top = self.top.min(self.lines.len().saturating_sub(self.height));
        } else {
            self.follow_cursor();
        }
    }

    fn follow_cursor(&mut self) {
        self.cursor = self.cursor.min(self.lines.len().saturating_sub(1));
        let margin = 2.min(self.height / 3);
        if self.cursor < self.top + margin {
            self.top = self.cursor.saturating_sub(margin);
        } else if self.cursor + margin >= self.top + self.height {
            self.top = self.cursor + margin + 1 - self.height;
        }
        self.top = self.top.min(self.lines.len().saturating_sub(self.height));
    }

    pub fn move_by(&mut self, delta: isize) {
        self.cursor = self.cursor.saturating_add_signed(delta).min(self.lines.len().saturating_sub(1));
        self.follow_cursor();
    }

    /// Scroll the view, dragging the cursor along.
    pub fn page(&mut self, delta: isize) {
        self.scroll(delta);
        self.move_by(delta);
    }

    /// Scroll the view and leave the cursor where it is.
    pub fn scroll(&mut self, delta: isize) {
        self.top = self.top.saturating_add_signed(delta).min(self.lines.len().saturating_sub(self.height));
    }

    /// Put the cursor on a line in view, without moving the view.
    pub fn pick(&mut self, line: usize) {
        self.cursor = line.min(self.lines.len().saturating_sub(1));
    }

    pub fn to(&mut self, line: usize) {
        self.cursor = line;
        self.follow_cursor();
    }

    /// The next or previous block satisfying `wanted`.
    fn seek(&mut self, forward: bool, wanted: impl Fn(&Kind) -> bool) {
        let Some(t) = &self.transcript else { return };
        let current = self.block_of(self.cursor).unwrap_or(0);
        let mut found = t.blocks.iter().enumerate().filter(|(_, b)| wanted(&b.kind)).map(|(i, _)| i);
        let target = if forward { found.find(|&i| i > current) } else { found.take_while(|&i| i < current).last() };
        if let Some(line) = target.and_then(|i| self.first_line(i)) {
            let line = if plain(&self.lines[line]).is_empty() { line + 1 } else { line };
            self.cursor = line;
            self.top = line.saturating_sub(2);
            self.follow_cursor();
        }
    }

    pub fn prompt(&mut self, forward: bool) {
        self.seek(forward, |k| matches!(k, Kind::Prompt { .. }));
    }

    pub fn step_block(&mut self, forward: bool) {
        let hide = self.hide_thinking;
        self.seek(forward, |k| !(hide && matches!(k, Kind::Thinking { .. })));
    }

    pub fn toggle(&mut self) {
        let Some(block) = self.block_of(self.cursor) else { return };
        if !self.open.remove(&block) {
            self.open.insert(block);
        }
        // Keep the block's head where it is on screen.
        if let Some(first) = self.first_line(block) {
            self.cursor = self.cursor.min(first + 1);
        }
        self.built = None;
    }

    pub fn set_all(&mut self, open: bool) {
        self.open_all = open;
        self.open.clear();
        self.built = None;
    }

    pub fn toggle_thinking(&mut self) {
        self.hide_thinking = !self.hide_thinking;
        self.built = None;
    }

    pub fn search(&mut self, query: Option<Regex>) {
        self.query = query;
        self.find_matches();
        if let Some(&line) = self.matches.iter().find(|&&l| l >= self.cursor).or(self.matches.first()) {
            self.to(line);
        }
    }

    fn find_matches(&mut self) {
        self.matches = match &self.query {
            Some(re) => self.lines.iter().enumerate().filter(|(_, l)| re.is_match(&plain(l))).map(|(i, _)| i).collect(),
            None => vec![],
        };
    }

    pub fn next_match(&mut self, forward: bool) {
        let found = if forward {
            self.matches.iter().find(|&&l| l > self.cursor).or(self.matches.first())
        } else {
            self.matches.iter().rev().find(|&&l| l < self.cursor).or(self.matches.last())
        };
        if let Some(&line) = found {
            self.to(line);
        }
    }

    /// The whole text of the block at the cursor, for copying.
    pub fn yank(&self) -> Option<String> {
        Some(match &self.block()?.kind {
            Kind::Prompt { text, .. }
            | Kind::Reply(text)
            | Kind::Thinking { text, .. }
            | Kind::Notice { text, .. }
            | Kind::Recap(text)
            | Kind::Summary(text) => text.clone(),
            Kind::Worked(ms) => util::duration(*ms),
            Kind::Tool(tool) => {
                let input = tool.input["command"]
                    .as_str()
                    .map(str::to_string)
                    .unwrap_or_else(|| serde_json::to_string_pretty(&tool.input).unwrap_or_default());
                match tool.whole_output() {
                    Some(out) => format!("{input}\n\n{out}"),
                    None => input,
                }
            }
        })
    }

    /// The subagent transcript of the call at the cursor.
    pub fn agent(&self) -> Option<(PathBuf, String)> {
        match &self.block()?.kind {
            Kind::Tool(tool) => Some((tool.agent.clone()?, tool.summary.clone())),
            _ => None,
        }
    }
}

pub fn stamp(path: &std::path::Path) -> (u64, i64) {
    std::fs::metadata(path).map(|m| (m.len(), util::mtime_ms(&m))).unwrap_or_default()
}

fn more(hidden: usize, open: bool, p: &Palette, indent: &str) -> Line<'static> {
    let hint = if open { "not shown: e opens the file" } else { "enter to open" };
    Line::from(span(format!("{indent}… +{hidden} lines ({hint})"), Style::default().fg(p.faint)))
}

fn printed(text: &str, open: bool, p: &Palette, width: usize, color: ratatui::style::Color) -> Vec<Line<'static>> {
    let text = util::sanitize(text.trim_end());
    let total = text.lines().count();
    let limit = if open { MOST } else { PEEK };
    let mut out = Vec::new();
    let style = Style::default().fg(color);
    for (i, line) in text.lines().take(limit).enumerate() {
        let lead = if i == 0 { "  ⎿  " } else { "     " };
        let first = [span(lead, Style::default().fg(p.faint))];
        let rest = [Span::raw("     ")];
        if open {
            out.extend(wrap(&[span(line, style)], width, &first, &rest, true));
        } else {
            let shown = util::fit(line, width.saturating_sub(6));
            out.push(Line::from(vec![first[0].clone(), span(shown, style)]));
        }
        if out.len() >= MOST {
            break;
        }
    }
    if total > limit {
        out.push(more(total - limit, open, p, "     "));
    }
    out
}

fn diff(tool: &Tool, open: bool, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let limit = if open { MOST } else { DIFF_PEEK };
    let digits = tool.diff.iter().filter_map(|l| l.number).max().unwrap_or(1).to_string().len().max(3);
    let mut out = Vec::new();
    for line in tool.diff.iter().take(limit) {
        let (sign, style) = match line.change {
            Change::Added => ("+", Style::default().fg(p.added).bg(p.added_bg)),
            Change::Removed => ("-", Style::default().fg(p.removed).bg(p.removed_bg)),
            Change::Context => (" ", Style::default().fg(p.dim)),
            Change::Gap => {
                out.push(Line::from(span(format!("     {:>digits$}", "⋯"), Style::default().fg(p.faint))));
                continue;
            }
        };
        let number = line.number.map(|n| n.to_string()).unwrap_or_default();
        let first = [
            Span::raw("     "),
            span(format!("{number:>digits$} "), Style::default().fg(p.faint)),
            span(format!("{sign} "), style),
        ];
        let rest = [Span::raw("     "), Span::raw(" ".repeat(digits + 1)), span("  ", style)];
        for wrapped in wrap(&[span(util::sanitize(&line.text), style)], width, &first, &rest, true) {
            out.push(fill(wrapped, width, Style { bg: style.bg, ..Style::default() }));
        }
    }
    // The fill above paints the indent too; take it back off.
    for line in &mut out {
        if let Some(first) = line.spans.first_mut()
            && first.content == "     "
        {
            first.style.bg = None;
        }
    }
    if tool.diff.len() > limit {
        out.push(more(tool.diff.len() - limit, open, p, "     "));
    }
    out
}

fn draw_tool(tool: &Tool, open: bool, p: &Palette, width: usize, cwd: Option<&str>) -> Vec<Line<'static>> {
    let dot = if tool.is_error { p.removed } else { p.accent2 };
    let summary = match cwd.filter(|c| !c.is_empty()) {
        Some(cwd) => tool.summary.replace(&format!("{cwd}/"), ""),
        None => tool.summary.clone(),
    };
    let mut head = vec![
        span("● ", Style::default().fg(dot)),
        span(util::sanitize(&tool.name), Style::default().fg(p.accent2).add_modifier(Modifier::BOLD)),
        span(format!("({summary})"), Style::default().fg(p.dim)),
    ];
    let (added, removed) = tool.added_removed();
    if added + removed > 0 {
        head.push(span(format!("  +{added}"), Style::default().fg(p.added)));
        head.push(span(format!(" −{removed}"), Style::default().fg(p.removed)));
    }
    if tool.agent.is_some() {
        head.push(span("  ↳ l: subagent", Style::default().fg(p.accent3)));
    }
    let mut out =
        if open { wrap(&head, width, &[], &[Span::raw("  ")], false) } else { vec![row(head, vec![], width)] };

    if open {
        let input = match tool.name.as_str() {
            "Bash" | "PowerShell" => tool.input["command"].as_str().map(|c| (c.to_string(), "sh")),
            "Read" | "Write" | "Edit" | "MultiEdit" => None,
            "Agent" | "Task" => tool.input["prompt"].as_str().map(|c| (c.to_string(), "text")),
            _ => serde_json::to_string_pretty(&tool.input).ok().filter(|s| s.len() > 2).map(|s| (s, "json")),
        };
        if let Some((input, lang)) = input {
            let lines = markdown::code_block(&input, lang, p, width, &[Span::raw("     ")]);
            let hidden = lines.len().saturating_sub(MOST);
            out.extend(lines.into_iter().take(MOST));
            if hidden > 0 {
                out.push(more(hidden, true, p, "     "));
            }
        }
    }

    if !tool.diff.is_empty() {
        out.extend(diff(tool, open, p, width));
    } else if let Some(output) = &tool.output {
        if tool.name == "Read" && !open && !tool.is_error {
            let note = format!("  ⎿  Read {} lines", output.lines().count());
            out.push(Line::from(span(note, Style::default().fg(p.faint))));
        } else {
            let color = if tool.is_error { p.removed } else { p.dim };
            let whole = if open { tool.whole_output() } else { None };
            out.extend(printed(whole.as_deref().unwrap_or(output), open, p, width, color));
        }
    }
    for image in &tool.images {
        let note = format!("  ⎿  🖼 {} · {}", image.media_type, util::size(image.data.len() as u64 * 3 / 4));
        out.push(Line::from(span(note, Style::default().fg(p.accent3))));
    }
    out
}

fn draw(block: &Block, open: bool, p: &Palette, width: usize, cwd: Option<&str>) -> Vec<Line<'static>> {
    let faint = Style::default().fg(p.faint);
    match &block.kind {
        Kind::Prompt { kind, text, images, output } => {
            let (icon, color) = match kind {
                PromptKind::Typed => ("❯ ", p.accent),
                PromptKind::Command => ("❯ ", p.accent2),
                PromptKind::Shell => ("! ", p.accent3),
            };
            let tint = Style::default().bg(p.panel);
            let marker = Style::default().fg(color).add_modifier(Modifier::BOLD);
            let body = Style::default().fg(if *kind == PromptKind::Typed { p.fg } else { color });
            let time = util::local(block.ts).map(|t| t.strftime("%b %-d %H:%M").to_string()).unwrap_or_default();
            let mut lines = vec![row(
                vec![span(icon, marker), span(if *kind == PromptKind::Typed { "you" } else { "ran" }, faint)],
                vec![span(time, faint), Span::raw(" ")],
                width,
            )];
            let limit = if open { MOST } else { 40 };
            let pad = [span("▏ ", Style::default().fg(color))];
            let wrapped = if text.is_empty() {
                vec![]
            } else {
                wrap(&[span(util::sanitize(text), body)], width.saturating_sub(1), &pad, &pad, false)
            };
            let hidden = wrapped.len().saturating_sub(limit);
            lines.extend(wrapped.into_iter().take(limit));
            if hidden > 0 {
                lines.push(more(hidden, open, p, "▏ "));
            }
            for image in images {
                let note = format!("▏ 🖼 {} · {}", image.media_type, util::size(image.data.len() as u64 * 3 / 4));
                lines.push(Line::from(span(note, Style::default().fg(p.accent3))));
            }
            let mut lines: Vec<Line> = lines.into_iter().map(|l| fill(l, width, tint)).collect();
            if let Some(output) = output {
                lines.extend(printed(output, open, p, width, p.dim));
            }
            lines
        }
        Kind::Reply(text) => {
            let mut lines = markdown::render(text, p, width, 2);
            if let Some(first) = lines.first_mut()
                && !first.spans.is_empty()
                && first.spans[0].content.starts_with("  ")
            {
                let rest = first.spans[0].content[2..].to_string();
                first.spans[0] = Span::raw(rest);
                first.spans.insert(0, span("● ", Style::default().fg(p.accent)));
            }
            lines
        }
        Kind::Thinking { text, ms } => {
            let style = Style::default().fg(p.thinking).add_modifier(Modifier::ITALIC);
            let mut label = String::from("✻ ");
            label.push_str(&if *ms > 0 { format!("Thought for {}", util::duration(*ms)) } else { "Thinking".into() });
            if !open {
                label.push_str(&format!(" · {}", util::one_line(text, 200)));
                return vec![row(vec![span(label, style)], vec![], width)];
            }
            let mut lines = vec![Line::from(span(label, style))];
            let pad = [Span::raw("  ")];
            lines.extend(wrap(&[span(util::sanitize(text), style)], width, &pad, &pad, false));
            lines
        }
        Kind::Tool(tool) => draw_tool(tool, open, p, width, cwd),
        Kind::Notice { text, error } => {
            let style = if *error { Style::default().fg(p.removed) } else { faint };
            let limit = if open { MOST } else { 3 };
            let wrapped =
                wrap(&[span(util::sanitize(text), style)], width, &[span("∷ ", style)], &[Span::raw("  ")], false);
            let hidden = wrapped.len().saturating_sub(limit);
            let mut lines: Vec<Line> = wrapped.into_iter().take(limit).collect();
            if hidden > 0 {
                lines.push(more(hidden, open, p, "  "));
            }
            lines
        }
        Kind::Recap(text) => {
            let style = Style::default().fg(p.dim).add_modifier(Modifier::ITALIC);
            wrap(&[span(util::sanitize(text), style)], width, &[span("※ ", style)], &[Span::raw("  ")], false)
        }
        Kind::Worked(ms) => vec![Line::from(span(format!("✻ Worked for {}", util::duration(*ms)), faint))],
        Kind::Summary(text) => {
            let head = Line::from(span(
                if open {
                    "∷ summary of the conversation before compaction"
                } else {
                    "∷ summary before compaction (enter to read)"
                },
                Style::default().fg(p.accent3),
            ));
            let mut lines = vec![head];
            if open {
                lines.extend(markdown::render(text, p, width, 2));
            }
            lines
        }
    }
}

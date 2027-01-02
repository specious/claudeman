//! The help: every key and command, in sections, side by side where there is
//! room.

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::draw::popup_box;
use super::text::{span, spans_width};
use super::{App, Popup};
use crate::theme::Palette;
use crate::util;

type Section = (&'static str, &'static [(&'static str, &'static str)]);

const SECTIONS: &[Section] = &[
    (
        "moving",
        &[
            ("j k ↓ ↑", "up and down"),
            ("h l ← →", "out and in: panes, folders"),
            ("gg G", "top, bottom"),
            ("^d ^u ^f ^b", "half page, page"),
            ("1–9 tab", "switch view"),
            ("↵", "open"),
            ("q esc", "back, quit"),
        ],
    ),
    (
        "finding",
        &[
            ("/", "filter (files: anywhere), or find"),
            ("n N", "next, previous match"),
            ("S", "search every session and memory (regex)"),
            ("/file:name", "sessions that changed a file"),
            ("/commit:x", "the session that made a commit"),
            ("/ended:x", "question, interrupted, cutoff, error"),
            ("s r", "sort, reverse"),
        ],
    ),
    (
        "doing",
        &[
            ("e", "edit in $EDITOR (transcripts read-only)"),
            ("x", "export a session to HTML"),
            ("d", "delete, after asking"),
            ("u", "undo a delete"),
            ("space", "mark sessions"),
            ("c", "resume in claude"),
            ("y", "copy path, block or prompt"),
            ("Y", "copy text, reply or resume command"),
            ("w", "write a file, block or prompt elsewhere"),
            ("K", "keep a session from Claude's cleanup"),
            ("o O", "reveal in file manager, open"),
            ("M", "show secrets"),
            ("R", "reload"),
        ],
    ),
    (
        "worktrees",
        &[
            ("⎇", "a git worktree, under its repository"),
            ("za", "fold or unfold a repository's worktrees"),
            ("zM zR", "fold all, unfold all"),
        ],
    ),
    (
        "cleanup",
        &[
            ("↵ l", "look through a category"),
            ("d", "delete it, or what is marked in it"),
            ("a", "change what counts as old"),
            ("A", "turn Claude Code's own cleanup off"),
            ("u", "bring back a kept session"),
        ],
    ),
    (
        "in a session",
        &[
            ("{ }", "previous, next prompt"),
            ("J K", "next, previous block"),
            ("↵ za", "open or fold a block"),
            ("a zR zM", "open or fold everything"),
            ("T", "show or hide thinking"),
            ("l", "into a subagent"),
            ("F", "follow a running session"),
        ],
    ),
    ("looks", &[("t", "choose a theme"), ("[ ]", "previous, next theme"), ("< > =", "narrow, widen, reset the pane")]),
    (
        "mouse",
        &[
            ("click", "select; twice to open or fold"),
            ("underlined", "click to copy"),
            ("drag", "select text and copy it"),
            ("border", "drag to resize; twice to reset"),
            ("wheel", "scroll, leaving the selection"),
        ],
    ),
    (
        "commands",
        &[
            (":help topic", "this, at cleanup, mouse, …"),
            (":about", "what claudeman is"),
            (":version", "which one this is"),
            (":theme nord", "choose a theme"),
            (":grep text", "search everything, as S does"),
            (":file x", "sessions that changed a file"),
            (":commit x", "the session that made a commit"),
            (":ended x", "sessions by how they stopped"),
            (":export", "the selected session"),
            (":keep :delete", "the selected sessions"),
            (":reply above", "last reply over the prompts, or below"),
            (":worktrees apart", "each on its own, or grouped"),
            (":mouse off", "hand the mouse back, or on"),
            (":reload", "read the disk again"),
            (":stats", "go to a view by its name"),
            (":q", "quit"),
        ],
    ),
];

/// The section a word asks for, by the start of a word of its name.
fn section(word: &str) -> Option<usize> {
    let word = word.to_lowercase();
    SECTIONS.iter().position(|(name, _)| name.split(' ').any(|part| part.starts_with(&word)))
}

/// A section's heading and rows, with the space after it.
fn height(index: usize) -> usize {
    SECTIONS[index].1.len() + 3
}

fn lines(index: usize, wanted: bool, p: &Palette) -> Vec<Line<'static>> {
    let (name, rows) = SECTIONS[index];
    let keys = rows.iter().map(|(keys, _)| util::width(keys) + 2).max().unwrap_or(0).max(13);
    let heading = Style::default().fg(p.accent2).add_modifier(Modifier::BOLD);
    // The one asked for stands out, scrolled to or not.
    let heading = if wanted { Style::default().fg(p.bg).bg(p.accent2).add_modifier(Modifier::BOLD) } else { heading };
    let mut out = vec![Line::from(span(name.to_uppercase(), heading)), Line::default()];
    out.extend(rows.iter().map(|(key, what)| {
        let pad = " ".repeat(keys.saturating_sub(util::width(key)));
        Line::from(vec![
            Span::raw("  "),
            span(format!("{key}{pad}"), Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
            span((*what).to_string(), Style::default().fg(p.dim)),
        ])
    }));
    out.push(Line::default());
    out
}

/// Draw the help, and say how far down it is.
pub(super) fn draw(app: &mut App, buf: &mut Buffer, body: Rect, scroll: usize, topic: Option<usize>) -> usize {
    let p = app.palette;
    let all = SECTIONS.len();
    // Where two columns would be nearest to one another's height.
    let tallest = |at: usize| (0..at).map(height).sum::<usize>().max((at..all).map(height).sum());
    let split = (1..all).min_by_key(|&at| tallest(at)).unwrap_or(all);
    let column = |range: std::ops::Range<usize>| -> Vec<Line<'static>> {
        range.flat_map(|i| lines(i, topic == Some(i), &p)).collect()
    };
    let wide = |lines: &[Line]| lines.iter().map(|line| spans_width(&line.spans)).max().unwrap_or(0) as u16;

    // Side by side only where neither has to be cut: else one after another.
    let mut columns = vec![0..split, split..all];
    let mut shown: Vec<Vec<Line>> = columns.iter().cloned().map(column).collect();
    // The border and a space inside it, each side, and the gap between.
    let mut width = wide(&shown[0]) + wide(&shown[1]) + 7;
    if width > body.width {
        columns = std::iter::once(0..all).collect();
        shown = columns.iter().cloned().map(column).collect();
        width = wide(&shown[0]) + 4;
    }

    let rows = shown.iter().map(Vec::len).max().unwrap_or(0) + 1;
    let title = if rows + 2 <= body.height as usize { "help" } else { "help · j/k scroll" };
    let inner = popup_box(app, buf, body, width, rows as u16 + 2, title, p.accent);

    let visible = inner.height as usize;
    app.page = visible;
    // To the section asked for, once.
    let wanted = topic.map(|at| {
        let from = columns.iter().find(|range| range.contains(&at)).map_or(0, |range| range.start);
        (from..at).map(height).sum()
    });
    let scroll = wanted.unwrap_or(scroll).min(rows.saturating_sub(visible));

    let mut x = inner.x;
    for column in &shown {
        let room = wide(column).min(inner.right().saturating_sub(x));
        for (i, line) in column.iter().skip(scroll).take(visible).enumerate() {
            buf.set_line(x, inner.y + i as u16, line, room);
        }
        x += room + 3;
    }
    if let Some(at) = (rows - 1).checked_sub(scroll).filter(|&at| at < visible) {
        let footer = format!("claudeman {}", env!("CARGO_PKG_VERSION"));
        buf.set_string(inner.x, inner.y + at as u16, footer, Style::default().fg(p.faint));
    }
    app.areas.push(inner);
    scroll
}

impl App {
    /// `?`, and `:help` with a topic or without.
    pub(super) fn help(&mut self, topic: &str) {
        let wanted = (!topic.is_empty()).then(|| section(topic));
        if wanted == Some(None) {
            let names: Vec<&str> = SECTIONS.iter().map(|(name, _)| *name).collect();
            return self.fail(format!("no help for {topic}; there is: {}", names.join(", ")));
        }
        self.popup = Some(Popup::Help { scroll: 0, topic: wanted.flatten() });
    }

    /// Move about in the help. Any other key closes it.
    pub(super) fn help_key(&mut self, key: KeyEvent, scroll: usize) {
        let scroll = match key.code {
            KeyCode::Char('j') | KeyCode::Down => scroll + 1,
            KeyCode::Char('k') | KeyCode::Up => scroll.saturating_sub(1),
            KeyCode::Char(' ') => scroll + self.page,
            KeyCode::Char('g') | KeyCode::Home => 0,
            // Drawing it puts this back within what there is.
            KeyCode::Char('G') | KeyCode::End => usize::MAX / 2,
            _ => match self.paging(key, self.page) {
                Some(delta) => scroll.saturating_add_signed(delta),
                None => return,
            },
        };
        self.popup = Some(Popup::Help { scroll, topic: None });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_topic_is_found_by_the_start_of_a_word() {
        assert_eq!(section("clean"), Some(4));
        assert_eq!(section("Session"), Some(5));
        assert_eq!(section("work"), Some(3));
        assert_eq!(section("weather"), None);
    }
}

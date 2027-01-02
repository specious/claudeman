//! What claudeman says about itself.

use std::collections::HashSet;

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};

use super::App;
use super::draw::{copies, popup_box};
use super::text::span;
use crate::external;
use crate::util;

const REPOSITORY: &str = env!("CARGO_PKG_REPOSITORY");
const OBSESSION: &str = "https://github.com/specious/obsession";

pub(super) fn draw(app: &mut App, buf: &mut Buffer, body: Rect) {
    let p = app.palette;
    let faint = Style::default().fg(p.faint);
    let link = Style::default().fg(p.fg).add_modifier(Modifier::UNDERLINED);
    let key = |k: &str| span(k.to_string(), Style::default().fg(p.accent).add_modifier(Modifier::BOLD));
    let dim = |t: &str| span(t.to_string(), Style::default().fg(p.dim));
    let field = |name: &str, value: Span<'static>| Line::from(vec![span(format!("{name:<10}"), faint), value]);

    let dirs: Vec<String> = app.env.claude_dirs.iter().map(|d| util::tilde(d, &app.env.home)).collect();
    let size: u64 = app.env.claude_dirs.iter().filter_map(|d| app.sizes.get(d)).sum();
    let mut holding = util::plural(app.sessions.len() as u64, "session", "sessions");
    if size > 0 {
        holding += &format!(" · {}", util::size(size));
    }
    // A long path keeps its end, which says more.
    let reading = util::fit_left(&dirs.join(", "), 54);
    let lines = [
        Line::default(),
        Line::from(vec![
            span("◆ ", Style::default().fg(p.accent2)),
            span("claude", Style::default().fg(p.fg).add_modifier(Modifier::BOLD)),
            span("man ", Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
            span(env!("CARGO_PKG_VERSION"), faint),
        ]),
        Line::default(),
        Line::from(span(env!("CARGO_PKG_DESCRIPTION"), Style::default().fg(p.fg))),
        Line::default(),
        field("source", span(REPOSITORY, link)),
        field("license", span(env!("CARGO_PKG_LICENSE"), Style::default().fg(p.fg))),
        field("sibling", span(OBSESSION, link)),
        field("", dim("a session viewer that runs in the browser")),
        field("reading", span(reading, Style::default().fg(p.fg))),
        field("", dim(&holding)),
        Line::default(),
        Line::from(vec![
            key("o"),
            dim(" open the source   "),
            key("y"),
            dim(" copy its address   "),
            key("esc"),
            dim(" close"),
        ]),
    ];
    let inner = popup_box(app, buf, body, 68, lines.len() as u16 + 2, "about", p.accent);
    for (i, line) in lines.iter().take(inner.height as usize).enumerate() {
        buf.set_line(inner.x, inner.y + i as u16, line, inner.width);
    }
    app.areas.push(inner);
    for (row, url) in [(5, REPOSITORY), (7, OBSESSION)] {
        if row < inner.height {
            let width = (util::width(url) as u16).min(inner.width.saturating_sub(10));
            let area = Rect { x: inner.x + 10, y: inner.y + row, width, height: 1 };
            copies(app, area, url.to_string());
        }
    }
}

/// Midnight today, here.
fn midnight() -> i64 {
    let now = jiff::ZonedDateTime::now();
    now.start_of_day().map_or(0, |start| start.timestamp().as_millisecond())
}

/// A cloud, and the sun behind it: each line's sun, then its cloud.
const SKY: [(&str, &str); 5] =
    [("    \\  |  /", ""), ("      .-.", ""), ("  -- (   ", ".--."), ("      `-", "(    )."), ("       ", "(___(__)")];

pub(super) fn weather(app: &mut App, buf: &mut Buffer, body: Rect) {
    let p = app.palette;
    let since = midnight();
    let mut seen = HashSet::new();
    let (mut today, mut read, mut compacted) = (0, 0_u64, 0_u64);
    for summary in app.sessions.iter().filter_map(|s| s.summary.as_ref()) {
        read += 1;
        compacted += u64::from(summary.compactions > 0);
        // A forked session repeats its parent's replies.
        today +=
            summary.replies.iter().filter(|r| r.ts >= since && seen.insert(r.key)).map(|r| r.usage.output).sum::<u64>();
    }
    let cover = match app.live.len() {
        0 => "no sessions running".to_string(),
        n => format!("{} running", util::plural(n as u64, "session", "sessions")),
    };
    let rainfall = match today {
        0 => "dry so far today".to_string(),
        n => format!("{} tokens out today", util::count(n)),
    };
    let compaction = match (compacted * 100 + read / 2).checked_div(read) {
        Some(chance) => format!("{chance}% chance"),
        None => "too early to say".to_string(),
    };
    let headline = Style::default().fg(p.accent).add_modifier(Modifier::BOLD);
    let mut reading = vec![Line::from(span("The weather is partly claudy today", headline)), Line::default()];
    let figures = [("claud cover", cover), ("rainfall", rainfall), ("compaction", compaction)];
    reading.extend(figures.map(|(name, value)| {
        Line::from(vec![
            span(format!("{name:<13}"), Style::default().fg(p.faint)),
            span(value, Style::default().fg(p.fg)),
        ])
    }));

    let inner = popup_box(app, buf, body, 64, SKY.len() as u16 + 4, "weather", p.accent3);
    // The words matter more than the sky does.
    let art = if inner.width >= 56 { 20 } else { 0 };
    for (i, line) in reading.iter().enumerate() {
        let y = inner.y + 1 + i as u16;
        if y < inner.bottom() {
            buf.set_line(inner.x + art, y, line, inner.width.saturating_sub(art));
        }
    }
    if art > 0 {
        for (i, (sun, cloud)) in SKY.iter().enumerate() {
            let y = inner.y + 1 + i as u16;
            if y < inner.bottom() {
                let line = Line::from(vec![
                    span(*sun, Style::default().fg(p.accent3).add_modifier(Modifier::BOLD)),
                    span(*cloud, Style::default().fg(p.dim)),
                ]);
                buf.set_line(inner.x, y, &line, art);
            }
        }
    }
    app.areas.push(inner);
}

impl App {
    /// What `:version` answers, with the Claude Code whose files were read last.
    pub(super) fn version_line(&self) -> String {
        let mut line =
            format!("claudeman {} · {} {}", env!("CARGO_PKG_VERSION"), std::env::consts::OS, std::env::consts::ARCH);
        let newest = self
            .sessions
            .iter()
            .filter_map(|s| s.summary.as_ref())
            .filter_map(|x| Some((x.ended, x.version.as_deref()?)))
            .max_by_key(|&(ended, _)| ended);
        if let Some((_, version)) = newest {
            line += &format!(" · newest session by Claude Code {version}");
        }
        line
    }

    /// In the about box. Any other key closes it.
    pub(super) fn about_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('o') | KeyCode::Enter => {
                if let Err(e) = external::browse(REPOSITORY) {
                    self.fail(e.to_string());
                }
            }
            KeyCode::Char('y') => self.yank(Some(REPOSITORY.to_string())),
            _ => {}
        }
    }
}

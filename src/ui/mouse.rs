//! What the pointer does: choosing and scrolling, selecting text to copy,
//! copying a value with a click, and moving the borders between panes.

use std::time::{Duration, Instant};

use ratatui::buffer::Buffer;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::{Position, Rect};
use ratatui::style::Style;

use super::{App, Click};
use crate::util;

/// A button that is down, or the selection one left behind.
#[derive(Clone)]
pub enum Drag {
    Text {
        /// What the text being selected is in: a selection does not stray into
        /// the pane beside it.
        area: Rect,
        from: Position,
        to: Position,
        moved: bool,
        /// What letting go without having moved copies.
        value: Option<String>,
        /// Let go, and the text not yet taken from the screen.
        let_go: bool,
    },
    Border {
        left: usize,
    },
}

/// The nearest cell of `area` to `at`.
fn within(area: Rect, at: Position) -> Position {
    Position::new(
        at.x.clamp(area.x, area.right().saturating_sub(1)),
        at.y.clamp(area.y, area.bottom().saturating_sub(1)),
    )
}

/// The columns a selection covers on row `y`, running as reading does.
fn covered(area: Rect, a: Position, b: Position, y: u16) -> Option<(u16, u16)> {
    let (start, end) = if (a.y, a.x) <= (b.y, b.x) { (a, b) } else { (b, a) };
    (y >= start.y && y <= end.y).then(|| {
        let from = if y == start.y { start.x } else { area.x };
        let to = if y == end.y { end.x } else { area.right().saturating_sub(1) };
        (from, to)
    })
}

/// The text of a selection, without the padding of the screen: the bar beside a
/// prompt, spaces at line ends, and the indent that all its lines share.
pub fn selected(buf: &Buffer, area: Rect, a: Position, b: Position) -> String {
    let area = area.intersection(buf.area);
    // The cells of a row from one column to another, without the bar.
    let read = |y: u16, from: u16, to: u16| {
        let mut line = String::new();
        let mut x = area.x;
        while x <= to && x < area.right() {
            let symbol = buf[(x, y)].symbol();
            if x >= from {
                line.push_str(symbol);
            }
            // A wide character's second cell is not a space of its own.
            x += util::width(symbol).max(1) as u16;
        }
        if from == area.x
            && let Some(rest) = line.strip_prefix("▏ ")
        {
            line = rest.to_string();
        }
        line.trim_end().to_string()
    };
    // Each line, and whether it was taken from the left edge.
    let mut lines: Vec<(String, bool)> = Vec::new();
    let mut indent = usize::MAX;
    for y in area.y..area.bottom() {
        let Some((from, to)) = covered(area, a, b, y) else { continue };
        // Judged by whole rows, though a selection may start part way along one.
        let row = read(y, area.x, area.right().saturating_sub(1));
        if !row.is_empty() {
            indent = indent.min(row.len() - row.trim_start_matches(' ').len());
        }
        lines.push((read(y, from, to), from == area.x));
    }
    let text: Vec<&str> = lines
        .iter()
        .map(|(line, whole)| {
            let spaces = line.len() - line.trim_start_matches(' ').len();
            if *whole { &line[spaces.min(indent)..] } else { line.as_str() }
        })
        .collect();
    text.join("\n").trim_matches('\n').to_string()
}

pub fn paint(buf: &mut Buffer, area: Rect, a: Position, b: Position, style: Style) {
    let area = area.intersection(buf.area);
    for y in area.y..area.bottom() {
        let Some((from, to)) = covered(area, a, b, y) else { continue };
        for x in from..=to.min(area.right().saturating_sub(1)) {
            buf[(x, y)].set_style(style);
        }
    }
}

impl App {
    /// Says whether the screen may have changed.
    pub(super) fn on_mouse(&mut self, mouse: MouseEvent) -> bool {
        let at = Position::new(mouse.column, mouse.row);
        match mouse.kind {
            MouseEventKind::ScrollDown | MouseEventKind::ScrollUp => {
                self.acted(true);
                self.drag = None;
                let delta = if mouse.kind == MouseEventKind::ScrollDown { 3 } else { -3 };
                let pane = self.under(at).iter().find_map(|c| match c {
                    Click::Pane(p) => Some(*p),
                    _ => None,
                });
                self.wheel(delta, pane);
                true
            }
            MouseEventKind::Down(MouseButton::Left) => {
                self.acted(true);
                self.press(at);
                true
            }
            MouseEventKind::Drag(MouseButton::Left) => self.dragged(at),
            MouseEventKind::Up(MouseButton::Left) => self.let_go(),
            // The pointer only passing over is nothing done.
            _ => false,
        }
    }

    fn under(&self, at: Position) -> Vec<Click> {
        self.hits.iter().filter(|(r, _)| r.contains(at)).map(|(_, c)| *c).collect()
    }

    fn press(&mut self, at: Position) {
        self.drag = None;
        let under = self.under(at);
        // With a popup up, the pointer only selects its text and copies from it.
        let click = match self.popup {
            Some(_) => under.iter().find(|c| matches!(c, Click::Copy(_))).copied(),
            None => under
                .iter()
                .find(|c| matches!(c, Click::Border(_)))
                .or_else(|| under.iter().rev().find(|c| !matches!(c, Click::Pane(_))))
                .or(under.first())
                .copied(),
        };
        let double = click.is_some_and(|click| {
            self.last_click.is_some_and(|(when, last)| last == click && when.elapsed() < Duration::from_millis(400))
        });
        self.last_click = click.map(|c| (Instant::now(), c));

        if let Some(Click::Border(left)) = click {
            if double {
                self.reset_widths();
            } else {
                self.drag = Some(Drag::Border { left });
            }
            return;
        }
        if let Some(&area) = self.areas.iter().rev().find(|a| a.contains(at)) {
            let value = match click {
                Some(Click::Copy(i)) => self.copyables.get(i).cloned(),
                _ => None,
            };
            self.drag = Some(Drag::Text { area, from: at, to: at, moved: false, value, let_go: false });
        }
        match click {
            None | Some(Click::Border(_)) => {}
            Some(Click::Tab(view)) => self.goto(view),
            Some(Click::Fold(project)) => {
                self.pane = 0;
                self.toggle_fold(project);
                self.drag = None;
            }
            Some(Click::Pane(p)) => self.pane = p,
            Some(Click::Copy(_)) => {
                // Also a click on the pane it is in.
                if let Some(Click::Pane(p)) = under.iter().find(|c| matches!(c, Click::Pane(_))) {
                    self.pane = *p;
                }
            }
            Some(Click::Row(p, item)) => self.pick(p, item, double),
        }
    }

    /// A row was clicked, and twice over opens or folds it.
    fn pick(&mut self, pane: usize, item: usize, double: bool) {
        if !self.readers.is_empty() {
            if let Some(r) = self.readers.last_mut() {
                r.pick(item);
                if double {
                    r.toggle();
                }
            }
        } else if let Some(s) = &mut self.search {
            s.list.pos = item;
            if double {
                self.open_hit();
                self.drag = None;
            }
        } else {
            self.pane = pane;
            let (list, len) = self.active();
            let changed = list.pos != item;
            list.pos = item.min(len.saturating_sub(1));
            if changed {
                self.preview_scroll = 0;
                self.changed_group();
            }
            if double {
                self.open_selected();
                self.drag = None;
            }
        }
    }

    fn dragged(&mut self, pointer: Position) -> bool {
        match &mut self.drag {
            Some(Drag::Border { left }) => {
                let left = *left;
                // Taking hold again straight after is not a double click.
                self.last_click = None;
                self.move_border(left, pointer.x);
                true
            }
            Some(Drag::Text { area, from, to, moved, .. }) => {
                let at = within(*area, pointer);
                if at == *to {
                    return false;
                }
                *to = at;
                *moved |= at != *from;
                self.last_click = None;
                true
            }
            None => false,
        }
    }

    fn let_go(&mut self) -> bool {
        match &mut self.drag {
            Some(Drag::Border { .. }) => {
                self.drag = None;
                self.save_config();
                true
            }
            // The next frame takes the text, and leaves the selection showing.
            Some(Drag::Text { moved: true, let_go, .. }) => {
                *let_go = true;
                true
            }
            Some(Drag::Text { value, .. }) => {
                let value = value.take();
                self.drag = None;
                let clicked = value.is_some();
                if clicked {
                    self.yank(value);
                }
                clicked
            }
            None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_selection_leaves_the_padding_behind() {
        let area = Rect { x: 2, y: 0, width: 16, height: 4 };
        let mut buf = Buffer::empty(Rect { x: 0, y: 0, width: 20, height: 4 });
        for (y, line) in ["│ ▏ fn main() {", "│ ▏     run();", "│ ▏ }", "│ 漢字 wide"].iter().enumerate()
        {
            buf.set_string(0, y as u16, line, Style::default());
        }
        let all = selected(&buf, area, Position::new(2, 0), Position::new(17, 2));
        assert_eq!(all, "fn main() {\n    run();\n}");
        // Backwards, and from part way along a line.
        let part = selected(&buf, area, Position::new(10, 1), Position::new(7, 0));
        assert_eq!(part, "main() {\n    run");
        assert_eq!(selected(&buf, area, Position::new(2, 3), Position::new(17, 3)), "漢字 wide");
    }
}

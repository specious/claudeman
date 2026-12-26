//! Laying styled text out in a number of terminal columns.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthChar;

use crate::util;

pub fn span(text: impl Into<String>, style: Style) -> Span<'static> {
    Span::styled(text.into(), style)
}

pub fn spans_width(spans: &[Span]) -> usize {
    spans.iter().map(|s| util::width(&s.content)).sum()
}

fn rebuild(chars: &[(char, Style)], prefix: &[Span<'static>]) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = prefix.to_vec();
    let mut run = String::new();
    let mut style = Style::default();
    for &(c, s) in chars {
        if s != style && !run.is_empty() {
            spans.push(Span::styled(std::mem::take(&mut run), style));
        }
        style = s;
        run.push(c);
    }
    if !run.is_empty() {
        spans.push(Span::styled(run, style));
    }
    Line::from(spans)
}

/// Wrap spans, breaking at spaces unless `hard`. `first` leads the first line
/// and `rest` the ones after it.
pub fn wrap(
    spans: &[Span<'static>],
    width: usize,
    first: &[Span<'static>],
    rest: &[Span<'static>],
    hard: bool,
) -> Vec<Line<'static>> {
    let chars: Vec<(char, Style)> = spans.iter().flat_map(|s| s.content.chars().map(move |c| (c, s.style))).collect();
    let mut out = Vec::new();
    for paragraph in chars.split(|(c, _)| *c == '\n') {
        let mut at = 0;
        loop {
            let prefix = if out.is_empty() { first } else { rest };
            let room = width.saturating_sub(spans_width(prefix)).max(4);
            let mut used = 0;
            let mut end = at;
            while end < paragraph.len() {
                let w = paragraph[end].0.width().unwrap_or(0);
                if used + w > room {
                    break;
                }
                used += w;
                end += 1;
            }
            if end == paragraph.len() {
                out.push(rebuild(&paragraph[at..], prefix));
                break;
            }
            let space =
                (!hard).then(|| paragraph[at..=end].iter().rposition(|(c, _)| *c == ' ')).flatten().filter(|&i| i > 0);
            let (cut, next) = match space {
                Some(i) => (at + i, at + i + 1),
                None => (end.max(at + 1), end.max(at + 1)),
            };
            out.push(rebuild(&paragraph[at..cut], prefix));
            at = next;
            // Spaces at a break are the break.
            while !hard && at < paragraph.len() && paragraph[at].0 == ' ' {
                at += 1;
            }
            if at >= paragraph.len() {
                break;
            }
        }
    }
    out
}

/// Plain text in one style, wrapped.
pub fn para(text: &str, style: Style, width: usize, indent: usize) -> Vec<Line<'static>> {
    let pad = [Span::raw(" ".repeat(indent))];
    wrap(&[span(util::sanitize(text), style)], width, &pad, &pad, false)
}

/// Fill a line with `style`'s background to the full width.
pub fn fill(mut line: Line<'static>, width: usize, style: Style) -> Line<'static> {
    let used = spans_width(&line.spans);
    if used < width {
        line.spans.push(Span::raw(" ".repeat(width - used)));
    }
    for s in &mut line.spans {
        if s.style.bg.is_none() {
            s.style.bg = style.bg;
        }
    }
    line
}

/// A row with something on the left, cut to fit, and something flush right.
pub fn row(left: Vec<Span<'static>>, right: Vec<Span<'static>>, width: usize) -> Line<'static> {
    let right_width = spans_width(&right);
    let right_width = if right_width + 8 > width { 0 } else { right_width };
    let room = width.saturating_sub(right_width + usize::from(right_width > 0));
    let mut spans = Vec::new();
    let mut used = 0;
    for s in left {
        if used >= room {
            break;
        }
        let w = util::width(&s.content);
        if used + w <= room {
            used += w;
            spans.push(s);
        } else {
            let cut = util::fit(&s.content, room - used);
            used += util::width(&cut);
            spans.push(Span::styled(cut, s.style));
        }
    }
    if right_width > 0 {
        spans.push(Span::raw(" ".repeat(width.saturating_sub(used + right_width))));
        spans.extend(right);
    }
    Line::from(spans)
}

/// The plain text of a line.
pub fn plain(line: &Line) -> String {
    line.spans.iter().map(|s| s.content.as_ref()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(text: &str, width: usize, hard: bool) -> Vec<String> {
        wrap(&[Span::raw(text.to_string())], width, &[], &[], hard).iter().map(plain).collect()
    }

    #[test]
    fn wraps_words_and_breaks_long_ones() {
        assert_eq!(lines("one two three", 7, false), ["one two", "three"]);
        assert_eq!(lines("abcdefghij", 4, false), ["abcd", "efgh", "ij"]);
        assert_eq!(lines("a  b\n\nc", 10, false), ["a  b", "", "c"]);
        assert_eq!(lines("ab cd ef", 4, true), ["ab c", "d ef"]);
    }
}

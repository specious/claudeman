//! Putting the state on screen.

use std::collections::HashMap;

use ratatui::Frame;
use ratatui::buffer::Buffer;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, BorderType, Clear};

use super::mouse::{self, Drag};
use super::text::{row, span, spans_width};
use super::{App, Click, Confirm, EXPORT_FIELDS, ExportForm, List, Mode, Popup, VIEWS, View, layout, pages};
use crate::theme;
use crate::util;

pub fn draw(app: &mut App, frame: &mut Frame) {
    let area = frame.area();
    let p = app.palette;
    app.hits.clear();
    app.areas.clear();
    app.copyables.clear();
    app.shown.clear();
    frame.buffer_mut().set_style(area, Style::default().fg(p.fg).bg(p.bg));
    if area.width < 30 || area.height < 8 {
        frame.buffer_mut().set_string(area.x, area.y, "too small", Style::default());
        return;
    }
    let header = Rect { height: 1, ..area };
    let footer = Rect { y: area.bottom() - 1, height: 1, ..area };
    let body = Rect { y: area.y + 1, height: area.height - 2, ..area };

    draw_header(app, frame.buffer_mut(), header);
    if !app.readers.is_empty() {
        draw_reader(app, frame.buffer_mut(), body);
    } else if app.search.is_some() {
        draw_search(app, frame.buffer_mut(), body);
    } else {
        draw_view(app, frame.buffer_mut(), body);
    }
    if app.popup.is_some() {
        draw_popup(app, frame, body);
    }
    // Before the footer: letting go of a selection leaves a notice there.
    draw_selection(app, frame.buffer_mut());
    draw_footer(app, frame, footer);
}

fn draw_selection(app: &mut App, buf: &mut Buffer) {
    let p = app.palette;
    let Some(Drag::Text { area, from, to, moved: true, let_go, .. }) = &mut app.drag else { return };
    let (area, from, to) = (*area, *from, *to);
    let text = std::mem::take(let_go).then(|| mouse::selected(buf, area, from, to));
    mouse::paint(buf, area, from, to, Style::default().fg(p.bg).bg(p.accent));
    if let Some(text) = text {
        app.yank(Some(text));
    }
}

/// A pane's inside without its first column, where the cursor's mark goes.
fn past_mark(inner: Rect) -> Rect {
    Rect { x: inner.x + 1, width: inner.width.saturating_sub(1), ..inner }
}

/// Note that a click in `area` copies `value`.
fn copies(app: &mut App, area: Rect, value: String) {
    app.hits.push((area, Click::Copy(app.copyables.len())));
    app.copyables.push(value);
}

fn draw_header(app: &mut App, buf: &mut Buffer, area: Rect) {
    let p = app.palette;
    let bar = Style::default().bg(p.header);
    buf.set_style(area, bar);
    let brand = [
        span(" ◆ ", bar.fg(p.accent2)),
        span("claude", bar.fg(p.fg).add_modifier(Modifier::BOLD)),
        span("man ", bar.fg(p.accent).add_modifier(Modifier::BOLD)),
    ];
    let mut x = area.x;
    for s in brand {
        let w = util::width(&s.content) as u16;
        buf.set_span(x, area.y, &s, w);
        x += w;
    }

    let running = app.live.len();
    let mut right = Vec::new();
    if app.busy() {
        right.push(span("⟳ reading  ", bar.fg(p.accent3)));
    }
    if running > 0 {
        right.push(span(format!("● {running} live  "), bar.fg(p.added)));
    }
    let size: u64 = app.env.claude_dirs.iter().filter_map(|d| app.sizes.get(d)).sum();
    if size > 0 {
        right.push(span(format!("{}  ", util::size(size)), bar.fg(p.dim)));
    }
    right.push(span(format!("{} ", theme::all()[app.theme].label), bar.fg(p.faint)));

    // Full tab names where they fit, else only the chosen one's.
    let full: usize = VIEWS.iter().map(|(_, n)| n.len() + 4).sum();
    let brief = (area.width as usize) < (x - area.x) as usize + full + 2;
    for (i, (view, name)) in VIEWS.iter().enumerate() {
        let chosen = *view == app.view;
        let label = if brief && !chosen { format!(" {} ", i + 1) } else { format!(" {} {name} ", i + 1) };
        let w = label.len() as u16;
        if x + w > area.right() {
            break;
        }
        let style =
            if chosen { Style::default().fg(p.bg).bg(p.accent).add_modifier(Modifier::BOLD) } else { bar.fg(p.dim) };
        buf.set_string(x, area.y, &label, style);
        app.hits.push((Rect { x, y: area.y, width: w, height: 1 }, Click::Tab(*view)));
        x += w;
    }
    // What does not fit is dropped from the end, the theme's name first.
    while !right.is_empty() && x as usize + spans_width(&right) >= area.right() as usize {
        right.pop();
    }
    let width = spans_width(&right) as u16;
    buf.set_line(area.right() - width, area.y, &Line::from(right), width);
}

/// A bordered pane; returns the space inside it.
fn pane(app: &App, buf: &mut Buffer, area: Rect, title: &str, focused: bool) -> Rect {
    use ratatui::widgets::Widget;
    let p = app.palette;
    let color = if focused { p.accent } else { p.border };
    let title_style =
        if focused { Style::default().fg(p.accent).add_modifier(Modifier::BOLD) } else { Style::default().fg(p.dim) };
    let title = util::fit(title, area.width.saturating_sub(6) as usize);
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
        .title(Line::from(span(format!(" {title} "), title_style)));
    let inner = block.inner(area);
    block.render(area, buf);
    inner
}

fn scrollbar(app: &App, buf: &mut Buffer, inner: Rect, top: usize, total: usize) {
    let height = inner.height as usize;
    if total <= height || height == 0 {
        return;
    }
    let p = app.palette;
    let thumb = (height * height / total).clamp(1, height);
    let at = top * (height - thumb) / (total - height).max(1);
    for i in 0..thumb {
        let y = inner.y + (at + i).min(height - 1) as u16;
        buf.set_string(inner.right(), y, "┃", Style::default().fg(p.accent2));
    }
}

/// The width of the projects list from which it shows both of its columns.
const BOTH_COLUMNS: usize = 30;

/// A row of a list: an item that can be selected, or a heading between items.
enum Row {
    /// By its index in what the list is of.
    Item(usize),
    Heading(Line<'static>),
}

/// Draw the rows that show, keeping the selected item among them unless the
/// mouse scrolled away from it. Only those rows' lines are made: a list can run
/// to thousands.
#[allow(clippy::too_many_arguments)]
fn list(
    app: &mut App,
    buf: &mut Buffer,
    inner: Rect,
    rows: &[Row],
    line: impl Fn(&App, usize) -> Line<'static>,
    state: &mut List,
    focused: bool,
    pane: usize,
) {
    let p = app.palette;
    let height = inner.height as usize;
    let is_item = |r: &Row| matches!(r, Row::Item(_));
    let items = rows.iter().filter(|r| is_item(r)).count();
    state.pos = state.pos.min(items.saturating_sub(1));
    let selected = rows.iter().enumerate().filter(|(_, r)| is_item(r)).nth(state.pos).map_or(0, |(i, _)| i);
    if !app.hold {
        // Show the heading above the first item of a group along with it, and
        // the line that sets it apart from the item.
        let lead = rows[..selected].iter().rev().take_while(|r| !is_item(r)).count().min(2);
        let lead = lead.min(height.saturating_sub(1));
        if selected < state.top + lead {
            state.top = selected - lead;
        } else if selected >= state.top + height {
            state.top = selected + 1 - height;
        }
    }
    state.top = state.top.min(rows.len().saturating_sub(height));

    let mut item = rows.iter().take(state.top).filter(|r| is_item(r)).count();
    for (i, row) in rows.iter().enumerate().skip(state.top).take(height) {
        let y = inner.y + (i - state.top) as u16;
        let area = Rect { y, height: 1, ..inner };
        match row {
            Row::Heading(heading) => {
                buf.set_line(inner.x, y, heading, inner.width);
            }
            Row::Item(index) => {
                buf.set_line(inner.x, y, &line(app, *index), inner.width);
                if i == selected {
                    if focused {
                        buf.set_style(area, Style::default().bg(p.cursor_bg).add_modifier(Modifier::BOLD));
                        buf.set_string(inner.x, y, "▌", Style::default().fg(p.accent).bg(p.cursor_bg));
                    } else {
                        buf.set_style(area, Style::default().bg(p.panel));
                        buf.set_string(inner.x, y, "▌", Style::default().fg(p.faint).bg(p.panel));
                    }
                }
                app.hits.push((area, Click::Row(pane, item)));
                item += 1;
            }
        }
    }
    scrollbar(app, buf, inner, state.top, rows.len());
}

fn session_line(app: &App, index: usize, width: usize, with_project: bool) -> Line<'static> {
    let p = app.palette;
    let s = &app.sessions[index];
    let marked = app.marked.contains(&s.path);
    let dot = match app.live.get(&s.id) {
        Some(l) if l.status == "busy" => span("● ", Style::default().fg(p.added)),
        Some(_) => span("○ ", Style::default().fg(p.added)),
        None => Span::raw("  "),
    };
    let mut left = vec![
        Span::raw(" "),
        if marked { span("✓ ", Style::default().fg(p.accent3)) } else { dot },
        span(util::sanitize(&s.title()), Style::default().fg(if marked { p.accent3 } else { p.fg })),
    ];
    if with_project {
        left.push(span(format!("  {}", app.project_label(&s.project)), Style::default().fg(p.faint)));
    }
    let mut right = Vec::new();
    if let Some(x) = &s.summary {
        if width > 90 {
            right.push(span(format!("{:>6} ", util::count(x.usage().output)), Style::default().fg(p.faint)));
        }
        if width > 100 {
            let cost = x.cost.map(|c| format!("${c:.2}")).unwrap_or_default();
            right.push(span(format!("{cost:>8} "), Style::default().fg(p.accent3)));
        }
    }
    right.push(span(format!("{:>5} ", util::size(s.disk)), Style::default().fg(p.accent2)));
    right.push(span(format!("{:>4}", util::age(s.when())), Style::default().fg(p.dim)));
    row(left, right, width)
}

fn draw_view(app: &mut App, buf: &mut Buffer, body: Rect) {
    if !app.preview_focused() {
        app.subject = app.pane;
    }
    let count = app.panes();
    let focus = if app.view == View::Stats { 0 } else { app.pane };
    app.shown = layout::columns(body, app.widths(), focus);
    for (index, area) in app.shown.clone() {
        app.hits.push((area, Click::Pane(index)));
        let focused = index == focus;
        if index + 1 == count {
            draw_preview(app, buf, area, focused);
        } else {
            draw_list(app, buf, area, index, focused);
        }
    }
    // The border between two panes can be dragged; it lights up while it is.
    let borders: Vec<(usize, u16)> =
        app.shown.iter().take(app.shown.len().saturating_sub(1)).map(|&(i, a)| (i, a.right() - 1)).collect();
    for (left, x) in borders {
        let area = Rect { x, width: 2, ..body };
        app.hits.push((area, Click::Border(left)));
        if matches!(app.drag, Some(Drag::Border { left: held }) if held == left) {
            for y in area.y + 1..area.bottom().saturating_sub(1) {
                for x in area.x..area.right() {
                    if let Some(cell) = buf.cell_mut(Position::new(x, y)) {
                        cell.set_fg(app.palette.accent);
                    }
                }
            }
        }
    }
}

fn draw_list(app: &mut App, buf: &mut Buffer, area: Rect, index: usize, focused: bool) {
    let p = app.palette;
    let filter = app.filter().to_string();
    let filtered = |title: String| if filter.is_empty() { title } else { format!("{title} · /{filter}") };
    let width = area.width.saturating_sub(2) as usize;
    let view = app.view;
    let items = |indices: Vec<usize>| indices.into_iter().map(Row::Item).collect::<Vec<_>>();
    type Draw = Box<dyn Fn(&App, usize) -> Line<'static>>;
    let (title, rows, line): (String, Vec<Row>, Draw) = match view {
        View::Projects if index == 0 => {
            // How many sessions each has and whether one is running, counted in
            // one pass for all.
            let mut mine: HashMap<String, (usize, bool)> = HashMap::new();
            for s in &app.sessions {
                let found = mine.entry(s.project.clone()).or_default();
                found.0 += 1;
                found.1 |= app.live.contains_key(&s.id);
            }
            let rows = items(app.project_rows());
            let line = move |app: &App, i: usize| {
                let project = &app.projects[i];
                let (count, live) = mine.get(&project.name).copied().unwrap_or_default();
                let color = if project.gone { p.faint } else { p.fg };
                let left = vec![
                    Span::raw(" "),
                    if live { span("● ", Style::default().fg(p.added)) } else { Span::raw("  ") },
                    span(project.label.clone(), Style::default().fg(color)),
                ];
                // Each number ends where its column's name above the list does.
                let mut right = Vec::new();
                if width >= BOTH_COLUMNS {
                    let memories = if project.memories > 0 { project.memories.to_string() } else { String::new() };
                    right.push(span(format!("{memories:>3}"), Style::default().fg(p.faint)));
                    right.push(span(format!("{count:>9}"), Style::default().fg(p.accent2)));
                } else {
                    right.push(span(format!("{count:>3}"), Style::default().fg(p.accent2)));
                }
                row(left, right, width)
            };
            (filtered(format!("projects · {}", rows.len())), rows, Box::new(line))
        }
        View::Projects | View::Sessions => {
            let indices = app.session_rows();
            let order = if view == View::Sessions && !filter.is_empty() {
                "match".to_string()
            } else {
                format!("{}{}", app.sort.label(), if app.reverse { " ↑" } else { "" })
            };
            let mut title = format!("sessions · {} · by {order}", indices.len());
            if !app.marked.is_empty() {
                title.push_str(&format!(" · {} marked", app.marked.len()));
            }
            let title = if view == View::Sessions { filtered(title) } else { title };
            let with_project = view == View::Sessions;
            let line = move |app: &App, i| session_line(app, i, width, with_project);
            (title, items(indices), Box::new(line))
        }
        View::Memory | View::Config => {
            let (entries, indices) = match view {
                View::Memory => (&app.memory, app.memory_rows()),
                _ => (&app.config, app.config_rows()),
            };
            let mut rows = Vec::new();
            let mut group = None;
            for &i in &indices {
                let item = &entries[i];
                // A filter ranks by match, so the groups are named per row.
                if filter.is_empty() && group != Some(&item.group) {
                    if group.is_some() {
                        rows.push(Row::Heading(Line::default()));
                    }
                    group = Some(&item.group);
                    rows.push(Row::Heading(Line::from(span(
                        format!(" {}", util::sanitize(&item.group)),
                        Style::default().fg(p.accent2).add_modifier(Modifier::BOLD),
                    ))));
                    rows.push(Row::Heading(Line::default()));
                }
                rows.push(Row::Item(i));
            }
            let grouped = filter.is_empty();
            let line = move |app: &App, i: usize| {
                let item = if view == View::Memory { &app.memory[i] } else { &app.config[i] };
                let badge_color = match item.badge.as_str() {
                    "feedback" => p.accent3,
                    "project" => p.accent2,
                    "index" | "instructions" | "settings" => p.accent,
                    _ => p.dim,
                };
                let mut left = vec![Span::raw("  "), span(util::sanitize(&item.name), Style::default().fg(p.fg))];
                if !grouped {
                    left.push(span(format!("  {}", item.group), Style::default().fg(p.faint)));
                }
                let right = vec![
                    span(format!("{} ", item.badge), Style::default().fg(badge_color)),
                    span(format!("{:>4}", util::age(item.mtime)), Style::default().fg(p.faint)),
                ];
                row(left, right, width)
            };
            let name = if view == View::Memory { "memory & instructions" } else { "configuration" };
            (filtered(format!("{name} · {}", indices.len())), rows, Box::new(line))
        }
        View::Files => {
            let rows = items(app.tree_rows());
            let projects = app.env.claude_dirs.iter().map(|d| d.join("projects")).collect::<Vec<_>>();
            let line = move |app: &App, i: usize| {
                let node = &app.nodes()[i];
                let mark = match (node.dir, node.open) {
                    (true, true) => "▾ ",
                    (true, false) => "▸ ",
                    _ => "  ",
                };
                let name_color = if node.root.is_some() {
                    p.accent2
                } else if node.dir {
                    p.accent
                } else {
                    p.fg
                };
                let mut left = vec![
                    Span::raw(" "),
                    Span::raw("  ".repeat(node.depth)),
                    span(mark, Style::default().fg(p.faint)),
                    span(node.name.clone(), Style::default().fg(name_color)),
                ];
                if let Some(root) = &node.root {
                    left.push(span(format!("  {}", root.label), Style::default().fg(p.faint)));
                }
                // A match is a whole path: keep its end, where the name is.
                if app.finding() {
                    let name = util::fit_left(&node.name, width.saturating_sub(11));
                    let name = if node.dir { format!("{name}/") } else { name };
                    left = vec![Span::raw(" "), span(name, Style::default().fg(name_color))];
                } else if node.path.parent().is_some_and(|d| projects.iter().any(|x| x == d)) {
                    left = vec![
                        Span::raw(" "),
                        Span::raw("  ".repeat(node.depth)),
                        span(mark, Style::default().fg(p.faint)),
                        span(app.project_label(&node.name), Style::default().fg(name_color)),
                    ];
                }
                let size = app
                    .sizes
                    .get(&node.path)
                    .copied()
                    .or_else(|| (!node.dir).then(|| std::fs::metadata(&node.path).map_or(0, |m| m.len())));
                let right = vec![span(
                    format!("{:>6}", size.map(util::size).unwrap_or_default()),
                    Style::default().fg(p.faint),
                )];
                row(left, right, width)
            };
            let order = if app.finding() {
                util::plural(rows.len() as u64, "match", "matches")
            } else if app.sort == super::Sort::Size {
                "by size".to_string()
            } else {
                "by name".to_string()
            };
            (filtered(format!("files · {order}")), rows, Box::new(line))
        }
        View::History => {
            let rows = items(app.history_rows());
            let line = move |app: &App, i: usize| {
                let h = &app.history[i];
                let project = h.project.rsplit(['/', '\\']).next().unwrap_or("");
                let left = vec![
                    Span::raw(" "),
                    span(format!("{:>4}  ", util::age(h.ts)), Style::default().fg(p.faint)),
                    span(util::one_line(&h.text, 300), Style::default().fg(p.fg)),
                ];
                let right = vec![span(util::fit(project, 18), Style::default().fg(p.accent2))];
                row(left, right, width)
            };
            (filtered(format!("prompt history · {}", rows.len())), rows, Box::new(line))
        }
        View::Trash => {
            let rows = items(app.trash_rows());
            let line = move |app: &App, i: usize| {
                let e = &app.trash[i];
                let left = vec![Span::raw(" "), span(util::sanitize(&e.manifest.label), Style::default().fg(p.fg))];
                let right = vec![
                    span(format!("{:>6} ", util::size(e.size())), Style::default().fg(p.accent2)),
                    span(format!("{:>4}", util::age(e.manifest.deleted)), Style::default().fg(p.dim)),
                ];
                row(left, right, width)
            };
            (filtered(format!("trash · {}", rows.len())), rows, Box::new(line))
        }
        View::Stats => return,
    };

    let mut inner = pane(app, buf, area, &title, focused);
    app.areas.push(past_mark(inner));
    if view == View::Projects && index == 0 && inner.height > 1 {
        let faint = Style::default().fg(p.faint);
        let mut labels = Vec::new();
        if width >= BOTH_COLUMNS {
            labels.push(span("memory ", faint));
        }
        labels.push(span("sessions", faint));
        buf.set_line(inner.x, inner.y, &row(vec![], labels, width), inner.width);
        inner = Rect { y: inner.y + 1, height: inner.height - 1, ..inner };
    }
    let empty = !rows.iter().any(|r| matches!(r, Row::Item(_)));
    let second = view == View::Projects && index == 1;
    let mut state = if second { app.project_sessions } else { app.lists[view as usize] };
    list(app, buf, inner, &rows, line, &mut state, focused, index);
    if focused {
        app.page = inner.height as usize;
    }
    if second {
        app.project_sessions = state;
    } else {
        app.lists[view as usize] = state;
    }
    if empty {
        let note = if !filter.is_empty() {
            "nothing matches"
        } else if app.busy() {
            "reading…"
        } else {
            "nothing here"
        };
        buf.set_string(inner.x + 1, inner.y, note, Style::default().fg(p.faint));
    }
}

fn draw_preview(app: &mut App, buf: &mut Buffer, area: Rect, focused: bool) {
    let width = area.width.saturating_sub(3) as usize;
    let key = format!("{}|{width}", pages::preview_key(app));
    let page = match app.preview.take() {
        Some((old, page)) if old == key => page,
        // Still typing: building a preview now would hold up the next key.
        _ if app.typed.is_some() && app.mode == Mode::Filter => {
            pane(app, buf, area, "preview", focused);
            return;
        }
        _ => pages::preview(app, width),
    };
    app.want_replies(page.want.as_deref());
    let title = if app.view == View::Stats { "statistics" } else { "preview" };
    let inner = pane(app, buf, area, title, focused);
    app.areas.push(past_mark(inner));
    let height = inner.height as usize;
    app.preview_scroll = app.preview_scroll.min(page.lines.len().saturating_sub(height));
    if focused {
        app.page = height;
    }
    for (i, line) in page.lines.iter().enumerate().skip(app.preview_scroll).take(height) {
        let y = inner.y + (i - app.preview_scroll) as u16;
        buf.set_line(inner.x + 1, y, line, inner.width.saturating_sub(1));
        if let Some(value) = page.value(i) {
            copies(app, Rect { y, height: 1, ..past_mark(inner) }, value.to_string());
        }
    }
    scrollbar(app, buf, inner, app.preview_scroll, page.lines.len());
    app.preview = Some((key, page));
}

fn draw_reader(app: &mut App, buf: &mut Buffer, body: Rect) {
    let p = app.palette;
    let theme_index = app.theme;
    let depth = app.readers.len();
    let Some(mut reader) = app.readers.pop() else { return };

    let lead = if depth > 1 { "↳ " } else { "" };
    let mut title = format!("{lead}{}", util::sanitize(&reader.title));
    // The session's id, for a click to copy: where it is in the title, and whole.
    let mut id = None;
    if let Some(t) = &reader.transcript {
        let m = &t.meta;
        let start = m.session_id.get(..8).unwrap_or(&m.session_id);
        let short = if reader.subagent { "" } else { start };
        let mut facts = vec![];
        facts.extend((!short.is_empty()).then(|| short.to_string()));
        facts.push(util::date_time(m.started));
        facts.extend(m.models.first().cloned());
        facts.push(format!("{} out", util::count(m.usage.output)));
        facts.extend(m.cost.map(|c| format!("${c:.2}")));
        let facts = facts.join(" · ");
        let room = (body.width as usize).saturating_sub(util::width(&facts) + 12);
        let head = format!("{} ── ", util::fit(&title, room.max(16)));
        let (at, wide) = (util::width(&head), util::width(short));
        // Within what of the title is sure to show.
        if wide > 0 && at + wide < body.width.saturating_sub(6) as usize {
            id = Some((at as u16, wide as u16, m.session_id.clone()));
        }
        title = format!("{head}{facts}");
    }
    let inner = pane(app, buf, body, &title, true);
    if let Some((at, width, id)) = id {
        // Past the corner and the space before the title.
        let area = Rect { x: body.x + 2 + at, y: body.y, width, height: 1 };
        buf.set_style(area, Style::default().add_modifier(Modifier::UNDERLINED));
        app.areas.push(area);
        copies(app, area, id);
    }
    let text = Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner };
    app.areas.push(text);

    reader.build(&p, text.width as usize, theme_index, text.height as usize, app.hold);
    if let Some(error) = &reader.error {
        buf.set_string(text.x, text.y, format!("cannot read: {error}"), Style::default().fg(p.removed));
    } else if reader.transcript.is_none() {
        buf.set_string(text.x, text.y, "reading the session…", Style::default().fg(p.accent3));
    } else if reader.lines.is_empty() {
        buf.set_string(text.x, text.y, "nothing was said in this session", Style::default().fg(p.faint));
    }
    for (i, line) in reader.lines.iter().enumerate().skip(reader.top).take(text.height as usize) {
        let y = text.y + (i - reader.top) as u16;
        buf.set_line(text.x, y, line, text.width);
        if let Some(re) = &reader.query {
            highlight(buf, Rect { y, height: 1, ..text }, re, p.bg, p.accent3);
        }
        if i == reader.cursor {
            for x in text.x..text.right() {
                if let Some(cell) = buf.cell_mut(Position::new(x, y))
                    && cell.bg == p.bg
                {
                    cell.set_bg(p.cursor_bg);
                }
            }
            buf.set_string(inner.x, y, "▶", Style::default().fg(p.accent));
        }
        // The pane border lights up beside the block the keys act on.
        if reader.is_cursor_block(i) {
            buf.set_string(inner.x - 1, y, "┃", Style::default().fg(p.accent2));
        }
        app.hits.push((Rect { y, height: 1, ..text }, Click::Row(0, i)));
    }
    scrollbar(app, buf, inner, reader.top, reader.lines.len());
    app.readers.push(reader);
}

/// Invert the cells of one row that a search matched.
fn highlight(buf: &mut Buffer, row: Rect, re: &regex::Regex, fg: Color, bg: Color) {
    let mut text = String::new();
    let mut columns = Vec::new();
    let mut skip = 0;
    for x in row.x..row.right() {
        let Some(cell) = buf.cell(Position::new(x, row.y)) else { continue };
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let symbol = cell.symbol();
        skip = util::width(symbol).saturating_sub(1);
        for _ in 0..symbol.len() {
            columns.push(x);
        }
        text.push_str(symbol);
    }
    for m in re.find_iter(text.trim_end()).filter(|m| !m.is_empty()) {
        for &x in &columns[m.start()..m.end()] {
            if let Some(cell) = buf.cell_mut(Position::new(x, row.y)) {
                cell.set_fg(fg).set_bg(bg);
            }
        }
    }
}

fn draw_search(app: &mut App, buf: &mut Buffer, body: Rect) {
    let p = app.palette;
    let Some(mut view) = app.search.take() else { return };
    let state = if view.running { " · searching…" } else { "" };
    let count = match view.hits.len() {
        n if n < view.total => format!("newest {n} of {} matches", view.total),
        n => util::plural(n as u64, "match", "matches"),
    };
    let title = format!("“{}” · {count}{state}", view.query);
    let inner = pane(app, buf, body, &title, true);
    app.areas.push(past_mark(inner));
    let width = inner.width.saturating_sub(1) as usize;

    // Two lines a hit: where it was, and what was found.
    let height = inner.height as usize / 2;
    view.list.pos = view.list.pos.min(view.hits.len().saturating_sub(1));
    if !app.hold && view.list.pos < view.list.top {
        view.list.top = view.list.pos;
    } else if !app.hold && height > 0 && view.list.pos >= view.list.top + height {
        view.list.top = view.list.pos + 1 - height;
    }
    view.list.top = view.list.top.min(view.hits.len().saturating_sub(height));
    app.page = height;
    for (i, hit) in view.hits.iter().enumerate().skip(view.list.top).take(height) {
        let y = inner.y + 2 * (i - view.list.top) as u16;
        let session = app.sessions.iter().find(|s| hit.path == s.path || hit.path.starts_with(s.sidecar()));
        let place = match session {
            Some(s) => format!("{}  {}", util::sanitize(&s.title()), app.project_label(&s.project)),
            None => util::tilde(&hit.path, &app.env.home),
        };
        let role_color = match hit.role {
            "you" => p.accent,
            "claude" => p.fg,
            "tool" | "output" => p.accent2,
            _ => p.accent3,
        };
        let first = row(
            vec![
                span(format!(" {:<8} ", hit.role), Style::default().fg(role_color).add_modifier(Modifier::BOLD)),
                span(place, Style::default().fg(p.dim)),
            ],
            vec![span(util::date_time(hit.ts), Style::default().fg(p.faint))],
            width,
        );
        let second = row(
            vec![
                span("          ", Style::default()),
                span(hit.before.clone(), Style::default().fg(p.fg)),
                span(hit.found.clone(), Style::default().fg(p.bg).bg(p.accent3)),
                span(hit.after.clone(), Style::default().fg(p.fg)),
            ],
            vec![],
            width,
        );
        buf.set_line(inner.x, y, &first, inner.width);
        buf.set_line(inner.x, y + 1, &second, inner.width);
        let area = Rect { y, height: 2, ..inner };
        if i == view.list.pos {
            buf.set_style(Rect { height: 1, ..area }, Style::default().bg(p.cursor_bg));
            buf.set_string(inner.x, y, "▌", Style::default().fg(p.accent));
            buf.set_string(inner.x, y + 1, "▌", Style::default().fg(p.accent));
        }
        app.hits.push((area, Click::Row(0, i)));
    }
    if view.hits.is_empty() && !view.running {
        buf.set_string(inner.x + 1, inner.y, "no matches", Style::default().fg(p.faint));
    }
    scrollbar(app, buf, inner, view.list.top * 2, view.hits.len() * 2);
    app.search = Some(view);
}

fn hints(app: &App) -> Vec<(&'static str, &'static str)> {
    if !app.readers.is_empty() {
        return vec![
            ("j/k", "move"),
            ("{ }", "prompts"),
            ("↵", "fold"),
            ("a", "all"),
            ("T", "thinking"),
            ("/", "find"),
            ("y", "copy"),
            ("w", "write"),
            ("x", "export"),
            ("e", "raw"),
            ("c", "resume"),
            ("q", "back"),
            ("?", "help"),
        ];
    }
    if app.search.is_some() {
        return vec![
            ("j/k", "move"),
            ("↵", "open"),
            ("/", "search again"),
            ("e", "raw"),
            ("q", "close"),
            ("?", "help"),
        ];
    }
    let mut hints: Vec<(&str, &str)> = match app.view {
        View::Projects | View::Sessions => {
            vec![("↵", "open"), ("x", "export"), ("d", "delete"), ("space", "mark"), ("c", "resume"), ("s", "sort")]
        }
        View::Memory | View::Config => {
            vec![("e", "edit"), ("↵", "read"), ("d", "delete"), ("y", "path"), ("Y", "copy text"), ("w", "write")]
        }
        View::Files => {
            vec![("h/l", "fold"), ("e", "edit"), ("d", "delete"), ("Y", "copy text"), ("w", "write"), ("s", "by size")]
        }
        View::History => vec![("↵", "open session"), ("y", "copy prompt"), ("Y", "copy reply"), ("w", "write")],
        View::Stats => vec![("j/k", "scroll"), ("R", "reload")],
        View::Trash => vec![("u", "restore"), ("d", "delete forever"), ("X", "empty")],
    };
    if app.view != View::Stats {
        hints.push(("/", "filter"));
    }
    hints.extend([("S", "search"), ("t", "theme"), ("?", "help"), ("q", "quit")]);
    hints
}

fn draw_footer(app: &mut App, frame: &mut Frame, area: Rect) {
    let p = app.palette;
    let bar = Style::default().bg(p.header);
    frame.buffer_mut().set_style(area, bar);
    if app.mode != Mode::Normal {
        let lead = match app.mode {
            Mode::Filter | Mode::Find => "/",
            Mode::Command => ":",
            Mode::Grep => "search all sessions: ",
            Mode::Write => "write to: ",
            Mode::Normal => "",
        };
        let in_the_way = app.writing.as_ref().is_some_and(|w| w.over.is_some());
        let note = match (app.mode, app.readers.last()) {
            (Mode::Find, Some(r)) if !app.input.text.is_empty() => format!("{} lines ", r.matches.len()),
            (Mode::Write, _) if in_the_way => " exists: ↵ writes over it ".to_string(),
            _ => String::new(),
        };
        let note_color = if in_the_way { p.removed } else { p.faint };
        let lead_width = util::width(lead) as u16 + 1;
        let buf = frame.buffer_mut();
        buf.set_string(area.x + 1, area.y, lead, bar.fg(p.accent).add_modifier(Modifier::BOLD));
        let room = area.width.saturating_sub(lead_width + 1 + util::width(&note) as u16) as usize;
        let before: String = app.input.text.chars().take(app.input.cursor).collect();
        let skipped = util::width(&before).saturating_sub(room.saturating_sub(1));
        let shown: String = app
            .input
            .text
            .chars()
            .scan(0, |at, c| {
                let start = *at;
                *at += util::width(c.encode_utf8(&mut [0; 4]));
                Some((start, c))
            })
            .skip_while(|(start, _)| *start < skipped)
            .map(|(_, c)| c)
            .collect();
        buf.set_stringn(area.x + lead_width, area.y, &shown, room, bar.fg(p.fg));
        if !note.is_empty() {
            let w = util::width(&note) as u16;
            buf.set_string(area.right().saturating_sub(w), area.y, &note, bar.fg(note_color));
        }
        let x = area.x + lead_width + (util::width(&before) - skipped) as u16;
        frame.set_cursor_position(Position::new(x.min(area.right() - 1), area.y));
        return;
    }
    if let Some((text, _, error)) = &app.toast {
        let color = if *error { p.removed } else { p.added };
        let text = format!(" {} {}", if *error { "✗" } else { "✓" }, util::sanitize(text));
        frame.buffer_mut().set_stringn(area.x, area.y, &text, area.width as usize, bar.fg(color));
        return;
    }
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for (key, what) in hints(app) {
        let w = util::width(key) + util::width(what) + 3;
        if used + w > area.width as usize {
            break;
        }
        used += w;
        spans.push(span(key, bar.fg(p.accent).add_modifier(Modifier::BOLD)));
        spans.push(span(format!(" {what}  "), bar.fg(p.dim)));
    }
    frame.buffer_mut().set_line(area.x, area.y, &Line::from(spans), area.width);
}

// ---------------------------------------------------------------------------
// Popups
// ---------------------------------------------------------------------------

const HELP: &[(&str, &[(&str, &str)])] = &[
    (
        "moving",
        &[
            ("j k ↓ ↑", "up and down"),
            ("h l ← →", "out and in: panes, folders"),
            ("gg G", "top, bottom"),
            ("^d ^u ^f ^b", "half page, page"),
            ("1–8 tab", "switch view"),
            ("↵", "open"),
            ("q esc", "back, quit"),
        ],
    ),
    (
        "finding",
        &[
            ("/", "filter (files: anywhere), find in session"),
            ("n N", "next, previous match"),
            ("S", "search every session and memory (regex)"),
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
            ("o O", "reveal in file manager, open"),
            ("M", "show secrets"),
            ("R", "reload"),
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
    (
        "looks",
        &[
            ("t", "choose a theme"),
            ("[ ]", "previous, next theme"),
            ("< > =", "narrow, widen, reset the pane"),
            (":", "commands: theme, grep, mouse off, q"),
        ],
    ),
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
];

fn popup_box(app: &App, buf: &mut Buffer, body: Rect, width: u16, height: u16, title: &str, color: Color) -> Rect {
    use ratatui::widgets::Widget;
    let p = app.palette;
    let width = width.min(body.width);
    let height = height.min(body.height);
    let area = Rect { x: body.x + (body.width - width) / 2, y: body.y + (body.height - height) / 2, width, height };
    Clear.render(area, buf);
    buf.set_style(area, Style::default().fg(p.fg).bg(p.panel));
    let block = Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::default().fg(color))
        .title(Line::from(span(format!(" {title} "), Style::default().fg(color).add_modifier(Modifier::BOLD))));
    let inner = block.inner(area);
    block.render(area, buf);
    Rect { x: inner.x + 1, width: inner.width.saturating_sub(2), ..inner }
}

fn put(buf: &mut Buffer, inner: Rect, lines: &[Line]) {
    for (i, line) in lines.iter().take(inner.height as usize).enumerate() {
        buf.set_line(inner.x, inner.y + i as u16, line, inner.width);
    }
}

fn draw_popup(app: &mut App, frame: &mut Frame, body: Rect) {
    let p = app.palette;
    let Some(popup) = app.popup.take() else { return };
    // Only the popup's own text can be selected while it is up.
    app.areas.clear();
    let key = |k: &str| span(k.to_string(), Style::default().fg(p.accent).add_modifier(Modifier::BOLD));
    let dim = |t: String| span(t, Style::default().fg(p.dim));
    let popup = match popup {
        Popup::Help(scroll) => {
            let mut lines = Vec::new();
            for (section, rows) in HELP {
                lines.push(Line::from(span(
                    section.to_uppercase(),
                    Style::default().fg(p.accent2).add_modifier(Modifier::BOLD),
                )));
                lines.push(Line::default());
                for (keys, what) in *rows {
                    lines.push(Line::from(vec![key(&format!("  {keys:<13}")), dim(what.to_string())]));
                }
                lines.push(Line::default());
            }
            let footer = format!("claudeman {}", env!("CARGO_PKG_VERSION"));
            lines.push(Line::from(span(footer, Style::default().fg(p.faint))));
            let inner =
                popup_box(app, frame.buffer_mut(), body, 60, lines.len() as u16 + 2, "keys · j/k scroll", p.accent);
            let scroll = scroll.min(lines.len().saturating_sub(inner.height as usize));
            put(frame.buffer_mut(), inner, &lines[scroll..]);
            app.areas.push(inner);
            Popup::Help(scroll)
        }
        Popup::Themes { before, mut list } => {
            let all = theme::all();
            let inner = popup_box(app, frame.buffer_mut(), body, 34, all.len() as u16 + 2, "theme", p.accent);
            let height = inner.height as usize;
            if !app.hold && list.pos < list.top {
                list.top = list.pos;
            } else if !app.hold && height > 0 && list.pos >= list.top + height {
                list.top = list.pos + 1 - height;
            }
            list.top = list.top.min(all.len().saturating_sub(height));
            for (i, t) in all.iter().enumerate().skip(list.top).take(height) {
                let y = inner.y + (i - list.top) as u16;
                let swatch = theme::Palette::new(t, true);
                let mut spans = vec![
                    if i == list.pos { key("▶ ") } else { Span::raw("  ") },
                    span(format!("{:<22}", t.label), Style::default().fg(if i == list.pos { p.accent } else { p.fg })),
                ];
                for color in [swatch.accent, swatch.accent2, swatch.accent3] {
                    spans.push(span("●", Style::default().fg(color).bg(swatch.bg)));
                }
                frame.buffer_mut().set_line(inner.x, y, &Line::from(spans), inner.width);
            }
            Popup::Themes { before, list }
        }
        Popup::Confirm(confirm) => {
            draw_confirm(app, frame, body, &confirm);
            Popup::Confirm(confirm)
        }
        Popup::Export(form) => {
            draw_export(app, frame, body, &form);
            Popup::Export(form)
        }
        Popup::Exported(path, size) => {
            let shown = util::tilde(&path, &app.env.home);
            let inner = popup_box(app, frame.buffer_mut(), body, 72, 8, "exported", p.added);
            let lines = [
                Line::default(),
                Line::from(span(util::fit_left(&shown, inner.width as usize), Style::default().fg(p.fg))),
                Line::from(dim(format!("{} · one file, works offline", util::size(size)))),
                Line::default(),
                Line::from(vec![
                    key("o"),
                    dim(" open   ".into()),
                    key("r"),
                    dim(" reveal   ".into()),
                    key("y"),
                    dim(" copy path   ".into()),
                    key("esc"),
                    dim(" close".into()),
                ]),
            ];
            put(frame.buffer_mut(), inner, &lines);
            app.areas.push(inner);
            Popup::Exported(path, size)
        }
    };
    app.popup = Some(popup);
}

fn draw_confirm(app: &App, frame: &mut Frame, body: Rect, confirm: &Confirm) {
    let p = app.palette;
    let key = |k: &str| span(k.to_string(), Style::default().fg(p.accent).add_modifier(Modifier::BOLD));
    let dim = |t: String| span(t, Style::default().fg(p.dim));
    let width = 76.min(body.width);
    let room = width.saturating_sub(4) as usize;
    let mut lines = Vec::new();
    match confirm {
        Confirm::Delete { plan, history, lines: count } => {
            lines.push(Line::default());
            lines.push(Line::from(span(
                util::fit(&format!("Delete “{}”?", util::sanitize(&plan.label)), room),
                Style::default().fg(p.fg).add_modifier(Modifier::BOLD),
            )));
            lines.push(Line::default());
            let show = (body.height as usize).saturating_sub(12).clamp(1, 10);
            if plan.names.is_empty() {
                for (path, size) in plan.items.iter().take(show) {
                    lines.push(row(
                        vec![dim(util::fit_left(&util::tilde(path, &app.env.home), room.saturating_sub(8)))],
                        vec![span(util::size(*size), Style::default().fg(p.accent2))],
                        room,
                    ));
                }
            } else {
                for name in plan.names.iter().take(show) {
                    lines.push(row(vec![dim(format!("• {}", util::sanitize(name)))], vec![], room));
                }
            }
            let listed = if plan.names.is_empty() { plan.items.len() } else { plan.names.len() };
            if listed > show {
                lines.push(Line::from(dim(format!("… and {} more", listed - show))));
            }
            let files = util::plural(plan.items.len() as u64, "item", "items");
            lines.push(Line::from(dim(format!("{files} on disk, {} in all", util::size(plan.size())))));
            lines.push(Line::default());
            if *count > 0 {
                let mark = if *history { "[x]" } else { "[ ]" };
                lines.push(Line::from(vec![
                    key("h "),
                    dim(format!(
                        "{mark} also remove {} from history.jsonl",
                        util::plural(*count as u64, "prompt", "prompts")
                    )),
                ]));
                lines.push(Line::default());
            }
            lines.push(Line::from(vec![
                key("y"),
                dim(" to the trash (u undoes)   ".into()),
                key("P"),
                dim(" delete forever   ".into()),
                key("esc"),
                dim(" keep".into()),
            ]));
        }
        Confirm::Purge(entry) => {
            lines.extend([
                Line::default(),
                Line::from(util::fit(&format!("Delete “{}” forever?", util::sanitize(&entry.manifest.label)), room)),
                Line::from(dim(format!("{}. This cannot be undone.", util::size(entry.size())))),
                Line::default(),
                Line::from(vec![key("y"), dim(" delete   ".into()), key("esc"), dim(" keep".into())]),
            ]);
        }
        Confirm::Empty => {
            let size: u64 = app.trash.iter().map(|e| e.size()).sum();
            lines.extend([
                Line::default(),
                Line::from(format!("Empty the trash: {} entries, {}?", app.trash.len(), util::size(size))),
                Line::from(dim("This cannot be undone.".into())),
                Line::default(),
                Line::from(vec![key("y"), dim(" empty   ".into()), key("esc"), dim(" keep".into())]),
            ]);
        }
    }
    let inner = popup_box(app, frame.buffer_mut(), body, width, lines.len() as u16 + 2, "confirm", p.removed);
    put(frame.buffer_mut(), inner, &lines);
}

fn draw_export(app: &App, frame: &mut Frame, body: Rect, form: &ExportForm) {
    let p = app.palette;
    let inner = popup_box(app, frame.buffer_mut(), body, 78, EXPORT_FIELDS as u16 + 7, "export to HTML", p.accent);
    let buf = frame.buffer_mut();
    let width = inner.width as usize;
    let chosen = &theme::all()[form.theme];
    let check = |on: bool| if on { "[x]" } else { "[ ]" };
    let o = &form.options;
    let rows = [
        format!("theme      ‹ {} ›", chosen.label),
        format!("{} thinking", check(o.thinking)),
        format!("{} tool calls and results", check(o.tools)),
        format!("{} subagent transcripts", check(o.subagents)),
        format!("{} images", check(o.images)),
        format!("{} whole outputs (else 400 lines each)", check(o.full_output)),
        format!("{} redact credentials and home path", check(o.redact)),
    ];
    buf.set_line(
        inner.x,
        inner.y,
        &Line::from(span(
            util::fit(&util::sanitize(&form.title), width),
            Style::default().add_modifier(Modifier::BOLD),
        )),
        inner.width,
    );
    for (i, text) in rows.iter().enumerate() {
        let y = inner.y + 2 + i as u16;
        if y >= inner.bottom() {
            return;
        }
        let on = form.field == i;
        let style = Style::default().fg(if on { p.accent } else { p.fg });
        buf.set_stringn(inner.x, y, format!("{} {text}", if on { "▶" } else { " " }), width, style);
    }
    let y = inner.y + 2 + rows.len() as u16;
    let on = form.field == EXPORT_FIELDS - 1;
    if y + 3 < inner.bottom() {
        let swatch = theme::Palette::new(chosen, true);
        let sample = Line::from(vec![
            span("  ", Style::default()),
            span(" ❯ you ", Style::default().fg(swatch.accent).bg(swatch.bg)),
            span(" ● Tool ", Style::default().fg(swatch.accent2).bg(swatch.bg)),
            span(" ⎿ result ", Style::default().fg(swatch.accent3).bg(swatch.bg)),
            span(" text ", Style::default().fg(swatch.fg).bg(swatch.bg)),
        ]);
        buf.set_line(inner.x, y, &sample, inner.width);
        let label = if on { "▶ save to " } else { "  save to " };
        buf.set_string(inner.x, y + 1, label, Style::default().fg(if on { p.accent } else { p.fg }));
        let room = width.saturating_sub(11);
        let path = &form.path.text;
        let before: String = path.chars().take(form.path.cursor).collect();
        let shown = if on && util::width(&before) < room { util::fit(path, room) } else { util::fit_left(path, room) };
        buf.set_stringn(inner.x + 10, y + 1, &shown, room, Style::default().fg(p.fg).bg(p.code_bg));
        buf.set_stringn(
            inner.x,
            y + 3,
            "↑↓ choose · space toggle · ←→ theme · ↵ export · esc cancel",
            width,
            Style::default().fg(p.faint),
        );
        if on {
            let column = if util::width(&before) < room { util::width(&before) } else { util::width(&shown) };
            frame.set_cursor_position(Position::new(inner.x + 10 + column as u16, y + 1));
        }
    }
}

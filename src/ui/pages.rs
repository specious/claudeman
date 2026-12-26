//! What the side panel says about the selection, and the statistics page.

use std::fs;
use std::path::Path;

use jiff::civil::Date;
use jiff::{ToSpan, ZonedDateTime};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::markdown;
use super::preview;
use super::text::{para, row, span, wrap};
use super::{App, View};
use crate::library;
use crate::scan::{Project, Session};
use crate::stats;
use crate::theme::Palette;
use crate::util;

fn title(text: &str, p: &Palette, width: usize) -> Vec<Line<'static>> {
    para(text, Style::default().fg(p.accent).add_modifier(Modifier::BOLD), width, 0)
}

fn heading(text: &str, p: &Palette, width: usize) -> Line<'static> {
    let used = util::width(text) + 4;
    Line::from(vec![
        span("── ", Style::default().fg(p.border)),
        span(text.to_string(), Style::default().fg(p.accent2).add_modifier(Modifier::BOLD)),
        span(format!(" {}", "─".repeat(width.saturating_sub(used))), Style::default().fg(p.border)),
    ])
}

fn field(name: &str, value: impl Into<String>, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let first = [span(format!("{name:<10}"), Style::default().fg(p.faint))];
    let rest = [Span::raw(" ".repeat(10))];
    let value = util::sanitize(&value.into());
    wrap(&[span(value, Style::default().fg(p.fg))], width, &first, &rest, false)
}

fn session_page(app: &App, s: &Session, width: usize) -> Vec<Line<'static>> {
    let p = &app.palette;
    let mut out = title(&s.title(), p, width);
    if let Some(live) = app.live.get(&s.id) {
        let name = live.name.as_deref().map(|n| format!(" · {n}")).unwrap_or_default();
        out.push(Line::from(span(
            format!("● running · pid {} · {}{}", live.pid, live.status, util::sanitize(&name)),
            Style::default().fg(p.added),
        )));
    }
    out.push(Line::default());
    out.extend(field("project", app.project_label(&s.project), p, width));
    out.extend(field("id", s.id.clone(), p, width));
    let Some(x) = &s.summary else {
        out.push(Line::default());
        out.push(Line::from(span("reading…", Style::default().fg(p.faint))));
        return out;
    };
    if let Some(cwd) = &x.cwd {
        out.extend(field("directory", util::tilde(Path::new(cwd), &app.env.home), p, width));
    }
    if let Some(branch) = &x.branch {
        out.extend(field("branch", branch.clone(), p, width));
    }
    if x.started > 0 {
        let span_text =
            format!("{} → {} ({} ago)", util::date_time(x.started), util::date_time(x.ended), util::age(x.ended));
        out.extend(field("when", span_text, p, width));
    }
    if !x.models.is_empty() {
        let version = x.version.as_ref().map(|v| format!(" · v{v}")).unwrap_or_default();
        out.extend(field("model", x.models.join(", ") + &version, p, width));
    }
    let usage = x.usage();
    out.extend(field(
        "turns",
        [
            util::plural(x.n_prompts.into(), "prompt", "prompts"),
            util::plural(x.replies.len() as u64, "reply", "replies"),
            util::plural(x.n_tools().into(), "tool call", "tool calls"),
            util::plural(x.subagents.into(), "subagent", "subagents"),
        ]
        .join(" · "),
        p,
        width,
    ));
    out.extend(field(
        "tokens",
        format!(
            "{} in · {} out · {} cache read · {} cache write",
            util::count(usage.input),
            util::count(usage.output),
            util::count(usage.cache_read),
            util::count(usage.cache_write)
        ),
        p,
        width,
    ));
    let mut spent = Vec::new();
    if let Some(cost) = x.cost {
        spent.push(format!("${cost:.2}"));
    }
    if x.active_ms > 0 {
        spent.push(format!("{} working", util::duration(x.active_ms)));
    }
    if x.lines_added + x.lines_removed > 0 {
        spent.push(format!("+{} −{} lines", x.lines_added, x.lines_removed));
    }
    if !spent.is_empty() {
        out.extend(field("spent", spent.join(" · "), p, width));
    }
    out.extend(field("on disk", format!("{} ({} transcript)", util::size(s.disk), util::size(s.size)), p, width));

    if !x.tools.is_empty() {
        let mut tools: Vec<_> = x.tools.iter().collect();
        tools.sort_by(|a, b| b.1.cmp(a.1));
        let text = tools.iter().take(8).map(|(n, c)| format!("{n} {c}")).collect::<Vec<_>>().join(" · ");
        out.extend(field("tools", text, p, width));
    }
    if !x.prompts.is_empty() {
        out.push(Line::default());
        out.push(heading("prompts", p, width));
        for (_, text) in &x.prompts {
            let first = [span("❯ ", Style::default().fg(p.accent))];
            let lines =
                wrap(&[span(text.clone(), Style::default().fg(p.fg))], width, &first, &[Span::raw("  ")], false);
            out.extend(lines.into_iter().take(3));
        }
        if x.n_prompts as usize > x.prompts.len() {
            let more = x.n_prompts as usize - x.prompts.len();
            out.push(Line::from(span(format!("  … {more} more"), Style::default().fg(p.faint))));
        }
    }
    if let Some(reply) = &x.last_reply {
        out.push(Line::default());
        out.push(heading("last reply", p, width));
        out.extend(markdown::render(reply, p, width, 0));
    }
    out
}

fn project_page(app: &App, project: &Project, width: usize) -> Vec<Line<'static>> {
    let p = &app.palette;
    let mut out = title(&project.label.clone(), p, width);
    out.push(Line::default());
    let sessions: Vec<&Session> = app.sessions.iter().filter(|s| s.project == project.name).collect();
    if let Some(cwd) = &project.cwd {
        let gone = if project.gone { "  (no longer there)" } else { "" };
        out.extend(field("directory", util::tilde(Path::new(cwd), &app.env.home) + gone, p, width));
    }
    out.extend(field("folder", project.name.clone(), p, width));
    if let Some(alias) = &project.alias {
        out.extend(field("alias of", util::tilde(Path::new(alias), &app.env.home), p, width));
    }
    out.extend(field("sessions", sessions.len().to_string(), p, width));
    out.extend(field("memories", project.memories.to_string(), p, width));
    let disk = app.sizes.get(&project.dir).copied().unwrap_or_default();
    out.extend(field("on disk", util::size(disk), p, width));
    let read: Vec<_> = sessions.iter().filter_map(|s| s.summary.as_ref()).collect();
    let started = read.iter().map(|x| x.started).filter(|&t| t > 0).min().unwrap_or(0);
    let ended = read.iter().map(|x| x.ended).max().unwrap_or(0);
    if started > 0 {
        out.extend(field("active", format!("{} → {}", util::date_time(started), util::date_time(ended)), p, width));
    }
    if !read.is_empty() {
        let prompts: u64 = read.iter().map(|x| x.n_prompts as u64).sum();
        let tools: u64 = read.iter().map(|x| x.n_tools() as u64).sum();
        let turns = format!(
            "{} · {}",
            util::plural(prompts, "prompt", "prompts"),
            util::plural(tools, "tool call", "tool calls")
        );
        out.extend(field("turns", turns, p, width));
        let tokens: u64 = read.iter().map(|x| x.usage().output).sum();
        out.extend(field("tokens", format!("{} out", util::count(tokens)), p, width));
    }
    let cost: f64 = read.iter().filter_map(|x| x.cost).sum();
    if cost > 0.0 {
        out.extend(field("recorded", format!("${cost:.2}"), p, width));
    }
    let working: u64 = read.iter().map(|x| x.active_ms).sum();
    if working > 0 {
        out.extend(field("working", util::duration(working), p, width));
    }
    let index = project.dir.join("memory/MEMORY.md");
    if index.is_file() {
        out.push(Line::default());
        out.push(heading("MEMORY.md  (e edits)", p, width));
        out.extend(preview::file(&index, p, width, app.reveal));
    }
    out
}

fn file_head(path: &Path, about: &str, app: &App, width: usize) -> Vec<Line<'static>> {
    let p = &app.palette;
    let mut out = vec![Line::from(span(
        util::fit_left(&util::tilde(path, &app.env.home), width),
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD),
    ))];
    if !about.is_empty() {
        out.extend(para(about, Style::default().fg(p.dim).add_modifier(Modifier::ITALIC), width, 0));
    }
    if let Ok(meta) = fs::symlink_metadata(path) {
        let size = app.sizes.get(path).copied().filter(|_| meta.is_dir()).unwrap_or(meta.len());
        let changed = util::mtime_ms(&meta);
        out.push(Line::from(span(
            format!("{} · changed {} ({} ago)", util::size(size), util::date_time(changed), util::age(changed)),
            Style::default().fg(p.faint),
        )));
    }
    out.push(Line::from(span("─".repeat(width), Style::default().fg(p.border))));
    out
}

/// The content of the preview pane, and a key that says when to build it again.
pub fn preview_key(app: &App) -> String {
    let selection = match app.view {
        View::Projects if app.pane == 0 => app.selected_project().map(|p| p.name.clone()),
        View::Projects | View::Sessions => app
            .selected_session()
            .map(|s| format!("{}{}{}", s.path.display(), s.summary.is_some(), app.live.contains_key(&s.id))),
        View::History => app.selected_history().map(|h| format!("{}{}", h.ts, h.session)),
        View::Stats => Some("stats".into()),
        _ => app.selected_path().map(|p| p.display().to_string()),
    };
    format!(
        "{:?}|{}|{}|{}|{:?}",
        app.view,
        app.pane == 0 && app.view == View::Projects,
        app.theme,
        app.reveal,
        selection
    )
}

pub fn preview(app: &App, width: usize) -> Vec<Line<'static>> {
    let p = &app.palette;
    let empty = |text: &str| vec![Line::from(span(text.to_string(), Style::default().fg(p.faint)))];
    match app.view {
        View::Projects if app.pane == 0 => match app.selected_project() {
            Some(project) => project_page(app, project, width),
            None => empty("no projects yet"),
        },
        View::Projects | View::Sessions => match app.selected_session() {
            Some(s) => session_page(app, s, width),
            None => empty("no sessions"),
        },
        View::Memory | View::Config => {
            let Some(item) = app.selected_item() else { return empty("nothing here") };
            let mut out = file_head(&item.path, "", app, width);
            out.extend(preview::file(&item.path, p, width, app.reveal));
            out
        }
        View::Files => {
            let Some(node) = app.selected_node() else { return empty("nothing here") };
            let (tag, about) = match &node.root {
                Some(root) => ("", root.about.to_string()),
                None => library::describe(&app.env, &node.path)
                    .map(|(tag, about)| (tag, about.to_string()))
                    .unwrap_or_default(),
            };
            let about = match tag {
                "yours" => format!("Yours to edit. {about}"),
                "secret" => format!("Secret. {about}"),
                "cache" => format!("Cache. {about}"),
                "keep" => format!("Keep. {about}"),
                "legacy" => format!("No longer written. {about}"),
                _ => about,
            };
            let mut out = file_head(&node.path, &about, app, width);
            if let Some(session) = app.sessions.iter().find(|s| s.path == node.path) {
                out.extend(session_page(app, session, width));
                out.push(Line::default());
                out.push(heading("records", p, width));
            }
            out.extend(preview::file(&node.path, p, width, app.reveal));
            out
        }
        View::History => {
            let Some(h) = app.selected_history() else { return empty("no prompt history") };
            let mut out = field("when", format!("{} ({} ago)", util::date_time(h.ts), util::age(h.ts)), p, width);
            out.extend(field("project", util::tilde(Path::new(&h.project), &app.env.home), p, width));
            let session = app.sessions.iter().find(|s| s.id == h.session);
            out.extend(field(
                "session",
                session.map_or_else(|| format!("{} (no longer on disk)", h.session), Session::title),
                p,
                width,
            ));
            out.push(Line::default());
            out.push(heading("prompt", p, width));
            out.extend(para(&h.text, Style::default().fg(p.fg), width, 0));
            out
        }
        View::Trash => {
            let Some(entry) = app.selected_trash() else {
                return empty("The trash is empty. Deleted sessions wait here until you empty it.");
            };
            let mut out = title(&util::sanitize(&entry.manifest.label), p, width);
            out.push(Line::default());
            out.extend(field("deleted", util::date_time(entry.manifest.deleted), p, width));
            out.extend(field("size", util::size(entry.size()), p, width));
            let history: usize = entry.manifest.history.iter().map(|(_, l)| l.len()).sum();
            if history > 0 {
                out.extend(field("history", format!("{history} prompts taken out"), p, width));
            }
            out.push(Line::default());
            out.push(heading("u puts these back", p, width));
            for item in &entry.manifest.items {
                out.extend(para(&util::tilde(&item.original, &app.env.home), Style::default().fg(p.dim), width, 0));
            }
            out
        }
        View::Stats => stats_page(app, width),
    }
}

// ---------------------------------------------------------------------------
// Statistics
// ---------------------------------------------------------------------------

fn bar(share: f64, width: usize) -> String {
    const PARTS: [&str; 8] = ["", "▏", "▎", "▍", "▌", "▋", "▊", "▉"];
    let eighths = (share.clamp(0.0, 1.0) * width as f64 * 8.0).round() as usize;
    let eighths = if share > 0.0 { eighths.max(1) } else { 0 };
    let text = "█".repeat(eighths / 8) + PARTS[eighths % 8];
    format!("{text:<width$}")
}

fn chart(out: &mut Vec<Line<'static>>, items: &[(String, u64, String)], color: Color, p: &Palette, width: usize) {
    let most = items.iter().map(|i| i.1).max().unwrap_or(0).max(1);
    let label = items.iter().map(|i| util::width(&i.0)).max().unwrap_or(0).min(width / 3);
    let value = items.iter().map(|i| util::width(&i.2)).max().unwrap_or(0);
    let room = width.saturating_sub(label + value + 6).min(70);
    for (name, amount, text) in items {
        let name = util::fit(name, label);
        out.push(Line::from(vec![
            span(format!("  {name}{} ", " ".repeat(label - util::width(&name))), Style::default().fg(p.fg)),
            span(bar(*amount as f64 / most as f64, room), Style::default().fg(color)),
            span(format!(" {text:>value$}"), Style::default().fg(p.dim)),
        ]));
    }
}

fn tiles(out: &mut Vec<Line<'static>>, items: &[(String, &str)], p: &Palette, width: usize) {
    const TILE: usize = 18;
    let per_row = (width / (TILE + 1)).max(1);
    for chunk in items.chunks(per_row) {
        let border = Style::default().fg(p.border);
        let mut lines: [Vec<Span>; 4] = Default::default();
        for (value, label) in chunk {
            let inner = TILE - 2;
            let centre = |text: &str| {
                let text = util::fit(text, inner);
                let pad = inner - util::width(&text);
                format!("{}{text}{}", " ".repeat(pad / 2), " ".repeat(pad - pad / 2))
            };
            lines[0].push(span(format!("╭{}╮ ", "─".repeat(inner)), border));
            lines[1].extend([
                span("│", border),
                span(centre(value), Style::default().fg(p.accent).add_modifier(Modifier::BOLD)),
                span("│ ", border),
            ]);
            lines[2].extend([span("│", border), span(centre(label), Style::default().fg(p.faint)), span("│ ", border)]);
            lines[3].push(span(format!("╰{}╯ ", "─".repeat(inner)), border));
        }
        out.extend(lines.map(Line::from));
    }
}

/// A calendar of replies per day, one column per week.
fn calendar(
    out: &mut Vec<Line<'static>>,
    days: &std::collections::BTreeMap<Date, (u64, u64)>,
    p: &Palette,
    width: usize,
) {
    let today = ZonedDateTime::now().date();
    let monday = today - i64::from(today.weekday().to_monday_zero_offset()).days();
    let first = days.keys().next().copied().unwrap_or(today);
    let spanned = (first.until(monday).map_or(0, |s| s.get_days()).max(0) as usize).div_ceil(7) + 1;
    let weeks = spanned.clamp(12, 53).min(width.saturating_sub(8) / 2).max(1);
    let start = monday - (weeks as i64 - 1).weeks();
    let most = days.values().map(|d| d.0).max().unwrap_or(1).max(1) as f64;

    let mut months = vec![' '; weeks * 2 + 3];
    let mut previous = 0;
    let mut free = 0;
    for week in 0..weeks {
        let day = start + (week as i64).weeks();
        if day.month() != previous && week * 2 >= free {
            for (i, c) in day.strftime("%b").to_string().chars().enumerate() {
                if let Some(slot) = months.get_mut(week * 2 + i) {
                    *slot = c;
                }
            }
            previous = day.month();
            free = week * 2 + 4;
        }
    }
    out.push(Line::from(span(format!("      {}", months.iter().collect::<String>()), Style::default().fg(p.faint))));
    for weekday in 0..7 {
        let name = ["Mon", "", "Wed", "", "Fri", "", "Sun"][weekday];
        let mut spans = vec![span(format!("  {name:<4}"), Style::default().fg(p.faint))];
        for week in 0..weeks {
            let day = start + ((week * 7 + weekday) as i64).days();
            if day > today {
                spans.push(Span::raw("  "));
                continue;
            }
            let replies = days.get(&day).map_or(0, |d| d.0);
            let level = if replies == 0 { 0 } else { ((replies as f64 / most).sqrt() * 4.0).ceil() as usize };
            spans.push(span("■ ", Style::default().fg(p.heat[level.min(4)])));
        }
        out.push(Line::from(spans));
    }
}

fn stats_page(app: &App, width: usize) -> Vec<Line<'static>> {
    let p = &app.palette;
    let s = stats::gather(&app.sessions);
    let mut out = Vec::new();
    let size_of = |path: &Path| app.sizes.get(path).copied().unwrap_or(0);
    let claude: u64 = app.env.claude_dirs.iter().map(|d| size_of(d)).sum();

    let mut figures = vec![
        (if app.sizes.is_empty() { "…".into() } else { util::size(claude) }, "on disk"),
        (s.sessions.to_string(), "sessions"),
        (app.projects.len().to_string(), "projects"),
        (util::count(s.prompts), "prompts"),
        (util::count(s.replies), "replies"),
        (util::count(s.tool_calls), "tool calls"),
        (util::count(s.subagents), "subagents"),
        (util::count(s.usage.output), "tokens out"),
        (util::count(s.usage.total()), "tokens in all"),
    ];
    if s.costed > 0 {
        figures.push((format!("${:.0}", s.cost), "recorded cost"));
    }
    if s.active_ms > 0 {
        figures.push((util::duration(s.active_ms), "Claude working"));
    }
    if s.lines_added > 0 {
        figures.push((format!("+{}", util::count(s.lines_added)), "lines added"));
    }
    tiles(&mut out, &figures, p, width);
    if s.read < s.sessions {
        out.push(Line::from(span(
            format!("reading sessions… {}/{}", s.read, s.sessions),
            Style::default().fg(p.accent3),
        )));
    }

    if !s.days.is_empty() {
        out.push(Line::default());
        out.push(heading("activity, replies per day", p, width));
        calendar(&mut out, &s.days, p, width);
        let most = s.hours.iter().copied().max().unwrap_or(0).max(1);
        let bars: String = s
            .hours
            .iter()
            .map(|&h| {
                let level = (h * 8).div_ceil(most) as usize;
                let c = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█'][level.min(8)];
                format!("{c}{c}")
            })
            .collect();
        out.push(Line::default());
        out.push(Line::from(vec![
            span("  hour  ", Style::default().fg(p.faint)),
            span(bars, Style::default().fg(p.accent2)),
        ]));
        out.push(Line::from(span(
            "        0     3     6     9     12    15    18    21",
            Style::default().fg(p.faint),
        )));
    }

    if !s.models.is_empty() {
        out.push(Line::default());
        out.push(heading("tokens by model", p, width));
        let name = s.models.keys().map(String::len).max().unwrap_or(0).min(width / 2).max(8);
        // Five columns of figures where they fit, else the first three.
        let wide = width >= name + 2 + 5 * 12;
        let cells = |values: [String; 5]| {
            let take = if wide { 5 } else { 3 };
            values.iter().take(take).map(|v| format!("{v:>12}")).collect::<String>()
        };
        let head = ["replies", "input", "output", "cache read", "cache write"].map(str::to_string);
        out.push(Line::from(span(format!("  {:<name$}{}", "", cells(head)), Style::default().fg(p.faint))));
        let mut models: Vec<_> = s.models.iter().collect();
        models.sort_by_key(|(_, (_, u))| std::cmp::Reverse(u.total()));
        for (model, (replies, u)) in models {
            let values = [*replies, u.input, u.output, u.cache_read, u.cache_write].map(util::count);
            out.push(Line::from(vec![
                span(format!("  {:<name$}", util::fit(model, name)), Style::default().fg(p.accent2)),
                span(cells(values), Style::default().fg(p.fg)),
            ]));
        }
    }

    if !app.sizes.is_empty() {
        out.push(Line::default());
        out.push(heading("size on disk, inside the Claude directory", p, width));
        let dir = app.env.claude_dir();
        let mut parts: Vec<(String, u64)> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let size = app.sizes.get(&e.path()).copied().unwrap_or(0);
                (e.file_name().to_string_lossy().into_owned(), size)
            })
            .filter(|(_, size)| *size > 0)
            .collect();
        parts.sort_by_key(|x| std::cmp::Reverse(x.1));
        let rest: u64 = parts.iter().skip(10).map(|x| x.1).sum();
        parts.truncate(10);
        if rest > 0 {
            parts.push(("everything else".into(), rest));
        }
        let items: Vec<_> = parts.into_iter().map(|(n, v)| (util::sanitize(&n), v, util::size(v))).collect();
        chart(&mut out, &items, p.accent, p, width);

        let others: Vec<_> = app
            .env
            .roots()
            .into_iter()
            .filter(|r| !app.env.claude_dirs.contains(&r.path))
            .map(|r| {
                let size = size_of(&r.path);
                (format!("{}  {}", r.label, util::tilde(&r.path, &app.env.home)), size, util::size(size))
            })
            .filter(|x| x.1 > 0)
            .collect();
        if !others.is_empty() {
            out.push(Line::default());
            out.push(heading("elsewhere on this machine", p, width));
            chart(&mut out, &others, p.accent3, p, width);
        }
    }

    let mut projects: Vec<_> = s.projects.iter().collect();
    projects.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
    if !projects.is_empty() {
        out.push(Line::default());
        out.push(heading("sessions by project", p, width));
        let items: Vec<_> = projects
            .iter()
            .take(10)
            .map(|(name, (n, size))| (app.project_label(name), *size, format!("{} · {n:>3}", util::size(*size))))
            .collect();
        chart(&mut out, &items, p.accent2, p, width);
    }

    let mut largest: Vec<&Session> = app.sessions.iter().collect();
    largest.sort_by_key(|x| std::cmp::Reverse(x.disk));
    if !largest.is_empty() {
        out.push(Line::default());
        out.push(heading("largest sessions", p, width));
        for x in largest.iter().take(8) {
            out.push(row(
                vec![
                    span(format!("  {}", util::sanitize(&x.title())), Style::default().fg(p.fg)),
                    span(format!("  {}", app.project_label(&x.project)), Style::default().fg(p.faint)),
                ],
                vec![span(format!("{:>6}", util::size(x.disk)), Style::default().fg(p.accent3))],
                width.min(110),
            ));
        }
    }

    let mut tools: Vec<_> = s.tools.iter().collect();
    tools.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    if !tools.is_empty() {
        out.push(Line::default());
        out.push(heading("tools", p, width));
        let items: Vec<_> = tools.iter().take(14).map(|(n, c)| (util::sanitize(n), **c, util::count(**c))).collect();
        chart(&mut out, &items, p.accent3, p, width);
    }

    // Claude Code's own running totals also count sessions since swept away.
    if let Ok(bytes) = fs::read(app.env.claude_dir().join("stats-cache.json"))
        && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
    {
        out.push(Line::default());
        out.push(heading("Claude Code's own totals (stats-cache.json)", p, width));
        let number = |key: &str| v[key].as_u64().map(util::count).unwrap_or_else(|| "?".into());
        let since = v["firstSessionDate"].as_str().map(util::parse_time).unwrap_or(0);
        let text = format!(
            "{} sessions · {} messages · since {} · last computed {}",
            number("totalSessions"),
            number("totalMessages"),
            util::local(since).map(|t| t.strftime("%Y-%m-%d").to_string()).unwrap_or_else(|| "?".into()),
            v["lastComputedDate"].as_str().unwrap_or("?"),
        );
        out.extend(para(&text, Style::default().fg(p.dim), width, 2));
    }
    out
}

//! What the side panel says about the selection, and the statistics page.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use jiff::civil::Date;
use jiff::{ToSpan, ZonedDateTime};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::draw::SOON;
use super::markdown;
use super::preview;
use super::replies;
use super::text::{para, plain, row, span, wrap};
use super::{App, View};
use crate::cleanup::{Category, Kind};
use crate::library;
use crate::retention;
use crate::scan::{Project, Session, Summary};
use crate::stats;
use crate::theme::Palette;
use crate::util;

/// The most of one reply the history preview lays out, in characters.
const REPLY_SHOWN: usize = 20_000;

/// What the preview pane shows.
#[derive(Default)]
pub struct Page {
    pub lines: Vec<Line<'static>>,
    /// The lines a click copies something from, and what.
    copy: Vec<(usize, String)>,
    /// A session whose replies the page is waiting for.
    pub want: Option<PathBuf>,
}

impl Page {
    fn of(lines: Vec<Line<'static>>) -> Page {
        Page { lines, ..Page::default() }
    }

    pub fn value(&self, line: usize) -> Option<&str> {
        self.copy.iter().find(|(at, _)| *at == line).map(|(_, value)| value.as_str())
    }

    fn push(&mut self, line: Line<'static>) {
        self.lines.push(line);
    }

    fn extend(&mut self, lines: impl IntoIterator<Item = Line<'static>>) {
        self.lines.extend(lines);
    }

    /// Lines that a click copies `value` from.
    fn copies(&mut self, lines: Vec<Line<'static>>, value: String) {
        let from = self.lines.len();
        self.copy.extend((from..from + lines.len()).map(|at| (at, value.clone())));
        self.lines.extend(lines);
    }

    /// Append another page, its copyable lines still its own.
    fn append(&mut self, other: Page) {
        let from = self.lines.len();
        self.copy.extend(other.copy.into_iter().map(|(at, value)| (from + at, value)));
        self.lines.extend(other.lines);
    }

    /// A blank line, unless one is there already or nothing is above.
    fn gap(&mut self) {
        if self.lines.last().is_some_and(|l| !plain(l).is_empty()) {
            self.push(Line::default());
        }
    }

    /// A section heading, with space around it.
    fn heading(&mut self, text: &str, p: &Palette, width: usize) {
        let used = util::width(text) + 4;
        self.gap();
        self.push(Line::from(vec![
            span("── ", Style::default().fg(p.border)),
            span(text.to_string(), Style::default().fg(p.accent2).add_modifier(Modifier::BOLD)),
            span(format!(" {}", "─".repeat(width.saturating_sub(used))), Style::default().fg(p.border)),
        ]));
        self.push(Line::default());
    }

    fn field(&mut self, name: &str, value: impl Into<String>, p: &Palette, width: usize) {
        self.lines.extend(field(name, &value.into(), Style::default().fg(p.fg), p, width));
    }

    /// A field a click copies: `whole`, which may say more than what is shown.
    fn copyable(&mut self, name: &str, shown: impl Into<String>, whole: impl Into<String>, p: &Palette, width: usize) {
        let style = Style::default().fg(p.fg).add_modifier(Modifier::UNDERLINED);
        let lines = field(name, &shown.into(), style, p, width);
        let (from, whole) = (self.lines.len(), whole.into());
        self.copy.extend((from..from + lines.len()).map(|at| (at, whole.clone())));
        self.lines.extend(lines);
    }
}

fn field(name: &str, value: &str, style: Style, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let first = [span(format!("{name:<10}"), Style::default().fg(p.faint))];
    let rest = [Span::raw(" ".repeat(10))];
    wrap(&[span(util::sanitize(value), style)], width, &first, &rest, false)
}

fn title(text: &str, p: &Palette, width: usize) -> Page {
    Page::of(para(text, Style::default().fg(p.accent).add_modifier(Modifier::BOLD), width, 0))
}

fn session_page(app: &App, s: &Session, width: usize) -> Page {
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
    out.field("project", app.project_label(&s.project), p, width);
    out.copyable("id", s.id.clone(), s.id.clone(), p, width);
    let Some(x) = &s.summary else {
        out.push(Line::default());
        out.push(Line::from(span("reading…", Style::default().fg(p.faint))));
        return out;
    };
    if let Some(cwd) = &x.cwd {
        out.copyable("directory", util::tilde(Path::new(cwd), &app.env.home), cwd.clone(), p, width);
    }
    if let Some(branch) = &x.branch {
        out.copyable("branch", branch.clone(), branch.clone(), p, width);
    }
    if x.started > 0 {
        let span_text =
            format!("{} → {} ({} ago)", util::date_time(x.started), util::date_time(x.ended), util::age(x.ended));
        out.field("when", span_text, p, width);
    }
    if !app.live.contains_key(&s.id) {
        out.field("ended", x.ending.label(), p, width);
    }
    if !x.models.is_empty() {
        let version = x.version.as_ref().map(|v| format!(" · v{v}")).unwrap_or_default();
        out.field("model", x.models.join(", ") + &version, p, width);
    }
    let usage = x.usage();
    out.field(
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
    );
    out.field(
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
    );
    if x.context_peak > 0 {
        let mut context = format!("{} tokens at the end", util::count(x.context));
        if x.context_peak > x.context {
            context += &format!(" · {} at most", util::count(x.context_peak));
        }
        if x.compactions > 0 {
            let times = util::plural(x.compactions.into(), "time", "times");
            context += &format!(" · compacted {times}");
        }
        out.field("context", context, p, width);
    }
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
        out.field("spent", spent.join(" · "), p, width);
    }
    if let Some(changes) = changes(x) {
        out.field("changed", changes, p, width);
    }
    if app.is_kept(&s.id) {
        out.field("kept", "claudeman holds its files; it outlasts a cleanup", p, width);
    } else if let Some(days) = app.days_left(s) {
        let color = if days <= SOON { p.removed } else { p.fg };
        let when = if days == 0 { "at any time now".into() } else { format!("in {days} days") };
        let text = format!("Claude Code may delete it {when} · K keeps it");
        out.lines.extend(field("cleanup", &text, Style::default().fg(color), p, width));
    }
    out.field("on disk", format!("{} ({} transcript)", util::size(s.disk), util::size(s.size)), p, width);
    out.copyable("file", util::tilde(&s.path, &app.env.home), s.path.display().to_string(), p, width);

    if !x.tools.is_empty() {
        let mut tools: Vec<_> = x.tools.iter().collect();
        tools.sort_by(|a, b| b.1.cmp(a.1));
        let text = tools.iter().take(8).map(|(n, c)| format!("{n} {c}")).collect::<Vec<_>>().join(" · ");
        out.field("tools", text, p, width);
    }
    if app.reply_above {
        last_reply(&mut out, x, p, width);
    }
    if !x.commits.is_empty() || !x.pushed.is_empty() || x.unfound > 0 {
        out.heading("commits", p, width);
        for commit in &x.commits {
            let amended = if commit.amended { "  (amended)" } else { "" };
            let short = commit.sha.get(..7).unwrap_or(&commit.sha);
            let spans = [
                span(short.to_string(), Style::default().fg(p.accent3).add_modifier(Modifier::UNDERLINED)),
                Span::raw(" "),
                span(util::sanitize(&commit.subject) + amended, Style::default().fg(p.fg)),
            ];
            let lines = wrap(&spans, width, &[], &[Span::raw("        ")], false);
            out.copies(lines, commit.sha.clone());
        }
        if x.unfound > 0 {
            let what = util::plural(x.unfound.into(), "git commit command", "git commit commands");
            let text = format!("{what} with no commit to be found now");
            out.extend(para(&text, Style::default().fg(p.faint), width, 0));
        }
        if !x.pushed.is_empty() {
            let text = format!("pushed {}", util::sanitize(&x.pushed.join(", ")));
            out.extend(para(&text, Style::default().fg(p.dim), width, 0));
        }
    }
    if !x.files.is_empty() || !x.noticed.is_empty() {
        out.heading("files changed", p, width);
        files_changed(&mut out, app, x, width);
    }
    if !x.prompts.is_empty() {
        out.heading("prompts", p, width);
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
    if !app.reply_above {
        last_reply(&mut out, x, p, width);
    }
    out
}

fn last_reply(out: &mut Page, x: &Summary, p: &Palette, width: usize) {
    if let Some(reply) = &x.last_reply {
        out.heading("last reply", p, width);
        out.extend(markdown::render(reply, p, width, 0));
    }
}

/// How much a session changed, in one line.
fn changes(x: &Summary) -> Option<String> {
    let mut parts = Vec::new();
    if !x.files.is_empty() {
        let added: u64 = x.files.iter().map(|f| u64::from(f.added)).sum();
        let removed: u64 = x.files.iter().map(|f| u64::from(f.removed)).sum();
        parts.push(util::plural(x.files.len() as u64, "file", "files"));
        parts.push(format!("+{added} −{removed}"));
    }
    if !x.commits.is_empty() {
        parts.push(util::plural(x.commits.len() as u64, "commit", "commits"));
    }
    if !x.pushed.is_empty() {
        parts.push("pushed".into());
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// Each file with what changed in it. Scratch files outside the session's own
/// directory are only counted.
fn files_changed(out: &mut Page, app: &App, x: &Summary, width: usize) {
    let p = &app.palette;
    let cwd = x.cwd.as_deref().map(Path::new);
    let mine = |path: &Path| cwd.is_some_and(|c| path.starts_with(c));
    let (scratch, mut files): (Vec<_>, Vec<_>) =
        x.files.iter().partition(|f| util::is_temporary(Path::new(&f.path)) && !mine(Path::new(&f.path)));
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let shown = |path: &str| {
        let path = Path::new(path);
        match cwd.and_then(|c| path.strip_prefix(c).ok()) {
            Some(rest) => rest.display().to_string(),
            None => util::tilde(path, &app.env.home),
        }
    };
    for file in files {
        let counts = [
            span(if file.created { "new " } else { "" }, Style::default().fg(p.faint)),
            span(format!("+{}", file.added), Style::default().fg(p.added)),
            span(format!(" −{}", file.removed), Style::default().fg(p.removed)),
        ];
        let room = width.saturating_sub(super::text::spans_width(&counts) + 1);
        let name = util::fit_left(&util::sanitize(&shown(&file.path)), room);
        let line = row(vec![span(name, Style::default().fg(p.fg))], counts.to_vec(), width);
        out.copies(vec![line], file.path.clone());
    }
    if !scratch.is_empty() {
        let what = util::plural(scratch.len() as u64, "temporary file", "temporary files");
        out.extend(para(&format!("and {what}"), Style::default().fg(p.faint), width, 0));
    }
    if !x.noticed.is_empty() {
        out.gap();
        let about = "Also changed on disk while it ran, by a command or by something else:";
        out.extend(para(about, Style::default().fg(p.dim), width, 0));
        let mut noticed: Vec<&String> = x.noticed.iter().collect();
        noticed.sort();
        for path in noticed {
            let name = util::fit_left(&util::sanitize(&shown(path)), width);
            out.copies(vec![Line::from(span(name, Style::default().fg(p.fg)))], path.clone());
        }
    }
}

fn category_page(app: &App, category: &Category, width: usize) -> Page {
    let p = &app.palette;
    let mut out = title(&category.name, p, width);
    out.push(Line::default());
    out.extend(para(category.about, Style::default().fg(p.fg), width, 0));
    out.push(Line::default());
    out.field("items", category.items.len().to_string(), p, width);
    out.field("on disk", util::size(category.size()), p, width);
    if category.kind != Kind::Removed {
        out.push(Line::default());
        let how = "d moves them all to claudeman's trash, where u can bring them back; the room is freed when you \
                   empty it (X in view 8). ↵ looks through them first, and space marks some.";
        out.extend(para(how, Style::default().fg(p.dim), width, 0));
    }

    out.heading("Claude Code's own cleanup", p, width);
    let days = app.retention.days;
    let text = match days {
        None => "Paused: a settings file does not parse, or its cleanupPeriodDays is not a number of days.".to_string(),
        Some(days) if app.retention.off() => {
            format!("Off: cleanupPeriodDays is {days}. Sessions stay until you delete them.")
        }
        Some(days) => format!(
            "It deletes sessions, and the files filed with them, {days} days after they were last written. A turns \
             that off; K on a session keeps that one."
        ),
    };
    let color = if app.retention.off() { p.fg } else { p.removed };
    out.extend(para(&text, Style::default().fg(color), width, 0));
    if app.retention.source == retention::Source::Managed {
        out.extend(para("Your organization's settings decide this.", Style::default().fg(p.dim), width, 0));
    }
    if let Some(days) = days {
        for (project, shorter) in app.own_periods.iter().filter(|(_, own)| *own < days) {
            let text =
                format!("{project} sets {shorter} days. Running claude there cleans up every project after that long.");
            out.push(Line::default());
            out.extend(para(&text, Style::default().fg(p.removed), width, 0));
        }
    }
    out
}

fn cleanup_page(app: &App, width: usize) -> Page {
    let p = &app.palette;
    let empty = |text: &str| Page::of(vec![Line::from(span(text.to_string(), Style::default().fg(p.faint)))]);
    let Some(category) = app.selected_category() else { return empty("nothing to clean up") };
    if app.subject() == 0 {
        return category_page(app, category, width);
    }
    if let Some(s) = app.selected_session() {
        return session_page(app, s, width);
    }
    let Some((_, item)) = app.selected_candidate() else { return empty("nothing matches") };
    if category.kind == Kind::Removed {
        let mut out = title(&util::sanitize(&item.name), p, width);
        out.push(Line::default());
        out.field("last used", format!("{} ({} ago)", util::date_time(item.mtime), util::age(item.mtime)), p, width);
        out.field("kept", util::size(item.size), p, width);
        out.heading("u puts it back", p, width);
        return out;
    }
    let mut out = file_head(&item.path, category.about, app, width);
    out.extend(preview::file(&item.path, p, width, app.reveal));
    out
}

/// The sessions filed under a project's own folder.
fn sessions_in<'a>(app: &'a App, project: &'a Project) -> impl Iterator<Item = &'a Session> {
    app.sessions.iter().filter(move |s| s.path.parent() == Some(project.dir.as_path()))
}

fn project_page(app: &App, at: usize, width: usize) -> Page {
    let p = &app.palette;
    let project = &app.projects[at];
    let mut out = title(&project.label.clone(), p, width);
    out.push(Line::default());
    // A repository's row stands for its worktrees too.
    let sessions: Vec<&Session> = app.members(at).flat_map(|i| sessions_in(app, &app.projects[i])).collect();
    if let Some(w) = &project.worktree {
        let repo = app.project_label(&w.repo);
        out.field("worktree", format!("{} of {repo}", w.name), p, width);
        let newest = sessions.iter().max_by_key(|s| s.when());
        if let Some(branch) = newest.and_then(|s| s.summary.as_ref()?.branch.clone()) {
            out.copyable("branch", branch.clone(), branch, p, width);
        }
    }
    if let Some(cwd) = &project.cwd {
        let gone = match (project.gone, &project.worktree) {
            (true, Some(_)) => "  (removed)",
            (true, None) => "  (no longer there)",
            _ => "",
        };
        out.copyable("directory", util::tilde(Path::new(cwd), &app.env.home) + gone, cwd.clone(), p, width);
    }
    if !project.stand_in {
        out.copyable("folder", project.name.clone(), project.dir.display().to_string(), p, width);
    }
    if let Some(alias) = &project.alias {
        out.copyable("alias of", util::tilde(Path::new(alias), &app.env.home), alias.clone(), p, width);
    }
    let own = sessions_in(app, project).count();
    let count = match sessions.len() - own {
        0 => own.to_string(),
        under => format!("{} · {under} of them in worktrees", sessions.len()),
    };
    out.field("sessions", count, p, width);
    out.field("memories", project.memories.to_string(), p, width);
    let disk: u64 = app.members(at).filter_map(|i| app.sizes.get(&app.projects[i].dir)).sum();
    out.field("on disk", util::size(disk), p, width);
    let read: Vec<_> = sessions.iter().filter_map(|s| s.summary.as_ref()).collect();
    let started = read.iter().map(|x| x.started).filter(|&t| t > 0).min().unwrap_or(0);
    let ended = read.iter().map(|x| x.ended).max().unwrap_or(0);
    if started > 0 {
        out.field("active", format!("{} → {}", util::date_time(started), util::date_time(ended)), p, width);
    }
    if !read.is_empty() {
        let prompts: u64 = read.iter().map(|x| x.n_prompts as u64).sum();
        let tools: u64 = read.iter().map(|x| x.n_tools() as u64).sum();
        let turns = format!(
            "{} · {}",
            util::plural(prompts, "prompt", "prompts"),
            util::plural(tools, "tool call", "tool calls")
        );
        out.field("turns", turns, p, width);
        let tokens: u64 = read.iter().map(|x| x.usage().output).sum();
        out.field("tokens", format!("{} out", util::count(tokens)), p, width);
    }
    let cost: f64 = read.iter().filter_map(|x| x.cost).sum();
    if cost > 0.0 {
        out.field("recorded", format!("${cost:.2}"), p, width);
    }
    let working: u64 = read.iter().map(|x| x.active_ms).sum();
    if working > 0 {
        out.field("working", util::duration(working), p, width);
    }
    if !app.worktrees_of(at).is_empty() {
        out.heading("worktrees", p, width);
        for &i in app.worktrees_of(at) {
            let under = &app.projects[i];
            let Some(w) = &under.worktree else { continue };
            let newest = sessions_in(app, under).map(Session::when).max().unwrap_or(0);
            let count = util::plural(sessions_in(app, under).count() as u64, "session", "sessions");
            let removed = if under.gone { "removed  " } else { "" };
            let color = if under.gone { p.faint } else { p.fg };
            let line = row(
                vec![
                    span("⎇ ", Style::default().fg(p.faint)),
                    span(util::sanitize(&w.name), Style::default().fg(color)),
                ],
                vec![
                    span(removed, Style::default().fg(p.faint)),
                    span(count, Style::default().fg(p.dim)),
                    span(format!("{:>5}", util::age(newest)), Style::default().fg(p.faint)),
                ],
                width,
            );
            let path = under.cwd.clone().unwrap_or_else(|| under.dir.display().to_string());
            out.copies(vec![line], path);
        }
    }
    if let Some(index) = app.memory_index(at) {
        out.heading("MEMORY.md  (e edits)", p, width);
        out.extend(preview::file(&index, p, width, app.reveal));
    }
    out
}

fn file_head(path: &Path, about: &str, app: &App, width: usize) -> Page {
    let p = &app.palette;
    let mut out = Page::of(vec![Line::from(span(
        util::fit_left(&util::tilde(path, &app.env.home), width),
        Style::default().fg(p.accent).add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
    ))]);
    out.copy.push((0, path.display().to_string()));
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
    out.push(Line::default());
    out
}

fn history_page(app: &App, width: usize) -> Page {
    let p = &app.palette;
    let faint = Style::default().fg(p.faint);
    let mut out = Page::default();
    let Some(h) = app.selected_history() else {
        out.push(Line::from(span("no prompt history", faint)));
        return out;
    };
    out.field("when", format!("{} ({} ago)", util::date_time(h.ts), util::age(h.ts)), p, width);
    out.copyable("project", util::tilde(Path::new(&h.project), &app.env.home), h.project.clone(), p, width);
    let session = app.sessions.iter().find(|s| s.id == h.session);
    out.field(
        "session",
        session.map_or_else(|| format!("{} (no longer on disk)", h.session), Session::title),
        p,
        width,
    );
    out.copyable("id", h.session.clone(), h.session.clone(), p, width);
    out.heading("prompt", p, width);
    out.extend(para(&h.text, Style::default().fg(p.fg), width, 0));

    let Some(session) = session else { return out };
    out.want = app.replies.stale(&session.path).then(|| session.path.clone());
    let found = app.replies.get(&session.path).map(|all| replies::find(all, h.ts, &h.text));
    let tools = match found {
        Some(Some(e)) if e.tools > 0 => format!(" · {}", util::plural(e.tools as u64, "tool call", "tool calls")),
        _ => String::new(),
    };
    out.heading(&format!("reply{tools}"), p, width);
    match found {
        None => out.push(Line::from(span("reading…", faint))),
        Some(Some(e)) if !e.reply.is_empty() => {
            let end = e.reply.char_indices().nth(REPLY_SHOWN).map_or(e.reply.len(), |(at, _)| at);
            out.extend(markdown::render(&e.reply[..end], p, width, 0));
            if end < e.reply.len() {
                out.push(Line::from(span("… the reply goes on; ↵ opens the session", faint)));
            }
        }
        Some(_) => out.push(Line::from(span("none is recorded for this prompt", faint))),
    }
    out
}

/// The content of the preview pane, and a key that says when to build it again.
pub fn preview_key(app: &App) -> String {
    let selection = match app.view {
        View::Projects if app.subject() == 0 => app.selected_project().map(|p| p.name.clone()),
        View::Projects | View::Sessions => app
            .selected_session()
            .map(|s| format!("{}{}{}", s.path.display(), s.summary.is_some(), app.live.contains_key(&s.id))),
        View::History => app.selected_history().map(|h| format!("{}{}", h.ts, h.session)),
        View::Stats => Some("stats".into()),
        View::Cleanup if app.subject() == 0 => {
            app.selected_category().map(|c| format!("{:?}{}{}", c.kind, c.items.len(), c.size()))
        }
        View::Cleanup => app.selected_candidate().map(|(_, c)| {
            let read = app.selected_session().is_some_and(|s| s.summary.is_some());
            format!("{}{read}", c.path.display())
        }),
        _ => app.selected_path().map(|p| p.display().to_string()),
    };
    format!(
        "{:?}|{}|{}|{}|{:?}",
        app.view,
        app.subject() == 0 && app.view == View::Projects,
        app.theme,
        app.reveal,
        selection
    )
}

pub fn preview(app: &App, width: usize) -> Page {
    let p = &app.palette;
    let empty = |text: &str| Page::of(vec![Line::from(span(text.to_string(), Style::default().fg(p.faint)))]);
    match app.view {
        View::Projects if app.subject() == 0 => match app.selected_project_at() {
            Some(at) => project_page(app, at, width),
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
                out.append(session_page(app, session, width));
                out.heading("records", p, width);
            }
            out.extend(preview::file(&node.path, p, width, app.reveal));
            out
        }
        View::History => history_page(app, width),
        View::Trash => {
            let Some(entry) = app.selected_trash() else {
                return empty("The trash is empty. Deleted sessions wait here until you empty it.");
            };
            let mut out = title(&util::sanitize(&entry.manifest.label), p, width);
            out.push(Line::default());
            out.field("deleted", util::date_time(entry.manifest.deleted), p, width);
            out.field("size", util::size(entry.size()), p, width);
            let history: usize = entry.manifest.history.iter().map(|(_, l)| l.len()).sum();
            if history > 0 {
                out.field("history", format!("{history} prompts taken out"), p, width);
            }
            out.heading("u puts these back", p, width);
            for item in &entry.manifest.items {
                let lines = para(&util::tilde(&item.original, &app.env.home), Style::default().fg(p.dim), width, 0);
                let (from, whole) = (out.lines.len(), item.original.display().to_string());
                out.copy.extend((from..from + lines.len()).map(|at| (at, whole.clone())));
                out.extend(lines);
            }
            out
        }
        View::Stats => Page::of(stats_page(app, width)),
        View::Cleanup => cleanup_page(app, width),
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
    let mut out = Page::default();
    let size_of = |path: &Path| app.sizes.get(path).copied().unwrap_or(0);
    let claude: u64 = app.env.claude_dirs.iter().map(|d| size_of(d)).sum();

    let mut figures = vec![
        (if app.sizes.is_empty() { "…".into() } else { util::size(claude) }, "on disk"),
        (s.sessions.to_string(), "sessions"),
        (
            app.projects
                .iter()
                .filter(|p| if app.apart { !p.stand_in } else { p.worktree.is_none() })
                .count()
                .to_string(),
            "projects",
        ),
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
    tiles(&mut out.lines, &figures, p, width);
    if s.read < s.sessions {
        out.push(Line::from(span(
            format!("reading sessions… {}/{}", s.read, s.sessions),
            Style::default().fg(p.accent3),
        )));
    }

    if !s.days.is_empty() {
        out.heading("activity, replies per day", p, width);
        calendar(&mut out.lines, &s.days, p, width);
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
        out.heading("tokens by model", p, width);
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
        out.heading("size on disk, inside the Claude directory", p, width);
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
        chart(&mut out.lines, &items, p.accent, p, width);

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
            out.heading("elsewhere on this machine", p, width);
            chart(&mut out.lines, &others, p.accent3, p, width);
        }
    }

    let mut together: HashMap<&str, (usize, u64)> = HashMap::new();
    for (name, &(count, size)) in &s.projects {
        let found = together.entry(app.repo_name(name)).or_default();
        *found = (found.0 + count, found.1 + size);
    }
    let mut projects: Vec<_> = together.into_iter().collect();
    projects.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(b.0)));
    if !projects.is_empty() {
        out.heading("sessions by project", p, width);
        let items: Vec<_> = projects
            .iter()
            .take(10)
            .map(|(name, (n, size))| (app.project_label(name), *size, format!("{} · {n:>3}", util::size(*size))))
            .collect();
        chart(&mut out.lines, &items, p.accent2, p, width);
    }

    let mut largest: Vec<&Session> = app.sessions.iter().collect();
    largest.sort_by_key(|x| std::cmp::Reverse(x.disk));
    if !largest.is_empty() {
        out.heading("largest sessions", p, width);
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
        out.heading("tools", p, width);
        let items: Vec<_> = tools.iter().take(14).map(|(n, c)| (util::sanitize(n), **c, util::count(**c))).collect();
        chart(&mut out.lines, &items, p.accent3, p, width);
    }

    // Claude Code's own running totals also count sessions since swept away.
    if let Ok(bytes) = fs::read(app.env.claude_dir().join("stats-cache.json"))
        && let Ok(v) = serde_json::from_slice::<Value>(&bytes)
    {
        out.heading("Claude Code's own totals (stats-cache.json)", p, width);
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
    out.lines
}

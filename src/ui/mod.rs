//! The terminal interface: what is on screen and what the keys do.

mod about;
mod clean;
mod content;
mod draw;
mod files;
mod groups;
mod help;
mod layout;
pub mod markdown;
mod mouse;
mod pages;
mod preview;
mod reader;
mod replies;
#[cfg(test)]
mod tests;
pub mod text;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

use ratatui::Frame;
use ratatui::crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::layout::Rect;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cleanup::{self, Category, Kind};
use crate::export;
use crate::external;
use crate::keep::{self, Kept};
use crate::library::{self, Item};
use crate::paths::{Env, Root};
use crate::retention::{self, Retention};
use crate::scan::{self, Live, Project, Scanned, Session};
use crate::search;
use crate::theme::{self, Palette};
use crate::transcript::{self, Transcript};
use crate::trash::{self, Plan};
use crate::util;
use crate::worktree;
use reader::Reader;

/// The pause in typing after which a filtered list previews its selection.
const SETTLE: Duration = Duration::from_millis(150);
/// How often running sessions are looked for.
const TICK: Duration = Duration::from_millis(1500);
/// How long a notice stays.
const NOTICE: Duration = Duration::from_secs(5);
/// How far one key moves a border between panes, in columns.
const NUDGE: u16 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum View {
    Projects,
    Sessions,
    Memory,
    Config,
    Files,
    History,
    Stats,
    Trash,
    Cleanup,
}

pub const VIEWS: [(View, &str); 9] = [
    (View::Projects, "projects"),
    (View::Sessions, "sessions"),
    (View::Memory, "memory"),
    (View::Config, "config"),
    (View::Files, "files"),
    (View::History, "history"),
    (View::Stats, "stats"),
    (View::Trash, "trash"),
    (View::Cleanup, "cleanup"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize, Default)]
pub enum Sort {
    #[default]
    Recent,
    Size,
    Tokens,
    Cost,
    Name,
}

impl Sort {
    fn next(self) -> Sort {
        match self {
            Sort::Recent => Sort::Size,
            Sort::Size => Sort::Tokens,
            Sort::Tokens => Sort::Cost,
            Sort::Cost => Sort::Name,
            Sort::Name => Sort::Recent,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Sort::Recent => "recent",
            Sort::Size => "size",
            Sort::Tokens => "tokens",
            Sort::Cost => "cost",
            Sort::Name => "name",
        }
    }
}

/// A selection in a list, and how far the list has scrolled.
#[derive(Default, Clone, Copy)]
pub struct List {
    pub pos: usize,
    pub top: usize,
}

impl List {
    fn step(&mut self, delta: isize, len: usize) {
        self.pos = self.pos.saturating_add_signed(delta).min(len.saturating_sub(1));
    }
}

#[derive(Default, Clone)]
pub struct Input {
    pub text: String,
    /// In characters.
    pub cursor: usize,
}

/// Whether Control is held as Control. With Alt it is how Windows reports
/// AltGr, which types characters like `@` and `{` on many keyboards.
fn control(key: &KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && !key.modifiers.contains(KeyModifiers::ALT)
}

impl Input {
    fn new(text: &str) -> Input {
        Input { text: text.to_string(), cursor: text.chars().count() }
    }

    fn at(&self, chars: usize) -> usize {
        self.text.char_indices().nth(chars).map_or(self.text.len(), |(i, _)| i)
    }

    fn insert(&mut self, c: char) {
        self.text.insert(self.at(self.cursor), c);
        self.cursor += 1;
    }

    pub fn key(&mut self, key: KeyEvent) -> bool {
        let ctrl = control(&key);
        let len = self.text.chars().count();
        match key.code {
            KeyCode::Char('u') if ctrl => {
                self.text.drain(..self.at(self.cursor));
                self.cursor = 0;
            }
            KeyCode::Char('w') if ctrl => {
                let before = &self.text[..self.at(self.cursor)];
                let trimmed = before.trim_end_matches([' ', '/']);
                let start = trimmed.rfind([' ', '/']).map_or(0, |i| i + 1);
                let start_chars = self.text[..start].chars().count();
                self.text.drain(start..self.at(self.cursor));
                self.cursor = start_chars;
            }
            KeyCode::Char('a') if ctrl => self.cursor = 0,
            KeyCode::Char('e') if ctrl => self.cursor = len,
            KeyCode::Char(c) if !ctrl => self.insert(c),
            KeyCode::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.at(self.cursor));
            }
            KeyCode::Delete if self.cursor < len => {
                self.text.remove(self.at(self.cursor));
            }
            KeyCode::Left => self.cursor = self.cursor.saturating_sub(1),
            KeyCode::Right => self.cursor = (self.cursor + 1).min(len),
            KeyCode::Home => self.cursor = 0,
            KeyCode::End => self.cursor = len,
            _ => return false,
        }
        true
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Normal,
    Filter,
    Command,
    Grep,
    Find,
    /// Typing where to write something.
    Write,
}

pub struct Node {
    pub path: PathBuf,
    pub name: String,
    pub depth: usize,
    pub dir: bool,
    pub open: bool,
    pub root: Option<Root>,
}

pub struct Typed {
    pub ts: i64,
    pub text: String,
    pub project: String,
    pub session: String,
    /// The text and project in lower case, for filtering thousands of these
    /// at every key.
    folded: String,
}

pub struct ExportForm {
    pub session: PathBuf,
    pub title: String,
    pub id: String,
    pub theme: usize,
    pub options: export::Options,
    pub path: Input,
    pub field: usize,
}

pub const EXPORT_FIELDS: usize = 8;

pub enum Confirm {
    Delete {
        plan: Plan,
        history: bool,
        lines: usize,
    },
    Purge(trash::Entry),
    Empty,
    /// Discard claudeman's copies of sessions that are gone: their ids and size.
    Forget(Vec<String>, u64),
    /// Stop Claude Code deleting sessions by itself.
    CleanupOff,
}

pub enum Popup {
    /// How far down it is, and a section asked for that it has yet to go to.
    Help {
        scroll: usize,
        topic: Option<usize>,
    },
    About,
    Weather,
    Themes {
        before: usize,
        list: List,
    },
    Confirm(Confirm),
    Export(Box<ExportForm>),
    Exported(PathBuf, u64),
}

pub struct SearchView {
    pub query: String,
    /// The newest hits, up to `search::MOST` of them.
    pub hits: Vec<search::Hit>,
    /// Hits that have arrived and are not yet in their places.
    fresh: Vec<search::Hit>,
    /// How many hits there have been.
    pub total: usize,
    pub list: List,
    pub running: bool,
}

impl SearchView {
    fn new(query: String) -> SearchView {
        SearchView { query, hits: vec![], fresh: vec![], total: 0, list: List::default(), running: true }
    }

    /// Put arrived hits in order, newest first, keeping the selection on its
    /// hit. Files finish in any order.
    fn settle(&mut self) {
        if self.fresh.is_empty() {
            return;
        }
        let key = |h: &search::Hit| (h.path.clone(), h.line, h.role);
        let selected = (self.list.pos > 0).then(|| self.hits.get(self.list.pos).map(key)).flatten();
        self.total += self.fresh.len();
        self.hits.append(&mut self.fresh);
        self.hits.sort_by(|a, b| b.ts.cmp(&a.ts).then_with(|| a.path.cmp(&b.path)).then(a.line.cmp(&b.line)));
        self.hits.truncate(search::MOST);
        if let Some(selected) = selected
            && let Some(at) = self.hits.iter().position(|h| key(h) == selected)
        {
            self.list.pos = at;
        }
    }
}

/// Work that needs the terminal back.
pub enum External {
    Edit { path: PathBuf, line: Option<usize>, read_only: bool },
    Resume { id: String, cwd: Option<PathBuf>, config: Option<PathBuf> },
}

/// What the threads of a reload have read.
pub enum Scan {
    /// The projects and sessions, then memory and configuration.
    Found(Vec<Project>, Vec<Session>, Vec<Item>, Vec<Item>),
    Session(Box<Scanned>),
    Done,
    /// Disk use under the roots, and what the filter calls everything there.
    Sizes(Box<files::Measured>),
    /// What deleted sessions left and caches hold, and the sessions kept.
    Junk(Vec<Category>, Vec<Kept>, Vec<(String, u64)>),
}

pub enum Msg {
    /// With the number of the reload, so that an older one is not heeded.
    Scan(usize, Scan),
    Loaded(PathBuf, Box<std::io::Result<Transcript>>),
    /// A session's prompts and what came back for them.
    Replies(PathBuf, ((u64, i64), Vec<replies::Exchange>)),
    Search(search::Found),
    Exported(Result<(PathBuf, u64), String>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Click {
    Tab(View),
    /// A list pane, with the item on each of its rows.
    Pane(usize),
    Row(usize, usize),
    /// A value shown on screen that a click copies.
    Copy(usize),
    /// The border right of a pane.
    Border(usize),
    /// The mark that folds the worktrees of a project.
    Fold(usize),
}

#[derive(Serialize, Deserialize, Default)]
struct Config {
    theme: Option<String>,
    #[serde(default)]
    sort: Sort,
    #[serde(default = "yes")]
    mouse: bool,
    /// Pane widths of the views that have been resized.
    #[serde(default)]
    widths: BTreeMap<String, Vec<u16>>,
    /// The age in days from which cleanup calls a session old.
    #[serde(default)]
    older: Option<u32>,
    /// A session's last reply goes above its prompts rather than below.
    #[serde(default)]
    reply_above: bool,
    /// Worktrees are listed as projects of their own.
    #[serde(default)]
    worktrees_apart: bool,
    /// The repositories whose worktrees are folded away.
    #[serde(default)]
    folded: BTreeSet<String>,
}

fn yes() -> bool {
    true
}

pub struct App {
    pub env: Env,
    pub projects: Vec<Project>,
    pub sessions: Vec<Session>,
    pub live: HashMap<String, Live>,
    pub scanning: usize,

    pub view: View,
    /// 0 is the first list, the last pane is the preview.
    pub pane: usize,
    lists: [List; 9],
    /// The sessions of the selected project.
    project_sessions: List,
    filters: [String; 9],
    pub sort: Sort,
    pub reverse: bool,
    pub marked: HashSet<PathBuf>,

    pub memory: Vec<Item>,
    pub config: Vec<Item>,
    pub tree: Vec<Node>,
    /// What the filter of the files view matched, anywhere under the roots.
    pub found: Vec<Node>,
    index: files::Index,
    /// When the filter last changed: previews wait for typing to pause.
    pub typed: Option<Instant>,
    pub sizes: HashMap<PathBuf, u64>,
    pub history: Vec<Typed>,
    pub trash: Vec<trash::Entry>,

    /// What the cleanup view offers, rebuilt when what it is made from changes.
    pub cleanup: Vec<Category>,
    cleanup_stale: bool,
    /// The selection among a cleanup category's items.
    cleanup_items: List,
    /// The part of cleanup that takes a look at the disk.
    junk: Vec<Category>,
    /// Whether that look has yet to come back.
    looking: bool,
    pub kept: Vec<Kept>,
    pub retention: Retention,
    /// The projects whose own settings say how long sessions are kept.
    pub own_periods: Vec<(String, u64)>,
    pub older: u32,
    /// A session's preview puts its last reply above its prompts.
    pub reply_above: bool,
    /// Worktrees are listed as projects of their own.
    pub apart: bool,
    folded: BTreeSet<String>,
    /// Beside `projects`: the repository each is a worktree of, and the
    /// worktrees of each.
    repo_of: Vec<Option<usize>>,
    worktrees: Vec<Vec<usize>>,
    /// Where each project's folder is in `projects`.
    by_dir: HashMap<PathBuf, usize>,

    pub preview_scroll: usize,
    preview: Option<(String, pages::Page)>,
    pub readers: Vec<Reader>,
    pub search: Option<SearchView>,
    pub popup: Option<Popup>,
    pub mode: Mode,
    pub input: Input,
    pub toast: Option<(String, Instant, bool)>,

    pub theme: usize,
    /// The theme to keep for next time: one picked here, not one merely in use.
    chosen_theme: Option<String>,
    truecolor: bool,
    pub palette: Palette,
    pub mouse: bool,
    pub reveal: bool,
    /// The mouse was used last: views stay where it left them instead of
    /// following the selection.
    pub hold: bool,
    reloads: usize,
    /// Where each session is in `sessions`.
    by_path: HashMap<PathBuf, usize>,

    widths: BTreeMap<String, Vec<u16>>,
    /// The panes of the view, as last drawn.
    shown: Vec<(usize, Rect)>,
    /// The list the preview is about, which focusing the preview leaves be.
    subject: usize,
    pub drag: Option<mouse::Drag>,
    /// Where text can be selected, and what a click copies, as last drawn.
    areas: Vec<Rect>,
    copyables: Vec<String>,
    pub replies: replies::Replies,
    /// A session whose replies are wanted once the selection has rested on it.
    wanted: Option<(PathBuf, Instant)>,
    /// Whether the pass over the disk has yet to come back.
    sizing: bool,
    writing: Option<content::Writing>,
    pub clipboard: fn(&str) -> std::io::Result<&'static str>,
    /// Work handed to other threads that has not come back.
    waiting: usize,

    hits: Vec<(Rect, Click)>,
    /// Rows of list the last frame showed, for paging.
    page: usize,
    pending: Option<char>,
    last_click: Option<(Instant, Click)>,
    tick: Instant,

    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    generation: Arc<AtomicUsize>,
    pub request: Option<External>,
    pub redraw: bool,
    pub quit: bool,
}

impl App {
    pub fn new(env: Env, theme_override: Option<&str>) -> App {
        let mut config: Config = fs::read(env.app_config.join("config.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_else(|| Config { mouse: true, ..Config::default() });
        // Widths from a file that has been edited wrong are not used.
        config.widths.retain(|name, widths| {
            VIEWS.iter().any(|&(view, n)| {
                n == name
                    && widths.len() == layout::defaults(view).len()
                    && widths.iter().all(|w| (1..=1000).contains(w))
            })
        });
        let theme = theme::index_of(theme_override.or(config.theme.as_deref()).unwrap_or(theme::DEFAULT));
        let truecolor = theme::truecolor();
        let (tx, rx) = channel();
        let mut app = App {
            env,
            projects: vec![],
            sessions: vec![],
            live: HashMap::new(),
            scanning: 0,
            view: View::Projects,
            pane: 0,
            lists: Default::default(),
            project_sessions: List::default(),
            filters: Default::default(),
            sort: config.sort,
            reverse: false,
            marked: HashSet::new(),
            memory: vec![],
            config: vec![],
            tree: vec![],
            found: vec![],
            index: files::Index::default(),
            typed: None,
            sizes: HashMap::new(),
            history: vec![],
            trash: vec![],
            cleanup: vec![],
            cleanup_stale: true,
            cleanup_items: List::default(),
            junk: vec![],
            looking: false,
            kept: vec![],
            retention: Retention::default(),
            own_periods: vec![],
            older: config.older.filter(|d| clean::AGES.contains(d)).unwrap_or(clean::AGES[1]),
            reply_above: config.reply_above,
            apart: config.worktrees_apart,
            folded: config.folded,
            repo_of: vec![],
            worktrees: vec![],
            by_dir: HashMap::new(),
            preview_scroll: 0,
            preview: None,
            readers: vec![],
            search: None,
            popup: None,
            mode: Mode::Normal,
            input: Input::default(),
            toast: None,
            theme,
            chosen_theme: config.theme,
            truecolor,
            palette: Palette::new(&theme::all()[theme], truecolor),
            mouse: config.mouse,
            reveal: false,
            hold: false,
            reloads: 0,
            by_path: HashMap::new(),
            widths: config.widths,
            shown: vec![],
            subject: 0,
            drag: None,
            areas: vec![],
            copyables: vec![],
            replies: replies::Replies::default(),
            wanted: None,
            sizing: false,
            writing: None,
            clipboard: external::copy,
            waiting: 0,
            hits: vec![],
            page: 10,
            pending: None,
            last_click: None,
            tick: Instant::now(),
            tx,
            rx,
            generation: Arc::new(AtomicUsize::new(0)),
            request: None,
            redraw: false,
            quit: false,
        };
        app.reload();
        app
    }

    // -----------------------------------------------------------------------
    // Data
    // -----------------------------------------------------------------------

    pub fn reload(&mut self) {
        self.live = scan::live_sessions(&self.env);
        self.trash = trash::list(&self.env);
        self.history = read_history(&self.env);
        self.replies.forget();
        self.build_tree();
        self.preview = None;
        self.retention = Retention::read(&self.env);
        self.kept = keep::list(&self.env);
        self.looking = true;
        let running: Vec<String> = self.live.keys().cloned().collect();

        self.reloads += 1;
        let reload = self.reloads;
        let env = self.env.clone();
        let tx = self.tx.clone();
        self.scanning = 1;
        std::thread::spawn(move || {
            let send = |what| tx.send(Msg::Scan(reload, what));
            let (mut projects, sessions) = scan::discover(&env);
            worktree::group(&mut projects, &env.home);
            scan::mark_gone(&mut projects);
            // Read here: a project on a slow disk must not hold up the keys.
            let memory = library::memory(&env, &projects);
            let config = library::config(&env, &projects);
            let cwds: Vec<(String, String)> =
                projects.iter().filter_map(|p| Some((p.label.clone(), p.cwd.clone()?))).collect();
            if send(Scan::Found(projects, sessions.clone(), memory, config)).is_err() {
                return;
            }
            {
                // Apart, so that a slow walk does not hold up the sessions.
                let (env, tx, sessions) = (env.clone(), tx.clone(), sessions.clone());
                std::thread::spawn(move || {
                    keep::sync(&env, &sessions);
                    // A session just begun may have no transcript yet.
                    let ids = sessions.iter().map(|s| s.id.clone()).chain(running).collect();
                    let junk = cleanup::junk(&env, &ids, util::now_ms());
                    let own = retention::own_periods(cwds.iter().map(|(label, cwd)| (label.as_str(), cwd.as_str())));
                    let _ = tx.send(Msg::Scan(reload, Scan::Junk(junk, keep::list(&env), own)));
                });
            }
            let (scanned_tx, scanned_rx) = channel();
            let forward = tx.clone();
            let relay = std::thread::spawn(move || {
                for scanned in scanned_rx {
                    let _ = forward.send(Msg::Scan(reload, Scan::Session(Box::new(scanned))));
                }
            });
            scan::summarize_all(&env, &sessions, scanned_tx);
            let _ = relay.join();
            let _ = send(Scan::Done);
        });

        self.sizing = true;
        let roots = self.env.roots();
        let home = self.env.home.clone();
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Scan(reload, Scan::Sizes(Box::new(files::measure(&roots, &home)))));
        });
    }

    fn refresh_library(&mut self) {
        self.memory = library::memory(&self.env, &self.projects);
        self.config = library::config(&self.env, &self.projects);
    }

    fn on_scan(&mut self, scan: Scan) {
        match scan {
            Scan::Found(projects, mut sessions, memory, config) => {
                // Keep what was already read while the rest is read again.
                let mut known: HashMap<PathBuf, (u64, Option<scan::Summary>)> =
                    self.sessions.drain(..).map(|s| (s.path, (s.disk, s.summary))).collect();
                for s in &mut sessions {
                    if let Some((disk, summary)) = known.remove(&s.path) {
                        s.disk = disk;
                        s.summary = summary;
                    }
                }
                self.scanning = sessions.len() + 1;
                // One at the top of the list stays there as it is read again.
                let moved = self.lists[View::Projects as usize].pos > 0;
                let selected = moved.then(|| self.selected_project().map(|p| p.dir.clone())).flatten();
                self.projects = projects;
                self.sessions = sessions;
                self.by_path = self.sessions.iter().enumerate().map(|(i, s)| (s.path.clone(), i)).collect();
                // The lists of memory and config name projects as they were.
                let learned = worktree::learn(&mut self.projects, &self.sessions, &self.env.home);
                self.sort_projects();
                self.select_project(selected.as_deref());
                self.marked.retain(|p| self.by_path.contains_key(p));
                self.memory = memory;
                self.config = config;
                if learned {
                    self.refresh_library();
                }
                self.preview = None;
                self.cleanup_stale = true;
            }
            Scan::Junk(junk, kept, own) => {
                self.own_periods = own;
                self.looking = false;
                self.junk = junk;
                self.kept = kept;
                self.preview = None;
                self.cleanup_stale = true;
            }
            Scan::Session(scanned) => {
                self.cleanup_stale = true;
                let at = self.by_path.get(&scanned.path).copied();
                if let Some(s) = at.and_then(|i| self.sessions.get_mut(i)).filter(|s| s.path == scanned.path) {
                    s.disk = scanned.disk;
                    s.summary = Some(scanned.summary);
                    self.scanning = self.scanning.saturating_sub(1).max(1);
                    self.preview = None;
                }
            }
            Scan::Done => {
                self.scanning = 0;
                self.learn_worktrees();
            }
            Scan::Sizes(measured) => {
                self.sizing = false;
                self.sizes = measured.sizes;
                self.index = measured.index;
                self.find_files();
                self.preview = None;
            }
        }
    }

    pub fn on_message(&mut self, msg: Msg) {
        match msg {
            Msg::Scan(reload, scan) if reload == self.reloads => self.on_scan(scan),
            Msg::Scan(..) => {}
            Msg::Replies(path, read) => {
                self.waiting = self.waiting.saturating_sub(1);
                self.replies.keep(path, read);
                self.preview = None;
            }
            Msg::Loaded(path, result) => {
                self.waiting = self.waiting.saturating_sub(1);
                if let Some(r) = self.readers.iter_mut().rev().find(|r| r.path == path) {
                    r.set(*result);
                }
            }
            Msg::Search(found) => {
                let mine = self.generation.load(Ordering::Relaxed);
                let Some(view) = &mut self.search else { return };
                match found {
                    search::Found::Hits(generation, hits) if generation == mine => view.fresh.extend(hits),
                    search::Found::Done(generation) if generation == mine => view.running = false,
                    _ => {}
                }
            }
            Msg::Exported(result) => {
                self.waiting = self.waiting.saturating_sub(1);
                match result {
                    Ok((path, size)) => self.popup = Some(Popup::Exported(path, size)),
                    Err(e) => self.fail(format!("export failed: {e}")),
                }
            }
        }
    }

    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.on_message(msg);
            changed = true;
        }
        // Once for all that arrived, not once for each file's worth.
        if let Some(view) = &mut self.search {
            view.settle();
        }
        // Only while it is looked at: entering the view gathers it too.
        if self.cleanup_stale && self.view == View::Cleanup {
            self.gather_cleanup();
            changed = true;
        }
        self.read_wanted();
        if self.typed.is_some_and(|t| t.elapsed() >= SETTLE) {
            self.typed = None;
            changed = true;
        }
        if self.tick.elapsed() > TICK {
            self.tick = Instant::now();
            let live = scan::live_sessions(&self.env);
            let same = live.len() == self.live.len()
                && live.iter().all(|(k, v)| self.live.get(k).is_some_and(|o| o.status == v.status));
            if !same {
                self.live = live;
                self.preview = None;
                self.cleanup_stale = true;
                changed = true;
            }
            if let Some(r) = self.readers.last_mut()
                && r.follow
            {
                let stamp = reader::stamp(&r.path);
                if stamp != r.stamp {
                    r.stamp = stamp;
                    self.waiting += 1;
                    load(&self.tx, r.path.clone());
                }
            }
        }
        if let Some((_, since, _)) = &self.toast
            && since.elapsed() > NOTICE
        {
            self.toast = None;
            changed = true;
        }
        changed
    }

    pub fn busy(&self) -> bool {
        self.scanning > 0 || self.looking
    }

    /// The preview asks for a session's replies, or no longer does.
    fn want_replies(&mut self, session: Option<&Path>) {
        match session {
            Some(path) if self.replies.loading.as_deref() == Some(path) => {}
            Some(path) if self.wanted.as_ref().is_some_and(|(wanted, _)| wanted == path) => {}
            Some(path) => self.wanted = Some((path.to_path_buf(), Instant::now())),
            None => self.wanted = None,
        }
    }

    /// Read them once the selection has rested: none are read for the lines
    /// merely scrolled past, and only one session at a time.
    fn read_wanted(&mut self) {
        if self.replies.loading.is_some() || self.wanted.as_ref().is_none_or(|(_, since)| since.elapsed() < SETTLE) {
            return;
        }
        let Some((path, _)) = self.wanted.take() else { return };
        self.replies.loading = Some(path.clone());
        self.waiting += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let read = replies::load(&path);
            let _ = tx.send(Msg::Replies(path, read));
        });
    }

    /// How long the screen can wait for a key before `poll` has something to
    /// do: not long while work is under way, else until the next thing due.
    pub fn patience(&self) -> Duration {
        let soon = Duration::from_millis(30);
        if self.busy() || self.sizing || self.waiting > 0 || self.search.as_ref().is_some_and(|s| s.running) {
            return soon;
        }
        let left = |since: Instant, span: Duration| span.saturating_sub(since.elapsed());
        let mut wait = left(self.tick, TICK);
        if let Some((_, since)) = &self.wanted {
            wait = wait.min(left(*since, SETTLE));
        }
        if let Some(typed) = self.typed {
            wait = wait.min(left(typed, SETTLE));
        }
        if let Some((_, since, _)) = &self.toast {
            wait = wait.min(left(*since, NOTICE));
        }
        wait.max(Duration::from_millis(10))
    }

    fn sort_projects(&mut self) {
        let newest =
            |name: &str| self.sessions.iter().filter(|s| s.project == name).map(|s| s.mtime).max().unwrap_or(0);
        let keys: HashMap<String, i64> = self.projects.iter().map(|p| (p.name.clone(), newest(&p.name))).collect();
        self.projects.sort_by(|a, b| keys[&b.name].cmp(&keys[&a.name]).then_with(|| a.label.cmp(&b.label)));
        self.relate();
    }

    pub fn say(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now(), false));
    }

    pub fn fail(&mut self, text: impl Into<String>) {
        self.toast = Some((text.into(), Instant::now(), true));
    }

    pub fn project_label(&self, name: &str) -> String {
        self.projects.iter().find(|p| p.name == name).map_or_else(|| name.to_string(), |p| p.label.clone())
    }

    // -----------------------------------------------------------------------
    // What each list holds, after filtering
    // -----------------------------------------------------------------------

    pub fn filter(&self) -> &str {
        &self.filters[self.view as usize]
    }

    /// Indices of `items` that match the view's filter, best first.
    fn matching<T>(&self, view: View, items: &[T], text: impl Fn(&T) -> String) -> Vec<usize> {
        let filter = &self.filters[view as usize];
        if filter.is_empty() {
            return (0..items.len()).collect();
        }
        let mut scored: Vec<(i64, usize)> =
            items.iter().enumerate().filter_map(|(i, t)| Some((util::fuzzy(filter, &text(t))?, i))).collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().map(|(_, i)| i).collect()
    }

    fn session_order(&self, rows: &mut [usize]) {
        let s = |i: usize| &self.sessions[i];
        match self.sort {
            Sort::Recent => rows.sort_by_key(|&i| std::cmp::Reverse(s(i).when())),
            Sort::Size => rows.sort_by_key(|&i| std::cmp::Reverse(s(i).disk)),
            // Adding up a session's replies is not for every comparison.
            Sort::Tokens => {
                rows.sort_by_cached_key(|&i| std::cmp::Reverse(s(i).summary.as_ref().map_or(0, |x| x.usage().total())))
            }
            Sort::Cost => rows.sort_by(|&a, &b| {
                let cost = |i: usize| s(i).summary.as_ref().and_then(|x| x.cost).unwrap_or(-1.0);
                cost(b).total_cmp(&cost(a))
            }),
            Sort::Name => rows.sort_by_cached_key(|&i| s(i).title().to_lowercase()),
        }
        if self.reverse {
            rows.reverse();
        }
    }

    /// Sessions of the current view, as indices into `sessions`.
    pub fn session_rows(&self) -> Vec<usize> {
        if self.view == View::Projects {
            let Some(at) = self.selected_project_at() else { return vec![] };
            let dirs: HashSet<&Path> = self.members(at).map(|i| self.projects[i].dir.as_path()).collect();
            let mut rows: Vec<usize> = (0..self.sessions.len())
                .filter(|&i| self.sessions[i].path.parent().is_some_and(|d| dirs.contains(d)))
                .collect();
            self.session_order(&mut rows);
            return rows;
        }
        if self.filters[View::Sessions as usize].is_empty() {
            let mut rows: Vec<usize> = (0..self.sessions.len()).collect();
            self.session_order(&mut rows);
            return rows;
        }
        if let Some((key, value)) = clean::question(&self.filters[View::Sessions as usize]) {
            let mut rows: Vec<usize> = (0..self.sessions.len())
                .filter(|&i| {
                    let s = &self.sessions[i];
                    let running = self.live.contains_key(&s.id);
                    s.summary.as_ref().is_some_and(|x| clean::answers(x, key, value, running))
                })
                .collect();
            self.session_order(&mut rows);
            return rows;
        }
        self.matching(View::Sessions, &self.sessions, |s| {
            format!("{} {} {}", s.title(), self.project_label(&s.project), s.id)
        })
    }

    pub fn memory_rows(&self) -> Vec<usize> {
        self.matching(View::Memory, &self.memory, |i| format!("{} {} {} {}", i.group, i.name, i.badge, i.about))
    }

    pub fn config_rows(&self) -> Vec<usize> {
        self.matching(View::Config, &self.config, |i| format!("{} {} {}", i.group, i.name, i.badge))
    }

    /// Rows of the files view: the tree, or what the filter found.
    pub fn tree_rows(&self) -> Vec<usize> {
        (0..self.nodes().len()).collect()
    }

    pub fn finding(&self) -> bool {
        !self.filters[View::Files as usize].is_empty()
    }

    pub fn nodes(&self) -> &[Node] {
        if self.finding() { &self.found } else { &self.tree }
    }

    /// Match the filter against every file and folder the size pass saw, not
    /// only the folders that happen to be open.
    fn find_files(&mut self) {
        const SHOWN: usize = 300;
        let filter = self.filters[View::Files as usize].clone();
        self.found.clear();
        if filter.is_empty() {
            return;
        }
        // Names holding every word outright, which is cheap to see. Only when
        // those are few is each name scored letter by letter.
        let exact = filter.chars().any(char::is_uppercase);
        let words: Vec<&str> = filter.split_whitespace().collect();
        let index = &self.index;
        let mut rest: Vec<usize> = Vec::new();
        let mut scored: Vec<(i64, usize, usize)> = Vec::new();
        let mut folded = String::new();
        for at in 0..index.len() {
            let name = index.name(at);
            let hay = if exact {
                name
            } else {
                folded.clear();
                if name.is_ascii() {
                    folded.push_str(name);
                    folded.make_ascii_lowercase();
                } else {
                    folded.push_str(&name.to_lowercase());
                }
                &folded
            };
            let file_name = hay.rfind('/').map_or(0, |i| i + 1);
            let score = words.iter().try_fold(10_000, |score, word| {
                let found = hay.rfind(word)?;
                let starts_word = hay[..found].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
                Some(score + i64::from(found >= file_name) * 200 + i64::from(starts_word) * 100)
            });
            match score {
                Some(score) => scored.push((score, name.len(), at)),
                None => rest.push(at),
            }
        }
        if scored.len() < SHOWN {
            // Tens of thousands of names: score them on every core.
            scored.par_extend(rest.par_iter().filter_map(|&at| {
                let name = index.name(at);
                Some((util::fuzzy(&filter, name)?, name.len(), at))
            }));
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then_with(|| index.name(a.2).cmp(index.name(b.2))));
        self.found = scored
            .into_iter()
            .filter_map(|(_, _, at)| {
                let path = index.path(at);
                let meta = fs::symlink_metadata(&path).ok()?;
                Some(Node {
                    name: util::sanitize(index.name(at)),
                    dir: meta.is_dir(),
                    path,
                    depth: 0,
                    open: false,
                    root: None,
                })
            })
            .take(SHOWN)
            .collect();
    }

    /// Open the folders down to `path` and select it.
    fn reveal_in_tree(&mut self, path: &Path) {
        while let Some(i) = self
            .tree
            .iter()
            .enumerate()
            .filter(|(_, n)| n.dir && !n.open && n.path != path && path.starts_with(&n.path))
            .map(|(i, _)| i)
            .next()
        {
            self.expand(i);
        }
        if let Some(at) = self.tree.iter().position(|n| n.path == path) {
            self.lists[View::Files as usize].pos = at;
            self.preview_scroll = 0;
        }
    }

    /// Every word of the filter, anywhere in the prompt or project; newest first.
    pub fn history_rows(&self) -> Vec<usize> {
        let filter = &self.filters[View::History as usize];
        let exact = filter.chars().any(char::is_uppercase);
        let words: Vec<&str> = filter.split_whitespace().collect();
        (0..self.history.len())
            .filter(|&i| {
                let h = &self.history[i];
                words.iter().all(
                    |w| {
                        if exact { h.text.contains(w) || h.project.contains(w) } else { h.folded.contains(w) }
                    },
                )
            })
            .collect()
    }

    pub fn trash_rows(&self) -> Vec<usize> {
        self.matching(View::Trash, &self.trash, |e| e.manifest.label.clone())
    }

    fn rows(&self) -> Vec<usize> {
        match self.view {
            View::Projects => self.project_rows(),
            View::Sessions => self.session_rows(),
            View::Memory => self.memory_rows(),
            View::Config => self.config_rows(),
            View::Files => self.tree_rows(),
            View::History => self.history_rows(),
            View::Trash => self.trash_rows(),
            View::Cleanup => self.candidate_rows(),
            View::Stats => vec![],
        }
    }

    fn clear_filter(&mut self) {
        let view = self.view as usize;
        if self.view == View::Cleanup {
            self.filters[view].clear();
            self.cleanup_items = List::default();
            return;
        }
        if self.view == View::Files {
            let selected = self.selected_node().map(|n| n.path.clone());
            self.filters[view].clear();
            self.found.clear();
            if let Some(path) = selected {
                self.reveal_in_tree(&path);
            }
            return;
        }
        let rows = self.rows();
        let selected = rows.get(self.lists[view].pos.min(rows.len().saturating_sub(1))).copied();
        self.filters[view].clear();
        if let Some(at) = selected.and_then(|item| self.rows().iter().position(|&i| i == item)) {
            self.lists[view].pos = at;
        }
    }

    /// The selection and scroll of a list pane of a view.
    fn list_of(&mut self, view: View, pane: usize) -> &mut List {
        match view {
            View::Projects if pane == 1 => &mut self.project_sessions,
            View::Cleanup if pane == 1 => &mut self.cleanup_items,
            _ => &mut self.lists[view as usize],
        }
    }

    /// The list the keys move, and how many items it has.
    fn active(&mut self) -> (&mut List, usize) {
        let len = match self.view {
            View::Projects if self.pane == 1 => self.session_rows().len(),
            View::Projects => self.project_rows().len(),
            View::Sessions => self.session_rows().len(),
            View::Memory => self.memory_rows().len(),
            View::Config => self.config_rows().len(),
            View::Files => self.tree_rows().len(),
            View::History => self.history_rows().len(),
            View::Trash => self.trash_rows().len(),
            View::Cleanup if self.pane == 1 => self.candidate_rows().len(),
            View::Cleanup => self.cleanup.len(),
            View::Stats => 0,
        };
        let list = self.list_of(self.view, self.pane);
        list.pos = list.pos.min(len.saturating_sub(1));
        (list, len)
    }

    pub fn panes(&self) -> usize {
        match self.view {
            View::Projects | View::Cleanup => 3,
            View::Stats => 1,
            _ => 2,
        }
    }

    pub fn preview_focused(&self) -> bool {
        self.view == View::Stats || self.pane + 1 == self.panes()
    }

    pub fn selected_session(&self) -> Option<&Session> {
        match self.view {
            View::Sessions => {
                let rows = self.session_rows();
                let pos = self.lists[View::Sessions as usize].pos.min(rows.len().saturating_sub(1));
                rows.get(pos).map(|&i| &self.sessions[i])
            }
            View::Projects => {
                let rows = self.session_rows();
                rows.get(self.project_sessions.pos.min(rows.len().saturating_sub(1))).map(|&i| &self.sessions[i])
            }
            View::Cleanup if self.subject() > 0 => {
                let (category, candidate) = self.selected_candidate()?;
                category.of_sessions().then(|| self.sessions.iter().find(|s| s.path == candidate.path)).flatten()
            }
            _ => None,
        }
    }

    fn selected<'a, T>(&self, items: &'a [T], rows: Vec<usize>) -> Option<&'a T> {
        let pos = self.lists[self.view as usize].pos.min(rows.len().saturating_sub(1));
        rows.get(pos).map(|&i| &items[i])
    }

    pub fn selected_item(&self) -> Option<&Item> {
        match self.view {
            View::Memory => self.selected(&self.memory, self.memory_rows()),
            View::Config => self.selected(&self.config, self.config_rows()),
            _ => None,
        }
    }

    pub fn selected_node(&self) -> Option<&Node> {
        self.selected(self.nodes(), self.tree_rows())
    }

    pub fn selected_history(&self) -> Option<&Typed> {
        self.selected(&self.history, self.history_rows())
    }

    pub fn selected_trash(&self) -> Option<&trash::Entry> {
        self.selected(&self.trash, self.trash_rows())
    }

    /// The path the current selection stands for.
    pub fn selected_path(&self) -> Option<PathBuf> {
        if let Some(r) = self.readers.last() {
            return Some(r.path.clone());
        }
        match self.view {
            // A repository nothing was run in has no folder of Claude's: its own.
            View::Projects if self.subject() == 0 => self.selected_project().map(|p| match &p.cwd {
                Some(cwd) if p.stand_in => PathBuf::from(cwd),
                _ => p.dir.clone(),
            }),
            View::Projects | View::Sessions => self.selected_session().map(|s| s.path.clone()),
            View::Memory | View::Config => self.selected_item().map(|i| i.path.clone()),
            View::Files => self.selected_node().map(|n| n.path.clone()),
            View::History => Some(self.env.claude_dir().join("history.jsonl")),
            View::Trash => self.selected_trash().map(|e| e.dir.clone()),
            View::Cleanup if self.subject() == 0 => None,
            View::Cleanup => self.selected_candidate().map(|(_, c)| c.path.clone()),
            View::Stats => Some(self.env.claude_dir().to_path_buf()),
        }
    }

    // -----------------------------------------------------------------------
    // The file tree
    // -----------------------------------------------------------------------

    fn children(&self, dir: &Path, depth: usize) -> Vec<Node> {
        let mut nodes: Vec<Node> = fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| {
                let path = e.path();
                Node {
                    name: util::sanitize(&e.file_name().to_string_lossy()),
                    dir: e.file_type().is_ok_and(|t| t.is_dir()),
                    path,
                    depth,
                    open: false,
                    root: None,
                }
            })
            .collect();
        if self.sort == Sort::Size {
            let size = |n: &Node| {
                self.sizes
                    .get(&n.path)
                    .copied()
                    .unwrap_or_else(|| fs::metadata(&n.path).map_or(0, |m| util::allocated(&m)))
            };
            nodes.sort_by_cached_key(|n| (std::cmp::Reverse(size(n)), n.name.clone()));
        } else {
            nodes.sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
        }
        nodes
    }

    fn build_tree(&mut self) {
        let mut open: HashSet<PathBuf> = self.tree.iter().filter(|n| n.open).map(|n| n.path.clone()).collect();
        if self.tree.is_empty() {
            open.insert(self.env.claude_dir().to_path_buf());
        }
        let mut nodes: Vec<Node> = self
            .env
            .roots()
            .into_iter()
            .map(|root| Node {
                name: util::tilde(&root.path, &self.env.home),
                dir: root.path.is_dir(),
                path: root.path.clone(),
                depth: 0,
                open: false,
                root: Some(root),
            })
            .collect();
        let mut i = 0;
        while i < nodes.len() {
            if nodes[i].dir && open.contains(&nodes[i].path) {
                nodes[i].open = true;
                let children = self.children(&nodes[i].path, nodes[i].depth + 1);
                nodes.splice(i + 1..i + 1, children);
            }
            i += 1;
        }
        self.tree = nodes;
    }

    fn expand(&mut self, at: usize) {
        if !self.tree[at].dir || self.tree[at].open {
            return;
        }
        self.tree[at].open = true;
        let children = self.children(&self.tree[at].path, self.tree[at].depth + 1);
        self.tree.splice(at + 1..at + 1, children);
    }

    fn collapse(&mut self, at: usize) {
        let depth = self.tree[at].depth;
        let end = self.tree[at + 1..].iter().position(|n| n.depth <= depth).map_or(self.tree.len(), |i| at + 1 + i);
        self.tree.drain(at + 1..end);
        self.tree[at].open = false;
    }

    fn tree_at_cursor(&self) -> Option<usize> {
        let rows = self.tree_rows();
        rows.get(self.lists[View::Files as usize].pos.min(rows.len().saturating_sub(1))).copied()
    }

    // -----------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------

    /// The list the preview is about: the one focused, or last focused.
    pub fn subject(&self) -> usize {
        if self.preview_focused() { self.subject } else { self.pane }
    }

    pub fn widths(&self) -> &[u16] {
        self.widths.get(self.view_name()).map_or_else(|| layout::defaults(self.view), Vec::as_slice)
    }

    fn view_name(&self) -> &'static str {
        VIEWS[self.view as usize].1
    }

    /// Put the border right of pane `left` at a column.
    fn move_border(&mut self, left: usize, column: u16) {
        if let Some(widths) = layout::moved(self.widths(), &self.shown, left, column) {
            self.widths.insert(self.view_name().to_string(), widths);
        }
    }

    /// Widen or narrow the focused pane. The last one has its border on the left.
    fn nudge(&mut self, wider: bool) {
        let last = self.pane + 1 == self.panes();
        let Some(left) = self.pane.checked_sub(usize::from(last)) else { return };
        let Some(&(_, area)) = self.shown.iter().find(|(i, _)| *i == left) else { return };
        let edge = area.right().saturating_sub(1);
        self.move_border(left, if wider != last { edge + NUDGE } else { edge.saturating_sub(NUDGE) });
        self.save_config();
    }

    fn reset_widths(&mut self) {
        self.widths.remove(self.view_name());
        self.save_config();
    }

    fn save_config(&mut self) {
        let config = Config {
            theme: self.chosen_theme.clone(),
            sort: self.sort,
            mouse: self.mouse,
            widths: self.widths.clone(),
            older: Some(self.older),
            reply_above: self.reply_above,
            worktrees_apart: self.apart,
            folded: self.folded.clone(),
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&config) {
            let _ = util::write_private(&self.env.app_config.join("config.json"), &bytes);
        }
    }

    pub fn set_theme(&mut self, index: usize) {
        self.theme = index % theme::all().len();
        self.palette = Palette::new(&theme::all()[self.theme], self.truecolor);
        self.preview = None;
        self.readers.iter_mut().for_each(Reader::invalidate);
    }

    /// Keep the theme in use for next time.
    fn choose_theme(&mut self) {
        self.chosen_theme = Some(theme::all()[self.theme].key.clone());
        self.save_config();
    }

    fn step_theme(&mut self, delta: isize) {
        let n = theme::all().len() as isize;
        self.set_theme((self.theme as isize + delta).rem_euclid(n) as usize);
        self.choose_theme();
        self.say(format!("theme: {}", theme::all()[self.theme].label));
    }

    fn goto(&mut self, view: View) {
        self.hold = false;
        self.view = view;
        self.pane = 0;
        self.preview_scroll = 0;
        self.search = None;
        self.readers.clear();
        self.marked.clear();
        if view == View::Trash {
            self.trash = trash::list(&self.env);
        }
        if view == View::Cleanup {
            self.retention = Retention::read(&self.env);
            self.gather_cleanup();
        }
    }

    pub fn open_session(&mut self, path: PathBuf, title: String, at: Option<(String, usize)>) {
        let mut reader = Reader::new(path.clone(), title);
        reader.goto = at;
        reader.hide_thinking = self.readers.last().is_some_and(|r| r.hide_thinking);
        reader.subagent = path.ancestors().any(|a| a.file_name().is_some_and(|n| n == "subagents"));
        self.readers.push(reader);
        self.waiting += 1;
        load(&self.tx, path);
    }

    fn open_selected(&mut self) {
        match self.view {
            View::Projects if self.subject() == 0 => {
                if !self.session_rows().is_empty() {
                    self.pane = 1;
                    self.project_sessions = List::default();
                }
            }
            View::Projects | View::Sessions => {
                if let Some(s) = self.selected_session() {
                    let (path, title) = (s.path.clone(), s.title());
                    self.open_session(path, title, None);
                }
            }
            View::Files if self.finding() => self.clear_filter(),
            View::Files => {
                if let Some(i) = self.tree_at_cursor() {
                    let node = &self.tree[i];
                    if !node.dir {
                        if node.path.extension().is_some_and(|e| e == "jsonl")
                            && let Some(s) = self.sessions.iter().find(|s| s.path == node.path)
                        {
                            let (path, title) = (s.path.clone(), s.title());
                            self.open_session(path, title, None);
                        } else {
                            self.pane = 1;
                        }
                    } else if node.open {
                        self.collapse(i);
                    } else {
                        self.expand(i);
                    }
                }
            }
            View::History => self.open_history(),
            View::Memory | View::Config | View::Trash => self.pane = 1,
            View::Cleanup if self.subject() == 0 => {
                if !self.candidate_rows().is_empty() {
                    self.pane = 1;
                    self.cleanup_items = List::default();
                }
            }
            View::Cleanup => match self.selected_session().map(|s| (s.path.clone(), s.title())) {
                Some((path, title)) => self.open_session(path, title, None),
                None => self.pane = 2,
            },
            View::Stats => {}
        }
    }

    /// The session a prompt from the history was typed in, at that prompt.
    fn open_history(&mut self) {
        let Some(h) = self.selected_history() else { return };
        let (id, ts) = (h.session.clone(), h.ts);
        let Some(s) = self.sessions.iter().find(|s| s.id == id) else {
            self.fail("that session is no longer on disk");
            return;
        };
        let (path, title) = (s.path.clone(), s.title());
        self.open_session(path, title, None);
        if let Some(r) = self.readers.last_mut() {
            r.goto_time = Some(ts);
        }
    }

    fn open_hit(&mut self) {
        let Some(view) = &self.search else { return };
        let Some(hit) = view.hits.get(view.list.pos).cloned() else { return };
        if hit.role == "memory" {
            self.goto(View::Memory);
            if let Some(at) = self.memory.iter().position(|i| i.path == hit.path) {
                self.filters[View::Memory as usize].clear();
                self.lists[View::Memory as usize].pos = at;
                self.pane = 1;
                self.preview_scroll = hit.line.saturating_sub(5);
            }
            return;
        }
        let title = self.sessions.iter().find(|s| s.path == hit.path).map(Session::title).unwrap_or_default();
        let query = search::pattern(&view.query);
        self.open_session(hit.path, title, Some((hit.uuid, hit.line)));
        if let Some(r) = self.readers.last_mut() {
            r.query = query;
        }
    }

    fn start_search(&mut self, query: String) {
        let Some(regex) = search::pattern(&query) else { return };
        let mine = self.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let mut targets: Vec<search::Target> = self
            .sessions
            .iter()
            .flat_map(|s| std::iter::once(s.path.clone()).chain(scan::subagent_files(&s.sidecar())))
            .map(|path| search::Target { path, transcript: true })
            .collect();
        targets.extend(self.memory.iter().map(|i| search::Target { path: i.path.clone(), transcript: false }));
        let (tx, rx) = channel();
        search::run(targets, &query, regex, self.generation.clone(), mine, tx);
        let forward = self.tx.clone();
        std::thread::spawn(move || {
            for found in rx {
                if forward.send(Msg::Search(found)).is_err() {
                    break;
                }
            }
        });
        self.readers.clear();
        self.search = Some(SearchView::new(query));
    }

    /// The sessions an action applies to: the marked ones, else the selected.
    fn target_sessions(&self) -> Vec<&Session> {
        if let Some(r) = self.readers.last() {
            return self.sessions.iter().filter(|s| s.path == r.path).collect();
        }
        // With the focus on the projects, no session has been chosen.
        if self.view == View::Projects && self.subject() == 0 {
            return vec![];
        }
        let in_cleanup = self.view == View::Cleanup
            && self.subject() > 0
            && self.selected_category().is_some_and(Category::of_sessions);
        if !matches!(self.view, View::Projects | View::Sessions) && !in_cleanup {
            return vec![];
        }
        if self.marked.is_empty() {
            self.selected_session().into_iter().collect()
        } else {
            self.sessions.iter().filter(|s| self.marked.contains(&s.path)).collect()
        }
    }

    fn ask_delete(&mut self) {
        if let Some(entry) = (self.view == View::Trash).then(|| self.selected_trash()).flatten() {
            self.popup = Some(Popup::Confirm(Confirm::Purge(entry.clone())));
            return;
        }
        if self.view == View::Cleanup && self.readers.is_empty() {
            return self.ask_clean();
        }
        let plan = if !self.readers.is_empty()
            || matches!(self.view, View::Sessions)
            || (self.view == View::Projects && self.subject() > 0)
        {
            // Ask again who is running: it may have changed.
            self.live = scan::live_sessions(&self.env);
            let targets = self.target_sessions();
            if targets.is_empty() {
                return self.fail("nothing to delete here");
            }
            if let Some((s, live)) = targets.iter().find_map(|s| Some((s, self.live.get(&s.id)?))) {
                let text = format!("“{}” is running (pid {}). Quit it first.", util::fit(&s.title(), 40), live.pid);
                return self.fail(text);
            }
            trash::plan_sessions(&targets, &self.sessions)
        } else {
            match self.view {
                View::Memory | View::Config | View::Files => {
                    let Some(path) = self.selected_path() else { return };
                    if let Some(why) = trash::protected(&self.env, &path).filter(|_| self.view != View::Memory) {
                        return self.fail(format!("not deleting: {why}"));
                    }
                    // A tree that holds a running session is in use.
                    if self.sessions.iter().any(|s| s.path.starts_with(&path) && self.live.contains_key(&s.id)) {
                        return self.fail("not deleting: a running session is in there");
                    }
                    trash::plan_path(&path)
                }
                View::Projects => return self.fail("move to a session with l to delete it"),
                _ => return,
            }
        };
        let lines = plan.history_lines();
        self.popup = Some(Popup::Confirm(Confirm::Delete { plan, history: false, lines }));
    }

    /// Whether a session among what a plan removes is running right now.
    fn in_use(&mut self, plan: &Plan) -> bool {
        self.live = scan::live_sessions(&self.env);
        self.sessions.iter().any(|s| {
            self.live.contains_key(&s.id)
                && (plan.transcripts.contains(&s.path) || plan.items.iter().any(|(p, _)| s.path.starts_with(p)))
        })
    }

    fn do_confirm(&mut self, confirm: Confirm, permanent: bool) {
        match confirm {
            Confirm::Delete { plan, .. } if self.in_use(&plan) => {
                self.fail("not deleting: one of these sessions has started running")
            }
            Confirm::Delete { plan, history, .. } => match trash::delete(&self.env, &plan, permanent, history) {
                Ok(outcome) => {
                    if let Some(e) = outcome.errors.first() {
                        self.fail(format!("{} of {} failed: {e}", outcome.errors.len(), plan.items.len()));
                    } else if permanent {
                        self.say(format!("deleted {} ({})", util::fit(&plan.label, 40), util::size(plan.size())));
                    } else {
                        let (label, size) = (util::fit(&plan.label, 40), util::size(plan.size()));
                        self.say(format!("moved {label} to the trash · u undoes · X in 8 frees {size}"));
                    }
                    self.forget_deleted();
                    self.marked.clear();
                    self.readers.clear();
                    let gone = |p: &Path| fs::symlink_metadata(p).is_err();
                    self.sessions.retain(|s| !gone(&s.path));
                    self.reload();
                    self.refresh_library();
                }
                Err(e) => self.fail(format!("could not delete: {e}")),
            },
            Confirm::Purge(entry) => {
                match trash::purge(&entry) {
                    Ok(()) => self.say("deleted forever"),
                    Err(e) => self.fail(e.to_string()),
                }
                self.trash = trash::list(&self.env);
            }
            Confirm::Empty => {
                let failed = self.trash.iter().filter(|e| trash::purge(e).is_err()).count();
                if failed > 0 {
                    self.fail(format!("{failed} entries could not be removed"));
                } else {
                    self.say("trash emptied");
                }
                self.trash = trash::list(&self.env);
            }
            Confirm::Forget(ids, _) => self.forget_kept(&ids),
            Confirm::CleanupOff => self.turn_cleanup_off(),
        }
    }

    fn restore(&mut self, entry: Option<trash::Entry>) {
        let Some(entry) = entry else { return self.fail("the trash is empty") };
        match trash::restore(&self.env, &entry) {
            Ok(o) if o.errors.is_empty() => self.say(format!("restored {}", util::fit(&entry.manifest.label, 50))),
            Ok(o) => self.fail(format!("not restored: {}", o.errors[0])),
            Err(e) => self.fail(format!("could not restore: {e}")),
        }
        self.kept = keep::list(&self.env);
        self.reload();
        self.refresh_library();
    }

    fn ask_export(&mut self) {
        let session = match (self.readers.last(), self.view) {
            (Some(r), _) => Some((r.path.clone(), r.title.clone())),
            (None, View::Projects | View::Sessions | View::Cleanup) => {
                self.selected_session().map(|s| (s.path.clone(), s.title()))
            }
            (None, View::History) => {
                let id = self.selected_history().map(|h| h.session.clone());
                self.sessions.iter().find(|s| Some(&s.id) == id.as_ref()).map(|s| (s.path.clone(), s.title()))
            }
            _ => None,
        };
        let Some((session, title)) = session else { return self.fail("choose a session to export") };
        let id = session.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let name = export::default_name(&title, &id);
        let path = std::env::current_dir().unwrap_or_else(|_| self.env.home.clone()).join(name);
        self.popup = Some(Popup::Export(Box::new(ExportForm {
            session,
            title,
            id,
            theme: self.theme,
            options: export::Options { home: Some(self.env.home.clone()), ..export::Options::default() },
            path: Input::new(&path.display().to_string()),
            field: 0,
        })));
    }

    fn run_export(&mut self, form: ExportForm) {
        let mut options = form.options;
        options.theme = theme::all()[form.theme].key.clone();
        // Made absolute, so that a relative path cannot slip past the check below.
        let mut out = self.typed_path(&form.path.text);
        if out.is_dir() {
            out = out.join(export::default_name(&form.title, &form.id));
        }
        if self.env.claude_dirs.iter().any(|d| out.starts_with(d)) {
            return self.fail("save exports outside the Claude directory");
        }
        // An earlier export may be written over; nothing else.
        if out.exists() && !is_export(&out) {
            self.popup = None;
            return self
                .fail(format!("not writing over a file that is not an export: {}", util::tilde(&out, &self.env.home)));
        }
        self.say("exporting…");
        self.waiting += 1;
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let result = export::export(&form.session, &out, &options)
                .map(|size| (out.clone(), size))
                .map_err(|e| format!("{}: {e}", out.display()));
            let _ = tx.send(Msg::Exported(result));
        });
    }

    fn edit(&mut self) {
        if let Some(r) = self.readers.last() {
            let line = r.block().map(|b| b.line);
            self.request = Some(External::Edit { path: r.path.clone(), line, read_only: true });
            return;
        }
        let Some(mut path) = self.selected_path() else { return };
        if self.view == View::Projects && self.subject() == 0 {
            let Some(index) = self.selected_project_at().and_then(|at| self.memory_index(at)) else {
                return self.fail("this project has no memory index");
            };
            path = index;
        }
        if path.is_dir() {
            return self.fail("that is a folder; open it with o");
        }
        // Transcripts are records of what happened; open them read-only.
        let read_only = path.extension().is_some_and(|e| e == "jsonl");
        let line = (self.view == View::History)
            .then(|| {
                let h = self.selected_history()?;
                let text = fs::read_to_string(&path).ok()?;
                let needle = format!("\"sessionId\":\"{}\"", h.session);
                text.lines().position(|l| l.contains(&needle) && l.contains(&h.ts.to_string())).map(|i| i + 1)
            })
            .flatten();
        self.request = Some(External::Edit { path, line, read_only });
    }

    fn resume(&mut self) {
        let session = if let Some(r) = self.readers.last() {
            self.sessions.iter().find(|s| s.path == r.path)
        } else {
            self.selected_session()
        };
        let Some(s) = session else { return self.fail("choose a session to resume") };
        if self.live.contains_key(&s.id) {
            return self.fail("that session is already running");
        }
        let cwd = self.resume_dir(s).map(PathBuf::from);
        self.request = Some(External::Resume { id: s.id.clone(), cwd, config: self.session_config(s) });
    }

    fn session_cwd(&self, s: &Session) -> Option<String> {
        s.summary
            .as_ref()
            .and_then(|x| x.cwd.clone())
            .or_else(|| self.projects.iter().find(|p| p.name == s.project)?.cwd.clone())
    }

    /// Where to run `claude` to continue a session: where it ran, or for one of
    /// a worktree since removed, the repository, which Claude Code finds it from.
    fn resume_dir(&self, s: &Session) -> Option<String> {
        let ran = self.session_cwd(s)?;
        if Path::new(&ran).is_dir() {
            return Some(ran);
        }
        let worktree = s.path.parent().and_then(|dir| self.project_in(dir)).and_then(|p| p.worktree.as_ref());
        let repo = worktree.and_then(|w| self.projects.iter().find(|p| p.name == w.repo)?.cwd.clone());
        Some(repo.filter(|repo| Path::new(repo).is_dir()).unwrap_or(ran))
    }

    /// The configuration directory to point `claude` at, if not its own choice.
    fn session_config(&self, s: &Session) -> Option<PathBuf> {
        (s.root != self.env.home.join(".claude")).then(|| s.root.clone())
    }

    /// The command that continues the selected session.
    fn resume_command(&self) -> Option<String> {
        let s = match self.readers.last() {
            Some(r) => self.sessions.iter().find(|s| s.path == r.path)?,
            None => self.selected_session()?,
        };
        Some(external::resume_command(&s.id, self.resume_dir(s).as_deref(), self.session_config(s).as_deref()))
    }

    fn yank(&mut self, text: Option<String>) {
        let Some(text) = text.filter(|t| !t.is_empty()) else { return self.fail("nothing to copy") };
        match (self.clipboard)(&text) {
            Ok(how) => {
                let more = match text.trim_end().lines().count() {
                    0 | 1 => String::new(),
                    n => format!(" · {n} lines"),
                };
                self.say(format!("{how}: {}{more}", util::one_line(&text, 60)));
            }
            Err(e) => self.fail(format!("could not copy: {e}")),
        }
    }

    pub fn after_external(&mut self, resumed: bool, result: std::io::Result<()>) {
        if let Err(e) = result {
            self.fail(e.to_string());
        }
        self.preview = None;
        self.refresh_library();
        if resumed {
            self.reload();
        } else {
            self.history = read_history(&self.env);
            self.build_tree();
        }
    }

    fn command(&mut self, line: &str) {
        let (word, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let rest = rest.trim();
        match word {
            "" => {}
            "q" | "quit" | "qa" => self.quit = true,
            "theme" | "colorscheme" | "colo" => {
                let wanted = theme::all()
                    .iter()
                    .enumerate()
                    .filter_map(|(i, t)| Some((util::fuzzy(rest, &t.key)?, i)))
                    .max_by_key(|&(score, i)| (score, std::cmp::Reverse(i)));
                match wanted {
                    Some((_, i)) if !rest.is_empty() => {
                        self.set_theme(i);
                        self.choose_theme();
                    }
                    _ => self.open_themes(),
                }
            }
            "export" => self.ask_export(),
            "file" | "commit" | "ended" if !rest.is_empty() => {
                self.goto(View::Sessions);
                self.filters[View::Sessions as usize] = format!("{word}:{rest}");
                self.lists[View::Sessions as usize] = List::default();
            }
            "keep" => self.toggle_keep(),
            "delete" | "rm" => self.ask_delete(),
            "grep" | "search" if !rest.is_empty() => self.start_search(rest.to_string()),
            "reload" | "r!" => self.reload(),
            // As vim shortens it.
            "h" | "he" | "hel" | "help" => self.help(rest),
            "about" => self.popup = Some(Popup::About),
            "ve" | "ver" | "version" => {
                let line = self.version_line();
                self.say(line);
            }
            "weather" => self.popup = Some(Popup::Weather),
            "worktrees" => self.set_worktrees(rest),
            "reply" => {
                self.reply_above = match rest {
                    "above" => true,
                    "below" => false,
                    "" => !self.reply_above,
                    _ => return self.fail("reply above, or reply below".to_string()),
                };
                self.preview = None;
                self.save_config();
                let place = if self.reply_above { "above" } else { "below" };
                self.say(format!("the last reply goes {place} the prompts"));
            }
            "mouse" => {
                self.mouse = rest != "off";
                self.save_config();
                self.redraw = true;
                self.say(if self.mouse { "mouse on" } else { "mouse off: select text as usual" });
            }
            other => match VIEWS.iter().find(|(_, name)| name.starts_with(other)) {
                Some(&(view, _)) => self.goto(view),
                None => self.fail(format!("unknown command: {other}")),
            },
        }
    }

    fn open_themes(&mut self) {
        self.popup = Some(Popup::Themes { before: self.theme, list: List { pos: self.theme, top: 0 } });
    }

    // -----------------------------------------------------------------------
    // Keys and mouse
    // -----------------------------------------------------------------------

    /// Says whether the screen may have changed.
    pub fn on_event(&mut self, event: Event) -> bool {
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                self.acted(false);
                self.drag = None;
                self.on_key(key);
            }
            Event::Mouse(mouse) => return self.on_mouse(mouse),
            Event::Paste(text) => {
                self.acted(false);
                self.paste(&text);
            }
            Event::Resize(..) => {
                self.hold = false;
                self.drag = None;
            }
            _ => return false,
        }
        true
    }

    /// Something was done: a notice gives way to the key hints it covered,
    /// unless what was done has something of its own to say.
    fn acted(&mut self, mouse: bool) {
        self.hold = mouse;
        self.toast = None;
    }

    /// Pasted text goes where typing would, and nowhere else: it is never keys.
    fn paste(&mut self, text: &str) {
        let typed = text.chars().filter(|c| !c.is_control());
        match &mut self.popup {
            Some(Popup::Export(form)) if form.field == EXPORT_FIELDS - 1 => typed.for_each(|c| form.path.insert(c)),
            None if self.mode != Mode::Normal => {
                typed.for_each(|c| self.input.insert(c));
                self.input_changed();
            }
            _ => {}
        }
    }

    fn input_changed(&mut self) {
        match self.mode {
            Mode::Filter => {
                self.filters[self.view as usize] = self.input.text.clone();
                if self.view == View::Cleanup {
                    self.cleanup_items = List::default();
                } else {
                    self.lists[self.view as usize] = List::default();
                }
                self.preview_scroll = 0;
                if self.view == View::Files {
                    self.find_files();
                }
                self.typed = Some(Instant::now());
            }
            Mode::Find => {
                let query = search::pattern(&self.input.text);
                if let Some(r) = self.readers.last_mut() {
                    r.search(query);
                }
            }
            // A file in the way was confirmed for the path as it was.
            Mode::Write => {
                if let Some(writing) = &mut self.writing {
                    writing.over = None;
                }
            }
            _ => {}
        }
    }

    fn input_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Esc => {
                if self.mode == Mode::Filter {
                    self.clear_filter();
                }
                if self.mode == Mode::Find
                    && let Some(r) = self.readers.last_mut()
                {
                    r.search(None);
                }
                self.mode = Mode::Normal;
                self.writing = None;
            }
            // Stays to be asked again when a file is in the way.
            KeyCode::Enter if self.mode == Mode::Write => {
                let text = self.input.text.clone();
                if self.write(&text) {
                    self.mode = Mode::Normal;
                }
            }
            KeyCode::Enter => {
                let text = self.input.text.clone();
                let mode = std::mem::replace(&mut self.mode, Mode::Normal);
                match mode {
                    Mode::Command => self.command(&text),
                    Mode::Grep => self.start_search(text),
                    _ => {}
                }
            }
            KeyCode::Down | KeyCode::Up if self.mode == Mode::Filter => {
                let delta = if key.code == KeyCode::Down { 1 } else { -1 };
                let (list, len) = self.active();
                list.step(delta, len);
            }
            KeyCode::Backspace if self.input.text.is_empty() => self.mode = Mode::Normal,
            _ => {
                if self.input.key(key) {
                    self.input_changed();
                }
            }
        }
    }

    fn start_input(&mut self, mode: Mode, text: &str) {
        self.mode = mode;
        self.input = Input::new(text);
        self.toast = None;
    }

    fn on_key(&mut self, key: KeyEvent) {
        let ctrl = control(&key);
        if ctrl && key.code == KeyCode::Char('c') {
            self.quit = true;
            return;
        }
        if ctrl && key.code == KeyCode::Char('l') {
            self.redraw = true;
            return;
        }
        if self.popup.is_some() {
            return self.popup_key(key);
        }
        if self.mode != Mode::Normal {
            return self.input_key(key);
        }
        // Two-key sequences: gg, and vim's folding z-commands.
        if let Some(first) = self.pending.take() {
            match (first, key.code) {
                ('g', KeyCode::Char('g')) => return self.jump_to_edge(false),
                ('z', KeyCode::Char(c)) if self.readers.is_empty() && self.folds() => return self.fold(c),
                ('z', KeyCode::Char(c)) if !self.readers.is_empty() => {
                    let r = self.readers.last_mut().expect("checked");
                    match c {
                        'a' => r.toggle(),
                        'R' => r.set_all(true),
                        'M' => r.set_all(false),
                        _ => {}
                    }
                    return;
                }
                _ => {}
            }
        }
        match key.code {
            KeyCode::Char('g') if !ctrl => self.pending = Some('g'),
            KeyCode::Char('z') if !ctrl && (!self.readers.is_empty() || self.folds()) => self.pending = Some('z'),
            KeyCode::Char('?') => self.help(""),
            KeyCode::Char(':') => self.start_input(Mode::Command, ""),
            KeyCode::Char('S') => self.start_input(Mode::Grep, ""),
            KeyCode::Char('t') => self.open_themes(),
            KeyCode::Char('[') => self.step_theme(-1),
            KeyCode::Char(']') => self.step_theme(1),
            KeyCode::Char('O') => self.open_last(),
            _ => {
                if !self.readers.is_empty() {
                    self.reader_key(key);
                } else if self.search.is_some() {
                    self.search_key(key);
                } else {
                    self.browse_key(key);
                }
            }
        }
    }

    fn open_last(&mut self) {
        let Some(path) = self.selected_path() else { return };
        match external::open(&path) {
            Ok(()) => self.say(format!("opened {}", util::tilde(&path, &self.env.home))),
            Err(e) => self.fail(e.to_string()),
        }
    }

    /// Top or bottom of whatever has the focus.
    fn jump_to_edge(&mut self, end: bool) {
        if let Some(r) = self.readers.last_mut() {
            let line = if end { r.lines.len().saturating_sub(1) } else { 0 };
            r.to(line);
        } else if let Some(s) = &mut self.search {
            s.list.pos = if end { s.hits.len().saturating_sub(1) } else { 0 };
        } else if self.preview_focused() {
            self.preview_scroll = if end { usize::MAX } else { 0 };
        } else {
            self.moved(if end { isize::MAX } else { isize::MIN });
        }
    }

    fn moved(&mut self, delta: isize) {
        if self.preview_focused() {
            self.preview_scroll = self.preview_scroll.saturating_add_signed(delta);
            return;
        }
        let (list, len) = self.active();
        let before = list.pos;
        list.step(delta, len);
        if list.pos != before {
            self.preview_scroll = 0;
            self.changed_group();
        }
    }

    /// The first list's selection moved: the list it leads to starts over.
    fn changed_group(&mut self) {
        if self.pane != 0 {
            return;
        }
        if self.view == View::Projects {
            self.project_sessions = List::default();
        }
        if self.view == View::Cleanup {
            self.cleanup_items = List::default();
            self.marked.clear();
        }
    }

    /// How far a paging key moves, if it is one.
    fn paging(&self, key: KeyEvent, page: usize) -> Option<isize> {
        let ctrl = control(&key);
        let page = page.max(2) as isize;
        Some(match key.code {
            KeyCode::Char('d') if ctrl => page / 2,
            KeyCode::Char('u') if ctrl => -page / 2,
            KeyCode::Char('f') if ctrl => page - 1,
            KeyCode::Char('b') if ctrl => -(page - 1),
            KeyCode::PageDown => page - 1,
            KeyCode::PageUp => -(page - 1),
            _ => return None,
        })
    }

    fn reader_key(&mut self, key: KeyEvent) {
        let height = self.readers.last().map_or(10, |r| r.height);
        if let Some(delta) = self.paging(key, height) {
            if let Some(r) = self.readers.last_mut() {
                r.page(delta);
            }
            return;
        }
        match key.code {
            KeyCode::Char('q') | KeyCode::Char('h') | KeyCode::Left | KeyCode::Backspace => {
                self.readers.pop();
            }
            KeyCode::Esc => {
                if let Some(r) = self.readers.last_mut()
                    && r.query.is_some()
                {
                    r.search(None);
                } else {
                    self.readers.pop();
                }
            }
            KeyCode::Char('e') => self.edit(),
            KeyCode::Char('x') => self.ask_export(),
            KeyCode::Char('d') | KeyCode::Delete => self.ask_delete(),
            KeyCode::Char('c') => self.resume(),
            KeyCode::Char('w') => self.start_write(),
            KeyCode::Char('Y') => {
                let command = self.resume_command();
                self.yank(command);
            }
            KeyCode::Char('y') => {
                let text = self.readers.last().and_then(Reader::yank);
                self.yank(text);
            }
            KeyCode::Char('/') => self.start_input(Mode::Find, ""),
            _ => {
                let Some(r) = self.readers.last_mut() else { return };
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => r.move_by(1),
                    KeyCode::Char('k') | KeyCode::Up => r.move_by(-1),
                    KeyCode::Char(' ') => r.page(r.height as isize - 1),
                    KeyCode::Char('G') | KeyCode::End => r.to(r.lines.len().saturating_sub(1)),
                    KeyCode::Home => r.to(0),
                    KeyCode::Char('}') => r.prompt(true),
                    KeyCode::Char('{') => r.prompt(false),
                    KeyCode::Char('J') => r.step_block(true),
                    KeyCode::Char('K') => r.step_block(false),
                    KeyCode::Enter | KeyCode::Char('o') => r.toggle(),
                    KeyCode::Char('a') => r.set_all(!r.open_all),
                    KeyCode::Char('T') => r.toggle_thinking(),
                    KeyCode::Char('n') => r.next_match(true),
                    KeyCode::Char('N') => r.next_match(false),
                    KeyCode::Char('F') => {
                        r.follow = !r.follow;
                        if r.follow {
                            r.to(r.lines.len().saturating_sub(1));
                        }
                        let on = r.follow;
                        self.say(if on { "following the file" } else { "not following" });
                    }
                    KeyCode::Char('l') | KeyCode::Right => match r.agent() {
                        Some((path, title)) => self.open_session(path, format!("subagent: {title}"), None),
                        None => r.toggle(),
                    },
                    _ => {}
                }
            }
        }
    }

    fn search_key(&mut self, key: KeyEvent) {
        let page = self.page;
        let delta = self.paging(key, page);
        let Some(view) = &mut self.search else { return };
        let len = view.hits.len();
        if let Some(delta) = delta {
            return view.list.step(delta, len);
        }
        match key.code {
            KeyCode::Char('j') | KeyCode::Down => view.list.step(1, len),
            KeyCode::Char('k') | KeyCode::Up => view.list.step(-1, len),
            KeyCode::Char('G') | KeyCode::End => view.list.pos = len.saturating_sub(1),
            KeyCode::Home => view.list.pos = 0,
            KeyCode::Enter | KeyCode::Char('l') | KeyCode::Right => self.open_hit(),
            KeyCode::Char('/') => {
                let query = view.query.clone();
                self.start_input(Mode::Grep, &query);
            }
            KeyCode::Char('q') | KeyCode::Esc | KeyCode::Char('h') | KeyCode::Left => {
                self.generation.fetch_add(1, Ordering::Relaxed);
                self.search = None;
            }
            KeyCode::Char('e') => {
                if let Some(hit) = view.hits.get(view.list.pos) {
                    let read_only = hit.role != "memory";
                    self.request = Some(External::Edit { path: hit.path.clone(), line: Some(hit.line), read_only });
                }
            }
            _ => {}
        }
    }

    fn browse_key(&mut self, key: KeyEvent) {
        let page = self.page;
        if let Some(delta) = self.paging(key, page) {
            return self.moved(delta);
        }
        match key.code {
            KeyCode::Char('q') => self.quit = true,
            KeyCode::Esc => {
                if !self.filter().is_empty() {
                    self.clear_filter();
                } else if !self.marked.is_empty() {
                    self.marked.clear();
                } else {
                    self.pane = self.pane.saturating_sub(1);
                }
            }
            KeyCode::Char(c @ '1'..='9') => self.goto(VIEWS[c as usize - '1' as usize].0),
            KeyCode::Tab => self.goto(VIEWS[(self.view as usize + 1) % VIEWS.len()].0),
            KeyCode::BackTab => self.goto(VIEWS[(self.view as usize + VIEWS.len() - 1) % VIEWS.len()].0),
            KeyCode::Char('j') | KeyCode::Down => self.moved(1),
            KeyCode::Char('k') | KeyCode::Up => self.moved(-1),
            KeyCode::Char('G') | KeyCode::End => self.jump_to_edge(true),
            KeyCode::Home => self.jump_to_edge(false),
            KeyCode::Char('h') | KeyCode::Left => self.left(),
            KeyCode::Char('l') | KeyCode::Right => self.right(),
            KeyCode::Enter => self.open_selected(),
            KeyCode::Char('/') if self.view != View::Stats => {
                self.pane = if self.preview_focused() { 0 } else { self.pane };
                if self.view == View::Projects {
                    self.pane = 0;
                }
                // In cleanup it is the items that are filtered.
                if self.view == View::Cleanup {
                    self.pane = 1;
                }
                // A new search starts empty, as in vim; what was selected stays.
                self.clear_filter();
                self.start_input(Mode::Filter, "");
            }
            KeyCode::Char('s') => {
                self.sort = self.sort.next();
                self.save_config();
                self.build_tree();
                self.say(format!("sorted by {}", self.sort.label()));
            }
            KeyCode::Char('r') => {
                self.reverse = !self.reverse;
                self.say(if self.reverse { "reversed" } else { "not reversed" });
            }
            KeyCode::Char('R') => {
                self.reload();
                self.say("reloading");
            }
            KeyCode::Char('M') => {
                self.reveal = !self.reveal;
                self.preview = None;
                self.say(if self.reveal { "secrets shown" } else { "secrets hidden" });
            }
            KeyCode::Char(' ') => {
                let markable = match self.view {
                    View::Sessions => true,
                    View::Projects | View::Cleanup => self.subject() > 0,
                    _ => false,
                };
                if markable && let Some(path) = self.selected_path() {
                    if !self.marked.remove(&path) {
                        self.marked.insert(path);
                    }
                    self.moved(1);
                }
            }
            KeyCode::Char('d') | KeyCode::Delete => self.ask_delete(),
            KeyCode::Char('u')
                if self.view == View::Cleanup && self.selected_category().is_some_and(|c| c.kind == Kind::Removed) =>
            {
                self.bring_back()
            }
            KeyCode::Char('u') => {
                let newest = trash::list(&self.env).into_iter().next();
                let entry = if self.view == View::Trash { self.selected_trash().cloned() } else { newest };
                self.restore(entry);
            }
            KeyCode::Char('X') if self.view == View::Trash && !self.trash.is_empty() => {
                self.popup = Some(Popup::Confirm(Confirm::Empty));
            }
            KeyCode::Char('K') => self.toggle_keep(),
            KeyCode::Char('a') if self.view == View::Cleanup => self.next_age(),
            KeyCode::Char('A') if self.view == View::Cleanup => self.ask_cleanup_off(),
            KeyCode::Char('x') => self.ask_export(),
            KeyCode::Char('e') => self.edit(),
            KeyCode::Char('c') => self.resume(),
            KeyCode::Char('o') => {
                let Some(path) = self.selected_path() else { return };
                if let Err(e) = external::reveal(&path) {
                    self.fail(e.to_string());
                }
            }
            KeyCode::Char('y') => {
                let text = match self.view {
                    View::History => self.selected_history().map(|h| h.text.clone()),
                    _ => self.selected_path().map(|p| p.display().to_string()),
                };
                self.yank(text);
            }
            KeyCode::Char('Y') => match self.view {
                View::Memory | View::Config | View::Files => self.copy_contents(),
                View::History => self.copy_reply(),
                _ => {
                    let command = self.resume_command();
                    self.yank(command);
                }
            },
            KeyCode::Char('w') => self.start_write(),
            KeyCode::Char('<') => self.nudge(false),
            KeyCode::Char('>') => self.nudge(true),
            KeyCode::Char('=') => {
                self.reset_widths();
                self.say("pane widths reset");
            }
            _ => {}
        }
    }

    fn left(&mut self) {
        if self.view == View::Files
            && self.pane == 0
            && !self.finding()
            && let Some(i) = self.tree_at_cursor()
        {
            if self.tree[i].open {
                return self.collapse(i);
            }
            // Up to the folder that holds this.
            let depth = self.tree[i].depth;
            if let Some(parent) = self.tree[..i].iter().rposition(|n| n.depth < depth) {
                self.lists[View::Files as usize].pos = parent;
                self.preview_scroll = 0;
            }
            return;
        }
        if self.pane > 0 {
            self.pane -= 1;
            self.preview_scroll = 0;
        }
    }

    fn right(&mut self) {
        if self.view == View::Files
            && self.pane == 0
            && !self.finding()
            && let Some(i) = self.tree_at_cursor()
            && self.tree[i].dir
        {
            if self.tree[i].open {
                self.moved(1);
            } else {
                self.expand(i);
            }
            return;
        }
        if matches!(self.view, View::Projects | View::Cleanup) && self.pane == 0 {
            return self.open_selected();
        }
        if self.pane + 1 < self.panes() {
            self.pane += 1;
        } else if matches!(self.view, View::Projects | View::Sessions | View::Cleanup) {
            self.pane -= 1;
            self.open_selected();
        }
    }

    fn popup_key(&mut self, key: KeyEvent) {
        let Some(popup) = self.popup.take() else { return };
        let close = matches!(key.code, KeyCode::Esc | KeyCode::Char('q'));
        match popup {
            Popup::Help { scroll, .. } => self.help_key(key, scroll),
            Popup::About => self.about_key(key),
            Popup::Weather => {}
            Popup::Themes { before, mut list } => {
                let n = theme::all().len();
                match key.code {
                    KeyCode::Char('j') | KeyCode::Down => list.pos = (list.pos + 1) % n,
                    KeyCode::Char('k') | KeyCode::Up => list.pos = (list.pos + n - 1) % n,
                    KeyCode::Char('G') | KeyCode::End => list.pos = n - 1,
                    KeyCode::Char('g') | KeyCode::Home => list.pos = 0,
                    KeyCode::Enter | KeyCode::Char('t') => return self.choose_theme(),
                    _ if close => return self.set_theme(before),
                    _ => {}
                }
                self.set_theme(list.pos);
                self.popup = Some(Popup::Themes { before, list });
            }
            Popup::Confirm(mut confirm) => match (key.code, &mut confirm) {
                (KeyCode::Char('y'), _) => self.do_confirm(confirm, false),
                (KeyCode::Char('P'), Confirm::Delete { .. }) => self.do_confirm(confirm, true),
                (KeyCode::Char('h'), Confirm::Delete { history, lines, .. }) => {
                    *history = !*history && *lines > 0;
                    self.popup = Some(Popup::Confirm(confirm));
                }
                (KeyCode::Char('n'), _) => self.say("kept"),
                _ if close => self.say("kept"),
                _ => self.popup = Some(Popup::Confirm(confirm)),
            },
            Popup::Export(mut form) => {
                let themes = theme::all().len();
                let on_path = form.field == EXPORT_FIELDS - 1;
                match key.code {
                    KeyCode::Esc => return,
                    KeyCode::Enter => return self.run_export(*form),
                    KeyCode::Down | KeyCode::Tab => form.field = (form.field + 1) % EXPORT_FIELDS,
                    KeyCode::Up | KeyCode::BackTab => form.field = (form.field + EXPORT_FIELDS - 1) % EXPORT_FIELDS,
                    _ if on_path => {
                        form.path.key(key);
                    }
                    KeyCode::Char('q') => return,
                    KeyCode::Char('j') => form.field += 1,
                    KeyCode::Char('k') => form.field = (form.field + EXPORT_FIELDS - 1) % EXPORT_FIELDS,
                    KeyCode::Left | KeyCode::Char('h') | KeyCode::Char('[') if form.field == 0 => {
                        form.theme = (form.theme + themes - 1) % themes
                    }
                    KeyCode::Right | KeyCode::Char('l') | KeyCode::Char(']') | KeyCode::Char(' ')
                        if form.field == 0 =>
                    {
                        form.theme = (form.theme + 1) % themes
                    }
                    KeyCode::Char(' ') => {
                        let o = &mut form.options;
                        let flag = match form.field {
                            1 => &mut o.thinking,
                            2 => &mut o.tools,
                            3 => &mut o.subagents,
                            4 => &mut o.images,
                            5 => &mut o.full_output,
                            _ => &mut o.redact,
                        };
                        *flag = !*flag;
                    }
                    _ => {}
                }
                self.popup = Some(Popup::Export(form));
            }
            Popup::Exported(path, size) => match key.code {
                KeyCode::Char('o') | KeyCode::Enter => {
                    if let Err(e) = external::open(&path) {
                        self.fail(e.to_string());
                    }
                }
                KeyCode::Char('r') => {
                    if let Err(e) = external::reveal(&path) {
                        self.fail(e.to_string());
                    }
                }
                KeyCode::Char('y') => self.yank(Some(path.display().to_string())),
                _ if close => {}
                _ => self.popup = Some(Popup::Exported(path, size)),
            },
        }
    }

    /// The wheel moves a view and leaves the selection where it is.
    fn wheel(&mut self, delta: isize, pane: Option<usize>) {
        match &mut self.popup {
            Some(Popup::Help { scroll, .. }) => *scroll = scroll.saturating_add_signed(delta),
            Some(Popup::Themes { list, .. }) => list.top = list.top.saturating_add_signed(delta),
            Some(_) => {}
            None => {
                if let Some(r) = self.readers.last_mut() {
                    r.scroll(delta);
                } else if let Some(s) = &mut self.search {
                    // A hit is two lines.
                    s.list.top = s.list.top.saturating_add_signed(delta.signum());
                } else if let Some(pane) = pane {
                    if pane + 1 == self.panes() {
                        self.preview_scroll = self.preview_scroll.saturating_add_signed(delta);
                    } else {
                        let list = self.list_of(self.view, pane);
                        list.top = list.top.saturating_add_signed(delta);
                    }
                }
            }
        }
    }

    pub fn draw(&mut self, frame: &mut Frame) {
        draw::draw(self, frame);
    }
}

/// Whether a file is one of our exports, by the line it names itself on.
fn is_export(path: &Path) -> bool {
    use std::io::Read;
    let mut head = Vec::new();
    let read = fs::File::open(path).and_then(|f| f.take(2048).read_to_end(&mut head));
    read.is_ok() && String::from_utf8_lossy(&head).contains("content=\"claudeman ")
}

fn load(tx: &Sender<Msg>, path: PathBuf) {
    let tx = tx.clone();
    std::thread::spawn(move || {
        let mut result = transcript::load(&path);
        if let Ok(transcript) = &mut result {
            transcript.forget_images();
        }
        let _ = tx.send(Msg::Loaded(path, Box::new(result)));
    });
}

fn read_history(env: &Env) -> Vec<Typed> {
    let mut all: Vec<Typed> = Vec::new();
    for dir in &env.claude_dirs {
        let Ok(text) = fs::read_to_string(dir.join("history.jsonl")) else { continue };
        all.extend(text.lines().filter_map(|line| {
            let v: Value = serde_json::from_str(line).ok()?;
            let text = v["display"].as_str()?.to_string();
            let project = v["project"].as_str().unwrap_or("").to_string();
            Some(Typed {
                ts: v["timestamp"].as_i64().unwrap_or(0),
                folded: format!("{text} {project}").to_lowercase(),
                text,
                project,
                session: v["sessionId"].as_str().unwrap_or("").to_string(),
            })
        }));
    }
    all.sort_by_key(|t| std::cmp::Reverse(t.ts));
    all
}

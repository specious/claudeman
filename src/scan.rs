//! Finding projects and sessions, and reading each session's vital figures.

use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

use crate::git::{self, Logs, Run};
use crate::paths::{Env, decode_project, encode_project};
use crate::util::{self, mtime_ms};
use crate::worktree::Worktree;

/// Bump when the summary gains or changes a field.
const CACHE_VERSION: u32 = 6;
const PROMPTS_KEPT: usize = 80;

#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn add(&mut self, other: Usage) {
        self.input += other.input;
        self.output += other.output;
        self.cache_read += other.cache_read;
        self.cache_write += other.cache_write;
    }

    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
}

/// One reply from the API, keyed so copies in forked sessions count once. There
/// is one for every reply ever made, so the cache holds each as a bare array.
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
#[serde(from = "Packed", into = "Packed")]
pub struct Reply {
    pub key: u64,
    pub ts: i64,
    pub model: u16,
    pub usage: Usage,
}

type Packed = (u64, i64, u16, u64, u64, u64, u64);

impl From<Packed> for Reply {
    fn from((key, ts, model, input, output, cache_read, cache_write): Packed) -> Reply {
        Reply { key, ts, model, usage: Usage { input, output, cache_read, cache_write } }
    }
}

impl From<Reply> for Packed {
    fn from(Reply { key, ts, model, usage: u }: Reply) -> Packed {
        (key, ts, model, u.input, u.output, u.cache_read, u.cache_write)
    }
}

/// A file a session changed, by its own tools or by a command it ran.
#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Changed {
    pub path: String,
    pub added: u32,
    pub removed: u32,
    /// The session made it.
    pub created: bool,
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Commit {
    pub sha: String,
    pub subject: String,
    pub amended: bool,
}

/// Where a session's conversation stopped.
#[derive(Clone, Copy, Default, Serialize, Deserialize, Debug, PartialEq)]
pub enum Ending {
    /// Nothing was said.
    #[default]
    Empty,
    Replied,
    /// The last words were a question, or a question waits to be answered.
    Asked,
    Interrupted,
    /// A tool was called and no reply came after it.
    CutOff,
    /// The last prompt got no reply.
    Unanswered,
    Failed,
}

impl Ending {
    pub fn label(self) -> &'static str {
        match self {
            Ending::Empty => "nothing was said",
            Ending::Replied => "with a reply",
            Ending::Asked => "on a question for you",
            Ending::Interrupted => "interrupted",
            Ending::CutOff => "cut off mid-task",
            Ending::Unanswered => "on a prompt with no reply",
            Ending::Failed => "on an error",
        }
    }

    /// The word the filter `ended:` knows it by.
    pub fn word(self) -> &'static str {
        match self {
            Ending::Empty => "empty",
            Ending::Replied => "reply",
            Ending::Asked => "question",
            Ending::Interrupted => "interrupted",
            Ending::CutOff => "cutoff",
            Ending::Unanswered => "unanswered",
            Ending::Failed => "error",
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize, Debug, PartialEq)]
pub struct Summary {
    pub custom_title: Option<String>,
    pub ai_title: Option<String>,
    pub agent_name: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    pub started: i64,
    pub ended: i64,
    pub prompts: Vec<(i64, String)>,
    pub n_prompts: u32,
    pub tools: BTreeMap<String, u32>,
    pub models: Vec<String>,
    pub replies: Vec<Reply>,
    pub cost: Option<f64>,
    pub lines_added: u64,
    pub lines_removed: u64,
    pub active_ms: u64,
    pub subagents: u32,
    pub last_reply: Option<String>,
    pub files: Vec<Changed>,
    /// Files it had read that changed on disk by other means while it ran: by a
    /// command of its own, most often, but also by an editor or another session.
    pub noticed: Vec<String>,
    pub commits: Vec<Commit>,
    /// `git commit` commands whose commits no repository has now.
    pub unfound: u32,
    /// Those commands, until the repositories have been asked about them.
    #[serde(skip)]
    pub runs: Vec<Run>,
    /// Branches it pushed.
    pub pushed: Vec<String>,
    /// Tokens the last reply was made from, and the most any was.
    pub context: u64,
    pub context_peak: u64,
    pub compactions: u32,
    pub ending: Ending,
    /// Last written by the desktop app, whose sessions cleanup passes over.
    pub desktop: bool,
    /// The worktree it last entered part way: the directory it came from and
    /// the worktree's.
    pub worktree: Option<(String, String)>,
}

impl Summary {
    pub fn usage(&self) -> Usage {
        let mut total = Usage::default();
        self.replies.iter().for_each(|r| total.add(r.usage));
        total
    }

    pub fn n_tools(&self) -> u32 {
        self.tools.values().sum()
    }

    /// Whether it changed a file whose path holds `part`, whatever the case.
    pub fn touched(&self, part: &str) -> bool {
        let part = part.to_lowercase();
        let paths = self.files.iter().map(|f| &f.path).chain(&self.noticed);
        paths.into_iter().any(|path| path.to_lowercase().contains(&part))
    }

    /// Whether it made a commit known by the start of its id or by words of its
    /// subject.
    pub fn committed(&self, part: &str) -> bool {
        let part = part.to_lowercase();
        // What git printed is seven or so of an id's forty letters; more may be
        // given.
        self.commits.iter().any(|c| {
            c.sha.starts_with(&part)
                || (!c.sha.is_empty() && part.starts_with(&c.sha))
                || c.subject.to_lowercase().contains(&part)
        })
    }
}

#[derive(Clone, Debug)]
pub struct Session {
    pub id: String,
    pub path: PathBuf,
    /// The configuration directory it was found in.
    pub root: PathBuf,
    pub project: String,
    pub size: u64,
    /// Bytes on disk, counting everything else filed under this session.
    pub disk: u64,
    pub mtime: i64,
    pub summary: Option<Summary>,
}

impl Session {
    pub fn title(&self) -> String {
        let Some(s) = &self.summary else { return self.short_id().to_string() };
        s.custom_title
            .clone()
            .or_else(|| s.ai_title.clone())
            .or_else(|| s.agent_name.clone())
            .or_else(|| s.prompts.first().map(|p| util::one_line(&p.1, 90)))
            .unwrap_or_else(|| "(empty session)".into())
    }

    pub fn short_id(&self) -> &str {
        self.id.get(..8).unwrap_or(&self.id)
    }

    pub fn when(&self) -> i64 {
        self.summary.as_ref().map(|s| s.ended).filter(|&t| t > 0).unwrap_or(self.mtime)
    }

    /// The directory beside the transcript: subagents and spilled tool results.
    pub fn sidecar(&self) -> PathBuf {
        self.path.with_extension("")
    }
}

/// Whether a file name in a project folder is a session's transcript, and not a
/// copy of one that was superseded or orphaned.
fn session_id(name: &str) -> Option<&str> {
    let id = name.strip_suffix(".jsonl")?;
    (!id.is_empty() && !id.starts_with('.') && !id.contains(".jsonl") && !id.contains(".orphaned")).then_some(id)
}

/// What is filed under session ids. Each folder is listed once, however many
/// sessions are asked about.
#[derive(Default)]
pub struct Filed {
    /// For each project folder, its other entries by the id they start with.
    beside: HashMap<PathBuf, HashMap<String, Vec<PathBuf>>>,
    /// For each configuration directory, what it holds elsewhere, by id.
    shared: HashMap<PathBuf, HashMap<String, Vec<PathBuf>>>,
}

fn entries(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
}

fn filed_beside(dir: &Path) -> HashMap<String, Vec<PathBuf>> {
    let mut map: HashMap<String, Vec<PathBuf>> = HashMap::new();
    for (name, path) in entries(dir) {
        // A transcript of its own is another session, whatever its name.
        if session_id(&name).is_none()
            && let Some((first, _)) = name.split_once('.')
        {
            map.entry(first.to_string()).or_default().push(path);
        }
    }
    map
}

fn filed_elsewhere(root: &Path) -> HashMap<String, Vec<PathBuf>> {
    let mut map: HashMap<String, Vec<PathBuf>> = HashMap::new();
    let mut add = |id: &str, path: PathBuf| map.entry(id.to_string()).or_default().push(path);
    for dir in ["file-history", "session-env", "tasks", "uploads", "image-cache", "dev-mods"] {
        for (name, path) in entries(&root.join(dir)) {
            add(&name, path);
        }
    }
    for (name, path) in entries(&root.join("debug")) {
        if let Some(id) = name.strip_suffix(".txt") {
            add(id, path);
        }
    }
    for (name, path) in entries(root) {
        if let Some(id) = name.strip_prefix("security_warnings_state_").and_then(|n| n.strip_suffix(".json")) {
            add(id, path);
        }
    }
    // "<session>.json", or "<session>-agent-<agent>.json".
    for (name, path) in entries(&root.join("todos")) {
        if let Some(id) = name.strip_suffix(".json").and_then(|n| n.split("-agent-").next()) {
            add(id, path);
        }
    }
    map
}

impl Filed {
    /// What belongs to a session besides its transcript and the folder beside it.
    fn others(&mut self, session: &Session) -> Vec<PathBuf> {
        let mut found = Vec::new();
        if let Some(dir) = session.path.parent() {
            let beside = self.beside.entry(dir.to_path_buf()).or_insert_with(|| filed_beside(dir));
            let prefix = format!("{}.", session.id);
            let first = session.id.split('.').next().unwrap_or_default();
            found.extend(
                beside
                    .get(first)
                    .into_iter()
                    .flatten()
                    .filter(|p| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with(&prefix)))
                    .cloned(),
            );
        }
        found.extend(self.shared_files(session));
        found
    }

    /// What is filed by session id outside the project folder.
    pub fn shared_files(&mut self, session: &Session) -> Vec<PathBuf> {
        let shared = self.shared.entry(session.root.clone()).or_insert_with(|| filed_elsewhere(&session.root));
        shared.get(&session.id).cloned().unwrap_or_default()
    }

    /// Everything on disk that belongs to this session and no other.
    pub fn files(&mut self, session: &Session) -> Vec<PathBuf> {
        let mut found = vec![session.path.clone(), session.sidecar()];
        found.retain(|p| fs::symlink_metadata(p).is_ok());
        found.extend(self.others(session));
        found
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    /// Folder name under `projects/`.
    pub name: String,
    pub dir: PathBuf,
    /// The working directory, when it can be worked out.
    pub cwd: Option<String>,
    /// The last two parts of the working directory, or `~/name`.
    pub label: String,
    /// Another folder this one stands in for.
    pub alias: Option<String>,
    pub memories: usize,
    /// The working directory is known and no longer there. See `mark_gone`.
    pub gone: bool,
    /// The repository this is a worktree of. See `worktree::group`.
    pub worktree: Option<Worktree>,
    /// A repository nothing was run in itself, there to hold its worktrees.
    pub stand_in: bool,
}

/// Ask which projects' directories are no longer there. Apart from `discover`
/// and never on the thread drawing: a network share can take long to say no.
pub fn mark_gone(projects: &mut [Project]) {
    for p in projects {
        p.gone = p.cwd.as_ref().is_some_and(|c| !Path::new(c).is_dir());
    }
}

/// A short name for a working directory.
pub fn label(cwd: &str, home: &Path) -> String {
    let path = Path::new(cwd);
    if path == home {
        return "~".into();
    }
    if path.parent() == Some(home) {
        return format!("~/{}", path.file_name().unwrap_or_default().to_string_lossy());
    }
    let parts: Vec<&str> = cwd.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    let from = parts.len().saturating_sub(2);
    if parts.is_empty() { cwd.to_string() } else { parts[from..].join("/") }
}

/// Project folders and their session files, from directory listings alone.
pub fn discover(env: &Env) -> (Vec<Project>, Vec<Session>) {
    let known = known_cwds(env);
    let mut projects = Vec::new();
    let mut sessions = Vec::new();
    for root in &env.claude_dirs {
        let Ok(entries) = fs::read_dir(root.join("projects")) else { continue };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let alias = fs::read_to_string(dir.join(".session-aliases")).ok().map(|s| s.trim().to_string());
            let memories = fs::read_dir(dir.join("memory"))
                .map(|m| m.flatten().filter(|e| e.path().extension().is_some_and(|x| x == "md")).count())
                .unwrap_or(0);
            let mut newest: Option<(i64, PathBuf)> = None;
            let Ok(files) = fs::read_dir(&dir) else { continue };
            for file in files.flatten() {
                let path = file.path();
                // Superseded and orphaned copies belong to the session they copy.
                let Some(id) = session_id(&file.file_name().to_string_lossy()).map(str::to_string) else { continue };
                let Ok(meta) = file.metadata() else { continue };
                let mtime = mtime_ms(&meta);
                if newest.as_ref().is_none_or(|(t, _)| mtime > *t) {
                    newest = Some((mtime, path.clone()));
                }
                sessions.push(Session {
                    id,
                    path,
                    root: root.clone(),
                    project: name.clone(),
                    size: meta.len(),
                    disk: util::allocated(&meta),
                    mtime,
                    summary: None,
                });
            }
            let cwd = known.get(&name).cloned().or_else(|| {
                let (own, first) = newest.map(|(_, path)| peek_cwd(&path, &name)).unwrap_or_default();
                // A session moved here part way mentions another directory first.
                own.or_else(|| decode_project(&name).map(|p| p.display().to_string())).or(first)
            });
            let label = cwd.as_deref().map_or_else(|| name.clone(), |c| label(c, &env.home));
            let (gone, worktree, stand_in) = (false, None, false);
            projects.push(Project { name, dir, cwd, label, alias, memories, gone, worktree, stand_in });
        }
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.mtime));
    (projects, sessions)
}

/// Working directories recorded in the global state file, by folder name.
fn known_cwds(env: &Env) -> HashMap<String, String> {
    let mut map = HashMap::new();
    if let Ok(text) = fs::read_to_string(&env.claude_json)
        && let Ok(value) = serde_json::from_str::<serde_json::Value>(&text)
        && let Some(projects) = value["projects"].as_object()
    {
        for cwd in projects.keys() {
            map.insert(encode_project(cwd), cwd.clone());
        }
    }
    map
}

/// The directory a transcript names that its folder is spelled after, and the
/// first it names at all.
fn peek_cwd(path: &Path, folder: &str) -> (Option<String>, Option<String>) {
    #[derive(Deserialize)]
    struct Line {
        cwd: Option<String>,
    }
    let mut first = None;
    let Ok(file) = fs::File::open(path) else { return (None, None) };
    for line in BufReader::new(file).lines().take(400) {
        let Ok(line) = line else { break };
        if let Ok(Line { cwd: Some(cwd) }) = serde_json::from_str(&line) {
            if encode_project(&cwd) == folder {
                return (Some(cwd), first);
            }
            first.get_or_insert(cwd);
        }
    }
    (None, first)
}

// ---------------------------------------------------------------------------
// Reading one session
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    subtype: Option<String>,
    timestamp: Option<String>,
    cwd: Option<String>,
    version: Option<String>,
    git_branch: Option<String>,
    #[serde(default)]
    is_meta: bool,
    #[serde(default)]
    is_compact_summary: bool,
    #[serde(default)]
    is_sidechain: bool,
    #[serde(default)]
    is_api_error_message: bool,
    request_id: Option<String>,
    #[serde(borrow)]
    message: Option<Message<'a>>,
    custom_title: Option<String>,
    ai_title: Option<String>,
    agent_name: Option<String>,
    duration_ms: Option<u64>,
    #[serde(rename = "totalCostUSD")]
    total_cost_usd: Option<f64>,
    total_lines_added: Option<u64>,
    total_lines_removed: Option<u64>,
    #[serde(borrow)]
    attachment: Option<&'a RawValue>,
    #[serde(borrow)]
    tool_use_result: Option<&'a RawValue>,
    uuid: Option<String>,
    entrypoint: Option<String>,
    #[serde(borrow)]
    worktree_session: Option<&'a RawValue>,
}

/// What a tool's result says was changed.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Done {
    #[serde(rename = "type")]
    kind: Option<String>,
    file_path: Option<String>,
    content: Option<serde_json::Value>,
    structured_patch: Option<Vec<Hunk>>,
    bash_edit_diff: Option<ShellDiff>,
    git_operation: Option<Git>,
    stdout: Option<String>,
}

#[derive(Deserialize)]
struct Hunk {
    #[serde(default)]
    lines: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellDiff {
    #[serde(default)]
    files: Vec<ShellFile>,
    #[serde(default)]
    changed_files: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShellFile {
    file_path: String,
    #[serde(default)]
    hunks: Vec<Hunk>,
    #[serde(default)]
    created: bool,
}

#[derive(Deserialize)]
struct Git {
    commit: Option<GitCommit>,
    push: Option<GitPush>,
}

#[derive(Deserialize)]
struct GitCommit {
    sha: String,
    kind: Option<String>,
}

#[derive(Deserialize)]
struct GitPush {
    branch: String,
}

fn added_removed(hunks: &[Hunk]) -> (u32, u32) {
    let count = |sign| hunks.iter().flat_map(|h| &h.lines).filter(|l| l.starts_with(sign)).count() as u32;
    (count('+'), count('-'))
}

/// What git prints for a commit: "[branch 1a2b3c4] Subject".
fn subject(output: &str, sha: &str) -> String {
    output
        .lines()
        .filter_map(|line| line.strip_prefix('[')?.split_once("] "))
        .find(|(head, _)| head.rsplit(' ').next().is_some_and(|s| s.starts_with(sha) || sha.starts_with(s)))
        .map(|(_, subject)| util::one_line(subject, 120))
        .unwrap_or_default()
}

#[derive(Deserialize)]
struct Message<'a> {
    id: Option<String>,
    model: Option<String>,
    usage: Option<RawUsage>,
    #[serde(borrow)]
    content: Option<&'a RawValue>,
}

#[derive(Deserialize, Default)]
struct RawUsage {
    #[serde(default)]
    input_tokens: u64,
    #[serde(default)]
    output_tokens: u64,
    #[serde(default)]
    cache_read_input_tokens: u64,
    #[serde(default)]
    cache_creation_input_tokens: u64,
}

#[derive(Deserialize)]
struct Block {
    #[serde(rename = "type")]
    kind: String,
    name: Option<String>,
    text: Option<String>,
}

fn blocks(raw: Option<&RawValue>) -> Vec<Block> {
    let Some(raw) = raw else { return vec![] };
    let text = raw.get();
    if text.starts_with('"') {
        let text = serde_json::from_str(text).ok();
        return vec![Block { kind: "text".into(), name: None, text }];
    }
    serde_json::from_str(text).unwrap_or_default()
}

/// Bookkeeping records hold copies of whole requests; they are not parsed.
const BULK: [&str; 2] = ["{\"type\":\"api-request", "{\"type\":\"data-flow"];

pub fn is_bulk_line(line: &str) -> bool {
    BULK.iter().any(|start| line.starts_with(start))
}

/// Hand each line of a transcript to `take` with its number, holding one line at
/// a time. Bookkeeping lines are passed over without being read in.
pub fn each_line(path: &Path, mut take: impl FnMut(usize, &str)) -> io::Result<()> {
    let mut reader = BufReader::with_capacity(1 << 16, fs::File::open(path)?);
    let mut line = Vec::new();
    for number in 1.. {
        let ahead = reader.fill_buf()?;
        if ahead.is_empty() {
            break;
        }
        if BULK.iter().any(|start| ahead.starts_with(start.as_bytes())) {
            reader.skip_until(b'\n')?;
            continue;
        }
        line.clear();
        reader.read_until(b'\n', &mut line)?;
        let text = String::from_utf8_lossy(&line);
        let text = text.trim_end_matches(['\n', '\r']);
        if !text.is_empty() && !is_bulk_line(text) {
            take(number, text);
        }
    }
    Ok(())
}

fn hash(parts: (&str, &str)) -> u64 {
    let mut h = DefaultHasher::new();
    parts.hash(&mut h);
    h.finish()
}

/// A summary in the making.
#[derive(Default)]
pub struct Builder {
    summary: Summary,
    seen: HashMap<u64, usize>,
    /// Where each changed file is in the summary.
    changed: HashMap<String, usize>,
    /// Results already counted: resuming writes records over again.
    done: HashSet<String>,
    /// `git commit` commands waiting for their result, by the call's id.
    committing: HashMap<String, Vec<(i64, String)>>,
}

#[derive(Deserialize)]
struct Call {
    id: Option<String>,
    name: Option<String>,
    tool_use_id: Option<String>,
    #[serde(default)]
    is_error: bool,
    input: Option<Input>,
    content: Option<serde_json::Value>,
}

/// Whether a shell command that failed was run at all. One that was refused or
/// blocked says something other than how it exited.
fn exited(content: Option<&serde_json::Value>) -> bool {
    content.and_then(|c| c.as_str().or_else(|| c[0]["text"].as_str())).is_some_and(|t| t.starts_with("Exit code"))
}

#[derive(Deserialize)]
struct Input {
    command: Option<serde_json::Value>,
}

impl Builder {
    /// Read one record of a session, or of one of its subagents.
    pub fn line(&mut self, line: &str, sidechain: bool) {
        if let Ok(record) = serde_json::from_str::<Record>(line) {
            self.take(record, sidechain);
        }
    }

    /// Add what the subagents of the session at `path` did.
    pub fn finish(mut self, path: &Path) -> Summary {
        for agent in subagent_files(&path.with_extension("")) {
            if each_line(&agent, |_, line| self.line(line, true)).is_ok() {
                self.summary.subagents += 1;
            }
        }
        // What its own tools changed is listed already.
        let changed = self.changed;
        self.summary.noticed.retain(|path| !changed.contains_key(path));
        self.summary
    }

    fn change(&mut self, path: String, (added, removed): (u32, u32), created: bool) {
        let next = self.summary.files.len();
        let at = *self.changed.entry(path.clone()).or_insert(next);
        if at == next {
            self.summary.files.push(Changed { path, created, ..Changed::default() });
        }
        let file = &mut self.summary.files[at];
        file.added += added;
        file.removed += removed;
    }

    /// Take from a tool's result what it changed on disk and in git.
    fn result(&mut self, raw: &RawValue, uuid: Option<String>) {
        let text = raw.get();
        // Most results are what a tool read, and are not worth parsing.
        let marks = ["\"structuredPatch\"", "\"bashEditDiff\"", "\"gitOperation\""];
        if !marks.iter().any(|mark| text.contains(mark)) || uuid.is_some_and(|id| !self.done.insert(id)) {
            return;
        }
        let Ok(done) = serde_json::from_str::<Done>(text) else { return };
        if let (Some(path), Some(hunks)) = (done.file_path, done.structured_patch) {
            let created = done.kind.as_deref() == Some("create");
            let mut counts = added_removed(&hunks);
            // A new file has no patch; all of it was added.
            if created && hunks.is_empty() {
                counts.0 = done.content.as_ref().and_then(|c| c.as_str()).map_or(0, |c| c.lines().count() as u32);
            }
            self.change(path, counts, created);
        }
        if let Some(diff) = done.bash_edit_diff {
            for file in diff.files {
                let counts = added_removed(&file.hunks);
                self.change(file.file_path, counts, file.created);
            }
            // Some are only named: too many, or nothing to show a diff of.
            for path in diff.changed_files {
                if !self.changed.contains_key(&path) {
                    self.change(path, (0, 0), false);
                }
            }
        }
        if let Some(git) = done.git_operation {
            if let Some(commit) = git.commit
                && !self.summary.commits.iter().any(|c| c.sha == commit.sha)
            {
                let subject = subject(done.stdout.as_deref().unwrap_or_default(), &commit.sha);
                let amended = commit.kind.as_deref() == Some("amended");
                self.summary.commits.push(Commit { sha: commit.sha, subject, amended });
            }
            if let Some(push) = git.push
                && !self.summary.pushed.contains(&push.branch)
            {
                self.summary.pushed.push(push.branch);
            }
        }
    }

    /// Note the `git commit` commands a record calls, and when each was done.
    fn commits(&mut self, kind: &str, content: Option<&RawValue>, ts: i64, cwd: &str) {
        let Some(raw) = content.map(RawValue::get) else { return };
        let calls = kind == "assistant" && raw.contains("commit") && raw.contains("git");
        let answers = kind == "user" && !self.committing.is_empty() && raw.contains("tool_use_id");
        if !calls && !answers {
            return;
        }
        for call in serde_json::from_str::<Vec<Call>>(raw).unwrap_or_default() {
            if calls
                && matches!(call.name.as_deref(), Some("Bash" | "PowerShell"))
                && let (Some(id), Some(command)) = (call.id, call.input.and_then(|i| i.command))
            {
                let dirs = git::commit_dirs(command.as_str().unwrap_or_default(), cwd);
                if !dirs.is_empty() {
                    self.committing.insert(id, dirs.into_iter().map(|dir| (ts, dir)).collect());
                }
            } else if answers
                && let Some(made) = call.tool_use_id.and_then(|id| self.committing.remove(&id))
                // It may have committed before it failed, as when the push
                // after is refused.
                && (!call.is_error || exited(call.content.as_ref()))
            {
                let failed = call.is_error;
                self.summary.runs.extend(made.into_iter().map(|(from, dir)| Run { from, to: ts, dir, failed }));
            }
        }
    }

    fn prompt(&mut self, ts: i64, text: &str) {
        if let Some(prompt) = crate::transcript::typed_prompt(text) {
            if crate::transcript::awaits_reply(text) {
                self.summary.ending = Ending::Unanswered;
            }
            self.summary.n_prompts += 1;
            if self.summary.prompts.len() < PROMPTS_KEPT {
                self.summary.prompts.push((ts, util::one_line(&prompt, 240)));
            }
        }
    }

    fn take(&mut self, mut r: Record, sidechain: bool) {
        let ts = r.timestamp.as_deref().map(util::parse_time).unwrap_or(0);
        // A subagent's changes are the session's changes.
        if let Some(raw) = r.tool_use_result {
            self.result(raw, r.uuid.take());
        }
        let main = !sidechain && !r.is_sidechain;
        if main {
            self.ended(&r);
        }
        let content = r.message.as_ref().and_then(|m| m.content);
        self.commits(&r.kind, content, ts, r.cwd.as_deref().unwrap_or_default());
        let s = &mut self.summary;
        if ts > 0 && !sidechain {
            if s.started == 0 || ts < s.started {
                s.started = ts;
            }
            s.ended = s.ended.max(ts);
        }
        if !sidechain {
            if s.cwd.is_none() {
                s.cwd = r.cwd;
            }
            if r.version.is_some() {
                s.version = r.version;
            }
            if let Some(branch) = r.git_branch.filter(|b| !b.is_empty()) {
                s.branch = Some(branch);
            }
            if let Some(entrypoint) = &r.entrypoint {
                s.desktop = entrypoint == "claude-desktop";
            }
        }
        match &*r.kind {
            "custom-title" => s.custom_title = r.custom_title.filter(|t| !t.is_empty()),
            "ai-title" => s.ai_title = r.ai_title.filter(|t| !t.is_empty()),
            "agent-name" => s.agent_name = r.agent_name.filter(|t| !t.is_empty()),
            // Written again as it changes, and with nothing once it is left.
            "worktree-state" if !sidechain => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Entered {
                    original_cwd: String,
                    worktree_path: String,
                }
                let raw = r.worktree_session.map(RawValue::get);
                if let Some(entered) = raw.and_then(|raw| serde_json::from_str::<Entered>(raw).ok()) {
                    s.worktree = Some((entered.original_cwd, entered.worktree_path));
                }
            }
            "cost-state" => {
                s.cost = r.total_cost_usd.or(s.cost);
                s.lines_added = r.total_lines_added.unwrap_or(s.lines_added);
                s.lines_removed = r.total_lines_removed.unwrap_or(s.lines_removed);
            }
            "system" if r.subtype.as_deref() == Some("turn_duration") => s.active_ms += r.duration_ms.unwrap_or(0),
            "system" if r.subtype.as_deref() == Some("compact_boundary") && main => s.compactions += 1,
            "attachment" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Attached {
                    #[serde(rename = "type")]
                    kind: String,
                    command_mode: Option<String>,
                    prompt: Option<serde_json::Value>,
                    filename: Option<String>,
                }
                let Some(Ok(a)) = r.attachment.map(|raw| serde_json::from_str::<Attached>(raw.get())) else { return };
                if a.kind == "edited_text_file"
                    && let Some(path) = a.filename
                {
                    if !s.noticed.contains(&path) {
                        s.noticed.push(path);
                    }
                } else if !sidechain
                    && a.kind == "queued_command"
                    && a.command_mode.as_deref() == Some("prompt")
                    && let Some(prompt) = a.prompt
                {
                    let text = crate::transcript::content_text(&prompt);
                    self.prompt(ts, &text);
                }
            }
            "user" if !sidechain && !r.is_meta && !r.is_compact_summary && !r.is_sidechain => {
                let content = r.message.and_then(|m| m.content);
                // Tool results are user records too; they are nothing typed.
                if content.is_some_and(|c| !c.get().contains("\"tool_result\"") || c.get().starts_with('"')) {
                    let text: Vec<String> =
                        blocks(content).into_iter().filter(|b| b.kind == "text").filter_map(|b| b.text).collect();
                    self.prompt(ts, &text.join("\n"));
                }
            }
            "assistant" => {
                let Some(message) = r.message else { return };
                if r.is_api_error_message {
                    return;
                }
                for block in blocks(message.content) {
                    match block.kind.as_str() {
                        "tool_use" => {
                            *s.tools.entry(block.name.unwrap_or_default()).or_default() += 1;
                        }
                        "text" if !sidechain => {
                            if let Some(text) = block.text.filter(|t| !t.trim().is_empty()) {
                                s.last_reply = Some(text);
                            }
                        }
                        _ => {}
                    }
                }
                let Some(model) = message.model.filter(|m| m != "<synthetic>") else { return };
                let model = match s.models.iter().position(|m| *m == model) {
                    Some(at) => at,
                    None => {
                        s.models.push(model);
                        s.models.len() - 1
                    }
                } as u16;
                let Some(u) = message.usage else { return };
                let usage = Usage {
                    input: u.input_tokens,
                    output: u.output_tokens,
                    cache_read: u.cache_read_input_tokens,
                    cache_write: u.cache_creation_input_tokens,
                };
                if main {
                    s.context = usage.input + usage.cache_read + usage.cache_write;
                    s.context_peak = s.context_peak.max(s.context);
                }
                let id = message.id.unwrap_or_default();
                let key = hash((&id, r.request_id.as_deref().unwrap_or("")));
                // Each block of a reply repeats the usage, which grows as it streams.
                match self.seen.get(&key) {
                    Some(&at) => {
                        let old = &mut s.replies[at].usage;
                        old.output = old.output.max(usage.output);
                    }
                    None => {
                        self.seen.insert(key, s.replies.len());
                        s.replies.push(Reply { key, ts, model, usage });
                    }
                }
            }
            _ => {}
        }
    }
}

impl Builder {
    /// Follow where the conversation has got to.
    fn ended(&mut self, r: &Record) {
        let content = r.message.as_ref().and_then(|m| m.content);
        let ending = &mut self.summary.ending;
        match &*r.kind {
            "assistant" if r.is_api_error_message => *ending = Ending::Failed,
            "assistant" if r.message.as_ref().is_some_and(|m| m.model.as_deref() != Some("<synthetic>")) => {
                for block in blocks(content) {
                    match block.kind.as_str() {
                        "text" => {
                            let text = block.text.unwrap_or_default();
                            if !text.trim().is_empty() {
                                *ending = if asks(&text) { Ending::Asked } else { Ending::Replied };
                            }
                        }
                        "tool_use" => {
                            let asking = matches!(block.name.as_deref(), Some("AskUserQuestion" | "ExitPlanMode"));
                            *ending = if asking { Ending::Asked } else { Ending::CutOff };
                        }
                        _ => {}
                    }
                }
            }
            "user" if !r.is_meta && !r.is_compact_summary => {
                let Some(raw) = content.map(RawValue::get) else { return };
                let interrupted = raw.contains("[Request interrupted")
                    && blocks(content).iter().any(|b| {
                        b.kind == "text" && b.text.as_ref().is_some_and(|t| t.starts_with("[Request interrupted"))
                    });
                if interrupted {
                    *ending = Ending::Interrupted;
                } else if raw.starts_with('[') && raw.contains("\"tool_result\"") {
                    // A result, a question's answer included, wants a reply.
                    if *ending != Ending::Interrupted {
                        *ending = Ending::CutOff;
                    }
                }
            }
            _ => {}
        }
    }
}

/// Whether a reply ends on a question.
fn asks(reply: &str) -> bool {
    let last = reply.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    last.trim_end_matches(['*', '_', ')', '"', '\'', '`', ' ']).ends_with('?')
}

/// Every transcript of a subagent filed beside a session.
pub fn subagent_files(sidecar: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else { return };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < 4 {
                    walk(&path, depth + 1, out);
                }
            } else if path.extension().is_some_and(|x| x == "jsonl")
                && entry.file_name().to_string_lossy().starts_with("agent-")
            {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&sidecar.join("subagents"), 0, &mut out);
    out.sort();
    out
}

pub fn summarize(path: &Path, logs: &Logs) -> Summary {
    let mut builder = Builder::default();
    let _ = each_line(path, |_, line| builder.line(line, false));
    let mut summary = builder.finish(path);
    let runs = std::mem::take(&mut summary.runs);
    summary.unfound = git::resolve(&runs, &mut summary.commits, logs);
    summary
}

// ---------------------------------------------------------------------------
// Summaries in the background, with a cache
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Default)]
struct Cache {
    version: u32,
    entries: HashMap<PathBuf, CacheEntry>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
struct CacheEntry {
    stamp: Stamp,
    disk: u64,
    summary: Summary,
}

pub struct Scanned {
    pub path: PathBuf,
    pub disk: u64,
    pub summary: Summary,
}

/// What changes when a session does: the transcript's length and time, and the
/// same for everything in the folder beside it.
type Stamp = (u64, i64, u64, i64);

/// Disk use, total length and newest change of a tree.
pub fn tree(path: &Path) -> (u64, u64, i64) {
    let Ok(meta) = fs::symlink_metadata(path) else { return (0, 0, 0) };
    let mut found = (util::allocated(&meta), if meta.is_dir() { 0 } else { meta.len() }, mtime_ms(&meta));
    if meta.is_dir() {
        for (_, child) in entries(path) {
            let (disk, len, newest) = tree(&child);
            found = (found.0 + disk, found.1 + len, found.2.max(newest));
        }
    }
    found
}

/// Summarize every session, reusing what has not changed, and send each result
/// as it is ready.
pub fn summarize_all(env: &Env, sessions: &[Session], out: Sender<Scanned>) {
    let file = env.app_cache.join("summaries.json");
    let cache: Cache = fs::read(&file)
        .ok()
        .and_then(|b| serde_json::from_slice::<Cache>(&b).ok())
        .filter(|c| c.version == CACHE_VERSION)
        .unwrap_or_default();
    let mut filed = Filed::default();
    let others: Vec<Vec<PathBuf>> = sessions.iter().map(|s| filed.others(s)).collect();
    let logs = Logs::default();
    let fresh: Vec<(PathBuf, CacheEntry, bool)> = sessions
        .par_iter()
        .zip(others)
        .map_with(out, |out, (session, others)| {
            let beside = tree(&session.sidecar());
            let stamp = (session.size, session.mtime, beside.1, beside.2);
            let known = cache.entries.get(&session.path);
            let summary = match known {
                Some(e) if e.stamp == stamp => e.summary.clone(),
                _ => summarize(&session.path, &logs),
            };
            // `disk` starts as that of the transcript alone.
            let disk = session.disk + beside.0 + others.iter().map(|p| util::disk_usage(p)).sum::<u64>();
            let changed = known.is_none_or(|e| e.stamp != stamp || e.disk != disk);
            let _ = out.send(Scanned { path: session.path.clone(), disk, summary: summary.clone() });
            (session.path.clone(), CacheEntry { stamp, disk, summary }, changed)
        })
        .collect();

    // Keep entries of other configuration directories looked at before.
    let changed = fresh.iter().any(|f| f.2);
    let mut kept = cache.entries;
    let before = kept.len();
    for (path, ..) in &fresh {
        kept.remove(path);
    }
    kept.retain(|path, _| path.exists());
    if !changed && kept.len() + fresh.len() == before {
        return;
    }
    kept.extend(fresh.into_iter().map(|(path, entry, _)| (path, entry)));
    if let Ok(bytes) = serde_json::to_vec(&Cache { version: CACHE_VERSION, entries: kept }) {
        let _ = util::write_private(&file, &bytes);
    }
}

// ---------------------------------------------------------------------------
// Sessions that are running now
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
pub struct Live {
    pub pid: u32,
    pub status: String,
    pub name: Option<String>,
}

pub fn live_sessions(env: &Env) -> HashMap<String, Live> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Entry {
        pid: u32,
        session_id: String,
        status: Option<String>,
        name: Option<String>,
    }
    let mut live = HashMap::new();
    for root in &env.claude_dirs {
        let Ok(entries) = fs::read_dir(root.join("sessions")) else { continue };
        for entry in entries.flatten() {
            if entry.path().extension().is_none_or(|x| x != "json") {
                continue;
            }
            let Ok(bytes) = fs::read(entry.path()) else { continue };
            let Ok(e) = serde_json::from_slice::<Entry>(&bytes) else { continue };
            if process_alive(e.pid) {
                live.insert(e.session_id, Live { pid: e.pid, status: e.status.unwrap_or_default(), name: e.name });
            }
        }
    }
    live
}

#[cfg(unix)]
fn process_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
    // Signal 0 only asks whether the process is there.
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

#[cfg(windows)]
fn process_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, STILL_ACTIVE};
    use windows_sys::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            return false;
        }
        let mut code = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok != 0 && code == STILL_ACTIVE as u32
    }
}

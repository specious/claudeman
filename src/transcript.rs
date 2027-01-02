//! A session file read in full, as the conversation it was.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::scan::{self, Usage};
use crate::util;

#[derive(Debug, Default)]
pub struct Transcript {
    pub meta: Meta,
    pub blocks: Vec<Block>,
}

#[derive(Debug, Default, Clone)]
pub struct Meta {
    pub session_id: String,
    pub title: Option<String>,
    pub cwd: Option<String>,
    pub branch: Option<String>,
    pub version: Option<String>,
    pub models: Vec<String>,
    pub effort: Option<String>,
    pub started: i64,
    pub ended: i64,
    pub usage: Usage,
    pub cost: Option<f64>,
}

#[derive(Debug)]
pub struct Block {
    pub kind: Kind,
    pub ts: i64,
    /// Line of the session file it came from, counted from 1.
    pub line: usize,
    pub uuid: String,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PromptKind {
    Typed,
    Command,
    Shell,
}

#[derive(Debug)]
pub struct Image {
    pub media_type: String,
    pub data: String,
    /// Roughly how large the picture is, which outlasts `data`.
    pub bytes: u64,
}

#[derive(Debug)]
pub enum Kind {
    Prompt {
        kind: PromptKind,
        text: String,
        images: Vec<Image>,
        output: Option<String>,
    },
    Reply(String),
    Thinking {
        text: String,
        ms: u64,
    },
    Tool(Box<Tool>),
    Notice {
        text: String,
        error: bool,
    },
    Recap(String),
    Worked(u64),
    /// What compaction put in place of the history before it.
    Summary(String),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Change {
    Added,
    Removed,
    Context,
    Gap,
}

#[derive(Debug)]
pub struct DiffLine {
    pub change: Change,
    pub number: Option<u64>,
    pub text: String,
}

#[derive(Debug, Default)]
pub struct Tool {
    pub name: String,
    /// The argument shown beside the name.
    pub summary: String,
    pub input: Value,
    pub output: Option<String>,
    pub is_error: bool,
    pub diff: Vec<DiffLine>,
    pub images: Vec<Image>,
    /// Where the whole output was saved, when it was too long to keep inline.
    pub full_output: Option<PathBuf>,
    /// The transcript of the subagent this call started.
    pub agent: Option<PathBuf>,
    /// The record the result came in, and its line.
    pub result_uuid: String,
    pub result_line: usize,
}

impl Tool {
    pub fn added_removed(&self) -> (usize, usize) {
        let count = |change| self.diff.iter().filter(|l| l.change == change).count();
        (count(Change::Added), count(Change::Removed))
    }

    /// The whole output, reading it from the side file if it spilled.
    pub fn whole_output(&self) -> Option<String> {
        self.full_output
            .as_ref()
            .and_then(|p| fs::read(p).ok())
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .or_else(|| self.output.clone())
    }
}

/// The text of message content, whether a string or a list of blocks.
pub fn content_text(content: &Value) -> String {
    match content {
        Value::String(s) => s.clone(),
        Value::Array(blocks) => blocks
            .iter()
            .filter(|b| b["type"] == "text")
            .filter_map(|b| b["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn images_in(content: &Value) -> Vec<Image> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["type"] == "image")
        .filter_map(|b| {
            let data = b["source"]["data"].as_str()?.to_string();
            let bytes = data.len() as u64 * 3 / 4;
            Some(Image { media_type: b["source"]["media_type"].as_str()?.to_string(), data, bytes })
        })
        .collect()
}

fn between<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&format!("</{tag}>"))? + start;
    Some(&text[start..end])
}

/// Drop `<tag …>…</tag>` sections that Claude Code added around what was typed.
fn strip_sections(text: &str, tag: &str) -> String {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut out = text.to_string();
    while let Some(start) = out.find(&open) {
        let Some(end) = out[start..].find(&close) else { break };
        out.replace_range(start..start + end + close.len(), "");
    }
    out
}

/// Keep what a paste held, without the tags around it.
fn unwrap_pastes(text: &str) -> String {
    text.lines()
        .filter(|l| !l.starts_with("<pasted_content") && !l.starts_with("</pasted_content"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// What a user record holds: typed by a person, or put there by Claude Code.
enum Said {
    Typed(String),
    Command(String),
    Shell(String),
    Output(String),
    Notice(String),
    Nothing,
}

fn classify(raw: &str) -> Said {
    let text = raw.trim();
    if text.is_empty() {
        return Said::Nothing;
    }
    if text.starts_with("<command-name>") || text.starts_with("<command-message>") {
        let name = between(text, "command-name").unwrap_or("").trim();
        let args = between(text, "command-args").unwrap_or("").trim();
        let name = if name.starts_with('/') || name.is_empty() { name.to_string() } else { format!("/{name}") };
        return Said::Command(format!("{name} {args}").trim().to_string());
    }
    if let Some(command) = between(text, "bash-input").filter(|_| text.starts_with("<bash-input>")) {
        return Said::Shell(command.to_string());
    }
    if text.starts_with("<bash-stdout>") || text.starts_with("<local-command-stdout>") {
        let out = ["bash-stdout", "bash-stderr", "local-command-stdout"]
            .iter()
            .filter_map(|tag| between(text, tag))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        return Said::Output(out);
    }
    if text.starts_with("<task-notification>") {
        let what = between(text, "summary").unwrap_or("Background task reported");
        return Said::Notice(what.trim().to_string());
    }
    if text.starts_with("[Request interrupted") {
        return Said::Notice(text.trim_matches(['[', ']']).to_string());
    }
    if text.starts_with("<local-command-caveat>") || text.starts_with("Caveat: The messages below") {
        return Said::Nothing;
    }
    if text.starts_with("<agent-message") || text.starts_with("<teammate-message") {
        return Said::Notice("Message from another agent".into());
    }
    let mut cleaned = text.to_string();
    for tag in ["system-reminder", "ide_opened_file", "ide_selection"] {
        cleaned = strip_sections(&cleaned, tag);
    }
    let cleaned = unwrap_pastes(cleaned.trim()).trim().to_string();
    if cleaned.is_empty() { Said::Nothing } else { Said::Typed(cleaned) }
}

/// The prompt in a user record, if a person typed one.
pub fn typed_prompt(text: &str) -> Option<String> {
    match classify(text) {
        Said::Typed(t) | Said::Command(t) => Some(t),
        Said::Shell(t) => Some(format!("! {t}")),
        _ => None,
    }
}

/// Whether a user record is a prompt Claude should answer: typed words, not a
/// command that Claude Code carries out by itself.
pub fn awaits_reply(text: &str) -> bool {
    matches!(classify(text), Said::Typed(_))
}

// ---------------------------------------------------------------------------
// Which records are part of the conversation
// ---------------------------------------------------------------------------

struct Line {
    number: usize,
    value: Value,
}

/// Rewinding leaves the abandoned turns in the file. They hang off the live
/// chain and contain something a person typed, which side-by-side tool calls,
/// the other thing that forks the tree, never do.
fn abandoned(lines: &[Line], subagent: bool) -> HashSet<String> {
    let parent = |v: &Value| v["parentUuid"].as_str().or_else(|| v["logicalParentUuid"].as_str()).map(str::to_string);
    let mut by_id: HashMap<&str, &Value> = HashMap::new();
    let mut children: HashMap<String, Vec<&str>> = HashMap::new();
    for line in lines {
        let v = &line.value;
        let Some(id) = v["uuid"].as_str() else { continue };
        if by_id.insert(id, v).is_none()
            && let Some(p) = parent(v)
        {
            children.entry(p).or_default().push(id);
        }
    }
    // Older releases wrote subagents' records into the session's own file; the
    // conversation does not end in one of those.
    let leaf = lines.iter().rev().find(|l| {
        matches!(l.value["type"].as_str(), Some("user" | "assistant"))
            && l.value["uuid"].is_string()
            && (subagent || l.value["isSidechain"] != true)
    });
    let mut chain = HashSet::new();
    let mut at = leaf.and_then(|l| l.value["uuid"].as_str()).map(str::to_string);
    while let Some(id) = at {
        let Some(v) = by_id.get(id.as_str()) else { break };
        if !chain.insert(id) {
            break;
        }
        at = parent(v);
    }

    let typed = |v: &Value| {
        v["type"] == "user"
            && v["isMeta"] != true
            && v["toolUseResult"].is_null()
            && matches!(classify(&content_text(&v["message"]["content"])), Said::Typed(_))
    };
    let mut dropped = HashSet::new();
    for id in &chain {
        for &child in children.get(id).into_iter().flatten() {
            if chain.contains(child) {
                continue;
            }
            let mut subtree = vec![child];
            let mut i = 0;
            while i < subtree.len() && i < 100_000 {
                subtree.extend(children.get(subtree[i]).into_iter().flatten());
                i += 1;
            }
            if subtree.iter().any(|id| by_id.get(id).is_some_and(|v| typed(v))) {
                dropped.extend(subtree.iter().map(|s| s.to_string()));
            }
        }
    }
    dropped
}

// ---------------------------------------------------------------------------
// Building blocks
// ---------------------------------------------------------------------------

fn relative(path: &str, cwd: Option<&str>) -> String {
    match cwd.and_then(|c| path.strip_prefix(c)) {
        Some(rest) if rest.starts_with(['/', '\\']) => rest[1..].to_string(),
        _ => path.to_string(),
    }
}

fn tool_summary(name: &str, input: &Value, cwd: Option<&str>) -> String {
    let text = |key: &str| input[key].as_str().map(str::to_string);
    let path = |key: &str| input[key].as_str().map(|p| relative(p, cwd));
    let found = match name {
        "Bash" | "PowerShell" => text("command"),
        "Read" | "Write" | "Edit" | "MultiEdit" => path("file_path"),
        "NotebookEdit" => path("notebook_path"),
        "Glob" | "Grep" => text("pattern").map(|p| match path("path") {
            Some(dir) => format!("{p} in {dir}"),
            None => p,
        }),
        "WebFetch" => text("url"),
        "WebSearch" | "ToolSearch" => text("query"),
        "Agent" | "Task" => text("description"),
        "Skill" => text("skill").or_else(|| text("command")),
        "AskUserQuestion" => input["questions"][0]["question"].as_str().map(str::to_string),
        "TaskCreate" => text("subject"),
        "SendMessage" => text("to"),
        _ => None,
    };
    let found = found
        .or_else(|| input.as_object()?.values().find_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string)));
    let mut lines = found.as_deref().unwrap_or("").trim().lines();
    let first = lines.next().unwrap_or("");
    let more = if lines.next().is_some() { " …" } else { "" };
    format!("{}{more}", util::one_line(first, 300))
}

fn diff_from(result: &Value) -> Vec<DiffLine> {
    let mut out = Vec::new();
    for hunk in result["structuredPatch"].as_array().into_iter().flatten() {
        if !out.is_empty() {
            out.push(DiffLine { change: Change::Gap, number: None, text: String::new() });
        }
        let mut old = hunk["oldStart"].as_u64().unwrap_or(1);
        let mut new = hunk["newStart"].as_u64().unwrap_or(1);
        for line in hunk["lines"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let mut chars = line.chars();
            let change = match chars.next() {
                Some('+') => Change::Added,
                Some('-') => Change::Removed,
                Some('\\') => continue,
                _ => Change::Context,
            };
            let number = match change {
                Change::Removed => {
                    old += 1;
                    old - 1
                }
                Change::Added => {
                    new += 1;
                    new - 1
                }
                _ => {
                    old += 1;
                    new += 1;
                    new - 1
                }
            };
            out.push(DiffLine { change, number: Some(number), text: chars.as_str().to_string() });
        }
    }
    // A new file has no patch; all of it was added.
    if out.is_empty()
        && result["type"] == "create"
        && let Some(content) = result["content"].as_str()
    {
        out.extend(content.lines().enumerate().map(|(i, line)| DiffLine {
            change: Change::Added,
            number: Some(i as u64 + 1),
            text: line.to_string(),
        }));
    }
    out
}

struct Builder {
    blocks: Vec<Block>,
    /// Tool calls waiting for their result, by id.
    calls: HashMap<String, usize>,
    agents: HashMap<String, PathBuf>,
    cwd: Option<String>,
    /// Where this session's long outputs were saved.
    spills: PathBuf,
}

impl Builder {
    fn push(&mut self, kind: Kind, line: &Line, ts: i64) {
        let uuid = line.value["uuid"].as_str().unwrap_or_default().to_string();
        self.blocks.push(Block { kind, ts, line: line.number, uuid });
    }

    fn prompt(&mut self, said: Said, images: Vec<Image>, line: &Line, ts: i64) {
        let (kind, text) = match said {
            Said::Typed(text) => (PromptKind::Typed, text),
            Said::Command(text) => (PromptKind::Command, text),
            Said::Shell(text) => (PromptKind::Shell, text),
            Said::Nothing if !images.is_empty() => (PromptKind::Typed, String::new()),
            Said::Nothing => return,
            Said::Notice(text) => return self.push(Kind::Notice { text, error: false }, line, ts),
            Said::Output(out) => {
                if let Some(Kind::Prompt { output, kind, .. }) = self.blocks.last_mut().map(|b| &mut b.kind)
                    && *kind != PromptKind::Typed
                {
                    let joined = match output.take() {
                        Some(before) => format!("{before}\n{out}"),
                        None => out,
                    };
                    *output = Some(joined).filter(|s| !s.is_empty());
                } else if !out.is_empty() {
                    self.push(Kind::Notice { text: out, error: false }, line, ts);
                }
                return;
            }
        };
        self.push(Kind::Prompt { kind, text, images, output: None }, line, ts);
    }

    fn result(&mut self, block: &Value, record: &Value, line: usize) {
        let Some(&at) = block["tool_use_id"].as_str().and_then(|id| self.calls.get(id)) else { return };
        let Some(Kind::Tool(tool)) = self.blocks.get_mut(at).map(|b| &mut b.kind) else { return };
        let extra = &record["toolUseResult"];
        tool.result_uuid = record["uuid"].as_str().unwrap_or_default().to_string();
        tool.result_line = line;
        tool.is_error = block["is_error"] == true;
        let content = &block["content"];
        let mut text = content_text(content);
        tool.images = images_in(content);
        if !tool.is_error {
            tool.diff = diff_from(extra);
        }
        if tool.name == "AskUserQuestion"
            && let Some(answers) = extra["answers"].as_object()
        {
            text = answers
                .iter()
                .map(|(q, a)| format!("{q}\n  → {}", a.as_str().map(str::to_string).unwrap_or_else(|| a.to_string())))
                .collect::<Vec<_>>()
                .join("\n");
        }
        // Tool output can say anything, a web page included, so only the file
        // name is taken from it: the file is looked for in this session's own
        // folder of spilled outputs and nowhere else.
        tool.full_output = extra["persistedOutputPath"]
            .as_str()
            .or_else(|| text.split_once("Full output saved to: ")?.1.lines().next())
            .and_then(|p| p.trim().rsplit(['/', '\\']).next())
            .filter(|name| !name.is_empty() && *name != "..")
            .map(|name| self.spills.join(name))
            .filter(|p| p.is_file());
        if tool.agent.is_none()
            && let Some(agent) = extra["agentId"].as_str()
        {
            tool.agent = self.agents.get(agent).cloned();
        }
        tool.output = Some(text).filter(|t| !t.is_empty());
    }

    fn take(&mut self, line: &Line) {
        let v = &line.value;
        let ts = v["timestamp"].as_str().map(util::parse_time).unwrap_or(0);
        match v["type"].as_str().unwrap_or_default() {
            "user" => {
                let content = &v["message"]["content"];
                if let Some(list) = content.as_array() {
                    let results: Vec<&Value> = list.iter().filter(|b| b["type"] == "tool_result").collect();
                    if !results.is_empty() {
                        for block in results {
                            self.result(block, v, line.number);
                        }
                        return;
                    }
                }
                if v["isCompactSummary"] == true {
                    self.push(Kind::Summary(content_text(content)), line, ts);
                } else if v["isMeta"] != true {
                    self.prompt(classify(&content_text(content)), images_in(content), line, ts);
                }
            }
            "assistant" => {
                let message = &v["message"];
                if v["isApiErrorMessage"] == true {
                    let text = content_text(&message["content"]);
                    self.push(Kind::Notice { text, error: true }, line, ts);
                    return;
                }
                if message["model"] == "<synthetic>" {
                    let text = content_text(&message["content"]);
                    if text != "No response requested." && !text.is_empty() {
                        self.push(Kind::Notice { text, error: false }, line, ts);
                    }
                    return;
                }
                for block in message["content"].as_array().into_iter().flatten() {
                    match block["type"].as_str().unwrap_or_default() {
                        "text" => {
                            let text = block["text"].as_str().unwrap_or_default().trim().to_string();
                            if !text.is_empty() {
                                self.push(Kind::Reply(text), line, ts);
                            }
                        }
                        "thinking" => {
                            let text = block["thinking"].as_str().unwrap_or_default().trim().to_string();
                            let ms = v["thinkingDurationMs"].as_u64().unwrap_or(0);
                            if !text.is_empty() {
                                self.push(Kind::Thinking { text, ms }, line, ts);
                            }
                        }
                        "tool_use" => {
                            let id = block["id"].as_str().unwrap_or_default().to_string();
                            let name = block["name"].as_str().unwrap_or("tool").to_string();
                            let input = block["input"].clone();
                            let tool = Tool {
                                summary: tool_summary(&name, &input, self.cwd.as_deref()),
                                agent: self.agents.get(&id).cloned(),
                                name,
                                input,
                                ..Tool::default()
                            };
                            self.calls.insert(id, self.blocks.len());
                            self.push(Kind::Tool(Box::new(tool)), line, ts);
                        }
                        _ => {}
                    }
                }
            }
            "attachment" => {
                let a = &v["attachment"];
                if a["type"] == "queued_command" {
                    let text = content_text(&a["prompt"]);
                    let said = classify(&text);
                    match a["commandMode"].as_str() {
                        Some("prompt") => self.prompt(said, images_in(&a["prompt"]), line, ts),
                        Some("task-notification") => {
                            if let Said::Notice(text) = said {
                                self.push(Kind::Notice { text, error: false }, line, ts);
                            }
                        }
                        _ => {}
                    }
                }
            }
            "system" => {
                let text = v["content"].as_str().unwrap_or_default().to_string();
                match v["subtype"].as_str().unwrap_or_default() {
                    "compact_boundary" => {
                        let m = &v["compactMetadata"];
                        let text = match (m["preTokens"].as_u64(), m["postTokens"].as_u64()) {
                            (Some(a), Some(b)) => {
                                format!("Conversation compacted ({} → {} tokens)", util::count(a), util::count(b))
                            }
                            _ => "Conversation compacted".into(),
                        };
                        self.push(Kind::Notice { text, error: false }, line, ts);
                    }
                    "turn_duration" => {
                        if let Some(ms) = v["durationMs"].as_u64() {
                            self.push(Kind::Worked(ms), line, ts);
                        }
                    }
                    "away_summary" => self.push(Kind::Recap(text), line, ts),
                    "api_error" => {
                        let what = v["error"]["formatted"]
                            .as_str()
                            .or_else(|| v["error"]["message"].as_str())
                            .unwrap_or("request failed");
                        let text = format!(
                            "API error: {what} (attempt {}/{})",
                            v["retryAttempt"].as_u64().unwrap_or(0),
                            v["maxRetries"].as_u64().unwrap_or(0)
                        );
                        // A run of retries is one event.
                        if let Some(Block { kind: Kind::Notice { text: last, error: true }, .. }) =
                            self.blocks.last_mut()
                            && last.starts_with("API error")
                        {
                            *last = text;
                        } else {
                            self.push(Kind::Notice { text, error: true }, line, ts);
                        }
                    }
                    "local_command" => self.prompt(classify(&text), vec![], line, ts),
                    "scheduled_task_fire" | "bridge_status" => self.push(Kind::Notice { text, error: false }, line, ts),
                    "informational" if !text.is_empty() => {
                        self.push(Kind::Notice { text, error: v["level"] == "error" }, line, ts)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Subagent transcripts beside a session, keyed by both the tool call that
/// started each and its agent id.
fn agent_index(sidecar: &Path) -> HashMap<String, PathBuf> {
    let mut map = HashMap::new();
    for path in scan::subagent_files(sidecar) {
        if let Some(id) = path.file_stem().and_then(|s| s.to_str()).and_then(|s| s.strip_prefix("agent-")) {
            map.insert(id.to_string(), path.clone());
        }
        if let Ok(meta) = fs::read(path.with_extension("meta.json"))
            && let Ok(meta) = serde_json::from_slice::<Value>(&meta)
            && let Some(call) = meta["toolUseId"].as_str()
        {
            map.insert(call.to_string(), path.clone());
        }
    }
    map
}

/// The folder of side files a transcript belongs to.
fn sidecar_of(path: &Path) -> PathBuf {
    // A subagent's transcript sits inside its session's folder.
    path.ancestors()
        .find(|a| a.file_name().is_some_and(|n| n == "subagents"))
        .and_then(Path::parent)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| path.with_extension(""))
}

impl Transcript {
    /// Let go of the pictures themselves, which a terminal cannot show.
    pub fn forget_images(&mut self) {
        for block in &mut self.blocks {
            let images = match &mut block.kind {
                Kind::Prompt { images, .. } => images,
                Kind::Tool(tool) => &mut tool.images,
                _ => continue,
            };
            images.iter_mut().for_each(|i| i.data = String::new());
        }
    }

    /// The block that shows a record: by its id, else the last one written
    /// before its line.
    pub fn block_at(&self, uuid: &str, line: usize) -> Option<usize> {
        let by_id = (!uuid.is_empty())
            .then(|| {
                self.blocks
                    .iter()
                    .position(|b| b.uuid == uuid || matches!(&b.kind, Kind::Tool(t) if t.result_uuid == uuid))
            })
            .flatten();
        by_id.or_else(|| self.blocks.iter().rposition(|b| b.line <= line))
    }
}

pub fn load(path: &Path) -> std::io::Result<Transcript> {
    let mut summary = scan::Builder::default();
    let mut lines: Vec<Line> = Vec::new();
    scan::each_line(path, |number, text| {
        summary.line(text, false);
        if let Ok(value) = serde_json::from_str(text) {
            lines.push(Line { number, value });
        }
    })?;

    let subagent = path.ancestors().any(|a| a.file_name().is_some_and(|n| n == "subagents"));
    let mut meta = Meta {
        session_id: path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(),
        ..Meta::default()
    };
    let mut titles = [None, None, None];
    for line in &lines {
        let v = &line.value;
        let s = |key: &str| v[key].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        match v["type"].as_str().unwrap_or_default() {
            "custom-title" => titles[0] = s("customTitle"),
            "ai-title" => titles[1] = s("aiTitle"),
            "agent-name" => titles[2] = s("agentName"),
            "cost-state" => meta.cost = v["totalCostUSD"].as_f64().or(meta.cost),
            _ => {}
        }
        if let Some(ts) = v["timestamp"].as_str().map(util::parse_time).filter(|&t| t > 0) {
            if meta.started == 0 || ts < meta.started {
                meta.started = ts;
            }
            meta.ended = meta.ended.max(ts);
        }
        meta.cwd = meta.cwd.or_else(|| s("cwd"));
        meta.branch = s("gitBranch").or(meta.branch);
        meta.version = s("version").filter(|_| v["type"] != "api-request-shape").or(meta.version);
        meta.effort = s("effort").or(meta.effort);
    }
    meta.title = titles.into_iter().flatten().next();

    let summary = summary.finish(path);
    meta.usage = summary.usage();
    meta.models = summary.models;

    let dropped = abandoned(&lines, subagent);
    let mut builder = Builder {
        blocks: Vec::new(),
        calls: HashMap::new(),
        agents: agent_index(&sidecar_of(path)),
        cwd: meta.cwd.clone(),
        spills: sidecar_of(path).join("tool-results"),
    };
    let mut seen = HashSet::new();
    // Each record is let go once its blocks are made.
    for line in lines {
        let v = &line.value;
        if v["isSidechain"] == true && !subagent {
            continue;
        }
        if let Some(id) = v["uuid"].as_str()
            && (dropped.contains(id) || !seen.insert(id.to_string()))
        {
            continue;
        }
        builder.take(&line);
    }
    Ok(Transcript { meta, blocks: builder.blocks })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;

    pub fn write_session(dir: &Path, name: &str, records: &[Value]) -> PathBuf {
        fs::create_dir_all(dir).unwrap();
        let path = dir.join(format!("{name}.jsonl"));
        let text: String = records.iter().map(|r| format!("{r}\n")).collect();
        fs::write(&path, text).unwrap();
        path
    }

    pub fn user(uuid: &str, parent: Option<&str>, text: &str) -> Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "timestamp": "2026-12-01T10:00:00Z",
               "cwd": "/w/p", "message": {"role": "user", "content": text}})
    }

    pub fn assistant(uuid: &str, parent: &str, block: Value) -> Value {
        json!({"type": "assistant", "uuid": uuid, "parentUuid": parent, "timestamp": "2026-12-01T10:00:01Z",
               "requestId": "r1", "message": {"id": "m1", "model": "claude-x", "content": [block],
               "usage": {"input_tokens": 5, "output_tokens": 7}}})
    }

    fn result(uuid: &str, parent: &str, id: &str, text: &str, extra: Value) -> Value {
        json!({"type": "user", "uuid": uuid, "parentUuid": parent, "toolUseResult": extra,
               "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}})
    }

    fn prompts(t: &Transcript) -> Vec<&str> {
        t.blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Prompt { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn follows_the_live_branch_and_keeps_side_by_side_calls() {
        let dir = std::env::temp_dir().join(format!("cm-tr-{}", std::process::id()));
        let call =
            |id: &str| json!({"type": "tool_use", "id": id, "name": "Edit", "input": {"file_path": "/w/p/a.rs"}});
        let patch = json!({"structuredPatch": [{"oldStart": 3, "newStart": 3, "lines": [" a", "-b", "+c"]}]});
        let path = write_session(
            &dir,
            "s",
            &[
                user("u1", None, "first"),
                assistant("a1", "u1", call("t1")),
                assistant("a2", "a1", call("t2")),
                result("r1", "a1", "t1", "ok one", patch),
                result("r2", "a2", "t2", "ok two", json!({})),
                // Abandoned by a rewind.
                assistant("a3", "r2", json!({"type": "text", "text": "done"})),
                user("u2", Some("a3"), "rewound away"),
                user("u3", Some("a3"), "kept"),
            ],
        );
        let t = load(&path).unwrap();
        assert_eq!(prompts(&t), ["first", "kept"]);
        let tools: Vec<&Tool> = t
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Tool(tool) => Some(&**tool),
                _ => None,
            })
            .collect();
        assert_eq!(tools.len(), 2);
        assert_eq!(tools[0].summary, "a.rs");
        assert_eq!(tools[0].output.as_deref(), Some("ok one"));
        assert_eq!(tools[1].output.as_deref(), Some("ok two"));
        assert_eq!(tools[0].added_removed(), (1, 1));
        assert_eq!(tools[0].diff[1].number, Some(4));
        // Three records of one reply count its tokens once.
        assert_eq!(t.meta.usage.input, 5);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn spilled_output_is_only_read_from_the_sessions_own_folder() {
        let dir = std::env::temp_dir().join(format!("cm-spill-{}", std::process::id()));
        fs::create_dir_all(dir.join("s/tool-results")).unwrap();
        fs::create_dir_all(dir.join("other/tool-results")).unwrap();
        fs::write(dir.join("s/tool-results/mine.txt"), "mine in full").unwrap();
        fs::write(dir.join("other/tool-results/theirs.txt"), "not for this session").unwrap();
        let call = |id: &str| json!({"type": "tool_use", "id": id, "name": "Bash", "input": {"command": "x"}});
        let saved =
            |p: &Path| format!("<persisted-output>\nFull output saved to: {}\n</persisted-output>", p.display());
        let path = write_session(
            &dir,
            "s",
            &[
                user("u1", None, "go"),
                assistant("a1", "u1", call("t1")),
                result("r1", "a1", "t1", &saved(Path::new("/moved/elsewhere/tool-results/mine.txt")), json!({})),
                assistant("a2", "r1", call("t2")),
                result("r2", "a2", "t2", &saved(&dir.join("other/tool-results/theirs.txt")), json!({})),
            ],
        );
        let t = load(&path).unwrap();
        let outputs: Vec<String> = t
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                Kind::Tool(tool) => tool.whole_output(),
                _ => None,
            })
            .collect();
        assert_eq!(outputs[0], "mine in full");
        assert!(!outputs[1].contains("not for this session"), "{}", outputs[1]);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn reads_commands_and_pastes() {
        assert_eq!(
            typed_prompt("<command-name>/compact</command-name><command-args></command-args>").as_deref(),
            Some("/compact")
        );
        assert_eq!(typed_prompt("see\n<pasted_content id=\"a\">\nx\n</pasted_content>").as_deref(), Some("see\nx"));
        assert_eq!(typed_prompt("<system-reminder>no</system-reminder>"), None);
        assert_eq!(typed_prompt("<bash-input>ls</bash-input>").as_deref(), Some("! ls"));
    }
}

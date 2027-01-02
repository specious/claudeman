//! What could go: sessions worth a second look, what deleted sessions left
//! behind, and the caches Claude Code's own cleanup would otherwise take.
//! Nothing here deletes anything; it says what there is and why.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::Env;
use crate::scan::{self, Project, Session};
use crate::util;

const DAY: i64 = 86_400_000;
/// Nothing written this lately is offered, save sessions: it may be in use.
const RECENT: i64 = DAY;
/// Caches are offered once this old.
const STALE: i64 = 7 * DAY;
/// A session that takes this much room is large.
const LARGE: u64 = 20 * 1024 * 1024;
/// Claude Code's copies of `.claude.json`: the newest are not offered.
const BACKUPS_KEPT: usize = 5;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Empty,
    Brief,
    Old,
    Gone,
    /// Of a worktree since removed, from a repository that is still there.
    Worktree,
    Large,
    Leftovers,
    Debug,
    Pastes,
    Snapshots,
    Backups,
    Temporary,
    Logs,
    /// Sessions claudeman kept that are no longer where they were.
    Removed,
}

#[derive(Clone, Debug)]
pub struct Candidate {
    pub path: PathBuf,
    pub name: String,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Clone, Debug)]
pub struct Category {
    pub kind: Kind,
    pub name: String,
    pub about: &'static str,
    pub items: Vec<Candidate>,
}

impl Category {
    pub fn size(&self) -> u64 {
        self.items.iter().map(|c| c.size).sum()
    }

    pub fn of_sessions(&self) -> bool {
        matches!(self.kind, Kind::Empty | Kind::Brief | Kind::Old | Kind::Gone | Kind::Worktree | Kind::Large)
    }

    /// The heading it goes under.
    pub fn group(&self) -> &'static str {
        match self.kind {
            _ if self.of_sessions() => "sessions",
            Kind::Removed => "kept by claudeman",
            Kind::Leftovers => "left behind",
            _ => "caches and logs",
        }
    }
}

fn category(kind: Kind, name: impl Into<String>, about: &'static str, mut items: Vec<Candidate>) -> Category {
    // The most room first.
    items.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    Category { kind, name: name.into(), about, items }
}

/// Sessions that are candidates, of those that have been read. Those in
/// `spared`, running or kept, are never among them. `old` is in days.
pub fn sessions(all: &[Session], projects: &[Project], spared: &HashSet<String>, old: u32, now: i64) -> Vec<Category> {
    let read: Vec<(&Session, &scan::Summary)> =
        all.iter().filter(|s| !spared.contains(&s.id)).filter_map(|s| Some((s, s.summary.as_ref()?))).collect();
    let mut gone: HashSet<&str> = projects.iter().filter(|p| p.gone).map(|p| p.name.as_str()).collect();
    // A worktree that was removed is no project lost: its repository is there.
    let removed: HashSet<&str> = projects
        .iter()
        .filter(|p| p.gone && p.worktree.as_ref().is_some_and(|w| !gone.contains(w.repo.as_str())))
        .map(|p| p.name.as_str())
        .collect();
    gone.retain(|name| !removed.contains(name));
    let pick = |wanted: &dyn Fn(&Session, &scan::Summary) -> bool| -> Vec<Candidate> {
        read.iter()
            .filter(|(s, x)| wanted(s, x))
            .map(|(s, _)| Candidate { path: s.path.clone(), name: s.title(), size: s.disk, mtime: s.when() })
            .collect()
    };
    let empty = |x: &scan::Summary| x.replies.is_empty() && x.files.is_empty();
    vec![
        category(
            Kind::Empty,
            "empty",
            "Claude never replied in these. Opening claude and leaving again is enough to make one.",
            pick(&|_, x| empty(x)),
        ),
        category(
            Kind::Brief,
            "brief",
            "One prompt at most, no tools, two replies at most. Look before deleting: a short answer can be a good one.",
            pick(&|_, x| !empty(x) && x.n_prompts <= 1 && x.n_tools() == 0 && x.replies.len() <= 2),
        ),
        category(
            Kind::Gone,
            "folder gone",
            "The directory these worked in is no longer there. A project that was moved or renamed shows up here too.",
            pick(&|s, _| gone.contains(s.project.as_str())),
        ),
        category(
            Kind::Worktree,
            "removed worktrees",
            "Worked in a worktree that has since been removed, from a repository that is still there. Claude Code removes the worktrees it made once nothing in them is left to commit.",
            pick(&|s, _| removed.contains(s.project.as_str())),
        ),
        category(
            Kind::Old,
            format!("over {old} days old"),
            "Not added to for this long. a changes the age.",
            pick(&|s, _| now - s.when() > i64::from(old) * DAY),
        ),
        category(
            Kind::Large,
            "large",
            "Over 20 MB each, counting subagents, saved outputs and the copies kept for rewinding.",
            pick(&|s, _| s.disk >= LARGE),
        ),
    ]
}

/// The session an entry is filed under, if its name starts with an id.
fn session_of(name: &str) -> Option<&str> {
    let id = name.get(..36)?;
    let shaped = id.char_indices().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => c == '-',
        _ => c.is_ascii_hexdigit(),
    });
    shaped.then_some(id)
}

fn entries(dir: &Path) -> impl Iterator<Item = (String, PathBuf)> {
    fs::read_dir(dir).into_iter().flatten().flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path()))
}

/// Where a file is, briefly: from the Claude directory it is in, with ids cut to
/// their first eight letters.
fn name(env: &Env, path: &Path) -> String {
    let Some(rest) = env.claude_dirs.iter().find_map(|d| path.strip_prefix(d).ok()) else {
        return util::tilde(path, &env.home);
    };
    let parts: Vec<String> = rest
        .components()
        .map(|part| {
            let part = part.as_os_str().to_string_lossy();
            match session_of(&part) {
                Some(id) => format!("{}{}", &id[..8], &part[id.len()..]),
                None => part.into_owned(),
            }
        })
        .collect();
    parts.join("/")
}

/// A file or tree as a candidate, unless written too lately.
fn candidate(env: &Env, path: PathBuf, idle: i64, now: i64) -> Option<Candidate> {
    let (size, _, mtime) = scan::tree(&path);
    (mtime > 0 && now - mtime > idle).then(|| Candidate { name: name(env, &path), path, size, mtime })
}

/// What no session owns any longer. `ids` are those that have transcripts.
fn leftovers(env: &Env, ids: &HashSet<String>, now: i64) -> Vec<Candidate> {
    let mut found = Vec::new();
    let mut add = |name: &str, path: PathBuf| {
        if session_of(name).is_some_and(|id| !ids.contains(id)) {
            found.extend(candidate(env, path, RECENT, now));
        }
    };
    for root in &env.claude_dirs {
        for dir in ["file-history", "session-env", "tasks", "uploads", "image-cache", "dev-mods", "debug", "todos"] {
            entries(&root.join(dir)).for_each(|(name, path)| add(&name, path));
        }
        for (name, path) in entries(root) {
            if let Some(rest) = name.strip_prefix("security_warnings_state_") {
                add(rest, path);
            }
        }
        for (_, project) in entries(&root.join("projects")) {
            entries(&project).for_each(|(name, path)| add(&name, path));
        }
    }
    found
}

/// Files under `dir`, each on its own. Links in it are neither followed nor
/// offered: what they lead to is not Claude's to clear.
fn files(env: &Env, dir: &Path, idle: i64, now: i64, out: &mut Vec<Candidate>) {
    for (_, path) in entries(dir) {
        match fs::symlink_metadata(&path) {
            Ok(m) if m.is_dir() => files(env, &path, idle, now, out),
            Ok(m) if m.is_file() => out.extend(candidate(env, path, idle, now)),
            _ => {}
        }
    }
}

/// Leftovers and caches, from a look at the disk.
pub fn junk(env: &Env, ids: &HashSet<String>, now: i64) -> Vec<Category> {
    let left = leftovers(env, ids, now);
    let owned: HashSet<PathBuf> = left.iter().map(|c| c.path.clone()).collect();
    let under = |names: &[&str]| {
        let mut out = Vec::new();
        for root in &env.claude_dirs {
            names.iter().for_each(|name| files(env, &root.join(name), STALE, now, &mut out));
        }
        out.retain(|c| !owned.contains(&c.path));
        out
    };

    let mut backups = under(&["backups"]);
    backups.sort_by_key(|c| std::cmp::Reverse(c.mtime));
    let backups = backups.split_off(backups.len().min(BACKUPS_KEPT));

    let roots = env.roots();
    let root = |label: &str| roots.iter().filter(move |r| r.label == label).map(|r| r.path.clone()).next();
    // A directory for each project or number, and in it one for each session.
    let temporary = root("scratch")
        .into_iter()
        .flat_map(|dir| entries(&dir).filter(|(name, _)| name != "bundled-skills").collect::<Vec<_>>())
        .flat_map(|(_, group)| entries(&group).collect::<Vec<_>>())
        .filter_map(|(_, path)| candidate(env, path, STALE, now))
        // Nothing to be had from an empty one.
        .filter(|c| c.size > 0)
        .collect();
    let mut logs = Vec::new();
    if let Some(dir) = root("mcp logs") {
        files(env, &dir, STALE, now, &mut logs);
    }

    vec![
        category(
            Kind::Leftovers,
            "orphaned files",
            "Copies kept for rewinding, saved outputs, task lists and the like, whose session has no transcript left.",
            left,
        ),
        category(
            Kind::Temporary,
            "temporary files",
            "Scratch folders of sessions, untouched for a week. A restart of the computer clears most of these anyway.",
            temporary,
        ),
        category(
            Kind::Debug,
            "debug logs",
            "Logs and telemetry, a week old or more.",
            under(&["debug", "telemetry", "logs", "statsig"]),
        ),
        category(Kind::Logs, "MCP logs", "What MCP servers logged, a week old or more.", logs),
        category(
            Kind::Pastes,
            "pasted text",
            "Large pastes, a week old or more. The prompt history cannot bring one back once it is gone.",
            under(&["paste-cache"]),
        ),
        category(
            Kind::Snapshots,
            "shell snapshots",
            "Your shell's functions and aliases as each session captured them, a week old or more.",
            under(&["shell-snapshots"]),
        ),
        category(Kind::Backups, "settings backups", "Older copies of .claude.json. The five newest stay.", backups),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_cache_is_not_followed() {
        let base = std::env::temp_dir().join(format!("cm-link-{}", std::process::id()));
        let claude = base.join("claude");
        fs::create_dir_all(claude.join("debug")).unwrap();
        fs::create_dir_all(base.join("outside")).unwrap();
        fs::write(base.join("outside/mine.txt"), "x").unwrap();
        std::os::unix::fs::symlink(base.join("outside"), claude.join("debug/folder")).unwrap();
        std::os::unix::fs::symlink(base.join("outside/mine.txt"), claude.join("debug/file")).unwrap();
        let env = Env::detect(Some(claude)).unwrap();

        let found = junk(&env, &HashSet::new(), util::now_ms() + 30 * DAY);
        let debug: Vec<&Path> =
            found.iter().filter(|c| c.kind == Kind::Debug).flat_map(|c| &c.items).map(|c| c.path.as_path()).collect();
        assert!(debug.is_empty(), "{debug:?}");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn finds_only_what_no_session_owns() {
        let base = std::env::temp_dir().join(format!("cm-junk-{}", std::process::id()));
        let claude = base.join("claude");
        let (mine, theirs) = ("11111111-1111-4111-8111-111111111111", "22222222-2222-4222-8222-222222222222");
        for id in [mine, theirs] {
            fs::create_dir_all(claude.join("file-history").join(id)).unwrap();
            fs::write(claude.join("file-history").join(id).join("a@v1"), "x").unwrap();
            fs::create_dir_all(claude.join("projects/-w-p").join(id).join("tool-results")).unwrap();
        }
        fs::create_dir_all(claude.join("projects/-w-p/memory")).unwrap();
        fs::create_dir_all(claude.join("tasks/a-team")).unwrap();
        fs::create_dir_all(claude.join("shell-snapshots")).unwrap();
        fs::write(claude.join("shell-snapshots/s.sh"), "x").unwrap();
        fs::create_dir_all(claude.join("backups")).unwrap();
        for n in 0..7 {
            fs::write(claude.join(format!("backups/.claude.json.backup.{n}")), "{}").unwrap();
        }
        let env = Env::detect(Some(claude.clone())).unwrap();
        let ids = HashSet::from([mine.to_string()]);

        // Too lately written to offer.
        let now = util::now_ms();
        assert!(junk(&env, &ids, now).iter().all(|c| c.items.is_empty()));

        let found = junk(&env, &ids, now + 30 * DAY);
        let of = |kind| found.iter().find(|c| c.kind == kind).unwrap();
        let mut left: Vec<&Path> = of(Kind::Leftovers).items.iter().map(|c| c.path.as_path()).collect();
        left.sort();
        assert_eq!(left, [claude.join("file-history").join(theirs), claude.join("projects/-w-p").join(theirs)]);
        assert_eq!(of(Kind::Snapshots).items.len(), 1);
        assert_eq!(of(Kind::Backups).items.len(), 2);
        fs::remove_dir_all(base).unwrap();
    }
}

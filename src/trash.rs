//! Deleting: into our own trash by default, so it can be taken back.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::keep;
use crate::paths::Env;
use crate::scan::{Filed, Session};
use crate::util;

/// What is about to be removed.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    pub label: String,
    pub items: Vec<(PathBuf, u64)>,
    /// When several sessions go at once, what each is called.
    pub names: Vec<String>,
    /// Transcripts among the items: none may be running when they are removed.
    pub transcripts: Vec<PathBuf>,
    /// Sessions whose prompts can also be dropped from `history.jsonl`.
    pub sessions: Vec<(PathBuf, String)>,
}

impl Plan {
    pub fn size(&self) -> u64 {
        self.items.iter().map(|(_, s)| s).sum()
    }

    pub fn history_lines(&self) -> usize {
        self.by_history()
            .iter()
            .map(|(file, ids)| {
                fs::read_to_string(file).map(|t| t.lines().filter(|l| of_session(l, ids)).count()).unwrap_or(0)
            })
            .sum()
    }

    fn by_history(&self) -> Vec<(PathBuf, HashSet<&str>)> {
        let mut files: Vec<(PathBuf, HashSet<&str>)> = Vec::new();
        for (file, id) in &self.sessions {
            match files.iter_mut().find(|(f, _)| f == file) {
                Some((_, ids)) => {
                    ids.insert(id);
                }
                None => files.push((file.clone(), HashSet::from([id.as_str()]))),
            }
        }
        files
    }
}

fn of_session(line: &str, ids: &HashSet<&str>) -> bool {
    serde_json::from_str::<serde_json::Value>(line)
        .is_ok_and(|v| v["sessionId"].as_str().is_some_and(|id| ids.contains(id)))
}

/// Everything filed under these sessions. `all` is every known session, so that
/// files shared with a copy elsewhere are left for it.
pub fn plan_sessions(targets: &[&Session], all: &[Session]) -> Plan {
    let doomed: HashSet<&Path> = targets.iter().map(|s| s.path.as_path()).collect();
    let mut items: Vec<PathBuf> = Vec::new();
    let mut sessions = Vec::new();
    let mut filed = Filed::default();
    for session in targets {
        let survivor = all.iter().any(|o| o.id == session.id && !doomed.contains(o.path.as_path()));
        let shared = if survivor { filed.shared_files(session) } else { vec![] };
        items.extend(filed.files(session).into_iter().filter(|p| !shared.contains(p)));
        if !survivor {
            sessions.push((session.root.join("history.jsonl"), session.id.clone()));
        }
    }
    items.sort();
    items.dedup();
    let label = match targets {
        [one] => one.title(),
        many => format!("{} sessions", many.len()),
    };
    let items = items.into_iter().map(|p| (p.clone(), util::disk_usage(&p))).collect();
    let names = if targets.len() > 1 { targets.iter().map(|s| s.title()).collect() } else { vec![] };
    let transcripts = targets.iter().map(|s| s.path.clone()).collect();
    Plan { label, items, names, transcripts, sessions }
}

pub fn plan_path(path: &Path) -> Plan {
    Plan {
        label: path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        items: vec![(path.to_path_buf(), util::disk_usage(path))],
        ..Plan::default()
    }
}

/// Why a path must not be deleted from here, if it must not.
pub fn protected(env: &Env, path: &Path) -> Option<&'static str> {
    if env.claude_dirs.iter().any(|d| d == path || d.starts_with(path)) || path == env.home {
        return Some("that is a whole configuration directory");
    }
    // By name too: inside WSL the Windows side has its own of each.
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
    if path == env.claude_json || name == ".claude.json" {
        return Some("it holds your account and project trust; Claude Code needs it");
    }
    if name == ".credentials.json" {
        return Some("it is your login");
    }
    for dir in &env.claude_dirs {
        let Ok(rest) = path.strip_prefix(dir) else { continue };
        let first = rest.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
        match first.as_deref() {
            Some("sessions") => return Some("running sessions register themselves there"),
            Some("projects") if rest.components().count() == 1 => return Some("that is every session you have"),
            _ => {}
        }
        return None;
    }
    let ours = env.roots().iter().any(|r| path.starts_with(&r.path) && path != r.path);
    (!ours).then_some("it is outside the directories Claude writes to")
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Moved {
    pub original: PathBuf,
    pub stored: String,
    pub size: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct Manifest {
    pub label: String,
    pub deleted: i64,
    pub items: Vec<Moved>,
    pub history: Vec<(PathBuf, Vec<String>)>,
}

#[derive(Debug, Clone)]
pub struct Entry {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl Entry {
    pub fn size(&self) -> u64 {
        self.manifest.items.iter().map(|i| i.size).sum()
    }
}

fn trash_dir(env: &Env) -> PathBuf {
    env.app_data.join("trash")
}

fn remove(path: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(m) if m.is_dir() => fs::remove_dir_all(path),
        Ok(_) => fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(from)?;
    if meta.is_symlink() {
        let target = fs::read_link(from)?;
        #[cfg(unix)]
        return std::os::unix::fs::symlink(target, to);
        #[cfg(windows)]
        return if from.is_dir() {
            std::os::windows::fs::symlink_dir(target, to)
        } else {
            std::os::windows::fs::symlink_file(target, to)
        };
    }
    if meta.is_dir() {
        fs::create_dir_all(to)?;
        for entry in fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
    } else {
        fs::copy(from, to)?;
    }
    Ok(())
}

/// Move a file or tree. An error leaves `from` whole and nothing at `to`;
/// `Ok(Some(why))` says `to` is complete but not all of `from` would go.
fn move_path(from: &Path, to: &Path) -> io::Result<Option<io::Error>> {
    if fs::rename(from, to).is_ok() {
        return Ok(None);
    }
    // A different file system: copy the whole tree before removing anything.
    if let Err(e) = copy_tree(from, to) {
        let _ = remove(to);
        return Err(e);
    }
    Ok(remove(from).err())
}

/// Take matching lines out of a history file, returning them.
fn prune_history(file: &Path, ids: &HashSet<&str>) -> io::Result<Vec<String>> {
    let text = match fs::read_to_string(file) {
        Ok(t) => t,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(e),
    };
    let (gone, kept): (Vec<&str>, Vec<&str>) = text.lines().partition(|l| of_session(l, ids));
    if !gone.is_empty() {
        let mut out = kept.join("\n");
        if !out.is_empty() {
            out.push('\n');
        }
        util::write_private(file, out.as_bytes())?;
    }
    Ok(gone.into_iter().map(str::to_string).collect())
}

pub struct Outcome {
    pub removed: usize,
    pub errors: Vec<String>,
}

pub fn delete(env: &Env, plan: &Plan, permanent: bool, drop_history: bool) -> io::Result<Outcome> {
    let mut outcome = Outcome { removed: 0, errors: vec![] };
    let now = util::now_ms();
    let mut manifest = Manifest { label: plan.label.clone(), deleted: now, items: vec![], history: vec![] };
    let mut dir = trash_dir(env).join(now.to_string());
    if !permanent {
        let mut n = 1;
        while dir.exists() {
            dir = trash_dir(env).join(format!("{now}-{n}"));
            n += 1;
        }
        fs::create_dir_all(dir.join("files"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(trash_dir(env), fs::Permissions::from_mode(0o700))?;
        }
    }
    let save = |manifest: &Manifest| -> io::Result<()> {
        util::write_private(&dir.join("manifest.json"), &serde_json::to_vec_pretty(manifest)?)
    };

    let there: Vec<Moved> = plan
        .items
        .iter()
        .enumerate()
        .filter(|(_, (path, _))| fs::symlink_metadata(path).is_ok())
        .map(|(i, (path, size))| Moved { original: path.clone(), stored: format!("{i}"), size: *size })
        .collect();
    // Record first, so an interrupted move can still be undone: what was not
    // yet moved is not found in the trash, and is passed over.
    if !permanent {
        manifest.items = there.clone();
        save(&manifest)?;
    }
    for item in &there {
        let done = if permanent {
            remove(&item.original)
        } else {
            match move_path(&item.original, &dir.join("files").join(&item.stored)) {
                Ok(None) => Ok(()),
                // The copy in the trash is whole, and may be all that is.
                Ok(Some(e)) => Err(e),
                Err(e) => {
                    manifest.items.retain(|m| m.stored != item.stored);
                    Err(e)
                }
            }
        };
        match done {
            Ok(()) => outcome.removed += 1,
            Err(e) => outcome.errors.push(format!("{}: {e}", item.original.display())),
        }
    }

    if drop_history && outcome.errors.is_empty() {
        for (file, ids) in plan.by_history() {
            match prune_history(&file, &ids) {
                Ok(lines) if !lines.is_empty() => manifest.history.push((file, lines)),
                Ok(_) => {}
                Err(e) => outcome.errors.push(format!("{}: {e}", file.display())),
            }
        }
    }
    // A kept copy goes only once all of the original has: with it to the
    // trash, or for good.
    if outcome.errors.is_empty() {
        for (_, id) in &plan.sessions {
            let done = if permanent { keep::release(env, id) } else { keep::stash(env, id, &dir) };
            if let Err(e) = done {
                outcome.errors.push(format!("kept copy of {id}: {e}"));
            }
        }
    }
    if !permanent {
        save(&manifest)?;
    }
    Ok(outcome)
}

pub fn list(env: &Env) -> Vec<Entry> {
    let mut found: Vec<Entry> = fs::read_dir(trash_dir(env))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let manifest = serde_json::from_slice(&fs::read(e.path().join("manifest.json")).ok()?).ok()?;
            Some(Entry { dir: e.path(), manifest })
        })
        .collect();
    found.sort_by_key(|e| std::cmp::Reverse(e.manifest.deleted));
    found
}

/// A history file with `lines` back where their times place them: Claude Code
/// offers the last lines first.
fn merge_history(text: &str, lines: &[String]) -> String {
    let time = |line: &str| serde_json::from_str::<Value>(line).ok()?["timestamp"].as_i64();
    let mut back: Vec<(Option<i64>, &str)> = lines.iter().map(|l| (time(l), l.as_str())).collect();
    back.sort_by_key(|x| x.0);
    let mut back = back.into_iter().peekable();
    let mut out = String::new();
    let mut push = |line: &str| {
        out.push_str(line);
        out.push('\n');
    };
    for line in text.lines() {
        if let Some(at) = time(line) {
            while let Some((_, earlier)) = back.next_if(|(t, _)| t.is_some_and(|t| t < at)) {
                push(earlier);
            }
        }
        push(line);
    }
    back.for_each(|(_, line)| push(line));
    out
}

/// Put everything back. Nothing that exists again is overwritten.
pub fn restore(env: &Env, entry: &Entry) -> io::Result<Outcome> {
    let mut outcome = Outcome { removed: 0, errors: vec![] };
    let mut left = Vec::new();
    for item in &entry.manifest.items {
        let stored = entry.dir.join("files").join(&item.stored);
        if fs::symlink_metadata(&stored).is_err() {
            continue;
        }
        let done = if fs::symlink_metadata(&item.original).is_ok() {
            Err(io::Error::other("something is there already"))
        } else {
            item.original
                .parent()
                .map_or(Ok(()), fs::create_dir_all)
                .and_then(|()| move_path(&stored, &item.original))
                .map(drop)
        };
        match done {
            Ok(()) => outcome.removed += 1,
            Err(e) => {
                outcome.errors.push(format!("{}: {e}", item.original.display()));
                left.push(item.clone());
            }
        }
    }
    for (file, lines) in &entry.manifest.history {
        let text = fs::read_to_string(file).unwrap_or_default();
        util::write_private(file, merge_history(&text, lines).as_bytes())?;
    }
    let copies = keep::unstash(env, &entry.dir, left.is_empty());
    if let Err(e) = &copies {
        outcome.errors.push(format!("kept copy: {e}"));
    }
    if left.is_empty() && copies.is_ok() {
        fs::remove_dir_all(&entry.dir)?;
    } else {
        let manifest = Manifest { items: left, history: vec![], ..entry.manifest.clone() };
        util::write_private(&entry.dir.join("manifest.json"), &serde_json::to_vec_pretty(&manifest)?)?;
    }
    Ok(outcome)
}

pub fn purge(entry: &Entry) -> io::Result<()> {
    remove(&entry.dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan;

    #[test]
    fn deletes_and_restores_a_session() {
        let base = std::env::temp_dir().join(format!("cm-trash-{}", std::process::id()));
        let claude = base.join("claude");
        let project = claude.join("projects/-w-p");
        fs::create_dir_all(project.join("abc/subagents")).unwrap();
        fs::create_dir_all(claude.join("file-history/abc")).unwrap();
        fs::write(project.join("abc.jsonl"), "{}\n").unwrap();
        fs::write(project.join("abc/subagents/agent-1.jsonl"), "{}\n").unwrap();
        fs::write(project.join("abcd.jsonl"), "{}\n").unwrap();
        fs::write(claude.join("file-history/abc/x@v1"), "x").unwrap();
        // Its own old copy and task lists go; a session named alike keeps its.
        fs::write(project.join("abc.jsonl.bak"), "{}\n").unwrap();
        fs::create_dir_all(claude.join("todos")).unwrap();
        for name in ["abc.json", "abc-agent-abc.json", "abcd.json"] {
            fs::write(claude.join("todos").join(name), "[]").unwrap();
        }
        fs::write(claude.join("history.jsonl"), "{\"sessionId\":\"abc\"}\n{\"sessionId\":\"abcd\"}\n").unwrap();

        let mut env = Env::detect(Some(claude.clone())).unwrap();
        env.app_data = base.join("data");
        let (_, sessions) = scan::discover(&env);
        let target = sessions.iter().find(|s| s.id == "abc").unwrap();
        let plan = plan_sessions(&[target], &sessions);
        assert_eq!(plan.history_lines(), 1);
        let outcome = delete(&env, &plan, false, true).unwrap();
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert!(!project.join("abc.jsonl").exists());
        assert!(!project.join("abc").exists());
        assert!(!claude.join("file-history/abc").exists());
        assert!(!project.join("abc.jsonl.bak").exists());
        assert!(!claude.join("todos/abc.json").exists());
        assert!(!claude.join("todos/abc-agent-abc.json").exists());
        assert!(claude.join("todos/abcd.json").exists());
        assert!(project.join("abcd.jsonl").exists());
        assert_eq!(fs::read_to_string(claude.join("history.jsonl")).unwrap(), "{\"sessionId\":\"abcd\"}\n");

        let entries = list(&env);
        assert_eq!(entries.len(), 1);
        assert!(restore(&env, &entries[0]).unwrap().errors.is_empty());
        assert!(project.join("abc.jsonl").exists());
        assert!(project.join("abc/subagents/agent-1.jsonl").exists());
        assert!(claude.join("file-history/abc/x@v1").exists());
        assert!(claude.join("todos/abc-agent-abc.json").exists());
        assert!(fs::read_to_string(claude.join("history.jsonl")).unwrap().contains("\"abc\""));
        assert!(list(&env).is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn history_goes_back_in_order() {
        let line = |t: u32| format!("{{\"timestamp\":{t}}}");
        let now = format!("{}\n{}\n", line(2), line(4));
        let merged = merge_history(&now, &[line(5), line(1), line(3)]);
        assert_eq!(merged, [1, 2, 3, 4, 5].map(|t| line(t) + "\n").concat());
    }

    #[test]
    fn refuses_what_must_stay() {
        let base = std::env::temp_dir().join(format!("cm-prot-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let env = Env::detect(Some(base.clone())).unwrap();
        for bad in ["", "projects", ".credentials.json", "sessions/1.json", ".claude.json", "backups/.claude.json"] {
            assert!(protected(&env, &base.join(bad)).is_some(), "{bad}");
        }
        assert!(protected(&env, &base.join("debug/x.txt")).is_none());
        assert!(protected(&env, Path::new("/etc/passwd")).is_some());
        fs::remove_dir_all(base).unwrap();
    }
}

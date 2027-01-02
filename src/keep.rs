//! Sessions kept out of reach of Claude Code's cleanup. claudeman holds its own
//! links to their files, which take no room while the originals are there and
//! outlast them. Where a link cannot be made, it holds copies.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};

use crate::paths::Env;
use crate::scan::{Filed, Session};
use crate::util;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Info {
    pub title: String,
    /// The configuration directory it belongs in, and its folder there.
    pub root: PathBuf,
    pub project: String,
    /// When it was last added to.
    pub when: i64,
}

#[derive(Clone, Debug)]
pub struct Kept {
    pub id: String,
    pub dir: PathBuf,
    pub info: Info,
    /// Whether the session had no transcript left when this was listed.
    gone: bool,
    /// What the copy takes, counted once it is all there is.
    pub size: u64,
}

impl Kept {
    pub fn gone(&self) -> bool {
        self.gone
    }
}

/// Whether a session has a transcript: in the folder it was in, or in another,
/// since Claude Code moves one that goes into a worktree.
fn present(root: &Path, project: &str, id: &str) -> bool {
    let projects = root.join("projects");
    let name = format!("{id}.jsonl");
    projects.join(project).join(&name).exists()
        || fs::read_dir(projects).into_iter().flatten().flatten().any(|d| d.path().join(&name).exists())
}

fn kept_dir(env: &Env) -> PathBuf {
    env.app_data.join("kept")
}

/// Every file of a tree. Links are not followed.
fn files_in(path: &Path, out: &mut Vec<PathBuf>) {
    let Ok(meta) = fs::symlink_metadata(path) else { return };
    if meta.is_file() {
        out.push(path.to_path_buf());
    } else if meta.is_dir() {
        for entry in fs::read_dir(path).into_iter().flatten().flatten() {
            files_in(&entry.path(), out);
        }
    }
}

fn same(a: &Path, b: &Path) -> bool {
    let (Ok(a), Ok(b)) = (fs::metadata(a), fs::metadata(b)) else { return false };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if a.dev() == b.dev() {
            return a.ino() == b.ino();
        }
    }
    a.len() == b.len() && util::mtime_ms(&a) == util::mtime_ms(&b)
}

/// Make `to` hold what `from` does, sharing it if the two can.
fn link(from: &Path, to: &Path) -> io::Result<()> {
    if same(from, to) {
        return Ok(());
    }
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir)?;
    }
    // Made beside it and moved into place, so that what is held stays if this
    // cannot be done.
    let new = util::beside(to);
    let made = fs::hard_link(from, &new).or_else(|_| {
        fs::copy(from, &new)?;
        let written = fs::metadata(from)?.modified()?;
        fs::File::options().write(true).open(&new)?.set_modified(written)
    });
    let done = made.and_then(|()| fs::rename(&new, to));
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

/// Link all a session has into its place in the store. Nothing already there is
/// taken away: what Claude Code has since deleted stays.
fn mirror(dir: &Path, session: &Session, filed: &mut Filed) -> io::Result<()> {
    let mut files = Vec::new();
    filed.files(session).iter().for_each(|p| files_in(p, &mut files));
    for file in files {
        let Ok(rest) = file.strip_prefix(&session.root) else { continue };
        match link(&file, &dir.join("files").join(rest)) {
            // Gone since it was listed: there is nothing to take in.
            Err(_) if !file.exists() => {}
            done => done?,
        }
    }
    Ok(())
}

pub fn keep(env: &Env, session: &Session) -> io::Result<()> {
    let dir = kept_dir(env).join(&session.id);
    let info = Info {
        title: session.title(),
        root: session.root.clone(),
        project: session.project.clone(),
        when: session.when(),
    };
    let info = serde_json::to_vec_pretty(&info)?;
    let held = dir.join("info.json").exists();
    fs::create_dir_all(&dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(kept_dir(env), fs::Permissions::from_mode(0o700))?;
    }
    // Listed only once its files are held: a copy that failed must not pass for one.
    let done =
        mirror(&dir, session, &mut Filed::default()).and_then(|()| util::write_private(&dir.join("info.json"), &info));
    if done.is_err() && !held {
        let _ = fs::remove_dir_all(&dir);
    }
    done
}

pub fn release(env: &Env, id: &str) -> io::Result<()> {
    match fs::remove_dir_all(kept_dir(env).join(id)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn list(env: &Env) -> Vec<Kept> {
    in_dir(&kept_dir(env))
}

fn in_dir(dir: &Path) -> Vec<Kept> {
    let mut found: Vec<Kept> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let info: Info = serde_json::from_slice(&fs::read(e.path().join("info.json")).ok()?).ok()?;
            let id = e.file_name().to_string_lossy().into_owned();
            let gone = !present(&info.root, &info.project, &id);
            let size = if gone { util::disk_usage(&e.path()) } else { 0 };
            Some(Kept { id, dir: e.path(), info, gone, size })
        })
        .collect();
    found.sort_by_key(|k| std::cmp::Reverse(k.info.when));
    found
}

/// Where a trash entry holds the copies of the sessions in it.
const STASH: &str = "kept";

/// Move the copy of a session, if there is one, into the trash entry the
/// session went to.
pub fn stash(env: &Env, id: &str, entry: &Path) -> io::Result<()> {
    let from = kept_dir(env).join(id);
    if !from.is_dir() {
        return Ok(());
    }
    fs::create_dir_all(entry.join(STASH))?;
    fs::rename(from, entry.join(STASH).join(id))
}

/// Bring back the copies a trash entry holds: all of them, or only those of
/// sessions that are back.
pub fn unstash(env: &Env, entry: &Path, all: bool) -> io::Result<()> {
    for kept in in_dir(&entry.join(STASH)) {
        let to = kept_dir(env).join(&kept.id);
        // One made since stands.
        if (all || !kept.gone()) && !to.exists() {
            fs::create_dir_all(kept_dir(env))?;
            fs::rename(&kept.dir, to)?;
        }
    }
    Ok(())
}

/// Take in what kept sessions have gained since: new subagents and outputs.
pub fn sync(env: &Env, sessions: &[Session]) {
    let mut filed = Filed::default();
    for kept in list(env) {
        let found: Vec<&Session> = sessions.iter().filter(|s| s.id == kept.id && s.root == kept.info.root).collect();
        let Some(first) = found.first() else { continue };
        if !found.iter().any(|s| s.project == kept.info.project) && follow(&kept, &first.project).is_err() {
            continue;
        }
        for session in found {
            let _ = mirror(&kept.dir, session, &mut filed);
        }
    }
}

/// Move what is held under a session's old folder to its new one, so that
/// restoring brings back one session, where it last was.
fn follow(kept: &Kept, project: &str) -> io::Result<()> {
    let projects = kept.dir.join("files").join("projects");
    let old = projects.join(&kept.info.project);
    let mut held = Vec::new();
    files_in(&old, &mut held);
    for file in held {
        let Ok(rest) = file.strip_prefix(&old) else { continue };
        let to = projects.join(project).join(rest);
        if to.exists() {
            fs::remove_file(&file)?;
        } else {
            to.parent().map_or(Ok(()), fs::create_dir_all)?;
            fs::rename(&file, to)?;
        }
    }
    let info = Info { project: project.to_string(), ..kept.info.clone() };
    util::write_private(&kept.dir.join("info.json"), &serde_json::to_vec_pretty(&info)?)
}

/// Put back whatever of a kept session is missing. It counts as written now, so
/// that the next cleanup does not take it straight away again.
pub fn restore(kept: &Kept) -> io::Result<usize> {
    let from = kept.dir.join("files");
    let mut files = Vec::new();
    files_in(&from, &mut files);
    let mut restored = 0;
    for file in files {
        let Ok(rest) = file.strip_prefix(&from) else { continue };
        let target = kept.info.root.join(rest);
        if fs::symlink_metadata(&target).is_ok() {
            continue;
        }
        link(&file, &target)?;
        fs::File::options().write(true).open(&target)?.set_modified(SystemTime::now())?;
        restored += 1;
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan;

    /// A Claude directory with one session, and claudeman's data beside it.
    fn one_session(name: &str) -> (PathBuf, Env, Session) {
        let base = std::env::temp_dir().join(format!("cm-keep-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let claude = base.join("claude");
        fs::create_dir_all(claude.join("projects/-w-p")).unwrap();
        fs::write(claude.join("projects/-w-p/abc.jsonl"), "{}\n").unwrap();
        let mut env = Env::detect(Some(claude)).unwrap();
        env.app_data = base.join("data");
        let (_, mut sessions) = scan::discover(&env);
        (base, env, sessions.remove(0))
    }

    #[test]
    fn a_keep_that_fails_keeps_nothing() {
        let (base, env, session) = one_session("fails");
        // No room can be made for the files.
        fs::create_dir_all(kept_dir(&env).join("abc")).unwrap();
        fs::write(kept_dir(&env).join("abc/files"), "").unwrap();
        assert!(keep(&env, &session).is_err());
        assert!(list(&env).is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_copy_stands_when_it_cannot_be_renewed() {
        let (base, _, _) = one_session("stands");
        let copy = base.join("copy");
        fs::write(&copy, "all there is").unwrap();
        assert!(link(&base.join("gone"), &copy).is_err());
        assert_eq!(fs::read_to_string(&copy).unwrap(), "all there is");
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_session_moved_to_another_folder_is_followed() {
        let (base, env, session) = one_session("moved");
        keep(&env, &session).unwrap();
        let old = session.root.join("projects/-w-p/abc.jsonl");
        let new = session.root.join("projects/-w-p-wt/abc.jsonl");
        fs::create_dir_all(new.parent().unwrap()).unwrap();
        fs::rename(&old, &new).unwrap();
        assert!(!list(&env)[0].gone(), "it is still there");

        sync(&env, &scan::discover(&env).1);
        assert_eq!(list(&env)[0].info.project, "-w-p-wt");
        fs::remove_file(&new).unwrap();
        // One session comes back, where it last was.
        assert_eq!(restore(&list(&env)[0]).unwrap(), 1);
        assert!(new.is_file() && !old.exists());
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_kept_session_outlasts_its_files() {
        let base = std::env::temp_dir().join(format!("cm-keep-{}", std::process::id()));
        let claude = base.join("claude");
        let project = claude.join("projects/-w-p");
        fs::create_dir_all(project.join("abc/subagents")).unwrap();
        fs::create_dir_all(claude.join("file-history/abc")).unwrap();
        fs::write(project.join("abc.jsonl"), "{}\n").unwrap();
        fs::write(claude.join("file-history/abc/x@v1"), "before").unwrap();

        let mut env = Env::detect(Some(claude.clone())).unwrap();
        env.app_data = base.join("data");
        let (_, sessions) = scan::discover(&env);
        keep(&env, &sessions[0]).unwrap();
        // Written after it was kept: the transcript grows, a subagent appears.
        let mut transcript = fs::OpenOptions::new().append(true).open(project.join("abc.jsonl")).unwrap();
        io::Write::write_all(&mut transcript, b"more\n").unwrap();
        fs::write(project.join("abc/subagents/agent-1.jsonl"), "{}\n").unwrap();
        sync(&env, &sessions);
        assert!(!list(&env)[0].gone());

        // As Claude Code's cleanup does.
        fs::remove_file(project.join("abc.jsonl")).unwrap();
        fs::remove_dir_all(project.join("abc")).unwrap();
        fs::remove_dir_all(claude.join("file-history/abc")).unwrap();
        // A later look finds nothing to mirror and takes nothing away.
        sync(&env, &[]);
        let kept = list(&env);
        assert!(kept[0].gone());
        assert_eq!(restore(&kept[0]).unwrap(), 3);
        assert_eq!(fs::read_to_string(project.join("abc.jsonl")).unwrap(), "{}\nmore\n");
        assert!(project.join("abc/subagents/agent-1.jsonl").is_file());
        assert_eq!(fs::read_to_string(claude.join("file-history/abc/x@v1")).unwrap(), "before");

        release(&env, "abc").unwrap();
        assert!(list(&env).is_empty() && project.join("abc.jsonl").is_file());
        fs::remove_dir_all(base).unwrap();
    }
}

//! Which project folders are worktrees of one repository. Claude Code files a
//! session under the directory it ran in, so each worktree has a folder of its
//! own, and the history of one repository is spread over many. Claude Code also
//! removes the worktrees it made once they are clean, so most of this has to be
//! told from names and records, with nothing left on disk to ask.

use std::collections::HashMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

use crate::paths::{decode_project, encode_project};
use crate::scan::{self, Project, Session};

/// How a folder name spells `/.claude/worktrees/`, where Claude Code makes
/// its worktrees.
const MARK: &str = "--claude-worktrees-";

#[derive(Clone, Debug, PartialEq)]
pub struct Worktree {
    /// The folder under `projects/` of the repository it belongs to.
    pub repo: String,
    /// What the worktree is called.
    pub name: String,
}

/// The repository and the worktree's name, for a directory laid out as Claude
/// Code does it.
pub fn by_layout(cwd: &str) -> Option<(&str, &str)> {
    // Either separator, or both: each is a byte, so places are the same.
    let flat = cwd.replace('\\', "/");
    let mark = "/.claude/worktrees/";
    let (first, last) = (flat.find(mark)?, flat.rfind(mark)? + mark.len());
    let (repo, name) = (&cwd[..first], cwd[last..].trim_end_matches(['/', '\\']));
    (!repo.is_empty() && !name.is_empty()).then_some((repo, name))
}

/// `..` taken out by name, leaving links as they are: the paths compared with
/// this one were recorded, not resolved.
fn tidy(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => drop(out.pop()),
            part => out.push(part),
        }
    }
    out
}

/// The repository and the worktree's name, from git's own files, when `cwd` is
/// in a linked worktree that is still there.
fn by_git(cwd: &Path) -> Option<(PathBuf, String)> {
    let top = cwd.ancestors().find(|dir| dir.join(".git").exists())?;
    // A main checkout has a directory there, and cannot be read as a file.
    let text = fs::read_to_string(top.join(".git")).ok()?;
    let gitdir = tidy(&top.join(text.strip_prefix("gitdir:")?.trim()));
    // A submodule has no such file.
    let common = fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = tidy(&gitdir.join(common.trim()));
    let repo = match common.file_name() {
        Some(name) if name == ".git" || name == ".bare" => common.parent()?.to_path_buf(),
        _ => common,
    };
    let mut name = top.file_name()?.to_string_lossy().into_owned();
    if let Ok(below) = cwd.strip_prefix(top)
        && !below.as_os_str().is_empty()
    {
        name = format!("{name}/{}", below.display());
    }
    Some((repo, name))
}

/// A directory in Claude Code's layout under the home directory is a worktree of
/// it only if it is a repository. A `WorktreeCreate` hook may put worktrees of
/// other things in `~/.claude/worktrees`.
fn belongs(repo: &Path, home: &Path) -> bool {
    repo != home || home.join(".git").exists()
}

/// The projects being grouped, and what is needed to place one.
struct Grouping<'a> {
    projects: &'a mut Vec<Project>,
    home: &'a Path,
    /// Where each project is, by its configuration directory and folder name.
    at: HashMap<(PathBuf, String), usize>,
}

/// The `projects` directory a project's folder is in.
fn root(project: &Project) -> PathBuf {
    project.dir.parent().map(Path::to_path_buf).unwrap_or_default()
}

impl<'a> Grouping<'a> {
    fn new(projects: &'a mut Vec<Project>, home: &'a Path) -> Grouping<'a> {
        let at = projects.iter().enumerate().map(|(i, p)| ((root(p), p.name.clone()), i)).collect();
        Grouping { projects, home, at }
    }

    /// Make project `i` a worktree of the repository filed under `folder`. A
    /// repository with no sessions of its own is given a project, for its
    /// worktrees to go under.
    fn attach(&mut self, i: usize, folder: String, path: Option<String>, name: String) {
        let beside = root(&self.projects[i]);
        // The repository may itself be someone's worktree.
        let mut folder = folder;
        if let Some(over) = self.at.get(&(beside.clone(), folder.clone()))
            && let Some(w) = &self.projects[*over].worktree
        {
            folder.clone_from(&w.repo);
        }
        if folder == self.projects[i].name {
            return;
        }
        let repo = match self.at.get(&(beside.clone(), folder.clone())) {
            Some(&at) => at,
            None => {
                let label = path.as_deref().map_or_else(|| folder.clone(), |c| scan::label(c, self.home));
                self.projects.push(Project {
                    name: folder.clone(),
                    dir: beside.join(&folder),
                    cwd: path,
                    label,
                    alias: None,
                    memories: 0,
                    gone: false,
                    worktree: None,
                    stand_in: true,
                });
                self.at.insert((beside, folder.clone()), self.projects.len() - 1);
                self.projects.len() - 1
            }
        };
        let label = format!("{} ⎇ {name}", self.projects[repo].label);
        let project = &mut self.projects[i];
        project.label = label;
        project.worktree = Some(Worktree { repo: folder, name });
    }
}

/// Say of each project whether it is a worktree, and of what. Looks at the
/// disk: not for the thread drawing.
pub fn group(projects: &mut Vec<Project>, home: &Path) {
    let mut grouping = Grouping::new(projects, home);
    for i in 0..grouping.projects.len() {
        let project = &grouping.projects[i];
        if project.worktree.is_some() {
            continue;
        }
        let cwd = project.cwd.clone();
        let laid_out = cwd.as_deref().and_then(by_layout);
        if let Some((prefix, rest)) = project.name.split_once(MARK) {
            let (prefix, rest) = (prefix.to_string(), rest.to_string());
            // Not a directory of another worktree, named by a session that has
            // been in both. A folder name cut short for its length matches none.
            let own = laid_out.filter(|(_, name)| encode_project(name) == rest || project.name.len() >= 200);
            let (repo, name) = match own {
                Some((repo, name)) => (Some(repo.to_string()), name.to_string()),
                None => {
                    // The records name another directory, as when a session was
                    // moved into the worktree part way.
                    let known = grouping.at.get(&(root(project), prefix.clone()));
                    let repo = known
                        .and_then(|&at| grouping.projects[at].cwd.clone())
                        .or_else(|| cwd.clone().filter(|c| encode_project(c) == prefix))
                        .or_else(|| decode_project(&prefix).map(|p| p.display().to_string()));
                    if let Some(repo) = &repo {
                        let s = if repo.contains('\\') { '\\' } else { '/' };
                        grouping.projects[i].cwd = Some(format!("{repo}{s}.claude{s}worktrees{s}{rest}"));
                    }
                    (repo, rest)
                }
            };
            if repo.as_deref().is_none_or(|r| belongs(Path::new(r), home)) {
                grouping.attach(i, prefix, repo, name);
            }
            continue;
        }
        let found = match laid_out {
            // A folder name too long to be spelled in full carries no mark.
            Some((repo, name)) => Some((repo.to_string(), name.to_string())),
            None => {
                cwd.as_deref().and_then(|c| by_git(Path::new(c))).map(|(repo, name)| (repo.display().to_string(), name))
            }
        };
        if let Some((repo, name)) = found
            && belongs(Path::new(&repo), home)
        {
            grouping.attach(i, encode_project(&repo), Some(repo), name);
        }
    }
}

/// The same for worktrees only a session's own record tells of: made somewhere
/// of one's choosing, and gone since. Says whether anything was learned.
pub fn learn(projects: &mut Vec<Project>, sessions: &[Session], home: &Path) -> bool {
    let mut grouping = Grouping::new(projects, home);
    let mut learned = false;
    for session in sessions {
        let Some((original, path)) = session.summary.as_ref().and_then(|s| s.worktree.as_ref()) else { continue };
        let Some(beside) = session.path.parent().and_then(Path::parent) else { continue };
        let Some(&i) = grouping.at.get(&(beside.to_path_buf(), session.project.clone())) else { continue };
        let project = &grouping.projects[i];
        // Only for the folder of the worktree itself: a session that went back
        // is filed elsewhere, and says no less.
        if project.worktree.is_some() || encode_project(path) != project.name || original == path {
            continue;
        }
        let name = path.rsplit(['/', '\\']).find(|part| !part.is_empty()).unwrap_or(path).to_string();
        let project = &mut grouping.projects[i];
        if project.cwd.as_deref() != Some(path) {
            project.cwd = Some(path.clone());
            project.gone = !Path::new(path).is_dir();
        }
        let before = grouping.projects.len();
        grouping.attach(i, encode_project(original), Some(original.clone()), name);
        if grouping.projects.len() > before
            && let Some(added) = grouping.projects.last_mut()
        {
            added.gone = !Path::new(original).is_dir();
        }
        learned |= grouping.projects[i].worktree.is_some();
    }
    learned
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_claude_codes_layout() {
        assert_eq!(by_layout("/w/app/.claude/worktrees/fix-it"), Some(("/w/app", "fix-it")));
        assert_eq!(by_layout("/w/app/.claude/worktrees/a/src/"), Some(("/w/app", "a/src")));
        // One made inside another belongs to the repository outside both.
        assert_eq!(by_layout("/w/app/.claude/worktrees/a/.claude/worktrees/b"), Some(("/w/app", "b")));
        assert_eq!(by_layout("C:\\app\\.claude\\worktrees\\x"), Some(("C:\\app", "x")));
        assert_eq!(by_layout("C:\\app\\.claude/worktrees/x"), Some(("C:\\app", "x")));
        assert_eq!(by_layout("/w/app/.claude/worktrees"), None);
        assert_eq!(by_layout("/w/app"), None);
    }

    fn project(cwd: &str) -> Project {
        let name = encode_project(cwd);
        Project {
            dir: Path::new("/c/projects").join(&name),
            name,
            cwd: Some(cwd.to_string()),
            label: scan::label(cwd, Path::new("/home/me")),
            alias: None,
            memories: 0,
            gone: false,
            worktree: None,
            stand_in: false,
        }
    }

    #[test]
    fn groups_by_name_where_nothing_is_left_on_disk() {
        let mut moved = project("/w/app/.claude/worktrees/moved");
        // Its records name the repository it was moved from.
        moved.cwd = Some("/w/app".into());
        // Or another worktree it was in before.
        let mut hopped = project("/w/app/.claude/worktrees/second");
        hopped.cwd = Some("/w/app/.claude/worktrees/first".into());
        let mut projects = vec![
            project("/w/app/.claude/worktrees/fix-lock"),
            project("/w/app"),
            moved,
            project("/w/other/.claude/worktrees/x"),
            // Where a `WorktreeCreate` hook may put what is no worktree of home.
            project("/home/me/.claude/worktrees/checkout"),
            hopped,
        ];
        group(&mut projects, Path::new("/home/me"));
        let labels: Vec<&str> = projects.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels[..4], ["w/app ⎇ fix-lock", "w/app", "w/app ⎇ moved", "w/other ⎇ x"]);
        assert_eq!(projects[2].cwd.as_deref(), Some("/w/app/.claude/worktrees/moved"));
        assert_eq!(projects[4].worktree, None);
        assert_eq!(labels[5], "w/app ⎇ second");
        assert_eq!(projects[5].cwd.as_deref(), Some("/w/app/.claude/worktrees/second"));
        // A repository with no folder of its own is given one to gather under.
        assert_eq!(projects.len(), 7);
        assert!(projects[6].stand_in && projects[6].cwd.as_deref() == Some("/w/other"));
    }

    #[test]
    fn asks_gits_own_files() {
        // Under target/, whose path has no links in it on any system.
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("cm-wt-{}", std::process::id()));
        let write = |path: &str, text: &str| {
            let path = base.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        // As `git worktree add ../app-fix` leaves things.
        write("app/.git/worktrees/app-fix/commondir", "../..\n");
        write("app-fix/.git", &format!("gitdir: {}\n", base.join("app/.git/worktrees/app-fix").display()));
        write("app-fix/src/main.rs", "");
        // A submodule points into the repository too, and is no worktree.
        write("app/.git/modules/lib/HEAD", "");
        write("app/lib/.git", "gitdir: ../.git/modules/lib\n");

        assert_eq!(by_git(&base.join("app-fix")), Some((base.join("app"), "app-fix".into())));
        assert_eq!(by_git(&base.join("app-fix/src")), Some((base.join("app"), "app-fix/src".into())));
        assert_eq!(by_git(&base.join("app")), None);
        assert_eq!(by_git(&base.join("app/lib")), None);
        fs::remove_dir_all(base).unwrap();
    }
}

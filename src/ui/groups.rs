//! Repositories and their worktrees in the interface: which rows the projects
//! list has, which sessions a row stands for, and folding.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use super::{App, List, View};
use crate::scan::Project;
use crate::util;
use crate::worktree;

impl App {
    /// Note which projects are worktrees of which, once the projects change.
    pub(super) fn relate(&mut self) {
        let at: HashMap<(Option<&Path>, &str), usize> =
            self.projects.iter().enumerate().map(|(i, p)| ((p.dir.parent(), p.name.as_str()), i)).collect();
        self.repo_of = self
            .projects
            .iter()
            .map(|p| at.get(&(p.dir.parent(), p.worktree.as_ref()?.repo.as_str())).copied())
            .collect();
        self.worktrees = vec![Vec::new(); self.projects.len()];
        for (i, repo) in self.repo_of.iter().enumerate() {
            if let Some(repo) = *repo {
                self.worktrees[repo].push(i);
            }
        }
        self.by_dir = self.projects.iter().enumerate().map(|(i, p)| (p.dir.clone(), i)).collect();
    }

    /// The worktrees listed under a project, when they are listed that way.
    pub fn worktrees_of(&self, at: usize) -> &[usize] {
        if self.apart { &[] } else { self.worktrees.get(at).map_or(&[], Vec::as_slice) }
    }

    /// A project and what is listed under it: what its row stands for.
    pub fn members(&self, at: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::once(at).chain(self.worktrees_of(at).iter().copied())
    }

    /// The project a folder is.
    pub fn project_in(&self, dir: &Path) -> Option<&Project> {
        self.by_dir.get(dir).map(|&i| &self.projects[i])
    }

    /// The folder name of the repository a project is part of.
    pub fn repo_name<'a>(&'a self, name: &'a str) -> &'a str {
        let found = self.projects.iter().find(|p| p.name == name).and_then(|p| p.worktree.as_ref());
        match found {
            Some(w) if !self.apart => &w.repo,
            _ => name,
        }
    }

    /// Whether a project's worktrees are folded away. A filter looks through
    /// them whether they are or not.
    pub fn is_folded(&self, at: usize) -> bool {
        self.filters[View::Projects as usize].is_empty() && self.folded.contains(&self.projects[at].name)
    }

    /// The projects list: each repository, and under it its worktrees.
    pub fn project_rows(&self) -> Vec<usize> {
        // Without the home directory's own letters, which every path shares.
        let mut matching = self.matching(View::Projects, &self.projects, |p| {
            let cwd = p.cwd.as_deref().map(|c| util::tilde(Path::new(c), &self.env.home));
            format!("{} {}", p.label, cwd.unwrap_or_default())
        });
        if self.apart {
            matching.retain(|&i| !self.projects[i].stand_in);
            return matching;
        }
        let filtered = !self.filters[View::Projects as usize].is_empty();
        let mut found = vec![false; self.projects.len()];
        matching.iter().for_each(|&i| found[i] = true);
        let mut placed = vec![false; self.projects.len()];
        let mut rows = Vec::with_capacity(matching.len());
        // A repository comes where the first of its own does: projects are in
        // the order of their newest session, matches best first.
        for &i in &matching {
            let repo = self.repo_of.get(i).copied().flatten().unwrap_or(i);
            if std::mem::replace(&mut placed[repo], true) {
                continue;
            }
            rows.push(repo);
            if !self.is_folded(repo) {
                let under = self.worktrees_of(repo).iter();
                rows.extend(under.filter(|&&w| !filtered || found[repo] || found[w]));
            }
        }
        rows
    }

    pub fn selected_project_at(&self) -> Option<usize> {
        let rows = self.project_rows();
        rows.get(self.lists[View::Projects as usize].pos.min(rows.len().saturating_sub(1))).copied()
    }

    pub fn selected_project(&self) -> Option<&Project> {
        self.selected_project_at().map(|at| &self.projects[at])
    }

    /// Put the selection back on a project after the list has changed, or on
    /// its repository when it is folded into that.
    pub(super) fn select_project(&mut self, dir: Option<&Path>) {
        let Some(at) = dir.and_then(|dir| self.by_dir.get(dir).copied()) else { return };
        let rows = self.project_rows();
        let found = rows.iter().position(|&i| i == at).or_else(|| {
            let repo = self.repo_of.get(at).copied().flatten()?;
            rows.iter().position(|&i| i == repo)
        });
        if let Some(found) = found {
            self.lists[View::Projects as usize].pos = found;
        }
    }

    /// Whether the keys that fold have anything to act on.
    pub(super) fn folds(&self) -> bool {
        self.view == View::Projects && self.search.is_none() && !self.apart
    }

    /// Change what the list holds, the selection staying where it can.
    fn relist(&mut self, change: impl FnOnce(&mut App)) {
        let selected = self.selected_project().map(|p| p.dir.clone());
        change(self);
        self.select_project(selected.as_deref());
        // A different row has different sessions.
        if self.selected_project().map(|p| &p.dir) != selected.as_ref() {
            self.project_sessions = List::default();
            self.preview_scroll = 0;
            self.marked.clear();
        }
        self.preview = None;
        self.save_config();
    }

    /// Fold away the worktrees of the repository `at` is part of, or show them.
    pub(super) fn toggle_fold(&mut self, at: usize) {
        let repo = self.repo_of.get(at).copied().flatten().unwrap_or(at);
        if self.worktrees_of(repo).is_empty() {
            return self.say("no worktrees to fold here");
        }
        if !self.filters[View::Projects as usize].is_empty() {
            return self.say("a filter shows what is folded; clear it to fold");
        }
        let name = self.projects[repo].name.clone();
        self.relist(|app| {
            if !app.folded.remove(&name) {
                app.folded.insert(name);
            }
        });
    }

    /// vim's `za`, `zM` and `zR`.
    pub(super) fn fold(&mut self, command: char) {
        match command {
            'a' => {
                if let Some(at) = self.selected_project_at() {
                    self.toggle_fold(at);
                }
            }
            'M' => self.relist(|app| {
                let with = (0..app.projects.len()).filter(|&i| !app.worktrees_of(i).is_empty());
                app.folded = with.map(|i| app.projects[i].name.clone()).collect();
            }),
            'R' => self.relist(|app| app.folded.clear()),
            _ => {}
        }
    }

    /// `:worktrees grouped` or `apart`.
    pub(super) fn set_worktrees(&mut self, how: &str) {
        let apart = match how {
            "apart" => true,
            "grouped" => false,
            "" => !self.apart,
            _ => return self.fail("worktrees grouped, or worktrees apart"),
        };
        self.relist(|app| app.apart = apart);
        self.say(if apart {
            "each worktree is listed on its own"
        } else {
            "worktrees are listed under their repository"
        });
    }

    /// Group what only the sessions' own records could tell of.
    pub(super) fn learn_worktrees(&mut self) {
        let moved = self.lists[View::Projects as usize].pos > 0;
        let selected = moved.then(|| self.selected_project().map(|p| p.dir.clone())).flatten();
        if worktree::learn(&mut self.projects, &self.sessions, &self.env.home) {
            self.sort_projects();
            self.select_project(selected.as_deref());
            self.refresh_library();
            self.cleanup_stale = true;
            self.preview = None;
        }
    }

    /// A project's `MEMORY.md`. Claude keeps one memory for a repository and
    /// its worktrees.
    pub fn memory_index(&self, at: usize) -> Option<PathBuf> {
        let own = |i: usize| Some(self.projects[i].dir.join("memory/MEMORY.md")).filter(|p| p.is_file());
        own(at).or_else(|| own(self.repo_of.get(at).copied().flatten()?))
    }
}

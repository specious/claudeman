//! Cleaning up by hand: what the cleanup view lists and does, keeping sessions,
//! and asking the sessions list what sessions did.

use std::collections::HashSet;
use std::path::PathBuf;

use super::{App, Confirm, List, Popup, View};
use crate::cleanup::{self, Candidate, Category, Kind};
use crate::keep::{self, Kept};
use crate::retention::{self, Retention, Source};
use crate::scan::{Session, Summary};
use crate::trash::{self, Plan};
use crate::util;

/// The ages in days that `a` steps through.
pub const AGES: [u32; 4] = [30, 90, 180, 365];

/// A filter that asks about what a session did: `file:`, `commit:` or `ended:`.
pub fn question(filter: &str) -> Option<(&str, &str)> {
    filter.split_once(':').filter(|(key, _)| ["file", "commit", "ended"].contains(key)).map(|(k, v)| (k, v.trim()))
}

pub fn answers(x: &Summary, key: &str, value: &str, running: bool) -> bool {
    match key {
        "file" => x.touched(value),
        "commit" => x.committed(value),
        // One still running has not ended.
        _ => !running && x.ending.word().starts_with(&value.to_lowercase()),
    }
}

impl App {
    pub fn is_kept(&self, id: &str) -> bool {
        self.kept.iter().any(|k| k.id == id)
    }

    /// The days until Claude Code may delete a session, if that is in sight and
    /// claudeman holds no copy of it.
    pub fn days_left(&self, s: &Session) -> Option<i64> {
        if self.is_kept(&s.id) {
            return None;
        }
        let desktop = s.summary.as_ref().is_some_and(|x| x.desktop);
        self.retention.days_left(s.mtime, desktop, util::now_ms())
    }

    /// Put the cleanup view's categories together, the selection staying on
    /// what it was on.
    pub(super) fn gather_cleanup(&mut self) {
        self.cleanup_stale = false;
        // A selection that has been moved stays on what it is on; one at the
        // top stays at the top as more is found.
        let moved = self.pane > 0 || self.lists[View::Cleanup as usize].pos > 0;
        let kind = self.selected_category().filter(|_| moved).map(|c| c.kind);
        let item = self.selected_candidate().filter(|_| self.pane > 0).map(|(_, c)| c.path.clone());

        let spared: HashSet<String> = self.live.keys().cloned().chain(self.kept.iter().map(|k| k.id.clone())).collect();
        let mut all = cleanup::sessions(&self.sessions, &self.projects, &spared, self.older, util::now_ms());
        all.extend(self.junk.iter().cloned());
        // What is named for a running session is in use, however long untouched.
        for category in &mut all {
            category.items.retain(|c| {
                let name = c.path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default();
                !self.live.keys().any(|id| name.starts_with(id.as_str()))
            });
        }
        let removed = self
            .kept
            .iter()
            .filter(|k| k.gone())
            .map(|k| Candidate { path: k.dir.clone(), name: k.info.title.clone(), size: k.size, mtime: k.info.when })
            .collect();
        all.push(Category {
            kind: Kind::Removed,
            name: "deleted elsewhere".into(),
            about: "Sessions you kept whose files are gone, deleted by Claude Code or by hand. u puts them back; d discards claudeman's copy.",
            items: removed,
        });
        all.retain(|c| !c.items.is_empty());
        self.cleanup = all;

        let list = &mut self.lists[View::Cleanup as usize];
        if let Some(at) = kind.and_then(|k| self.cleanup.iter().position(|c| c.kind == k)) {
            list.pos = at;
        }
        list.pos = list.pos.min(self.cleanup.len().saturating_sub(1));
        let rows = self.candidate_rows();
        if let Some(at) = item
            .and_then(|path| self.selected_category().and_then(|c| rows.iter().position(|&i| c.items[i].path == path)))
        {
            self.cleanup_items.pos = at;
        }
    }

    pub fn selected_category(&self) -> Option<&Category> {
        let pos = self.lists[View::Cleanup as usize].pos;
        self.cleanup.get(pos.min(self.cleanup.len().saturating_sub(1)))
    }

    /// The items of the selected category that pass the filter.
    pub fn candidate_rows(&self) -> Vec<usize> {
        let Some(category) = self.selected_category() else { return vec![] };
        self.matching(View::Cleanup, &category.items, |c| c.name.clone())
    }

    pub fn selected_candidate(&self) -> Option<(&Category, &Candidate)> {
        let category = self.selected_category()?;
        let rows = self.candidate_rows();
        let at = *rows.get(self.cleanup_items.pos.min(rows.len().saturating_sub(1)))?;
        Some((category, category.items.get(at)?))
    }

    /// All the items listed when the category has the focus, else what is marked
    /// in it, else the item selected. What a filter hides is not listed.
    fn chosen_candidates(&self) -> Vec<Candidate> {
        let Some(category) = self.selected_category() else { return vec![] };
        if self.subject() == 0 {
            return self.candidate_rows().iter().map(|&i| category.items[i].clone()).collect();
        }
        if self.marked.is_empty() {
            self.selected_candidate().map(|(_, c)| c.clone()).into_iter().collect()
        } else {
            category.items.iter().filter(|c| self.marked.contains(&c.path)).cloned().collect()
        }
    }

    pub(super) fn ask_clean(&mut self) {
        let items = self.chosen_candidates();
        let Some(category) = self.selected_category().filter(|_| !items.is_empty()) else {
            return self.fail("nothing to delete here");
        };
        let (name, of_sessions, kind) = (category.name.clone(), category.of_sessions(), category.kind);
        if kind == Kind::Removed {
            let size = items.iter().map(|c| c.size).sum();
            let ids =
                self.kept.iter().filter(|k| items.iter().any(|c| c.path == k.dir)).map(|k| k.id.clone()).collect();
            self.popup = Some(Popup::Confirm(Confirm::Forget(ids, size)));
            return;
        }
        let plan = if of_sessions {
            // Ask again who is running: it may have changed.
            self.live = crate::scan::live_sessions(&self.env);
            let paths: HashSet<&PathBuf> = items.iter().map(|c| &c.path).collect();
            let targets: Vec<&Session> =
                self.sessions.iter().filter(|s| paths.contains(&s.path) && !self.live.contains_key(&s.id)).collect();
            if targets.is_empty() {
                return self.fail("nothing to delete here: a running session is left alone");
            }
            let mut plan = trash::plan_sessions(&targets, &self.sessions);
            if targets.len() > 1 {
                plan.label = format!("{} sessions ({name})", targets.len());
            }
            plan
        } else {
            if let Some(why) = items.iter().find_map(|c| trash::protected(&self.env, &c.path)) {
                return self.fail(format!("not deleting: {why}"));
            }
            let label = match items.as_slice() {
                [one] => one.name.clone(),
                many => format!("{name}: {} items", many.len()),
            };
            Plan { label, items: items.iter().map(|c| (c.path.clone(), c.size)).collect(), ..Plan::default() }
        };
        let lines = plan.history_lines();
        self.popup = Some(Popup::Confirm(Confirm::Delete { plan, history: false, lines }));
    }

    /// After a delete: see which copies are still kept, and drop what was
    /// deleted from what cleanup offers until the next look.
    pub(super) fn forget_deleted(&mut self) {
        self.kept = keep::list(&self.env);
        for category in &mut self.junk {
            category.items.retain(|c| std::fs::symlink_metadata(&c.path).is_ok());
        }
        self.cleanup_stale = true;
    }

    /// Keep the chosen sessions, or if all are kept already, stop.
    pub(super) fn toggle_keep(&mut self) {
        let targets: Vec<Session> = self.target_sessions().into_iter().cloned().collect();
        if targets.is_empty() {
            return self.fail("choose a session to keep");
        }
        let release = targets.iter().all(|s| self.is_kept(&s.id));
        let failed = targets.iter().find_map(|s| {
            let done = if release { keep::release(&self.env, &s.id) } else { keep::keep(&self.env, s) };
            done.err()
        });
        self.kept = keep::list(&self.env);
        self.marked.clear();
        self.preview = None;
        self.cleanup_stale = true;
        let what = match targets.as_slice() {
            [one] => format!("“{}”", util::fit(&one.title(), 40)),
            many => format!("{} sessions", many.len()),
        };
        match failed {
            Some(e) => self.fail(format!("could not keep: {e}")),
            None if release => self.say(format!("no longer keeping {what}")),
            None => self.say(format!("keeping {what}: it stays even if Claude Code deletes it")),
        }
    }

    pub(super) fn forget_kept(&mut self, ids: &[String]) {
        let failed = ids.iter().filter(|id| keep::release(&self.env, id).is_err()).count();
        if failed > 0 {
            self.fail(format!("{failed} copies could not be removed"));
        } else {
            self.say("discarded");
        }
        self.kept = keep::list(&self.env);
        self.marked.clear();
        self.cleanup_stale = true;
    }

    /// Put kept sessions that are gone back where they were.
    pub(super) fn bring_back(&mut self) {
        let items = self.chosen_candidates();
        let chosen: Vec<Kept> = self.kept.iter().filter(|k| items.iter().any(|c| c.path == k.dir)).cloned().collect();
        let failed = chosen.iter().find_map(|k| keep::restore(k).err());
        match failed {
            Some(e) => self.fail(format!("could not restore: {e}")),
            None => self.say(format!("restored {}", util::plural(chosen.len() as u64, "session", "sessions"))),
        }
        self.marked.clear();
        self.cleanup_stale = true;
        self.reload();
    }

    pub(super) fn next_age(&mut self) {
        let at = AGES.iter().position(|&a| a == self.older).unwrap_or(0);
        self.older = AGES[(at + 1) % AGES.len()];
        self.cleanup_items = List::default();
        self.marked.clear();
        self.preview = None;
        self.gather_cleanup();
        self.save_config();
        self.say(format!("old means not added to for {} days", self.older));
    }

    pub(super) fn ask_cleanup_off(&mut self) {
        if self.retention.source == Source::Managed {
            return self.fail("your organization's settings decide how long sessions are kept");
        }
        if self.retention.off() && self.retention.days.is_some() {
            return self.say("Claude Code's cleanup is already off");
        }
        self.popup = Some(Popup::Confirm(Confirm::CleanupOff));
    }

    pub(super) fn turn_cleanup_off(&mut self) {
        match retention::turn_off(&self.env) {
            Ok(path) => {
                let path = util::tilde(&path, &self.env.home);
                self.say(format!("set cleanupPeriodDays to {} in {path}", retention::OFF));
            }
            Err(e) => self.fail(e),
        }
        self.retention = Retention::read(&self.env);
        self.preview = None;
        self.build_tree();
        self.refresh_library();
    }
}

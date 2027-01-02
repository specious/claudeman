//! Taking what is shown elsewhere: its text onto the clipboard, or into a file.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use super::replies::{self, Exchange};
use super::{App, Input, Mode, View};
use crate::secrets;
use crate::transcript::Kind;
use crate::util;

/// The largest file whose text goes to the clipboard.
const MOST_COPIED: u64 = 4 << 20;

pub enum Source {
    File(PathBuf),
    Text(String),
}

/// A write that is waiting to hear where to.
pub struct Writing {
    source: Source,
    /// What the file is called if only a folder is named.
    name: String,
    /// A file in the way: ↵ again, with the path unchanged, writes over it.
    pub over: Option<PathBuf>,
}

fn same_file(a: &Path, b: &Path) -> bool {
    fs::canonicalize(a).is_ok_and(|a| fs::canonicalize(b).is_ok_and(|b| a == b))
}

impl App {
    /// A path as typed: `~` is home, and a relative one starts where claudeman
    /// was started.
    pub(super) fn typed_path(&self, typed: &str) -> PathBuf {
        let mut path = PathBuf::from(typed.trim());
        if let Ok(rest) = path.strip_prefix("~") {
            path = self.env.home.join(rest);
        }
        std::path::absolute(&path).unwrap_or(path)
    }

    /// The file whose contents an action is about, if one is selected.
    fn selected_file(&mut self) -> Option<PathBuf> {
        let path = self.selected_path()?;
        if path.is_dir() {
            self.fail("that is a folder");
            return None;
        }
        if secrets::is_secret_file(&path) && !self.reveal {
            self.fail("a credential file: press M first");
            return None;
        }
        Some(path)
    }

    /// The text of the selected file, onto the clipboard.
    pub(super) fn copy_contents(&mut self) {
        let Some(path) = self.selected_file() else { return };
        let mut bytes = Vec::new();
        let read = fs::File::open(&path).and_then(|f| f.take(MOST_COPIED + 1).read_to_end(&mut bytes));
        if let Err(e) = read {
            return self.fail(format!("cannot read it: {e}"));
        }
        if bytes.len() as u64 > MOST_COPIED {
            return self.fail("too large for the clipboard; w writes it to a file");
        }
        if bytes.contains(&0) {
            return self.fail("not text; w writes it to a file");
        }
        self.yank(Some(String::from_utf8_lossy(&bytes).into_owned()));
    }

    /// The exchange the selected line of the history started, read now if the
    /// preview has not already.
    fn exchange(&mut self) -> Option<(Arc<Vec<Exchange>>, i64, String)> {
        let h = self.selected_history()?;
        let (ts, typed, id) = (h.ts, h.text.clone(), h.session.clone());
        let path = self.sessions.iter().find(|s| s.id == id)?.path.clone();
        if self.replies.stale(&path) {
            let read = replies::load(&path);
            self.replies.keep(path.clone(), read);
        }
        Some((self.replies.get(&path)?.clone(), ts, typed))
    }

    fn reply(&mut self) -> Option<String> {
        let (all, ts, typed) = self.exchange()?;
        replies::find(&all, ts, &typed).map(|e| e.reply.clone()).filter(|r| !r.is_empty())
    }

    pub(super) fn copy_reply(&mut self) {
        match self.reply() {
            Some(reply) => self.yank(Some(reply)),
            None => self.fail("no reply is recorded for this prompt"),
        }
    }

    /// What `w` would write here, and the name it would have.
    fn source(&mut self) -> Option<(Source, String)> {
        if let Some(r) = self.readers.last() {
            let block = r.block()?;
            let ending = if matches!(block.kind, Kind::Tool(_)) { "txt" } else { "md" };
            let id = r.path.file_stem()?.to_string_lossy().into_owned();
            let name = format!("claude-{}-line-{}.{ending}", id.get(..8).unwrap_or(&id), block.line);
            return Some((Source::Text(r.yank()?), name));
        }
        match self.view {
            View::History => {
                let h = self.selected_history()?;
                let (prompt, ts) = (h.text.clone(), h.ts);
                let mut text = format!("# Prompt\n\n{prompt}\n");
                if let Some(reply) = self.reply() {
                    text += &format!("\n# Reply\n\n{reply}\n");
                }
                let when = util::local(ts).map(|t| t.strftime("%Y-%m-%d-%H%M").to_string());
                Some((Source::Text(text), format!("prompt-{}.md", when.unwrap_or_default())))
            }
            View::Stats | View::Trash => None,
            View::Cleanup if self.subject() == 0 => None,
            View::Projects if self.subject() == 0 => None,
            _ => {
                let path = self.selected_file()?;
                let name = path.file_name()?.to_string_lossy().into_owned();
                Some((Source::File(path), name))
            }
        }
    }

    /// Ask where to write what is selected.
    pub(super) fn start_write(&mut self) {
        self.toast = None;
        let Some((source, name)) = self.source() else {
            // `source` may have said why.
            if self.toast.is_none() {
                self.fail("choose something to write: a file, a session or a prompt");
            }
            return;
        };
        let here = std::env::current_dir().unwrap_or_else(|_| self.env.home.clone());
        let suggested = util::tilde(&here.join(&name), &self.env.home);
        self.writing = Some(Writing { source, name, over: None });
        self.start_input(Mode::Write, "");
        self.input = Input::new(&suggested);
    }

    /// Write to the path typed. Says whether that is the end of it: not when a
    /// file is in the way and has yet to be confirmed.
    pub(super) fn write(&mut self, typed: &str) -> bool {
        let Some(mut writing) = self.writing.take() else { return true };
        if typed.trim().is_empty() {
            return true;
        }
        let mut out = self.typed_path(typed);
        if typed.trim().ends_with(['/', std::path::MAIN_SEPARATOR]) || out.is_dir() {
            out = out.join(&writing.name);
        }
        if let Source::File(from) = &writing.source
            && same_file(from, &out)
        {
            self.fail("that is the file itself");
            return true;
        }
        if out.exists() {
            let transcript = out.extension().is_some_and(|e| e == "jsonl")
                && self.env.claude_dirs.iter().any(|d| out.starts_with(d.join("projects")));
            let needed = out == self.env.claude_json
                || out.file_name().is_some_and(|n| n == ".claude.json" || n == ".credentials.json");
            if out.is_dir() || transcript || needed {
                self.fail(format!("not writing over {}", util::tilde(&out, &self.env.home)));
                return true;
            }
            if writing.over.as_ref() != Some(&out) {
                writing.over = Some(out);
                self.writing = Some(writing);
                return false;
            }
        }
        let written = out.parent().map_or(Ok(()), fs::create_dir_all).and_then(|()| match &writing.source {
            Source::File(from) => util::copy_over(from, &out),
            Source::Text(text) => util::write_private(&out, text.as_bytes()),
        });
        let shown = util::tilde(&out, &self.env.home);
        match written {
            Ok(()) => {
                let size = fs::metadata(&out).map_or(0, |m| m.len());
                self.say(format!("wrote {shown} · {}", util::size(size)));
            }
            Err(e) => self.fail(format!("could not write {shown}: {e}")),
        }
        if self.env.claude_dirs.iter().any(|d| out.starts_with(d)) {
            self.refresh_library();
            self.build_tree();
            self.preview = None;
        }
        true
    }
}

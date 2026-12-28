//! What Claude answered to the prompts of the history. `history.jsonl` keeps
//! only what was typed; the replies are in the sessions, read one at a time as
//! the history asks for them.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::reader::stamp;
use crate::scan;
use crate::transcript::{content_text, typed_prompt};
use crate::util;

/// How many sessions' exchanges are kept at once: words only, so not much.
const KEPT: usize = 64;
/// How far apart a typed prompt and its record can be and still be one, when
/// their texts differ.
const NEAR_MS: i64 = 120_000;
/// How soon a session still being written is read again.
const AGAIN: Duration = Duration::from_secs(5);

/// A prompt and what came back for it.
#[derive(Debug, Default)]
pub struct Exchange {
    ts: i64,
    prompt: String,
    pub reply: String,
    pub tools: usize,
}

/// Add to the exchanges what one record says.
fn take(all: &mut Vec<Exchange>, record: &Value) {
    let ts = || record["timestamp"].as_str().map_or(0, util::parse_time);
    let mut typed = |content: &Value| {
        if let Some(prompt) = typed_prompt(&content_text(content)) {
            all.push(Exchange { ts: ts(), prompt: prompt.trim().to_string(), ..Exchange::default() });
        }
    };
    match record["type"].as_str().unwrap_or_default() {
        "user" if record["isMeta"] != true && record["isCompactSummary"] != true => {
            typed(&record["message"]["content"])
        }
        "attachment" if record["attachment"]["commandMode"] == "prompt" => typed(&record["attachment"]["prompt"]),
        "assistant" if record["isApiErrorMessage"] != true && record["message"]["model"] != "<synthetic>" => {
            let Some(last) = all.last_mut() else { return };
            for block in record["message"]["content"].as_array().into_iter().flatten() {
                match block["type"].as_str().unwrap_or_default() {
                    "text" => {
                        let text = block["text"].as_str().unwrap_or_default().trim();
                        if !text.is_empty() {
                            if !last.reply.is_empty() {
                                last.reply.push_str("\n\n");
                            }
                            last.reply.push_str(text);
                        }
                    }
                    "tool_use" => last.tools += 1,
                    _ => {}
                }
            }
        }
        _ => {}
    }
}

/// The exchange a line of the history started: the same words, nearest in
/// time, or failing that whatever was typed at that moment. Pasted text is a
/// placeholder in the history and whole in the session.
pub fn find<'a>(all: &'a [Exchange], ts: i64, typed: &str) -> Option<&'a Exchange> {
    let typed = typed.trim();
    let apart = |e: &&Exchange| (e.ts - ts).abs();
    all.iter()
        .filter(|e| e.prompt == typed)
        .min_by_key(apart)
        .or_else(|| all.iter().filter(|e| apart(e) <= NEAR_MS).min_by_key(apart))
}

struct Read {
    at: Instant,
    stamp: (u64, i64),
    exchanges: Arc<Vec<Exchange>>,
}

#[derive(Default)]
pub struct Replies {
    read: HashMap<PathBuf, Read>,
    /// The session being read now; one at a time, however fast the list moves.
    pub loading: Option<PathBuf>,
}

impl Replies {
    pub fn get(&self, path: &Path) -> Option<&Arc<Vec<Exchange>>> {
        self.read.get(path).map(|r| &r.exchanges)
    }

    /// Whether a session is to be read: never yet, or changed since and not
    /// only just now, or a running one would be read without end.
    pub fn stale(&self, path: &Path) -> bool {
        self.read.get(path).is_none_or(|r| r.at.elapsed() >= AGAIN && r.stamp != stamp(path))
    }

    pub fn keep(&mut self, path: PathBuf, (at, exchanges): ((u64, i64), Vec<Exchange>)) {
        if self.read.len() >= KEPT && !self.read.contains_key(&path) {
            self.read.clear();
        }
        if self.loading.as_ref() == Some(&path) {
            self.loading = None;
        }
        self.read.insert(path, Read { at: Instant::now(), stamp: at, exchanges: Arc::new(exchanges) });
    }

    pub fn forget(&mut self) {
        self.read.clear();
    }
}

/// A session's exchanges, and the state of its file when it was read. A file
/// that cannot be read holds none.
///
/// Only the words are wanted, so this does not build the transcript: tool
/// results, most of a session, are not even parsed. A turn abandoned by a
/// rewind stays, with the reply it got.
pub fn load(path: &Path) -> ((u64, i64), Vec<Exchange>) {
    let at = stamp(path);
    let mut all = Vec::new();
    let mut seen = HashSet::new();
    let _ = scan::each_line(path, |_, line| {
        let said = line.contains(r#""type":"assistant""#)
            || line.contains(r#""type":"user""#) && !line.contains(r#""type":"tool_result""#)
            || line.contains(r#""queued_command""#);
        if said
            && let Ok(record) = serde_json::from_str::<Value>(line)
            && record["isSidechain"] != true
            && record["uuid"].as_str().is_none_or(|id| seen.insert(id.to_string()))
        {
            take(&mut all, &record);
        }
    });
    (at, all)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_was_said_and_passes_over_tool_output() {
        use crate::transcript::tests::{assistant, user, write_session};
        use serde_json::json;
        let dir = std::env::temp_dir().join(format!("cm-replies-{}", std::process::id()));
        let result = json!({"type": "user", "uuid": "r1",
            "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "not said"}]}});
        let path = write_session(
            &dir,
            "s",
            &[
                user("u1", None, "first"),
                assistant("a1", "u1", json!({"type": "text", "text": "looking"})),
                assistant("a2", "a1", json!({"type": "tool_use", "id": "t1", "name": "Bash", "input": {}})),
                result,
                assistant("a3", "r1", json!({"type": "text", "text": "found it"})),
                // Copied again by a resume.
                assistant("a3", "r1", json!({"type": "text", "text": "found it"})),
                user("u2", Some("a3"), "<system-reminder>ignore</system-reminder>"),
            ],
        );
        let (_, all) = load(&path);
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].reply.as_str(), all[0].tools), ("looking\n\nfound it", 1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn matches_a_history_line_to_its_exchange() {
        let exchange = |ts, prompt: &str| Exchange { ts, prompt: prompt.into(), ..Exchange::default() };
        let all = [exchange(1_000, "go on"), exchange(900_000, "go on"), exchange(2_000_000, "the pasted words")];
        assert_eq!(find(&all, 890_000, "go on ").unwrap().ts, 900_000);
        assert_eq!(find(&all, 2_000_500, "[Pasted text #1 +9 lines]").unwrap().ts, 2_000_000);
        assert!(find(&all, 5_000_000, "/clear").is_none());
    }
}

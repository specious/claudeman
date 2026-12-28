//! Full-text search over everything said in every session, and in memory.

use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;

use rayon::prelude::*;
use regex::{Regex, RegexBuilder};
use serde_json::Value;

use crate::scan;
use crate::util;

const PER_FILE: usize = 30;
/// The newest hits kept of all that match.
pub const MOST: usize = 2000;

#[derive(Clone, Debug)]
pub struct Hit {
    pub path: PathBuf,
    /// The record it was found in, for opening the session there.
    pub uuid: String,
    pub line: usize,
    pub ts: i64,
    /// Who or what said it.
    pub role: &'static str,
    pub before: String,
    pub found: String,
    pub after: String,
}

pub enum Found {
    Hits(usize, Vec<Hit>),
    Done(usize),
}

pub struct Target {
    pub path: PathBuf,
    pub transcript: bool,
}

/// Lower-case queries ignore case; a capital makes them exact. Text that is not
/// a valid pattern is searched for as written.
pub fn pattern(query: &str) -> Option<Regex> {
    if query.is_empty() {
        return None;
    }
    let build = |p: &str| {
        RegexBuilder::new(p)
            .case_insensitive(!query.chars().any(char::is_uppercase))
            .multi_line(true)
            .size_limit(1 << 22)
            .build()
    };
    build(query).or_else(|_| build(&regex::escape(query))).ok()
}

/// What a line must match if anything in it does, as it is written in the file.
/// Most lines match nowhere, which this shows without parsing them. None when
/// that cannot be told from the query.
fn sieve(query: &str, regex: &Regex) -> Option<Regex> {
    // A query that is not a valid pattern is searched for as written.
    let literal = regex.as_str() != query;
    if !literal && query.contains(['\\', '+', '*', '?', '(', ')', '|', '[', ']', '{', '}', '^', '$']) {
        return None;
    }
    let mut written = String::new();
    for c in query.chars() {
        match c {
            // Any one character, which the file may hold as an escape.
            '.' if !literal => written.push_str(".{1,6}"),
            '"' => written.push_str(r#"\\""#),
            '\\' => written.push_str(r"\\\\"),
            c if c.is_control() => return None,
            c => written.push_str(&regex::escape(c.encode_utf8(&mut [0; 4]))),
        }
    }
    let exact = query.chars().any(char::is_uppercase);
    RegexBuilder::new(&written).case_insensitive(!exact).size_limit(1 << 22).build().ok()
}

fn snippet(text: &str, start: usize, end: usize) -> (String, String, String) {
    let line_start = text[..start].rfind('\n').map_or(0, |i| i + 1);
    let line_end = text[end..].find('\n').map_or(text.len(), |i| end + i);
    let before: Vec<char> = text[line_start..start].chars().rev().take(60).collect();
    let before: String = before.into_iter().rev().collect();
    let after: String = text[end..line_end].chars().take(160).collect();
    let found: String = text[start..end].chars().take(120).collect();
    (
        util::sanitize(&before).trim_start().to_string(),
        util::sanitize(&found).replace('\n', "⏎"),
        util::sanitize(&after),
    )
}

/// The readable parts of a record, each with who it is from.
fn texts(record: &Value) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let kind = record["type"].as_str().unwrap_or_default();
    let role: &'static str = match kind {
        "user" => "you",
        "assistant" => "claude",
        "attachment" if record["attachment"]["type"] == "queued_command" => {
            let text = crate::transcript::content_text(&record["attachment"]["prompt"]);
            return vec![("you", text)];
        }
        "custom-title" => return vec![("title", record["customTitle"].as_str().unwrap_or_default().into())],
        "ai-title" => return vec![("title", record["aiTitle"].as_str().unwrap_or_default().into())],
        _ => return out,
    };
    if record["isMeta"] == true {
        return out;
    }
    match &record["message"]["content"] {
        Value::String(s) => out.push((role, s.clone())),
        Value::Array(blocks) => {
            for block in blocks {
                match block["type"].as_str().unwrap_or_default() {
                    "text" => out.push((role, block["text"].as_str().unwrap_or_default().into())),
                    "thinking" => out.push(("thinking", block["thinking"].as_str().unwrap_or_default().into())),
                    "tool_use" => {
                        let input = block["input"]
                            .as_object()
                            .into_iter()
                            .flatten()
                            .filter_map(|(_, v)| v.as_str())
                            .collect::<Vec<_>>()
                            .join("\n");
                        out.push(("tool", input));
                    }
                    "tool_result" => out.push(("output", crate::transcript::content_text(&block["content"]))),
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

fn search_file(
    target: &Target,
    regex: &Regex,
    sieve: Option<&Regex>,
    current: &dyn Fn() -> bool,
) -> io::Result<Vec<Hit>> {
    let mut hits = Vec::new();
    let hit = |uuid: &str, line: usize, ts: i64, role: &'static str, text: &str, hits: &mut Vec<Hit>| {
        if let Some(m) = regex.find(text).filter(|m| !m.is_empty()) {
            let (before, found, after) = snippet(text, m.start(), m.end());
            hits.push(Hit { path: target.path.clone(), uuid: uuid.to_string(), line, ts, role, before, found, after });
        }
    };
    if !target.transcript {
        let bytes = fs::read(&target.path)?;
        for (i, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            hit("", i + 1, 0, "memory", line, &mut hits);
            if hits.len() >= PER_FILE {
                break;
            }
        }
        return Ok(hits);
    }
    // A file is read to its end for its newest matches, unless the search is
    // given up on.
    let mut read = 0usize;
    let mut given_up = false;
    scan::each_line(&target.path, |number, line| {
        read += 1;
        given_up = given_up || (read.is_multiple_of(256) && !current());
        if given_up {
            return;
        }
        if sieve.is_some_and(|s| !s.is_match(line)) {
            return;
        }
        let Ok(record) = serde_json::from_str::<Value>(line) else { return };
        let uuid = record["uuid"].as_str().unwrap_or_default();
        let ts = record["timestamp"].as_str().map(util::parse_time).unwrap_or(0);
        for (role, text) in texts(&record) {
            let before = hits.len();
            hit(uuid, number, ts, role, &text, &mut hits);
            // Titles repeat throughout a file; one match is enough.
            if role == "title" && hits.len() > before && hits[..before].iter().any(|h| h.role == "title") {
                hits.pop();
            }
        }
        if hits.len() > PER_FILE {
            hits.drain(..hits.len() - PER_FILE);
        }
    })?;
    Ok(hits)
}

/// Search in the background. A newer search bumps `generation`, and this one
/// stops.
pub fn run(
    targets: Vec<Target>,
    query: &str,
    regex: Regex,
    generation: Arc<AtomicUsize>,
    mine: usize,
    out: Sender<Found>,
) {
    let sieve = sieve(query, &regex);
    std::thread::spawn(move || {
        let current = || generation.load(Ordering::Relaxed) == mine;
        targets.par_iter().for_each_with(out.clone(), |out, target| {
            if current() {
                let hits = search_file(target, &regex, sieve.as_ref(), &current).unwrap_or_default();
                if !hits.is_empty() {
                    let _ = out.send(Found::Hits(mine, hits));
                }
            }
        });
        let _ = out.send(Found::Done(mine));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smart_case_and_literal_fallback() {
        assert!(pattern("hello").unwrap().is_match("HeLLo"));
        assert!(!pattern("Hello").unwrap().is_match("hello"));
        assert!(pattern("foo(").unwrap().is_match("call foo(1)"));
        let (before, found, after) = snippet("one\ntwo three four\nfive", 8, 13);
        assert_eq!((before.as_str(), found.as_str(), after.as_str()), ("two ", "three", " four"));
    }

    #[test]
    fn what_is_sieved_out_could_not_have_matched() {
        // Each text as a session file holds it.
        let line = |text: &str| serde_json::json!({ "content": text }).to_string();
        for (query, text) in [
            ("src/main.rs", "open src/main.rs"),
            ("main.rs", r#"main"rs"#),
            ("a.b", "a\tb"),
            (r#"say "when""#, r#"they say "when" often"#),
            ("fn run(", "pub fn run() {}"),
            ("Ünï", "an Ünï code"),
        ] {
            let regex = pattern(query).unwrap();
            assert!(regex.is_match(text), "{query}");
            let sieve = sieve(query, &regex).unwrap();
            assert!(sieve.is_match(&line(text)), "{query}: {sieve}");
            assert!(!sieve.is_match(&line("nothing of the sort")), "{query}");
        }
        // A pattern's own workings cannot be told from a line as written.
        for query in ["a|b", "colou?r", "^start", r"\bword\b"] {
            assert!(sieve(query, &pattern(query).unwrap()).is_none(), "{query}");
        }
    }
}

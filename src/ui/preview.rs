//! Any file on disk, drawn for the side panel.

use std::fs;
use std::io::Read;
use std::path::Path;

use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use serde_json::Value;

use super::markdown;
use super::text::{para, row, span, wrap};
use crate::scan;
use crate::secrets;
use crate::theme::Palette;
use crate::util;

/// How much of a file is read for a preview.
const BYTES: u64 = 256 * 1024;
const LINES: usize = 2000;
const LINE: usize = 4000;
const WHOLE_JSON: u64 = 8 * 1024 * 1024;

fn note(text: impl Into<String>, p: &Palette) -> Line<'static> {
    Line::from(span(text, Style::default().fg(p.faint).add_modifier(Modifier::ITALIC)))
}

fn folder(path: &Path, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut entries: Vec<(String, bool, u64, i64)> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let meta = e.metadata().ok()?;
            Some((e.file_name().to_string_lossy().into_owned(), meta.is_dir(), meta.len(), util::mtime_ms(&meta)))
        })
        .collect();
    entries.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let noun = if entries.len() == 1 { "entry" } else { "entries" };
    let mut out = vec![note(format!("{} {noun}", entries.len()), p), Line::default()];
    for (name, dir, len, mtime) in entries.iter().take(500) {
        let style = if *dir { Style::default().fg(p.accent) } else { Style::default().fg(p.fg) };
        let name = util::sanitize(name) + if *dir { "/" } else { "" };
        let size = if *dir { String::new() } else { util::size(*len) };
        out.push(row(
            vec![span(name, style)],
            vec![span(format!("{size:>6} {:>4}", util::age(*mtime)), Style::default().fg(p.faint))],
            width,
        ));
    }
    out
}

fn hex(bytes: &[u8], p: &Palette) -> Vec<Line<'static>> {
    bytes
        .chunks(16)
        .take(32)
        .enumerate()
        .map(|(i, chunk)| {
            let hex: String = chunk.iter().map(|b| format!("{b:02x} ")).collect();
            let text: String =
                chunk.iter().map(|&b| if b.is_ascii_graphic() || b == b' ' { b as char } else { '·' }).collect();
            Line::from(vec![
                span(format!("{:06x}  ", i * 16), Style::default().fg(p.faint)),
                span(format!("{hex:<48} "), Style::default().fg(p.dim)),
                span(text, Style::default().fg(p.accent3)),
            ])
        })
        .collect()
}

/// One line per record of a JSON Lines file.
fn records(text: &str, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate().take(LINES) {
        let number = span(format!("{:>5} ", i + 1), Style::default().fg(p.faint));
        let Ok(mut value) = serde_json::from_str::<Value>(line) else {
            out.push(row(vec![number, span(util::sanitize(line), Style::default().fg(p.dim))], vec![], width));
            continue;
        };
        secrets::mask_json(&mut value);
        let kind = value["type"].as_str().map(str::to_string);
        let mut spans = vec![number];
        let rest = match &kind {
            Some(kind) => {
                spans.push(span(format!("{kind} "), Style::default().fg(p.accent2)));
                let content = &value["message"]["content"];
                let text = crate::transcript::content_text(content);
                if !text.is_empty() {
                    text
                } else if scan::is_bulk_line(line) {
                    format!("({})", util::size(line.len() as u64))
                } else if let Some(map) = value.as_object() {
                    map.iter()
                        .filter(|(k, _)| {
                            !["type", "sessionId", "uuid", "parentUuid", "cwd", "version"].contains(&k.as_str())
                        })
                        .map(|(k, v)| format!("{k}={v}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                } else {
                    String::new()
                }
            }
            None => value.to_string(),
        };
        spans.push(span(util::one_line(&rest, width), Style::default().fg(p.fg)));
        out.push(row(spans, vec![], width));
    }
    out
}

fn code(text: &str, lang: &str, p: &Palette, width: usize) -> Vec<Line<'static>> {
    let mut out = Vec::new();
    for (i, line) in text.lines().take(LINES).enumerate() {
        // One enormous line must not become thousands.
        let end = line.char_indices().nth(LINE).map_or(line.len(), |(at, _)| at);
        let line = util::sanitize(&line[..end]);
        let line = line.as_str();
        let first = [span(format!("{:>4} ", i + 1), Style::default().fg(p.faint))];
        let rest = [Span::raw("     ")];
        out.extend(wrap(&markdown::highlight(line, lang, p), width, &first, &rest, true));
    }
    out
}

/// Drop whatever of a document lies beyond `room` values. Says if anything did.
fn trim(value: &mut Value, room: &mut usize) -> bool {
    let mut trimmed = false;
    let mut keep = 0;
    match value {
        Value::Array(items) => {
            for item in items.iter_mut() {
                if *room == 0 {
                    break;
                }
                *room -= 1;
                trimmed |= trim(item, room);
                keep += 1;
            }
            trimmed |= keep < items.len();
            items.truncate(keep);
        }
        Value::Object(map) => {
            for (_, item) in map.iter_mut() {
                if *room == 0 {
                    break;
                }
                *room -= 1;
                trimmed |= trim(item, room);
                keep += 1;
            }
            trimmed |= keep < map.len();
            let mut seen = 0;
            map.retain(|_, _| {
                seen += 1;
                seen <= keep
            });
        }
        _ => {}
    }
    trimmed
}

/// `reveal` shows values that look like credentials.
pub fn file(path: &Path, p: &Palette, width: usize, reveal: bool) -> Vec<Line<'static>> {
    let Ok(meta) = fs::symlink_metadata(path) else { return vec![note("gone", p)] };
    if meta.is_symlink() {
        let target = fs::read_link(path).map(|t| t.display().to_string()).unwrap_or_default();
        let mut out = vec![note(format!("link → {target}"), p)];
        if path.is_dir() {
            out.extend(folder(path, p, width));
        }
        return out;
    }
    if meta.is_dir() {
        return folder(path, p, width);
    }
    if !meta.is_file() {
        return vec![note("a socket or other special file", p)];
    }
    if secrets::is_secret_file(path) && !reveal {
        return vec![
            note("A credential file. Its contents are hidden.", p),
            note("Press M to show them on screen.", p),
        ];
    }
    let mut bytes = Vec::new();
    if fs::File::open(path).and_then(|f| f.take(BYTES).read_to_end(&mut bytes)).is_err() {
        return vec![note("cannot be read", p)];
    }
    let mut cut = meta.len() > bytes.len() as u64;
    let extension = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_lowercase();
    if bytes.iter().take(4096).any(|&b| b == 0) {
        let mut out = vec![note(format!("binary file, {}", util::size(meta.len())), p), Line::default()];
        out.extend(hex(&bytes, p));
        return out;
    }
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    // Do not show half a line.
    if cut && let Some(end) = text.rfind('\n') {
        text.truncate(end);
    }
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let jsonl = extension == "jsonl" || extension == "record";
    if !reveal && !jsonl && extension != "json" && !name.starts_with(".claude.json") {
        text = secrets::redact(&text).into_owned();
    }

    let mut out = if jsonl {
        records(&text, p, width)
    } else if extension == "json" || name.starts_with(".claude.json") {
        // Small enough documents are read whole, so they can be laid out.
        let whole = if cut && meta.len() < WHOLE_JSON { fs::read(path).unwrap_or(bytes) } else { bytes };
        match serde_json::from_slice::<Value>(&whole) {
            Ok(mut value) => {
                let mut room = LINES;
                cut |= trim(&mut value, &mut room);
                if !reveal {
                    secrets::mask_json(&mut value);
                }
                code(&serde_json::to_string_pretty(&value).unwrap_or_default(), "json", p, width)
            }
            Err(_) => code(&secrets::redact(&text), "json", p, width),
        }
    } else if extension == "md" {
        match text.strip_prefix("---\n").and_then(|rest| rest.split_once("\n---")) {
            Some((front, body)) => {
                let mut out: Vec<Line> =
                    front.lines().flat_map(|l| para(l, Style::default().fg(p.faint), width, 0)).collect();
                out.push(Line::from(span("─".repeat(width), Style::default().fg(p.border))));
                out.extend(markdown::render(body, p, width, 0));
                out
            }
            None => markdown::render(&text, p, width, 0),
        }
    } else {
        let lang = match extension.as_str() {
            "" if text.starts_with("#!") => "sh",
            other => other,
        };
        code(&text, lang, p, width)
    };
    if cut || out.len() >= LINES {
        out.push(note(format!("… the file goes on ({} in all); e opens it", util::size(meta.len())), p));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn trims_a_large_document_to_what_shows() {
        let mut value = json!({"a": [1, 2, 3, 4, 5], "b": {"c": 1}});
        let mut room = 3;
        assert!(trim(&mut value, &mut room));
        assert_eq!(value, json!({"a": [1, 2]}));
        let mut small = json!({"a": [1]});
        assert!(!trim(&mut small, &mut 100));
        assert_eq!(small, json!({"a": [1]}));
    }
}

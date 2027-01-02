//! Formatting and small text helpers shared by the whole program.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};
use unicode_width::UnicodeWidthChar;

pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1023.95 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if value < 10.0 { format!("{value:.1}{}", UNITS[unit]) } else { format!("{value:.0}{}", UNITS[unit]) }
}

/// "1 reply", "2 replies".
pub fn plural(n: u64, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

pub fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..10_000 => format!("{:.1}k", n as f64 / 1e3),
        10_000..1_000_000 => format!("{:.0}k", n as f64 / 1e3),
        1_000_000..1_000_000_000 => format!("{:.1}M", n as f64 / 1e6),
        _ => format!("{:.1}G", n as f64 / 1e9),
    }
}

pub fn duration(ms: u64) -> String {
    let s = ms / 1000;
    match s {
        0 => format!("{ms}ms"),
        1..60 => format!("{s}s"),
        60..3600 => format!("{}m {}s", s / 60, s % 60),
        3600..86400 => format!("{}h {}m", s / 3600, s % 3600 / 60),
        _ => format!("{}d {}h", s / 86400, s % 86400 / 3600),
    }
}

pub fn now_ms() -> i64 {
    Timestamp::now().as_millisecond()
}

/// How long ago, in one short word.
pub fn age(ms: i64) -> String {
    if ms <= 0 {
        return String::new();
    }
    let s = (now_ms() - ms).max(0) / 1000;
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h", s / 3600),
        86400..1_209_600 => format!("{}d", s / 86400),
        1_209_600..5_184_000 => format!("{}w", s / 604_800),
        5_184_000..31_536_000 => format!("{}mo", s / 2_592_000),
        _ => format!("{}y", s / 31_536_000),
    }
}

pub fn local(ms: i64) -> Option<ZonedDateTime> {
    if ms <= 0 {
        return None;
    }
    Timestamp::from_millisecond(ms).ok().map(|t| t.to_zoned_datetime(TimeZone::system()))
}

pub fn date_time(ms: i64) -> String {
    local(ms).map(|t| t.strftime("%Y-%m-%d %H:%M").to_string()).unwrap_or_default()
}

pub fn parse_time(text: &str) -> i64 {
    text.parse::<Timestamp>().map_or(0, |t| t.as_millisecond())
}

/// Make text safe to put on a terminal: no escape sequences, no control
/// characters, tabs expanded, and only what a carriage return left visible.
pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, line) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let line = line.trim_end_matches('\r');
        let line = line.rsplit('\r').next().unwrap_or("");
        sanitize_line(line, &mut out);
    }
    out
}

fn sanitize_line(line: &str, out: &mut String) {
    let mut chars = line.chars().peekable();
    let mut column = 0;
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            break;
                        }
                    }
                }
                Some(']') | Some('P') | Some('_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' {
                            break;
                        }
                        if c == '\x1b' {
                            chars.next();
                            break;
                        }
                    }
                }
                Some('(') | Some(')') => {
                    chars.next();
                }
                _ => {}
            },
            '\t' => {
                let n = 4 - column % 4;
                out.extend(std::iter::repeat_n(' ', n));
                column += n;
            }
            // Direction overrides can make a line read as something it is not.
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c if c.is_control() => {}
            c => {
                out.push(c);
                column += c.width().unwrap_or(0);
            }
        }
    }
}

/// The first line with anything on it, made safe and cut to `max` characters.
pub fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
    let line = sanitize(line);
    match line.char_indices().nth(max) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line,
    }
}

pub fn width(text: &str) -> usize {
    text.chars().map(|c| c.width().unwrap_or(0)).sum()
}

/// Cut to a number of terminal columns, marking the cut with `…`.
pub fn fit(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in text.chars() {
        let w = c.width().unwrap_or(0);
        if used + w + 1 > columns {
            break;
        }
        out.push(c);
        used += w;
    }
    if columns > 0 {
        out.push('…');
    }
    out
}

/// Keep the end of a path, which says more than its start.
pub fn fit_left(text: &str, columns: usize) -> String {
    if width(text) <= columns {
        return text.to_string();
    }
    let mut tail = Vec::new();
    let mut used = 1;
    for c in text.chars().rev() {
        let w = c.width().unwrap_or(0);
        if used + w > columns {
            break;
        }
        tail.push(c);
        used += w;
    }
    std::iter::once('…').chain(tail.into_iter().rev()).collect()
}

/// `~` in place of the home directory.
pub fn tilde(path: &Path, home: &Path) -> String {
    match path.strip_prefix(home) {
        Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
        Ok(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        Err(_) => path.display().to_string(),
    }
}

/// Whether a path is somewhere temporary files go.
pub fn is_temporary(path: &Path) -> bool {
    ["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].iter().any(|d| path.starts_with(d))
        || path.starts_with(std::env::temp_dir())
}

/// Subsequence match scored like fzf's: the best alignment counts, runs and
/// word starts rank first. Every space-separated word must match.
pub fn fuzzy(needle: &str, haystack: &str) -> Option<i64> {
    const NONE: i64 = i64::MIN / 2;
    let smart = needle.chars().any(char::is_uppercase);
    let fold = |c: char| match c {
        _ if smart => c,
        _ if c.is_ascii() => c.to_ascii_lowercase(),
        _ => c.to_lowercase().next().unwrap_or(c),
    };
    // Most haystacks lack a letter of the query: say so before doing any work.
    for word in needle.split_whitespace() {
        let mut rest = haystack.chars().map(fold);
        if !word.chars().map(fold).all(|c| rest.any(|h| h == c)) {
            return None;
        }
    }
    let hay: Vec<char> = haystack.chars().take(600).collect();
    let folded: Vec<char> = hay.iter().map(|&c| fold(c)).collect();
    let bonus: Vec<i64> = (0..hay.len()).map(|i| if i == 0 || !hay[i - 1].is_alphanumeric() { 8 } else { 0 }).collect();
    let mut total = 0;
    for word in needle.split_whitespace() {
        // best[j]: the top score with the letters so far, the last one at j.
        let mut best: Vec<i64> = Vec::new();
        for (n, wanted) in word.chars().map(fold).enumerate() {
            let mut next = vec![NONE; folded.len()];
            // The best of best[k] + k over k < j - 1, for the gap penalty.
            let mut open = NONE;
            for j in 0..folded.len() {
                if n > 0 && j >= 2 && best[j - 2] > NONE {
                    open = open.max(best[j - 2] + j as i64 - 2);
                }
                if folded[j] != wanted {
                    continue;
                }
                let before = if n == 0 {
                    -((j / 16).min(8) as i64)
                } else {
                    let run = if j > 0 && best[j - 1] > NONE { best[j - 1] + 12 } else { NONE };
                    let gap = if open > NONE { open - j as i64 + 1 } else { NONE };
                    run.max(gap)
                };
                if before > NONE {
                    next[j] = before + 16 + bonus[j];
                }
            }
            best = next;
        }
        total += best.into_iter().max().filter(|&s| s > NONE)?;
    }
    Some(total)
}

/// Bytes a file or tree takes on disk. Symbolic links are not followed.
pub fn disk_usage(path: &Path) -> u64 {
    let Ok(meta) = fs::symlink_metadata(path) else { return 0 };
    let mut total = allocated(&meta);
    if meta.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        for entry in entries.flatten() {
            total += disk_usage(&entry.path());
        }
    }
    total
}

#[cfg(unix)]
pub fn allocated(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.blocks() * 512
}

#[cfg(not(unix))]
pub fn allocated(meta: &fs::Metadata) -> u64 {
    if meta.is_dir() { 0 } else { meta.len() }
}

pub fn mtime_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Where a program is on PATH, trying Windows' extensions too.
pub fn which(program: &str) -> Option<PathBuf> {
    let direct = Path::new(program);
    if direct.components().count() > 1 {
        return direct.is_file().then(|| direct.to_path_buf());
    }
    let extensions: Vec<String> = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".into()).split(';').map(str::to_string).collect()
    } else {
        vec![]
    };
    for dir in std::env::split_paths(&std::env::var_os("PATH")?) {
        let plain = dir.join(program);
        if plain.is_file() && (!cfg!(windows) || direct.extension().is_some()) {
            return Some(plain);
        }
        for ext in &extensions {
            let with = dir.join(format!("{program}{ext}"));
            if with.is_file() {
                return Some(with);
            }
        }
    }
    None
}

/// A name beside `path` to build it under.
pub fn beside(path: &Path) -> PathBuf {
    // Two threads may write the same file at once, each needing its own.
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(format!(".{}-{}.tmp", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    PathBuf::from(tmp)
}

/// Copy a file, permissions and all, replacing what is there in one step.
pub fn copy_over(from: &Path, to: &Path) -> std::io::Result<()> {
    let tmp = beside(to);
    let copied = fs::copy(from, &tmp).and_then(|_| fs::rename(&tmp, to));
    if copied.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    copied
}

/// Replace a file's contents in one step, leaving who may read it as it was.
pub fn rewrite(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let Ok(permissions) = fs::metadata(path).map(|m| m.permissions()) else { return write_private(path, bytes) };
    let tmp = beside(path);
    let written = write_private(&tmp, bytes)
        .and_then(|()| fs::set_permissions(&tmp, permissions))
        .and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

/// Write a file only its owner can read, replacing it in one step.
pub fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = beside(path);
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options.open(&tmp).and_then(|mut f| f.write_all(bytes)).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_what_would_drive_the_terminal() {
        assert_eq!(sanitize("\x1b[31mred\x1b[0m\x1b]0;title\x07!"), "red!");
        assert_eq!(sanitize("a\tb\r\n10%\r100%"), "a   b\n100%");
        assert_eq!(sanitize("x\u{202e}y\u{7}"), "xy");
    }

    #[test]
    fn sizes_and_fits() {
        assert_eq!(size(512), "512B");
        assert_eq!(size(1536), "1.5K");
        assert_eq!(fit("abcdef", 4), "abc…");
        assert_eq!(fit_left("/a/b/c.txt", 6), "…c.txt");
    }

    #[test]
    fn fuzzy_prefers_word_starts() {
        let a = fuzzy("sm", "session memory").unwrap();
        let b = fuzzy("sm", "xsxxmx").unwrap();
        assert!(a > b);
        // A whole word later in the line beats letters scattered early in it.
        let whole = fuzzy("obs", "Session export parser c/obsession").unwrap();
        let scattered = fuzzy("obs", "Overnight backend build infra/aws").unwrap();
        assert!(whole > scattered, "{whole} {scattered}");
        assert!(fuzzy("zz", "session").is_none());
    }
}

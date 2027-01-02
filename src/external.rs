//! Other programs: the editor, the file manager, the clipboard, claude itself.

use std::borrow::Cow;
use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::util::which;

/// Split a command line on spaces, honouring quotes. Backslashes are left
/// alone, being path separators on Windows.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quote = None;
    let mut started = false;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                started = true;
            }
            None if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

/// The user's editor: `$VISUAL`, `$EDITOR`, or the first common one installed.
fn editor_words() -> Option<Vec<String>> {
    for var in ["VISUAL", "EDITOR"] {
        if let Ok(value) = std::env::var(var) {
            if Path::new(&value).is_file() {
                return Some(vec![value]);
            }
            let words = words(&value);
            if !words.is_empty() {
                return Some(words);
            }
        }
    }
    let fallbacks: &[&str] = if cfg!(windows) { &["nvim", "vim", "notepad"] } else { &["nvim", "vim", "nano", "vi"] };
    fallbacks.iter().find(|e| which(e).is_some()).map(|e| vec![e.to_string()])
}

/// What program a name really is: `v` may be a link to nvim.
fn program_name(path: &Path) -> String {
    let real = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    real.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn editor_args(name: &str, file: &Path, line: Option<usize>, read_only: bool) -> Vec<OsString> {
    let mut args: Vec<OsString> = Vec::new();
    let vim = ["nvim", "vim", "vi", "gvim", "mvim"].contains(&name);
    if read_only && vim {
        args.push("-R".into());
    }
    match line {
        Some(n) if vim || ["nano", "emacs", "emacsclient", "micro", "kak"].contains(&name) => {
            args.push(format!("+{n}").into());
            args.push(file.into());
        }
        Some(n) if ["code", "code-insiders", "cursor", "codium"].contains(&name) => {
            args.push("-g".into());
            args.push(format!("{}:{n}", file.display()).into());
        }
        Some(n) if ["hx", "helix", "subl", "zed"].contains(&name) => {
            args.push(format!("{}:{n}", file.display()).into());
        }
        _ => args.push(file.into()),
    }
    args
}

/// Run the editor on a file and wait. The terminal must already be released.
pub fn edit(file: &Path, line: Option<usize>, read_only: bool) -> io::Result<()> {
    let mut words = editor_words().ok_or_else(|| io::Error::other("set $EDITOR to choose an editor"))?;
    let program = words.remove(0);
    let path = which(&program).unwrap_or_else(|| PathBuf::from(&program));
    let status = Command::new(&path)
        .args(words)
        .args(editor_args(&program_name(&path), file, line, read_only))
        .status()
        .map_err(|e| io::Error::other(format!("cannot run {program}: {e}")))?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("{program} exited with {status}"))) }
}

fn quiet(command: &mut Command) -> &mut Command {
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
}

/// The program that opens things as the system would.
fn opener() -> Command {
    Command::new(if cfg!(target_os = "macos") {
        "open"
    } else if cfg!(windows) {
        "explorer"
    } else if crate::paths::is_wsl() && which("wslview").is_some() {
        "wslview"
    } else {
        "xdg-open"
    })
}

fn start(mut command: Command) -> io::Result<()> {
    let mut child = quiet(&mut command).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Open a file or folder with whatever the system uses for it.
pub fn open(target: &Path) -> io::Result<()> {
    // Explorer opens its default folder when given a forward slash.
    let target: OsString =
        if cfg!(windows) { target.to_string_lossy().replace('/', "\\").into() } else { target.into() };
    let mut command = opener();
    command.arg(target);
    start(command)
}

/// Open a web page: its slashes stay as they are.
pub fn browse(url: &str) -> io::Result<()> {
    let mut command = opener();
    command.arg(url);
    start(command)
}

/// Show a file in the file manager, selected where the system can do that.
pub fn reveal(path: &Path) -> io::Result<()> {
    if cfg!(target_os = "macos") {
        quiet(Command::new("open").arg("-R").arg(path)).status().map(drop)
    } else if path.is_dir() {
        open(path)
    } else {
        open(path.parent().unwrap_or(path))
    }
}

fn base64(bytes: &[u8]) -> String {
    const SET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(SET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

const FROM_BASE64: &str =
    "Set-Clipboard ([Text.Encoding]::UTF8.GetString([Convert]::FromBase64String([Console]::In.ReadToEnd())))";

/// The line that continues a session, to paste into a shell: PowerShell on
/// Windows, any POSIX shell elsewhere.
pub fn resume_command(id: &str, cwd: Option<&str>, config_dir: Option<&Path>) -> String {
    let quoted = |s: &str| {
        if cfg!(windows) { format!("'{}'", s.replace('\'', "''")) } else { format!("'{}'", s.replace('\'', "'\\''")) }
    };
    let plain = !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || "-_".contains(c));
    let id = if plain { id.to_string() } else { quoted(id) };
    let dir = config_dir.map(|d| quoted(&d.to_string_lossy()));
    let mut line = String::new();
    if let Some(cwd) = cwd {
        let then = if cfg!(windows) { ";" } else { " &&" };
        line = format!("cd {}{then} ", quoted(cwd));
    }
    if let Some(dir) = dir {
        line += &if cfg!(windows) {
            format!("$env:CLAUDE_CONFIG_DIR={dir}; ")
        } else {
            format!("CLAUDE_CONFIG_DIR={dir} ")
        };
    }
    line + "claude --resume " + &id
}

/// Put text on the clipboard of whoever is looking.
///
/// Inside tmux that is the client attached now, which may be on another machine
/// than the programs here, and tmux is asked to send it there: an OSC 52 of our
/// own it drops unless `set-clipboard` is `on`. Otherwise it is this machine's
/// clipboard, or over SSH the terminal is asked to take it (OSC 52).
pub fn copy(text: &str) -> io::Result<&'static str> {
    // A tmux server started from an SSH login hands SSH_CONNECTION to every pane
    // ever after, so inside tmux it says nothing about where the reader is.
    let tmux = std::env::var_os("TMUX").is_some();
    let local = std::env::var_os("SSH_CONNECTION").is_none() && to_program(text);
    if tmux && feed(&["tmux", "load-buffer", "-w", "-"], text.as_bytes()) {
        return Ok(if local { "copied" } else { "copied through tmux" });
    }
    if local {
        return Ok("copied");
    }
    let sequence = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
    let mut out = io::stdout();
    out.write_all(sequence.as_bytes())?;
    out.flush()?;
    Ok("copied through the terminal")
}

/// Hand `input` to a program and say whether it took it.
fn feed(program: &[&str], input: &[u8]) -> bool {
    let spawned = Command::new(program[0])
        .args(&program[1..])
        // Without a locale, pbcopy takes text for Mac Roman.
        .env("LC_CTYPE", "UTF-8")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = spawned else { return false };
    let wrote = child.stdin.take().map(|mut i| i.write_all(input));
    matches!(wrote, Some(Ok(()))) && child.wait().is_ok_and(|s| s.success())
}

/// Put text on this system's clipboard with whichever program does that.
fn to_program(text: &str) -> bool {
    let mut input = Cow::Borrowed(text);
    let programs: &[&[&str]] = if cfg!(target_os = "macos") {
        &[&["pbcopy"]]
    } else if cfg!(windows) || crate::paths::is_wsl() {
        // clip.exe reads its input in the console's code page, which is sure
        // to hold only ASCII. Anything else goes to PowerShell as base64.
        if text.is_ascii() {
            &[&["clip.exe"]]
        } else {
            input = base64(text.as_bytes()).into();
            &[&["powershell.exe", "-NoProfile", "-NonInteractive", "-Command", FROM_BASE64]]
        }
    } else {
        &[&["wl-copy"], &["xclip", "-selection", "clipboard"], &["xsel", "--clipboard", "--input"]]
    };
    programs.iter().any(|program| feed(program, input.as_bytes()))
}

/// Continue a session in Claude Code, in the directory it ran in. The terminal
/// must already be released.
pub fn resume(config_dir: Option<&Path>, id: &str, cwd: Option<&Path>) -> io::Result<()> {
    let claude = which("claude").ok_or_else(|| io::Error::other("claude is not on your PATH"))?;
    let cwd =
        cwd.filter(|c| c.is_dir()).ok_or_else(|| io::Error::other("the directory this session ran in is gone"))?;
    let mut command = Command::new(claude);
    command.arg("--resume").arg(id).current_dir(cwd);
    if let Some(dir) = config_dir {
        command.env("CLAUDE_CONFIG_DIR", dir);
    }
    let status = command.status()?;
    if status.success() { Ok(()) } else { Err(io::Error::other(format!("claude exited with {status}"))) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_editor_commands() {
        assert_eq!(words("code --wait"), ["code", "--wait"]);
        assert_eq!(words(r#""C:\Program Files\x.exe" -n"#), [r"C:\Program Files\x.exe", "-n"]);
    }

    #[test]
    fn quotes_the_resume_command() {
        let line = resume_command("ab-1", Some("/a b/$(x)/it's"), None);
        if cfg!(windows) {
            assert_eq!(line, r"cd '/a b/$(x)/it''s'; claude --resume ab-1");
        } else {
            assert_eq!(line, r"cd '/a b/$(x)/it'\''s' && claude --resume ab-1");
        }
    }

    #[test]
    fn jumps_to_a_line() {
        let args = editor_args("nvim", Path::new("a"), Some(7), true);
        assert_eq!(args, ["-R", "+7", "a"].map(OsString::from));
        assert_eq!(base64(b"hello"), "aGVsbG8=");
    }
}

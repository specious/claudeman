//! claudeman: what Claude Code keeps on disk.

mod export;
mod paths;
mod scan;
mod secrets;
mod theme;
mod transcript;
mod util;

use paths::Env;
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const USAGE: &str = "claudeman: browse what Claude Code keeps on disk

usage:
  claudeman ls [options]                  list sessions
  claudeman export <session> [options]    write a session as HTML
                                          <session> is an id, its start, or a .jsonl path

options:
  --dir <path>      look at this Claude directory only (default: $CLAUDE_CONFIG_DIR, else ~/.claude)
  --theme <name>    claude-web (default), claude-dark, claude-light, cyberpunk, …
  -o <file>         where to write the export (default: the current directory)
  --no-thinking     leave thinking out of the export
  --no-tools        leave tool calls out
  --no-subagents    leave subagent transcripts out
  --no-images       leave images out
  --full-output     do not cap long tool outputs
  --no-redact       keep credentials and the home path as they are
  -h, --help        this text
  -V, --version     the version

environment:
  CLAUDEMAN_HOME       keep claudeman's own cache here
";

#[derive(Default)]
struct Args {
    command: Vec<String>,
    dir: Option<PathBuf>,
    theme: Option<String>,
    out: Option<PathBuf>,
    export: export::Options,
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = Args::default();
    let mut rest = std::env::args_os().skip(1);
    while let Some(arg) = rest.next() {
        let text = arg.to_string_lossy().into_owned();
        let (flag, mut inline) = match text.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(PathBuf::from(v))),
            _ => (text.clone(), None),
        };
        let mut value =
            || inline.take().or_else(|| rest.next().map(PathBuf::from)).ok_or_else(|| format!("{flag} needs a value"));
        match flag.as_str() {
            // Written rather than printed: piped into head, neither must panic.
            "-h" | "--help" => {
                let _ = write!(io::stdout(), "{USAGE}");
                return Ok(None);
            }
            "-V" | "--version" => {
                let _ = writeln!(io::stdout(), "claudeman {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--dir" => args.dir = Some(value()?),
            "--theme" => args.theme = Some(value()?.to_string_lossy().into_owned()),
            "-o" | "--out" => args.out = Some(value()?),
            "--no-thinking" => args.export.thinking = false,
            "--no-tools" => args.export.tools = false,
            "--no-subagents" => args.export.subagents = false,
            "--no-images" => args.export.images = false,
            "--full-output" => args.export.full_output = true,
            "--no-redact" => args.export.redact = false,
            f if f.starts_with('-') && f.len() > 1 => return Err(format!("unknown option {f}")),
            _ => args.command.push(text),
        }
    }
    if let Some(theme) = &args.theme
        && !theme::all().iter().any(|t| &t.key == theme)
    {
        let names: Vec<&str> = theme::all().iter().map(|t| t.key.as_str()).collect();
        return Err(format!("no theme called {theme}; there are: {}", names.join(", ")));
    }
    Ok(Some(args))
}

fn list(env: &Env) -> io::Result<()> {
    let (projects, mut sessions) = scan::discover(env);
    let (tx, rx) = std::sync::mpsc::channel();
    scan::summarize_all(env, &sessions, tx);
    let mut read: HashMap<PathBuf, scan::Scanned> = rx.into_iter().map(|s| (s.path.clone(), s)).collect();
    for s in &mut sessions {
        if let Some(scanned) = read.remove(&s.path) {
            s.disk = scanned.disk;
            s.summary = Some(scanned.summary);
        }
    }
    sessions.sort_by_key(|s| std::cmp::Reverse(s.when()));
    let mut out = io::stdout().lock();
    for s in &sessions {
        let project = projects.iter().find(|p| p.name == s.project).map(|p| p.label.clone()).unwrap_or_default();
        let line = writeln!(
            out,
            "{}  {}  {:>6}  {:<24}  {}",
            s.id,
            util::date_time(s.when()),
            util::size(s.disk),
            util::fit(&project, 24),
            util::one_line(&s.title(), 80)
        );
        // Piped into head, and head has had enough.
        if line.is_err() {
            break;
        }
    }
    Ok(())
}

fn export_command(env: &Env, args: &Args, wanted: &str) -> Result<(), String> {
    let as_path = PathBuf::from(wanted);
    let path = if as_path.is_file() {
        as_path
    } else {
        let (_, sessions) = scan::discover(env);
        let found: Vec<_> = sessions.iter().filter(|s| s.id.starts_with(wanted)).collect();
        match found.as_slice() {
            [one] => one.path.clone(),
            [] => return Err(format!("no session starts with {wanted}")),
            many => return Err(format!("{} sessions start with {wanted}; say more of the id", many.len())),
        }
    };
    let t = transcript::load(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut options = args.export.clone();
    options.theme = args.theme.clone().unwrap_or_else(|| theme::DEFAULT.into());
    options.home = Some(env.home.clone());
    let name = export::default_name(&export::title(&t).unwrap_or_default(), &t.meta.session_id);
    let out = match &args.out {
        Some(dir) if dir.is_dir() => dir.join(name),
        Some(file) => file.clone(),
        None => name.into(),
    };
    let html = export::render(&t, &options);
    util::write_private(&out, html.as_bytes()).map_err(|e| format!("{}: {e}", out.display()))?;
    let _ = writeln!(io::stdout(), "{} ({})", out.display(), util::size(html.len() as u64));
    Ok(())
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claudeman: {e}");
            return ExitCode::from(2);
        }
    };
    let env = match Env::detect(args.dir.clone()) {
        Ok(env) => env,
        Err(e) => {
            eprintln!("claudeman: {e}");
            return ExitCode::FAILURE;
        }
    };
    let command: Vec<&str> = args.command.iter().map(String::as_str).collect();
    let result = match command.as_slice() {
        [] => {
            let _ = write!(io::stdout(), "{USAGE}");
            Ok(())
        }
        ["ls"] => list(&env).map_err(|e| e.to_string()),
        ["export", session] => export_command(&env, &args, session),
        _ => Err(format!("do not know what to do with “{}”; see --help", command.join(" "))),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claudeman: {e}");
            ExitCode::FAILURE
        }
    }
}

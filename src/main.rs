//! claudeman: what Claude Code keeps on disk.

mod paths;
mod scan;
mod transcript;
mod util;

use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::ExitCode;

use paths::Env;

const USAGE: &str = "usage: claudeman ls [--dir <path>]";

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

fn main() -> ExitCode {
    let mut args: Vec<_> = std::env::args_os().skip(1).collect();
    let mut dir = None;
    if let Some(at) = args.iter().position(|a| a == "--dir")
        && at + 1 < args.len()
    {
        dir = Some(PathBuf::from(args.remove(at + 1)));
        args.remove(at);
    }
    if args != ["ls"] {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    match Env::detect(dir).and_then(|env| list(&env).map_err(|e| e.to_string())) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("claudeman: {e}");
            ExitCode::FAILURE
        }
    }
}

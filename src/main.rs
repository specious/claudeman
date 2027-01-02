//! claudeman: everything Claude Code keeps on disk, in one terminal interface.

mod cleanup;
mod export;
mod external;
mod git;
mod keep;
mod library;
mod paths;
mod retention;
mod scan;
mod search;
mod secrets;
mod stats;
mod theme;
mod transcript;
mod trash;
mod ui;
mod util;
mod worktree;

use std::collections::HashMap;
use std::io::{self, Stdout, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::crossterm::event::{
    self, DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture, Event, KeyCode,
    KeyEventKind, KeyModifiers, MouseEventKind,
};
use ratatui::crossterm::execute;
use ratatui::crossterm::terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode};

use paths::Env;
use ui::{App, External};

const USAGE: &str = "claudeman: browse what Claude Code keeps on disk

usage:
  claudeman [options]                     the terminal interface
  claudeman ls [options]                  list sessions
  claudeman ls --file <part of a path>    those that changed such a file
  claudeman ls --commit <id or words>     the one that made a commit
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
  VISUAL, EDITOR       the editor for e
  CLAUDEMAN_COLOR      truecolor or 256, if the guess is wrong
  CLAUDEMAN_HOME       keep claudeman's own config, cache and trash here
";

#[derive(Default)]
struct Args {
    command: Vec<String>,
    dir: Option<PathBuf>,
    theme: Option<String>,
    out: Option<PathBuf>,
    export: export::Options,
    /// What `ls` is narrowed to.
    file: Option<String>,
    commit: Option<String>,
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
            "--file" => args.file = Some(value()?.to_string_lossy().into_owned()),
            "--commit" => args.commit = Some(value()?.to_string_lossy().into_owned()),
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

fn list(env: &Env, args: &Args) -> io::Result<()> {
    let (mut projects, mut sessions) = scan::discover(env);
    worktree::group(&mut projects, &env.home);
    let (tx, rx) = std::sync::mpsc::channel();
    scan::summarize_all(env, &sessions, tx);
    let mut read: HashMap<PathBuf, scan::Scanned> = rx.into_iter().map(|s| (s.path.clone(), s)).collect();
    for s in &mut sessions {
        if let Some(scanned) = read.remove(&s.path) {
            s.disk = scanned.disk;
            s.summary = Some(scanned.summary);
        }
    }
    worktree::learn(&mut projects, &sessions, &env.home);
    sessions.sort_by_key(|s| std::cmp::Reverse(s.when()));
    sessions.retain(|s| {
        let asked = |wanted: &Option<String>, has: fn(&scan::Summary, &str) -> bool| {
            wanted.as_ref().is_none_or(|w| s.summary.as_ref().is_some_and(|x| has(x, w)))
        };
        asked(&args.file, scan::Summary::touched) && asked(&args.commit, scan::Summary::committed)
    });
    let mut out = io::stdout().lock();
    for s in &sessions {
        let project = projects.iter().find(|p| p.name == s.project);
        // A worktree's name is at the end of its label: keep that.
        let project = project.map_or_else(String::new, |p| match p.worktree {
            Some(_) => util::fit_left(&p.label, 24),
            None => util::fit(&p.label, 24),
        });
        let line = writeln!(
            out,
            "{}  {}  {:>6}  {:<24}  {}",
            s.id,
            util::date_time(s.when()),
            util::size(s.disk),
            project,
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

type Screen = Terminal<CrosstermBackend<Stdout>>;

/// Ask for clicks, drags and the wheel, and not for the pointer passing over:
/// crossterm's own capture reports every movement, which would wake us, and
/// cross a network, for nothing. Windows has one switch for all of it.
fn capture_mouse() -> io::Result<()> {
    if cfg!(windows) {
        return execute!(io::stdout(), EnableMouseCapture);
    }
    let mut out = io::stdout();
    out.write_all(b"\x1b[?1000h\x1b[?1002h\x1b[?1015h\x1b[?1006h")?;
    out.flush()
}

fn enter(mouse: bool) -> io::Result<()> {
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    if mouse {
        capture_mouse()?;
    }
    Ok(())
}

fn leave() {
    // One at a time: Windows refuses to turn off a mouse it never turned on,
    // and that must not leave the screen behind.
    let _ = execute!(io::stdout(), DisableMouseCapture);
    let _ = execute!(io::stdout(), DisableBracketedPaste);
    let _ = execute!(io::stdout(), LeaveAlternateScreen);
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), ratatui::crossterm::cursor::Show);
}

fn run_external(request: External) -> io::Result<()> {
    match request {
        External::Edit { path, line, read_only } => external::edit(&path, line, read_only),
        External::Resume { id, cwd, config } => external::resume(config.as_deref(), &id, cwd.as_deref()),
    }
}

fn run(terminal: &mut Screen, app: &mut App) -> io::Result<()> {
    let mut dirty = true;
    let mut mouse = app.mouse;
    while !app.quit {
        dirty |= app.poll();
        if let Some(request) = app.request.take() {
            leave();
            let resumed = matches!(request, External::Resume { .. });
            let result = run_external(request);
            enter(app.mouse)?;
            terminal.clear()?;
            app.after_external(resumed, result);
            dirty = true;
        }
        if app.mouse != mouse {
            mouse = app.mouse;
            if mouse {
                capture_mouse()?;
            } else {
                execute!(io::stdout(), DisableMouseCapture)?;
            }
        }
        if app.redraw {
            app.redraw = false;
            terminal.clear()?;
            dirty = true;
        }
        if dirty {
            terminal.draw(|frame| app.draw(frame))?;
            dirty = false;
        }
        // Wake often while work is coming in, seldom when idle. A key ends the
        // wait at once.
        if event::poll(app.patience())? {
            // Take everything that is queued before drawing again, so holding a
            // key down does not fall behind.
            loop {
                let event = event::read()?;
                if cfg!(unix)
                    && let Event::Key(k) = &event
                    && k.kind == KeyEventKind::Press
                    && k.code == KeyCode::Char('z')
                    && k.modifiers.contains(KeyModifiers::CONTROL)
                {
                    suspend(app.mouse)?;
                    terminal.clear()?;
                    dirty = true;
                } else {
                    // The wheel and a drag come in floods, drawn once they end.
                    let flood = matches!(
                        &event,
                        Event::Mouse(m) if !matches!(m.kind, MouseEventKind::Down(_) | MouseEventKind::Up(_))
                    );
                    // A key or a click acts on what is on screen, its paging sizes
                    // and what is where, so that has to be up to date first.
                    if !flood && dirty {
                        terminal.draw(|frame| app.draw(frame))?;
                        dirty = false;
                    }
                    dirty |= app.on_event(event);
                }
                if app.request.is_some() || app.quit || !event::poll(Duration::ZERO)? {
                    break;
                }
            }
        }
    }
    Ok(())
}

#[cfg(unix)]
fn suspend(mouse: bool) -> io::Result<()> {
    leave();
    unsafe { libc::raise(libc::SIGTSTP) };
    enter(mouse)
}

#[cfg(not(unix))]
fn suspend(_mouse: bool) -> io::Result<()> {
    Ok(())
}

fn interface(env: Env, theme: Option<&str>) -> io::Result<()> {
    let mut app = App::new(env, theme);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // A panic on a worker thread must not wreck the screen of the one drawing.
        if std::thread::current().name() == Some("main") {
            leave();
            previous(info);
        }
    }));
    let result = enter(app.mouse)
        .and_then(|()| Terminal::new(CrosstermBackend::new(io::stdout())))
        .and_then(|mut terminal| run(&mut terminal, &mut app));
    leave();
    result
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
            use io::IsTerminal;
            if !io::stdout().is_terminal() {
                Err("the interface needs a terminal; try `claudeman ls`".to_string())
            } else {
                interface(env, args.theme.as_deref()).map_err(|e| e.to_string())
            }
        }
        ["ls"] => list(&env, &args).map_err(|e| e.to_string()),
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

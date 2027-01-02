//! Which commits a session made. Claude Code records one only when git says so
//! on screen, which a quiet or redirected `git commit` does not. So the commands
//! are noted as a session is read, and the repository is asked what was
//! committed while each of them ran.

use std::collections::HashMap;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::scan::Commit;

/// A `git commit` command: when it was called and answered, and where it ran.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Run {
    pub from: i64,
    pub to: i64,
    pub dir: String,
    /// Whether the command it was part of failed, before or after committing.
    pub failed: bool,
}

/// The path a word of a command line names, from `dir`.
fn path(word: &str, dir: &str) -> String {
    let home = || std::env::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
    if word == "~" {
        home()
    } else if let Some(rest) = word.strip_prefix("~/") {
        format!("{}/{rest}", home())
    } else {
        std::path::Path::new(dir).join(word).display().to_string()
    }
}

/// The commands of a shell script, each as the words a shell would give it.
/// What a heredoc holds and what a comment says are left out.
fn commands(script: &str) -> Vec<Vec<String>> {
    // Heredocs first: what they hold is text, whatever it looks like.
    let mut text = String::new();
    let mut heredoc: Option<&str> = None;
    for line in script.lines() {
        if let Some(end) = heredoc {
            if line.trim() == end {
                heredoc = None;
            }
            continue;
        }
        text.push_str(line);
        text.push('\n');
        heredoc = line.split_once("<<").and_then(|(_, after)| {
            let word = after.trim_start_matches('-').split_whitespace().next()?;
            let word = word.trim_matches(['"', '\'', ')']);
            word.starts_with(|c: char| c.is_alphabetic() || c == '_').then_some(word)
        });
    }

    let mut commands = Vec::new();
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            // It keeps what a shell would otherwise act on. Before anything
            // else it is part of a Windows path.
            '\\' if quote != Some('\'') && chars.peek().is_some_and(|&n| " \t\n\"'\\;&|()".contains(n)) => {
                if let Some(next) = chars.next().filter(|&n| n != '\n') {
                    word.get_or_insert_default().push(next);
                }
            }
            '"' | '\'' if quote.is_none() => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            _ if quote == Some(c) => quote = None,
            _ if quote.is_some() => word.get_or_insert_default().push(c),
            '#' if word.is_none() => while chars.next_if(|&n| n != '\n').is_some() {},
            ' ' | '\t' => words.extend(word.take()),
            '\n' | ';' | '&' | '|' | '(' | ')' => {
                words.extend(word.take());
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            _ => word.get_or_insert_default().push(c),
        }
    }
    // A quote left open takes the rest.
    words.extend(word);
    if !words.is_empty() {
        commands.push(words);
    }
    commands
}

/// The directories a command line runs `git commit` in, one for each time it
/// does. `cwd` is where the shell was.
pub fn commit_dirs(command: &str, cwd: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut dir = cwd.to_string();
    for command in commands(command) {
        // Assignments and the shell's own words may go before.
        let mut words = command.iter().map(String::as_str).skip_while(|w| {
            matches!(*w, "if" | "then" | "elif" | "else" | "while" | "do" | "{" | "!" | "time")
                || (w.contains('=') && !w.starts_with('-'))
        });
        match words.next() {
            Some("cd") => {
                if let Some(to) = words.next() {
                    dir = path(to, &dir);
                }
            }
            Some("git") => {
                let mut at = dir.clone();
                while let Some(word) = words.next() {
                    match word {
                        "-C" => at = words.next().map_or(at.clone(), |to| path(to, &at)),
                        "-c" => _ = words.next(),
                        "commit" => {
                            found.push(at);
                            break;
                        }
                        w if w.starts_with('-') => {}
                        _ => break,
                    }
                }
            }
            _ => {}
        }
    }
    found
}

struct Made {
    id: String,
    committed: i64,
    authored: i64,
    subject: String,
}

/// What repositories have committed, each directory asked once: starting git
/// takes far longer than reading what it says.
#[derive(Default)]
pub struct Logs(Mutex<HashMap<String, Arc<OnceLock<Vec<Made>>>>>);

impl Logs {
    fn of(&self, dir: &str) -> Arc<OnceLock<Vec<Made>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).entry(dir.to_string()).or_default().clone()
    }
}

/// The newest commits of the repository at `dir`, the oldest of them first.
/// None where there is no repository.
fn log(dir: &str) -> Vec<Made> {
    let output = Command::new("git")
        // Reading must not run whatever a repository's settings name.
        .args(["--no-pager", "-c", "core.fsmonitor=false", "-c", "log.showSignature=false", "-C", dir])
        .args(["log", "--all", "--reverse", "-n", "20000", "--no-show-signature", "--format=%H%x00%ct%x00%at%x00%s"])
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    let Ok(output) = output else { return vec![] };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(4, '\0');
            let id = fields.next()?.to_string();
            let committed = fields.next()?.parse::<i64>().ok()? * 1000;
            let authored = fields.next()?.parse::<i64>().ok()? * 1000;
            Some(Made { id, committed, authored, subject: fields.next()?.to_string() })
        })
        .collect()
}

/// Add to `commits` what was committed during `runs`. Returns how many of the
/// runs have nothing to show for them.
pub fn resolve(runs: &[Run], commits: &mut Vec<Commit>, logs: &Logs) -> u32 {
    // git keeps whole seconds.
    const SLACK: i64 = 2000;
    let mut unfound = 0;
    for (i, run) in runs.iter().enumerate() {
        // Resuming a session writes its records again.
        if runs[..i].contains(run) {
            continue;
        }
        let cell = logs.of(&run.dir);
        let made = cell.get_or_init(|| log(&run.dir));
        let during = |t: i64| t >= run.from - SLACK && t <= run.to + SLACK;
        let mut any = false;
        // A rebase renews the time it was committed and keeps when it was written.
        for commit in made.iter().filter(|c| during(c.committed) || during(c.authored)) {
            any = true;
            let known = commits.iter_mut().find(|k| commit.id.starts_with(&k.sha) || k.sha.starts_with(&commit.id));
            match known {
                Some(known) => known.sha.clone_from(&commit.id),
                None => commits.push(Commit {
                    sha: commit.id.clone(),
                    subject: crate::util::one_line(&commit.subject, 120),
                    amended: false,
                }),
            }
        }
        unfound += u32::from(!any && !run.failed);
    }
    unfound
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_where_a_command_commits() {
        let dirs = |command| commit_dirs(command, "/w/p");
        assert_eq!(dirs("git add -A && git commit -q -F /tmp/m"), ["/w/p"]);
        assert_eq!(dirs("cd /w/other && git commit -S -m \"x; y\""), ["/w/other"]);
        // Joined as this system joins paths.
        let beside = std::path::Path::new("/w/p").join("../q").display().to_string();
        assert_eq!(dirs("git -C ../q -c user.name=a commit --amend\ngit -C /r commit"), [beside.as_str(), "/r"]);
        assert_eq!(dirs("A=1 git commit -m x; git log --grep commit; git commit-graph write"), ["/w/p"]);
        // A message or a script in a heredoc is not a command.
        assert_eq!(dirs("cat > m <<'EOF'\ngit commit is what broke\nEOF\ngit commit -F m"), ["/w/p"]);
        assert_eq!(dirs("echo \"$((1<<2))\"\ngit commit -m x"), ["/w/p"]);
        assert!(dirs("echo git commit").is_empty());
    }

    #[test]
    fn reads_a_command_line_as_a_shell_would() {
        let dirs = |command| commit_dirs(command, "/w/p");
        assert_eq!(dirs("cd \"/w/My Project\" && git commit -qm fix"), ["/w/My Project"]);
        assert_eq!(dirs("cd /w/My\\ Project; git commit"), ["/w/My Project"]);
        assert_eq!(dirs("git -C '/a b' commit -m x"), ["/a b"]);
        assert_eq!(dirs("git -c user.name=\"A B\" commit -m x"), ["/w/p"]);
        // What is quoted or commented on is not a command.
        assert_eq!(dirs("git commit -m \"first\ncd /elsewhere\n\"; git commit"), ["/w/p", "/w/p"]);
        assert_eq!(dirs("# don't forget\ngit commit -m x"), ["/w/p"]);
        assert_eq!(dirs("git commit -m \"$(cat <<'EOF'\nit's broken\nEOF\n)\" && git push"), ["/w/p"]);
        assert_eq!(dirs("if true; then git commit -m x; fi"), ["/w/p"]);
    }

    #[test]
    fn a_command_that_ran_and_failed_may_have_committed() {
        use crate::transcript::tests::write_session;
        use serde_json::json;

        let dir = std::env::temp_dir().join(format!("cm-git-failed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        repository(&dir);
        let cwd = dir.display().to_string();
        let session = |name: &str, answer: &str| {
            let call = json!({"type": "assistant", "timestamp": "2026-12-01T10:00:00Z", "cwd": cwd, "uuid": "a",
                "message": {"id": "m", "content": [{"type": "tool_use", "id": "t", "name": "Bash",
                    "input": {"command": "git commit -qm x && git push"}}]}});
            let done = json!({"type": "user", "timestamp": "2026-12-01T10:00:01Z", "cwd": cwd, "uuid": "u",
                "message": {"content": [{"type": "tool_result", "tool_use_id": "t", "is_error": true,
                    "content": answer}]}});
            // Resuming writes records again.
            let path = write_session(&dir.join("sessions"), name, &[call.clone(), done.clone(), call, done]);
            crate::scan::summarize(&path, &Logs::default())
        };
        assert_eq!(session("ran", "Exit code 1\nthe push was refused").commits.len(), 1);
        let refused = session("refused", "The user doesn't want to proceed with this tool use.");
        assert_eq!((refused.commits.len(), refused.unfound), (0, 0));
        // Nothing found for a command that failed is nothing missing.
        let run = Run { from: 0, to: 1, dir: cwd.clone(), failed: true };
        assert_eq!(super::resolve(&[run], &mut Vec::new(), &Logs::default()), 0);
        let run = Run { from: 0, to: 1, dir: cwd.clone(), failed: false };
        assert_eq!(super::resolve(&[run.clone(), run], &mut Vec::new(), &Logs::default()), 1, "counted once");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A repository at `dir` with one commit, made at ten on 1 December 2026.
    fn repository(dir: &std::path::Path) {
        let at = "@1796119200 +0000";
        for args in [&["init", "-q"][..], &["commit", "-q", "--allow-empty", "-m", "Fix the lock"]] {
            let done = Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(["-c", "user.name=a", "-c", "user.email=a@example.com", "-c", "commit.gpgsign=false"])
                .args(args)
                .env("GIT_AUTHOR_DATE", at)
                .env("GIT_COMMITTER_DATE", at)
                .output()
                .unwrap();
            assert!(done.status.success(), "{args:?}: {}", String::from_utf8_lossy(&done.stderr));
        }
    }

    #[test]
    fn asks_the_repository_what_was_committed() {
        let dir = std::env::temp_dir().join(format!("cm-git-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        repository(&dir);

        let run = |from: i64| Run { from, to: from + 500, dir: dir.display().to_string(), failed: false };
        let resolve = |runs: &[Run], commits: &mut Vec<Commit>| super::resolve(runs, commits, &Logs::default());
        let mut commits = Vec::new();
        assert_eq!(resolve(&[run(1_796_119_199_800)], &mut commits), 0);
        assert_eq!((commits.len(), commits[0].subject.as_str(), commits[0].sha.len()), (1, "Fix the lock", 40));
        // Seen on screen as well, it is one commit still.
        commits[0].sha.truncate(7);
        assert_eq!(resolve(&[run(1_796_119_199_800)], &mut commits), 0);
        assert_eq!((commits.len(), commits[0].sha.len()), (1, 40));
        // Another time, or a directory that is gone, has nothing to show.
        let gone = Run { dir: dir.join("gone").display().to_string(), ..run(1_796_119_199_800) };
        assert_eq!(resolve(&[run(1_796_200_000_000), gone], &mut Vec::new()), 2);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

//! The commands as they are run, against a made-up Claude directory.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Output};

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let base = std::env::temp_dir().join(format!("cm-cli-{name}-{}", std::process::id()));
        let project = base.join("claude/projects/-w-p");
        fs::create_dir_all(&project).unwrap();
        let line = r#"{"type":"user","uuid":"u1","timestamp":"2026-12-01T10:00:00Z","cwd":"/w/p","message":{"role":"user","content":"Plot the tide table"}}"#;
        // CRLF, and a bookkeeping line that is passed over.
        fs::write(project.join("0a1b2c3d.jsonl"), format!("{{\"type\":\"api-request\"}}\r\n{line}\r\n")).unwrap();
        Dir(base)
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_claudeman"))
            .arg("--dir")
            .arg(self.0.join("claude"))
            .args(args)
            .env("CLAUDEMAN_HOME", self.0.join("home"))
            .current_dir(&self.0)
            .output()
            .unwrap()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn lists_and_exports_a_session() {
    let dir = Dir::new("export");
    // Twice: the second time from the cache.
    for _ in 0..2 {
        let out = dir.run(&["ls"]);
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(out.status.success(), "{out:?}");
        assert!(text.starts_with("0a1b2c3d ") && text.contains("Plot the tide table"), "{text}");
    }
    let out = dir.run(&["export", "0a1b"]);
    assert!(out.status.success(), "{out:?}");
    let page = fs::read_to_string(dir.0.join("claude-plot-the-tide-table-0a1b2c3d.html")).unwrap();
    assert!(page.contains("data-theme=\"claude-web\"") && page.contains("Plot the tide table"));
}

#[test]
fn says_what_is_wrong() {
    let dir = Dir::new("wrong");
    assert_eq!(dir.run(&["--nonsense"]).status.code(), Some(2));
    assert_eq!(dir.run(&["export", "ffff"]).status.code(), Some(1));
    assert!(dir.run(&["--help"]).status.success());
}

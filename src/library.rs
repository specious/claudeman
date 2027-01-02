//! What the user can read and change: memory, instructions and configuration.
//! And what every other file in the Claude directories is for.

use std::fs;
use std::path::{Path, PathBuf};

use crate::paths::Env;
use crate::scan::Project;
use crate::util::mtime_ms;

#[derive(Clone, Debug)]
pub struct Item {
    pub group: String,
    pub name: String,
    pub path: PathBuf,
    /// A short tag: a memory's type, or what kind of setting this is.
    pub badge: String,
    pub about: String,
    pub mtime: i64,
}

fn item(group: &str, name: String, path: PathBuf, badge: &str) -> Option<Item> {
    let meta = fs::metadata(&path).ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(Item {
        group: group.to_string(),
        name,
        path,
        badge: badge.to_string(),
        about: String::new(),
        mtime: mtime_ms(&meta),
    })
}

/// Files under `dir`, a few levels deep, that satisfy `wanted`.
fn files_under(dir: &Path, depth: u8, wanted: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name != ".mcp.json" || name == "node_modules" {
            continue;
        }
        if path.is_dir() {
            if depth > 0 {
                out.extend(files_under(&path, depth - 1, wanted));
            }
        } else if wanted(&path) {
            out.push(path);
        }
    }
    out.sort();
    out
}

fn extension(path: &Path, any: &[&str]) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| any.contains(&e))
}

fn name_within(path: &Path, base: &Path) -> String {
    path.strip_prefix(base).unwrap_or(path).to_string_lossy().replace('\\', "/")
}

/// `name`, `description` and `type` from a Markdown file's front matter.
pub fn front_matter(path: &Path) -> (String, String) {
    let mut description = String::new();
    let mut kind = String::new();
    let Ok(text) = fs::read_to_string(path) else { return (description, kind) };
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return (description, kind);
    }
    for line in lines.take(40) {
        if line == "---" {
            break;
        }
        let Some((key, value)) = line.trim().split_once(':') else { continue };
        let value = value.trim().trim_matches(['"', '\'']).replace("\\\"", "\"");
        match key {
            "description" => description = value,
            "type" | "node_type" if !value.is_empty() && value != "memory" => kind = value,
            _ => {}
        }
    }
    (description, kind)
}

/// Drop what a worktree has only because it is checked out there: a file that
/// is the same in the repository it belongs to, which is listed.
fn without_copies(found: &mut Vec<Item>, project: &Project, cwd: &Path, projects: &[Project]) {
    let Some(worktree) = &project.worktree else { return };
    let repo = projects.iter().find(|p| p.name == worktree.repo).and_then(|p| p.cwd.as_deref());
    let Some(repo) = repo.map(Path::new) else { return };
    found.retain(|item| {
        let Ok(rest) = item.path.strip_prefix(cwd) else { return true };
        fs::read(repo.join(rest)).ok().is_none_or(|theirs| fs::read(&item.path).ok() != Some(theirs))
    });
}

pub fn memory(env: &Env, projects: &[Project]) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    for dir in &env.claude_dirs {
        let global = "everywhere";
        out.extend(item(global, "CLAUDE.md".into(), dir.join("CLAUDE.md"), "instructions"));
        for path in files_under(&dir.join("rules"), 3, &|p| extension(p, &["md"])) {
            out.extend(item(global, name_within(&path, dir), path, "rule"));
        }
        for path in files_under(&dir.join("agent-memory"), 3, &|p| extension(p, &["md"])) {
            out.extend(item("subagents", name_within(&path, &dir.join("agent-memory")), path, "agent"));
        }
    }
    let mut ordered: Vec<&Project> = projects.iter().collect();
    ordered.sort_by(|a, b| a.label.cmp(&b.label));
    for project in ordered {
        let group = project.label.clone();
        if let Some(cwd) = project.cwd.as_ref().filter(|_| !project.gone).map(PathBuf::from) {
            // Instructions live with the code; the home directory's are listed above.
            if cwd != env.home {
                let mut found = Vec::new();
                for file in ["CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md"] {
                    found.extend(item(&group, file.into(), cwd.join(file), "instructions"));
                }
                for path in files_under(&cwd.join(".claude/rules"), 3, &|p| extension(p, &["md"])) {
                    found.extend(item(&group, name_within(&path, &cwd), path, "rule"));
                }
                without_copies(&mut found, project, &cwd, projects);
                out.append(&mut found);
            }
        }
        let memory = project.dir.join("memory");
        let mut files = files_under(&memory, 2, &|p| extension(p, &["md"]));
        // The index first.
        files.sort_by_key(|p| (p.file_name().is_none_or(|n| n != "MEMORY.md"), p.clone()));
        for path in files {
            let name = name_within(&path, &memory);
            let (about, kind) = front_matter(&path);
            let badge = if name == "MEMORY.md" { "index".to_string() } else { kind };
            if let Some(mut found) = item(&group, name, path, &badge) {
                found.about = about;
                out.push(found);
            }
        }
    }
    out
}

pub fn config(env: &Env, projects: &[Project]) -> Vec<Item> {
    let mut out: Vec<Item> = Vec::new();
    let text = |p: &Path| extension(p, &["md", "json", "js", "ts", "sh", "toml", "yaml", "yml", "py", "mjs"]);
    let scope = |out: &mut Vec<Item>, group: &str, dir: &Path, base: &Path| {
        for (file, badge) in [
            ("settings.json", "settings"),
            ("settings.local.json", "settings"),
            ("keybindings.json", "keys"),
            (".mcp.json", "mcp"),
        ] {
            out.extend(item(group, name_within(&dir.join(file), base), dir.join(file), badge));
        }
        for (sub, badge, depth) in [
            ("commands", "command", 3),
            ("agents", "agent", 3),
            ("skills", "skill", 2),
            ("hooks", "hook", 2),
            ("output-styles", "style", 1),
            ("themes", "theme", 1),
            ("workflows", "workflow", 1),
        ] {
            // A skill is its SKILL.md; the files it ships with are under Files.
            let wanted = |p: &Path| {
                if sub == "skills" { p.file_name().is_some_and(|n| n == "SKILL.md") } else { text(p) }
            };
            let depth = if sub == "skills" { 4 } else { depth };
            for path in files_under(&dir.join(sub), depth, &wanted) {
                let name = if sub == "skills" {
                    path.parent().and_then(Path::file_name).map(|n| format!("skills/{}", n.to_string_lossy()))
                } else {
                    None
                };
                let name = name.unwrap_or_else(|| name_within(&path, base));
                let (about, _) = front_matter(&path);
                if let Some(mut found) = item(group, name, path, badge) {
                    found.about = about;
                    out.push(found);
                }
            }
        }
    };

    for dir in &env.claude_dirs {
        scope(&mut out, "user", dir, dir);
        if dir == env.claude_dir() {
            out.extend(item("user", ".claude.json".into(), env.claude_json.clone(), "state"));
        }
        for path in files_under(&dir.join("plans"), 1, &|p| extension(p, &["md"])) {
            out.extend(item("plans", name_within(&path, &dir.join("plans")), path, "plan"));
        }
        for file in ["known_marketplaces.json", "installed_plugins.json", "config.json"] {
            out.extend(item("plugins", file.into(), dir.join("plugins").join(file), "plugins"));
        }
    }
    if !env.isolated {
        for root in env.roots().iter().filter(|r| r.label == "managed") {
            for path in files_under(&root.path, 2, &|p| extension(p, &["json", "md"])) {
                out.extend(item("managed", name_within(&path, &root.path), path, "managed"));
            }
        }
    }
    let mut ordered: Vec<&Project> = projects.iter().collect();
    ordered.sort_by(|a, b| a.label.cmp(&b.label));
    for project in ordered {
        let Some(cwd) = project.cwd.as_ref().filter(|_| !project.gone).map(PathBuf::from) else { continue };
        if cwd == env.home {
            continue;
        }
        let group = project.label.clone();
        let mut found = Vec::new();
        scope(&mut found, &group, &cwd.join(".claude"), &cwd);
        found.extend(item(&group, ".mcp.json".into(), cwd.join(".mcp.json"), "mcp"));
        without_copies(&mut found, project, &cwd, projects);
        out.append(&mut found);
    }
    out
}

/// What an entry of a Claude directory is for, and whether losing it matters.
pub fn describe(env: &Env, path: &Path) -> Option<(&'static str, &'static str)> {
    if path == env.claude_json {
        return Some(("keep", "Global state: account, per-project trust, MCP servers, UI counters."));
    }
    let rest = env.claude_dirs.iter().find_map(|d| path.strip_prefix(d).ok())?;
    let parts: Vec<String> = rest.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    let name = parts.last()?.as_str();
    if parts.first().is_some_and(|p| p == "projects") {
        return Some(match parts.len() {
            1 => ("data", "Session transcripts and auto memory, one folder per working directory."),
            2 => ("data", "Everything recorded for one working directory."),
            _ if name == "memory" => ("yours", "Auto memory Claude keeps for this project. Safe to edit."),
            _ if parts[2] == "memory" => ("yours", "An auto memory file. Safe to edit."),
            _ if name == "subagents" => ("data", "Transcripts of the subagents a session started."),
            _ if name == "tool-results" => ("data", "Outputs too long to keep inline in the transcript."),
            3 if name.ends_with(".jsonl") => ("data", "A session transcript, one JSON record per line."),
            _ => ("data", "Filed with a session."),
        });
    }
    if parts.len() > 1 {
        return None;
    }
    Some(match name {
        "CLAUDE.md" => ("yours", "Your instructions, loaded in every session."),
        "settings.json" => ("yours", "Your settings: model, permissions, hooks, environment."),
        "keybindings.json" => ("yours", "Custom keyboard shortcuts."),
        "commands" => ("yours", "Custom slash commands."),
        "agents" => ("yours", "Subagent definitions."),
        "agent-memory" => ("yours", "Memory kept by subagents."),
        "skills" => ("yours", "Skills, your own and those synced from claude.ai."),
        "rules" => ("yours", "Rule files, optionally limited to some paths."),
        "hooks" => ("yours", "Hook scripts."),
        "output-styles" => ("yours", "Output styles."),
        "themes" => ("yours", "Custom colour themes."),
        "workflows" => ("yours", "Saved workflows."),
        "plans" => ("yours", "Plan mode documents. Swept after the retention period."),
        ".credentials.json" => ("secret", "Your login tokens."),
        "plugins" => ("keep", "Installed plugins and marketplaces, managed by `claude plugin`."),
        "jobs" | "daemon" => ("keep", "State of background sessions."),
        "history.jsonl" => ("data", "Every prompt you have typed, for up-arrow and Ctrl+R."),
        "file-history" => ("data", "Copies of files from before Claude edited them, for rewind."),
        "session-env" => ("data", "Environment saved per session by hooks."),
        "tasks" => ("data", "Task lists."),
        "todos" => ("legacy", "Task lists of older releases."),
        "uploads" => ("data", "Files attached from the web or mobile app."),
        "paste-cache" => ("data", "Large pastes."),
        "image-cache" => ("legacy", "Pasted images, in older releases."),
        "dev-mods" => ("data", "Mods Claude wrote during a session."),
        "usage-data" => ("cache", "The /insights report and its data."),
        "stats-cache.json" => ("cache", "Totals shown by /usage."),
        "cache" => ("cache", "Changelog and model catalogue. Fetched again when missing."),
        "debug" => ("cache", "Debug logs, one per session."),
        "shell-snapshots" => ("cache", "Your shell's functions and aliases, captured for the Bash tool."),
        "backups" => ("cache", "Earlier copies of .claude.json."),
        "statsig" => ("legacy", "Feature flag cache of older releases."),
        "telemetry" => ("cache", "Events waiting to be sent."),
        "logs" => ("legacy", "Logs of older releases."),
        "sessions" => ("keep", "One small file for each running session."),
        "state" => ("cache", "Small flags Claude Code keeps between runs."),
        "remote-settings.json" | "remote-settings.json.synced-at" => ("cache", "Settings pushed by your organization."),
        "policy-limits.json" | "policy-limits.json.stamp.json" | "policy-limits.json.signature.json" => {
            ("cache", "Cached organization policy.")
        }
        "feedback-bundles" | "feedback" => ("data", "Feedback not yet sent."),
        "seed-admin" => ("cache", "Scratch repositories for cloud uploads."),
        "child-logs" => ("cache", "Logs from remote control."),
        "projects" => ("data", "Session transcripts and auto memory."),
        "rm-guard" => ("cache", "A guard Claude Code puts in front of `rm`."),
        ".last-cleanup" => ("cache", "When old files were last swept."),
        "cc-plugin-buddy" => ("cache", "State of the companion plugin."),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_front_matter() {
        let path = std::env::temp_dir().join(format!("cm-fm-{}.md", std::process::id()));
        fs::write(
            &path,
            "---\nname: a\ndescription: \"What it is\"\nmetadata:\n  node_type: memory\n  type: feedback\n---\nbody",
        )
        .unwrap();
        assert_eq!(front_matter(&path), ("What it is".into(), "feedback".into()));
        fs::remove_file(path).unwrap();
    }
}

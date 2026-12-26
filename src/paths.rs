//! Where Claude Code keeps things on each system, and where we keep ours.

use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Root {
    pub label: &'static str,
    pub path: PathBuf,
    pub about: &'static str,
}

#[derive(Clone, Debug)]
pub struct Env {
    pub home: PathBuf,
    /// Configuration directories holding sessions, the main one first.
    pub claude_dirs: Vec<PathBuf>,
    pub claude_json: PathBuf,
    /// Set by `--dir`: look at that directory and nothing else on the system.
    pub isolated: bool,
    pub app_config: PathBuf,
    pub app_cache: PathBuf,
    pub app_data: PathBuf,
}

fn var_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

impl Env {
    pub fn detect(dir: Option<PathBuf>) -> Result<Env, String> {
        let home = std::env::home_dir().ok_or("cannot find your home directory")?;
        let configured = var_path("CLAUDE_CONFIG_DIR");
        let isolated = dir.is_some();

        let mut claude_dirs = Vec::new();
        let claude_json;
        if let Some(dir) = dir.or(configured) {
            if !dir.is_dir() {
                return Err(format!("{} is not a directory", dir.display()));
            }
            claude_json = dir.join(".claude.json");
            claude_dirs.push(dir);
        } else {
            claude_dirs.push(home.join(".claude"));
            // Some releases on Linux used the XDG directory.
            let xdg = var_path("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config")).join("claude");
            if xdg.join("projects").is_dir() {
                claude_dirs.push(xdg);
            }
            claude_json = home.join(".claude.json");
        }

        let (app_config, app_cache, app_data) = if let Some(base) = var_path("CLAUDEMAN_HOME") {
            (base.join("config"), base.join("cache"), base.join("data"))
        } else if cfg!(windows) {
            let roaming = var_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
            let local = var_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
            (roaming.join("claudeman"), local.join("claudeman/cache"), local.join("claudeman"))
        } else {
            let xdg =
                |var: &str, fallback: &str| var_path(var).unwrap_or_else(|| home.join(fallback)).join("claudeman");
            (xdg("XDG_CONFIG_HOME", ".config"), xdg("XDG_CACHE_HOME", ".cache"), xdg("XDG_DATA_HOME", ".local/share"))
        };

        Ok(Env { home, claude_dirs, claude_json, isolated, app_config, app_cache, app_data })
    }

    pub fn claude_dir(&self) -> &Path {
        &self.claude_dirs[0]
    }

    /// Every place on this system that Claude is known to write to.
    pub fn roots(&self) -> Vec<Root> {
        fn add(roots: &mut Vec<Root>, label: &'static str, path: PathBuf, about: &'static str) {
            if path.exists() && !roots.iter().any(|r| r.path == path) {
                roots.push(Root { label, path, about });
            }
        }
        let mut roots = Vec::new();
        for dir in &self.claude_dirs {
            add(
                &mut roots,
                "config",
                dir.clone(),
                "Claude Code's configuration directory: settings, sessions, memory, plugins.",
            );
        }
        add(
            &mut roots,
            "state",
            self.claude_json.clone(),
            "Global state: account, per-project trust and history, MCP servers, UI counters. Claude Code rewrites it often.",
        );
        if self.isolated {
            return roots;
        }

        let home = &self.home;
        let cache_home = var_path("XDG_CACHE_HOME").unwrap_or_else(|| home.join(".cache"));
        let local = var_path("LOCALAPPDATA").unwrap_or_else(|| home.join("AppData/Local"));
        let cli_cache = if cfg!(target_os = "macos") {
            home.join("Library/Caches/claude-cli-nodejs")
        } else if cfg!(windows) {
            local.join("claude-cli-nodejs")
        } else {
            cache_home.join("claude-cli-nodejs")
        };
        add(&mut roots, "mcp logs", cli_cache, "Per-project logs of MCP servers and errors.");
        add(
            &mut roots,
            "install",
            home.join(".local/share/claude"),
            "Native installer: downloaded Claude Code versions.",
        );
        add(&mut roots, "locks", home.join(".local/state/claude"), "Native installer state and version locks.");
        add(&mut roots, "downloads", cache_home.join("claude"), "Staging area for updates.");

        let managed = if cfg!(target_os = "macos") {
            PathBuf::from("/Library/Application Support/ClaudeCode")
        } else if cfg!(windows) {
            var_path("ProgramFiles").unwrap_or_else(|| "C:\\Program Files".into()).join("ClaudeCode")
        } else {
            PathBuf::from("/etc/claude-code")
        };
        add(&mut roots, "managed", managed, "Settings an administrator enforces on this machine.");

        add(&mut roots, "scratch", scratch_dir(), "Temporary files of running and recent sessions.");

        if cfg!(target_os = "macos") {
            add(
                &mut roots,
                "desktop app",
                home.join("Library/Application Support/Claude"),
                "The Claude desktop app's data.",
            );
            add(&mut roots, "desktop logs", home.join("Library/Logs/Claude"), "The Claude desktop app's logs.");
        } else if cfg!(windows) {
            let roaming = var_path("APPDATA").unwrap_or_else(|| home.join("AppData/Roaming"));
            add(&mut roots, "desktop app", roaming.join("Claude"), "The Claude desktop app's data.");
        } else {
            add(&mut roots, "desktop app", home.join(".config/Claude"), "The Claude desktop app's data.");
        }

        // Inside WSL, a Claude Code installed on Windows keeps its own directory.
        if is_wsl()
            && let Ok(users) = std::fs::read_dir("/mnt/c/Users")
        {
            for user in users.flatten() {
                add(
                    &mut roots,
                    "windows",
                    user.path().join(".claude"),
                    "Claude Code's directory on the Windows side of WSL.",
                );
            }
        }
        roots
    }
}

pub fn is_wsl() -> bool {
    cfg!(target_os = "linux")
        && std::fs::read_to_string("/proc/version").is_ok_and(|v| v.to_lowercase().contains("microsoft"))
}

fn scratch_dir() -> PathBuf {
    let base = var_path("CLAUDE_CODE_TMPDIR");
    #[cfg(unix)]
    {
        let uid = unsafe { libc::getuid() };
        let base = base
            .unwrap_or_else(|| if cfg!(target_os = "macos") { "/private/tmp".into() } else { std::env::temp_dir() });
        base.join(format!("claude-{uid}"))
    }
    #[cfg(not(unix))]
    {
        base.unwrap_or_else(std::env::temp_dir).join("claude")
    }
}

/// The folder name Claude Code derives from a working directory. It replaces
/// each UTF-16 unit that is not an ASCII letter or digit, as JavaScript does.
pub fn encode_project(cwd: &str) -> String {
    cwd.encode_utf16().map(|u| char::from_u32(u.into()).filter(char::is_ascii_alphanumeric).unwrap_or('-')).collect()
}

/// The working directory a folder name stands for, found by walking the disk:
/// the encoding maps `/`, `.`, `_` and `-` alike to `-`.
pub fn decode_project(name: &str) -> Option<PathBuf> {
    fn walk(dir: &Path, rest: &str, budget: &mut u32) -> Option<PathBuf> {
        if rest.is_empty() {
            return Some(dir.to_path_buf());
        }
        let rest = rest.strip_prefix('-')?;
        for entry in std::fs::read_dir(dir).ok()?.flatten() {
            *budget = budget.checked_sub(1)?;
            let encoded = encode_project(&entry.file_name().to_string_lossy());
            if let Some(after) = rest.strip_prefix(encoded.as_str())
                && (after.is_empty() || after.starts_with('-'))
                && entry.path().is_dir()
                && let Some(found) = walk(&entry.path(), after, budget)
            {
                return Some(found);
            }
        }
        None
    }
    let mut budget = 4000;
    if cfg!(windows) {
        // "C--Users-ada-code" is C:\Users\ada\code.
        let (drive, rest) = name.split_once('-')?;
        walk(Path::new(&format!("{drive}:\\")), rest, &mut budget)
    } else {
        walk(Path::new("/"), name, &mut budget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_like_claude_code() {
        assert_eq!(encode_project("/Users/ada/code/web/api-server"), "-Users-ada-code-web-api-server");
        assert_eq!(encode_project("C:\\Users\\ada\\.x"), "C--Users-ada--x");
        assert_eq!(encode_project("/é/🦀"), "-----");
    }

    #[test]
    fn decodes_by_looking_at_the_disk() {
        // Not under the temp directory: on Windows its path can hold shortened
        // names, which no listing of the disk will match.
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("target").join(format!("cm-dec-{}", std::process::id()));
        let deep = base.join("a-b").join("c.d");
        std::fs::create_dir_all(&deep).unwrap();
        let name = encode_project(&deep.to_string_lossy());
        assert_eq!(decode_project(&name), Some(deep));
        std::fs::remove_dir_all(base).unwrap();
    }
}

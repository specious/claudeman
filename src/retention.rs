//! Claude Code's own cleanup: how long it keeps a session, and turning it off.
//!
//! It deletes transcripts, and much filed with them, once they are older than
//! `cleanupPeriodDays`, 30 unless set. There is no value for never: 0 is
//! refused, so turning it off means setting a very long period. How age is
//! measured is not documented; what it has deleted agrees with the last write.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::paths::Env;
use crate::util;

const DEFAULT: u64 = 30;
/// What `turn_off` sets: a century.
pub const OFF: u64 = 36_500;
/// A period this long is as good as none.
const FOREVER: u64 = 3650;
const DAY: i64 = 86_400_000;
const KEY: &str = "cleanupPeriodDays";

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    Default,
    Settings,
    Managed,
}

#[derive(Clone, Debug)]
pub struct Retention {
    /// None while cleanup is paused because the setting cannot be read.
    pub days: Option<u64>,
    /// The most days a desktop app's session is kept; 0 for no limit.
    desktop: u64,
    pub source: Source,
}

impl Default for Retention {
    fn default() -> Retention {
        Retention { days: Some(DEFAULT), desktop: 0, source: Source::Default }
    }
}

fn read_json(path: &Path) -> Option<Result<Value, ()>> {
    let bytes = fs::read(path).ok()?;
    Some(serde_json::from_slice::<Value>(&bytes).map_err(|_| ()))
}

/// Settings an organization enforces, which the user's own do not override.
fn managed(env: &Env) -> Vec<PathBuf> {
    let mut files = vec![env.claude_dir().join("remote-settings.json")];
    files.extend(env.roots().iter().filter(|r| r.label == "managed").map(|r| r.path.join("managed-settings.json")));
    files
}

impl Retention {
    pub fn read(env: &Env) -> Retention {
        let mut found = Retention::default();
        let user = env.claude_dir().join("settings.json");
        let files = std::iter::once((user, Source::Settings))
            .chain(managed(env).into_iter().map(|path| (path, Source::Managed)));
        // Later ones win.
        for (path, source) in files {
            match read_json(&path) {
                Some(Ok(value)) => {
                    if let Some(days) = value.get(KEY) {
                        found.days = days.as_u64().filter(|&d| d > 0);
                        found.source = source;
                    }
                    if let Some(days) = value["desktopSessionCleanupPeriodDays"].as_u64() {
                        found.desktop = days;
                    }
                }
                // Claude Code holds its cleanup back while settings do not parse.
                Some(Err(())) => {
                    found.days = None;
                    found.source = source;
                }
                None => {}
            }
        }
        found
    }

    /// Whether nothing is due to be deleted for years, if ever.
    pub fn off(&self) -> bool {
        self.days.is_none_or(|d| d >= FOREVER)
    }

    /// The days until Claude Code may delete a session last written at `mtime`,
    /// if it will within the foreseeable.
    pub fn days_left(&self, mtime: i64, desktop: bool, now: i64) -> Option<i64> {
        let mut days = self.days?;
        if desktop {
            if self.desktop == 0 {
                return None;
            }
            days = days.max(self.desktop);
        }
        let ends = mtime.saturating_add((days as i64).saturating_mul(DAY));
        (days < FOREVER).then_some((ends - now).max(0) / DAY)
    }
}

/// The projects whose own settings say how long sessions are kept. Running
/// `claude` in one of them cleans up every project by its period.
pub fn own_periods<'a>(cwds: impl Iterator<Item = (&'a str, &'a str)>) -> Vec<(String, u64)> {
    cwds.filter_map(|(label, cwd)| {
        let days = ["settings.json", "settings.local.json"]
            .iter()
            .filter_map(|file| read_json(&Path::new(cwd).join(".claude").join(file))?.ok()?[KEY].as_u64())
            .next_back()?;
        Some((label.to_string(), days))
    })
    .collect()
}

/// Set the period in the user's settings so long that nothing is deleted.
pub fn turn_off(env: &Env) -> Result<PathBuf, String> {
    if Retention::read(env).source == Source::Managed {
        return Err("your organization's settings decide this".into());
    }
    let path = env.claude_dir().join("settings.json");
    // Written where it lives, so that a link to a file elsewhere stays a link.
    let target = fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
    let mut settings = match fs::read(&target) {
        Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
            .map_err(|_| "settings.json does not parse; open it with e".to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Value::Object(Default::default()),
        Err(e) => return Err(e.to_string()),
    };
    let Some(map) = settings.as_object_mut() else { return Err("settings.json is not an object".into()) };
    map.insert(KEY.into(), OFF.into());
    let text = serde_json::to_string_pretty(&settings).map_err(|e| e.to_string())? + "\n";
    util::rewrite(&target, text.as_bytes()).map_err(|e| format!("{}: {e}", target.display()))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_period_and_turns_it_off() {
        let base = std::env::temp_dir().join(format!("cm-ret-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let env = Env::detect(Some(base.clone())).unwrap();
        let now = 100 * DAY;

        let unset = Retention::read(&env);
        assert_eq!((unset.days, unset.source), (Some(30), Source::Default));
        assert_eq!(unset.days_left(now - 28 * DAY, false, now), Some(2));
        assert_eq!(unset.days_left(now - 40 * DAY, false, now), Some(0));
        assert_eq!(unset.days_left(now - 40 * DAY, true, now), None, "desktop sessions are passed over");

        fs::write(base.join("settings.json"), "{\n  \"model\": \"x\",\n  \"env\": {\"B\": \"2\", \"A\": \"1\"}\n}\n")
            .unwrap();
        turn_off(&env).unwrap();
        let text = fs::read_to_string(base.join("settings.json")).unwrap();
        // What was there stays, in the order it was in.
        assert!(text.find("\"model\"") < text.find("\"env\"") && text.find("\"B\"") < text.find("\"A\""), "{text}");
        let off = Retention::read(&env);
        assert_eq!(off.days, Some(OFF));
        assert!(off.off() && off.days_left(0, false, now).is_none());

        // Settings that do not parse are left alone.
        fs::write(base.join("settings.json"), "{ // mine\n}").unwrap();
        assert!(Retention::read(&env).days.is_none());
        assert!(turn_off(&env).is_err());
        assert_eq!(fs::read_to_string(base.join("settings.json")).unwrap(), "{ // mine\n}");
        fs::remove_dir_all(base).unwrap();
    }
}

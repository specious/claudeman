//! Keep credentials off the screen and out of shared files.

use std::borrow::Cow;
use std::path::Path;
use std::sync::LazyLock;

use regex::{Captures, Regex};
use serde_json::Value;

pub const MARK: &str = "[redacted]";

static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\bsk-ant-[A-Za-z0-9_\-]{20,}",
        // Only where a word starts: "task-…" and "disk-…" are not keys.
        r"|\bsk-(?:proj-)?[A-Za-z0-9_\-]{32,}",
        r"|gh[pousr]_[A-Za-z0-9]{30,}",
        r"|github_pat_[A-Za-z0-9_]{40,}",
        r"|glpat-[A-Za-z0-9_\-]{20,}",
        r"|\bAKIA[0-9A-Z]{16}\b",
        r"|AIza[0-9A-Za-z_\-]{35}",
        r"|xox[abprs]-[A-Za-z0-9\-]{10,}",
        r"|\beyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]{10,}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----[\s\S]*?(?:-----END [A-Z ]*PRIVATE KEY-----|\z)",
    ))
    .unwrap()
});

static BEARER: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)\b(bearer\s+|basic\s+)([A-Za-z0-9._~+/=\-]{16,})").unwrap());

static URL_PASSWORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(://[^\s/:@"']+:)([^\s/@"']{3,})@"#).unwrap());

static ASSIGNMENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r#"(?i)((?:api[_\-]?key|secret|token|passw(?:or)?d|private[_\-]?key|access[_\-]?key)[A-Za-z0-9_\-]*["']?\s*[:=]\s*["']?)([A-Za-z0-9_\-+/=.]{12,})"#,
    )
    .unwrap()
});

/// A value that looks generated: letters and digits mixed, not a path or call.
fn looks_random(value: &str) -> bool {
    value.len() >= 12
        && value.chars().any(|c| c.is_ascii_digit())
        && value.chars().any(|c| c.is_ascii_alphabetic())
        && value.matches('.').count() < 2
        && !value.starts_with('/')
}

pub fn redact(text: &str) -> Cow<'_, str> {
    let mut out = Cow::Borrowed(text);
    let apply = |regex: &Regex, replace: fn(&Captures) -> String, out: &mut Cow<str>| {
        if let Cow::Owned(changed) = regex.replace_all(out, replace) {
            *out = Cow::Owned(changed);
        }
    };
    apply(&TOKENS, |_| MARK.into(), &mut out);
    apply(&BEARER, |c| format!("{}{MARK}", &c[1]), &mut out);
    apply(&URL_PASSWORD, |c| format!("{}{MARK}@", &c[1]), &mut out);
    apply(&ASSIGNMENT, |c| if looks_random(&c[2]) { format!("{}{MARK}", &c[1]) } else { c[0].to_string() }, &mut out);
    out
}

fn secret_key(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    ["token", "secret", "password", "apikey", "api_key", "authorization", "cookie", "credential", "privatekey"]
        .iter()
        .any(|word| key.contains(word))
}

/// Hide secret-looking values in a parsed JSON document, in place.
pub fn mask_json(value: &mut Value) {
    fn walk(value: &mut Value, hidden: bool) {
        match value {
            Value::Object(map) => {
                for (key, child) in map.iter_mut() {
                    walk(child, hidden || secret_key(key));
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| walk(v, hidden)),
            Value::String(s) => {
                if hidden && s.len() >= 8 {
                    *s = MARK.into();
                } else if let Cow::Owned(changed) = redact(s) {
                    *s = changed;
                }
            }
            _ => {}
        }
    }
    walk(value, false);
}

/// Files that are nothing but credentials.
pub fn is_secret_file(path: &Path) -> bool {
    let name = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let env_file = (name == ".env" || name.starts_with(".env."))
        && ![".example", ".sample", ".template"].iter().any(|s| name.ends_with(s));
    env_file
        || [".credentials.json", ".netrc", ".npmrc", ".pypirc", "id_rsa", "id_dsa", "id_ecdsa", "id_ed25519"]
            .contains(&name.as_str())
        || [".key", ".pem", ".p12", ".pfx"].iter().any(|s| name.ends_with(s))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_tokens_and_assignments() {
        let key = format!("sk-ant-api03-{}", "a1".repeat(30));
        assert_eq!(redact(&format!("x {key} y")), "x [redacted] y");
        assert_eq!(redact("Authorization: Bearer abcdefgh12345678"), "Authorization: Bearer [redacted]");
        assert_eq!(redact("postgres://me:hunter22@db/x"), "postgres://me:[redacted]@db/x");
        assert_eq!(redact(r#"API_KEY="q1w2e3r4t5y6u7i8""#), r#"API_KEY="[redacted]""#);
    }

    #[test]
    fn leaves_ordinary_code_alone() {
        for code in [
            "const token = getToken()",
            "password: self.password.clone()",
            "input_tokens: 123456",
            "a task-notification-handler-for-background-agents",
        ] {
            assert_eq!(redact(code), code);
        }
    }

    #[test]
    fn masks_json_by_key() {
        let mut v = serde_json::json!({"oauth": {"accessToken": "abcdefghij"}, "theme": "dark"});
        mask_json(&mut v);
        assert_eq!(v["oauth"]["accessToken"], MARK);
        assert_eq!(v["theme"], "dark");
    }
}

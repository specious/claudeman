//! A stored session as one self-contained HTML page, styled like obsession's.

use std::borrow::Cow;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Options as Markdown, Parser, Tag, TagEnd, html};

use crate::paths::encode_project;
use crate::secrets;
use crate::theme;
use crate::transcript::{self, Block, Change, Image, Kind, PromptKind, Tool, Transcript};
use crate::util;

const BASE_CSS: &str = include_str!("../assets/obsession.css");
const EXTRA_CSS: &str = include_str!("../assets/export.css");
const SCRIPT: &str = include_str!("../assets/export.js");

/// Lines of one tool result kept unless whole outputs are asked for.
const OUTPUT_LINES: usize = 400;

#[derive(Clone, Debug)]
pub struct Options {
    pub theme: String,
    pub thinking: bool,
    pub tools: bool,
    pub subagents: bool,
    pub images: bool,
    pub redact: bool,
    pub full_output: bool,
    pub home: Option<PathBuf>,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            theme: theme::DEFAULT.into(),
            thinking: true,
            tools: true,
            subagents: true,
            images: true,
            redact: true,
            full_output: false,
            home: None,
        }
    }
}

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// The ways the home directory's path gets written, what to put for each, and
/// whether `-` may follow as it does in the name of a project folder.
fn home_forms(home: &str) -> Vec<(String, &'static str, bool)> {
    let mut forms = vec![(home.to_string(), "~", false), (encode_project(home), "-~", true)];
    if let Some((drive, rest)) = home.split_once(":\\") {
        // In JSON, with forward slashes, and as Git Bash has it.
        forms.push((home.replace('\\', "\\\\"), "~", false));
        forms.push((home.replace('\\', "/"), "~", false));
        forms.push((format!("/{}/{}", drive.to_lowercase(), rest.replace('\\', "/")), "~", false));
    }
    forms
}

/// `with` in place of `path`, where `path` is not the start of a longer name.
fn replace_path(text: &str, path: &str, with: &str, dash_ends: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut done = 0;
    for (at, _) in text.match_indices(path) {
        let next = text[at + path.len()..].chars().next();
        if next.is_some_and(|c| c.is_alphanumeric() || c == '_' || (c == '-' && !dash_ends)) {
            continue;
        }
        out.push_str(&text[done..at]);
        out.push_str(with);
        done = at + path.len();
    }
    out.push_str(&text[done..]);
    out
}

struct Page<'a> {
    options: &'a Options,
    out: String,
    cwd: Option<String>,
    home: Vec<(String, &'static str, bool)>,
}

impl Page<'_> {
    /// Session text as it may leave this machine: no terminal escapes, and on
    /// request no credentials or home directory.
    fn clean(&self, text: &str) -> String {
        let mut text = util::sanitize(text);
        if self.options.redact {
            if let Cow::Owned(changed) = secrets::redact(&text) {
                text = changed;
            }
            for (path, with, dash_ends) in &self.home {
                if text.contains(path.as_str()) {
                    text = replace_path(&text, path, with, *dash_ends);
                }
            }
        }
        text
    }

    fn text(&self, text: &str) -> String {
        escape(&self.clean(text))
    }

    /// Markdown to HTML. Raw HTML in the source is shown, never interpreted.
    fn markdown(&self, source: &str) -> String {
        let source = self.clean(source);
        let flags = Markdown::ENABLE_TABLES | Markdown::ENABLE_STRIKETHROUGH | Markdown::ENABLE_TASKLISTS;
        let events = Parser::new_ext(&source, flags).map(|event| match event {
            Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
            Event::Start(Tag::Link { dest_url, .. }) => Event::Html(link(&dest_url).into()),
            Event::End(TagEnd::Link) => Event::Html("</a>".into()),
            // Nothing is fetched by an export, so an image stays a link.
            Event::Start(Tag::Image { dest_url, .. }) => Event::Html(format!("{}🖼 ", link(&dest_url)).into()),
            Event::End(TagEnd::Image) => Event::Html("</a>".into()),
            other => other,
        });
        let mut out = String::new();
        html::push_html(&mut out, events);
        out.replace("<table>", "<div class=\"table-wrap\"><table>").replace("</table>", "</table></div>")
    }

    /// Prompts were typed, not written as markdown: keep their lines, and set
    /// off only code.
    fn typed(&self, source: &str) -> String {
        let source = self.clean(source);
        let mut out = String::new();
        for (i, part) in source.split("```").enumerate() {
            if i % 2 == 1 {
                let code = part.split_once('\n').map_or(part, |(_, rest)| rest);
                out.push_str(&format!("<pre class=\"fenced-block\">{}</pre>", escape(code.trim_end())));
            } else if !part.trim().is_empty() {
                out.push_str("<span class=\"inline-prose\">");
                for (j, piece) in part.trim_matches('\n').split('`').enumerate() {
                    if j % 2 == 1 && !piece.contains('\n') {
                        out.push_str(&format!("<code>{}</code>", escape(piece)));
                    } else {
                        if j % 2 == 1 {
                            out.push('`');
                        }
                        out.push_str(&escape(piece));
                    }
                }
                out.push_str("</span>");
            }
        }
        out
    }

    fn images(&mut self, images: &[Image]) {
        if !self.options.images {
            if !images.is_empty() {
                self.out.push_str("<div class=\"tool-result-more\">[image left out]</div>");
            }
            return;
        }
        for image in images {
            let kind = matches!(image.media_type.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp");
            let data = image.data.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b));
            if kind && data {
                self.out.push_str(&format!(
                    "<img class=\"session-image\" alt=\"image\" src=\"data:{};base64,{}\">",
                    image.media_type, image.data
                ));
            }
        }
    }

    /// Printed output: short ones in the open, long ones folded.
    fn output(&mut self, label: Option<&str>, text: &str, error: bool) {
        let text = self.clean(text.trim_end());
        if text.is_empty() {
            return;
        }
        let total = text.lines().count();
        let kept = if self.options.full_output { total } else { total.min(OUTPUT_LINES) };
        let body = text.lines().take(kept).collect::<Vec<_>>().join("\n");
        let class = if error { " error" } else { "" };
        let pre = format!("<pre class=\"tool-output{class}\">{}</pre>", escape(&body));
        let more = if total > kept {
            format!("<div class=\"tool-result-more\">… {} more lines</div>", total - kept)
        } else {
            String::new()
        };
        if total <= 6 && label.is_none() {
            self.out.push_str(&format!("<div class=\"tool-result\">{pre}</div>"));
            return;
        }
        let label = match label {
            Some(l) => escape(l),
            None => format!("{} <span class=\"dim\">({total} lines)</span>", escape(&util::one_line(&text, 90))),
        };
        self.out.push_str(&format!(
            "<details class=\"tool-result tool-fold{class}\"><summary>{label}</summary>{pre}{more}</details>"
        ));
    }

    /// Which diff lines belong to a private key. A key spans lines, which the
    /// patterns applied to one line at a time cannot see.
    fn key_lines(&self, tool: &Tool) -> Vec<bool> {
        let mut hidden = vec![false; tool.diff.len()];
        if !self.options.redact {
            return hidden;
        }
        let (mut inside, mut hunk) = (false, 0);
        for (i, line) in tool.diff.iter().enumerate() {
            if line.change == Change::Gap {
                hunk = i + 1;
                continue;
            }
            let marker = line.text.contains("PRIVATE KEY-----");
            if marker && line.text.contains("BEGIN") {
                inside = true;
            }
            hidden[i] = inside;
            if marker && line.text.contains("END ") {
                // The hunk began inside the key.
                if !inside {
                    hidden[hunk..=i].fill(true);
                }
                inside = false;
            }
        }
        hidden
    }

    fn diff(&mut self, tool: &Tool) {
        let long = tool.diff.len() > 60;
        if long {
            self.out.push_str(&format!(
                "<details class=\"tool-result tool-fold\"><summary>{} changed lines</summary>",
                tool.diff.len()
            ));
        }
        self.out.push_str("<div class=\"diff-block\"><div class=\"diff-inner\">");
        let limit = if self.options.full_output { usize::MAX } else { OUTPUT_LINES };
        let hidden = self.key_lines(tool);
        for (line, hidden) in tool.diff.iter().zip(hidden).take(limit) {
            let (class, sign) = match line.change {
                Change::Gap => {
                    self.out.push_str("<div class=\"diff-line gap\">⋯</div>");
                    continue;
                }
                Change::Added => ("added", '+'),
                Change::Removed => ("removed", '-'),
                Change::Context => ("context", ' '),
            };
            let number = line.number.map(|n| n.to_string()).unwrap_or_default();
            let text = if hidden { secrets::MARK.to_string() } else { self.text(&line.text) };
            self.out.push_str(&format!(
                "<div class=\"diff-line {class}\"><span class=\"diff-line-num\">{number}</span>\
                 <span class=\"diff-line-content\"><span class=\"diff-type-char\">{sign}</span>{text}</span></div>"
            ));
        }
        self.out.push_str("</div></div>");
        if tool.diff.len() > limit {
            self.out
                .push_str(&format!("<div class=\"tool-result-more\">… {} more lines</div>", tool.diff.len() - limit));
        }
        if long {
            self.out.push_str("</details>");
        }
    }

    fn tool(&mut self, tool: &Tool, depth: u8) {
        let relative = |s: &str| match &self.cwd {
            Some(cwd) if !cwd.is_empty() => s.replace(&format!("{cwd}/"), ""),
            _ => s.to_string(),
        };
        let summary = self.text(&relative(&tool.summary));
        let (added, removed) = tool.added_removed();
        let stat = if added + removed > 0 {
            format!(
                "<span class=\"diff-stat\"><span class=\"a\">+{added}</span> <span class=\"r\">−{removed}</span></span>"
            )
        } else {
            String::new()
        };
        self.out.push_str(&format!(
            "<div class=\"tool-header\"><span class=\"tool-name\">{}</span><span class=\"tool-args\">({summary})</span>{stat}</div>",
            self.text(&tool.name)
        ));

        // Reading or writing a credential file shows the whole of it.
        let file = tool.input["file_path"].as_str().or_else(|| tool.input["notebook_path"].as_str());
        if self.options.redact && file.is_some_and(|f| secrets::is_secret_file(Path::new(f))) {
            self.out.push_str("<div class=\"tool-result-more\">contents of a credential file left out</div>");
            return;
        }

        // What was asked, where the header cannot hold it.
        let input = match tool.name.as_str() {
            "Bash" | "PowerShell" => {
                tool.input["command"].as_str().filter(|c| c.contains('\n') || c.len() > 120).map(str::to_string)
            }
            "Read" | "Write" | "Edit" | "MultiEdit" | "Glob" | "Grep" => None,
            "Agent" | "Task" => tool.input["prompt"].as_str().map(str::to_string),
            _ => serde_json::to_string_pretty(&tool.input).ok().filter(|s| s.len() > 2),
        };
        if let Some(input) = input {
            let input = self.text(&input);
            self.out.push_str(&format!(
                "<details class=\"tool-result tool-fold\"><summary>input</summary><pre class=\"tool-input\">{input}</pre></details>"
            ));
        }

        if !tool.diff.is_empty() {
            self.diff(tool);
        } else {
            let output = if self.options.full_output { tool.whole_output() } else { tool.output.clone() };
            if let Some(output) = output {
                let label =
                    (tool.name == "Read" && !tool.is_error).then(|| format!("Read {} lines", output.lines().count()));
                self.output(label.as_deref(), &output, tool.is_error);
            }
        }
        self.images(&tool.images);

        if self.options.subagents
            && depth < 3
            && let Some(path) = &tool.agent
            && let Ok(agent) = transcript::load(path)
        {
            let calls = agent.blocks.iter().filter(|b| matches!(b.kind, Kind::Tool(_))).count();
            self.out.push_str(&format!(
                "<details class=\"subagent\"><summary>subagent transcript · {calls} tool calls</summary><div class=\"session\">"
            ));
            self.blocks(&agent.blocks, depth + 1);
            self.out.push_str("</div></details>");
        }
    }

    fn shown(&self, block: &Block) -> bool {
        match block.kind {
            Kind::Thinking { .. } => self.options.thinking,
            Kind::Tool(_) => self.options.tools,
            _ => true,
        }
    }

    fn assistant_block(&mut self, block: &Block, depth: u8) {
        let (class, icon) = match block.kind {
            Kind::Tool(_) => ("block-tool", "<span class=\"turn-icon tool-icon\">●</span>"),
            Kind::Thinking { .. } => ("block-thinking", ""),
            _ => ("block-text", "<span class=\"turn-icon\">●</span>"),
        };
        if let Kind::Thinking { text, ms } = &block.kind {
            let label = if *ms > 0 { format!("Thought for {}", util::duration(*ms)) } else { "Thinking".into() };
            let body = self.markdown(text);
            self.out.push_str(&format!(
                "<details class=\"assistant-block {class} turn-thinking\"><summary><span class=\"thinking-content\">✻ {label}</span></summary><div class=\"thinking-text md\">{body}</div></details>"
            ));
            return;
        }
        self.out.push_str(&format!(
            "<div class=\"assistant-block {class}\"><div class=\"turn-gutter\">{icon}</div><div class=\"turn-body\">"
        ));
        match &block.kind {
            Kind::Reply(text) => {
                let body = self.markdown(text);
                self.out.push_str(&format!("<div class=\"md\">{body}</div>"));
            }
            Kind::Tool(tool) => self.tool(tool, depth),
            _ => {}
        }
        self.out.push_str("</div></div>");
    }

    fn blocks(&mut self, blocks: &[Block], depth: u8) {
        let mut in_turn = false;
        for block in blocks.iter().filter(|b| self.shown(b)).collect::<Vec<_>>() {
            let assistant = matches!(block.kind, Kind::Reply(_) | Kind::Thinking { .. } | Kind::Tool(_));
            if assistant != in_turn {
                self.out.push_str(if assistant { "<div class=\"turn turn-assistant\">" } else { "</div>\n" });
                in_turn = assistant;
            }
            if assistant {
                self.assistant_block(block, depth);
                continue;
            }
            match &block.kind {
                Kind::Prompt { kind, text, images, output } => {
                    let (class, icon) = match kind {
                        PromptKind::Typed => ("prompt", "❯"),
                        PromptKind::Command => ("command", "❯"),
                        PromptKind::Shell => ("shell", "!"),
                    };
                    let body = self.typed(text);
                    self.out.push_str(&format!(
                        "<div class=\"turn turn-user turn-{class}\"><div class=\"turn-gutter\"><span class=\"turn-icon\">{icon}</span></div><div class=\"turn-body\"><div class=\"user-content\">{body}</div>"
                    ));
                    self.images(images);
                    if let Some(output) = output {
                        self.output(None, output, false);
                    }
                    self.out.push_str("</div></div>\n");
                }
                Kind::Notice { text, error } => {
                    let class = if *error { " error" } else { "" };
                    let text = self.text(text);
                    self.out.push_str(&format!(
                        "<div class=\"turn turn-notice{class}\"><div class=\"turn-gutter\"><span class=\"turn-icon\">∷</span></div><div class=\"turn-body\">{text}</div></div>\n"
                    ));
                }
                Kind::Recap(text) => {
                    let text = self.text(text);
                    self.out.push_str(&format!(
                        "<div class=\"turn turn-notice turn-recap\"><div class=\"turn-gutter\"><span class=\"turn-icon\">※</span></div><div class=\"turn-body\">{text}</div></div>\n"
                    ));
                }
                Kind::Worked(ms) => self.out.push_str(&format!(
                    "<div class=\"turn turn-thinking\"><div class=\"turn-gutter\"></div><div class=\"turn-body\"><span class=\"thinking-content\">✻ Worked for {}</span></div></div>\n",
                    util::duration(*ms)
                )),
                Kind::Summary(text) => {
                    let body = self.markdown(text);
                    self.out.push_str(&format!(
                        "<details class=\"summary-fold\"><summary>∷ summary of the conversation before compaction</summary><div class=\"md\">{body}</div></details>\n"
                    ));
                }
                Kind::Reply(_) | Kind::Thinking { .. } | Kind::Tool(_) => {}
            }
        }
        if in_turn {
            self.out.push_str("</div>\n");
        }
    }

    fn header(&mut self, t: &Transcript, title: &str) {
        let m = &t.meta;
        let mut chips = String::new();
        for model in &m.models {
            chips.push_str(&format!("<span class=\"header-chip chip-model\">{}</span>", self.text(model)));
        }
        if let Some(effort) = &m.effort {
            chips.push_str(&format!("<span class=\"header-chip chip-version\">{} effort</span>", self.text(effort)));
        }
        if let Some(version) = &m.version {
            chips.push_str(&format!("<span class=\"header-chip chip-version\">v{}</span>", self.text(version)));
        }
        let mut identity = format!("<span class=\"header-identity-user\">{}</span>", self.text(title));
        if let Some(cwd) = &m.cwd {
            identity.push_str(&format!(
                "<span class=\"header-identity-sep\">·</span><span class=\"header-identity-project\">{}</span>",
                self.text(cwd)
            ));
        }
        let count = |f: fn(&Kind) -> bool| t.blocks.iter().filter(|b| f(&b.kind)).count();
        let mut facts = vec![
            format!("<b>{}</b> prompts", count(|k| matches!(k, Kind::Prompt { .. }))),
            format!("<b>{}</b> tool calls", count(|k| matches!(k, Kind::Tool(_)))),
            format!(
                "<b>{}</b> in · <b>{}</b> out tokens",
                util::count(m.usage.input + m.usage.cache_read + m.usage.cache_write),
                util::count(m.usage.output)
            ),
        ];
        if let Some(cost) = m.cost {
            facts.push(format!("<b>${cost:.2}</b>"));
        }
        if m.started > 0 {
            facts.push(format!("{} → {}", util::date_time(m.started), util::date_time(m.ended)));
        }
        if let Some(branch) = &m.branch {
            facts.push(format!("⎇ {}", self.text(branch)));
        }
        let facts: String = facts.iter().map(|f| format!("<span>{f}</span>")).collect();
        self.out.push_str(&format!(
            "<div class=\"block-header-meta\"><div class=\"header-brand-row\"><span class=\"header-brand-mark\">◆</span>\
             <span class=\"header-brand-name\">claude session</span><div class=\"header-chips\">{chips}</div></div>\
             <div class=\"header-identity-row\">{identity}</div><div class=\"header-facts\">{facts}</div></div>\n"
        ));
    }
}

fn link(url: &str) -> String {
    let lower = url.trim().to_ascii_lowercase();
    if ["http://", "https://", "mailto:"].iter().any(|s| lower.starts_with(s)) {
        format!("<a href=\"{}\" target=\"_blank\" rel=\"noopener noreferrer\">", escape(url))
    } else {
        format!("<a title=\"{}\">", escape(url))
    }
}

fn help_overlay() -> String {
    let rows = [
        ("Theme picker", "t"),
        ("Previous / next theme", "[ ]"),
        ("Next / previous prompt", "j k"),
        ("Expand / collapse everything", "e"),
        ("Show / hide thinking", "i"),
        ("Show / hide tool calls", "o"),
        ("Top / bottom", "g G"),
        ("This help", "?"),
    ];
    let rows: String = rows
        .iter()
        .map(|(what, keys)| {
            let keys: String = keys.split(' ').map(|k| format!("<kbd>{k}</kbd>")).collect();
            format!("<div class=\"kbd-row\"><span>{what}</span><span class=\"kbd-keys\">{keys}</span></div>")
        })
        .collect();
    format!(
        "<div class=\"kbd-overlay\" id=\"help-overlay\" hidden><div class=\"kbd-modal\"><div class=\"kbd-modal-header\">\
         <span class=\"kbd-modal-title\">Keyboard shortcuts</span><button class=\"kbd-close\">✕</button></div>{rows}</div></div>"
    )
}

/// What a session is called: its own title, else how it began.
pub fn title(t: &Transcript) -> Option<String> {
    t.meta.title.clone().or_else(|| {
        t.blocks.iter().find_map(|b| match &b.kind {
            Kind::Prompt { text, .. } => Some(util::one_line(text, 90)),
            _ => None,
        })
    })
}

pub fn render(t: &Transcript, options: &Options) -> String {
    let home = options.home.as_deref().and_then(Path::to_str).filter(|h| h.len() > 2);
    let home = home.map(home_forms).unwrap_or_default();
    let mut page = Page { options, out: String::new(), cwd: t.meta.cwd.clone(), home };
    let title = page.clean(&title(t).unwrap_or_else(|| "Claude session".into()));
    page.header(t, &title);
    page.blocks(&t.blocks, 0);
    let session = page.out;

    let themes = theme::all();
    let chosen = if themes.iter().any(|t| t.key == options.theme) { &options.theme } else { theme::DEFAULT };
    let theme_css: String = themes.iter().map(|t| t.css()).collect();
    let theme_buttons: String = themes
        .iter()
        .map(|t| {
            format!("<button class=\"theme-option\" data-theme=\"{}\">{}</button>", escape(&t.key), escape(&t.label))
        })
        .collect();
    let mut toggles = String::new();
    if options.thinking {
        toggles.push_str(
            "<button class=\"topbar-btn wide\" id=\"toggle-thinking\" aria-pressed=\"true\">thinking</button>",
        );
    }
    if options.tools {
        toggles.push_str("<button class=\"topbar-btn wide\" id=\"toggle-tools\" aria-pressed=\"true\">tools</button>");
    }

    // Only the script carrying this number may run, so nothing that slipped out
    // of the session text could.
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_i64(util::now_ms());
    let nonce = format!("{:016x}", hasher.finish());

    let mut html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\" data-theme=\"{chosen}\">\n<head>\n<meta charset=\"UTF-8\">\n\
         <meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; style-src 'unsafe-inline'; img-src data:; script-src 'nonce-{nonce}'; base-uri 'none'; form-action 'none'\">\n\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\n<meta name=\"generator\" content=\"claudeman {version}\">\n\
         <title>{title_html}</title>\n<style>\n{BASE_CSS}\n{theme_css}\n{EXTRA_CSS}</style>\n</head>\n<body>\n\
         <div class=\"topbar-x\"><div class=\"topbar-brand\"><b class=\"topbar-brand-name\">claude <span>session</span></b></div>\
         {toggles}<button class=\"topbar-btn wide\" id=\"toggle-folds\">expand</button>\
         <div class=\"theme-wrap\"><button class=\"topbar-btn\" id=\"theme-toggle\"><span>◑</span><span class=\"btn-label\">theme</span><span class=\"btn-arrow\">▾</span></button>\
         <div class=\"theme-menu\" id=\"theme-menu\">{theme_buttons}</div></div>\
         <button class=\"topbar-btn\" id=\"help-btn\">?</button></div>\n\
         <div class=\"session-wrap\"><div class=\"session\">\n",
        version = env!("CARGO_PKG_VERSION"),
        title_html = escape(&title),
    );
    // Added rather than formatted in: with images a session is large.
    html.push_str(&session);
    html.push_str(&format!(
        "<div class=\"obsession-footer\">exported with <a href=\"{repository}\" target=\"_blank\" \
         rel=\"noopener noreferrer\">claudeman</a> {version}</div>\n</div></div>\n{help}\n\
         <script nonce=\"{nonce}\">\n{SCRIPT}</script>\n</body>\n</html>\n",
        repository = env!("CARGO_PKG_REPOSITORY"),
        version = env!("CARGO_PKG_VERSION"),
        help = help_overlay(),
    ));
    html
}

/// A file name that says which session it is.
pub fn default_name(title: &str, id: &str) -> String {
    let mut slug = String::new();
    for c in title.chars() {
        if c.is_alphanumeric() {
            slug.extend(c.to_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
        if slug.chars().count() >= 48 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "session" } else { slug };
    format!("claude-{slug}-{}.html", id.get(..8).unwrap_or(id))
}

/// Write the page, readable by its owner alone until they choose otherwise.
pub fn export(session: &Path, out: &Path, options: &Options) -> std::io::Result<u64> {
    let t = transcript::load(session)?;
    let html = render(&t, options);
    util::write_private(out, html.as_bytes())?;
    Ok(html.len() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::tests::{assistant, user, write_session};
    use serde_json::json;

    #[test]
    fn session_text_cannot_become_markup() {
        let dir = std::env::temp_dir().join(format!("cm-ex-{}", std::process::id()));
        let key = format!("sk-ant-api03-{}", "a1".repeat(30));
        let evil = "<script>alert(1)</script> [x](javascript:alert(2)) ![p](https://evil.test/p.png) <img src=x onerror=alert(3)>";
        let path = write_session(
            &dir,
            "s",
            &[
                user("u1", None, &format!("{evil} {key}")),
                assistant("a1", "u1", json!({"type": "text", "text": format!("# Title\n\n{evil}")})),
            ],
        );
        let t = transcript::load(&path).unwrap();
        let html = render(&t, &Options { theme: "nord".into(), ..Options::default() });
        assert!(html.contains("data-theme=\"nord\""));
        assert!(html.contains("<h1>Title</h1>"));
        assert!(!html.contains("<script>alert"));
        assert!(!html.contains("href=\"javascript:"));
        assert!(!html.contains("<img src"));
        assert!(!html.contains(&key));
        assert!(!html.contains("type=\"file\""), "an export takes no files");
        assert!(html.contains("<a href=\"https://github.com/specious/claudeman\""), "the footer links home");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keys_in_diffs_and_credential_files_stay_home() {
        let dir = std::env::temp_dir().join(format!("cm-key-{}", std::process::id()));
        let body = "MIIEvQIBADANBgkqhkiG9w0BAQEFAASC";
        let pem = format!("-----BEGIN PRIVATE KEY-----\n{body}\n-----END PRIVATE KEY-----\nafter");
        let call = |id: &str, name: &str, file: &str| json!({"type": "tool_use", "id": id, "name": name, "input": {"file_path": file}});
        let result = |uuid: &str, parent: &str, id: &str, text: &str, extra: serde_json::Value| {
            json!({"type": "user", "uuid": uuid, "parentUuid": parent, "toolUseResult": extra,
                   "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": text}]}})
        };
        let path = write_session(
            &dir,
            "s",
            &[
                user("u1", None, "go"),
                assistant("a1", "u1", call("t1", "Write", "/w/p/config.yaml")),
                result("r1", "a1", "t1", "ok", json!({"type": "create", "content": pem})),
                assistant("a2", "r1", call("t2", "Read", "/w/p/.env")),
                result("r2", "a2", "t2", "DB_PASSWORD=correcthorsebattery", json!({})),
            ],
        );
        let t = transcript::load(&path).unwrap();
        let html = render(&t, &Options::default());
        assert!(!html.contains(body), "a key body in a diff");
        assert!(html.contains("after"));
        assert!(!html.contains("correcthorsebattery"), "the contents of .env");
        let kept = render(&t, &Options { redact: false, ..Options::default() });
        assert!(kept.contains(body) && kept.contains("correcthorsebattery"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_home_directory_goes_however_it_is_written() {
        let clean = |home: &str, text: &str| {
            home_forms(home).iter().fold(text.to_string(), |t, (path, with, dash)| replace_path(&t, path, with, *dash))
        };
        assert_eq!(
            clean("/home/ada", "/home/ada/x ~/.claude/projects/-home-ada-x /home/ada."),
            "~/x ~/.claude/projects/-~-x ~."
        );
        assert_eq!(clean("/home/ada", "/home/adam /home/ada-old"), "/home/adam /home/ada-old");
        assert_eq!(clean(r"C:\Users\ada", r"C:\Users\ada\a C:\\Users\\ada C:/Users/ada /c/Users/ada"), r"~\a ~ ~ ~");
    }

    #[test]
    fn names_the_file_after_the_session() {
        assert_eq!(default_name("Fix: the parser!", "abcdef012345"), "claude-fix-the-parser-abcdef01.html");
        assert_eq!(default_name("…", "x"), "claude-session-x.html");
    }
}

//! obsession's themes, as terminal colours and as CSS.

use std::sync::LazyLock;

use ratatui::style::Color;
use serde::Deserialize;

pub const DEFAULT: &str = "claude-web";

#[derive(Deserialize)]
pub struct Theme {
    pub key: String,
    pub label: String,
    pub vars: serde_json::Map<String, serde_json::Value>,
}

static THEMES: LazyLock<Vec<Theme>> =
    LazyLock::new(|| serde_json::from_str(include_str!("../assets/themes.json")).expect("assets/themes.json"));

pub fn all() -> &'static [Theme] {
    &THEMES
}

pub fn index_of(key: &str) -> usize {
    all().iter().position(|t| t.key == key).unwrap_or_else(|| all().iter().position(|t| t.key == DEFAULT).unwrap_or(0))
}

type Rgb = (u8, u8, u8);

/// `#rgb`, `#rrggbb` or `rgba(r, g, b, a)` laid over `under`.
fn parse(text: &str, under: Rgb) -> Rgb {
    if let Some(hex) = text.strip_prefix('#') {
        let long: String = if hex.len() == 3 { hex.chars().flat_map(|c| [c, c]).collect() } else { hex.into() };
        let n = u32::from_str_radix(&long, 16).unwrap_or(0);
        return ((n >> 16) as u8, (n >> 8) as u8, n as u8);
    }
    let parts: Vec<f32> = text
        .trim_start_matches("rgba(")
        .trim_end_matches(')')
        .split(',')
        .filter_map(|p| p.trim().parse().ok())
        .collect();
    let [r, g, b, a] = parts[..] else { return under };
    mix(under, (r as u8, g as u8, b as u8), a)
}

fn mix(under: Rgb, over: Rgb, amount: f32) -> Rgb {
    let channel = |u: u8, o: u8| (u as f32 + (o as f32 - u as f32) * amount).round() as u8;
    (channel(under.0, over.0), channel(under.1, over.1), channel(under.2, over.2))
}

impl Theme {
    pub fn css(&self) -> String {
        let vars: String =
            self.vars.iter().filter_map(|(name, value)| Some(format!("  {name}: {};\n", value.as_str()?))).collect();
        format!("[data-theme=\"{}\"] {{\n{vars}}}\n", self.key)
    }

    fn rgb(&self, name: &str, under: Rgb) -> Rgb {
        self.vars.get(name).and_then(|v| v.as_str()).map_or(under, |v| parse(v, under))
    }
}

/// The colours the interface draws with.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub header: Color,
    pub code_bg: Color,
    pub cursor_bg: Color,
    pub border: Color,
    pub fg: Color,
    pub dim: Color,
    pub faint: Color,
    pub accent: Color,
    pub accent2: Color,
    pub accent3: Color,
    pub thinking: Color,
    pub added: Color,
    pub added_bg: Color,
    pub removed: Color,
    pub removed_bg: Color,
    /// From nothing to busiest, for the activity calendar.
    pub heat: [Color; 5],
}

impl Palette {
    pub fn new(theme: &Theme, truecolor: bool) -> Palette {
        let bg = theme.rgb("--bg", (0, 0, 0));
        let get = |name| theme.rgb(name, bg);
        let fg = get("--fg");
        let fg2 = get("--fg-2");
        let accent = get("--user-accent");
        // Some themes' faintest grey is all but invisible on a terminal.
        let faint = mix(get("--fg-3"), fg2, 0.35);
        let color = |(r, g, b): Rgb| {
            if truecolor { Color::Rgb(r, g, b) } else { Color::Indexed(to_256(r, g, b)) }
        };
        Palette {
            bg: color(bg),
            panel: color(get("--bg-2")),
            header: color(get("--header-bg")),
            code_bg: color(get("--code-bg")),
            cursor_bg: color(mix(get("--bg-hover"), accent, 0.10)),
            border: color(mix(get("--border-2"), fg2, 0.22)),
            fg: color(fg),
            dim: color(fg2),
            faint: color(faint),
            accent: color(accent),
            accent2: color(get("--tool-accent")),
            accent3: color(get("--result-accent")),
            thinking: color(get("--thinking")),
            added: color(get("--added-fg")),
            added_bg: color(get("--added-bg")),
            removed: color(get("--removed-fg")),
            removed_bg: color(get("--removed-bg")),
            heat: [0.0, 0.28, 0.5, 0.75, 1.0].map(|level| {
                let empty = mix(bg, fg2, 0.16);
                color(if level == 0.0 { empty } else { mix(empty, accent, level) })
            }),
        }
    }
}

/// The nearest colour of the 256-colour cube or grey ramp.
fn to_256(r: u8, g: u8, b: u8) -> u8 {
    const STEPS: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let step = |v: u8| (0..6).min_by_key(|&i| (STEPS[i] as i32 - v as i32).abs()).unwrap_or(0);
    let distance = |a: Rgb| {
        let d = |x: u8, y: u8| (x as i32 - y as i32).pow(2);
        d(a.0, r) + d(a.1, g) + d(a.2, b)
    };
    let (i, j, k) = (step(r), step(g), step(b));
    let cube = (16 + 36 * i + 6 * j + k) as u8;
    let average = (r as u32 + g as u32 + b as u32) / 3;
    let grey = (average.saturating_sub(3) / 10).min(23) as u8;
    let level = 8 + 10 * grey;
    if distance((level, level, level)) < distance((STEPS[i], STEPS[j], STEPS[k])) { 232 + grey } else { cube }
}

/// Whether the terminal can show 24-bit colour.
pub fn truecolor() -> bool {
    let var = |n| std::env::var(n).unwrap_or_default();
    match var("CLAUDEMAN_COLOR").as_str() {
        "truecolor" => true,
        "256" => false,
        _ => {
            matches!(var("COLORTERM").as_str(), "truecolor" | "24bit")
                || (cfg!(windows))
                || !var("WT_SESSION").is_empty()
                || ["xterm-kitty", "alacritty", "xterm-ghostty", "wezterm"].contains(&var("TERM").as_str())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_loads() {
        assert_eq!(all().len(), 17);
        assert_eq!(all()[index_of("nonsense")].key, DEFAULT);
        for theme in all() {
            Palette::new(theme, true);
            Palette::new(theme, false);
        }
        assert_eq!(parse("#fff", (0, 0, 0)), (255, 255, 255));
        assert_eq!(parse("rgba(200, 100, 0, 0.5)", (0, 0, 0)), (100, 50, 0));
    }
}

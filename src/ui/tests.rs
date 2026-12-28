//! The interface driven as a person drives it, against a made-up Claude
//! directory and a terminal that is only memory.

use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{MouseButton, MouseEvent, MouseEventKind};
use ratatui::style::Modifier;
use serde_json::json;

use super::*;
use crate::transcript::tests::{assistant, user, write_session};

const SESSIONS: usize = 40;

thread_local! {
    /// What a test copied. The clipboard of whoever runs the tests is left alone.
    static COPIED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn record(text: &str) -> std::io::Result<&'static str> {
    COPIED.with_borrow_mut(|all| all.push(text.to_string()));
    Ok("copied")
}

fn copied() -> Vec<String> {
    COPIED.with_borrow(Clone::clone)
}

struct Screen {
    app: App,
    terminal: Terminal<TestBackend>,
    base: PathBuf,
}

impl Screen {
    fn new(name: &str, width: u16, height: u16) -> Screen {
        let base = std::env::temp_dir().join(format!("cm-ui-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let claude = base.join("claude");
        let mut history = String::new();
        for n in 0..SESSIONS {
            let replies = (0..30).map(|i| format!("Paragraph {i} of reply {n}.")).collect::<Vec<_>>().join("\n\n");
            write_session(
                &claude.join("projects/-w-p"),
                &format!("s{n:02}"),
                &[
                    user("u1", None, &format!("prompt number {n:02}")),
                    assistant("a1", "u1", json!({"type": "text", "text": replies})),
                ],
            );
            history += &format!(
                "{}\n",
                json!({"display": format!("prompt number {n:02}"), "sessionId": format!("s{n:02}"),
                       "timestamp": 1_796_119_200_000_i64 + n as i64})
            );
        }
        fs::create_dir_all(claude.join("projects/-w-p/memory")).unwrap();
        fs::write(claude.join("projects/-w-p/memory/MEMORY.md"), "- [A note](a.md)\n").unwrap();
        fs::write(claude.join("history.jsonl"), history).unwrap();

        let mut env = Env::detect(Some(claude)).unwrap();
        env.app_config = base.join("config");
        env.app_cache = base.join("cache");
        env.app_data = base.join("data");
        let mut app = App::new(env, None);
        app.clipboard = record;
        while app.scanning > 0 || app.sizes.is_empty() {
            app.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        let terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        let mut screen = Screen { app, terminal, base };
        screen.draw();
        screen
    }

    fn draw(&mut self) {
        self.terminal.draw(|frame| self.app.draw(frame)).unwrap();
    }

    fn key(&mut self, code: KeyCode) {
        self.app.on_event(Event::Key(KeyEvent::new(code, KeyModifiers::NONE)));
        self.draw();
    }

    fn mouse(&mut self, kind: MouseEventKind, column: u16, row: u16) {
        self.app.on_event(Event::Mouse(MouseEvent { kind, column, row, modifiers: KeyModifiers::NONE }));
        self.draw();
    }

    fn row(&self, y: u16) -> String {
        let buffer = self.terminal.backend().buffer();
        (0..buffer.area.width).map(|x| buffer[(x, y)].symbol()).collect()
    }

    fn text(&self) -> String {
        (0..self.terminal.backend().buffer().area.height).map(|y| self.row(y) + "\n").collect()
    }

    fn click(&mut self, column: u16, row: u16) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), column, row);
        self.mouse(MouseEventKind::Up(MouseButton::Left), column, row);
    }

    fn drag(&mut self, from: (u16, u16), to: (u16, u16)) {
        self.mouse(MouseEventKind::Down(MouseButton::Left), from.0, from.1);
        self.mouse(MouseEventKind::Drag(MouseButton::Left), to.0, to.1);
        self.mouse(MouseEventKind::Up(MouseButton::Left), to.0, to.1);
    }

    fn keys(&mut self, text: &str) {
        text.chars().for_each(|c| self.key(KeyCode::Char(c)));
    }

    /// Wait for what other threads were asked for.
    fn settle(&mut self) {
        while self.app.sizing || self.app.waiting > 0 || self.app.wanted.is_some() || self.app.busy() {
            self.app.poll();
            std::thread::sleep(Duration::from_millis(2));
        }
        self.app.poll();
        self.draw();
    }

    /// Where `text` first shows: its column and row.
    fn find(&self, text: &str) -> (u16, u16) {
        for y in 0..self.terminal.backend().buffer().area.height {
            let row = self.row(y);
            if let Some(at) = row.find(text) {
                return (util::width(&row[..at]) as u16, y);
            }
        }
        panic!("{text} is not on screen:\n{}", self.text());
    }

    fn sessions_list(&self) -> List {
        self.app.lists[View::Sessions as usize]
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.base);
    }
}

#[test]
fn the_wheel_scrolls_and_leaves_the_selection() {
    let mut s = Screen::new("wheel", 100, 20);
    s.key(KeyCode::Char('2'));
    s.mouse(MouseEventKind::ScrollDown, 5, 5);
    s.mouse(MouseEventKind::ScrollDown, 5, 5);
    assert_eq!((s.sessions_list().pos, s.sessions_list().top), (0, 6));
    // It stays there through later frames.
    s.draw();
    assert_eq!(s.sessions_list().top, 6);
    // A key brings the view back to the selection.
    s.key(KeyCode::Char('j'));
    assert_eq!((s.sessions_list().pos, s.sessions_list().top), (1, 1));
}

#[test]
fn a_click_selects_what_is_under_it_without_moving_the_view() {
    let mut s = Screen::new("click", 100, 20);
    s.key(KeyCode::Char('2'));
    s.mouse(MouseEventKind::ScrollDown, 5, 5);
    let line = s.row(7);
    s.mouse(MouseEventKind::Down(MouseButton::Left), 5, 7);
    assert_eq!(s.sessions_list().top, 3);
    let title = s.app.selected_session().unwrap().title();
    assert!(line.contains(&title), "{title} is not on: {line}");
}

#[test]
fn the_wheel_scrolls_a_session_without_moving_its_cursor() {
    let mut s = Screen::new("reader", 100, 20);
    s.key(KeyCode::Char('2'));
    s.key(KeyCode::Enter);
    while s.app.readers[0].transcript.is_none() {
        s.app.poll();
    }
    s.draw();
    let cursor = s.app.readers[0].cursor;
    for _ in 0..4 {
        s.mouse(MouseEventKind::ScrollDown, 5, 5);
    }
    assert_eq!((s.app.readers[0].cursor, s.app.readers[0].top), (cursor, 12));
    s.key(KeyCode::Char('j'));
    assert_eq!(s.app.readers[0].cursor, cursor + 1);
    assert!(s.app.readers[0].top <= cursor + 1);
}

#[test]
fn a_notice_gives_way_to_the_key_hints_at_the_next_action() {
    let mut s = Screen::new("notice", 100, 20);
    s.key(KeyCode::Char('s'));
    assert!(s.row(19).contains("sorted by size"), "{}", s.row(19));
    // Only passing the pointer over the window is not an action.
    s.mouse(MouseEventKind::Moved, 5, 5);
    assert!(s.row(19).contains("sorted by size"));
    s.key(KeyCode::Char('j'));
    assert!(s.row(19).contains("search"), "{}", s.row(19));
    s.key(KeyCode::Char('s'));
    s.mouse(MouseEventKind::ScrollDown, 5, 5);
    assert!(s.row(19).contains("search"), "{}", s.row(19));
}

#[test]
fn a_theme_is_kept_only_once_chosen() {
    let mut s = Screen::new("theme", 100, 20);
    let kept = |s: &Screen| fs::read_to_string(s.app.env.app_config.join("config.json")).unwrap();
    s.key(KeyCode::Char('s'));
    assert!(kept(&s).contains("\"theme\": null"), "{}", kept(&s));
    s.key(KeyCode::Char(']'));
    assert!(kept(&s).contains(&theme::all()[s.app.theme].key), "{}", kept(&s));
}

#[test]
fn every_view_draws_at_any_size() {
    for (width, height) in [(30, 8), (64, 16), (110, 30), (240, 70)] {
        let mut s = Screen::new(&format!("sizes-{width}"), width, height);
        for n in '1'..='8' {
            s.key(KeyCode::Char(n));
            for code in [KeyCode::Char('j'), KeyCode::Right, KeyCode::Char('G'), KeyCode::Left] {
                s.key(code);
            }
            for kind in [MouseEventKind::ScrollDown, MouseEventKind::ScrollUp] {
                s.mouse(kind, width / 2, height / 2);
            }
        }
        for n in '1'..='8' {
            s.key(KeyCode::Char(n));
            // Borders dragged to the edges and back, and text selected across all.
            let border = s.app.shown.first().map_or(0, |(_, a)| a.right().saturating_sub(1));
            s.drag((border, height / 2), (0, 0));
            s.drag((s.app.shown.first().map_or(0, |(_, a)| a.right() - 1), 2), (width - 1, height - 1));
            s.drag((1, 2), (width - 1, height - 1));
            s.drag((width - 2, height - 3), (0, 0));
            for code in [KeyCode::Char('<'), KeyCode::Char('>'), KeyCode::Char('w'), KeyCode::Esc, KeyCode::Char('=')] {
                s.key(code);
            }
        }
        for code in [KeyCode::Char('?'), KeyCode::Esc, KeyCode::Char('t'), KeyCode::Esc] {
            s.key(code);
        }
    }
}

#[test]
fn filtering_and_searching_find_what_is_there() {
    let mut s = Screen::new("find", 110, 30);
    s.key(KeyCode::Char('2'));
    s.key(KeyCode::Char('/'));
    for c in "number 07".chars() {
        s.key(KeyCode::Char(c));
    }
    assert!(s.text().contains("sessions · 1 · by match"), "{}", s.text());
    s.key(KeyCode::Esc);
    s.key(KeyCode::Char('S'));
    for c in "Paragraph 29 of reply 31".chars() {
        s.key(KeyCode::Char(c));
    }
    s.key(KeyCode::Enter);
    while s.app.search.as_ref().is_some_and(|v| v.running) {
        s.app.poll();
    }
    s.app.poll();
    s.draw();
    assert!(s.text().contains("· 1 match"), "{}", s.text());
    s.key(KeyCode::Enter);
    while s.app.readers[0].transcript.is_none() {
        s.app.poll();
    }
    s.draw();
    assert!(s.text().contains("Paragraph 29 of reply 31."), "{}", s.text());
}

#[test]
fn altgr_types_and_control_w_takes_a_word() {
    let mut input = Input::new("a/b/");
    input.key(KeyEvent::new(KeyCode::Char('@'), KeyModifiers::CONTROL | KeyModifiers::ALT));
    assert_eq!(input.text, "a/b/@");
    input.key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE));
    input.key(KeyEvent::new(KeyCode::Char('w'), KeyModifiers::CONTROL));
    assert_eq!(input.text, "a/");
}

#[test]
fn a_session_fills_the_screen() {
    let mut s = Screen::new("full", 200, 20);
    s.keys("2");
    s.key(KeyCode::Enter);
    s.settle();
    assert!(s.row(1).starts_with('╭') && s.row(1).ends_with('╮'), "{}", s.row(1));
}

#[test]
fn a_click_on_an_underlined_value_copies_it() {
    let mut s = Screen::new("copy", 160, 30);
    s.keys("2");
    let id = s.app.selected_session().unwrap().id.clone();
    let (x, y) = s.find(&format!("id        {id}"));
    assert!(s.terminal.backend().buffer()[(x + 10, y)].modifier.contains(Modifier::UNDERLINED));
    s.click(x + 10, y);
    assert_eq!(copied(), std::slice::from_ref(&id));
    assert!(s.row(29).contains(&format!("copied: {id}")), "{}", s.row(29));
    // In a session, the id is in the title.
    s.key(KeyCode::Enter);
    s.key(KeyCode::Enter);
    s.settle();
    let session = s.app.readers[0].transcript.as_ref().unwrap().meta.session_id.clone();
    let (x, y) = s.find(&format!("── {session}"));
    s.click(x + 3, y);
    assert_eq!(copied().last(), Some(&session));
}

#[test]
fn a_project_stays_in_the_preview_while_it_is_clicked_in() {
    let mut s = Screen::new("subject", 160, 30);
    let (x, y) = s.find("directory /w/p");
    s.click(x + 10, y);
    assert_eq!(copied(), ["/w/p"]);
    assert!(s.text().contains("directory /w/p"), "{}", s.text());
    assert!(s.text().contains("sessions  40"), "{}", s.text());
}

#[test]
fn dragging_selects_within_a_pane_and_copies_it() {
    let mut s = Screen::new("drag", 160, 30);
    s.keys("2");
    let id = s.app.selected_session().unwrap().id.clone();
    let (x, y) = s.find(&format!("id        {id}"));
    s.drag((x, y), (x + 40, y));
    assert_eq!(copied(), [format!("id        {id}")]);
    // Nothing from the list to the left, however far the pointer goes.
    s.drag((x + 10, y), (0, y - 1));
    let text = copied().pop().unwrap();
    assert!(text.starts_with("project") && !text.contains("prompt number"), "{text:?}");
    // The selection stays on screen until the next key.
    assert!(matches!(s.app.drag, Some(mouse::Drag::Text { moved: true, .. })));
    s.keys("j");
    assert!(s.app.drag.is_none());
}

#[test]
fn borders_move_by_mouse_and_key_and_stay_moved() {
    let mut s = Screen::new("borders", 160, 30);
    let edge = |s: &Screen| s.app.shown[0].1.right() - 1;
    let start = edge(&s);
    s.drag((start, 10), (start + 20, 10));
    assert_eq!(edge(&s), start + 20);
    s.keys("<");
    assert_eq!(edge(&s), start + 16);
    s.keys(">>");
    assert_eq!(edge(&s), start + 24);
    let kept = fs::read_to_string(s.app.env.app_config.join("config.json")).unwrap();
    assert!(kept.contains("\"projects\""), "{kept}");
    s.keys("=");
    assert_eq!(edge(&s), start);
    // The preview widens leftwards.
    s.keys("2");
    s.key(KeyCode::Right);
    let preview = |s: &Screen| s.app.shown[1].1.width;
    let before = preview(&s);
    s.keys(">");
    assert_eq!(preview(&s), before + 4);
}

#[test]
fn the_projects_list_names_its_columns() {
    let mut s = Screen::new("columns", 200, 20);
    assert!(s.row(2).contains("memory sessions"), "{}", s.row(2));
    assert!(s.row(3).contains("  1       40│"), "{}", s.row(3));
    // Narrow, it keeps the one.
    s.terminal = Terminal::new(TestBackend::new(110, 20)).unwrap();
    s.draw();
    assert!(!s.row(2).contains("memory") && s.row(2).contains("sessions"), "{}", s.row(2));
}

#[test]
fn history_shows_the_reply_and_copies_and_writes_it() {
    let mut s = Screen::new("history", 160, 40);
    s.keys("6");
    s.settle();
    assert!(s.text().contains("Paragraph 0 of reply 39."), "{}", s.text());
    s.keys("Y");
    assert!(copied().pop().unwrap().starts_with("Paragraph 0 of reply 39."));
    let out = s.base.join("out/kept.md");
    s.keys("w");
    s.app.input = Input::new(&out.display().to_string());
    s.key(KeyCode::Enter);
    let text = fs::read_to_string(&out).unwrap();
    assert!(text.starts_with("# Prompt\n\nprompt number 39\n\n# Reply\n\nParagraph 0"), "{text}");
}

#[test]
fn a_file_is_copied_and_written_and_only_overwritten_when_asked_twice() {
    let mut s = Screen::new("write", 120, 30);
    s.keys("3Y");
    assert_eq!(copied(), ["- [A note](a.md)\n"]);
    let out = s.base.join("copy.md");
    fs::write(&out, "already here").unwrap();
    s.keys("w");
    assert!(s.row(29).contains("write to: ") && s.row(29).contains("MEMORY.md"), "{}", s.row(29));
    s.app.input = Input::new(&out.display().to_string());
    s.key(KeyCode::Enter);
    assert!(s.row(29).contains("exists"), "{}", s.row(29));
    assert_eq!(fs::read_to_string(&out).unwrap(), "already here");
    s.key(KeyCode::Enter);
    assert_eq!(fs::read_to_string(&out).unwrap(), "- [A note](a.md)\n");
    assert!(s.row(29).contains("wrote "), "{}", s.row(29));
    // A folder takes the file's own name.
    s.keys("w");
    s.app.input = Input::new(&format!("{}/", s.base.join("folder").display()));
    s.key(KeyCode::Enter);
    assert!(s.base.join("folder/MEMORY.md").is_file());
    // A transcript is never written over, nor the login.
    let login = s.app.env.claude_dir().join(".credentials.json");
    fs::write(&login, "{}").unwrap();
    for kept in [s.app.env.claude_dir().join("projects/-w-p/s00.jsonl"), login] {
        let before = fs::read(&kept).unwrap();
        s.keys("w");
        s.app.input = Input::new(&kept.display().to_string());
        s.key(KeyCode::Enter);
        s.key(KeyCode::Enter);
        assert_eq!(fs::read(&kept).unwrap(), before);
    }
}

#[test]
fn the_files_filter_finds_a_file_however_deep() {
    let mut s = Screen::new("files", 120, 30);
    s.keys("5/memory.md");
    assert!(s.text().contains("files · 1 match"), "{}", s.text());
    assert!(s.text().contains("projects/-w-p/memory/MEMORY.md"), "{}", s.text());
    s.key(KeyCode::Enter);
    s.key(KeyCode::Enter);
    assert!(s.app.selected_path().unwrap().ends_with("memory/MEMORY.md"));
}

#[test]
fn the_pointer_passing_over_redraws_nothing() {
    let mut s = Screen::new("moved", 100, 20);
    let moved = MouseEvent { kind: MouseEventKind::Moved, column: 3, row: 3, modifiers: KeyModifiers::NONE };
    assert!(!s.app.on_event(Event::Mouse(moved)));
    s.draw();
    // With nothing under way the screen waits for a key, not on a short beat.
    s.settle();
    assert!(s.app.patience() > Duration::from_millis(200), "{:?}", s.app.patience());
}

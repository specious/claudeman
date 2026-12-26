//! The interface driven as a person drives it, against a made-up Claude
//! directory and a terminal that is only memory.

use std::fs;
use std::path::PathBuf;

use ratatui::Terminal;
use ratatui::backend::TestBackend;
use serde_json::json;

use super::*;
use crate::transcript::tests::{assistant, user, write_session};

const SESSIONS: usize = 40;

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
            history += &format!("{}\n", json!({"display": format!("prompt {n}"), "sessionId": format!("s{n:02}")}));
        }
        fs::create_dir_all(claude.join("projects/-w-p/memory")).unwrap();
        fs::write(claude.join("projects/-w-p/memory/MEMORY.md"), "- [A note](a.md)\n").unwrap();
        fs::write(claude.join("history.jsonl"), history).unwrap();

        let mut env = Env::detect(Some(claude)).unwrap();
        env.app_config = base.join("config");
        env.app_cache = base.join("cache");
        env.app_data = base.join("data");
        let mut app = App::new(env, None);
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

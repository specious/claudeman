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
use crate::scan;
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
        while app.busy() || app.sizes.is_empty() {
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
        for command in [":help mouse", ":about", ":weather"] {
            s.keys(command);
            s.key(KeyCode::Enter);
            s.key(KeyCode::Esc);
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

/// A session that changed a file, committed it and then asked something.
fn worked(s: &Screen) -> PathBuf {
    let call = |id: &str, name: &str| json!({"type": "tool_use", "id": id, "name": name, "input": {}});
    let result = |uuid: &str, id: &str, extra: serde_json::Value| {
        json!({"type": "user", "uuid": uuid, "toolUseResult": extra, "timestamp": "2026-12-02T10:00:00Z",
               "message": {"content": [{"type": "tool_result", "tool_use_id": id, "content": "ok"}]}})
    };
    let patch = json!({"filePath": "/w/p/src/lib.rs", "structuredPatch": [{"lines": [" a", "-b", "+c", "+d"]}]});
    let shell = json!({"stdout": "[main 1a2b3c4] Fix the lock\n 1 file changed",
        "gitOperation": {"commit": {"sha": "1a2b3c4", "kind": "committed"}, "push": {"branch": "main"}},
        "bashEditDiff": {"files": [{"filePath": "/w/p/notes.md", "hunks": [{"lines": ["+x"]}], "created": true}],
                         "changedFiles": ["/w/p/notes.md", "/w/p/big.bin"]}});
    write_session(
        &s.base.join("claude/projects/-w-p"),
        "worked",
        &[
            user("u1", None, "fix it"),
            assistant("a1", "u1", call("t1", "Edit")),
            result("r1", "t1", patch.clone()),
            // Written again by a resume.
            result("r1", "t1", patch),
            assistant("a2", "r1", call("t2", "Bash")),
            result("r2", "t2", shell),
            json!({"type": "attachment", "attachment": {"type": "edited_text_file", "filename": "/w/p/by_hand.rs"}}),
            json!({"type": "attachment", "attachment": {"type": "edited_text_file", "filename": "/w/p/src/lib.rs"}}),
            assistant("a3", "r2", json!({"type": "text", "text": "Done. Shall I tag it?"})),
        ],
    )
}

#[test]
fn a_session_says_what_it_did_and_is_found_by_it() {
    let mut s = Screen::new("did", 160, 50);
    let path = worked(&s);
    s.keys("R");
    s.settle();
    let summary = s.app.sessions.iter().find(|x| x.path == path).and_then(|x| x.summary.clone()).unwrap();
    let files: Vec<_> = summary.files.iter().map(|f| (f.path.as_str(), f.added, f.removed, f.created)).collect();
    assert_eq!(files, [("/w/p/src/lib.rs", 2, 1, false), ("/w/p/notes.md", 1, 0, true), ("/w/p/big.bin", 0, 0, false)]);
    assert_eq!(summary.noticed, ["/w/p/by_hand.rs"]);
    assert_eq!(summary.commits[0].subject, "Fix the lock");
    assert_eq!(
        (summary.pushed.as_slice(), summary.ending, summary.context),
        (&["main".to_string()][..], scan::Ending::Asked, 5)
    );

    for filter in ["file:LIB.rs", "file:by_hand", "commit:1a2b", "commit:the lock", "ended:question"] {
        s.keys("2/");
        s.keys(filter);
        s.key(KeyCode::Enter);
        assert!(s.text().contains("sessions · 1 · by recent"), "{filter}: {}", s.text());
        s.key(KeyCode::Esc);
    }
    s.keys(":file lib.rs");
    s.key(KeyCode::Enter);
    let shown = s.text();
    for expected in ["on a question for you", "3 files · +3 −1 · 1 commit · pushed", "Fix the lock", "src/lib.rs"]
    {
        assert!(shown.contains(expected), "{expected}: {shown}");
    }
    assert!(s.row(s.find("fix it").1).contains("? "), "{shown}");
}

#[test]
fn cleanup_offers_what_can_go_and_takes_it_back() {
    let mut s = Screen::new("cleanup", 160, 40);
    let empty = write_session(&s.base.join("claude/projects/-w-p"), "none", &[user("u1", None, "never mind")]);
    s.keys("R");
    s.settle();
    s.keys("9");
    let shown = s.text();
    assert!(shown.contains("Claude deletes after 30 days"), "{shown}");
    assert!(shown.contains("empty") && shown.contains("brief"), "{shown}");
    // The first category holds the one with no reply.
    s.keys("d");
    assert!(s.text().contains("Delete “never mind”?"), "{}", s.text());
    s.keys("y");
    s.settle();
    assert!(!empty.exists() && s.app.cleanup.iter().all(|c| c.kind != crate::cleanup::Kind::Empty), "{}", s.text());
    s.keys("u");
    s.settle();
    assert!(empty.exists());

    // Marked items go, the rest of their category stays.
    s.keys("9");
    s.keys("jl  d");
    assert!(s.text().contains("2 items on disk"), "{}", s.text());
    s.keys("y");
    s.settle();
    assert_eq!(s.app.sessions.len(), SESSIONS - 1);

    // What a filter hides is not taken with the rest of its category.
    s.keys("9/number 3");
    s.key(KeyCode::Enter);
    s.keys("hd");
    let shown = s.text();
    assert!(shown.contains("items on disk") && !shown.contains("• prompt number 20"), "{shown}");
    s.key(KeyCode::Esc);
    s.key(KeyCode::Esc);

    // Turning Claude Code's cleanup off says so in its settings.
    s.keys("9A");
    s.keys("y");
    let settings = fs::read_to_string(s.base.join("claude/settings.json")).unwrap();
    assert!(settings.contains("\"cleanupPeriodDays\": 36500"), "{settings}");
    assert!(s.text().contains("Claude's cleanup: off"), "{}", s.text());
}

#[test]
fn a_kept_session_is_brought_back_after_it_is_deleted() {
    let mut s = Screen::new("keep", 160, 40);
    s.keys("2");
    let path = s.app.selected_session().unwrap().path.clone();
    s.keys("K");
    assert!(s.text().contains("◆ "), "{}", s.text());
    let whole = fs::read(&path).unwrap();
    // As Claude Code's cleanup does.
    fs::remove_file(&path).unwrap();
    s.keys("R");
    s.settle();
    s.keys("9");
    assert!(s.text().contains("deleted elsewhere"), "{}", s.text());
    while s.app.selected_category().unwrap().kind != crate::cleanup::Kind::Removed {
        s.keys("j");
    }
    s.keys("lu");
    s.settle();
    assert_eq!(fs::read(&path).unwrap(), whole);
    assert!(s.app.is_kept(&path.file_stem().unwrap().to_string_lossy()));
}

#[test]
fn undoing_a_delete_keeps_the_session_again() {
    let mut s = Screen::new("keep-undo", 160, 40);
    s.keys("2");
    let path = s.app.selected_session().unwrap().path.clone();
    let id = path.file_stem().unwrap().to_string_lossy().into_owned();
    s.keys("Kdy");
    s.settle();
    assert!(!path.exists() && !s.app.is_kept(&id));
    s.keys("u");
    s.settle();
    assert!(path.exists() && s.app.is_kept(&id), "{}", s.text());
    // Deleted outright, the copy goes too.
    assert_eq!(s.app.selected_session().unwrap().path, path);
    s.keys("dP");
    s.settle();
    assert!(!path.exists());
    assert!(crate::keep::list(&s.app.env).is_empty());
}

#[test]
fn keeping_takes_a_session_that_is_selected() {
    let mut s = Screen::new("keep-projects", 160, 40);
    // The focus is on the projects, where no session has been chosen.
    s.keys("K:keep");
    s.key(KeyCode::Enter);
    assert!(crate::keep::list(&s.app.env).is_empty(), "{}", s.text());
    s.keys("lK");
    assert_eq!(crate::keep::list(&s.app.env).len(), 1, "{}", s.text());
}

#[test]
fn a_sessions_preview_shows_its_last_reply_whole() {
    let mut s = Screen::new("last-reply", 160, 40);
    s.keys("2lG");
    assert!(s.text().contains("Paragraph 29 of reply"), "{}", s.text());
}

#[test]
fn a_sessions_last_reply_goes_below_its_prompts_unless_asked() {
    // Tall enough to show the whole preview.
    let mut s = Screen::new("reply-order", 160, 120);
    let order = |s: &Screen| s.find("── prompts").1 < s.find("── last reply").1;
    s.keys("2");
    assert!(order(&s), "{}", s.text());
    s.keys(":reply above");
    s.key(KeyCode::Enter);
    assert!(!order(&s), "{}", s.text());
    // Kept for next time.
    let again = App::new(s.app.env.clone(), None);
    assert!(again.reply_above);
    s.keys(":reply");
    s.key(KeyCode::Enter);
    assert!(order(&s), "{}", s.text());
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

/// A session run in `cwd`, filed as Claude Code files it.
fn ran_in(s: &Screen, cwd: &std::path::Path, name: &str, more: &[serde_json::Value]) -> PathBuf {
    let cwd = cwd.display().to_string();
    let mut first = user("u1", None, &format!("work on {name}"));
    first["cwd"] = json!(cwd);
    let mut records = vec![first, assistant("a1", "u1", json!({"type": "text", "text": "Done."}))];
    records.extend_from_slice(more);
    let folder = crate::paths::encode_project(&cwd);
    write_session(&s.base.join("claude/projects").join(folder), name, &records)
}

/// A repository with a session of its own, one in a worktree that is there and
/// one in a worktree since removed.
fn worktrees(s: &mut Screen) -> PathBuf {
    let repo = s.base.join("app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join(".claude/worktrees/spike")).unwrap();
    ran_in(s, &repo, "own", &[]);
    ran_in(s, &repo.join(".claude/worktrees/fix-lock"), "fixed", &[]);
    ran_in(s, &repo.join(".claude/worktrees/spike"), "spiked", &[]);
    s.keys("R");
    s.settle();
    repo
}

/// The names of the projects list's rows, a worktree's by its own.
fn listed(s: &Screen) -> Vec<String> {
    s.app
        .project_rows()
        .iter()
        .map(|&i| {
            let p = &s.app.projects[i];
            match &p.worktree {
                Some(w) => w.name.clone(),
                None => p.label.rsplit('/').next().unwrap().to_string(),
            }
        })
        .collect()
}

fn under_cursor(s: &Screen) -> String {
    let p = s.app.selected_project().unwrap();
    p.worktree.as_ref().map_or_else(|| p.label.rsplit('/').next().unwrap().to_string(), |w| w.name.clone())
}

#[test]
fn worktrees_are_listed_under_their_repository_and_fold() {
    let mut s = Screen::new("worktrees", 200, 40);
    worktrees(&mut s);
    // Newest first, as ever, and the worktrees with what they belong to.
    assert_eq!(listed(&s)[0], "app");
    let mut under = listed(&s)[1..3].to_vec();
    under.sort();
    assert_eq!((under, listed(&s).len()), (vec!["fix-lock".to_string(), "spike".to_string()], 4));
    let shown = s.text();
    for expected in ["⎇ spike", "⎇ fix-lock", "3 · 2 of them in worktrees", "removed  1 session", "▾"] {
        assert!(shown.contains(expected), "{expected}: {shown}");
    }
    // The repository stands for all three, each saying where it is from.
    assert_eq!(s.app.session_rows().len(), 3);
    let row = s.row(s.find("work on spiked").1);
    assert!(row.split('│').any(|cell| cell.contains("work on spiked") && cell.contains("⎇ spike  ")), "{row}");

    // A worktree stands for its own.
    s.keys("j");
    assert_eq!(s.app.session_rows().len(), 1);
    // Folding from inside goes to the repository.
    s.keys("za");
    assert_eq!((under_cursor(&s).as_str(), listed(&s).len(), s.app.session_rows().len()), ("app", 2, 3));
    assert!(s.text().contains("▸ 2"), "{}", s.text());
    // A filter looks into what is folded.
    s.keys("/spike");
    assert!(listed(&s).contains(&"spike".to_string()), "{:?}", listed(&s));
    s.key(KeyCode::Esc);
    assert_eq!(listed(&s).len(), 2);
    // Kept for next time, and undone with a click on the mark.
    let mut again = App::new(s.app.env.clone(), None);
    while again.busy() {
        again.poll();
    }
    assert_eq!(again.project_rows().len(), 2);
    let (x, y) = s.find("▸ 2");
    s.click(x, y);
    assert_eq!(listed(&s).len(), 4);
    s.keys("zM");
    assert_eq!(listed(&s).len(), 2);
    s.keys("zR");
    assert_eq!(listed(&s).len(), 4);

    // Apart, each is a project of its own, named with its repository.
    s.keys(":worktrees apart");
    s.key(KeyCode::Enter);
    // The newest is a worktree's.
    s.keys("gg");
    let newest = under_cursor(&s);
    assert_eq!(s.app.session_rows().len(), 1);
    assert!(s.app.projects.iter().any(|p| p.label.ends_with("app ⎇ spike")));
    assert!(!s.text().contains('▾'), "{}", s.text());
    // Back together, the selection goes with it.
    s.keys(":worktrees");
    s.key(KeyCode::Enter);
    assert_eq!(under_cursor(&s), newest);
    assert!(s.text().contains('▾'), "{}", s.text());
}

#[test]
fn a_repository_nothing_ran_in_holds_its_worktrees() {
    let mut s = Screen::new("stand-in", 200, 40);
    let repo = s.base.join("lib");
    fs::create_dir_all(repo.join(".git")).unwrap();
    ran_in(&s, &repo.join(".claude/worktrees/only"), "one", &[]);
    s.keys("R");
    s.settle();
    assert_eq!(listed(&s)[..2], ["lib".to_string(), "only".to_string()]);
    // It has no folder of Claude's: what is copied and opened is its own.
    assert_eq!(s.app.selected_path().unwrap(), repo);
    assert_eq!(s.app.session_rows().len(), 1);
    assert!(!s.text().contains("folder    "), "{}", s.text());
    s.keys(":worktrees apart");
    s.key(KeyCode::Enter);
    assert!(!listed(&s).contains(&"lib".to_string()), "{:?}", listed(&s));
}

#[test]
fn a_removed_worktree_elsewhere_is_known_by_its_record() {
    let mut s = Screen::new("sibling", 200, 40);
    let repo = s.base.join("app");
    fs::create_dir_all(repo.join(".git")).unwrap();
    ran_in(&s, &repo, "own", &[]);
    // Begun in the repository and moved: filed under the worktree, naming the
    // repository first.
    let beside = s.base.join("app-feature");
    let entered = json!({"type": "worktree-state", "worktreeSession":
        {"originalCwd": repo.display().to_string(), "worktreePath": beside.display().to_string()}});
    let mut first = user("u1", None, "moved on");
    first["cwd"] = json!(repo.display().to_string());
    let folder = crate::paths::encode_project(&beside.display().to_string());
    write_session(&s.base.join("claude/projects").join(folder), "moved", &[first, entered]);
    s.keys("R");
    s.settle();
    assert_eq!(listed(&s)[..2], ["app".to_string(), "app-feature".to_string()], "{}", s.text());
    let found = s.app.projects.iter().find(|p| p.worktree.is_some()).unwrap();
    assert_eq!((found.cwd.as_deref(), found.gone), (Some(beside.display().to_string().as_str()), true));
}

#[test]
fn a_removed_worktree_is_no_lost_project_and_copies_are_listed_once() {
    let mut s = Screen::new("removed", 200, 40);
    let repo = s.base.join("app");
    fs::create_dir_all(repo.join(".claude/worktrees/spike")).unwrap();
    fs::write(repo.join("CLAUDE.md"), "the same").unwrap();
    fs::write(repo.join(".claude/worktrees/spike/CLAUDE.md"), "the same").unwrap();
    worktrees(&mut s);
    let instructions = |s: &Screen| s.app.memory.iter().filter(|i| i.name == "CLAUDE.md").count();
    assert_eq!(instructions(&s), 1);
    // One that differs on its branch is its own.
    fs::write(repo.join(".claude/worktrees/spike/CLAUDE.md"), "not the same").unwrap();
    s.keys("R");
    s.settle();
    assert_eq!(instructions(&s), 2);

    s.keys("9");
    let of = |kind| s.app.cleanup.iter().find(|c| c.kind == kind).map(|c| c.items.len());
    assert_eq!(of(crate::cleanup::Kind::Worktree), Some(1), "{}", s.text());
    // The forty of the made-up home, whose folder never was.
    assert_eq!(of(crate::cleanup::Kind::Gone), Some(SESSIONS));

    // One of a removed worktree is resumed from the repository.
    s.keys("2/work on fixed");
    s.key(KeyCode::Enter);
    s.keys("Y");
    let command = copied().pop().unwrap();
    assert!(command.starts_with(&format!("cd '{}'", repo.display())), "{command}");
}

#[test]
fn help_is_asked_for_by_name_and_topic() {
    let mut s = Screen::new("help", 100, 24);
    s.keys(":h");
    s.key(KeyCode::Enter);
    assert!(s.text().contains("MOVING") && !s.text().contains("COMMANDS"), "{}", s.text());
    s.keys("G");
    assert!(s.text().contains("COMMANDS") && s.text().contains(":about"), "{}", s.text());
    s.keys("g");
    assert!(s.text().contains("MOVING"), "{}", s.text());
    s.keys("q:help cleanup");
    s.key(KeyCode::Enter);
    assert!(s.row(1).contains("help") && s.row(2).contains("CLEANUP"), "{}", s.text());
    s.keys("q:help nonsense");
    s.key(KeyCode::Enter);
    assert!(s.app.popup.is_none() && s.row(23).contains("no help for nonsense"), "{}", s.row(23));
    // Wide enough, the sections are side by side, none of them cut.
    s.terminal = Terminal::new(TestBackend::new(120, 60)).unwrap();
    s.keys("?");
    let (moving, looks) = (s.find("MOVING"), s.find("LOOKS"));
    assert!(looks.0 > moving.0 + 40, "{}", s.text());
    for section in ["WORKTREES", "CLEANUP", "IN A SESSION", "MOUSE", "COMMANDS", ":q", "read-only)", "or below"] {
        s.find(section);
    }
}

#[test]
fn about_version_and_the_weather() {
    let mut s = Screen::new("about", 110, 30);
    s.keys(":about");
    s.key(KeyCode::Enter);
    let address = env!("CARGO_PKG_REPOSITORY");
    assert!(s.text().contains(env!("CARGO_PKG_VERSION")) && s.text().contains("40 sessions"), "{}", s.text());
    let (x, y) = s.find(address);
    s.click(x + 3, y);
    assert_eq!(copied(), [address]);
    s.keys("y");
    assert_eq!(copied(), [address, address]);
    assert!(s.app.popup.is_none());

    s.keys(":version");
    s.key(KeyCode::Enter);
    assert!(s.row(29).contains(&format!("claudeman {}", env!("CARGO_PKG_VERSION"))), "{}", s.row(29));

    s.keys(":weather");
    s.key(KeyCode::Enter);
    let shown = s.text();
    for expected in ["The weather is partly claudy today", "no sessions running", "0% chance"] {
        assert!(shown.contains(expected), "{expected}: {shown}");
    }
    s.keys("j");
    assert!(s.app.popup.is_none());
    // Where there is no room for the sky, the words remain.
    s.terminal = Terminal::new(TestBackend::new(44, 12)).unwrap();
    s.keys(":weather");
    s.key(KeyCode::Enter);
    assert!(s.text().contains("partly claudy") && !s.text().contains("(___"), "{}", s.text());
}

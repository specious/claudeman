# Changelog

What changed in each release, newest first. A version's section is the text of
its release on GitHub.

## Unreleased

## 0.2.0 - 2026-12-27

### Added

- Click an underlined value to copy it: a session's id, directory, branch or file, and the paths in other previews.
- Drag across text to select it and copy it. A selection stays inside its pane.
- `Y` copies the text of a memory, settings or other file, and the reply to a prompt in the history.
- `w` writes a file, a session, a block of a session or a prompt and its reply to a path you type. It asks before writing over a file.
- The history shows Claude's reply beside each prompt.
- Drag the border between two panes to resize them, or use `<`, `>` and `=`. The widths are kept.

### Changed

- A session opened to read takes the whole width of the terminal.
- The projects list names its columns, memory and sessions, instead of marking one with `✎`. A narrow list shows sessions alone.
- Section headings have space around them.

### Fixed

- Copying inside tmux could report success and reach no clipboard: with tmux's default `set-clipboard external`, whenever the tmux server had `SSH_CONNECTION` set. claudeman now hands the text to tmux (3.2 or newer), which sends it to the terminal you are attached from.

### Lighter and faster

Measured on a Mac with 54,000 files under Claude's directories and 650 MB of sessions:

- Loading takes 0.2 s rather than 0.6 s, in 21 MB of memory rather than 41 MB.
- Reading the largest session, much of it pictures, takes 43 MB rather than 94 MB. One that is mostly text gains less.
- Searching for code, such as `main.rs` or `fn run(`, takes a third of the time.
- Moving the pointer over the window no longer redraws it.

## 0.1.0 - 2026-12-26

The first release.

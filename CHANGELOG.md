# Changelog

What changed in each release, newest first. A version's section is the text of
its release on GitHub.

## Unreleased

## 0.3.0 - 2027-01-02

### Added

- Git worktrees are listed under their repository, whose row stands for the sessions of all of them, including worktrees since removed. `za`, `zM` and `zR` fold them; `:worktrees apart` lists each folder on its own. A session of a removed worktree is resumed in the repository.
- `:help` (or `:h`) opens the help, at a topic if given one such as `:help cleanup`. It lists the commands, and on a wide terminal is in two columns.
- `:about` and `:version`.
- A cleanup view (`9`) for managing by hand what Claude Code would delete by itself: sessions that are empty, brief, old, large, or of a folder or worktree that is gone, leftovers of deleted sessions, and caches and logs. It says what each is and how much room it takes, and deletes to the trash.
- Claude Code deletes sessions after 30 days unless told otherwise. claudeman shows the period in force and the days a session has left, and `A` in the cleanup view turns that cleanup off.
- `K` keeps a session: it survives being deleted by Claude Code and can be put back.
- A session's preview says how it ended, how large its context grew, what it committed and pushed, and which files it changed. Commits are found by asking the repositories with `git log`.
- `/file:`, `/commit:` and `/ended:` find sessions by what they did, as do `claudeman ls --file` and `--commit`.
- `:reply above` puts a session's last reply above its list of prompts; `:reply below` puts it back.

### Fixed

- The preview of a session cut its last reply off at 600 characters, without saying so. It shows the whole reply.
- A worktree was named by the last two parts of its path, such as `worktrees/fix-lock`, which left out the repository. One that a session had moved into part way could appear under the repository's own name, as if it were listed twice.
- `CLAUDE.md`, rules and settings that a worktree has only by being checked out are no longer listed again for each worktree.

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

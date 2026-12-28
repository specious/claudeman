# claudeman

A terminal interface for everything [Claude Code](https://code.claude.com) keeps on your disk: projects, sessions, memory, settings, prompt history, caches and logs.

Read any session as a conversation, search all of them at once, export one as a web page, edit memory in your own editor, and see what is taking up space. The themes come from [obsession](#claudeman-and-obsession), a session viewer that runs in the browser, and it starts in Claude Web.

![claudeman over a made-up freelancer's home: projects, a session with its diffs, a search across all of them, settings, memory, statistics and themes](docs/tour.webp)

## Install

Download the latest release:

| System | Archive |
|---|---|
| macOS, Apple silicon | [claudeman-aarch64-apple-darwin.tar.gz](https://github.com/specious/claudeman/releases/latest/download/claudeman-aarch64-apple-darwin.tar.gz) |
| macOS, Intel | [claudeman-x86_64-apple-darwin.tar.gz](https://github.com/specious/claudeman/releases/latest/download/claudeman-x86_64-apple-darwin.tar.gz) |
| Linux, x86-64 | [claudeman-x86_64-unknown-linux-musl.tar.gz](https://github.com/specious/claudeman/releases/latest/download/claudeman-x86_64-unknown-linux-musl.tar.gz) |
| Linux, ARM64 | [claudeman-aarch64-unknown-linux-musl.tar.gz](https://github.com/specious/claudeman/releases/latest/download/claudeman-aarch64-unknown-linux-musl.tar.gz) |
| Windows, x86-64 | [claudeman-x86_64-pc-windows-msvc.zip](https://github.com/specious/claudeman/releases/latest/download/claudeman-x86_64-pc-windows-msvc.zip) |

Each holds the one program; put it anywhere on your `PATH`. On a Mac with Apple silicon, for example, next to `claude` itself:

```sh
curl -L https://github.com/specious/claudeman/releases/latest/download/claudeman-aarch64-apple-darwin.tar.gz | tar xz
mv claudeman-aarch64-apple-darwin/claudeman ~/.local/bin/
```

The Linux builds are static and run on any distribution. [SHA256SUMS](https://github.com/specious/claudeman/releases/latest/download/SHA256SUMS) lists the checksums. If macOS refuses to run a copy downloaded with a browser, `xattr -d com.apple.quarantine claudeman` lifts that.

Or build it, with [Rust](https://rustup.rs) 1.88 or newer:

```sh
cargo install --locked --git https://github.com/specious/claudeman
```

Then run `claudeman`. Press `?` for the keys.

## Views

| | View | What is in it |
|---|---|---|
| `1` | projects | Every directory you have worked in, with how many memory files and sessions each has, its sessions, and a preview of the selected one |
| `2` | sessions | All sessions together: sort by date, size, tokens, cost or name |
| `3` | memory | Auto memory, `CLAUDE.md` files and rules, everywhere they live |
| `4` | config | Settings, commands, agents, skills, hooks, plans and plugin records, yours and each project's |
| `5` | files | The raw tree, with sizes, previews and notes on what the entries are for |
| `6` | history | Every prompt you have typed, with Claude's reply beside it; `↵` opens its session at that point |
| `7` | stats | Disk use, tokens by model, activity calendar, busiest hours, tools |
| `8` | trash | What you deleted here, until you empty it |

A session takes the whole screen. In it, tool calls and results are folded until opened, diffs have line numbers, and `l` goes into a subagent's own transcript. `F` follows a session that is still running.

![A session in claudeman, with two edits and a new test shown as diffs](docs/session.png)

## Keys

They follow vim where vim has an answer.

| Key | Does |
|---|---|
| `j` `k` `h` `l` | Move; `h` and `l` go between panes and folders |
| `gg` `G` `^d` `^u` `^f` `^b` | Top, bottom, half page, page |
| `↵` | Open |
| `q` `Esc` | Back out of a session or a search; `q` quits from a list |
| `1`–`8` `tab` | Switch view |
| `/` | Filter the list (in files, find anywhere); find inside a session, then `n` `N` |
| `S` | Search the text of every session and memory file (regular expressions; a capital makes it case-sensitive) |
| `s` `r` | Sort by the next measure; reverse |
| `{` `}` `K` `J` | Previous and next prompt; previous and next block |
| `↵` `za` `zR` `zM` `a` | Fold or open one block, or all |
| `T` | Show or hide thinking |
| `e` | Edit in `$VISUAL` or `$EDITOR` (transcripts open read-only) |
| `x` | Export a session to HTML |
| `d` | Delete, after asking |
| `u` `X` | Undo a delete; empty the trash, in its view |
| `space` | Mark several sessions |
| `c` | Resume the session in `claude` |
| `y` | Copy a path, a block of a session or a prompt |
| `Y` | Copy a file's text (memory, config, files), a reply (history), or the command that resumes a session (for PowerShell on Windows) |
| `w` | Write a file, a session, a block or a prompt and its reply to a path you type |
| `<` `>` `=` | Narrow, widen or reset the focused pane |
| `o` `O` | Reveal in the file manager; open |
| `t` `[` `]` | Choose a theme; previous, next |
| `M` | Show values that look like secrets |
| `R` | Reload |
| `:` | Commands: `theme nord`, `grep …`, `mouse off`, `q` |

With the mouse, a click selects, a second click opens or folds, and the wheel scrolls without moving the selection; the next key brings the view back to it. The border between two panes can be dragged, and double-clicked to put it back.

## Copying

Click an underlined value, such as a session's id or directory, to copy it. Drag across text to select it: it is copied when you let go, without the pane borders, padding or indent. `:mouse off` hands the mouse back to your terminal, and most terminals select for themselves while Shift is held.

Where the text goes:

- **Inside tmux** (3.2 or newer) it goes to tmux's paste buffer, and tmux sends it to the terminal you are attached from, which may be on another machine. This needs tmux's `set-clipboard` to be `external`, the default, or `on`. Unless `SSH_CONNECTION` is set, this machine's clipboard gets it too.
- **Over SSH** without tmux, your terminal is asked to take it (OSC 52), which most do; some need it allowed.
- **Otherwise** it goes to this machine's clipboard. On Linux that takes `wl-copy`, `xclip` or `xsel`; with none of them your terminal is asked, as over SSH.

## Without the interface

```sh
claudeman ls                                 # every session: id, date, size, project, title
claudeman export 3f2a9c                      # one session, by the start of its id
claudeman export 3f2a9c --theme nord -o out.html --no-thinking
claudeman --dir /path/to/.claude ls          # some other Claude directory
```

`claudeman --help` lists all the options.

## Exports

One self-contained file, styled like an obsession export, with the theme you chose selected and the others a click away. It is made from the stored session rather than from `/export`, so markdown, whole tool calls, diffs, images and subagent transcripts are all there.

![A session exported to a web page](docs/export.png)

A session holds everything Claude read and ran. By default the export leaves out what it recognises as a credential, private keys, the contents of files such as `.env`, and your home directory's path. That is pattern matching and will not catch everything: **read an export before you share it.**

## claudeman and obsession

[obsession](https://github.com/specious/obsession) is a separate project by the same author: a session viewer that is a [web page](https://specious.github.io/obsession/). Run `/export` in Claude Code, drop the file it writes onto the page, and the session reads as a conversation, which you can save as one HTML file to hand to someone. There is nothing to install and nothing is uploaded.

| | obsession | claudeman |
|---|---|---|
| Runs in | a web browser | your terminal |
| Reads | a file that `/export` wrote | the files Claude Code keeps on your disk |
| Covers | one session at a time | every project and session, with memory, settings, history and caches |
| Shows | what your terminal drew, folded runs still folded | what the session file records |
| Is for | reading and sharing a session | finding, reading, tidying and exporting your own |

Use obsession for a `/export` file, such as one somebody sent you, or on a machine where you don't want to install anything. Use claudeman for the sessions on the machine in front of you.

## What it changes on disk

Browsing changes nothing under your Claude directory. It is written to only when you:

- **edit** a file in your editor;
- **write** a copy of something with `w`, to a path under it that you type. It asks before writing over a file, and will not write over a session, `.claude.json` or `.credentials.json`;
- **delete**: the files move to claudeman's trash, and `u` puts them back. `P` deletes outright instead. A running session is refused. The trash takes up space until you empty it (`X` in the trash view);
- **remove prompts** from `history.jsonl` as part of a delete, which is off unless you turn it on with `h`;
- **resume** a session, which runs `claude`.

claudeman keeps its own settings, a cache of session summaries (which holds titles and prompts, readable only by you) and the trash in:

| | Settings | Cache | Trash |
|---|---|---|---|
| macOS, Linux | `~/.config/claudeman` | `~/.cache/claudeman` | `~/.local/share/claudeman/trash` |
| Windows | `%APPDATA%\claudeman` | `%LOCALAPPDATA%\claudeman\cache` | `%LOCALAPPDATA%\claudeman\trash` |

The `XDG_*` variables are honoured, and `CLAUDEMAN_HOME` puts all three in one place.

## Where it looks

`$CLAUDE_CONFIG_DIR` if set, otherwise `~/.claude` (and `~/.config/claude` if it has sessions). The files view also shows, where they exist, `~/.claude.json`, the MCP log cache, native installer files, managed settings, temporary session files, the desktop app's data, and from inside WSL the Windows-side directory.

## Platforms

Developed and used on macOS. GitHub Actions runs the tests, which drive the interface on an in-memory terminal, on Linux, macOS and Windows, and drives the program in a real terminal on Linux and macOS. Nobody has yet used it by hand on Linux or Windows; reports are welcome.

For colour, claudeman reads `COLORTERM`. If it guesses wrong, set `CLAUDEMAN_COLOR` to `truecolor` or `256`.

**Borders and symbols showing as `_` or `q`** in tmux, typically after attaching over SSH, mean tmux thinks your terminal cannot show UTF-8, because the SSH session has no UTF-8 locale. Attach with `tmux -u attach`; or set `LANG=en_US.UTF-8` in your shell's profile on the machine you connect to; or have SSH pass your locale along, with `SendEnv LANG LC_*` in `~/.ssh/config` on the machine you connect from.

## Development

```sh
cargo test
cargo clippy --all-targets
bun scripts/screenshots.js --check   # drive the interface in tmux over a made-up home
bun scripts/screenshots.js           # retake docs/ (tmux, Chrome, libwebp, optipng)
bun scripts/demo-home.js <dir>       # that made-up home, to try things on
bun scripts/sync-obsession.js        # retake themes and styles from ../obsession
```

### Releasing

Note changes under `## Unreleased` in [CHANGELOG.md](CHANGELOG.md) as you make them. Then:

```sh
bun scripts/release.js minor     # or patch, major, 1.2.3: writes and commits the version
bun scripts/release.js publish   # shows the notes, asks, tags and pushes
```

The tag starts the Release workflow, which builds every archive and publishes them with that version's notes. Run by hand with no tag, the workflow builds everything and publishes nothing.

The formats Claude Code writes are not documented and change between releases. A record claudeman doesn't recognise is skipped, so if something is missing from a session, `e` shows the file itself.

## License

[ISC](LICENSE)

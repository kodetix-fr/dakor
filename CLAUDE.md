# Dakor - notes for Claude Code

`README.md` says what Dakor does; `docs/how-it-works.md` what it reads, sends and refuses, and why
(read it before any change); `CHANGELOG.md` what changed. A change that makes one of them wrong updates it
in the same commit. A detail too long for them goes in another page under `docs/`, linked from the README.

## Where we are

- Built: the board, the session detail, the companion mod, sessions in a terminal of the page, groups and
  memory, two secrets, a strict CSP, trust signals, the glass layout (what waits, the board and its
  rail, Thread | Terminal), the thread in turns, the right panel, attachments as chips. The Rust binary serves the live page.
- Not validated yet: a full day of work without a terminal application.
- Open: the shape of a real `PermissionDenied` (`DAKOR_LOG=1` records it); channels.

## Working rules

- Rust stable, edition 2024, **standard library only**: a crate needs a reason, written in
  `docs/how-it-works.md`. `cargo test`, `cargo clippy --all-targets -- -D warnings` and `cargo fmt
  --check` pass before a commit. Code that only builds on macOS is checked with `cargo check --target
  aarch64-apple-darwin`, and Linux with `--target x86_64-unknown-linux-gnu`.
- The server listens on `127.0.0.1` only, plus the local network while the user opened it from the page;
  `Host` checked, `Origin` checked on every write.
- Claude Code hooks of type `http`, never `command`.
- Hook tests: an isolated project with its own `.claude/settings.json`. Never touch the user's global
  settings without their explicit consent. A test server runs with `DAKOR_HOME` and `DAKOR_PORT`
  set, so that it never takes over the live one.
- Reads of Claude Code internal files (transcripts, `subagents/`, `sessions/`) live in `src/claude.rs`:
  their format may change.
- The page: CSS variables only, every text from the dictionary, no colour written in place.
- Public repository: no real project names, hostnames, paths, session data or anything from the
  maintainer's work environment, in code, fixtures, docs or commit messages. Fixtures use invented names.
- Two themes, light and dark: a theme changes the colours, never the meaning. OFL fonts only.
- ASCII hyphen `-` everywhere, never an em dash or en dash.
- Commits in English, imperative, short; a `Co-Authored-By` line for Claude is allowed.
- `main` is protected: changes go there through a branch and a pull request.
- `CHANGELOG.md`, `Unreleased` section, on every visible change.

## Repository map

| Path | Role |
|---|---|
| `Cargo.toml`, `src/main.rs` | the binary: `dakor` serves, `dakor install` sets the hooks |
| `src/routes.rs` | the page's routes, the hooks, the companion mod's calls: one function per route |
| `src/error.rs` | the errors the page can meet: each one's key in the page's dictionary and its English text |
| `src/watch.rs` | the loops that read in the background: `claude agents` and the transcripts, memory, Claude Code's version |
| `src/launch.rs` | what Dakor starts: a session in a terminal, the terminals listed and reopened, Dakor itself and its restart |
| `src/git.rs` | what git says of a session's folder |
| `src/persist.rs` | Dakor's own files, written whole, and the journal |
| `src/testing.rs` | what the tests of several modules share: a Dakor of their own, requests over real sockets |
| `src/http.rs`, `src/json.rs`, `src/sys.rs` | what a crate would give: HTTP subset, JSON, dates, randomness, processes |
| `src/auth.rs` | login links and browser sessions |
| `src/board.rs` | board state and hook answers, pure |
| `src/fleet.rs` | groups, stopped sessions, names, pure |
| `src/risk.rs` | read / write / infrastructure write classification, environments, suggested rules |
| `src/claude.rs` | the only reads of Claude Code itself: `claude agents`, transcripts, subagents, workflows |
| `src/terminal.rs`, `src/pty.rs`, `src/terms.rs` | starting `claude`, pseudo-terminals, what each one draws |
| `src/qr.rs` | the QR code of the phone's login link |
| `src/install.rs` | adds or removes Dakor's hooks in the user's settings |
| `src/tray.rs` | the icon in the notification area on Windows, and its menu |
| `public/index.html`, `src/page.rs` | the page; its checks: colours, contrast, policy, pure helpers |
| `public/vendor/xterm/` | xterm.js, frozen with its licence and hashes |
| `mod/`, `.claude-plugin/marketplace.json` | the companion mod, and the repository as its marketplace |

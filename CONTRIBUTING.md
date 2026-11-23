# Contributing

Dakor is open source under the MIT licence. This guide is for everyone who works
on it: how to set up, what the checks enforce, how the conventions go. Bug
reports and pull requests are welcome, in English or in French.

Dakor is deliberately small: one binary with no dependency, one page with no
build step, and a companion mod of one file. A contribution is welcome when it
keeps that balance. For anything that adds a crate, a network access or a way to
answer a request, open an issue first and talk it through.

## Getting set up

Rust stable (1.88 is the oldest that builds, and CI checks it), on Linux, macOS
or Windows. Node 22.6 or newer: the page's tests run its script under Node, and
nothing is installed from npm.

```sh
cargo run -- --foreground
```

The page is `public/index.html`, read from the repository at each load: edit it
and reload. To try a change without disturbing the Dakor you work with, run a
second one with its own folder and port:

```sh
DAKOR_HOME=/tmp/dakor-test DAKOR_PORT=47999 cargo run -- --foreground
```

Hooks are tested in an isolated project with its own `.claude/settings.json`,
never through your global settings.

## Before opening a pull request

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

The same steps run in CI on every pull request, on Linux, Windows and macOS,
alongside a security workflow (Semgrep, Gitleaks). Code that only builds on one
system can be checked from another with `cargo check --target <triple>`.

A few things that are easy to miss:

- **Standard library only.** A crate needs a reason, written in
  `docs/how-it-works.md`, and a discussion in an issue before any code.
- **Local only.** The server listens on `127.0.0.1`, checks `Host`, and checks
  `Origin` on every write. Nothing is loaded from the network, and there is no
  telemetry.
- **Text, never markup.** What comes from a session (a command, a file name, a
  transcript) goes into the page as text. The content security policy has no
  `unsafe-inline`; keep it that way.
- **Hooks of type `http`, never `command`.**
- **Reads of Claude Code's own files stay in `src/claude.rs`**: their format may
  change, and one module is the place to follow it.
- **The page**: CSS variables only, no colour written in place, and every text
  from the dictionary, in both languages. The tests in `src/page.rs` hold this.
- **No real data.** The repository is public: no real project name, host name,
  path or session content, in code, fixtures, docs or commit messages. Fixtures
  use invented names.

## Conventions

- `README.md` says what Dakor does, `docs/how-it-works.md` what it reads, sends
  and refuses, and why; `CHANGELOG.md` what changed. A change that makes one of
  them wrong updates it in the same pull request, and every visible change has
  its line in the `Unreleased` section.
- Comments say why, or state a constraint. They do not restate the code or tell
  its history. A deliberate simplification is marked `ponytail:` with its limit.
- ASCII hyphen `-` everywhere, never an em dash or an en dash.
- Commits in English, imperative, short.
- Avatars: original drawings or CC0 only, OFL fonts.

## Reporting a vulnerability

Not in a public issue: see [SECURITY.md](SECURITY.md).

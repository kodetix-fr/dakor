# Dakor

A local control tower for the Claude Code sessions running in parallel on your machine.

With five or ten sessions open, the bottleneck is no longer the agent, it is you: a session sits blocked
on a permission and nobody notices, approving means finding the right terminal first, a finished session
waits unread for an hour, an auto mode denial goes unseen. Dakor puts all of them on one page and
lets you answer from there.

- **What waits for you, where it is**: permissions, questions, plan approvals and auto mode denials light
  up their session's line in its group (red for an infrastructure write, orange otherwise), each with the
  full command; `j` goes from one to the next. An infrastructure write shows its environment (production,
  staging, local, or unknown, handled like production) and its button only wakes a second after the card shows.
- **Answer from the page or the terminal**: Claude Code keeps its own dialog open, the first answer wins.
  Every answer can be taken back for 5 seconds, the session still on screen.
- **Every session at a glance**: one line each that never moves, its state in a colour and an icon
  (waiting, answered, to read, working, idle), asleep and stopped apart; in groups you make, with each
  one's context, cost, memory and your quota.
- **One session in full**: its thread told turn by turn (what you asked, what it did, what it answered,
  how each permission was settled), its plan, the files it changed, tests, commits, subagents and
  workflows, the artifacts it published.
- **Sessions that live in the page**: start or resume one and it runs in a real terminal drawn on the
  page. Write to any session, paste images and files, send a saved prompt with a shortcut, interrupt or
  stop it, rename it, change its model.
- **Fewer interruptions**: permission rules suggested from what you approved by hand. Dakor shows
  them; it never writes your settings.

Claude Code only, local only, one binary with no dependencies, Linux, macOS and Windows. A light theme and a dark
one, English and French.

## Try it

Rust stable, 1.88 or later.

```sh
cargo build --release
target/release/dakor
```

Dakor runs without a window (`dakor --foreground` keeps it in your terminal) and opens the page
in your browser, signed in. `dakor open` opens it again, or signs another browser in. On Windows it
leaves an icon in the notification area: a click opens the page, a right click offers "Open Dakor",
"Stop all terminals" and "Quit Dakor".

To work on Dakor from one of its own terminals: `cargo build --release` there, then restart it from
the page. It runs from a copy, so the build is never locked, and the restart runs the new binary. An
edit of the page alone needs no build: reload it.

Connect a session by passing it Dakor's hooks, and the companion mod for usage figures, messages and
stop:

```sh
claude --settings ~/.dakor/hooks.json --plugin-dir /absolute/path/to/dakor/mod
```

Its requests now show on the page as well as in its terminal. With Dakor stopped, the session behaves
as usual. Sessions started from the page are connected already.

## Install for every session

A step to take once you trust the tool. Dakor only installs hooks that stay silent when it is not
running.

```sh
dakor install --dry-run   # what would change in ~/.claude/settings.json
dakor install             # backup, then add dakor's hooks next to yours
```

Then, in Claude Code, `/plugin install dakor --marketplace kodetix-fr/dakor` installs the
companion mod (from a clone: `claude plugin marketplace add <this folder>`, then
`claude plugin install dakor@dakor`). Sessions started afterwards are connected.
`dakor install --remove` and `claude plugin uninstall dakor@dakor` undo it.

### Plan approvals

A plan approved in the chat leaves the session idle, which looks like a session that is done. To see it
on the page, ask Claude in your `CLAUDE.md` to present plans with `AskUserQuestion` (options GO / No),
with the commands, risks and rollback in the option descriptions.

### Environments

Tell Dakor how your production looks in `~/.dakor/environments.json`:

```json
{ "prod": ["-prd", "db-prod", "--context prod"], "staging": ["-stg", "-n staging"] }
```

A remote write that matches nothing is treated as production.

## Safety

An "Allow" button is a right to run code on your machine, so:

- Dakor listens on `127.0.0.1` only and checks `Host` and `Origin`; at home, the Settings can open it to
  a phone on the same network until you close it or Dakor restarts (not encrypted: never on a network you
  do not trust);
- the secret your sessions can read only lets them report events: the page needs a browser session,
  obtained through a single-use link, so a session cannot approve its own request;
- the page runs only its own script, under a strict content security policy;
- on a Claude Code version it was not checked against, Dakor allows nothing and says to decide in
  the terminal.

Details, and the limits accepted: [docs/how-it-works.md](docs/how-it-works.md).

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --check
```

The page is `public/index.html`, read from the repository at each load: edit it and reload. Run a test
instance next to your own with `DAKOR_HOME` and `DAKOR_PORT` set. Changes go in the `Unreleased`
section of [CHANGELOG.md](CHANGELOG.md).

To release, rename `Unreleased` to the version (`## 0.2.0`), set it in `Cargo.toml`, commit, then tag
`v0.2.0` and push the tag: CI builds the Linux, macOS and Windows binaries and publishes them with that section
as notes.

Before a pull request: [CONTRIBUTING.md](CONTRIBUTING.md). A vulnerability is reported privately:
[SECURITY.md](SECURITY.md).

## License

MIT. Dakor is made by [Kodetix](https://kodetix.fr), a French studio building web and mobile applications.

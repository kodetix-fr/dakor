# Changelog

## Unreleased

- **The page never scrolls**: it is exactly the height of the window, and the terminal takes what is left
  of it, so its last line is no longer cut at the bottom.

## 0.1.0

First public release.

- **One page for every session**: the permissions, questions, plan approvals and auto mode denials of the
  Claude Code sessions running on the machine, each on its session's line with the full command. Answer
  from the page or from the terminal, the first answer wins; an answer can be taken back for 5 seconds.
- **Risk at a glance**: a request is a read, a write or an infrastructure write, with its environment
  (production, staging, local, or unknown, handled like production) read from
  `~/.dakor/environments.json`. The button of an infrastructure write wakes a second after its card shows.
- **Every session on one line**: waiting, answered, to read, working, idle, asleep or stopped; in groups
  made by hand, with each session's context, cost and memory, and the quota.
- **One session in full**: its thread turn by turn (what was asked, what it did, what it answered, how
  each permission was settled), its plan, the files it changed, tests, commits, subagents, workflows and
  published artifacts.
- **Sessions that live in the page**: start or resume one in a real terminal drawn on the page; write to
  any session, paste images and files, send a saved prompt, interrupt or stop it, rename it, change its
  model, mode and effort. A restart of Dakor reopens them.
- **Suggested permission rules**, from what was approved by hand. Dakor shows them and never writes
  settings by itself.
- **The companion mod**: reports a session's usage, shows under its prompt what waits, delivers the
  messages typed in the page (a slash command runs as one) and says when the session refused one, and
  stops the session when asked.
- **`dakor install`** adds Dakor's hooks to the user's settings next to the ones already there, after a
  backup; `--dry-run` shows the change, `--remove` takes them out. The hooks stay silent when Dakor is
  not running.
- **Safety**: `127.0.0.1` only, `Host` and `Origin` checked; the secret sessions can read only reports
  events, a browser signs in through a single-use link; a strict content security policy, text from
  sessions never read as markup; sessions are denied Dakor's own folder; on a Claude Code version it was
  not checked against, Dakor allows nothing and says to decide in the terminal.
- **Without a window**: Dakor runs in the background from a copy of its binary, so a build is never
  locked. On Windows an icon in the notification area opens the page, stops the terminals or quits.
- **Keyboard and reading**: single-key shortcuts that can be switched off, a search with Ctrl K, focus
  kept when the board redraws, a search dialog a screen reader can follow. English and French, twenty
  skins, avatar packs.
- **One binary, no dependency**, for Linux, macOS and Windows. A release carries the SHA-256 of its
  binaries and a build provenance attestation.

# Changelog

## Unreleased

- **Fixed**: with a browser extension that watches pages (a password manager), the tab kept every element
  the page had drawn and replaced, and its memory grew by gigabytes in a day. The bar, the queue, the
  panel and the thread now keep what did not change.
- **Faster**: the detail of a session with hundreds of subagents answers more than twice as fast, and no
  longer reads its whole transcript again now and then.
- **Fixed**: a tab showing a busy terminal grew by tens of megabytes a minute, up to more than 10 GB after a
  night, until the browser was unusable. The terminal is now drawn with WebGL.
- **Fixed**: with the terminal drawn with WebGL, the browser's memory still grew, by gigabytes over two
  days: the image kept of each character in each colour is now dropped when there are too many.
- **Fixed**: on a phone, closing the keyboard with Android's back button left the header and the tabs
  hidden, with no way back to the queue.
- **Fixed**: the page froze, keys no longer reaching the terminal, on a session with hundreds of
  subagents. Its detail was asked again at every update while the last answer was still coming, and
  the server read all its transcripts again each time.
- **Lighter page**: the ring that pulses on a session that waits fades as an opacity instead of
  animating a shadow, and the background gradients no longer repaint at every scroll or redraw. A tab
  left open with several sessions waiting kept a browser process busy on drawing alone.
- **Fixed**: opening the local network twice at once (a double click, or closing then opening again)
  no longer fails with "only one use of each socket address" (os error 10048). The lists of the page
  (group, model, mode) open in the theme's colours, not in light grey on the dark theme. The local
  network's panel in the Settings follows the server: opened or closed from elsewhere, it shows it.
- **Made for a phone**: the header and the session's head fit on one line each, a session opens on its
  thread, larger to read, with the message field under it, under the terminal too. While typing, the
  keyboard lifts the field and the header steps aside. A terminal shared with the computer takes back
  its size on the screen in use.
- **A login link waits for its button**: opening it shows one button, which signs the browser in. A phone's
  QR reader or a link preview that opened it first no longer spends it, which left the phone signed out.
- **A phone at home**: the Settings can open Dakor to the local network, to follow and answer the
  sessions from a phone on the same network; the phone signs in by scanning the QR code the page
  shows, or through its link. Closed
  from the same place, or by any restart; a mark in the header says it is open. Not encrypted: at home
  only.
- **A hidden tab rests**: while the page's tab is hidden it no longer reads the open session every 3 s
  nor redraws the board on every change; its title and its notifications still follow what waits, and
  it catches up as soon as it shows.
- **Lighter on the machine**: `claude agents` (about half a second of processor time a run) is no longer
  run every 2 s but when a session's status file or transcript moved, a hook came or a tab shows again,
  and at least every 30 s; a hidden tab slows it down as if no page were open. Transcripts are parsed
  only from where the last reading stopped, without keeping their records, for the session's detail and
  the suggested rules alike. git is asked for a session's files at most every 15 s.
- **A new look, made for work**: glass panels in a light theme and a dark one (or as the system is), in
  place of the twenty skins. The avatars, their packs and the seasonal costumes are gone: a session's
  state is a tile, its icon in the state's colour. One font, Geist, and Geist Mono for commands.
- **What waits for you, in a column**: every request and turn to read, answered from
  there when one click is enough (allow or deny, retry, validate); the column goes away when nothing waits.
  The header names a count only when it is not zero.
- **Thread and Terminal first**: a segmented control at the top of the session, `t` from one to the
  other. The card of what the session needs sits above both, shrunk over the terminal until opened; the
  Action tab is gone.
- **The folded board keeps the names**: the rail shows the groups and the whole name of each session,
  with the asleep, stopped and ignored drawers, instead of a column of avatars.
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

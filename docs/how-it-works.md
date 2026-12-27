# How Dakor works

What Dakor reads, what it sends, what it refuses, and why. The README says what it does and how to
run it; this page is for anyone who changes it or wants to know what an "Allow" on the page goes through.

## The parts

- **One binary** (`src/`), Rust stable, standard library only, for Linux, macOS and Windows. It serves the page
  on `127.0.0.1`, receives Claude Code's hooks, polls `claude agents --json`, reads transcripts, runs the
  sessions started from the page in pseudo-terminals, and keeps its state in `~/.dakor/` (or
  `DAKOR_HOME`). Started without a window, it runs from a copy in `~/.dakor/run/`: Windows locks
  a running binary, and the copy leaves the built one free for `cargo build`. A restart from the page
  copies the binary it was started from again, so it runs the new build. On Windows, `build.rs` puts
  `public/dakor.ico` (the favicon, drawn at six sizes) in the binary, writing the resource file
  itself rather than calling `rc.exe` or a crate. On Windows too, `src/tray.rs` keeps an icon in the
  notification area (a click opens the page, a right click shows "Open Dakor", "Stop all terminals" and
  "Quit Dakor", the last two after a question); it opens no connection and reads nothing, and is taken
  off when Dakor stops. A Dakor started with `DAKOR_HOME` shows none: a test server's icon
  could not be told from the live one's.
- **The page** (`public/index.html`): plain HTML, CSS and JS in one file, built into the binary and read
  from the repository while it is there, so editing it needs no rebuild. Updates arrive over server-sent
  events.
- **Hooks** of type `http`, posted to `/hook/<event>`: permissions, questions, plan approvals, auto mode
  denials, subagents. Never `command` hooks: no process per event, and a stopped Dakor is a refused
  connection, so Claude Code behaves as usual.
- **The companion mod** (`mod/`), a Claude Code plugin loaded in each session: usage figures, messages
  and slash commands typed on the page, interrupt and stop, a line under the prompt.
- **xterm.js 5.5.0** with its fit and WebGL addons, the only code not written for Dakor, frozen in
  `public/vendor/xterm/` with its licence and SHA-256, checked by a test, loaded only when a Terminal tab
  opens.

A crate would need a reason good enough to be written here. What one would give is written in the
repository instead, small and tested: an HTTP/1.1 subset, a JSON value that keeps key order (the user's
`settings.json` is rewritten in place), ISO 8601 dates, the system's random numbers, process tables,
ConPTY and `openpty` through the system's own functions, and the notification-area icon through
`Shell_NotifyIconW`, and the page opened in the default browser through `ShellExecuteW`.

## Where the data comes from

Checked on Claude Code 2.1.304 and later 2.1 releases. Internal files (transcripts, `~/.claude/sessions/`)
may change between versions: a documented source is preferred whenever one exists, and every read of
Claude Code's own files lives in `src/claude.rs`.

| Need | Source | Status |
|---|---|---|
| Sessions and their state | `claude agents --json`: `sessionId`, `name`, `cwd`, `pid`, `status` (busy, idle, waiting), `waitingFor`; run when something moved, at least every 30 s (below) | documented |
| When to ask `claude agents` | `~/.claude/sessions/<pid>.json`, rewritten when a session's status changes (not every session has one), and the transcript of each session without one; their dates looked at every 2 s while a page's tab shows, every 10 s otherwise; any hook, and a tab shown again, ask at once | observed |
| Approve a permission | `PermissionRequest` hook, answer `decision.behavior` allow or deny | tested |
| Answer a question, approve a plan | `PermissionRequest` on `AskUserQuestion`, `decision.updatedInput.answers` | tested |
| Change the mode | `updatedPermissions` with `setMode`, destination `session`, sent with an answer | tested |
| Auto mode denial | `PermissionDenied` hook, answer `retry: true` | documented, real payload not seen yet |
| Stop on error | `StopFailure` hook (`rate_limit`, `authentication_failed`...) | documented |
| End of a turn, read | `claude agents`: busy or waiting then idle is done, idle then busy is read; the last message from the transcript | observed |
| Thread, title, model | the transcript: prompts, text, `tool_use`, `tool_result.is_error`, `ai-title` records, `message.model` | observed |
| Who sent a message | a user entry's `origin.kind` (human, plugin, task notification, continuation); what the companion mod delivers carries `origin.name` `dakor` and is the user's own; a message sent mid-turn is an `attachment` of type `queued_command` (`prompt`, `origin`) | observed |
| Files changed | `git diff --numstat --relative HEAD` and untracked files in the session's folder, asked of git at most every 15 s per folder, while the session is shown and the page's tab is visible; outside a repository, the transcript's edit calls | tested |
| How a permission was settled | `permissionDecision` on tool results (`source: "user_temporary"` is a "yes, this once") | observed |
| Plan and current step | the last `TodoWrite` call of the transcript | observed |
| Tests, commits, merge request of a turn | the turn's `Bash` calls and their results | heuristic |
| Artifacts published | the transcript's `Artifact` calls and results | observed |
| Subagents | `SubagentStart` / `SubagentStop`; `<session>/subagents/agent-<id>.jsonl` and `.meta.json` | observed |
| Workflows | `<session>/subagents/workflows/<run>/journal.jsonl`; `toolUseResult.runId` links the call to its run; phases from the script's `meta.phases`; `<session>/workflows/<run>.json` once it ends | observed |
| Context, quota, cost | companion mod: `$.session.usage()` | tested |
| Message to a session | companion mod: `$.prompt.submit`; the first one of a session Dakor starts: `claude -- <text>` | tested |
| Slash command, model and effort for the next turn | companion mod, run as a command (`/rename`, `/model`, `/effort`, `/compact`) | tested |
| Permission mode, effort | read: the footer a session Dakor runs draws (`⏸ manual mode on`, `◐ medium · /effort`), else the `permission_mode` and `effort.level` of its last hook; set: Shift+Tab in its terminal, the footer awaited at each step, until the mode shows or the cycle comes round; effort through `/effort` | tested on 2.1.318 |
| Interrupt, stop | companion mod: `$.turn.abort`, `$.command.run('exit')`; in Dakor's own terminal: Escape, then `/exit` typed | tested (mod), not yet (terminal) |
| Memory of a session | its `pid` and children in the system's process table (Toolhelp32, `ps`), every 10 s | tested |
| A session going on under a new id | the same `pid` with another `sessionId` (`/clear`, `/resume`): same terminal, not always the same work | observed |
| The session a handoff continues | the first other session id in the message a plugin sent in the user's place | observed, one plugin |
| Claude Code version | `claude --version`, at start and every 10 minutes | tested |

A session's files live in `~/.claude/projects/<cwd with every non-alphanumeric character as "-">/`. A
transcript is parsed whole, on demand, and kept until its size changes.

## Hooks: who answers, who wins

Claude Code keeps its own dialog open while a hook holds a request. So Dakor can hold every request
without blocking anyone: the first answer wins, in the terminal or on the page. An answer given in the
terminal applies at once and a later one from Dakor is ignored; the hook's connection is not reliably
closed, so a request leaves the page on the first of: its connection closes, the session stops reporting
`waitingFor`, or a later event of that session arrives.

| Hook | Timeout | Why |
|---|---|---|
| `PermissionRequest` | a day | permissions, questions and plans; the terminal keeps its dialog meanwhile |
| `PermissionDenied` | 60 s | held only while a page is open, the time to decide on a retry |
| `StopFailure`, `SubagentStart`, `SubagentStop` | 5 s | answered at once |

Only hooks that stay silent while Dakor is stopped are installed: `Stop` and `UserPromptSubmit` print
an error in every session when nobody answers, so the end of a turn is read off `claude agents` instead.
Questions go through `PermissionRequest`, never a held `PreToolUse`, which would hide the terminal dialog
for as long as it waits. A free answer to a question goes back as a deny carrying the user's words, since
`AskUserQuestion` only accepts option labels.

Plan approvals become visible through one convention in the user's `CLAUDE.md`: present the plan with
`AskUserQuestion` (options GO / No), its commands, risks and rollback in the option descriptions.

`DAKOR_LOG=1` keeps every hook payload in `~/.dakor/hooks.jsonl`, to record the first real
`PermissionDenied`.

## The companion mod

Every 5 s the mod sends one request, `POST /mod/sync`, with the hook secret: the session's usage goes in;
the number of requests waiting and the messages queued for this session come back. It finds Dakor in
`endpoint.json`, written at start in `~/.dakor` (or in `DAKOR_HOME` when the session has it):
nothing to configure. With Dakor stopped (no endpoint file, or a refused connection) it shows nothing
and does nothing; a fault of its own goes to Claude Code's debug log.

Messages for a session queue up and are handed out one by one; the page shows a message as delivered
only once the mod took it. Taken is not yet in: the mod waits for `$.prompt.submit` or `$.command.run`,
and a message that was refused or failed goes back as `failed` in its next sync. Dakor then writes
an `instruction-failed` line in the journal and marks the instruction `failed` for the page. A message
runs as a slash command only when its first word is a command the session lists (`$.command.list`),
alone or followed by a space; anything else starting with a slash, a path for one, is a message. The
mod follows its session through `/clear` and `/resume`.

The mod says what it can do as a number, `mod`, in each sync: 1 (or none) syncs and hands messages over,
2 also stops its session, 3 also reports a message that did not go in. Sessions without the mod, or with
one older than a feature, are told apart on the page with what to do.

## Sessions in the page

A new task or a resumed session runs in a pseudo-terminal of Dakor's own (ConPTY on Windows,
`openpty` on macOS). Dakor starts `claude` itself, never a shell, with the session's name, model and
mode, and the hooks and mod when the user's settings lack them. The environment drops the markers of the
session that started Dakor, otherwise the new one would run as its child, with no transcript.

- The instruction of a new task is `claude`'s first prompt, after `--`: 8000 characters at most. When
  `claude` is a `.cmd` (an npm install), cmd.exe reads `" % ! ^ & | < >` and line breaks whatever the
  quoting, so such an instruction is refused with the reason.
- The last 512 KB of output are kept per terminal and streamed to the page; keys and size go back by POST.
  A page that reconnects gets them again and starts its screen over; the page keeps the last three
  terminals it showed open, so going back to one is instant.
- Images and documents pasted or dropped are kept in Dakor's folder under the system's temporary
  folder (outside `~/.dakor`, which sessions are denied), and their path goes in the text. On Linux and
  macOS that folder is closed to other users, and one that somebody else made there is refused.
- A session belongs to Dakor's process: stopping Dakor ends it. `~/.dakor/terminals.json`
  lists them, and the next start reopens each one with `claude --resume`. A restart from the page waits
  until they are idle (20 minutes at most, can be forced or cancelled).
- Folders are browsed in the page (the server lists subfolder names), never through a system dialog.

A session started elsewhere stays in its own terminal, shown and answered like the others.

## Groups and the life of a session

Groups are made by the user; a session never placed is in "No group". In a group, sessions are sorted by
name and never move: a request, an answer or the end of a turn changes the colour and the icon of their
line, not its place, so that the session just answered stays where the eye left it. The word goes in the
icon's title, for the pointer and for screen readers. A group shows how many requests wait in it on its
header, red when one of them is an infrastructure write, folded or not, and `j` or the bell opens the next
one and unfolds its group: a request is never hidden in a folded group. Nothing leaves on its own: a session that disappears from `claude agents` is kept as stopped, in
its group, with what it takes to resume it, until the user deletes it (its transcript is never touched).
One that goes on under a new id keeps its group and name. A session without a name is called after its
folder. Asleep: idle, nothing left to read, transcript untouched for 3 hours; "Close the asleep sessions"
quits them through their mod after saying how much memory it frees. Everything lives in
`~/.dakor/fleet.json`.

## Risk

`src/risk.rs` sorts a request into read, write or infrastructure write. It is a signal, not a guarantee:
the full command is one click away on the card, and an infrastructure write never adds a rule. The card
tells a shell command part by part: the chain is cut on `&&`, `||`, `;` and `|` outside quotes, a
here-document stays with the command that reads it, and each part gets a sentence from a table of known
programs ("Deletes .playwright-mcp", "Pushes to origin main") and its own class. A program out of the
table "runs <program>"; the part's class is still computed. What the agent says it does comes first,
marked as not checked. Typing `GO` was
dropped for a click: the danger it guarded against is a reflex, not an attacker (a session cannot answer
for itself, another site is stopped by `Origin`). So the button of an infrastructure write or a plan
wakes one second after its card came into the pane, a click meant for the card before falls in the
void, the key `a` takes two presses, and every answer can still be taken back for 5 seconds.

- The program word is normalised first (quotes, folder, `.exe`, `.cmd`, `.bat`, `.ps1`, case).
- An MCP tool whose name holds a writing verb is an infrastructure write: its server can reach a remote
  service.
- The environment comes from patterns the user declares in `~/.dakor/environments.json`, for example
  `{ "prod": ["-prd", "--context prod"], "staging": ["-stg"] }`; the card says which one matched. Nothing
  matched means unknown, handled like production. The repository ships no pattern.
- One splitter decides both the class and the card's parts, so they never disagree. A command that runs
  another inside it (`$(…)`, backticks, `<(…)`) is never a read, whatever its first word; a line continued
  with a backslash or a PowerShell backtick is one command.
- Tricky commands (PowerShell, POSIX, wrappers, MCP) are kept as tests.

Rules are suggested from approvals given by hand in the transcripts, three at least per rule. A rule is
a prefix and allows more than what was approved, so it is offered only for a single command (no `&&`,
`||`, `;`), for programs whose second word is a subcommand or that only read, never for open-ended
subcommands without a third word, subcommands that discard work, MCP tools that write, or infrastructure
writes. Dakor shows the rule to copy; it never writes settings.

## Security

An "Allow" button is a right to run code on the machine, so its credential must not be readable by the
agents it supervises.

- **Local only**: `127.0.0.1`, `Host` checked, `Origin` checked on every request that writes.
- **The local network, when asked**: the Settings of a page opened on this computer can open Dakor to
  a phone on the same network, at home. Dakor then also listens on the address this computer reaches
  the network with (the interface of the default route), only when it is a private one, and answers
  there under that address only, and only machines on the same /24. Neither the hook secret's routes nor
  the switch itself answer there. The phone signs in like any browser, through a single-use link the
  page shows, also as a QR code (`src/qr.rs`: version 4, level L, drawn by the page from an SVG path). It is never kept: a restart closes it, and closing it ends the pages and terminals that
  came through it. The traffic is not encrypted (TLS would take a crate): anyone who can read the
  network can take the phone's cookie, hence at home only, and a full-tunnel VPN would put the listener
  on the VPN's network instead.
- **Two secrets**. The hook secret (`~/.dakor/token`) opens `/hook/*`, `/mod/sync` and `/open` only;
  every connected session can read it, and it lets them report events, nothing more. A browser signs in
  through a single-use link (5 minutes, kept in memory only), spent by the one button of the
  page it opens and not by opening it (a QR reader or a link preview opens it first) and gets a session of its own, an
  `HttpOnly; SameSite=Strict` cookie stored as a SHA-256 in `browsers.json`, ended after 30 days unused.
  The cookie is named after the port (`dakor-47800`): browsers share cookies between the ports of a
  host, and two instances would otherwise sign each other's browser out.
  `dakor open` asks the running server to open the browser on a fresh link, never handed back to the
  caller.
- **Deny rules**: the settings Dakor writes deny Claude Code's file tools on Dakor's folder, so a
  session cannot slip a session of its own into `browsers.json`.
- **Content security policy**: only the page's own script and styles, through a nonce drawn at each load;
  no style attribute (xterm.js writes some, the colours of the terminal: the page turns them into the same
  styles through the CSSOM, which the policy allows, and leaves the frozen copy untouched); fonts served by
  Dakor with their OFL licences; nothing from another site. Text
  from sessions goes into the page as text, never as markup.
- **Claude Code versions**: outside the validated range the page and the server allow nothing, only deny,
  and say to decide in the terminal. Moving the range is a commit, after the end to end tests and a real
  permission.

Accepted limits: the deny rules cover Claude Code's file tools and the shell commands it recognises, not a
program that opens files itself once approved. A session holding the hook secret can post fake events or
make Dakor open a browser tab; none of that answers a request. The hook secret is not rotated, since
that would disconnect every running session; for the same reason a token file that holds no token stops
Dakor at start rather than being drawn again (an empty token would open the hook routes).

## Knowing when it does not know

- The page says its data is stale, and since when, once `claude agents` has failed for 15 s.
- A heartbeat every 15 s drops dead page streams, so the poll slows down once no page shows; a page
  says when its tab is hidden or shown again.
- `claude agents` costs about half a second of processor time a run: it is not run every 2 s but when a
  status file or a transcript says something moved, and at least every 30 s, so a failure to read it
  shows within that.
- Transcripts are read from where the last reading stopped, into the parser that read the earlier lines,
  for the session's detail and for the suggested rules alike: a long transcript is never read again
  whole while it grows.
- Each page and terminal stream is written by a thread of its own through a bounded queue: nothing that
  holds the board's lock ever waits on a page, and a page that stops reading is let go.
- A snapshot goes out when something changed, not at every poll; a tool's input of more than 100 000
  characters goes to the page cut, the board keeping it whole for the answer.
- Dakor's files are written aside and renamed over the old one: a stop in the middle never leaves
  half a file. A failure to save is said on the console, and so is a journal line that cannot be
  written or an error in a route that is more than a connection gone away.
- The journal of decisions keeps about 10 MB in two files.
- End to end tests run a fake Claude Code over real sockets: a permission held then allowed, answered in
  the terminal first, dropped by a restart, seen by two pages, refused for an unvalidated version.
- CI on Linux, macOS and Windows: fmt, clippy, tests, release build, and the mod loaded under Node; a
  security workflow (Semgrep, Gitleaks) on every pull request and every week.

## The look

Glass panels over a soft light, in a light theme and a dark one, or the one the system is in. The page is
laid out for the work, not for the show:

- **What waits for you**, in a column of its own: every request and every turn to read, with the answer that takes one click (allow or deny a read or a write, retry or keep a denial,
  validate a turn). An infrastructure write, a plan and a question open their card instead: they need
  reading, or the second press of `a`. A session to watch is not there: its line, the count in the
  header and its card say it already. The column goes away when nothing waits, and below 1280 px.
- **The board**, the sessions in their groups, folds into a narrow rail that keeps the group names and the
  whole name of every session, with their asleep, stopped and ignored drawers.
- **One session**, with the most width: Thread and Terminal first, as a segmented control (`t` goes from
  one to the other), Settings after them. What the session needs from you sits above both; over the
  terminal it shrinks to its first lines and its answers, which the keys still reach, until opened.
- A session's state is a tile: its icon in the state's colour (waiting, infrastructure, to watch, to read,
  working, asleep, idle). The colour never says it alone: the icon and its title do too.
- Two themes, styled only through CSS variables; tests check that no colour is written elsewhere and that
  every text and background pair, the state colours included, reaches a contrast of 4.5:1 in both. The
  translucent panels live in variables of their own, outside those pairs, which stay plain colours.
- Text in Geist, commands in Geist Mono.
- The logo, a radar echo and the check mark of a cleared flight, is the same in both themes.
- Every text comes from a dictionary, English and French; the server answers each error with its
  English sentence and a key the page translates. Both come from one type (`src/error.rs`) that every
  function whose error reaches the page returns, so none gets there without a key, and a test checks
  that every key is in the dictionary in both languages.
- Fonts under the SIL Open Font License; `prefers-reduced-motion` turns every animation off.

## Open questions

- The shape of a real `PermissionDenied`: never triggered yet, the documented one is handled.
- Channels (`claude/channel/permission`) as a relay beside the terminal: a research preview behind an
  organisation policy, and less needed since hooks and the dialog run in parallel.

## Out of scope

Other agent CLIs, cloud or desktop app sessions, access from another machine, anything that needs
administrator rights.

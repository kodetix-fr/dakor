# Security policy

## Supported versions

Only the latest release and the current `main` receive fixes. There is no
maintenance branch.

## Reporting a vulnerability

Report privately, not through a public issue: open the repository's
[**Security** tab](https://github.com/kodetix-fr/dakor/security/advisories/new)
and use *Report a vulnerability*. The report stays visible only to you and the
maintainers until a fix is published.

Useful in a report:

- what an attacker gains, and what they need to already have
- the affected file or code path
- the steps that demonstrate it, with the version of Dakor (shown in the page's
  Settings), of Claude Code, and the system

Expect an acknowledgement within a week. This is a small project maintained on
free time: there is no bounty, and fixes ship when they are ready. Please hold
public disclosure until a fix is out, or for 90 days, whichever comes first.

## Scope

Dakor is a local program. It listens on `127.0.0.1` only, has no account and no
telemetry, and makes no network request of its own. An "Allow" in its page is a
right to run code on the machine, so what protects that button is the heart of
the scope. [docs/how-it-works.md](docs/how-it-works.md#security) describes the
design and the limits it accepts.

In scope, and worth reporting:

- answering a permission request, or signing a browser in, without being the
  person at the browser: from a web page on another site, from another local
  user, or from a session Dakor supervises
- a session reaching what the hook secret is not meant to open (the page, a
  decision, a browser session), or reading or writing Dakor's own folder through
  Claude Code's file tools despite the deny rules
- markup or script from a session (a command, a file name, a transcript)
  interpreted by the page instead of shown as text, or anything that weakens the
  content security policy
- a request accepted with the wrong `Host` or without the expected `Origin`
- a command classified as a read when it writes, in a way that changes what the
  page shows as safe
- the supply chain of the repository: the workflows, the release binaries, and
  `public/vendor/` (xterm.js)

Out of scope: flaws in Claude Code itself or in xterm.js upstream (report them to
those projects, and tell us if Dakor is affected), access by someone who already
controls the user's account or browser profile, a program that opens files by
itself once you approved it, a session that holds the hook secret posting fake
events or opening a browser tab (an accepted limit: it answers nothing), what you
allow a session to do, findings from a scanner with no demonstrated impact, and
social engineering.

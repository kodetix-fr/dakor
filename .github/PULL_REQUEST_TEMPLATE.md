## What this changes

<!-- The behaviour before and after. Link the issue if there is one. If it is not covered by a test, what you tried by hand (system, Claude Code version, scenario). -->

## Why

<!-- The constraint or failure behind the change. -->

## Checklist

- [ ] `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` pass
- [ ] The logic added or changed has its tests, or the description above says what was tried by hand
- [ ] No crate added (or it was discussed in an issue, and its reason is in `docs/how-it-works.md`)
- [ ] No network access, no remote code, no markup built from session text
- [ ] `README.md` and `docs/how-it-works.md` still say what the code does
- [ ] `CHANGELOG.md` is up to date (the Unreleased section)
- [ ] No real project name, host name, path, session content or credential added to the repository

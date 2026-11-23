//! What Dakor starts: a session in one of its own terminals, those terminals as the page lists them
//! and as the next start reopens them, and Dakor itself, windowless or again for a restart.

use crate::board::Session;
use crate::error::PageError;
use crate::json::{Json, obj};
use crate::{App, FirstGroup, REPO, Restart, State, install, sys, terminal, terms};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use std::{fs, io, thread};

// Set for the Dakor a restart starts, which waits for the port instead of opening the page.
pub const RESTARTED: &str = "DAKOR_RESTARTED";
const RESTART_WAIT_MS: u64 = 20 * 60_000;
// The binary the windowless Dakor was copied from, which a restart copies again.
const SOURCE: &str = "DAKOR_SOURCE";

/// Starts the windowless Dakor from a copy of `source` under `~/.dakor/run`: Windows locks a
/// running binary, and the copy leaves `source` free for `cargo build` (a restart then runs the new build).
pub fn launch(app: &App, source: &Path, restarted: bool) -> io::Result<()> {
    let dir = app.home.join("run");
    fs::create_dir_all(&dir)?;
    // ponytail: copies still running (locked) or of another platform's name stay until a later start.
    for old in fs::read_dir(&dir)?.flatten() {
        let _ = fs::remove_file(old.path());
    }
    let copy = dir.join(format!("dakor-{}{}", sys::now_ms(), std::env::consts::EXE_SUFFIX));
    fs::copy(source, &copy)?;
    let mut cmd = std::process::Command::new(copy);
    sys::hidden(&mut cmd).arg("--foreground").env(SOURCE, source);
    if restarted {
        cmd.env(RESTARTED, "1");
    }
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    // Detached on purpose: the caller ends now, the background Dakor goes on.
    #[allow(clippy::zombie_processes)]
    cmd.spawn().map(drop)
}

/// A restart asked from the page: once it is due, a new Dakor starts and this one exits; the new one
/// reopens the terminals.
pub fn restart_when_idle(app: &App) {
    loop {
        thread::sleep(Duration::from_secs(2));
        let due = restart_due(&app.lock(), sys::now_ms());
        if !due {
            continue;
        }
        // ponytail: the new Dakor runs without a window; the old one's tab closes with it.
        let source = std::env::var_os(SOURCE).map_or_else(std::env::current_exe, |s| Ok(PathBuf::from(s)));
        match source.and_then(|source| launch(app, &source, true)) {
            Ok(()) => app.leave("restart"),
            Err(e) => {
                eprintln!("dakor: restart failed: {e}");
                app.lock().restart = None;
            }
        }
    }
}

/// Whether the restart asked from the page, if any, is for now: forced, or none of Dakor's own
/// sessions is in a turn, or it has waited 20 minutes.
fn restart_due(st: &State, now: u64) -> bool {
    let Some(Restart { since, forced }) = st.restart else { return false };
    let mine: Vec<&str> = st.terms.iter().filter_map(|t| t.get("session").str()).collect();
    let in_turn = st.board.sessions.iter().any(|s| mine.contains(&s.id.as_str()) && s.status.in_turn());
    forced || !in_turn || now.saturating_sub(since) > RESTART_WAIT_MS
}

/// What a session Dakor starts needs when the user's settings lack Dakor's hooks: its hooks file
/// and the companion mod (passing them twice would ask twice).
pub fn session_extra(app: &App) -> Vec<String> {
    let mut extra = Vec::new();
    if !install::read_settings(&install::user_settings()).is_ok_and(|x| install::installed(&x)) {
        extra.extend(["--settings".to_string(), app.home.join("hooks.json").display().to_string()]);
        let mod_dir = Path::new(REPO).join("mod");
        if mod_dir.is_dir() {
            extra.extend(["--plugin-dir".to_string(), mod_dir.display().to_string()]);
        }
    }
    extra
}

/// Starts a session in one of Dakor's own terminals; its group is placed once it shows up.
pub fn start_term(app: &Arc<App>, start: &terminal::Start, extra: &[String], group: Option<String>) -> Result<(), PageError> {
    start.check()?;
    let args = start.claude(extra);
    let launch = terms::Launch {
        name: start.name.clone(),
        cwd: start.cwd.clone(),
        model: start.model.clone(),
        mode: start.mode.clone(),
        group: group.clone(),
        resume: Some(start.resume.clone()).filter(|r| !r.is_empty()),
    };
    let back = app.clone();
    app.terms.start(&args[0], &args[1..], launch, move |_| back.update(|st| refresh_terms(&back, st)))?;
    app.update(|st| {
        if let Some(group) = group {
            // A session that never showed up within ten minutes will not take its group.
            let now = sys::now_ms();
            st.first_groups.retain(|_, first| now.saturating_sub(first.at) < 10 * 60_000);
            st.first_groups.insert(start.name.clone(), FirstGroup { group, at: now });
        }
        refresh_terms(app, st);
    });
    Ok(())
}

/// The terminals Dakor ran when it stopped, reopened on their sessions.
pub fn reopen_terms(app: &Arc<App>) {
    let saved = fs::read_to_string(app.home.join("terminals.json")).ok().and_then(|t| Json::parse(&t).ok()).unwrap_or(Json::Null);
    for t in saved.items() {
        let s = |k: &str| t.text(k).to_string();
        let start = terminal::Start { cwd: s("cwd"), name: s("name"), model: s("model"), mode: s("mode"), resume: s("session"), prompt: String::new() };
        if start.resume.is_empty() {
            continue;
        }
        let extra = session_extra(app);
        if let Err(e) = start_term(app, &start, &extra, t.get("group").str().map(String::from)) {
            eprintln!("dakor: could not reopen {}: {e}", start.name);
        }
    }
}

/// The page's list of terminals, each linked to its session by process id, and `terminals.json`, what
/// a next start of Dakor reopens.
pub fn refresh_terms(app: &App, st: &mut State) {
    let all = app.terms.all();
    let open: Vec<Open> = all.iter().map(|t| Open { id: &t.id, launch: &t.launch, pid: t.pid(), shown: t.shown() }).collect();
    let (rows, saved) = listed(&open, &st.board.sessions);
    st.terms = rows;
    let saved = saved.pretty();
    if saved != st.terms_saved {
        app.keep("terminals.json", &saved);
        st.terms_saved = saved;
    }
}

/// A terminal that runs: how it was started, its process, the mode and effort its footer shows.
struct Open<'a> {
    id: &'a str,
    launch: &'a terms::Launch,
    pid: u32,
    shown: (Option<&'static str>, Option<String>),
}

/// The terminals as the page lists them, and as `terminals.json` keeps them. A terminal's session is
/// the one its process runs; until it shows up, the one it was started on.
fn listed(open: &[Open], sessions: &[Session]) -> (Vec<Json>, Json) {
    let session_of = |t: &Open| sessions.iter().find(|s| s.pid == Some(t.pid));
    let rows = open.iter().map(|t| {
        obj([
            ("id", t.id.into()),
            ("name", t.launch.name.as_str().into()),
            ("cwd", t.launch.cwd.as_str().into()),
            ("mode", t.launch.mode.as_str().into()),
            ("shownMode", t.shown.0.into()),
            ("effort", t.shown.1.as_deref().into()),
            ("pid", u64::from(t.pid).into()),
            ("session", session_of(t).map(|s| s.id.as_str()).into()),
        ])
    });
    let saved = open.iter().map(|t| {
        let session = session_of(t);
        let mut row = t.launch.to_json(session.map(|s| s.id.as_str()).or(t.launch.resume.as_deref()));
        // Saved under the session's name of now: renamed since its start, it reopens under its new name.
        if let Some(name) = session.and_then(|s| s.name.as_deref()) {
            row.set("name", name.into());
        }
        row
    });
    (rows.collect(), Json::Arr(saved.collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::Status;
    use crate::testing::test_app;

    fn launch_of(name: &str, resume: Option<&str>) -> terms::Launch {
        terms::Launch { name: name.into(), cwd: "/work/orchard".into(), model: "opus".into(), mode: "plan".into(), group: Some("g1".into()), resume: resume.map(String::from) }
    }

    fn session(id: &str, pid: u32, name: &str, status: &str) -> Session {
        obj([("sessionId", id.into()), ("pid", u64::from(pid).into()), ("name", name.into()), ("status", status.into())]).into()
    }

    #[test]
    fn terminals_are_kept_under_their_session_and_its_name_of_now() {
        let launch = launch_of("orchard", None);
        let open = [Open { id: "t1", launch: &launch, pid: 41, shown: (Some("plan"), Some("high".into())) }];
        let (rows, saved) = listed(&open, &[]);
        assert_eq!(
            rows[0].to_string(),
            r#"{"id":"t1","name":"orchard","cwd":"/work/orchard","mode":"plan","shownMode":"plan","effort":"high","pid":41}"#,
            "just started: no session yet"
        );
        assert_eq!(saved.to_string(), r#"[{"name":"orchard","cwd":"/work/orchard","model":"opus","mode":"plan","group":"g1"}]"#);

        // Its session shows up, under the process the terminal started; another session is not its own.
        let sessions = [session("sess-quarry", 7, "quarry", "busy"), session("sess-orchard", 41, "orchard", "busy")];
        let (rows, saved) = listed(&open, &sessions);
        assert_eq!(rows[0].get("session").str(), Some("sess-orchard"));
        assert_eq!(saved.items()[0].get("session").str(), Some("sess-orchard"));

        // Renamed since its start: reopened under its new name, listed under the one it was started with.
        let (rows, saved) = listed(&open, &[session("sess-orchard", 41, "orchard-2", "idle")]);
        assert_eq!((rows[0].get("name").str(), saved.items()[0].get("name").str()), (Some("orchard"), Some("orchard-2")));

        // Started on a stopped session: kept under it until it shows up with its own.
        let resumed = launch_of("orchard", Some("sess-before"));
        let open = [Open { id: "t1", launch: &resumed, pid: 41, shown: (None, None) }];
        let (rows, saved) = listed(&open, &[]);
        assert_eq!((rows[0].get("session").str(), saved.items()[0].get("session").str()), (None, Some("sess-before")));
    }

    #[test]
    fn terminals_json_is_written_when_what_it_holds_changes() {
        let app = test_app();
        let file = app.home.join("terminals.json");
        let mut st = State::default();
        refresh_terms(&app, &mut st);
        assert_eq!(fs::read_to_string(&file).unwrap(), "[]", "no terminal: an empty list, nothing to reopen");
        assert!(st.terms.is_empty());
        fs::remove_file(&file).unwrap();
        refresh_terms(&app, &mut st);
        assert!(!file.exists(), "the same list is not written again");
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn a_restart_waits_for_dakor_s_own_sessions_unless_forced_or_too_long() {
        let asked = 1_000_000;
        let mut st = State { terms: vec![obj([("id", "t1".into()), ("session", "sess-orchard".into())])], ..State::default() };
        st.board.sessions = vec![session("sess-orchard", 41, "orchard", "busy"), session("sess-quarry", 7, "quarry", "busy")];
        assert!(!restart_due(&st, asked), "no restart was asked");

        st.restart = Some(Restart { since: asked, forced: false });
        assert!(!restart_due(&st, asked + 1), "its own session is at work");
        st.board.sessions[0].status = Status::Waiting;
        assert!(!restart_due(&st, asked + 1), "or waits for an answer");
        assert!(!restart_due(&st, asked + RESTART_WAIT_MS), "up to 20 minutes");
        assert!(restart_due(&st, asked + RESTART_WAIT_MS + 1), "not longer");

        st.restart = Some(Restart { since: asked, forced: true });
        assert!(restart_due(&st, asked + 1), "forced");

        st.restart = Some(Restart { since: asked, forced: false });
        st.board.sessions[0].status = Status::Idle;
        assert!(restart_due(&st, asked + 1), "idle: a session that is not Dakor's own does not hold it back");
    }
}

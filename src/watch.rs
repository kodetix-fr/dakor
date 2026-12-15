//! What Dakor keeps reading in the background, each in its own loop: `claude agents` with the end of
//! each transcript, the memory of each session, Claude Code's version.

use crate::board::{Session, Status};
use crate::json::{Json, obj};
use crate::launch::refresh_terms;
use crate::{App, claude, sys};
use std::path::Path;
use std::thread;
use std::time::Duration;

/// `claude agents` costs about half a second of processor time a run. What it would see move is looked
/// at every 2 s while a page shows, every 10 s otherwise (`claude::stamp`, a few file dates); it runs
/// when that moved, when a hook came or a page shows again, and at least every `AT_LEAST_MS`.
pub fn poll(app: &App) {
    let (mut seen, mut ran) = (None, 0);
    loop {
        let sessions: Vec<(String, String, Option<u32>)> = app.lock().board.sessions.iter().map(|s| (s.id.clone(), s.cwd.clone(), s.pid)).collect();
        let stamp = claude::stamp(&app.projects, &sessions);
        let now = sys::now_ms();
        let woken = std::mem::take(&mut app.lock().poll.wake);
        if woken || seen != Some(stamp) || now.saturating_sub(ran) >= AT_LEAST_MS {
            (seen, ran) = (Some(stamp), now);
            read_agents(app);
        } else {
            app.lock().ping(now);
        }
        let st = app.lock();
        let wait = Duration::from_secs(if st.shown() { 2 } else { 10 });
        if !st.poll.wake {
            drop(app.woken.wait_timeout(st, wait));
        }
    }
}

/// The longest `claude agents` goes unread: what no file says (a session gone without a word, how long
/// one has been quiet) shows within this.
const AT_LEAST_MS: u64 = 30_000;

/// One reading of `claude agents`, with the end of each transcript, onto the board.
fn read_agents(app: &App) {
    let list = claude::agents().map(|l| l.into_iter().map(|s| with_transcript(&app.projects, s.into())).collect::<Vec<_>>());
    let mut st = app.lock();
    let now = sys::now_ms();
    if list.is_some() {
        st.poll.good = now;
    } else {
        st.poll.failed = now;
    }
    st.ping(now);
    if let Some(list) = list {
        let known = st.board.connected.len();
        let before = st.board.sessions.clone();
        for id in st.board.sync(list, sys::now_ms()) {
            st.finish(&id, Json::empty());
        }
        let now_list = st.board.sessions.clone();
        let mut changed = st.fleet.observe(&before, &now_list, sys::now_ms());
        // A session started from the page goes in the group picked for it once it shows up.
        for s in &now_list {
            let Some(name) = s.name.as_deref() else { continue };
            if let Some(first) = st.first_groups.remove(name) {
                changed |= st.fleet.place(&s.id, Some(&first.group)).is_ok();
            }
        }
        refresh_terms(app, &mut st);
        if changed {
            app.keep_fleet(&st);
        }
        if st.board.connected.len() != known {
            app.keep_connected(&st);
        }
    }
    st.publish();
}

/// The memory of each session's processes, every 10 s: apart from the 2 s poll, a process
/// table takes a moment to read.
pub fn weigh(app: &App) {
    loop {
        let pids: Vec<(String, u32)> = app.lock().board.sessions.iter().filter_map(|s| Some((s.id.clone(), s.pid?))).collect();
        let bytes = sys::tree_memory(&pids.iter().map(|(_, p)| *p).collect::<Vec<_>>());
        app.update(|st| st.memory = pids.into_iter().filter_map(|(id, pid)| Some((id, *bytes.get(&pid).filter(|b| **b > 0)?))).collect());
        thread::sleep(Duration::from_secs(10));
    }
}

/// Claude Code's version every 10 minutes, against the range Dakor was checked with.
pub fn version(app: &App) {
    loop {
        if let Some(version) = claude::version() {
            app.update(|st| st.claude = Some(version));
        }
        thread::sleep(Duration::from_secs(600));
    }
}

/// The model of each session gives its avatar's accessory; its transcript's last write, how long it has
/// been idle; its last message, the text of a done card; the end of its transcript, what the last turn
/// left to check and whether it is looping or stalled.
pub fn with_transcript(projects: &Path, mut s: Session) -> Session {
    let cwd = Some(s.cwd.as_str()).filter(|c| !c.is_empty());
    if let Some(file) = claude::transcript_of(projects, &s.id, cwd) {
        let t = claude::read_tail(&file);
        s.model = t.model.clone();
        s.last_active = claude::last_write(&file);
        s.last_text = t.last_text.clone();
        s.title = t.title.clone();
        s.extra.set("branch", t.branch.as_deref().into());
        s.extra.set("facts", claude::facts(&t));
        let now = sys::now_ms();
        // The main loop waits while its subagents or its workflow work: the session is at work, and
        // its turn is not over until they are done.
        let at_work = claude::agents_at_work(&file, now);
        if at_work > 0 {
            s.extra.set("subagents", at_work.into());
            if s.status == Status::Idle {
                s.status = Status::Busy;
            }
        }
        let quiet = s.last_active.map(|ms| now.saturating_sub(ms));
        if let Some((tool, target, count)) = claude::recent_loop(&t, now) {
            s.extra.set("watch", obj([("kind", "loop".into()), ("tool", tool.into()), ("target", target.into()), ("count", count.into())]));
        } else if s.status == Status::Busy && at_work == 0 && quiet.is_some_and(|q| q > STALL_MS) {
            s.extra.set("watch", obj([("kind", "stall".into()), ("minutes", quiet.map(|q| q / 60_000).into())]));
        }
    }
    s
}

// A busy session that has not written to its transcript for this long is shown as stalled.
const STALL_MS: u64 = 10 * 60_000;

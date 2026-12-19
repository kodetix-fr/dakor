//! Dakor: the local control tower for Claude Code sessions.
//!   dakor                        serves the page and the hooks on 127.0.0.1, without a window
//!   dakor --foreground           the same, in the terminal it was started from
//!   dakor open                   opens the page, signed in, from the running Dakor
//!   dakor install [--dry-run] [--remove] [--settings <file>]
//!                                    adds Dakor's hooks to the user's settings
//! DAKOR_PORT (47800) and DAKOR_HOME (~/.dakor) move a test server out of the live one's way;
//! DAKOR_LOG=1 keeps every hook payload, to study a new event's shape.

mod auth;
mod board;
mod claude;
mod error;
mod fleet;
mod git;
mod http;
mod install;
mod json;
mod launch;
#[cfg(test)]
mod page;
mod persist;
mod pty;
mod qr;
mod risk;
mod routes;
mod sys;
mod terminal;
mod terms;
#[cfg(test)]
mod testing;
mod tray;
mod watch;

use board::Board;
use error::PageError;
use json::{Json, obj};
use launch::{RESTARTED, launch, reopen_terms, restart_when_idle};
use persist::{JOURNAL_MAX, append, rotate, save, token};
use routes::{StopAsked, prompts, route};
use std::collections::{HashMap, HashSet};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};

// The page's checks read the error keys from the crate's root.
#[cfg(test)]
use error::CODES;
use std::time::Duration;
use std::{fs, thread};

const HOST: &str = "127.0.0.1";
const PAGE: &str = include_str!("../public/index.html");
// While the repository the binary was built from is there, the page is read from it (no rebuild to see
// an edit) and the companion mod is loaded from it.
const REPO: &str = env!("CARGO_MANIFEST_DIR");
// The page's own script and styles only, marked with a nonce drawn for each load.
const NONCE: &str = "__NONCE__";

// The page's fonts and their licences, in the binary for a copy run without the repository.
const FONTS: [(&str, &[u8]); 4] = [
    ("geist-400-700.woff2", include_bytes!("../public/fonts/geist-400-700.woff2")),
    ("geist-OFL.txt", include_bytes!("../public/fonts/geist-OFL.txt")),
    ("geistmono-400-700.woff2", include_bytes!("../public/fonts/geistmono-400-700.woff2")),
    ("geistmono-OFL.txt", include_bytes!("../public/fonts/geistmono-OFL.txt")),
];

fn csp(nonce: &str) -> String {
    format!("default-src 'self'; script-src 'nonce-{nonce}'; style-src 'self' 'nonce-{nonce}'; font-src 'self'; img-src 'self' data:; frame-ancestors 'none'")
}

struct App {
    port: u16,
    /// The hook secret: hooks, companion mod, `dakor open`.
    token: String,
    /// `~/.dakor`: token, hooks.json, endpoint.json, browsers.json, journal.
    home: PathBuf,
    /// Claude Code's transcripts, one folder per project (`~/.claude/projects`).
    projects: PathBuf,
    state: Mutex<State>,
    /// Wakes the `claude agents` loop before its time: a hook came, a page shows again.
    woken: Condvar,
    /// The sessions running in Dakor's own terminals.
    terms: Arc<terms::Terms>,
}

/// What Dakor holds while it runs, behind one lock. What the page shows of it goes out with
/// `publish`: `App::update` for a change that is all there is to do, `publish` by hand where a change
/// also answers a hook call or saves a file on the way.
#[derive(Default)]
struct State {
    board: Board,
    auth: auth::Auth,
    /// Request id -> the hook call waiting for an answer.
    held: HashMap<String, mpsc::Sender<Json>>,
    /// The open pages (server-sent events), each with its browser.
    clients: Vec<(String, http::Feed)>,
    /// The browsers whose page says its tab is hidden: they still get every snapshot, but the poll
    /// slows down as if no page were open.
    /// ponytail: by browser, not by tab; two tabs of one browser count as the last one that spoke.
    hidden: HashSet<String>,
    /// The snapshot as last sent to the pages: the same one is not sent twice.
    last: String,
    /// Session -> the stop the page asked of it.
    stops: HashMap<String, StopAsked>,
    /// Session -> what its companion mod can do, as the mod says it (see `routes::MOD_UNNUMBERED`).
    /// ponytail: never pruned, a few bytes per session Dakor has seen since it started.
    mods: HashMap<String, u64>,
    /// Groups, stopped sessions, names (`~/.dakor/fleet.json`).
    fleet: fleet::Fleet,
    /// Session -> bytes of its processes, read every 10 s.
    memory: HashMap<String, u64>,
    /// The page's language, for the line under the prompt.
    lang: String,
    /// Dakor's terminals for the page: id, name, pid, session.
    terms: Vec<Json>,
    /// `terminals.json` as last written.
    terms_saved: String,
    /// A restart asked from the page.
    restart: Option<Restart>,
    /// The user's shortcuts, `~/.dakor/prompts.json`: `[{label, text}]`.
    prompts: Json,
    /// When this Dakor started, for the Settings.
    started: u64,
    /// `claude --version`, read every 10 minutes.
    claude: Option<String>,
    /// `claude agents`: its last readings.
    poll: Poll,
    /// The last heartbeat written to the page streams.
    pinged: u64,
    /// Session name -> the group picked when it was started from the page.
    first_groups: HashMap<String, FirstGroup>,
    /// When `environments.json` was last read.
    environments_at: Option<std::time::SystemTime>,
    /// Where Dakor also listens for the local network, when the page turned it on; never kept across a restart.
    lan: Option<SocketAddr>,
    /// The browsers that came in through it: their pages and terminals end when it is turned off.
    lan_browsers: HashSet<String>,
}

/// When `claude agents` last answered and when it last failed, in ms; whether it is to run now.
#[derive(Clone, Copy, Default)]
struct Poll {
    good: u64,
    failed: u64,
    wake: bool,
}

/// A restart asked from the page: since when, and whether it waits for Dakor's sessions to be idle.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Restart {
    since: u64,
    forced: bool,
}

/// The group picked for a session started from the page, and when: it takes it once it shows up.
struct FirstGroup {
    group: String,
    at: u64,
}

impl State {
    /// What the page gets: the board, the user's groups and language.
    fn snapshot(&self) -> Json {
        let mut snap = self.board.snapshot();
        snap.set("fleet", self.fleet.to_json());
        snap.set("memory", Json::Obj(self.memory.iter().map(|(id, b)| (id.clone(), (*b).into())).collect()));
        snap.set("lang", self.lang.as_str().into());
        snap.set("mods", Json::Obj(self.mods.iter().map(|(id, v)| (id.clone(), (*v).into())).collect()));
        snap.set("terms", Json::Arr(self.terms.clone()));
        snap.set("restart", self.restart.map(|r| r.since).into());
        snap.set("prompts", self.prompts.clone());
        let claude = self.claude.as_deref().map(|v| obj([("version", v.into()), ("validated", claude::validated(v).into())]));
        snap.set("claude", claude.unwrap_or(Json::Null));
        // The last good reading only matters once readings fail: sent every time, it would make every
        // snapshot new and every page redraw.
        let Poll { good, failed, .. } = self.poll;
        snap.set("poll", if failed > good { obj([("at", good.into()), ("failedAt", failed.into())]) } else { Json::empty() });
        snap.set("lan", self.lan.map(|a| a.to_string()).into());
        snap.set("version", obj([("version", env!("CARGO_PKG_VERSION").into()), ("commit", env!("DAKOR_COMMIT").into()), ("started", self.started.into())]));
        snap
    }

    fn publish(&mut self) {
        let data = self.snapshot().to_string();
        if data == self.last {
            return;
        }
        let msg = format!("data: {data}\n\n");
        self.clients.retain(|(_, c)| c.send(msg.as_bytes()));
        self.last = data;
    }

    /// A comment line on every page stream every 15 s: a dead one is dropped even when nothing changes,
    /// and the poll slows down once no page is left.
    fn ping(&mut self, now: u64) {
        if now.saturating_sub(self.pinged) < 15_000 {
            return;
        }
        self.pinged = now;
        self.clients.retain(|(_, c)| c.send(b": ping\n\n"));
    }

    /// Whether a page shows: open, and its tab not hidden.
    fn shown(&self) -> bool {
        self.clients.iter().any(|(me, _)| !self.hidden.contains(me))
    }

    /// Whether Claude Code's version, when known, is outside the validated range: nothing is allowed then.
    fn unvalidated(&self) -> Option<&str> {
        self.claude.as_deref().filter(|v| !claude::validated(v))
    }

    /// Answers a held hook call and takes the request off the board. `{}` means no decision: Claude
    /// Code carries on with its own dialog. The one way out that answers; `Board::end`, `settle` and
    /// `drop` only say what becomes of the request on the board.
    fn finish(&mut self, id: &str, out: Json) {
        self.board.end(id);
        if let Some(tx) = self.held.remove(id) {
            let _ = tx.send(out);
            self.say_held();
        }
    }

    /// Said in Dakor's own tab whenever it changes: stopping Dakor drops what it holds, and a
    /// dropped request is left to its terminal for good.
    fn say_held(&self) {
        println!("{}", held_line(&self.lang, self.held.len()));
    }
}

fn held_line(lang: &str, held: usize) -> String {
    match (lang, held) {
        ("fr", 0) => "rien en attente : Dakor peut être arrêté".into(),
        ("fr", n) => format!("{n} demande(s) en attente : arrêter Dakor maintenant les renvoie à leur terminal"),
        (_, 0) => "nothing held: Dakor can be stopped".into(),
        (_, n) => format!("{n} request(s) held: stopping Dakor now sends them back to their terminals"),
    }
}

impl App {
    fn lock(&self) -> MutexGuard<'_, State> {
        sys::lock(&self.state)
    }

    /// `claude agents` read now rather than at its next turn. Not under the lock.
    fn wake(&self) {
        self.lock().poll.wake = true;
        self.woken.notify_all();
    }

    /// Changes the state under its lock, then tells the pages.
    fn update<T>(&self, change: impl FnOnce(&mut State) -> T) -> T {
        let mut st = self.lock();
        let out = change(&mut st);
        st.publish();
        out
    }

    /// The groups changed: saved, and the pages told.
    fn fleet_changed(&self, st: &mut State) {
        self.keep_fleet(st);
        st.publish();
    }

    /// Ends every page stream before Dakor exits: on Windows a stream could outlive the process,
    /// leaving the page on a Dakor gone (seen on a restart, cause not found).
    fn hang_up(&self) {
        for (_, c) in self.lock().clients.drain(..) {
            c.close();
        }
        self.terms.forget_pages(|_| true);
        tray::remove();
    }

    /// Ends Dakor, and with it the sessions of its terminals, which its next start reopens. The one
    /// way out of a Dakor that serves: `why` ("quit", "restart") goes in the journal, the pages
    /// are hung up and the icon taken off.
    fn leave(&self, why: &str) -> ! {
        self.journal(obj([("kind", why.into())]));
        self.hang_up();
        std::process::exit(0)
    }

    fn base(&self) -> String {
        format!("http://{HOST}:{}", self.port)
    }

    /// The cookie's name carries the port: browsers keep cookies per host, not per port, and a test
    /// server signing a browser in under the same name signed it out of the live one.
    fn cookie(&self) -> String {
        format!("dakor-{}", self.port)
    }

    /// The sessions seen sending hooks, kept across restarts: after one, a session is still known to be
    /// connected before its next hook.
    fn keep_connected(&self, st: &State) {
        let ids = Json::Obj(st.board.connected.iter().map(|id| (id.clone(), Json::Bool(true))).collect());
        self.keep("connected.json", &ids.to_string());
    }

    fn keep_fleet(&self, st: &State) {
        self.keep("fleet.json", &st.fleet.to_json().pretty());
    }

    fn keep_browsers(&self, st: &State) {
        self.keep("browsers.json", &st.auth.to_json().pretty());
    }

    /// Saves one of Dakor's files; a failure is said, not swallowed.
    fn keep(&self, name: &str, text: &str) {
        if let Err(e) = save(&self.home.join(name), text) {
            eprintln!("dakor: could not save {name}: {e}");
        }
    }

    /// The browser behind a request: its session's digest, when its cookie is a live session.
    fn browser(&self, req: &http::Request) -> Option<String> {
        let id = req.cookie(&self.cookie())?;
        let mut st = self.lock();
        let (digest, changed) = st.auth.check(id, sys::now_ms());
        if changed {
            self.keep_browsers(&st);
        }
        digest
    }

    /// Opens the page in the default browser on a fresh single-use link, which never leaves Dakor
    /// for anything but the browser.
    fn open_page(&self) -> Result<(), PageError> {
        let link = self.lock().auth.link(sys::now_ms())?;
        Ok(sys::open_url(&format!("{}/?login={link}", self.base()))?)
    }

    /// Append-only journal of what was decided from the page; a failure is said, like `keep`'s, and the
    /// decision it could not record still stands.
    fn journal(&self, entry: Json) {
        if let Err(e) = self.try_journal(entry) {
            eprintln!("dakor: could not write the journal: {e}");
        }
    }

    fn try_journal(&self, entry: Json) -> io::Result<()> {
        let mut line = obj([("at", sys::iso(sys::now_ms()).into())]);
        for (k, v) in entry.entries() {
            line.set(k, v.clone());
        }
        let file = self.home.join("journal.jsonl");
        // Several threads journal: one at a time, or two rotations at once could drop the file before.
        static ONE: Mutex<()> = Mutex::new(());
        let _one = sys::lock(&ONE);
        // A rotation that failed does not keep the line out: the file only grows past its size meanwhile.
        let rotated = rotate(&file, JOURNAL_MAX);
        append(&file, &line).and(rotated)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let port = std::env::var("DAKOR_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(47800);
    let home = std::env::var_os("DAKOR_HOME").map_or_else(|| sys::home().join(".dakor"), PathBuf::from);
    let token = token(&home).unwrap_or_else(|e| fail(&e));
    let app = App { port, token, home, projects: claude::projects(), state: Mutex::default(), woken: Condvar::new(), terms: Arc::default() };
    match args.first().map(String::as_str) {
        // In place: what the windowless Dakor runs, and a way to watch it while working on it.
        Some("--foreground") => serve(Arc::new(app)),
        // No window to keep open: the same Dakor, detached; the page opens signed in. A second
        // one finds the first on its port and only opens the page.
        None => {
            let exe = std::env::current_exe().unwrap_or_else(|e| fail(&e.to_string()));
            launch(&app, &exe, false).unwrap_or_else(|e| fail(&e.to_string()));
            println!("Dakor runs in the background on {}; `dakor open` opens its page.", app.base());
        }
        Some("open") => {
            if !ask_open(&app) {
                fail(&format!("Dakor does not run on {} (start it with: Dakor)", app.base()));
            }
        }
        Some("install") => install::run(&args[1..], &app.base(), &app.token, &app.home).unwrap_or_else(|e| fail(&e)),
        Some("-h" | "--help" | "help") => {
            println!(
                "dakor                      serve the page and the hooks, without a window\ndakor --foreground         the same, in this terminal\ndakor open                 open the page, signed in\ndakor install [--dry-run] [--remove] [--settings <file>]"
            )
        }
        Some(other) => fail(&format!("unknown command: {other} (dakor --help)")),
    }
}

/// Asks the Dakor running on this port to open its page; whether it answered.
fn ask_open(app: &App) -> bool {
    let Ok(mut s) = TcpStream::connect((HOST, app.port)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
    let head = format!("POST /open HTTP/1.1\r\nHost: {HOST}:{}\r\nAuthorization: Bearer {}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", app.port, app.token);
    let mut answer = String::new();
    s.write_all(head.as_bytes()).is_ok() && io::Read::read_to_string(&mut s, &mut answer).is_ok() && answer.starts_with("HTTP/1.1 200")
}

fn fail(message: &str) -> ! {
    eprintln!("dakor: {message}");
    std::process::exit(1)
}

fn serve(app: Arc<App>) {
    // Started by a restart: the Dakor it replaces still holds the port for a moment.
    let restarted = std::env::var_os(RESTARTED).is_some();
    let mut bound = TcpListener::bind((HOST, app.port));
    for _ in 0..60 {
        match &bound {
            Err(e) if restarted && e.kind() == io::ErrorKind::AddrInUse => {
                thread::sleep(Duration::from_millis(250));
                bound = TcpListener::bind((HOST, app.port));
            }
            _ => break,
        }
    }
    let listener = match bound {
        Ok(l) => l,
        // Already running: a second `dakor` opens its page instead.
        Err(e) if e.kind() == io::ErrorKind::AddrInUse && ask_open(&app) => {
            println!("Dakor already runs on {}: its page opens in the browser.", app.base());
            return;
        }
        Err(e) => fail(&format!("{}: {e}", app.base())),
    };
    let hooks = install::session_settings(&app.base(), &app.token, &app.home);
    let endpoint = obj([("url", app.base().into()), ("token", app.token.as_str().into())]);
    // The companion mod reads where Dakor is from ~/.dakor/endpoint.json, wherever it is installed.
    for (name, text) in [("hooks.json", hooks.pretty()), ("endpoint.json", endpoint.to_string())] {
        save(&app.home.join(name), &text).unwrap_or_else(|e| fail(&format!("{name}: {e}")));
    }
    {
        let mut st = app.lock();
        // Groups were folders before groups made by hand: the old map is set aside, the user makes their own groups.
        let (old, kept) = (app.home.join("groups.json"), app.home.join("groups.json.old"));
        if old.exists() && !kept.exists() {
            let _ = fs::rename(&old, &kept);
        }
        let kept = |name: &str| json::read_object(&app.home.join(name));
        st.fleet = fleet::Fleet::load(&kept("fleet.json"));
        st.lang = kept("prefs.json").text("lang").to_string();
        st.board.connected = kept("connected.json").entries().iter().map(|(id, _)| id.clone()).collect();
        st.auth = auth::Auth::load(&kept("browsers.json"));
        st.prompts = prompts(&kept("prompts.json")).unwrap_or(Json::Arr(Vec::new()));
        st.started = sys::now_ms();
    }
    println!("Dakor on {}", app.base());
    // The first time, the browser opens by itself, and the link is printed in case it cannot; afterwards
    // browsers stay signed in across restarts, and no link lies around in this output.
    if app.lock().auth.is_empty() {
        let link = app.lock().auth.link(sys::now_ms()).unwrap_or_else(|e| fail(&e.to_string()));
        println!("sign your browser in (once, within 5 minutes): {}/?login={link}", app.base());
        let _ = app.open_page();
    }
    println!("open the page, or sign another browser in: dakor open");
    println!("hooks for a session: claude --settings {}", app.home.join("hooks.json").display());
    reopen_terms(&app);
    // A test server (its own DAKOR_HOME) shows no icon: it cannot be told from the live one's.
    if std::env::var_os("DAKOR_HOME").is_none() {
        tray::start(app.clone());
    }
    for background in [watch::poll, watch::weigh, watch::version, restart_when_idle] {
        let app = app.clone();
        thread::spawn(move || background(&app));
    }
    // ponytail: the first scan of every transcript takes a moment; done at start rather than on the first
    // journal view. Upgrade path: a cache on disk if it grows.
    let warm = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(3));
        claude::approvals(&warm.projects);
    });
    answer(&app, &listener, None);
}

/// Each connection of `listener` in its own thread. With `lan`, the local network's listener: it stops
/// once the page turned it off, and takes nobody from outside the network.
fn answer(app: &Arc<App>, listener: &TcpListener, lan: Option<SocketAddr>) {
    for stream in listener.incoming().flatten() {
        if let Some(at) = lan {
            if app.lock().lan != Some(at) {
                return;
            }
            if !stream.peer_addr().is_ok_and(|p| sys::neighbour(at.ip(), p.ip())) {
                continue;
            }
        }
        let app = app.clone();
        thread::spawn(move || {
            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            if let Ok(req) = http::Request::read(&stream) {
                let _ = stream.set_read_timeout(None);
                match route(&app, &stream, &req) {
                    Err(e) if !hung_up(&e) => eprintln!("dakor: {} {}: {e}", req.method, req.path),
                    _ => {}
                }
            }
        });
    }
}

/// Opening and closing the local network never overlap.
static LAN_CHANGE: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl App {
    /// Listens on the local network too, at the address this computer has there; again, the same address.
    fn lan_on(self: &Arc<Self>) -> Result<SocketAddr, PageError> {
        // One at a time: two requests (a double click) would both see it closed and both bind.
        let _one = LAN_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(at) = self.lock().lan {
            return Ok(at);
        }
        let ip = sys::local_ip().ok_or(PageError::NoLan)?;
        // Just closed: the listener it replaces lets go of the port a moment after its wake-up.
        let mut bound = TcpListener::bind((ip, self.port));
        for _ in 0..20 {
            match &bound {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {
                    thread::sleep(Duration::from_millis(50));
                    bound = TcpListener::bind((ip, self.port));
                }
                _ => break,
            }
        }
        let listener = bound?;
        let at = listener.local_addr()?;
        self.update(|st| st.lan = Some(at));
        let app = self.clone();
        thread::spawn(move || answer(&app, &listener, Some(at)));
        Ok(at)
    }

    /// Back to this computer alone: the listener ends, and so do the pages and terminals it served.
    fn lan_off(&self) {
        let _one = LAN_CHANGE.lock().unwrap_or_else(|e| e.into_inner());
        let (at, gone) = self.update(|st| {
            let gone = std::mem::take(&mut st.lan_browsers);
            st.clients.retain(|(who, c)| {
                let keep = !gone.contains(who);
                if !keep {
                    c.close();
                }
                keep
            });
            (st.lan.take(), gone)
        });
        self.terms.forget_pages(|b| gone.contains(b));
        // The listener waits in accept: a connection wakes it, and it sees it is off.
        if let Some(at) = at {
            let _ = TcpStream::connect_timeout(&at, Duration::from_secs(1));
        }
    }
}

/// Whether an error only says the other side went away (a page closed, a hook call given up, a read
/// that timed out): the everyday end of a connection, not worth a line.
fn hung_up(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(e.kind(), BrokenPipe | ConnectionReset | ConnectionAborted | UnexpectedEof | TimedOut | WouldBlock)
}

#[cfg(test)]
mod tests {
    use super::*;
    use testing::test_app;

    #[test]
    fn a_journal_that_cannot_be_written_is_said_and_stops_nothing() {
        let app = test_app();
        // A folder where the journal should be.
        fs::create_dir_all(app.home.join("journal.jsonl")).unwrap();
        assert!(app.try_journal(obj([("kind", "decision".into())])).is_err(), "the failure reaches the caller that prints it");
        app.journal(obj([("kind", "decision".into())])); // printed, not a panic
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn only_a_connection_that_went_away_is_not_worth_a_line() {
        use io::ErrorKind::*;
        for gone in [BrokenPipe, ConnectionReset, ConnectionAborted, UnexpectedEof, TimedOut, WouldBlock] {
            assert!(hung_up(&io::Error::from(gone)), "{gone:?}");
        }
        for said in [PermissionDenied, NotFound, InvalidData, Other] {
            assert!(!hung_up(&io::Error::from(said)), "{said:?}");
        }
    }

    #[test]
    fn the_tab_says_when_stopping_dakor_drops_requests() {
        assert_eq!(held_line("fr", 0), "rien en attente : Dakor peut être arrêté");
        assert!(held_line("en", 2).starts_with("2 request(s) held"));
    }
}

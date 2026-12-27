//! The page's HTTP routes, the hooks and the companion mod's calls.

use crate::board::{self, Kind};
use crate::error::PageError;
use crate::json::{self, Json, obj};
use crate::launch::{refresh_terms, session_extra, start_term};
use crate::persist::{append, journal_tail, save};
use crate::{App, FONTS, HOST, NONCE, PAGE, REPO, Restart, claude, csp, git, http, risk, sys, terminal};
use std::io;
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::time::Duration;
use std::{fs, thread};

fn error(s: &TcpStream, status: u16, e: &PageError) -> io::Result<()> {
    http::json(s, status, &e.to_json())
}

fn ok(s: &TcpStream) -> io::Result<()> {
    http::json(s, 200, &obj([("ok", true.into())]))
}

/// One request, answered: the guards every request passes, then the handler of its path.
pub fn route(app: &Arc<App>, s: &TcpStream, req: &http::Request) -> io::Result<()> {
    // Only our own host name: a page on another site cannot reach us through DNS rebinding.
    let host = req.header("host").unwrap_or("");
    let open = app.lock().lan;
    let Some(remote) = s.local_addr().ok().and_then(|at| arrival(host, app.port, at, open)) else {
        return http::respond(s, 421, &[], b"");
    };
    let path = req.path.as_str();
    let (get, post) = (req.method == "GET", req.method == "POST");

    // The hook secret: hooks, the companion mod, and `dakor open`. Never the page, never from the network.
    if post && (path.starts_with("/hook/") || path == "/mod/sync" || path == "/open") {
        return if remote { http::respond(s, 403, &[], b"") } else { with_secret(app, s, req) };
    }
    if get && let Some(name) = path.strip_prefix("/fonts/") {
        return embedded(s, &FONTS, "fonts", name);
    }
    if get && let Some(name) = path.strip_prefix("/vendor/xterm/") {
        return embedded(s, &VENDOR, "vendor/xterm", name);
    }
    if get && path == "/" {
        return page(app, s, req);
    }
    // A login link is spent by the button of its page, never by opening it: a phone's QR reader or a
    // link preview opens it first, and a GET that signed in would leave nothing for the browser.
    if post
        && path == "/"
        && let Some(link) = req.param("login")
    {
        if req.header("origin") != Some(format!("http://{host}").as_str()) {
            return http::respond(s, 403, &[], b"");
        }
        return sign_in(app, s, req, link);
    }

    let Some(me) = app.browser(req) else { return http::respond(s, 401, &[], b"") };
    if remote {
        app.lock().lan_browsers.insert(me.clone());
    }
    if get {
        return read_for_page(app, s, req, &me);
    }
    // Every write from the page: same origin only.
    if !post || req.header("origin") != Some(format!("http://{host}").as_str()) {
        return http::respond(s, 403, &[], b"");
    }
    let body = req.json();
    match path {
        "/api/decide" => decide(app, s, &body),
        "/api/start" => start(app, s, &body),
        "/api/instruct" => instruct(app, s, &body),
        "/api/prompts" => save_prompts(app, s, &body),
        "/api/groups" => groups(app, s, &body),
        "/api/place" => place(app, s, &body),
        "/api/forget" => forget(app, s, &body),
        "/api/prefs" => prefs(app, s, &body),
        "/api/browsers/sign-out" => sign_out(app, s, &body, &me),
        "/api/attach" => attach_file(s, req),
        "/api/restart" => restart(app, s, &body),
        "/api/quit" => quit(app, s),
        "/api/read" => read(app, s, &body),
        "/api/stop" => stop(app, s, &body),
        "/api/visible" => visible(app, s, &body, &me),
        // Opened and closed from this computer only.
        "/api/lan" if !remote => lan(app, s, &body),
        _ => match path.strip_prefix("/api/term/") {
            Some(rest) => term_post(app, s, rest, &body),
            None => http::respond(s, 404, &[], b""),
        },
    }
}

/// Whether a request is one Dakor answers, and if so whether it came from the local network: on
/// 127.0.0.1 under its own name, or on the local network's address while it is open, under that address.
fn arrival(host: &str, port: u16, at: SocketAddr, lan: Option<SocketAddr>) -> Option<bool> {
    if at.ip().is_loopback() {
        return (host == format!("{HOST}:{port}") || host == format!("localhost:{port}")).then_some(false);
    }
    (lan == Some(at) && host == at.to_string()).then_some(true)
}

/// The local network, opened or closed from the page. Open, it answers a login link for a phone, good
/// once and for 5 minutes, at the network's address.
fn lan(app: &Arc<App>, s: &TcpStream, body: &Json) -> io::Result<()> {
    if body.get("on").bool() != Some(true) {
        app.lan_off();
        return ok(s);
    }
    let at = match app.lan_on() {
        Ok(at) => at,
        Err(e) => return error(s, 409, &e),
    };
    let link = format!("http://{at}/?login={}", app.lock().auth.link(sys::now_ms())?);
    let qr = crate::qr::path(link.as_bytes());
    http::json(s, 200, &obj([("at", at.to_string().into()), ("link", link.into()), ("qr", qr.into())]))
}

/// What the hook secret opens: a hook event, the companion mod's sync, `dakor open`.
fn with_secret(app: &Arc<App>, s: &TcpStream, req: &http::Request) -> io::Result<()> {
    let bearer = req.header("authorization").and_then(|a| a.strip_prefix("Bearer ")).unwrap_or("");
    if !sys::same(bearer, &app.token) {
        return http::respond(s, 401, &[], b"");
    }
    match req.path.strip_prefix("/hook/") {
        Some(event) => hook(app, s, event, &req.json()),
        None if req.path == "/open" => open(app, s),
        None => mod_sync(app, s, &req.json()),
    }
}

fn open(app: &App, s: &TcpStream) -> io::Result<()> {
    match app.open_page() {
        Ok(()) => ok(s),
        Err(e) => error(s, 500, &e),
    }
}

const SIGNED_OUT: &str = "This browser is not signed in to Dakor, or its link was already used or is more than 5 minutes old.\nRun `dakor open` in a terminal: the page opens here, signed in.\n\nCe navigateur n'est pas connecté à Dakor, ou son lien a déjà servi ou date de plus de 5 minutes.\nLancez `dakor open` dans un terminal : la page s'ouvre ici, connectée.\n";

fn signed_out(s: &TcpStream) -> io::Result<()> {
    http::respond(s, 401, &[("content-type", "text/plain; charset=utf-8")], SIGNED_OUT.as_bytes())
}

/// The page, for a browser that is signed in; with a login link, the browser is signed in first.
fn page(app: &App, s: &TcpStream, req: &http::Request) -> io::Result<()> {
    if let Some(link) = req.param("login") {
        return sign_in_page(s, link);
    }
    if app.browser(req).is_none() {
        return signed_out(s);
    }
    let nonce = sys::random_hex(16)?;
    let page = fs::read_to_string(Path::new(REPO).join("public").join("index.html")).unwrap_or_else(|_| PAGE.to_string()).replace(NONCE, &nonce);
    let policy = csp(&nonce);
    http::respond(s, 200, &[("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("content-security-policy", &policy)], page.as_bytes())
}

/// What a login link opens: one button, which spends it. Only a link's own characters go in the page.
fn sign_in_page(s: &TcpStream, link: &str) -> io::Result<()> {
    if link.is_empty() || !link.bytes().all(|b| b.is_ascii_hexdigit()) {
        return signed_out(s);
    }
    let nonce = sys::random_hex(16)?;
    let page = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>Dakor</title>\
         <style nonce=\"{nonce}\">body{{margin:0;min-height:100vh;display:grid;place-items:center;font:18px system-ui,sans-serif}}button{{font:inherit;padding:16px 28px}}</style></head>\
         <body><form method=\"post\" action=\"/?login={link}\"><button type=\"submit\">Connecter ce navigateur à Dakor<br>Sign this browser in to Dakor</button></form></body></html>"
    );
    http::respond(s, 200, &[("content-type", "text/html; charset=utf-8"), ("cache-control", "no-store"), ("content-security-policy", &csp(&nonce))], page.as_bytes())
}

/// A login link, good once: the browser gets its session cookie and is sent to the page.
fn sign_in(app: &App, s: &TcpStream, req: &http::Request, link: &str) -> io::Result<()> {
    let mut st = app.lock();
    if !st.auth.redeem(link, sys::now_ms()) {
        return signed_out(s);
    }
    let id = st.auth.sign_in(req.header("user-agent").unwrap_or(""), sys::now_ms())?;
    app.keep_browsers(&st);
    // ponytail: 400 days, the most a browser keeps a cookie; Dakor ends the session after 30 unused.
    let cookie = format!("{}={id}; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000", app.cookie());
    http::respond(s, 303, &[("location", "/"), ("set-cookie", &cookie)], b"")
}

/// What the page reads, for the browser `me`.
fn read_for_page(app: &Arc<App>, s: &TcpStream, req: &http::Request, me: &str) -> io::Result<()> {
    let path = req.path.as_str();
    // What a terminal draws, from what it kept.
    if let Some(id) = path.strip_prefix("/api/term/") {
        return if app.terms.attach(id, me, s)? { Ok(()) } else { error(s, 404, &PageError::NoTerminal) };
    }
    if let Some(id) = path.strip_prefix("/api/session/") {
        return session(app, s, id);
    }
    match path {
        "/events" => events(app, s, me),
        "/api/folders" => http::json(s, 200, &folders(req.param("path").unwrap_or(""))),
        "/api/browsers" => http::json(s, 200, &app.lock().auth.list(me)),
        "/api/journal" => journal(app, s),
        // Nothing the page reads: refused as a write that is not one.
        _ => http::respond(s, 403, &[], b""),
    }
}

/// The page's stream: the snapshot of now, then each new one.
fn events(app: &App, s: &TcpStream, me: &str) -> io::Result<()> {
    http::events(s)?;
    // Snapshots can be large: a few in the queue, then a page that does not read is let go.
    let feed = http::Feed::new(s, 8)?;
    let mut st = app.lock();
    if feed.send(format!("data: {}\n\n", st.snapshot()).as_bytes()) {
        st.clients.push((me.to_string(), feed));
    }
    Ok(())
}

/// What the page shows of one session when it is opened: its transcript, and its folder as git sees it.
fn session(app: &App, s: &TcpStream, id: &str) -> io::Result<()> {
    let cwd = app.lock().board.session(id).map(|s| s.cwd.clone()).filter(|c| !c.is_empty());
    // No transcript yet (nothing sent to a session just started): nothing to show, not an error.
    let mut detail = claude::detail(&app.projects, id, cwd.as_deref()).unwrap_or(Json::Null);
    if let Some(files) = cwd.as_deref().filter(|_| !detail.is_null()).and_then(|c| git::recent(c, sys::now_ms())) {
        detail.set("files", files);
    }
    http::json(s, 200, &detail)
}

/// The last decisions, and the rules the approvals given by hand suggest.
fn journal(app: &App, s: &TcpStream) -> io::Result<()> {
    let rules: Vec<Json> = risk::suggest(&claude::approvals(&app.projects), 3).iter().map(risk::Suggestion::to_json).collect();
    http::json(s, 200, &obj([("decisions", Json::Arr(journal_tail(&app.home.join("journal.jsonl"), 200))), ("rules", Json::Arr(rules))]))
}

/// Whether the page's tab shows: a hidden one slows the poll down as if no page were open, and one
/// shown again has the sessions read at once.
fn visible(app: &App, s: &TcpStream, body: &Json, me: &str) -> io::Result<()> {
    let shown = body.get("visible").bool() != Some(false);
    {
        let mut st = app.lock();
        if shown {
            st.hidden.remove(me);
        } else {
            st.hidden.insert(me.to_string());
        }
    }
    if shown {
        app.wake();
    }
    ok(s)
}

/// An instruction for a session, handed to its companion mod on its next sync.
fn instruct(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let (session, text) = (body.text("session"), body.text("text").trim());
    if session.is_empty() || text.is_empty() {
        return error(s, 400, &PageError::Instruct);
    }
    app.lock().board.instruct(session, text, sys::now_ms());
    app.journal(obj([("kind", "instruction".into()), ("session", session.into()), ("text", text.chars().take(500).collect::<String>().into())]));
    app.lock().publish();
    ok(s)
}

/// The user's shortcuts, the whole list at once.
fn save_prompts(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let list = match prompts(body.get("prompts")) {
        Ok(list) => list,
        Err(e) => return error(s, 400, &e),
    };
    if let Err(e) = save(&app.home.join("prompts.json"), &list.pretty()) {
        return error(s, 500, &e.into());
    }
    app.update(|st| st.prompts = list);
    ok(s)
}

/// The user's groups: `create` (name), `rename` (id, name), `delete` (id).
fn groups(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let (id, name) = (body.text("id"), body.text("name"));
    let mut st = app.lock();
    let done = match body.get("action").str() {
        Some("create") => st.fleet.create(name).map(drop),
        Some("rename") => st.fleet.rename(id, name),
        Some("delete") => st.fleet.delete(id).then_some(()).ok_or(PageError::NoGroup),
        _ => Err(PageError::Action),
    };
    if let Err(e) = done {
        return error(s, 400, &e);
    }
    app.fleet_changed(&mut st);
    ok(s)
}

/// A session into a group, or out of every group with no `group`.
fn place(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let session = body.text("session");
    let mut st = app.lock();
    if session.is_empty() {
        return error(s, 400, &PageError::WhichSession);
    }
    if let Err(e) = st.fleet.place(session, body.get("group").str()) {
        return error(s, 400, &e);
    }
    app.fleet_changed(&mut st);
    ok(s)
}

/// Forgets a stopped session in Dakor; Claude Code's transcript is not touched.
fn forget(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let session = body.text("session");
    let mut st = app.lock();
    if !st.fleet.forget(session) {
        return error(s, 400, &PageError::NotStopped);
    }
    app.fleet_changed(&mut st);
    drop(st);
    app.journal(obj([("kind", "forget".into()), ("session", session.into())]));
    ok(s)
}

/// The page's language, kept for the next start.
fn prefs(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let lang = body.text("lang");
    if !["en", "fr"].contains(&lang) {
        return error(s, 400, &PageError::Lang);
    }
    if let Err(e) = save(&app.home.join("prefs.json"), &obj([("lang", lang.into())]).pretty()) {
        return error(s, 500, &e.into());
    }
    app.update(|st| st.lang = lang.to_string());
    ok(s)
}

/// Signs one browser out (`id` as the Settings list it), or every other one.
fn sign_out(app: &App, s: &TcpStream, body: &Json, me: &str) -> io::Result<()> {
    let mut st = app.lock();
    let gone = st.auth.sign_out(body.get("id").str(), me);
    st.clients.retain(|(who, c)| {
        let keep = !gone.contains(who);
        if !keep {
            c.close();
        }
        keep
    });
    app.keep_browsers(&st);
    app.terms.forget_pages(|b| gone.iter().any(|g| g == b));
    if gone.iter().any(|g| g == me) {
        let cookie = format!("{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0", app.cookie());
        return http::respond(s, 200, &[("content-type", "application/json"), ("set-cookie", &cookie)], b"{\"ok\":true}");
    }
    http::json(s, 200, &obj([("ok", true.into()), ("signedOut", gone.len().into())]))
}

/// `/api/term/<id>/<action>`: keys typed in a terminal, its size, a permission mode set with Shift+Tab as
/// the terminal shows each step.
fn term_post(app: &Arc<App>, s: &TcpStream, rest: &str, body: &Json) -> io::Result<()> {
    let Some((id, action)) = rest.split_once('/').filter(|(id, _)| !id.is_empty()) else { return error(s, 404, &PageError::NoTerminal) };
    let found = match action {
        "input" => app.terms.input(id, body.text("data")),
        "resize" => {
            let size = |k: &str| body.get(k).num().map_or(0, |n| n.clamp(2.0, 500.0) as u16);
            app.terms.resize(id, size("cols"), size("rows"))
        }
        "mode" => {
            if let Err(e) = app.terms.set_mode(id, body.text("mode")) {
                return error(s, 409, &e);
            }
            app.update(|st| refresh_terms(app, st));
            Ok(true)
        }
        _ => Ok(false),
    };
    match found {
        Ok(true) => ok(s),
        Ok(false) => error(s, 404, &PageError::NoTerminal),
        // A terminal that refused the keys or the size: an answer, not a closed connection.
        Err(e) => error(s, 500, &e.into()),
    }
}

/// A file pasted or dropped in the page, kept where a session can read it: its path goes in the message.
fn attach_file(s: &TcpStream, req: &http::Request) -> io::Result<()> {
    match attach(req.header("x-name").unwrap_or("file"), req.body()) {
        Ok(path) => http::json(s, 200, &obj([("path", path.into())])),
        Err(e) => error(s, 400, &e),
    }
}

/// `start` waits for Dakor's own sessions to be idle, `force` restarts now, anything else gives up.
fn restart(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    app.update(|st| {
        st.restart = match body.get("action").str() {
            Some("start") => Some(Restart { since: sys::now_ms(), forced: false }),
            Some("force") => Some(Restart { since: st.restart.map_or(sys::now_ms(), |r| r.since), forced: true }),
            _ => None,
        }
    });
    ok(s)
}

/// Stops Dakor, which ends the sessions in its terminals; they are reopened at its next start.
fn quit(app: &Arc<App>, s: &TcpStream) -> io::Result<()> {
    ok(s)?;
    let app = app.clone();
    thread::spawn(move || {
        thread::sleep(Duration::from_millis(300));
        app.leave("quit");
    });
    Ok(())
}

/// The done card of a session was read.
fn read(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    app.update(|st| st.board.read(body.text("session")));
    ok(s)
}

/// Stops sessions through their companion mod: the running turn ends, and with `exit` the session quits.
fn stop(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let how = if body.get("exit").bool() == Some(true) { Stop::Exit } else { Stop::Interrupt };
    let ids: Vec<&str> = body.get("sessions").items().iter().filter_map(Json::str).collect();
    let mut st = app.lock();
    if ids.is_empty() || ids.iter().any(|id| st.board.session(id).is_none()) {
        return error(s, 400, &PageError::StopNone);
    }
    let now = sys::now_ms();
    for id in &ids {
        st.stops.insert(id.to_string(), StopAsked { how, at: now });
    }
    drop(st);
    app.journal(obj([("kind", "stop".into()), ("how", how.as_str().into()), ("sessions", Json::Arr(ids.iter().map(|&i| i.into()).collect()))]));
    ok(s)
}

// xterm.js and its fit addon, frozen with their licences.
const VENDOR: [(&str, &[u8]); 7] = [
    ("xterm.js", include_bytes!("../public/vendor/xterm/xterm.js")),
    ("xterm.css", include_bytes!("../public/vendor/xterm/xterm.css")),
    ("addon-fit.js", include_bytes!("../public/vendor/xterm/addon-fit.js")),
    ("addon-webgl.js", include_bytes!("../public/vendor/xterm/addon-webgl.js")),
    ("LICENSE-addon-webgl.txt", include_bytes!("../public/vendor/xterm/LICENSE-addon-webgl.txt")),
    ("LICENSE-xterm.txt", include_bytes!("../public/vendor/xterm/LICENSE-xterm.txt")),
    ("LICENSE-addon-fit.txt", include_bytes!("../public/vendor/xterm/LICENSE-addon-fit.txt")),
];

/// One of the files built into the binary (a font, xterm.js), by its exact name in `table`: from
/// `public/<folder>` of the repository while it is there, else from the binary.
fn embedded(s: &TcpStream, table: &[(&str, &[u8])], folder: &str, name: &str) -> io::Result<()> {
    let Some((_, built_in)) = table.iter().find(|(n, _)| *n == name) else { return http::respond(s, 404, &[], b"") };
    let bytes = fs::read(Path::new(REPO).join("public").join(folder).join(name)).unwrap_or_else(|_| built_in.to_vec());
    let kind = match name.rsplit('.').next() {
        Some("woff2") => "font/woff2",
        Some("js") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        _ => "text/plain; charset=utf-8",
    };
    http::respond(s, 200, &[("content-type", kind), ("cache-control", "max-age=86400")], &bytes)
}

/// A folder and its subfolders, for the start form's folder browser; the home folder by default. Names
/// only, hidden folders left out; no file is ever listed.
fn folders(path: &str) -> Json {
    let at = Some(PathBuf::from(path)).filter(|p| !path.is_empty() && p.is_dir()).unwrap_or_else(sys::home);
    let folder_name = |entry: fs::DirEntry| entry.file_type().is_ok_and(|t| t.is_dir()).then(|| entry.file_name().into_string().ok()).flatten();
    let shown = |name: &String| !name.starts_with('.');
    let mut names: Vec<String> = fs::read_dir(&at).map(|entries| entries.flatten().filter_map(folder_name).filter(shown).collect()).unwrap_or_default();
    names.sort_by_key(|n| n.to_lowercase());
    obj([
        ("path", at.display().to_string().into()),
        ("parent", at.parent().map(|p| p.display().to_string()).into()),
        ("folders", Json::Arr(names.into_iter().take(500).map(Json::from).collect())),
    ])
}

const MAX_ATTACHMENT: usize = 25 * 1024 * 1024;

/// Saves a pasted or dropped file in its own folder under the system's temporary one, outside
/// Dakor's folder, which sessions are denied; its path.
fn attach(name: &str, bytes: &[u8]) -> Result<String, PageError> {
    if bytes.is_empty() || bytes.len() > MAX_ATTACHMENT {
        return Err(PageError::File);
    }
    let name: String = http::decode(name, false).chars().map(|c| if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    let name = name.trim_start_matches('.');
    let name = if name.is_empty() { "file" } else { name };
    let dir = private_dir(&std::env::temp_dir().join("dakor-attachments"))?.join(sys::random_hex(8)?);
    let path = private_dir(&dir)?.join(name);
    fs::write(&path, bytes)?;
    Ok(path.display().to_string())
}

/// A folder only this user can enter. The system's temporary folder is shared on Linux: a folder someone
/// else made there, a link, or a folder left open to others is refused rather than written into, since a
/// session reads what is put there.
fn private_dir(dir: &Path) -> io::Result<PathBuf> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        match fs::DirBuilder::new().mode(0o700).create(dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        // Ours from an earlier start, with the rights of that time: closed now. Someone else's: refused.
        let closed = fs::symlink_metadata(dir)?.is_dir() && fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).is_ok();
        if !closed {
            return Err(io::Error::other(format!("{} is not a folder of this user alone", dir.display())));
        }
    }
    #[cfg(not(unix))]
    fs::create_dir_all(dir)?;
    Ok(dir.to_path_buf())
}

/// A hook call: answered at once, or held until the page decides, Claude Code gives up (timeout), or the
/// human answers in the terminal and the call is closed.
fn hook(app: &App, s: &TcpStream, event: &str, body: &Json) -> io::Result<()> {
    if std::env::var_os("DAKOR_LOG").is_some()
        && let Err(e) = append(&app.home.join("hooks.jsonl"), &obj([("at", sys::iso(sys::now_ms()).into()), ("event", event.into()), ("body", body.clone())]))
    {
        eprintln!("dakor: could not write hooks.jsonl: {e}");
    }
    // The user's environments, read again only when the file changed, and outside the lock: every hook
    // of every session comes through here.
    let file = app.home.join("environments.json");
    let at = fs::metadata(&file).and_then(|m| m.modified()).ok();
    let changed = (at != app.lock().environments_at).then(|| json::read_object(&file));
    let held = {
        let mut st = app.lock();
        if let Some(environments) = changed {
            st.board.environments = environments;
            st.environments_at = at;
        }
        let known = st.board.connected.len();
        let (request, ended) = st.board.hook(event, body, sys::now_ms());
        if st.board.connected.len() != known {
            app.keep_connected(&st);
        }
        for id in ended {
            st.finish(&id, Json::empty());
        }
        let held = match request {
            // Nobody to decide on a retry: an auto mode denial is not held, the session goes on at once.
            Some(r) if r.kind == Kind::Denied && st.clients.is_empty() => {
                st.board.end(&r.id);
                None
            }
            Some(r) => {
                let (tx, rx) = mpsc::channel();
                st.held.insert(r.id.clone(), tx);
                st.say_held();
                Some((r.id, rx))
            }
            None => None,
        };
        st.publish();
        held
    };
    // A hook says a session moved: its status as `claude agents` tells it is read now.
    app.wake();
    let Some((id, rx)) = held else { return http::json(s, 200, &Json::empty()) };
    // ponytail: the closed call is noticed once a second, so a request answered in the terminal leaves
    // the board up to a second late.
    s.set_nonblocking(true)?;
    loop {
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(out) => {
                s.set_nonblocking(false)?;
                return http::json(s, 200, &out);
            }
            Err(mpsc::RecvTimeoutError::Timeout) if !closed(s) => {}
            Err(_) => {
                let mut st = app.lock();
                if st.held.remove(&id).is_some() {
                    st.board.settle(&id, sys::now_ms());
                    st.say_held();
                    st.publish();
                }
                return Ok(());
            }
        }
    }
}

fn closed(s: &TcpStream) -> bool {
    match s.peek(&mut [0u8; 1]) {
        Ok(n) => n == 0,
        Err(e) => e.kind() != io::ErrorKind::WouldBlock,
    }
}

/// What a companion mod can do, as the number it sends in `mod` at each sync: 1 syncs and hands messages
/// over, 2 also stops its session when asked, 3 also says when a message it took did not go in. A mod
/// that sends no number is a 1: the page must not promise a stop it cannot do. The same scale is
/// `PROTOCOL` in mod/hooks/register.ts (what the mod says) and `modReady` in public/index.html (`>= 2`,
/// what the page asks before offering a stop).
pub const MOD_UNNUMBERED: u64 = 1;

/// The companion mod, every 5 s: its session's usage in, and the message it could not hand over since
/// its last sync, if any; what waits and an instruction out.
fn mod_sync(app: &App, s: &TcpStream, body: &Json) -> io::Result<()> {
    let session = body.text("session");
    if session.is_empty() {
        return error(s, 400, &PageError::SessionRequired);
    }
    let failed = Some(body.text("failed")).filter(|text| !text.is_empty());
    let (instruction, stop, waiting, here, lang) = app.update(|st| {
        let now = sys::now_ms();
        st.board.report(session, body.get("usage"), now);
        st.mods.insert(session.to_string(), body.get("mod").num().map_or(MOD_UNNUMBERED, |v| v as u64));
        if let Some(text) = failed {
            st.board.failed(session, text);
        }
        let instruction = st.board.take(session, now);
        let stop = st.stops.remove(session).and_then(|asked| still_meant(asked, now));
        (instruction, stop, st.board.requests.len(), st.board.requests.iter().filter(|r| r.session == session).count(), st.lang.clone())
    });
    if let Some(text) = failed {
        app.journal(obj([("kind", "instruction-failed".into()), ("session", session.into()), ("text", text.chars().take(500).collect::<String>().into())]));
    }
    // Delivered means taken by the mod; a mod of 3 and up says at its next sync when it did not go in.
    if instruction.is_some() {
        app.journal(obj([("kind", "instruction-delivered".into()), ("session", session.into())]));
    }
    if let Some(how) = stop {
        app.journal(obj([("kind", "stop-delivered".into()), ("how", how.as_str().into()), ("session", session.into())]));
    }
    let line = status_line(&lang, waiting, here);
    http::json(
        s,
        200,
        &obj([("waiting", waiting.into()), ("here", here.into()), ("instruction", instruction.into()), ("stop", stop.map(Stop::as_str).into()), ("line", line.into())]),
    )
}

/// How the page stops a session through its companion mod: the running turn ends, or the session quits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    Interrupt,
    Exit,
}

impl Stop {
    /// The word the companion mod and the journal get.
    fn as_str(self) -> &'static str {
        match self {
            Stop::Interrupt => "interrupt",
            Stop::Exit => "exit",
        }
    }
}

/// A stop asked of a session, and when.
#[derive(Clone, Copy)]
pub struct StopAsked {
    how: Stop,
    at: u64,
}

/// A stop is for the session as it ran when it was asked: one not picked up within a minute (no mod, the
/// session asleep) is dropped, so that it never ends the same session resumed later.
fn still_meant(asked: StopAsked, now: u64) -> Option<Stop> {
    (now.saturating_sub(asked.at) < 60_000).then_some(asked.how)
}

/// The line the companion mod shows under the prompt, in the page's language.
fn status_line(lang: &str, waiting: usize, here: usize) -> String {
    match (lang, waiting, here) {
        ("fr", 0, _) => "Dakor · rien ne t'attend".into(),
        ("fr", w, 0) => format!("Dakor · {w} t'attend{}", if w > 1 { "ent" } else { "" }),
        ("fr", w, h) => format!("Dakor · {w} t'attend{}, dont {h} ici", if w > 1 { "ent" } else { "" }),
        (_, 0, _) => "Dakor · nothing waiting".into(),
        (_, w, 0) => format!("Dakor · {w} waiting for you"),
        (_, w, h) => format!("Dakor · {w} waiting for you, {h} here"),
    }
}

/// A decision taken on the page: the hook call it answers gets it, the journal keeps it.
fn decide(app: &App, s: &TcpStream, decision: &Json) -> io::Result<()> {
    let id = decision.text("id");
    let mut st = app.lock();
    // The session and tool the page saw must be the request's: an answer never lands on another one.
    let same = |key: &str, ours: &str| decision.get(key).str().is_none_or(|theirs| theirs == ours);
    let Some(request) = st.board.request(id).filter(|r| same("session", &r.session) && same("tool", &r.tool)).cloned() else {
        return error(s, 410, &PageError::Gone);
    };
    let action = board::Action::parse(decision.text("action"));
    // Outside the validated versions only what lets nothing run passes.
    if let Some(version) = st.unvalidated().filter(|_| !action.is_some_and(board::Action::runs_nothing)) {
        return error(s, 409, &PageError::Unvalidated(version.to_string()));
    }
    let out = match board::respond(&request, action, decision) {
        Ok(out) => out,
        Err(e) => return error(s, 400, &e),
    };
    st.finish(&request.id, out);
    st.publish();
    drop(st);
    app.journal(obj([
        ("kind", "decision".into()),
        ("session", request.session.as_str().into()),
        ("cwd", request.cwd.as_deref().into()),
        ("request", request.kind.as_str().into()),
        ("tool", request.tool.as_str().into()),
        ("target", claude::target(&request.input).into()),
        ("risk", request.risk.as_str().into()),
        ("action", decision.get("action").clone()),
        ("mode", decision.get("mode").clone()),
    ]));
    ok(s)
}

/// The shortcuts as kept: up to 10 (Ctrl+Shift+1 to 0), each a label and the text it sends.
pub fn prompts(list: &Json) -> Result<Json, PageError> {
    let Json::Arr(items) = list else { return Err(PageError::Prompts) };
    if items.len() > 10 {
        return Err(PageError::PromptsMax);
    }
    let mut kept = Vec::new();
    for p in items {
        let (label, text) = (p.text("label").trim(), p.text("text").trim());
        if !(1..=30).contains(&label.chars().count()) || !(1..=8000).contains(&text.chars().count()) {
            return Err(PageError::PromptsItem);
        }
        kept.push(obj([("label", label.into()), ("text", text.into())]));
    }
    Ok(Json::Arr(kept))
}

/// A new session, or a stopped one resumed, in one of Dakor's own terminals.
fn start(app: &Arc<App>, s: &TcpStream, body: &Json) -> io::Result<()> {
    let start = terminal::Start::from_json(body);
    if let Err(e) = start.check() {
        return error(s, 400, &e);
    }
    let extra = if body.get("connect").bool() == Some(false) { Vec::new() } else { session_extra(app) };
    let result = start_term(app, &start, &extra, body.get("group").str().map(String::from));
    app.journal(obj([
        ("kind", "start".into()),
        ("name", start.name.as_str().into()),
        ("cwd", start.cwd.as_str().into()),
        ("model", start.model.as_str().into()),
        ("mode", start.mode.as_str().into()),
        ("resume", Some(start.resume.as_str()).filter(|r| !r.is_empty()).into()),
        ("error", result.as_ref().err().map(PageError::text).into()),
    ]));
    match result {
        Ok(()) => ok(s),
        Err(e) => error(s, 500, &e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{answer, call, call_with, cookie_of, held_id, permission, send, serve_test, signed_in, test_app};

    #[test]
    fn an_attachment_lands_under_a_safe_name_in_a_folder_of_the_user_alone() {
        let path = PathBuf::from(attach("../a b.png", b"png").ok().unwrap());
        assert_eq!(path.file_name().unwrap(), "_a_b.png", "nothing of the name leaves its folder");
        assert_eq!(fs::read(&path).unwrap(), b"png");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for dir in [path.parent().unwrap(), path.parent().unwrap().parent().unwrap()] {
                assert_eq!(fs::metadata(dir).unwrap().permissions().mode() & 0o777, 0o700, "{}", dir.display());
            }
        }
        assert!(attach("empty", b"").is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_save_that_fails_is_answered_not_a_closed_connection() {
        let app = test_app();
        let (cookie, origin) = (signed_in(&app), "Origin: http://127.0.0.1:1");
        // A folder that is not empty where prefs.json should be: the file written aside cannot replace it.
        fs::create_dir_all(app.home.join("prefs.json").join("held")).unwrap();
        let out = call_with(&app, "POST", "/api/prefs", &[&cookie, origin], r#"{"lang":"fr"}"#);
        assert!(out.starts_with("HTTP/1.1 500") && out.contains("\"error\":"), "{out}");
        assert_eq!(app.lock().lang, "", "the language is not changed for this run only");
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn a_hidden_tab_is_noted_and_one_shown_again_has_the_sessions_read_at_once() {
        let app = test_app();
        let (cookie, origin) = (signed_in(&app), "Origin: http://127.0.0.1:1");
        let out = call_with(&app, "POST", "/api/visible", &[&cookie, origin], r#"{"visible":false}"#);
        assert!(out.starts_with("HTTP/1.1 200"), "{out}");
        assert_eq!(app.lock().hidden.len(), 1);
        assert!(!app.lock().poll.wake, "hiding wakes nothing");
        call_with(&app, "POST", "/api/visible", &[&cookie, origin], r#"{"visible":true}"#);
        assert!(app.lock().hidden.is_empty() && app.lock().poll.wake);
        // A hook wakes the reading too.
        app.lock().poll.wake = false;
        call_with(&app, "POST", "/hook/StopFailure", &["Authorization: Bearer hook-secret"], r#"{"session_id":"sess-orchard"}"#);
        assert!(app.lock().poll.wake);
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn the_local_network_is_answered_only_while_open_and_under_its_own_address() {
        let (home, phone): (SocketAddr, SocketAddr) = ("127.0.0.1:1".parse().unwrap(), "192.168.1.20:1".parse().unwrap());
        assert_eq!(arrival("127.0.0.1:1", 1, home, None), Some(false));
        assert_eq!(arrival("localhost:1", 1, home, Some(phone)), Some(false));
        assert_eq!(arrival("192.168.1.20:1", 1, home, Some(phone)), None, "this computer, under another name");
        assert_eq!(arrival("192.168.1.20:1", 1, phone, Some(phone)), Some(true));
        assert_eq!(arrival("192.168.1.20:1", 1, phone, None), None, "closed: a connection still open is refused");
        assert_eq!(arrival("evil.example:1", 1, phone, Some(phone)), None);

        let app = test_app();
        let (cookie, origin) = (signed_in(&app), "Origin: http://127.0.0.1:1");
        app.lock().lan = Some(phone);
        app.lock().lan_browsers.insert("a phone".into());
        let off = call_with(&app, "POST", "/api/lan", &[&cookie, origin], r#"{"on":false}"#);
        assert!(off.starts_with("HTTP/1.1 200"), "{off}");
        assert!(app.lock().lan.is_none() && app.lock().lan_browsers.is_empty(), "closed, and its browsers let go");
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn a_message_its_mod_could_not_hand_over_is_journaled_and_shown() {
        let app = test_app();
        let hook_secret = ["Authorization: Bearer hook-secret"];
        app.lock().board.sync(vec![obj([("sessionId", "sess-orchard".into()), ("status", "idle".into())]).into()], 1);
        app.lock().board.instruct("sess-orchard", "/var/tmp/notes.txt says what to do", 2);
        let taken = call_with(&app, "POST", "/mod/sync", &hook_secret, r#"{"session":"sess-orchard","mod":3}"#);
        assert!(taken.contains(r#""instruction":"/var/tmp/notes.txt says what to do""#), "{taken}");
        let instructions = |app: &Arc<App>| app.lock().snapshot().get("sessions").items()[0].get("instructions").items()[0].clone();
        assert!(instructions(&app).get("delivered").num().is_some() && instructions(&app).get("failed").is_null(), "taken, and nothing said against it yet");
        let said = call_with(&app, "POST", "/mod/sync", &hook_secret, r#"{"session":"sess-orchard","mod":3,"failed":"/var/tmp/notes.txt says what to do"}"#);
        assert!(said.starts_with("HTTP/1.1 200"), "{said}");
        assert_eq!(instructions(&app).get("failed").bool(), Some(true), "the page is told");
        assert_eq!(app.lock().mods["sess-orchard"], 3);
        let kinds: Vec<String> = journal_tail(&app.home.join("journal.jsonl"), 5).iter().map(|l| format!("{}:{}", l.text("kind"), l.text("text"))).collect();
        assert_eq!(kinds, ["instruction-failed:/var/tmp/notes.txt says what to do", "instruction-delivered:"], "newest first");
        // A mod that says no number is the oldest one.
        call_with(&app, "POST", "/mod/sync", &hook_secret, r#"{"session":"sess-orchard"}"#);
        assert_eq!(app.lock().mods["sess-orchard"], MOD_UNNUMBERED);
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn shortcuts_are_checked_and_trimmed() {
        let list = |t: &str| prompts(&Json::parse(t).unwrap());
        assert_eq!(list(r#"[{"label":" Tests ","text":"Run the tests. "}]"#).unwrap().to_string(), r#"[{"label":"Tests","text":"Run the tests."}]"#);
        assert!(list(r#"{"label":"x","text":"y"}"#).is_err());
        assert!(list(r#"[{"label":"","text":"y"}]"#).is_err());
        assert!(list(r#"[{"label":"x","text":"  "}]"#).is_err());
        assert!(list(&format!("[{}]", [r#"{"label":"x","text":"y"}"#; 11].join(","))).is_err());
    }

    #[test]
    fn a_stop_not_picked_up_within_a_minute_is_dropped() {
        let asked = |how, at| StopAsked { how, at };
        assert_eq!(still_meant(asked(Stop::Exit, 1_000), 1_000), Some(Stop::Exit));
        assert_eq!(still_meant(asked(Stop::Interrupt, 1_000), 60_999), Some(Stop::Interrupt));
        assert_eq!(still_meant(asked(Stop::Exit, 1_000), 61_000), None);
        assert_eq!(still_meant(asked(Stop::Exit, 5_000), 1_000), Some(Stop::Exit), "a clock gone back does not drop it");
        assert_eq!((Stop::Exit.as_str(), Stop::Interrupt.as_str()), ("exit", "interrupt"), "as the companion mod and the journal read them");
    }

    #[test]
    fn the_hook_secret_opens_no_page_and_no_decision() {
        let app = test_app();
        let forged = ["Authorization: Bearer hook-secret", "Cookie: dakor=hook-secret", "Origin: http://127.0.0.1:1"];
        assert!(call(&app, "POST", "/api/decide", &forged).starts_with("HTTP/1.1 401"), "a session that reads the token cannot approve");
        assert!(call(&app, "GET", "/api/browsers", &forged).starts_with("HTTP/1.1 401"));
        assert!(call(&app, "GET", "/?token=hook-secret", &[]).starts_with("HTTP/1.1 401"), "the token no longer signs in");
        assert!(call(&app, "GET", "/", &["Cookie: dakor=hook-secret"]).starts_with("HTTP/1.1 401"));
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn a_login_link_signs_one_browser_in_once() {
        let app = test_app();
        let link = app.lock().auth.link(sys::now_ms()).unwrap();
        let shown = call(&app, "GET", &format!("/?login={link}"), &[]);
        assert!(shown.starts_with("HTTP/1.1 200") && shown.contains(&format!("action=\"/?login={link}\"")), "a button: {shown}");
        assert!(call(&app, "GET", "/?login=\"><script>", &[]).starts_with("HTTP/1.1 401"), "only a link's characters go in the page");
        let origin = "Origin: http://127.0.0.1:1";
        assert!(call(&app, "POST", &format!("/?login={link}"), &[]).starts_with("HTTP/1.1 403"), "the button of our page only");
        let first = call(&app, "POST", &format!("/?login={link}"), &["User-Agent: Firefox/140", origin]);
        assert!(first.starts_with("HTTP/1.1 303"), "opening the link spent nothing, the button does: {first}");
        assert!(first.contains("HttpOnly; SameSite=Strict"));
        assert!(call(&app, "POST", &format!("/?login={link}"), &[origin]).starts_with("HTTP/1.1 401"), "a link works once");
        let cookie = format!("Cookie: dakor-1={}", cookie_of(&first));
        let other_port = format!("Cookie: dakor-2={}", cookie_of(&first));
        assert!(call(&app, "GET", "/", &[&other_port]).starts_with("HTTP/1.1 401"), "another port's cookie is not ours");
        let page = call(&app, "GET", "/", &[&cookie]);
        assert!(page.starts_with("HTTP/1.1 200"));
        let policy = page.lines().find(|l| l.starts_with("content-security-policy: ")).unwrap();
        assert!(!policy.contains("unsafe-inline") && policy.contains("script-src 'nonce-"), "{policy}");
        assert!(!page.contains(NONCE), "the nonce is filled in");
        assert!(call(&app, "POST", "/api/decide", &[&cookie]).starts_with("HTTP/1.1 403"), "a write still needs our Origin");
        assert!(call(&app, "POST", "/api/decide", &[&cookie, "Origin: http://127.0.0.1:1"]).starts_with("HTTP/1.1 410"));
        let saved = fs::read_to_string(app.home.join("browsers.json")).unwrap();
        assert!(!saved.contains(&cookie_of(&first)), "only the digest is kept");
        let origin = "Origin: http://127.0.0.1:1";
        assert!(call_with(&app, "POST", "/api/browsers/sign-out", &[&cookie, origin], "{}").contains("\"signedOut\":0"), "no other browser");
        let me = app.lock().auth.list("").items()[0].get("id").str().unwrap().to_string();
        let out = call_with(&app, "POST", "/api/browsers/sign-out", &[&cookie, origin], &format!("{{\"id\":\"{me}\"}}"));
        assert!(out.contains("set-cookie: dakor-1=; ") && out.contains("Max-Age=0"), "{out}");
        assert!(call(&app, "GET", "/", &[&cookie]).starts_with("HTTP/1.1 401"));
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn fonts_are_served_by_name_only() {
        let app = test_app();
        let font = call(&app, "GET", "/fonts/geist-400-700.woff2", &[]);
        assert!(font.starts_with("HTTP/1.1 200") && font.contains("content-type: font/woff2"));
        assert!(call(&app, "GET", "/fonts/..%2Fmain.rs", &[]).starts_with("HTTP/1.1 404"));
        let _ = fs::remove_dir_all(&app.home);
    }

    /// The body of an answer, after its headers.
    fn body_of(answer: &str) -> &str {
        answer.split_once("\r\n\r\n").map_or("", |(_, body)| body)
    }

    #[test]
    fn what_is_refused_is_answered_with_its_status_its_english_and_its_key() {
        let app = test_app();
        let (cookie, origin, secret) = (signed_in(&app), "Origin: http://127.0.0.1:1", "Authorization: Bearer hook-secret");
        let page = [cookie.as_str(), origin];
        assert!(call(&app, "GET", "/api/nothing", &[&cookie]).starts_with("HTTP/1.1 403"), "nothing the page reads");
        assert!(call(&app, "POST", "/api/nothing", &page).starts_with("HTTP/1.1 404"), "nothing the page writes");
        assert!(call(&app, "DELETE", "/api/groups", &page).starts_with("HTTP/1.1 403"));
        assert!(call(&app, "POST", "/mod/sync", &page).starts_with("HTTP/1.1 401"), "the page has no hook secret");
        let gone = call(&app, "GET", "/api/term/0f3c", &[&cookie]);
        assert!(gone.starts_with("HTTP/1.1 404"), "{gone}");
        assert_eq!(body_of(&gone), r#"{"error":"No such terminal.","code":"err.term"}"#);
        assert_eq!(body_of(&call(&app, "GET", "/api/session/sess-nowhere", &[&cookie])), "null", "no transcript: nothing to show");
        for (path, sent, status, answered) in [
            ("/api/groups", r#"{"action":"shuffle"}"#, 400, r#"{"error":"Unknown action.","code":"err.action"}"#),
            ("/api/groups", r#"{"action":"rename","id":"g9","name":"Docs"}"#, 400, r#"{"error":"No such group.","code":"err.group.none"}"#),
            ("/api/place", r#"{"group":"g1"}"#, 400, r#"{"error":"Which session?","code":"err.which"}"#),
            ("/api/forget", r#"{"session":"sess-orchard"}"#, 400, r#"{"error":"This session is not a stopped one.","code":"err.notstopped"}"#),
            ("/api/instruct", r#"{"session":"sess-orchard","text":"  "}"#, 400, r#"{"error":"An instruction needs a session and some text.","code":"err.instruct"}"#),
            ("/api/prompts", r#"{"prompts":{}}"#, 400, r#"{"error":"Shortcuts come as a list.","code":"err.prompts"}"#),
            ("/api/stop", r#"{"sessions":["sess-nowhere"]}"#, 400, r#"{"error":"Stop needs sessions that are running.","code":"err.stopnone"}"#),
            ("/api/term/0f3c/input", r#"{"data":"x"}"#, 404, r#"{"error":"No such terminal.","code":"err.term"}"#),
            ("/api/term/0f3c/mode", r#"{"mode":"plan"}"#, 409, r#"{"error":"No such terminal.","code":"err.term"}"#),
            ("/api/start", r#"{"cwd":"/no/such/folder","name":"orchard"}"#, 400, r#"{"error":"That folder does not exist.","code":"err.folder"}"#),
        ] {
            let out = call_with(&app, "POST", path, &page, sent);
            assert!(out.starts_with(&format!("HTTP/1.1 {status} ")), "{path} {sent}: {out}");
            assert_eq!(body_of(&out), answered, "{path} {sent}");
        }
        let unnamed = call_with(&app, "POST", "/mod/sync", &[secret], "{}");
        assert!(unnamed.starts_with("HTTP/1.1 400"), "{unnamed}");
        assert_eq!(body_of(&unnamed), r#"{"error":"session required","code":"err.which"}"#);
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn a_change_from_the_page_is_kept_published_and_journaled() {
        let app = test_app();
        let (cookie, origin, secret) = (signed_in(&app), "Origin: http://127.0.0.1:1", "Authorization: Bearer hook-secret");
        let post = |path: &str, sent: &str| body_of(&call_with(&app, "POST", path, &[&cookie, origin], sent)).to_string();
        let published = |app: &Arc<App>| Json::parse(&app.lock().last).unwrap();
        app.lock().board.sync(vec![obj([("sessionId", "sess-orchard".into()), ("status", "busy".into())]).into()], 1);

        assert_eq!(post("/api/groups", r#"{"action":"create","name":"Shop"}"#), r#"{"ok":true}"#);
        assert_eq!(post("/api/place", r#"{"session":"sess-orchard","group":"g1"}"#), r#"{"ok":true}"#);
        assert_eq!(published(&app).get("fleet").get("members").to_string(), r#"{"sess-orchard":"g1"}"#, "the pages are told");
        let kept = json::read_object(&app.home.join("fleet.json"));
        assert_eq!((kept.get("groups").to_string(), kept.get("members").to_string()), (r#"[{"id":"g1","name":"Shop"}]"#.into(), r#"{"sess-orchard":"g1"}"#.into()));

        assert_eq!(post("/api/prefs", r#"{"lang":"fr"}"#), r#"{"ok":true}"#);
        assert_eq!((published(&app).get("lang").str(), json::read_object(&app.home.join("prefs.json")).get("lang").str()), (Some("fr"), Some("fr")));
        assert_eq!(post("/api/prompts", r#"{"prompts":[{"label":"Tests","text":"Run the tests."}]}"#), r#"{"ok":true}"#);
        assert_eq!(published(&app).get("prompts").to_string(), r#"[{"label":"Tests","text":"Run the tests."}]"#);

        assert_eq!(post("/api/restart", r#"{"action":"start"}"#), r#"{"ok":true}"#);
        let asked = app.lock().restart.unwrap();
        assert_eq!((asked.forced, published(&app).get("restart").num()), (false, Some(asked.since as f64)));
        post("/api/restart", r#"{"action":"force"}"#);
        assert_eq!(app.lock().restart, Some(Restart { since: asked.since, forced: true }), "forced since it was first asked");
        post("/api/restart", r#"{"action":"cancel"}"#);
        assert!(app.lock().restart.is_none() && published(&app).get("restart").is_null());

        assert_eq!(post("/api/stop", r#"{"sessions":["sess-orchard"],"exit":true}"#), r#"{"ok":true}"#);
        let synced = body_of(&call_with(&app, "POST", "/mod/sync", &[secret], r#"{"session":"sess-orchard","mod":2}"#)).to_string();
        assert_eq!(synced, r#"{"waiting":0,"here":0,"stop":"exit","line":"Dakor · rien ne t'attend"}"#);
        let journal: Vec<String> = journal_tail(&app.home.join("journal.jsonl"), 5)
            .into_iter()
            .map(|mut line| {
                assert!(line.remove("at").is_some(), "each line is dated");
                line.to_string()
            })
            .collect();
        assert_eq!(journal, [r#"{"kind":"stop-delivered","how":"exit","session":"sess-orchard"}"#, r#"{"kind":"stop","how":"exit","sessions":["sess-orchard"]}"#], "newest first");
        let _ = fs::remove_dir_all(&app.home);
    }

    // ---- end to end: a fake Claude Code and a fake page over real sockets ----

    #[test]
    fn e2e_a_permission_held_then_allowed_from_the_page() {
        let app = test_app();
        let (addr, cookie) = (serve_test(&app), signed_in(&app));
        let hook = permission(addr, "cargo test");
        let id = held_id(&app);
        assert!(id.contains('-'), "an id carries the process it was drawn in: {id}");
        // An answer meant for another session's request never lands on this one.
        let other =
            send(addr, "POST", "/api/decide", &[&cookie, "Origin: http://127.0.0.1:1"], &format!(r#"{{"id":"{id}","session":"sess-other","tool":"Bash","action":"allow"}}"#));
        assert!(answer(other).starts_with("HTTP/1.1 410"));
        // A terminal path without an id is a 404, not a panic.
        assert!(answer(send(addr, "POST", "/api/term//input", &[&cookie, "Origin: http://127.0.0.1:1"], "{}")).starts_with("HTTP/1.1 404"));
        let decided =
            send(addr, "POST", "/api/decide", &[&cookie, "Origin: http://127.0.0.1:1"], &format!(r#"{{"id":"{id}","session":"sess-e2e","tool":"Bash","action":"allow"}}"#));
        assert!(answer(decided).starts_with("HTTP/1.1 200"));
        let out = answer(hook);
        assert!(out.contains(r#""behavior":"allow""#), "{out}");
        assert!(app.lock().board.requests.is_empty() && app.lock().held.is_empty());
        let mut kept = journal_tail(&app.home.join("journal.jsonl"), 1).remove(0);
        assert!(kept.remove("at").is_some());
        assert_eq!(
            kept.to_string(),
            r#"{"kind":"decision","session":"sess-e2e","cwd":"/work/orchard","request":"permission","tool":"Bash","target":"cargo test","risk":"write","action":"allow"}"#
        );
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn e2e_answered_in_the_terminal_first() {
        let app = test_app();
        let (addr, cookie) = (serve_test(&app), signed_in(&app));
        let hook = permission(addr, "rm -rf build");
        let id = held_id(&app);
        // The user answers in the terminal: Claude Code drops its hook call.
        hook.shutdown(std::net::Shutdown::Both).unwrap();
        for _ in 0..300 {
            if app.lock().held.is_empty() {
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        assert!(app.lock().board.requests.is_empty(), "the request leaves the board");
        assert!(app.lock().board.snapshot().get("settled").items().len() == 1, "and shows as settled in the terminal");
        let late = send(addr, "POST", "/api/decide", &[&cookie, "Origin: http://127.0.0.1:1"], &format!(r#"{{"id":"{id}","action":"allow"}}"#));
        assert!(answer(late).starts_with("HTTP/1.1 410"), "a late answer from the page is refused");
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn e2e_dropped_by_dakor_leaves_the_terminal_dialog() {
        let app = test_app();
        let addr = serve_test(&app);
        let hook = permission(addr, "npm test");
        held_id(&app);
        // A restart: Dakor lets go of what it holds; the hook call ends with no decision.
        app.lock().held.clear();
        let out = answer(hook);
        assert!(!out.contains("behavior"), "no decision, Claude Code keeps its own dialog: {out}");
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn e2e_two_pages_see_the_same_request() {
        let app = test_app();
        let (addr, cookie) = (serve_test(&app), signed_in(&app));
        let pages: Vec<TcpStream> = (0..2).map(|_| send(addr, "GET", "/events", &[&cookie], "")).collect();
        thread::sleep(Duration::from_millis(200));
        let _hook = permission(addr, "git push origin main");
        held_id(&app);
        for mut p in pages {
            p.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut seen = String::new();
            let mut buf = [0u8; 65536];
            while !seen.contains("git push origin main") {
                let n = io::Read::read(&mut p, &mut buf).unwrap();
                assert!(n > 0, "the stream ended");
                seen.push_str(&String::from_utf8_lossy(&buf[..n]));
            }
            assert!(seen.contains(r#""risk":"infra""#));
        }
        let _ = fs::remove_dir_all(&app.home);
    }

    #[test]
    fn e2e_an_unvalidated_claude_code_allows_nothing() {
        let app = test_app();
        let (addr, cookie) = (serve_test(&app), signed_in(&app));
        app.lock().claude = Some("9.0.0".into());
        let hook = permission(addr, "cargo build");
        let id = held_id(&app);
        let origin = "Origin: http://127.0.0.1:1";
        let allow = answer(send(addr, "POST", "/api/decide", &[&cookie, origin], &format!(r#"{{"id":"{id}","action":"allow"}}"#)));
        assert!(allow.starts_with("HTTP/1.1 409 Conflict\r\n") && allow.contains("decide in its terminal"), "{allow}");
        assert_eq!(body_of(&allow), r#"{"error":"Claude Code 9.0.0 is not validated with Dakor: decide in its terminal.","code":"err.unvalidated","vars":{"version":"9.0.0"}}"#);
        let odd = answer(send(addr, "POST", "/api/decide", &[&cookie, origin], &format!(r#"{{"id":"{id}","action":"frobnicate"}}"#)));
        assert!(odd.starts_with("HTTP/1.1 409"), "a word that is no action lets nothing run either: {odd}");
        let deny = answer(send(addr, "POST", "/api/decide", &[&cookie, origin], &format!(r#"{{"id":"{id}","action":"deny"}}"#)));
        assert!(deny.starts_with("HTTP/1.1 200"));
        assert!(answer(hook).contains(r#""behavior":"deny""#));
        let _ = fs::remove_dir_all(&app.home);
    }
}

//! What the tests of several modules share: a Dakor on a folder of its own, and requests sent to
//! it through `route` over real sockets, as a fake Claude Code and a fake page would.

use crate::routes::route;
use crate::{App, http, sys};
use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use std::{fs, thread};

pub fn test_app() -> Arc<App> {
    let home = std::env::temp_dir().join(format!("dakor-test-{}", sys::random_hex(6).unwrap()));
    fs::create_dir_all(&home).unwrap();
    Arc::new(App { port: 1, token: "hook-secret".into(), home, projects: PathBuf::new(), state: Mutex::default(), woken: std::sync::Condvar::new(), terms: Arc::default() })
}

/// One request through `route`, over a real socket; the raw answer.
pub fn call(app: &Arc<App>, method: &str, path: &str, headers: &[&str]) -> String {
    call_with(app, method, path, headers, "{}")
}

pub fn call_with(app: &Arc<App>, method: &str, path: &str, headers: &[&str], body: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let a = app.clone();
    let server = thread::spawn(move || {
        let (s, _) = listener.accept().unwrap();
        let req = http::Request::read(&s).unwrap();
        let _ = route(&a, &s, &req);
    });
    let c = send(addr, method, path, headers, body);
    server.join().unwrap();
    answer(c)
}

pub fn cookie_of(answer: &str) -> String {
    let at = answer.find("set-cookie: dakor-1=").unwrap() + "set-cookie: dakor-1=".len();
    answer[at..].split(';').next().unwrap().to_string()
}

/// The cookie header of a browser signed in through a login link.
pub fn signed_in(app: &Arc<App>) -> String {
    let link = app.lock().auth.link(sys::now_ms()).unwrap();
    format!("Cookie: dakor-1={}", cookie_of(&call(app, "POST", &format!("/?login={link}"), &["Origin: http://127.0.0.1:1"])))
}

/// Dakor on a port of its own, as `serve` runs it: each connection in its own thread.
pub fn serve_test(app: &Arc<App>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let a = app.clone();
    thread::spawn(move || {
        for s in listener.incoming().flatten() {
            let a = a.clone();
            thread::spawn(move || {
                if let Ok(req) = http::Request::read(&s) {
                    let _ = route(&a, &s, &req);
                }
            });
        }
    });
    addr
}

/// A request sent, its answer not read yet.
pub fn send(addr: SocketAddr, method: &str, path: &str, headers: &[&str], body: &str) -> TcpStream {
    let mut c = TcpStream::connect(addr).unwrap();
    let extra: String = headers.iter().map(|h| format!("{h}\r\n")).collect();
    write!(c, "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:1\r\n{extra}Content-Length: {}\r\n\r\n{body}", body.len()).unwrap();
    c
}

pub fn answer(mut c: TcpStream) -> String {
    let mut out = Vec::new();
    let _ = io::Read::read_to_end(&mut c, &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// Claude Code asking for a permission: the hook call, held until someone decides.
pub fn permission(addr: SocketAddr, command: &str) -> TcpStream {
    let body = format!(r#"{{"session_id":"sess-e2e","cwd":"/work/orchard","tool_name":"Bash","tool_input":{{"command":"{command}"}}}}"#);
    send(addr, "POST", "/hook/PermissionRequest", &["Authorization: Bearer hook-secret"], &body)
}

/// The id of the request on the board once the hook call is there.
pub fn held_id(app: &Arc<App>) -> String {
    for _ in 0..200 {
        if let Some(r) = app.lock().board.requests.first() {
            return r.id.clone();
        }
        thread::sleep(Duration::from_millis(10));
    }
    panic!("no request reached the board");
}

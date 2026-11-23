//! The sessions Dakor runs in its own pseudo-terminals: what each one draws is kept (the
//! last 512 KB) and streamed to the pages that show it; keys and size come back from them.

use crate::error::PageError;
use crate::json::{Json, obj};
use crate::pty::Pty;
use crate::sys::{self, lock};
use std::collections::{HashMap, VecDeque};
use std::io::{self, Read};
use std::net::TcpStream;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const KEPT: usize = 512 * 1024;

/// How a terminal was started: what it takes to start it again.
#[derive(Clone, Debug, PartialEq)]
pub struct Launch {
    pub name: String,
    pub cwd: String,
    pub model: String,
    pub mode: String,
    pub group: Option<String>,
    pub resume: Option<String>, // the session it was started on, until it shows up with its own
}

pub struct Term {
    pub id: String,
    pub launch: Launch,
    pty: Pty,
    screen: Mutex<Screen>,
}

#[derive(Default)]
struct Screen {
    kept: VecDeque<u8>,
    pages: Vec<(String, crate::http::Feed)>, // browser digest, open stream
}

#[derive(Default)]
pub struct Terms {
    map: Mutex<HashMap<String, Arc<Term>>>,
}

/// One server-sent event carrying bytes.
fn event(bytes: &[u8]) -> String {
    format!("data: {}\n\n", sys::base64(bytes))
}

impl Term {
    /// The permission mode and effort its Claude Code footer last drew.
    pub fn shown(&self) -> (Option<&'static str>, Option<String>) {
        let s = lock(&self.screen);
        let tail: Vec<u8> = s.kept.iter().skip(s.kept.len().saturating_sub(64 * 1024)).copied().collect();
        drop(s);
        crate::claude::footer(&String::from_utf8_lossy(&tail))
    }

    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }

    fn drawn(&self, bytes: &[u8]) {
        let mut s = lock(&self.screen);
        s.kept.extend(bytes);
        let extra = s.kept.len().saturating_sub(KEPT);
        s.kept.drain(..extra);
        let msg = event(bytes);
        s.pages.retain(|(_, p)| p.send(msg.as_bytes()));
    }

    fn ended(&self) {
        let mut s = lock(&self.screen);
        // Dropped once said: its thread writes what is queued, then the stream closes.
        for (_, p) in s.pages.drain(..) {
            p.send(b"event: end\ndata: {}\n\n");
        }
    }
}

impl Terms {
    /// Starts `program args` in a new terminal; `gone` runs once it has ended.
    pub fn start(self: &Arc<Self>, program: &str, args: &[String], launch: Launch, gone: impl FnOnce(&str) + Send + 'static) -> Result<Arc<Term>, PageError> {
        let env = crate::terminal::session_env();
        let (pty, mut out) = Pty::spawn(program, args, &launch.cwd, &env, 120, 32)?;
        let id = sys::random_hex(8)?;
        let term = Arc::new(Term { id: id.clone(), launch, pty, screen: Mutex::default() });
        lock(&self.map).insert(id.clone(), term.clone());
        // Ends once, by the first of: the output closed, or the program gone a second ago. A program started
        // elsewhere in this process at the wrong moment can inherit the output's write end (Windows
        // duplicates it inheritable while it creates the pseudo-console) and keep it open as long as it lives.
        let end = {
            let (term, terms, gone) = (term.clone(), self.clone(), Mutex::new(Some(gone)));
            Arc::new(move || {
                if let Some(gone) = lock(&gone).take() {
                    term.ended();
                    lock(&terms.map).remove(&term.id);
                    gone(&term.id);
                }
            })
        };
        let (waiter, ender) = (term.clone(), end.clone());
        thread::spawn(move || {
            waiter.pty.wait();
            thread::sleep(Duration::from_secs(1)); // what it drew last is still on its way
            ender();
        });
        let reader = term.clone();
        thread::spawn(move || {
            let mut buf = [0u8; 16 * 1024];
            while let Ok(n) = out.read(&mut buf) {
                if n == 0 {
                    break;
                }
                reader.drawn(&buf[..n]);
            }
            end();
        });
        Ok(term)
    }

    pub fn get(&self, id: &str) -> Option<Arc<Term>> {
        lock(&self.map).get(id).cloned()
    }

    pub fn all(&self) -> Vec<Arc<Term>> {
        lock(&self.map).values().cloned().collect()
    }

    /// A page opens a terminal: what it kept, then every new chunk.
    pub fn attach(&self, id: &str, browser: &str, stream: &TcpStream) -> io::Result<bool> {
        let Some(term) = self.get(id) else { return Ok(false) };
        crate::http::events(stream)?;
        // A screen is many small chunks: room for a burst, then a page that does not read is let go.
        let feed = crate::http::Feed::new(stream, 1024)?;
        let mut s = lock(&term.screen);
        let (a, b) = s.kept.as_slices();
        if feed.send(event(&[a, b].concat()).as_bytes()) {
            s.pages.push((browser.to_string(), feed));
        }
        Ok(true)
    }

    pub fn input(&self, id: &str, data: &str) -> io::Result<bool> {
        let Some(term) = self.get(id) else { return Ok(false) };
        term.pty.write(data.as_bytes())?;
        Ok(true)
    }

    /// Ends the session of every terminal as the page's stop button does: Escape, then /exit, then Enter,
    /// each apart, so that Escape is not read as Alt with the next key, nor Enter as part of a paste.
    #[cfg(windows)]
    pub fn exit_all(&self) {
        let all = self.all();
        for (i, keys) in ["\x1b", "/exit", "\r"].into_iter().enumerate() {
            if i > 0 {
                thread::sleep(Duration::from_millis(400));
            }
            for term in &all {
                let _ = self.input(&term.id, keys);
            }
        }
    }

    /// Puts a terminal's session in a permission mode as a person would: Shift+Tab, its footer redrawn,
    /// again, until the mode is there or the cycle came back to a mode already seen.
    pub fn set_mode(&self, id: &str, to: &str) -> Result<(), PageError> {
        let term = self.get(id).ok_or(PageError::NoTerminal)?;
        let mut seen = Vec::new();
        loop {
            let now = term.shown().0.ok_or(PageError::NoMode)?;
            if now == to {
                return Ok(());
            }
            if seen.contains(&now) {
                return Err(PageError::ModeAbsent);
            }
            seen.push(now);
            term.pty.write(b"\x1b[Z")?;
            let since = Instant::now();
            while term.shown().0 == Some(now) {
                if since.elapsed() > Duration::from_secs(4) {
                    return Err(PageError::ModeStuck);
                }
                thread::sleep(Duration::from_millis(60));
            }
        }
    }

    pub fn resize(&self, id: &str, cols: u16, rows: u16) -> io::Result<bool> {
        let Some(term) = self.get(id) else { return Ok(false) };
        term.pty.resize(cols, rows)?;
        Ok(true)
    }

    /// Closes the streams of the browsers `gone` names: signed out, or all of them when Dakor stops.
    pub fn forget_pages(&self, gone: impl Fn(&str) -> bool) {
        for term in self.all() {
            lock(&term.screen).pages.retain(|(b, p)| {
                let keep = !gone(b);
                if !keep {
                    p.close();
                }
                keep
            });
        }
    }
}

impl Launch {
    pub fn to_json(&self, session: Option<&str>) -> Json {
        obj([
            ("session", session.into()),
            ("name", self.name.as_str().into()),
            ("cwd", self.cwd.as_str().into()),
            ("model", self.model.as_str().into()),
            ("mode", self.mode.as_str().into()),
            ("group", self.group.as_deref().into()),
        ])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_terminal_keeps_its_output_and_ends_with_its_program() {
        let terms = Arc::new(Terms::default());
        let (tx, rx) = std::sync::mpsc::channel();
        let launch = Launch { name: "t".into(), cwd: std::env::temp_dir().display().to_string(), model: String::new(), mode: String::new(), group: None, resume: None };
        let (program, args): (&str, Vec<String>) =
            if cfg!(windows) { ("cmd", vec!["/c".into(), "echo".into(), "kept-output".into()]) } else { ("sh", vec!["-c".into(), "echo kept-output".into()]) };
        let term = terms.start(program, &args, launch, move |id| tx.send(id.to_string()).unwrap()).unwrap();
        let gone = rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
        assert_eq!(gone, term.id);
        assert!(terms.get(&term.id).is_none(), "an ended terminal leaves the list");
        let kept: Vec<u8> = lock(&term.screen).kept.iter().copied().collect();
        assert!(String::from_utf8_lossy(&kept).contains("kept-output"));
    }
}

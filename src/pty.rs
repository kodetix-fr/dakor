//! A program in a pseudo-terminal: ConPTY on Windows, `openpty` on macOS, through the system's
//! own functions. What the program draws comes out as bytes; keys go in as bytes. System specific code
//! stays here.

use crate::error::PageError;
use std::io;
use std::path::{Path, PathBuf};

/// A running program in its pseudo-terminal. Dropping it closes the terminal, which ends the program.
pub struct Pty(imp::Pty);

/// What the program draws; ends once the program has ended and the terminal is closed.
pub struct Output(imp::Output);

impl io::Read for Output {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Pty {
    /// Starts `program` (a name looked up in PATH, or a path) with `args` in `cwd`, with exactly `env`.
    pub fn spawn(program: &str, args: &[String], cwd: &str, env: &[(String, String)], cols: u16, rows: u16) -> Result<(Pty, Output), PageError> {
        let path = find(program, env).ok_or_else(|| PageError::NotInPath(program.to_string()))?;
        // cmd.exe reads these itself, whatever the quoting: free text (a first instruction) cannot pass.
        if cfg!(windows) && through_cmd(&path) && args.iter().any(|a| a.contains(['"', '%', '!', '^', '&', '|', '<', '>', '\r', '\n'])) {
            return Err(PageError::CmdInstruction);
        }
        let (pty, out) = imp::spawn(&path, args, cwd, env, cols.max(2), rows.max(2))?;
        Ok((Pty(pty), Output(out)))
    }

    pub fn write(&self, data: &[u8]) -> io::Result<()> {
        self.0.write(data)
    }

    pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
        self.0.resize(cols.max(2), rows.max(2))
    }

    pub fn pid(&self) -> u32 {
        self.0.pid()
    }

    /// Waits for the program to end, then closes the terminal so that `Output` ends.
    pub fn wait(&self) {
        self.0.wait();
        self.0.close();
    }
}

/// The program's full path, looked up in the PATH given to it.
fn find(program: &str, env: &[(String, String)]) -> Option<PathBuf> {
    let path = env.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.clone())?;
    crate::sys::find_in(program, path.as_ref())
}

/// Whether Windows runs this program through cmd.exe: a .cmd or .bat file.
fn through_cmd(program: &Path) -> bool {
    let name = program.display().to_string().to_ascii_lowercase();
    name.ends_with(".cmd") || name.ends_with(".bat")
}

/// One argument of a Windows command line, quoted as `CommandLineToArgvW` reads it back.
#[cfg_attr(not(windows), allow(dead_code))]
fn win_quote(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut slashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => slashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(slashes * 2 + 1));
                out.push('"');
                slashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(slashes));
                out.push(c);
                slashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(slashes * 2));
    out.push('"');
    out
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use crate::sys::lock;
    use std::ffi::c_void;
    use std::io;
    use std::path::Path;
    use std::ptr::null_mut;
    use std::sync::Mutex;

    type Handle = *mut c_void;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Coord {
        x: i16,
        y: i16,
    }

    #[repr(C)]
    struct StartupInfo {
        cb: u32,
        reserved: *mut u16,
        desktop: *mut u16,
        title: *mut u16,
        x: u32,
        y: u32,
        x_size: u32,
        y_size: u32,
        x_chars: u32,
        y_chars: u32,
        fill: u32,
        flags: u32,
        show: u16,
        reserved2_len: u16,
        reserved2: *mut u8,
        stdin: Handle,
        stdout: Handle,
        stderr: Handle,
    }

    #[repr(C)]
    struct StartupInfoEx {
        info: StartupInfo,
        attributes: *mut c_void,
    }

    #[repr(C)]
    struct ProcessInfo {
        process: Handle,
        thread: Handle,
        pid: u32,
        tid: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreatePipe(read: *mut Handle, write: *mut Handle, attributes: *const c_void, size: u32) -> i32;
        fn CreatePseudoConsole(size: Coord, input: Handle, output: Handle, flags: u32, console: *mut Handle) -> i32;
        fn ResizePseudoConsole(console: Handle, size: Coord) -> i32;
        fn ClosePseudoConsole(console: Handle);
        fn InitializeProcThreadAttributeList(list: *mut c_void, count: u32, flags: u32, size: *mut usize) -> i32;
        fn UpdateProcThreadAttribute(list: *mut c_void, flags: u32, attribute: usize, value: *const c_void, size: usize, previous: *mut c_void, returned: *mut usize) -> i32;
        fn DeleteProcThreadAttributeList(list: *mut c_void);
        fn CreateProcessW(
            application: *const u16,
            command: *mut u16,
            process_attributes: *const c_void,
            thread_attributes: *const c_void,
            inherit: i32,
            flags: u32,
            environment: *const c_void,
            directory: *const u16,
            startup: *const StartupInfoEx,
            info: *mut ProcessInfo,
        ) -> i32;
        fn ReadFile(file: Handle, buffer: *mut u8, len: u32, read: *mut u32, overlapped: *mut c_void) -> i32;
        fn WriteFile(file: Handle, buffer: *const u8, len: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
        fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
        fn CloseHandle(handle: Handle) -> i32;
    }

    const PSEUDOCONSOLE: usize = 0x0002_0016;
    const EXTENDED_STARTUPINFO: u32 = 0x0008_0000;
    const UNICODE_ENVIRONMENT: u32 = 0x0000_0400;
    const USE_STD_HANDLES: u32 = 0x0000_0100;
    const INFINITE: u32 = 0xFFFF_FFFF;
    const BROKEN_PIPE: i32 = 109;

    /// A kernel handle this value owns: closed once, when it is dropped.
    struct Owned(Handle);

    impl Drop for Owned {
        fn drop(&mut self) {
            // SAFETY: the handle came from a call that succeeded, and only this value closes it.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// A pseudo-console, closed once, when it is dropped: its output pipe then ends.
    struct Console(Handle);

    impl Drop for Console {
        fn drop(&mut self) {
            // SAFETY: the handle came from CreatePseudoConsole, and only this value closes it.
            unsafe { ClosePseudoConsole(self.0) };
        }
    }

    pub struct Pty {
        // Behind a lock: a resize from a page and the close by the waiting thread come from two threads,
        // and a pseudo-console must not be resized while, or after, it is closed.
        console: Mutex<Option<Console>>,
        input: Owned,
        process: Owned,
        pid: u32,
    }

    // SAFETY: kernel handles belong to the process, not to the thread that opened them: the value may be
    // used and dropped from any thread.
    unsafe impl Send for Pty {}
    // SAFETY: through `&Pty`, `input` and `process` are only passed to WriteFile and WaitForSingleObject,
    // which the kernel accepts on one handle from several threads at once, and they are closed in `drop`
    // alone, which no other reference outlives; `console` is used and closed under its lock.
    unsafe impl Sync for Pty {}

    pub struct Output(Owned);
    // SAFETY: a kernel handle is not tied to the thread that opened it; `read` takes `&mut self`, so one
    // thread at a time reads it.
    unsafe impl Send for Output {}

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    fn check(ok: bool) -> io::Result<()> {
        if ok { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    /// A pipe: its read end, its write end.
    fn pipe() -> io::Result<(Owned, Owned)> {
        let (mut read, mut write) = (null_mut(), null_mut());
        // SAFETY: two live places for the handles; no attributes, so neither end is inherited.
        check(unsafe { CreatePipe(&mut read, &mut write, std::ptr::null(), 0) } != 0)?;
        Ok((Owned(read), Owned(write)))
    }

    /// The attribute list that gives a new process its pseudo-console; deleted when dropped.
    struct Attributes(Vec<u8>);

    impl Attributes {
        fn of(console: &Console) -> io::Result<Attributes> {
            let mut size = 0usize;
            // SAFETY: a null list asks for the size one attribute needs, written to a live place. The
            // call fails by design then, so its result says nothing.
            unsafe { InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size) };
            let mut bytes = vec![0u8; size];
            // SAFETY: a buffer of the size the call above asked for.
            check(unsafe { InitializeProcThreadAttributeList(bytes.as_mut_ptr().cast(), 1, 0, &mut size) } != 0)?;
            // Initialised: from here on it is deleted when dropped. Moving the Vec leaves its bytes in place.
            let mut list = Attributes(bytes);
            // SAFETY: an initialised list; for this attribute the value is the console handle itself,
            // and the caller keeps the console alive until the process is created.
            check(unsafe { UpdateProcThreadAttribute(list.0.as_mut_ptr().cast(), 0, PSEUDOCONSOLE, console.0, std::mem::size_of::<Handle>(), null_mut(), null_mut()) } != 0)?;
            Ok(list)
        }
    }

    impl Drop for Attributes {
        fn drop(&mut self) {
            // SAFETY: only built once InitializeProcThreadAttributeList succeeded on these bytes.
            unsafe { DeleteProcThreadAttributeList(self.0.as_mut_ptr().cast()) };
        }
    }

    pub fn spawn(program: &Path, args: &[String], cwd: &str, env: &[(String, String)], cols: u16, rows: u16) -> io::Result<(Pty, Output)> {
        let prog = program.display().to_string();
        let words: Vec<String> = std::iter::once(prog.clone()).chain(args.iter().cloned()).map(|a| super::win_quote(&a)).collect();
        let line = if super::through_cmd(program) { format!("cmd.exe /d /s /c \"{}\"", words.join(" ")) } else { words.join(" ") };
        let mut vars: Vec<&(String, String)> = env.iter().collect();
        vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
        let mut block: Vec<u16> = vars.iter().flat_map(|(k, v)| format!("{k}={v}").encode_utf16().chain(Some(0)).collect::<Vec<_>>()).collect();
        block.push(0);
        let (mut command, directory) = (wide(&line), wide(cwd));
        // Every handle below is owned by a value: an early return closes what was opened so far.
        let (in_read, in_write) = pipe()?;
        let (out_read, out_write) = pipe()?;
        let mut console = null_mut();
        // SAFETY: two live pipe ends and a live place for the handle.
        let hr = unsafe { CreatePseudoConsole(Coord { x: cols as i16, y: rows as i16 }, in_read.0, out_write.0, 0, &mut console) };
        // The pseudo-console holds its own copies of these two ends.
        drop((in_read, out_write));
        if hr < 0 {
            return Err(io::Error::other(format!("CreatePseudoConsole failed: {hr:#x}")));
        }
        let console = Console(console);
        let mut attributes = Attributes::of(&console)?;
        // SAFETY: STARTUPINFOEXW is integers and pointers: all zeroes is a value of it, with null pointers.
        let mut si: StartupInfoEx = unsafe { std::mem::zeroed() };
        si.info.cb = std::mem::size_of::<StartupInfoEx>() as u32;
        // No standard handles of ours: the program talks to the pseudo-console only.
        si.info.flags = USE_STD_HANDLES;
        si.attributes = attributes.0.as_mut_ptr().cast();
        let mut pi = ProcessInfo { process: null_mut(), thread: null_mut(), pid: 0, tid: 0 };
        // SAFETY: the command line and the folder end with a NUL and outlive the call, the command line
        // in a buffer the call may write to; the environment is the UTF-16 block the flag announces,
        // ended by an empty string; `si` states its size and its list is initialised; `pi` is a live place.
        let created = unsafe {
            CreateProcessW(
                std::ptr::null(),
                command.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                0,
                EXTENDED_STARTUPINFO | UNICODE_ENVIRONMENT,
                block.as_ptr().cast(),
                directory.as_ptr(),
                &si,
                &mut pi,
            )
        };
        check(created != 0)?;
        drop(Owned(pi.thread));
        Ok((Pty { console: Mutex::new(Some(console)), input: in_write, process: Owned(pi.process), pid: pi.pid }, Output(out_read)))
    }

    impl Output {
        pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut n = 0u32;
            // SAFETY: the pointer and the length describe `buf`; the handle is open until this value drops.
            let ok = unsafe { ReadFile(self.0.0, buf.as_mut_ptr(), buf.len().min(u32::MAX as usize) as u32, &mut n, null_mut()) };
            if ok == 0 {
                let e = io::Error::last_os_error();
                return if e.raw_os_error() == Some(BROKEN_PIPE) { Ok(0) } else { Err(e) };
            }
            Ok(n as usize)
        }
    }

    impl Pty {
        pub fn write(&self, mut data: &[u8]) -> io::Result<()> {
            while !data.is_empty() {
                let mut n = 0u32;
                // SAFETY: the pointer and the length describe `data`; the handle is open until this value drops.
                check(unsafe { WriteFile(self.input.0, data.as_ptr(), data.len().min(u32::MAX as usize) as u32, &mut n, null_mut()) } != 0)?;
                data = &data[n as usize..];
            }
            Ok(())
        }

        /// Nothing to resize once the pseudo-console is closed.
        pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
            let console = lock(&self.console);
            let Some(console) = console.as_ref() else { return Ok(()) };
            // SAFETY: the lock is held until the call returns, and `close` closes the console under the
            // same lock: the handle is open for the whole call.
            let hr = unsafe { ResizePseudoConsole(console.0, Coord { x: cols as i16, y: rows as i16 }) };
            if hr < 0 { Err(io::Error::other(format!("ResizePseudoConsole failed: {hr:#x}"))) } else { Ok(()) }
        }

        pub fn pid(&self) -> u32 {
            self.pid
        }

        pub fn wait(&self) {
            // SAFETY: the process handle is open until this value drops, which `&self` keeps from happening.
            unsafe { WaitForSingleObject(self.process.0, INFINITE) };
        }

        /// Closes the pseudo-console once: the output pipe then ends. The console is dropped, and so
        /// closed, while the lock is held: a resize is either over or finds nothing.
        pub fn close(&self) {
            *lock(&self.console) = None;
        }
    }
}

#[cfg(unix)]
#[allow(unsafe_code)]
mod imp {
    use std::ffi::{CString, c_char, c_int, c_void};
    use std::fs::File;
    use std::io::{self, Read, Write};
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::path::Path;

    #[repr(C)]
    struct Winsize {
        rows: u16,
        cols: u16,
        x: u16,
        y: u16,
    }

    unsafe extern "C" {
        fn openpty(master: *mut c_int, slave: *mut c_int, name: *mut c_char, termp: *const c_void, winp: *const Winsize) -> c_int;
        fn fork() -> c_int;
        fn setsid() -> c_int;
        fn ioctl(fd: c_int, request: std::ffi::c_ulong, ...) -> c_int;
        fn dup2(from: c_int, to: c_int) -> c_int;
        fn close(fd: c_int) -> c_int;
        fn chdir(path: *const c_char) -> c_int;
        fn write(fd: c_int, buf: *const c_void, len: usize) -> isize;
        fn execve(path: *const c_char, argv: *const *const c_char, envp: *const *const c_char) -> c_int;
        fn _exit(code: c_int) -> !;
        fn kill(pid: c_int, signal: c_int) -> c_int;
        fn waitpid(pid: c_int, status: *mut c_int, options: c_int) -> c_int;
        fn fcntl(fd: c_int, cmd: c_int, ...) -> c_int;
    }

    // Closed on exec: a program Dakor starts meanwhile (git, ps, another terminal) must not keep a
    // terminal's master open.
    const F_SETFD: c_int = 2;
    const FD_CLOEXEC: c_int = 1;
    const SIGKILL: c_int = 9;

    #[cfg(target_os = "macos")]
    const TIOCSCTTY: std::ffi::c_ulong = 0x2000_7461;
    #[cfg(target_os = "macos")]
    const TIOCSWINSZ: std::ffi::c_ulong = 0x8008_7467;
    // Linux.
    #[cfg(not(target_os = "macos"))]
    const TIOCSCTTY: std::ffi::c_ulong = 0x540E;
    #[cfg(not(target_os = "macos"))]
    const TIOCSWINSZ: std::ffi::c_ulong = 0x5414;

    // What the child says in its terminal when it cannot enter its folder, then what it exits with.
    const NO_FOLDER: &[u8] = b"dakor: the session's folder cannot be entered\r\n";
    const EXIT_NO_FOLDER: c_int = 126;
    const EXIT_NO_PROGRAM: c_int = 127;

    pub struct Pty {
        master: File,
        pid: c_int,
    }

    pub struct Output(File);

    fn c(s: &str) -> io::Result<CString> {
        CString::new(s).map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a NUL byte in an argument"))
    }

    fn close_on_exec(fd: &OwnedFd) -> io::Result<()> {
        // SAFETY: an open descriptor, and a command that takes one integer.
        if unsafe { fcntl(fd.as_raw_fd(), F_SETFD, FD_CLOEXEC) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }

    pub fn spawn(program: &Path, args: &[String], cwd: &str, env: &[(String, String)], cols: u16, rows: u16) -> io::Result<(Pty, Output)> {
        // Everything the child needs is built before fork: after it, only async-signal-safe calls.
        let path = c(&program.display().to_string())?;
        let argv_c: Vec<CString> = std::iter::once(program.display().to_string()).chain(args.iter().cloned()).map(|a| c(&a)).collect::<io::Result<_>>()?;
        let envp_c: Vec<CString> = env.iter().map(|(k, v)| c(&format!("{k}={v}"))).collect::<io::Result<_>>()?;
        let mut argv: Vec<*const c_char> = argv_c.iter().map(|a| a.as_ptr()).collect();
        argv.push(std::ptr::null());
        let mut envp: Vec<*const c_char> = envp_c.iter().map(|a| a.as_ptr()).collect();
        envp.push(std::ptr::null());
        let dir = c(cwd)?;
        let size = Winsize { rows, cols, x: 0, y: 0 };
        let (mut master, mut slave): (c_int, c_int) = (-1, -1);
        // SAFETY: two live places for the descriptors, no name wanted, default modes, a Winsize the call reads.
        if unsafe { openpty(&mut master, &mut slave, std::ptr::null_mut(), std::ptr::null(), &size) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: openpty succeeded, so both are open descriptors nothing else owns.
        let (master, slave) = unsafe { (OwnedFd::from_raw_fd(master), OwnedFd::from_raw_fd(slave)) };
        close_on_exec(&master)?;
        close_on_exec(&slave)?;
        // SAFETY: the child branch below calls only async-signal-safe functions and never returns.
        let pid = unsafe { fork() };
        if pid < 0 {
            return Err(io::Error::last_os_error());
        }
        if pid == 0 {
            let (master, slave) = (master.as_raw_fd(), slave.as_raw_fd());
            // SAFETY: the child, alone in its copy of the process. Every call is async-signal-safe and
            // takes descriptors open since before the fork or C strings built before it; no destructor
            // runs, since the branch ends in execve or _exit.
            unsafe {
                setsid();
                ioctl(slave, TIOCSCTTY, 0);
                // dup2 clears close-on-exec on the three copies the program keeps.
                if dup2(slave, 0) < 0 || dup2(slave, 1) < 0 || dup2(slave, 2) < 0 {
                    _exit(EXIT_NO_PROGRAM);
                }
                if slave > 2 {
                    close(slave);
                }
                close(master);
                // Never in Dakor's own folder instead: a session works where it was asked to.
                if chdir(dir.as_ptr()) != 0 {
                    write(2, NO_FOLDER.as_ptr().cast(), NO_FOLDER.len());
                    _exit(EXIT_NO_FOLDER);
                }
                execve(path.as_ptr(), argv.as_ptr(), envp.as_ptr());
                _exit(EXIT_NO_PROGRAM);
            }
        }
        drop(slave);
        // A second descriptor for the reader, closed on exec like the first (`try_clone` sees to it).
        let reader = match master.try_clone() {
            Ok(reader) => reader,
            Err(e) => {
                // No terminal to give back: the child is ended and reaped, not left behind.
                // SAFETY: `pid` is the child forked above, not waited for yet, so it still names it.
                unsafe {
                    kill(pid, SIGKILL);
                    waitpid(pid, std::ptr::null_mut(), 0);
                }
                return Err(e);
            }
        };
        Ok((Pty { master: File::from(master), pid }, Output(File::from(reader))))
    }

    impl Output {
        pub fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.read(buf) {
                // The terminal's other side closed (EIO on macOS and Linux): the program ended.
                Err(e) if e.raw_os_error() == Some(5) => Ok(0),
                other => other,
            }
        }
    }

    impl Pty {
        pub fn write(&self, data: &[u8]) -> io::Result<()> {
            (&self.master).write_all(data)
        }

        pub fn resize(&self, cols: u16, rows: u16) -> io::Result<()> {
            let size = Winsize { rows, cols, x: 0, y: 0 };
            // SAFETY: an open descriptor and a Winsize the call reads.
            let r = unsafe { ioctl(self.master.as_raw_fd(), TIOCSWINSZ, &size) };
            if r < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
        }

        pub fn pid(&self) -> u32 {
            self.pid as u32
        }

        pub fn wait(&self) {
            let mut status = 0;
            // SAFETY: our own child, and a live place for its status.
            unsafe { waitpid(self.pid, &mut status, 0) };
        }

        pub fn close(&self) {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn windows_arguments_are_quoted_as_they_are_read_back() {
        assert_eq!(win_quote("plain"), "plain");
        assert_eq!(win_quote(""), "\"\"");
        assert_eq!(win_quote("two words"), "\"two words\"");
        assert_eq!(win_quote(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(win_quote(r"C:\dir with space\"), r#""C:\dir with space\\""#);
    }

    #[test]
    fn a_program_runs_in_a_pseudo_terminal() {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let (program, args): (&str, Vec<String>) =
            if cfg!(windows) { ("cmd", vec!["/c".into(), "echo".into(), "hello-pty".into()]) } else { ("sh", vec!["-c".into(), "echo hello-pty; tty".into()]) };
        let cwd = std::env::temp_dir().display().to_string();
        let (pty, mut out) = Pty::spawn(program, &args, &cwd, &env, 80, 24).unwrap();
        assert!(pty.pid() > 0);
        let pty = std::sync::Arc::new(pty);
        let waiter = pty.clone();
        std::thread::spawn(move || waiter.wait());
        let mut seen = Vec::new();
        let _ = out.read_to_end(&mut seen);
        let text = String::from_utf8_lossy(&seen);
        assert!(text.contains("hello-pty"), "{text:?}");
    }

    /// A page resizing a terminal while its program ends: the resize is over before the close, or
    /// finds nothing to resize.
    #[cfg(windows)]
    #[test]
    fn a_resize_and_the_close_of_the_terminal_do_not_cross() {
        let env: Vec<(String, String)> = std::env::vars().collect();
        let cwd = std::env::temp_dir().display().to_string();
        let (pty, mut out) = Pty::spawn("cmd", &["/c".into(), "echo".into(), "bye".into()], &cwd, &env, 80, 24).unwrap();
        let pty = std::sync::Arc::new(pty);
        let resizer = pty.clone();
        let resizing = std::thread::spawn(move || (0..2000u16).all(|n| resizer.resize(80 + n % 40, 24).is_ok()));
        pty.wait();
        let _ = out.read_to_end(&mut Vec::new());
        assert!(resizing.join().unwrap(), "no resize failed, before the close or after it");
        assert!(pty.resize(100, 30).is_ok(), "closed: nothing to resize");
    }
}

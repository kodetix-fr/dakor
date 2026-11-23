//! The icon in the notification area (Windows): a click opens the page, a right click shows a menu with
//! "Open Dakor", "Stop all terminals" and "Quit Dakor", the last two after a question when
//! terminals are open. Other systems have no icon, and nothing changes for them.
//! ponytail: raw system calls, as pty.rs does for the pseudo-console; three entries and no more, the
//! page does the rest; no balloon, no re-pick of the icon size. Two clicks in a row open two tabs.

use crate::App;
use std::sync::Arc;

#[cfg(not(windows))]
pub fn start(_: Arc<App>) {}
#[cfg(not(windows))]
pub fn remove() {}

#[cfg(windows)]
pub use imp::{remove, start};

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::{App, Arc};
    use std::ffi::c_void;
    use std::mem::size_of;
    use std::ptr::{null, without_provenance};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

    type Handle = isize;

    /// NOTIFYICONDATAW as far as NOTIFYICONDATAW_V1_SIZE reaches: its first layout, which ends with a tip
    /// of 64 characters and which the shell still takes by the size it states. The icon, its message
    /// and its tip are all that is needed; the later fields (state, balloon, GUID) are not.
    #[repr(C)]
    struct NotifyIcon {
        size: u32,
        window: Handle,
        id: u32,
        flags: u32,
        message: u32,
        icon: Handle,
        tip: [u16; TIP],
    }

    const TIP: usize = 64;
    // NOTIFYICONDATAW_V1_SIZE on 64-bit Windows: szTip starts at byte 40.
    #[cfg(target_pointer_width = "64")]
    const _: () = assert!(size_of::<NotifyIcon>() == 40 + 2 * TIP);

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        window: Handle,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        at: Point,
    }

    #[repr(C)]
    struct WindowClass {
        size: u32,
        style: u32,
        procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
        class_extra: i32,
        window_extra: i32,
        instance: Handle,
        icon: Handle,
        cursor: Handle,
        background: Handle,
        menu: *const u16,
        class: *const u16,
        small_icon: Handle,
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn RegisterClassExW(class: *const WindowClass) -> u16;
        #[allow(clippy::too_many_arguments)]
        fn CreateWindowExW(
            ex: u32,
            class: *const u16,
            name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            w: i32,
            h: i32,
            parent: Handle,
            menu: Handle,
            instance: Handle,
            param: *const c_void,
        ) -> Handle;
        fn DefWindowProcW(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize;
        fn GetMessageW(msg: *mut Msg, window: Handle, min: u32, max: u32) -> i32;
        fn TranslateMessage(msg: *const Msg) -> i32;
        fn DispatchMessageW(msg: *const Msg) -> isize;
        fn RegisterWindowMessageW(name: *const u16) -> u32;
        fn LoadIconW(instance: Handle, name: *const u16) -> Handle;
        fn CreatePopupMenu() -> Handle;
        fn AppendMenuW(menu: Handle, flags: u32, id: usize, text: *const u16) -> i32;
        fn SetMenuDefaultItem(menu: Handle, item: u32, by_position: u32) -> i32;
        fn TrackPopupMenu(menu: Handle, flags: u32, x: i32, y: i32, reserved: i32, window: Handle, rect: *const c_void) -> i32;
        fn DestroyMenu(menu: Handle) -> i32;
        fn GetCursorPos(at: *mut Point) -> i32;
        fn SetForegroundWindow(window: Handle) -> i32;
        fn PostMessageW(window: Handle, message: u32, wparam: usize, lparam: isize) -> i32;
        fn MessageBoxW(window: Handle, text: *const u16, caption: *const u16, flags: u32) -> i32;
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn Shell_NotifyIconW(message: u32, data: *const NotifyIcon) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetModuleHandleW(name: *const u16) -> Handle;
        fn GetUserDefaultUILanguage() -> u16;
    }

    const CALLBACK: u32 = 0x8001; // WM_APP + 1: what the icon sends its window
    const LBUTTONUP: u32 = 0x0202;
    const RBUTTONUP: u32 = 0x0205;
    const ADD: u32 = 0;
    const DELETE: u32 = 2;
    const MESSAGE_ICON_TIP: u32 = 1 | 2 | 4; // NIF_MESSAGE | NIF_ICON | NIF_TIP
    const MENU_RIGHT_BOTTOM_CHOICE: u32 = 0x2 | 0x20 | 0x100; // TPM_RIGHTBUTTON | TPM_BOTTOMALIGN | TPM_RETURNCMD
    const OPEN: usize = 1;
    const STOP: usize = 2;
    const QUIT: usize = 3;
    const SEPARATOR: u32 = 0x800; // MF_SEPARATOR
    const YES_NO_WARNING_TOP: u32 = 0x4 | 0x30 | 0x40000; // MB_YESNO | MB_ICONWARNING | MB_TOPMOST
    const OK_INFO_TOP: u32 = 0x40 | 0x40000; // MB_OK | MB_ICONINFORMATION | MB_TOPMOST
    const IDYES: i32 = 6;
    const FRENCH: u16 = 0x0C; // the low byte of a French language id

    static APP: OnceLock<Arc<App>> = OnceLock::new();
    static WINDOW: AtomicIsize = AtomicIsize::new(0);
    static ICON: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(Some(0)).collect()
    }

    /// The icon, on a thread of its own: the window that gets its clicks lives where its messages are read.
    pub fn start(app: Arc<App>) {
        if APP.set(app).is_ok() {
            std::thread::spawn(run);
        }
    }

    /// Takes the icon off before Dakor ends: a process that dies leaves it there until the mouse crosses it.
    pub fn remove() {
        let window = WINDOW.load(Ordering::SeqCst);
        if window != 0 {
            notify(DELETE, window, 0);
        }
    }

    fn notify(message: u32, window: Handle, icon: Handle) -> bool {
        let mut tip = [0u16; TIP];
        // The last character stays a NUL: the tip is a C string.
        for (slot, c) in tip.iter_mut().take(TIP - 1).zip("dakor".encode_utf16()) {
            *slot = c;
        }
        let data = NotifyIcon { size: size_of::<NotifyIcon>() as u32, window, id: 1, flags: MESSAGE_ICON_TIP, message: CALLBACK, icon, tip };
        // SAFETY: a structure filled up to the size it states, read during the call only.
        unsafe { Shell_NotifyIconW(message, &data) != 0 }
    }

    fn run() {
        let no_icon = |what: &str| eprintln!("dakor: no icon in the notification area ({what}): {}", std::io::Error::last_os_error());
        let class = wide("dakor-tray");
        // SAFETY: a null name asks for the module of this executable.
        let instance = unsafe { GetModuleHandleW(null()) };
        // The icon build.rs puts in the executable (id 1); the system's own when it is not there.
        // SAFETY: both calls take a resource id in place of a name, as the API allows for small integers.
        let icon = match unsafe { LoadIconW(instance, without_provenance(1)) } {
            0 => unsafe { LoadIconW(0, without_provenance(32512)) },
            found => found,
        };
        let class_def = WindowClass {
            size: size_of::<WindowClass>() as u32,
            style: 0,
            procedure: window_proc,
            class_extra: 0,
            window_extra: 0,
            instance,
            icon,
            cursor: 0,
            background: 0,
            menu: null(),
            class: class.as_ptr(),
            small_icon: icon,
        };
        // SAFETY: a class that states its size; its name outlives the call, its procedure the process.
        if unsafe { RegisterClassExW(&class_def) } == 0 {
            return no_icon("its window class");
        }
        // Hidden, never shown, and not a message-only window: those get no broadcast, and the
        // "TaskbarCreated" one is how the icon comes back when the taskbar restarts.
        // SAFETY: the class registered above, by a name that outlives the call; no parent, no menu.
        let window = unsafe { CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, 0, 0, instance, null()) };
        if window == 0 {
            return no_icon("its window");
        }
        WINDOW.store(window, Ordering::SeqCst);
        ICON.store(icon, Ordering::SeqCst);
        // SAFETY: a name that lives until the call returns. Zero (no message) is kept as "none".
        TASKBAR_CREATED.store(unsafe { RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()) }, Ordering::SeqCst);
        if !notify(ADD, window, icon) {
            no_icon("refused by the shell");
        }
        let mut msg = Msg { window: 0, message: 0, wparam: 0, lparam: 0, time: 0, at: Point { x: 0, y: 0 } };
        // SAFETY: this thread made the window, so its messages are read here; `msg` is a live place
        // that each call fills or reads.
        while unsafe { GetMessageW(&mut msg, 0, 0, 0) } > 0 {
            // SAFETY: the message GetMessageW just filled.
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe extern "system" fn window_proc(window: Handle, message: u32, wparam: usize, lparam: isize) -> isize {
        let created = TASKBAR_CREATED.load(Ordering::SeqCst);
        match message {
            CALLBACK => match lparam as u32 {
                LBUTTONUP => open(),
                RBUTTONUP => menu(window),
                _ => {}
            },
            m if m == created && created != 0 => {
                notify(ADD, window, ICON.load(Ordering::SeqCst));
            }
            // SAFETY: the system's own handling, with what the system gave.
            _ => return unsafe { DefWindowProcW(window, message, wparam, lparam) },
        }
        0
    }

    fn open() {
        if let Some(Err(e)) = APP.get().map(|app| app.open_page()) {
            eprintln!("dakor: could not open the page: {e}");
        }
    }

    /// The page's language when it was chosen, the system's otherwise.
    fn french() -> bool {
        let chosen = APP.get().map(|app| app.lock().lang.clone()).unwrap_or_default();
        // SAFETY: a call without arguments.
        chosen == "fr" || (chosen.is_empty() && unsafe { GetUserDefaultUILanguage() } & 0xFF == FRENCH)
    }

    fn menu(window: Handle) {
        let fr = french();
        let (open_label, stop_label, quit_label) =
            if fr { ("Ouvrir Dakor", "Arrêter tous les terminaux", "Quitter Dakor") } else { ("Open Dakor", "Stop all terminals", "Quit Dakor") };
        // SAFETY: a call without arguments. A menu that could not be made is a null handle, which every
        // call below refuses: no menu shows and no choice comes back.
        let menu = unsafe { CreatePopupMenu() };
        for (flags, id, label) in [(0, OPEN, Some(open_label)), (0, STOP, Some(stop_label)), (SEPARATOR, 0, None), (0, QUIT, Some(quit_label))] {
            let text = label.map(wide);
            // SAFETY: the menu made above; a label ends with a NUL and outlives the call, which copies
            // it; a separator takes none.
            unsafe { AppendMenuW(menu, flags, id, text.as_ref().map_or(null(), |t| t.as_ptr())) };
        }
        // SAFETY: the same menu, and the id of an entry it holds.
        unsafe { SetMenuDefaultItem(menu, OPEN as u32, 0) };
        let mut at = Point { x: 0, y: 0 };
        // SAFETY: a live place for the point, left where it is if the call fails.
        unsafe { GetCursorPos(&mut at) };
        // Without this, a click elsewhere does not close the menu.
        // SAFETY: the window this thread made, as the system gave it to its procedure.
        unsafe { SetForegroundWindow(window) };
        // SAFETY: the same menu and window, no rectangle; the call returns once the menu is closed.
        let choice = unsafe { TrackPopupMenu(menu, MENU_RIGHT_BOTTOM_CHOICE, at.x, at.y, 0, window, null()) };
        // SAFETY: an empty message to the same window, which carries no pointer.
        unsafe { PostMessageW(window, 0, 0, 0) };
        // SAFETY: the menu is ours and is not used after this.
        unsafe { DestroyMenu(menu) };
        match choice as usize {
            OPEN => open(),
            STOP => stop_all(fr),
            QUIT => quit(fr),
            _ => {}
        }
    }

    /// What the page's "Stop Dakor" does. Asked only when terminals would end with it.
    fn quit(fr: bool) {
        let Some(app) = APP.get() else { return };
        let n = app.terms.all().len();
        let ask = if fr {
            format!("Terminaux ouverts : {n}.\nLeurs sessions se terminent avec Dakor ; son prochain démarrage les rouvre.\n\nQuitter Dakor ?")
        } else {
            format!("Terminals open: {n}.\nTheir sessions end with Dakor; its next start reopens them.\n\nQuit Dakor?")
        };
        // SAFETY: a modal box whose strings outlive the call.
        if n == 0 || unsafe { MessageBoxW(0, wide(&ask).as_ptr(), wide("dakor").as_ptr(), YES_NO_WARNING_TOP) } == IDYES {
            app.leave("quit");
        }
    }

    /// What the page's "stop all" does for Dakor's own terminals, after the same question.
    fn stop_all(fr: bool) {
        let Some(app) = APP.get() else { return };
        let n = app.terms.all().len();
        let title = wide("dakor");
        if n == 0 {
            // SAFETY: a modal box whose strings outlive the call.
            unsafe { MessageBoxW(0, wide(if fr { "Aucun terminal ouvert." } else { "No terminal is open." }).as_ptr(), title.as_ptr(), OK_INFO_TOP) };
            return;
        }
        let ask = if fr {
            format!("Terminaux ouverts : {n}.\nChaque session reçoit Échap, puis /exit, comme avec le bouton d'arrêt de la page.\n\nContinuer ?")
        } else {
            format!("Terminals open: {n}.\nEach session gets Escape, then /exit, as with the page's stop button.\n\nContinue?")
        };
        // SAFETY: a modal box whose strings outlive the call.
        if unsafe { MessageBoxW(0, wide(&ask).as_ptr(), title.as_ptr(), YES_NO_WARNING_TOP) } == IDYES {
            let app = app.clone();
            // The keys are spaced by pauses: not on the thread that reads the icon's messages.
            std::thread::spawn(move || app.terms.exit_all());
        }
    }
}

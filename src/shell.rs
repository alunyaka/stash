//! Win32 tray and explicit global shortcuts. This thread never watches the clipboard.
use std::io;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::{mpsc, Arc, LazyLock, Mutex};
use std::thread;

use eframe::egui;
use stash::hotkeys::{
    registry::{Backend, Registry},
    Bindings, Chord, Command,
};
use stash::location::Location;
use windows_sys::core::w;
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    RegisterHotKey, SetFocus, UnregisterHotKey, MOD_NOREPEAT,
};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

pub enum Action {
    Compose,
    Task,
    Search,
    Library,
    Capture {
        data: Result<(crate::store::Draft, crate::store::CaptureSource), String>,
        paths: bool,
    },
    Clip(Box<crate::clipper::bridge::Request>),
    Quit,
    Warning(String),
    Registered(Bindings),
    Rebound(Result<Bindings, String>),
    Unavailable(String),
    Available,
    ReminderTick,
    NotificationClick,
}

pub struct Shell {
    pub rx: mpsc::Receiver<Action>,
    hwnd: isize,
    balloons: mpsc::Sender<String>,
    request: Arc<Mutex<Option<Bindings>>>,
    worker: Option<thread::JoinHandle<()>>,
}

const COMPOSE: usize = 1;
// Earlier EXEs also post command 2 when launching a second instance.
const LIBRARY: usize = 2;
const QUIT: usize = 4;
const NOTIFICATION: usize = 6;
const TASK: usize = 7;
const REBIND: u32 = WM_APP + 6;
const TRAY: u32 = WM_APP + 1;
const MENU: u32 = WM_APP + 2;
const RESTART: u32 = WM_APP + 3;
const BALLOON: u32 = WM_APP + 4;
const SCHEDULE: u32 = WM_APP + 5;
pub(crate) const CLIP: u32 = WM_APP + 7;
pub(crate) const CLASS: *const u16 = w!("Stash.Tray");

// Opening the EXE again should bring back a hidden tray window.
pub fn show_running_instance() -> bool {
    unsafe {
        let hwnd = FindWindowW(CLASS, null());
        !hwnd.is_null() && PostMessageW(hwnd, MENU, LIBRARY, 0) != 0
    }
}
static TASKBAR_CREATED: LazyLock<u32> =
    LazyLock::new(|| unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) });

pub(crate) fn wake_main(ctx: &egui::Context, main_hwnd: isize, quit: bool) {
    ctx.request_repaint_of(egui::ViewportId::ROOT);
    // A hidden window need not receive an invalidation paint. Wake
    // winit explicitly so capture and exit also work while hidden.
    let main = main_hwnd as HWND;
    unsafe {
        if !main.is_null() && (IsWindowVisible(main) == 0 || IsIconic(main) != 0) {
            PostMessageW(main, WM_PAINT, 0, 0);
            // egui delivers ViewportCommand::Close on the next frame.
            if quit {
                PostMessageW(main, WM_PAINT, 0, 0);
            }
        }
    }
}

pub fn start(
    ctx: egui::Context,
    icon: egui::IconData,
    main_hwnd: isize,
    location: Location,
    saved: Bindings,
) -> io::Result<Shell> {
    let request = Arc::new(Mutex::new(None));
    let pending = Arc::clone(&request);
    let (tx, rx) = mpsc::channel();
    let (balloons, messages) = mpsc::channel();
    let (ready, wait) = mpsc::sync_channel(1);
    let worker = thread::Builder::new()
        .name("stash-tray".into())
        .spawn(move || {
            let hwnd = match create_window() {
                Ok(hwnd) => hwnd,
                Err(err) => {
                    let _ = ready.send(Err(err));
                    return;
                }
            };
            let send = move |action| {
                let quit = matches!(action, Action::Quit);
                if tx.send(action).is_ok() {
                    wake_main(&ctx, main_hwnd, quit);
                }
            };
            if ready.send(Ok(hwnd as isize)).is_ok() {
                run(hwnd, icon, messages, send, location, saved, pending);
            }
            unsafe {
                DestroyWindow(hwnd);
                UnregisterClassW(CLASS, GetModuleHandleW(null()));
            }
        })?;
    let hwnd = wait.recv().map_err(io::Error::other)??;
    Ok(Shell {
        rx,
        hwnd,
        balloons,
        request,
        worker: Some(worker),
    })
}

impl Shell {
    pub fn rebind(&self, keys: Bindings) -> io::Result<()> {
        // Keep the payload out of window messages. A failed post must not
        // leave a stale request for the next Apply click.
        let mut slot = self.request.lock().unwrap();
        if slot.is_some() {
            return Err(io::Error::other("Дождитесь применения настроек"));
        }
        if unsafe { PostMessageW(self.hwnd as HWND, REBIND, 0, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        *slot = Some(keys);
        Ok(())
    }

    /// Arm one wakeup on the existing tray thread, even when winit is hidden.
    pub fn schedule(&self, delay_ms: u32) {
        unsafe {
            PostMessageW(self.hwnd as HWND, SCHEDULE, delay_ms as usize, 0);
        }
    }

    pub fn notify(&self, message: &str, reminder: bool) {
        if self.balloons.send(message.to_owned()).is_ok() {
            unsafe {
                PostMessageW(self.hwnd as HWND, BALLOON, reminder as usize, 0);
            }
        }
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        unsafe {
            PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
        }
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// Called on the UI thread for explicit requests to open the main window.
pub fn activate(hwnd: isize) {
    let hwnd = hwnd as HWND;
    if hwnd.is_null() {
        return;
    }
    unsafe {
        ShowWindow(
            hwnd,
            if IsIconic(hwnd) != 0 {
                SW_RESTORE
            } else {
                SW_SHOW
            },
        );
        if SetForegroundWindow(hwnd) != 0 {
            SetFocus(hwnd);
        }
    }
}

fn create_window() -> io::Result<HWND> {
    // A hidden top-level window receives Explorer's TaskbarCreated broadcast.
    // A message-only HWND would miss it.
    if *TASKBAR_CREATED == 0 {
        return Err(io::Error::last_os_error());
    }
    unsafe {
        let instance = GetModuleHandleW(null());
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..zeroed()
        };
        if RegisterClassW(&class) == 0 {
            return Err(io::Error::last_os_error());
        }
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            let err = io::Error::last_os_error();
            UnregisterClassW(CLASS, instance);
            return Err(err);
        }
        Ok(hwnd)
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        TRAY => {
            let command = match lp as u32 {
                WM_LBUTTONDBLCLK => LIBRARY,
                NIN_BALLOONUSERCLICK => NOTIFICATION,
                WM_RBUTTONUP => menu(hwnd),
                _ => 0,
            };
            if command != 0 {
                PostMessageW(hwnd, MENU, command, 0);
            }
        }
        WM_CLOSE => {
            EndMenu();
            PostQuitMessage(0);
        }
        _ if msg >= 0xc000 && msg == *TASKBAR_CREATED => {
            PostMessageW(hwnd, RESTART, 0, 0);
        }
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

unsafe fn menu(hwnd: HWND) -> usize {
    let mut pos: POINT = zeroed();
    if GetCursorPos(&mut pos) == 0 {
        return 0;
    }
    let popup = CreatePopupMenu();
    if popup.is_null() {
        return 0;
    }
    AppendMenuW(popup, MF_STRING, LIBRARY, w!("Открыть Stash"));
    AppendMenuW(popup, MF_STRING, COMPOSE, w!("Быстрая запись"));
    AppendMenuW(popup, MF_STRING, TASK, w!("Новая задача"));
    AppendMenuW(popup, MF_SEPARATOR, 0, null());
    AppendMenuW(popup, MF_STRING, QUIT, w!("Выйти"));
    SetMenuDefaultItem(popup, LIBRARY as u32, 0);
    SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(
        popup,
        TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_NONOTIFY,
        pos.x,
        pos.y,
        0,
        hwnd,
        null(),
    );
    // Let Windows dismiss the menu when the next click falls outside it.
    PostMessageW(hwnd, WM_NULL, 0, 0);
    DestroyMenu(popup);
    id as usize
}

struct WindowsKeys(HWND);

impl Backend for WindowsKeys {
    fn register(&mut self, chord: Chord) -> io::Result<()> {
        let flags = u32::from(chord.modifiers) | MOD_NOREPEAT;
        if unsafe { RegisterHotKey(self.0, chord.id() as i32, flags, chord.key.into()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    fn unregister(&mut self, chord: Chord) -> io::Result<()> {
        if unsafe { UnregisterHotKey(self.0, chord.id() as i32) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
}

fn run(
    hwnd: HWND,
    icon: egui::IconData,
    balloons: mpsc::Receiver<String>,
    send: impl Fn(Action) + Clone + Send + 'static,
    location: Location,
    saved: Bindings,
    pending: Arc<Mutex<Option<Bindings>>>,
) {
    let mut keys = Registry::new(WindowsKeys(hwnd));
    match keys.start(saved) {
        Ok(active) => send(Action::Registered(active)),
        Err(err) => send(Action::Warning(err.to_string())),
    }

    let tray = NOTIFYICONDATAW {
        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: TRAY,
        hIcon: make_icon(icon),
        szTip: wide("Stash"),
        ..unsafe { zeroed() }
    };
    let mut available = true;
    let mut install = || {
        let ok = !tray.hIcon.is_null()
            && unsafe {
                Shell_NotifyIconW(NIM_ADD, &tray) != 0 || Shell_NotifyIconW(NIM_MODIFY, &tray) != 0
            };
        if ok != available {
            available = ok;
            send(if ok {
                Action::Available
            } else {
                Action::Unavailable(
                    "Не удалось добавить значок Stash в область уведомлений.".into(),
                )
            });
        }
    };
    install();
    let mut reminder = false;
    let mut msg: MSG = unsafe { zeroed() };
    while unsafe { GetMessageW(&mut msg, null_mut(), 0, 0) } > 0 {
        match msg.message {
            CLIP if msg.hwnd == hwnd => {
                crate::clipper::bridge::receive(msg.wParam, msg.lParam, send.clone());
            }
            REBIND if msg.hwnd == hwnd => {
                let request = pending.lock().unwrap().take();
                if let Some(next) = request {
                    let (result, warnings) = keys.apply(next, |set| location.save_hotkeys(set));
                    send(Action::Rebound(result.map_err(|err| format!("{err:#}"))));
                    for message in warnings {
                        send(Action::Warning(message));
                    }
                }
            }
            WM_HOTKEY if msg.hwnd == hwnd => {
                if let Some((cmd, chord)) = keys.lookup(msg.wParam) {
                    send(match cmd {
                        Command::Compose => Action::Compose,
                        Command::Task => Action::Task,
                        Command::Search => Action::Search,
                        Command::Capture => {
                            let prefs = location.source_prefs();
                            Action::Capture {
                                data: crate::capture::selection(chord.key.into(), prefs),
                                paths: prefs.files,
                            }
                        }
                    });
                }
            }
            MENU if msg.hwnd == hwnd => match msg.wParam {
                COMPOSE => send(Action::Compose),
                TASK => send(Action::Task),
                LIBRARY => send(Action::Library),
                NOTIFICATION => send(if reminder {
                    Action::NotificationClick
                } else {
                    Action::Library
                }),
                QUIT => send(Action::Quit),
                _ => {}
            },
            RESTART => install(),
            SCHEDULE if msg.hwnd == hwnd => unsafe {
                KillTimer(hwnd, 1);
                if msg.wParam != 0 {
                    SetTimer(hwnd, 1, msg.wParam as u32, None);
                }
            },
            WM_TIMER if msg.hwnd == hwnd && msg.wParam == 1 => {
                unsafe {
                    KillTimer(hwnd, 1);
                }
                send(Action::ReminderTick);
            }
            BALLOON => {
                if let Ok(message) = balloons.try_recv() {
                    reminder = msg.wParam != 0;
                    let info = NOTIFYICONDATAW {
                        uFlags: NIF_INFO,
                        szInfoTitle: wide(if reminder {
                            "Stash · Напоминание"
                        } else {
                            "Stash"
                        }),
                        szInfo: wide(&message),
                        dwInfoFlags: NIIF_INFO
                            | NIIF_RESPECT_QUIET_TIME
                            | if reminder { 0 } else { NIIF_NOSOUND },
                        ..tray
                    };
                    unsafe {
                        Shell_NotifyIconW(NIM_MODIFY, &info);
                    }
                }
            }
            _ => unsafe {
                DispatchMessageW(&msg);
            },
        }
    }

    unsafe {
        Shell_NotifyIconW(NIM_DELETE, &tray);
        if !tray.hIcon.is_null() {
            DestroyIcon(tray.hIcon);
        }
    }
}

fn wide<const N: usize>(text: &str) -> [u16; N] {
    let mut buf = [0; N];
    for (slot, c) in buf[..N - 1].iter_mut().zip(text.encode_utf16()) {
        *slot = c;
    }
    buf
}

fn make_icon(mut icon: egui::IconData) -> HICON {
    let (w, h) = (icon.width as usize, icon.height as usize);
    if w == 0 || h == 0 || w.checked_mul(h).and_then(|n| n.checked_mul(4)) != Some(icon.rgba.len())
    {
        return null_mut();
    }
    // CreateIcon expects BGRA and a separate word-aligned, one-bit AND mask.
    let stride = w.div_ceil(16) * 2;
    let mut mask = vec![0u8; stride * h];
    let (pixels, _) = icon.rgba.as_chunks_mut::<4>();
    for (i, pixel) in pixels.iter_mut().enumerate() {
        pixel.swap(0, 2);
        if pixel[3] == 0 {
            mask[(i / w) * stride + (i % w) / 8] |= 0x80 >> (i % w % 8);
        }
    }
    unsafe {
        CreateIcon(
            GetModuleHandleW(null()),
            w as i32,
            h as i32,
            1,
            32,
            mask.as_ptr(),
            icon.rgba.as_ptr(),
        )
    }
}

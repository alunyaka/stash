//! Additional handling for the Windows editor. egui-winit only emits Paste for text.
use crate::{capture, shell, store::Incoming};
use std::{
    cell::{Cell, RefCell},
    mem::{size_of, zeroed},
    ptr::{null, null_mut},
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::{HWND, POINT, RECT},
        Graphics::Gdi::{
            GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow, MONITORINFO,
            MONITOR_DEFAULTTONEAREST,
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_V},
            WindowsAndMessaging::*,
        },
    },
};
use winit::{
    platform::windows::EventLoopBuilderExtWindows,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
};

type Paste = Result<Vec<Incoming>, String>;

// winit dispatches the editor's window messages and paints on the same thread.
thread_local! {
    static MAIN: Cell<isize> = const { Cell::new(0) };
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static EDITOR: Cell<isize> = const { Cell::new(0) };
    static QUICK: Cell<isize> = const { Cell::new(0) };
    static PASTE: RefCell<Option<Paste>> = const { RefCell::new(None) };
    static QUICK_PASTE: RefCell<Option<Paste>> = const { RefCell::new(None) };
}

pub fn init(main_hwnd: isize) {
    MAIN.set(main_hwnd);
}

pub fn hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    match cc.window_handle().map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

pub fn editor_window(handle: isize) {
    EDITOR.set(handle);
}

pub fn take_paste() -> Option<Paste> {
    PASTE.take()
}

pub fn take_quick_paste() -> Option<Paste> {
    QUICK_PASTE.take()
}

#[derive(Default)]
pub struct QuickWindow {
    previous: Option<(isize, u32)>,
    work_area: Option<RECT>,
}

impl QuickWindow {
    /// Sample the foreground window before creating the native viewport.
    pub fn prepare(&mut self) {
        unsafe {
            let active = GetForegroundWindow();
            let visible = !active.is_null() && IsWindowVisible(active) != 0;
            if visible && active as isize != QUICK.get() {
                self.previous = Some((
                    active as isize,
                    GetWindowThreadProcessId(active, null_mut()),
                ));
            }
            let monitor = if visible {
                MonitorFromWindow(active, MONITOR_DEFAULTTONEAREST)
            } else {
                let mut cursor: POINT = zeroed();
                GetCursorPos(&mut cursor);
                MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST)
            };
            let mut info = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..zeroed()
            };
            self.work_area = (GetMonitorInfoW(monitor, &mut info) != 0).then_some(info.rcWork);
        }
    }

    /// eframe has created this viewport by the time its UI callback runs.
    pub fn activate(&mut self) {
        unsafe {
            // Only accept a top-level window belonging to our UI thread.
            let mut window = null_mut();
            loop {
                window = FindWindowExW(null_mut(), window, null(), w!("Stash — Быстрая запись"));
                if window.is_null() {
                    return;
                }
                if GetWindowThreadProcessId(window, null_mut()) == GetCurrentThreadId() {
                    break;
                }
            }
            QUICK.set(window as isize);
            if IsIconic(window) != 0 {
                ShowWindow(window, SW_RESTORE);
            }
            if let Some(work) = self.work_area {
                // Moving across monitors may synchronously resize the window
                // in WM_DPICHANGED. Recheck its physical bounds once.
                for _ in 0..2 {
                    let mut rect: RECT = zeroed();
                    if GetWindowRect(window, &mut rect) == 0 {
                        break;
                    }
                    let x =
                        work.left + (work.right - work.left - (rect.right - rect.left)).max(0) / 2;
                    let y =
                        work.top + (work.bottom - work.top - (rect.bottom - rect.top)).max(0) / 2;
                    if (x, y) == (rect.left, rect.top) {
                        break;
                    }
                    SetWindowPos(
                        window,
                        null_mut(),
                        x,
                        y,
                        0,
                        0,
                        SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                }
            }
            shell::activate(window as isize);
        }
    }

    pub fn close(&mut self) {
        let quick = QUICK.replace(0);
        QUICK_PASTE.take();
        if let Some((previous, thread)) = self.previous.take() {
            let previous = previous as HWND;
            unsafe {
                // Leave focus alone if the user has already switched away.
                if quick != 0
                    && GetForegroundWindow() as isize == quick
                    && IsWindowVisible(previous) != 0
                    && IsIconic(previous) == 0
                    && GetWindowThreadProcessId(previous, null_mut()) == thread
                {
                    SetForegroundWindow(previous);
                }
            }
        }
        wake_hidden_main();
    }
}

// eframe paints an immediate viewport from its parent's update. A hidden
// parent may miss an invalidation, so forward only child paints, coalesced.
fn wake_hidden_main() {
    let main = MAIN.get() as HWND;
    unsafe {
        if !main.is_null()
            && !WAKE_PENDING.get()
            && (IsWindowVisible(main) == 0 || IsIconic(main) != 0)
        {
            WAKE_PENDING.set(PostMessageW(main, WM_PAINT, 0, 0) != 0);
        }
    }
}

pub fn install_paste_handler(builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>) {
    // This callback is scoped to our own message loop, never to other applications.
    builder.with_msg_hook(|ptr| unsafe {
        let msg = &*ptr.cast::<MSG>();
        if msg.hwnd.is_null() {
            return false;
        }
        let target = msg.hwnd as isize;
        if msg.message == WM_PAINT {
            if target == MAIN.get() {
                WAKE_PENDING.set(false);
            } else if target == QUICK.get() {
                wake_hidden_main();
            }
            return false;
        }
        let quick = target == QUICK.get();
        if msg.message != WM_KEYDOWN
            || msg.wParam != VK_V as usize
            || (!quick && EDITOR.get() != target)
            || GetForegroundWindow() != msg.hwnd
            || GetKeyState(VK_CONTROL as i32) >= 0
        {
            return false;
        }
        let paste = capture::paste_files_or_image();
        if matches!(&paste, Ok(files) if files.is_empty()) {
            return false; // egui will insert text at the cursor.
        }
        if quick {
            QUICK_PASTE.replace(Some(paste));
        } else {
            PASTE.replace(Some(paste));
        }
        PostMessageW(msg.hwnd, WM_PAINT, 0, 0);
        true
    });
}

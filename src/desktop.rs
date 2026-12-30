//! Native quick windows and file/image pasting for the Windows editors.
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
            CreateRoundRectRgn, DeleteObject, GetMonitorInfoW, MonitorFromPoint, MonitorFromWindow,
            SetWindowRgn, MONITORINFO, MONITOR_DEFAULTTONEAREST,
        },
        System::Threading::GetCurrentThreadId,
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_V},
            WindowsAndMessaging::*,
        },
    },
};
use winit::{
    platform::windows::EventLoopBuilderExtWindows,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
};

mod drag;
mod insert;
pub(crate) use drag::drag_file;
pub(crate) use insert::PasteRequest;

type Paste = Result<Vec<Incoming>, String>;

// winit dispatches the editor's window messages and paints on the same thread.
thread_local! {
    static MAIN: Cell<isize> = const { Cell::new(0) };
    static WAKE_PENDING: Cell<bool> = const { Cell::new(false) };
    static EDITOR: Cell<isize> = const { Cell::new(0) };
    static QUICK: Cell<isize> = const { Cell::new(0) };
    static SEARCH: Cell<isize> = const { Cell::new(0) };
    static PREVIOUS: Cell<Option<insert::Target>> = const { Cell::new(None) };
    static SHAPE: Cell<Option<(isize, i32, i32, u32)>> = const { Cell::new(None) };
    static PASTE: RefCell<Option<Paste>> = const { RefCell::new(None) };
    static QUICK_PASTE: RefCell<Option<Paste>> = const { RefCell::new(None) };
}

pub fn init(main_hwnd: isize) {
    MAIN.set(main_hwnd);
}

pub fn main_handle() -> isize {
    MAIN.get()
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
    search: bool,
    work_area: Option<RECT>,
    paste_target: Option<insert::Target>,
}

impl QuickWindow {
    pub fn search() -> Self {
        Self {
            search: true,
            ..Self::default()
        }
    }

    /// Sample the foreground window before creating the native viewport.
    pub fn prepare(&mut self) {
        unsafe {
            let active = GetForegroundWindow();
            let visible = !active.is_null() && IsWindowVisible(active) != 0;
            // Both popups share the return target. When switching between
            // them the dismissed viewport may still be the foreground HWND.
            if visible {
                let thread = GetWindowThreadProcessId(active, null_mut());
                if thread != GetCurrentThreadId() || active as isize == MAIN.get() {
                    PREVIOUS.set(insert::Target::capture(active));
                }
            } else {
                PREVIOUS.set(None);
            }
            // A previous popup can return focus, but cannot nominate a
            // different window for an explicit paste in this finder session.
            if self.search && (active.is_null() || active as isize != SEARCH.get()) {
                self.paste_target = PREVIOUS.get().filter(|target| target.is_window(active));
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
            let title = if self.search {
                w!("Stash — Поиск")
            } else {
                w!("Stash — Быстрая запись")
            };
            let mut window = null_mut();
            loop {
                window = FindWindowExW(null_mut(), window, null(), title);
                if window.is_null() {
                    return;
                }
                if GetWindowThreadProcessId(window, null_mut()) == GetCurrentThreadId() {
                    break;
                }
            }
            if self.search {
                SEARCH.set(window as isize);
            } else {
                QUICK.set(window as isize);
            }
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
                    // Reserve the expanded search height once. Changing the
                    // result count then resizes downward without recentering.
                    let height = if self.search {
                        scaled(crate::ui::FINDER_HEIGHT as i32, window)
                    } else {
                        rect.bottom - rect.top
                    };
                    let y = work.top + (work.bottom - work.top - height).max(0) / 2;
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
            round_corners(window);
            shell::activate(window as isize);
        }
    }

    pub fn close(&mut self) {
        let quick = if self.search {
            SEARCH.replace(0)
        } else {
            QUICK_PASTE.take();
            QUICK.replace(0)
        };
        SHAPE.set(None);
        if let Some(previous) = PREVIOUS.get() {
            previous.restore(quick);
        }
        wake_hidden_main();
    }
}

unsafe fn scaled(logical: i32, window: HWND) -> i32 {
    let dpi = GetDpiForWindow(window);
    if dpi == 0 {
        logical
    } else {
        (logical * dpi as i32 + 48) / 96
    }
}

// A real window region clips both painting and hit testing on Windows 10/11.
// winit invalidates the client area after every InnerSize change. Refresh
// the mask at the first paint of the new size, never on unchanged frames.
unsafe fn round_corners(window: HWND) {
    let mut rect: RECT = zeroed();
    if GetWindowRect(window, &mut rect) == 0 {
        return;
    }
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    let diameter = scaled(32, window);
    let shape = Some((window as isize, w, h, diameter as u32));
    if w <= 0 || h <= 0 || SHAPE.get() == shape {
        return;
    }
    let region = CreateRoundRectRgn(0, 0, w + 1, h + 1, diameter, diameter);
    if !region.is_null() {
        if SetWindowRgn(window, region, 1) == 0 {
            DeleteObject(region);
        } else {
            // Windows owns the region on success.
            SHAPE.set(shape);
        }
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
            } else if target == QUICK.get() || target == SEARCH.get() {
                round_corners(msg.hwnd);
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

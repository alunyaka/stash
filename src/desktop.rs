//! Additional handling for the Windows editor. egui-winit only emits Paste for text.
use crate::{capture, store::Incoming};
use std::cell::{Cell, RefCell};
use windows_sys::Win32::UI::{
    Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_V},
    WindowsAndMessaging::{GetForegroundWindow, PostMessageW, MSG, WM_KEYDOWN, WM_PAINT},
};
use winit::{
    platform::windows::EventLoopBuilderExtWindows,
    raw_window_handle::{HasWindowHandle, RawWindowHandle},
};

type Paste = Result<Vec<Incoming>, String>;

// winit dispatches the editor's window messages and paints on the same thread.
thread_local! {
    static EDITOR: Cell<isize> = const { Cell::new(0) };
    static PASTE: RefCell<Option<Paste>> = const { RefCell::new(None) };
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

pub fn install_paste_handler(builder: &mut eframe::EventLoopBuilder<eframe::UserEvent>) {
    // This callback is scoped to our own message loop, never to other applications.
    builder.with_msg_hook(|ptr| unsafe {
        let msg = &*ptr.cast::<MSG>();
        if msg.message != WM_KEYDOWN
            || msg.wParam != VK_V as usize
            || msg.hwnd.is_null()
            || EDITOR.get() != msg.hwnd as isize
            || GetForegroundWindow() != msg.hwnd
            || GetKeyState(VK_CONTROL as i32) >= 0
        {
            return false;
        }
        let paste = capture::paste_files_or_image();
        if matches!(&paste, Ok(files) if files.is_empty()) {
            return false; // egui will insert text at the cursor.
        }
        PASTE.replace(Some(paste));
        PostMessageW(msg.hwnd, WM_PAINT, 0, 0);
        true
    });
}

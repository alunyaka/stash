//! Explicit foreground paste, scoped to a single finder invocation.
use crate::store::Entry;
use std::{
    mem::{size_of, zeroed},
    ptr::null_mut,
    time::{Duration, Instant},
};
use windows_sys::Win32::{
    Foundation::HWND,
    System::{DataExchange::GetClipboardSequenceNumber, Threading::GetCurrentProcessId},
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

const MANUAL: &str = "Запись скопирована. Вернитесь в нужное окно и нажмите Ctrl+V.";
const CHANGED: &str = "Буфер обмена изменился. Вставка отменена.";
const FAILED: &str = "Не удалось записать в буфер обмена.";

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Target {
    window: isize,
    thread: u32,
    process: u32,
    focus: Option<isize>,
}

impl Target {
    pub(super) fn capture(window: HWND) -> Option<Self> {
        let mut process = 0;
        let thread = unsafe { GetWindowThreadProcessId(window, &mut process) };
        if process == 0 || thread == 0 {
            return None;
        }
        Some(Self {
            window: window as isize,
            thread,
            process,
            focus: focused_control(window, thread, process),
        })
    }

    pub(super) fn is_window(self, window: HWND) -> bool {
        self.window == window as isize
    }

    pub(super) fn restore(self, popup: isize) -> bool {
        let window = self.window as HWND;
        let mut process = 0;
        // Never take focus back from a window the user switched to.
        unsafe {
            popup != 0
                && IsWindowVisible(window) != 0
                && IsIconic(window) == 0
                && GetWindowThreadProcessId(window, &mut process) == self.thread
                && self.process == process
                && GetForegroundWindow() as isize == popup
                && SetForegroundWindow(window) != 0
        }
    }

    fn accepts(self, current: Option<Self>, own_process: u32) -> bool {
        self.process != own_process && self.focus.is_some() && current == Some(self)
    }
}

fn focused_control(window: HWND, thread: u32, process: u32) -> Option<isize> {
    unsafe {
        let mut info: GUITHREADINFO = zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        let mut pid = 0;
        if GetGUIThreadInfo(thread, &mut info) == 0
            || info.hwndActive != window
            || info.hwndFocus.is_null()
            || !info.hwndMenuOwner.is_null()
            || GetWindowThreadProcessId(info.hwndFocus, &mut pid) != thread
            || pid != process
        {
            return None;
        }
        // Avoid pasting into native password fields or terminal controls.
        for handle in [window, info.hwndFocus] {
            let mut class = [0u16; 128];
            let n = GetClassNameW(handle, class.as_mut_ptr(), class.len() as i32);
            if n == 0 {
                return None;
            }
            let name = String::from_utf16_lossy(&class[..n as usize]).to_ascii_lowercase();
            if matches!(
                name.as_str(),
                "consolewindowclass" | "cascadia_hosting_window_class" | "mintty"
            ) || (name == "edit" || name.starts_with("richedit"))
                && GetWindowLongW(handle, GWL_STYLE) & ES_PASSWORD != 0
            {
                return None;
            }
        }
        Some(info.hwndFocus as isize)
    }
}

pub(crate) struct PasteRequest {
    target: Target,
    sequence: u32,
    started: Instant,
}

impl PasteRequest {
    pub(crate) fn start(
        entry: &Entry,
        popup: Option<&super::QuickWindow>,
    ) -> Result<Self, &'static str> {
        // egui's copy_text is deferred until the end of the frame. Write
        // synchronously here so Ctrl+V cannot use the old clipboard.
        let before = sequence();
        let mut clipboard = arboard::Clipboard::new().map_err(|_| FAILED)?;
        if entry.body.is_empty() {
            let paths: Vec<_> = entry.files.iter().map(|file| &file.path).collect();
            clipboard.set().file_list(&paths).map_err(|_| FAILED)?;
        } else {
            clipboard.set_text(entry.body.clone()).map_err(|_| FAILED)?;
        }
        drop(clipboard);
        let sequence = sequence();
        let target = popup.and_then(|window| window.paste_target).ok_or(MANUAL)?;
        if before == 0
            || sequence == 0
            || sequence == before
            || target.focus.is_none()
            || target.process == unsafe { GetCurrentProcessId() }
        {
            return Err(MANUAL);
        }
        Ok(Self {
            target,
            sequence,
            started: Instant::now(),
        })
    }

    // Poll only from the foreground finder. Let the original Shift+Enter
    // finish there without sleeping or holding up the user's input.
    pub(crate) fn poll(&self) -> Option<Result<(), &'static str>> {
        let popup = super::SEARCH.get();
        if popup == 0
            || unsafe { GetForegroundWindow() } as isize != popup
            || self.started.elapsed() > Duration::from_millis(1200)
        {
            return Some(Err(MANUAL));
        }
        if sequence() != self.sequence {
            return Some(Err(CHANGED));
        }
        if keys_down() {
            return None;
        }
        if !self.target.restore(popup) {
            return Some(Err(MANUAL));
        }
        // Foreground activation on another thread is asynchronous. Wait
        // briefly for its message queue, then verify the exact focus again.
        let window = self.target.window as HWND;
        let ready = unsafe {
            SendMessageTimeoutW(
                window,
                WM_NULL,
                0,
                0,
                SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                120,
                null_mut(),
            )
        };
        let pid = unsafe { GetCurrentProcessId() };
        if ready == 0 || !self.target.accepts(Target::capture(window), pid) {
            return Some(Err(MANUAL));
        }
        if sequence() != self.sequence {
            return Some(Err(CHANGED));
        }
        if keys_down() || unsafe { GetForegroundWindow() } != window || !send_paste() {
            return Some(Err(MANUAL));
        }
        Some(Ok(()))
    }
}

fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn keys_down() -> bool {
    [
        VK_SHIFT, VK_RETURN, VK_CONTROL, VK_MENU, VK_LWIN, VK_RWIN, VK_V,
    ]
    .iter()
    .any(|&key| unsafe { GetAsyncKeyState(key.into()) } < 0)
}

fn send_paste() -> bool {
    let key = |vk, flags| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let keys = [
        key(VK_CONTROL, 0),
        key(VK_V, 0),
        key(VK_V, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    let size = size_of::<INPUT>() as i32;
    let sent = unsafe { SendInput(4, keys.as_ptr(), size) };
    if sent > 0 && sent < 4 {
        // Never leave Ctrl or V down if Windows accepted only part of the batch.
        unsafe { SendInput(2, keys[2..].as_ptr(), size) };
    }
    sent == 4
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_original_external_focused_control_can_receive_a_paste() {
        let target = Target {
            window: 10,
            thread: 22,
            process: 31,
            focus: Some(44),
        };
        assert!(target.accepts(Some(target), 50));
        assert!(!target.accepts(Some(target), 31));
        assert!(!target.accepts(None, 50));
        for other in [
            Target {
                process: 55,
                ..target
            },
            Target {
                thread: 56,
                ..target
            },
            Target {
                window: 57,
                ..target
            },
            Target {
                focus: Some(58),
                ..target
            },
            Target {
                focus: None,
                ..target
            },
        ] {
            assert!(!target.accepts(Some(other), 50));
        }
        let unknown = Target {
            focus: None,
            ..target
        };
        assert!(!unknown.accepts(Some(unknown), 50));
    }
}

//! One-shot Windows clipboard access. Only called on explicit capture or paste.
use crate::{
    clipboard_source::{application, source_url, MAX_HEADER},
    store::{CaptureSource, Draft, Incoming},
};
use arboard::Clipboard;
use image::{codecs::png::PngEncoder, ExtendedColorType, ImageEncoder};
use stash::location::SourcePrefs;
use std::{
    mem::size_of,
    thread::sleep,
    time::{Duration, Instant},
};
use windows_sys::{
    core::s,
    Win32::{
        Foundation::{CloseHandle, HWND},
        System::{
            DataExchange::{
                GetClipboardOwner, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
                RegisterClipboardFormatA,
            },
            Ole::{CF_HDROP, CF_UNICODETEXT},
            Threading::{
                OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
            },
        },
        UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
    },
};

const MANUAL: &str = "Здесь быстрый захват недоступен. Откройте быструю запись и вставьте вручную.";
const UNCHANGED: &str = "Не удалось подтвердить копирование. Ничего не сохранено.";
const BUSY: &str = "Буфер обмена недоступен. Попробуйте ещё раз.";

fn process_id(window: HWND) -> u32 {
    let mut pid = 0;
    if !window.is_null() {
        unsafe { GetWindowThreadProcessId(window, &mut pid) };
    }
    pid
}

fn executable(pid: u32) -> Option<String> {
    let mut path = [0u16; 1024];
    let mut len = path.len() as u32;
    // SAFETY: the buffer size is in UTF-16 units. The handle is owned here.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if ok == 0 {
            return None;
        }
    }
    let name = String::from_utf16_lossy(&path[..len as usize]);
    Some(name.rsplit('\\').next()?.to_ascii_lowercase())
}

fn focused_control() -> Option<HWND> {
    // SAFETY: GUITHREADINFO is a plain Win32 output structure.
    unsafe {
        let mut info: GUITHREADINFO = std::mem::zeroed();
        info.cbSize = size_of::<GUITHREADINFO>() as u32;
        (GetGUIThreadInfo(0, &mut info) != 0 && !info.hwndFocus.is_null()).then_some(info.hwndFocus)
    }
}

fn window_title(window: HWND) -> String {
    let mut title = [0u16; 513];
    // SAFETY: includes space for the terminating NUL. Only request the caption
    // of the foreground window, never text of a child input control.
    let len = unsafe { GetWindowTextW(window, title.as_mut_ptr(), title.len() as i32) };
    String::from_utf16_lossy(&title[..len as usize])
}

// arboard's Get::text consumes the first clipboard guard. Only after a
// successful capture, make one non-retrying attempt to read that exact
// generation again, with another RAII guard. No unbounded HTML allocation.
fn clipboard_url(copied: u32, pid: u32) -> Option<String> {
    let format = clipboard_win::register_format("HTML Format")?.get();
    let mut prefix = [0u8; MAX_HEADER];
    let len = {
        let _guard = clipboard_win::Clipboard::new().ok()?;
        if sequence() != copied
            || process_id(unsafe { GetClipboardOwner() }) != pid
            || !clipboard_win::is_format_avail(format)
        {
            return None;
        }
        clipboard_win::raw::get(format, &mut prefix).ok()?
    };
    source_url(&prefix[..len])
}

fn check_target(name: &str, focus: HWND) -> Result<(), String> {
    let mut class = [0u16; 128];
    let len = unsafe { GetClassNameW(focus, class.as_mut_ptr(), class.len() as i32) };
    if len == 0 {
        return Err(MANUAL.into());
    }
    let class = String::from_utf16_lossy(&class[..len as usize]).to_ascii_lowercase();
    if (class == "edit" || class.starts_with("richedit"))
        && unsafe { GetWindowLongW(focus, GWL_STYLE) } & ES_PASSWORD != 0
    {
        return Err(MANUAL.into());
    }
    // Notepad++ may copy the current line even with an empty selection.
    if name == "notepad++.exe" {
        const SCI_GETSELECTIONEMPTY: u32 = 2650;
        let mut empty = 1;
        if class != "scintilla"
            || unsafe {
                SendMessageTimeoutW(
                    focus,
                    SCI_GETSELECTIONEMPTY,
                    0,
                    0,
                    SMTO_ABORTIFHUNG | SMTO_ERRORONEXIT,
                    100,
                    &mut empty,
                )
            } == 0
            || empty != 0
        {
            return Err("Сначала выделите текст в редакторе.".into());
        }
    }
    Ok(())
}

fn key(vk: u16, flags: u32) -> INPUT {
    INPUT {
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
    }
}

fn send_copy() -> Result<(), String> {
    let keys = [
        key(VK_CONTROL, 0),
        key(VK_C, 0),
        key(VK_C, KEYEVENTF_KEYUP),
        key(VK_CONTROL, KEYEVENTF_KEYUP),
    ];
    // SAFETY: each element is an initialized INPUT_KEYBOARD.
    let sent = unsafe { SendInput(keys.len() as u32, keys.as_ptr(), size_of::<INPUT>() as i32) };
    if sent as usize != keys.len() {
        // Do not leave a modifier pressed after a partial SendInput.
        if sent > 0 {
            unsafe { SendInput(2, keys[2..].as_ptr(), size_of::<INPUT>() as i32) };
        }
        return Err(MANUAL.into());
    }
    Ok(())
}

fn sequence() -> u32 {
    unsafe { GetClipboardSequenceNumber() }
}

fn is_fresh(before: u32, now: u32, pid: u32, owner: u32) -> bool {
    before != 0 && now != 0 && before != now && pid != 0 && pid == owner
}

pub fn selection(trigger: u16, prefs: SourcePrefs) -> Result<(Draft, CaptureSource), String> {
    let window = unsafe { GetForegroundWindow() };
    let pid = process_id(window);
    let name = executable(pid).ok_or(MANUAL)?;
    let app = application(&name).ok_or(MANUAL)?;
    let focus = focused_control().ok_or(MANUAL)?;
    let still_focused = || {
        (unsafe { GetForegroundWindow() == window })
            && process_id(window) == pid
            && focused_control() == Some(focus)
    };
    let started = Instant::now();
    while [
        trigger, VK_C, VK_CONTROL, VK_MENU, VK_SHIFT, VK_LWIN, VK_RWIN,
    ]
    .iter()
    .any(|&vk| unsafe { GetAsyncKeyState(vk.into()) } < 0)
    {
        if !still_focused() || started.elapsed() > Duration::from_millis(1500) {
            return Err(UNCHANGED.into());
        }
        sleep(Duration::from_millis(12));
    }
    check_target(&name, focus)?;
    let before = sequence();
    if before == 0 || !still_focused() {
        return Err(UNCHANGED.into());
    }
    send_copy()?;
    let started = Instant::now();
    let copied = loop {
        let current = sequence();
        if current != before {
            break current;
        }
        if !still_focused() || started.elapsed() > Duration::from_millis(700) {
            return Err(UNCHANGED.into());
        }
        sleep(Duration::from_millis(12));
    };

    // On Windows arboard's Get holds OpenClipboard for this read. Check
    // freshness again after opening, then discard any racing updates.
    let mut clipboard = Clipboard::new().map_err(|_| BUSY)?;
    let read = clipboard.get();
    let owner = process_id(unsafe { GetClipboardOwner() });
    if sequence() != copied || !still_focused() || !is_fresh(before, copied, pid, owner) {
        return Err(UNCHANGED.into());
    }
    // Respect opt-outs conservatively, including data from password managers.
    for marker in [
        s!("ExcludeClipboardContentFromMonitorProcessing"),
        s!("CanIncludeInClipboardHistory"),
        s!("Clipboard Viewer Ignore"),
    ] {
        let format = unsafe { RegisterClipboardFormatA(marker) };
        if format == 0 || unsafe { IsClipboardFormatAvailable(format) } != 0 {
            return Err(MANUAL.into());
        }
    }
    let mut draft = Draft::default();
    if unsafe { IsClipboardFormatAvailable(CF_UNICODETEXT.into()) } != 0
        && unsafe { IsClipboardFormatAvailable(CF_HDROP.into()) } == 0
    {
        draft.body = read.text().map_err(|_| UNCHANGED)?.replace("\r\n", "\n");
    } else {
        draft.files = attachments(read)?;
    }
    if (draft.body.trim().is_empty() && draft.files.is_empty())
        || sequence() != copied
        || !still_focused()
        || process_id(unsafe { GetClipboardOwner() }) != pid
    {
        return Err(UNCHANGED.into());
    }
    let mut source = CaptureSource::default();
    if !draft.body.is_empty() && (prefs.window || prefs.url) {
        let details = app.details(
            prefs,
            || window_title(window),
            || clipboard_url(copied, pid),
        );
        // Optional provenance must not prevent a verified text capture. If
        // context changed during the extra read, just discard the details.
        if still_focused()
            && sequence() == copied
            && process_id(unsafe { GetClipboardOwner() }) == pid
        {
            source = details;
        }
    }
    Ok((draft, source))
}

/// egui handles text itself, so manual paste only imports files and images.
pub fn paste_files_or_image() -> Result<Vec<Incoming>, String> {
    let mut clipboard = Clipboard::new().map_err(|_| BUSY)?;
    attachments(clipboard.get())
}

fn attachments(read: arboard::Get<'_>) -> Result<Vec<Incoming>, String> {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP.into()) } != 0 {
        let paths = read
            .file_list()
            .map_err(|_| "Не удалось прочитать список файлов.")?;
        return Ok(paths.into_iter().map(Incoming::File).collect());
    }
    let image = match read.image() {
        Ok(img) => img,
        Err(arboard::Error::ContentNotAvailable) => return Ok(Vec::new()),
        Err(_) => return Err("Не удалось вставить изображение.".into()),
    };
    let mut bytes = Vec::new();
    PngEncoder::new(&mut bytes)
        .write_image(
            &image.bytes,
            image.width as u32,
            image.height as u32,
            ExtendedColorType::Rgba8,
        )
        .map_err(|_| "Не удалось подготовить PNG.")?;
    Ok(vec![Incoming::Png(bytes)])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reject_stale_or_unattributed_clipboard() {
        assert!(!is_fresh(14, 14, 3, 3));
        assert!(!is_fresh(14, 15, 3, 4));
        assert!(!is_fresh(14, 15, 0, 0));
        assert!(!is_fresh(14, 0, 3, 3));
        assert!(!is_fresh(0, 15, 3, 3));
        assert!(is_fresh(14, 15, 3, 3));
    }

    #[test]
    fn capture_is_opt_in_per_application() {
        for name in [
            "cmd.exe",
            "windowsterminal.exe",
            "code.exe",
            "keepass.exe",
            "unknown.exe",
        ] {
            assert!(application(name).is_none());
        }
        assert!(application("notepad.exe").is_some());
        assert!(application("explorer.exe").is_some());
    }
}

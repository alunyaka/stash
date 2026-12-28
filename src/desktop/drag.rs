//! Drag a saved file to another application using the standard Shell data object.
//! Never put a file on the clipboard, run an attachment, or offer a move operation.
use anyhow::{ensure, Context, Result};
use std::{fs, path::Path};
use windows::Win32::{
    Foundation::{BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK},
    System::{
        Com::IDataObject,
        Ole::{
            DoDragDrop, IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, DROPEFFECT,
            DROPEFFECT_COPY,
        },
        SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS},
    },
    UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
};
use windows_core::{implement, HRESULT, HSTRING};
use windows_sys::Win32::{
    Foundation::{HWND, POINT},
    Graphics::Gdi::ScreenToClient,
    UI::{
        Input::KeyboardAndMouse::{GetCapture, ReleaseCapture},
        WindowsAndMessaging::{GetCursorPos, PostMessageW, WM_LBUTTONUP, WM_MOUSEMOVE},
    },
};

// winit already initializes OLE for incoming drops. Balance our own call even
// when it returns S_FALSE, and release the shell objects before leaving the STA.
struct Ole;

impl Drop for Ole {
    fn drop(&mut self) {
        unsafe { OleUninitialize() };
    }
}

impl Ole {
    fn enter() -> Result<Self> {
        unsafe { OleInitialize(None) }.context("Не удалось запустить перетаскивание Windows")?;
        Ok(Self)
    }

    fn file(&self, path: &Path) -> Result<IDataObject> {
        ensure!(
            path.is_absolute() && fs::symlink_metadata(path).is_ok_and(|m| m.is_file()),
            "Файл вложения недоступен"
        );
        let name = HSTRING::from(path);
        // Export supplies a validated filename in its own staging directory.
        unsafe {
            let item: IShellItem =
                SHCreateItemFromParsingName(&name, None).context("Windows не нашла вложение")?;
            item.BindToHandler(None, &BHID_DataObject)
                .context("Не удалось подготовить вложение")
        }
    }
}

#[implement(IDropSource)]
struct FileDrag;

impl IDropSource_Impl for FileDrag_Impl {
    fn QueryContinueDrag(&self, escape: BOOL, keys: MODIFIERKEYS_FLAGS) -> HRESULT {
        if escape.as_bool() {
            DRAGDROP_S_CANCEL
        } else if keys.contains(MK_LBUTTON) {
            S_OK
        } else {
            DRAGDROP_S_DROP
        }
    }

    fn GiveFeedback(&self, _: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

pub(crate) fn drag_file(path: &Path) -> Result<(), String> {
    drag(path).map_err(|e| format!("{e:#}"))
}

fn drag(path: &Path) -> Result<()> {
    let window = super::MAIN.get() as HWND;
    ensure!(!window.is_null(), "Окно Stash недоступно");
    let ole = Ole::enter()?;
    let data = ole.file(path)?;
    let source: IDropSource = FileDrag.into();
    unsafe {
        // winit captured the pointer on button down. Hand it to the shell's
        // modal drag loop. A late frame after release must not start a drag.
        if GetCapture() != window {
            return Ok(());
        }
        ReleaseCapture();
        let mut effect = DROPEFFECT::default();
        let result = DoDragDrop(&data, &source, DROPEFFECT_COPY, &mut effect);
        finish_gesture(window);
        // DRAGDROP_S_CANCEL is a success HRESULT, with no resulting effect.
        result.ok().context("Не удалось перетащить вложение")?;
    }
    Ok(())
}

fn finish_gesture(window: HWND) {
    // OLE consumes the release. egui-winit ignores button events after CursorLeft
    // until the next move. Report the final position before releasing so the
    // next drag starts cleanly. Send only to our window, never the drop target.
    let mut point = POINT { x: 0, y: 0 };
    unsafe {
        let mut position = 0;
        if GetCursorPos(&mut point) != 0 && ScreenToClient(window, &mut point) != 0 {
            position = (point.x as u16 as isize) | ((point.y as u16 as isize) << 16);
            PostMessageW(window, WM_MOUSEMOVE, 0, position);
        }
        PostMessageW(window, WM_LBUTTONUP, 0, position);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::{
        Com::{DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL},
        Ole::CF_HDROP,
    };

    #[test]
    fn drag_continues_until_release_and_escape_always_cancels() {
        let source: IDropSource = FileDrag.into();
        let released = MODIFIERKEYS_FLAGS::default();
        unsafe {
            assert_eq!(source.QueryContinueDrag(false, MK_LBUTTON), S_OK);
            assert_eq!(source.QueryContinueDrag(false, released), DRAGDROP_S_DROP);
            for state in [MK_LBUTTON, released] {
                assert_eq!(source.QueryContinueDrag(true, state), DRAGDROP_S_CANCEL);
            }
        }
    }

    #[test]
    fn shell_offers_unicode_file_as_a_standard_file_drop() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("Снимок 1.png");
        fs::write(&file, b"original")?;
        let ole = Ole::enter()?;
        let data = ole.file(&file)?;
        let format = FORMATETC {
            cfFormat: CF_HDROP.0,
            dwAspect: DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: TYMED_HGLOBAL.0 as u32,
            ..Default::default()
        };
        unsafe { data.QueryGetData(&format) }.ok()?;
        assert_eq!(fs::read(file)?, b"original");
        assert!(ole.file(dir.path()).is_err());
        assert!(ole.file(&dir.path().join("missing.jpg")).is_err());
        assert!(ole.file(Path::new("relative.txt")).is_err());
        Ok(())
    }
}

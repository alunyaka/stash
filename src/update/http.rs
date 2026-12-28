//! Synchronous WinHTTP runs only on the background worker. Keep the system
//! trust store, certificate/hostname checks and proxy configuration. Reject
//! automatic redirects, cookies and authentication on these public requests.
use super::{cdn, latest, Asset, Release};
use anyhow::{bail, ensure, Context, Result};
use std::{
    ffi::c_void,
    io,
    ptr::{null, null_mut},
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
use windows_sys::Win32::Networking::WinHttp::*;

struct Handle(*mut c_void);
impl Handle {
    fn new(raw: *mut c_void) -> Result<Self> {
        if raw.is_null() {
            return Err(io::Error::last_os_error().into());
        }
        Ok(Self(raw))
    }
    fn set(&self, option: u32, value: u32) -> Result<()> {
        // SAFETY: all options used here take a DWORD copied by WinHTTP.
        ok(unsafe { WinHttpSetOption(self.0, option, (&value as *const u32).cast(), 4) })
    }
}
impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: each successful handle is uniquely owned by this wrapper.
        unsafe {
            WinHttpCloseHandle(self.0);
        }
    }
}

fn ok(status: i32) -> Result<()> {
    if status == 0 {
        let err = io::Error::last_os_error();
        let code = err.raw_os_error().unwrap_or_default() as u32;
        match code {
            ERROR_WINHTTP_TIMEOUT | ERROR_WINHTTP_NAME_NOT_RESOLVED | ERROR_WINHTTP_CANNOT_CONNECT =>
                bail!("Проверьте соединение и настройки прокси Windows. Код WinHTTP {code}."),
            ERROR_WINHTTP_SECURE_FAILURE | ERROR_WINHTTP_SECURE_FAILURE_PROXY =>
                bail!("Не удалось подтвердить безопасность соединения. Проверьте дату и время Windows. Код WinHTTP {code}."),
            _=>return Err(err.into()),
        }
    }
    Ok(())
}

pub(super) struct Client<'a> {
    session: Handle,
    cancel: &'a AtomicBool,
    start: Instant,
}

enum Response {
    Data(Vec<u8>),
    Redirect(String),
}

impl<'a> Client<'a> {
    pub fn new(cancel: &'a AtomicBool) -> Result<Self> {
        let agent = wide(concat!("Stash/", env!("CARGO_PKG_VERSION")));
        // SAFETY: agent is NUL terminated. This session is synchronous.
        let session = Handle::new(unsafe {
            WinHttpOpen(
                agent.as_ptr(),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                null(),
                null(),
                0,
            )
        })?;
        session.set(
            WINHTTP_OPTION_SECURE_PROTOCOLS,
            WINHTTP_FLAG_SECURE_PROTOCOL_TLS1_2,
        )?;
        ok(unsafe { WinHttpSetTimeouts(session.0, 8_000, 10_000, 15_000, 25_000) })?;
        Ok(Self {
            session,
            cancel,
            start: Instant::now(),
        })
    }

    pub fn check(&self) -> Result<Option<Release>> {
        let Response::Data(bytes) = self.get(
            "api.github.com",
            "/repos/alunyaka/stash/releases/latest",
            1024 * 1024,
        )?
        else {
            bail!("GitHub перенаправил запрос к списку релизов");
        };
        latest(&bytes, env!("CARGO_PKG_VERSION"))
    }

    pub fn asset(&self, asset: &Asset) -> Result<Vec<u8>> {
        let response = match self.get("github.com", &asset.path, asset.size)? {
            Response::Redirect(location) => {
                let (host, path) = cdn(&location)?;
                self.get(host, path, asset.size)?
            }
            data => data,
        };
        let Response::Data(bytes) = response else {
            bail!("Повторное перенаправление загрузки")
        };
        ensure!(
            bytes.len() == asset.size,
            "Размер файла отличается от указанного GitHub"
        );
        if let Some(hash) = &asset.digest {
            ensure!(
                super::package::sha256(&bytes)? == *hash,
                "Файл не прошёл проверку SHA-256 по данным GitHub"
            );
        }
        Ok(bytes)
    }

    pub fn active(&self) -> Result<()> {
        ensure!(!self.cancel.load(Ordering::Relaxed), "Загрузка отменена");
        ensure!(
            self.start.elapsed() < Duration::from_secs(240),
            "Превышено время ожидания GitHub"
        );
        Ok(())
    }

    fn get(&self, host: &str, path: &str, limit: usize) -> Result<Response> {
        self.active()?;
        let host = wide(host);
        let path = wide(path);
        // SAFETY: handle lifetimes are nested (request, connection, session).
        // Inputs are NUL-terminated UTF-16. No async callbacks retain buffers.
        let connect =
            Handle::new(unsafe { WinHttpConnect(self.session.0, host.as_ptr(), 443, 0) })?;
        let request = Handle::new(unsafe {
            WinHttpOpenRequest(
                connect.0,
                null(),
                path.as_ptr(),
                null(),
                null(),
                null(),
                WINHTTP_FLAG_SECURE,
            )
        })?;
        request.set(
            WINHTTP_OPTION_DISABLE_FEATURE,
            WINHTTP_DISABLE_COOKIES | WINHTTP_DISABLE_REDIRECTS | WINHTTP_DISABLE_AUTHENTICATION,
        )?;
        let mut status = 0u32;
        let mut size = 4;
        unsafe {
            ok(WinHttpSendRequest(request.0, null(), 0, null(), 0, 0, 0))
                .context("Не удалось подключиться к GitHub")?;
            ok(WinHttpReceiveResponse(request.0, null_mut())).context("Нет ответа от GitHub")?;
            ok(WinHttpQueryHeaders(
                request.0,
                WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
                null(),
                (&mut status as *mut u32).cast(),
                &mut size,
                null_mut(),
            ))?;
        }
        match status {
            200 => (),
            301 | 302 | 303 | 307 | 308 => {
                let mut header = vec![0u16; 8192];
                size = (header.len() * 2) as u32;
                // SAFETY: size specifies the capacity in bytes, excluding no
                // space for the NUL terminator. On success it excludes the NUL.
                ok(unsafe {
                    WinHttpQueryHeaders(
                        request.0,
                        WINHTTP_QUERY_LOCATION,
                        null(),
                        header.as_mut_ptr().cast(),
                        &mut size,
                        null_mut(),
                    )
                })?;
                return Ok(Response::Redirect(String::from_utf16(
                    &header[..size as usize / 2],
                )?));
            }
            403 | 429 => bail!("GitHub ограничил запросы. Повторите проверку позже."),
            _ => bail!("GitHub вернул HTTP {status}"),
        }
        let mut data = Vec::with_capacity(limit);
        let mut buffer = vec![0u8; 32 * 1024];
        loop {
            self.active()?;
            let mut n = 0;
            // SAFETY: buffer is writable for exactly the requested byte count.
            ok(unsafe {
                WinHttpReadData(
                    request.0,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut n,
                )
            })?;
            if n == 0 {
                break;
            }
            ensure!(
                data.len() + n as usize <= limit,
                "Ответ GitHub превышает допустимый размер"
            );
            data.extend_from_slice(&buffer[..n as usize]);
        }
        Ok(Response::Data(data))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

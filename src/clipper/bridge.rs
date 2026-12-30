//! Short-lived, anonymous pipes from the native host to the running writer.
//! No socket, spool directory, or listener thread. The tray only receives the
//! host PID and a pipe handle in that process, never a pointer or file path.
use super::{decode, read_frame, write_frame, Article, Outcome};
use crate::shell::{self, Action};
use anyhow::{ensure, Result};
use std::{
    fs::File,
    io::{Read, Write},
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{DuplicateHandle, DUPLICATE_SAME_ACCESS, HANDLE},
    Storage::FileSystem::{GetFileType, FILE_TYPE_PIPE},
    System::{
        Pipes::{CreatePipe, PeekNamedPipe},
        Threading::{
            GetCurrentProcess, OpenProcess, QueryFullProcessImageNameW, PROCESS_DUP_HANDLE,
            PROCESS_QUERY_LIMITED_INFORMATION,
        },
    },
    UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, PostMessageW},
};

const MAGIC: &[u8; 8] = b"StashCP1";
const READY: u8 = 1;
const SAVED: u8 = 2;
const INVALID: u8 = 3;
const DISABLED: u8 = 4;
const FAILED: u8 = 5;
const COMMITTING: u8 = 6;

fn image(process: HANDLE) -> Result<Vec<u16>> {
    let mut path = vec![0; 32768];
    let mut size = path.len() as u32;
    // SAFETY: QueryFullProcessImageNameW receives the capacity in wide characters.
    ensure!(unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut size) } != 0);
    path.truncate(size as usize);
    Ok(path)
}

fn peer(pid: u32, access: u32) -> Result<OwnedHandle> {
    ensure!(pid != 0 && pid != std::process::id());
    // SAFETY: OpenProcess returns an owned handle or null. Compare the OS
    // process images rather than trusting an arbitrary window with our class.
    unsafe {
        let raw = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | access, 0, pid);
        ensure!(!raw.is_null());
        let process = OwnedHandle::from_raw_handle(raw);
        ensure!(image(process.as_raw_handle())? == image(GetCurrentProcess())?);
        Ok(process)
    }
}

fn pipe() -> Result<(File, File)> {
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: CreatePipe provides two owned synchronous handles on success.
    unsafe {
        ensure!(CreatePipe(&mut read, &mut write, null(), 0) != 0);
        Ok((File::from_raw_handle(read), File::from_raw_handle(write)))
    }
}

fn copy_pipe(process: &OwnedHandle, value: usize) -> Result<File> {
    let mut raw = null_mut();
    // SAFETY: DuplicateHandle validates the foreign handle without closing
    // it. Own only the local duplicate, and accept synchronous pipes only.
    unsafe {
        ensure!(
            DuplicateHandle(
                process.as_raw_handle(),
                value as HANDLE,
                GetCurrentProcess(),
                &mut raw,
                0,
                0,
                DUPLICATE_SAME_ACCESS
            ) != 0
        );
        let local = File::from_raw_handle(raw);
        ensure!(GetFileType(local.as_raw_handle()) == FILE_TYPE_PIPE);
        Ok(local)
    }
}

fn send(bytes: &[u8]) -> Result<Outcome> {
    let (reader, mut writer) = pipe()?;
    let (mut ack, reply) = pipe()?;
    writer.write_all(MAGIC)?;
    writer.write_all(&(reply.as_raw_handle() as u64).to_le_bytes())?;
    // SAFETY: only pass integers, and retain both ends until the recipient
    // confirms duplication. Do not use the normal show/activate command.
    unsafe {
        let window = FindWindowW(shell::CLASS, null());
        ensure!(!window.is_null());
        let mut pid = 0;
        ensure!(GetWindowThreadProcessId(window, &mut pid) != 0);
        let _peer = peer(pid, 0)?;
        ensure!(
            PostMessageW(
                window,
                shell::CLIP,
                std::process::id() as usize,
                reader.as_raw_handle() as isize
            ) != 0
        );
        // Drop our copies if the other process exits during the handshake.
        for _ in 0..100 {
            let mut available = 0;
            ensure!(
                PeekNamedPipe(
                    ack.as_raw_handle(),
                    null_mut(),
                    0,
                    null_mut(),
                    &mut available,
                    null_mut()
                ) != 0
            );
            if available != 0 {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
    }
    drop(reader);
    drop(reply);
    let mut status = [0];
    ack.read_exact(&mut status)?;
    ensure!(status[0] == READY);
    write_frame(&mut writer, bytes)?;
    drop(writer);
    if ack.read_exact(&mut status).is_err() {
        return Ok(Outcome::Unknown);
    }
    if status[0] == COMMITTING && ack.read_exact(&mut status).is_err() {
        return Ok(Outcome::Unknown);
    }
    Ok(match status[0] {
        SAVED => Outcome::Saved,
        DISABLED => Outcome::Disabled,
        INVALID => Outcome::Invalid,
        FAILED => Outcome::Failed,
        _ => Outcome::Unknown,
    })
}

pub(crate) fn forward(bytes: Vec<u8>) -> Outcome {
    // A hung/crashed desktop must not hold the browser forever. This is a
    // dedicated one-request host process. Exiting closes all pipe handles.
    let (tx, rx) = mpsc::channel();
    if thread::Builder::new()
        .name("stash-forward".into())
        .spawn(move || {
            let _ = tx.send(send(&bytes).unwrap_or(Outcome::Busy));
        })
        .is_err()
    {
        return Outcome::Busy;
    }
    rx.recv_timeout(Duration::from_secs(60))
        .unwrap_or(Outcome::Unknown)
}

pub(crate) struct Request {
    pub article: Article,
    pub reply: Reply,
}

// Bound decoded image memory even when several tabs are clipped during a
// library move. Hold the slot until the UI acknowledges or drops the job.
static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
struct Slot;
impl Drop for Slot {
    fn drop(&mut self) {
        IN_FLIGHT.fetch_sub(1, Ordering::Relaxed);
    }
}

pub(crate) struct Reply(File, Slot);

impl Reply {
    // A delayed tray action is abandoned if its host has already timed out.
    pub(crate) fn committing(&mut self) -> bool {
        self.0.write_all(&[COMMITTING]).is_ok()
    }

    pub(crate) fn finish(mut self, outcome: Outcome) {
        let code = match outcome {
            Outcome::Saved => SAVED,
            Outcome::Disabled => DISABLED,
            Outcome::Invalid => INVALID,
            _ => FAILED,
        };
        let _ = self.0.write_all(&[code]);
    }
}

fn connect(pid: usize, handle: isize, slot: Slot) -> Result<(File, Reply)> {
    let process = peer(pid.try_into()?, PROCESS_DUP_HANDLE)?;
    let mut input = copy_pipe(&process, handle as usize)?;
    let mut header = [0u8; 16];
    let mut count = 0;
    // SAFETY: peek the complete pre-written handshake without waiting for
    // input. Never follow a second handle from a pipe without our prefix.
    ensure!(
        unsafe {
            PeekNamedPipe(
                input.as_raw_handle(),
                header.as_mut_ptr().cast(),
                header.len() as u32,
                &mut count,
                null_mut(),
                null_mut(),
            )
        } != 0
    );
    ensure!(count == 16 && header.starts_with(MAGIC));
    input.read_exact(&mut header)?;
    ensure!(header.starts_with(MAGIC));
    let value = u64::from_le_bytes(header[8..].try_into()?) as usize;
    let mut reply = copy_pipe(&process, value)?;
    reply.write_all(&[READY])?;
    Ok((input, Reply(reply, slot)))
}

pub(crate) fn receive(pid: usize, handle: isize, send: impl FnOnce(Action) + Send + 'static) {
    let previous = IN_FLIGHT.fetch_add(1, Ordering::Relaxed);
    let slot = Slot;
    if previous >= 2 {
        return;
    }
    let _ = thread::Builder::new()
        .name("stash-clipper".into())
        .spawn(move || {
            let Ok((input, reply)) = connect(pid, handle, slot) else {
                return;
            };
            match read_frame(input).and_then(|bytes| decode(&bytes)) {
                Ok(article) => send(Action::Clip(Box::new(Request { article, reply }))),
                Err(_) => reply.finish(Outcome::Invalid),
            }
        });
}

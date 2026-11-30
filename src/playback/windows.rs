//! A single local, non-inheritable named pipe. Access is scoped to the current
//! logon SID, not to anyone on loopback or anyone using the same machine.
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{Arc, mpsc},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use eframe::egui;
use windows_sys::Win32::{
    Foundation::{
        ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED,
        GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, LocalFree, WAIT_OBJECT_0,
        WAIT_TIMEOUT,
    },
    Security::{
        Authorization::{
            ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
            GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
        },
        GetTokenInformation, OWNER_SECURITY_INFORMATION, PSID, SECURITY_ATTRIBUTES, TOKEN_GROUPS,
        TOKEN_INFORMATION_CLASS, TOKEN_QUERY, TOKEN_USER, TokenLogonSid, TokenSessionId, TokenUser,
    },
    Storage::FileSystem::{
        CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, OPEN_EXISTING,
        PIPE_ACCESS_DUPLEX, ReadFile, SECURITY_IDENTIFICATION, SECURITY_SQOS_PRESENT, WriteFile,
    },
    System::{
        IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
        Pipes::{
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientSessionId,
            GetNamedPipeServerSessionId, PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_TYPE_MESSAGE, PIPE_WAIT, WaitNamedPipeW,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, OpenProcessToken, SetEvent,
            WaitForMultipleObjects, WaitForSingleObject,
        },
    },
};

use super::{Command, Mode};

const IO_MS: u32 = 1500;
const COMMAND_WAIT: Duration = Duration::from_secs(1);
const STATUS: u8 = 0x10;
const REJECTED: u8 = 0;

fn mode_byte(mode: Mode) -> u8 {
    match mode {
        Mode::Running => 1,
        Mode::Paused => 2,
        Mode::Off => 3,
    }
}

fn decode_mode(byte: u8) -> Option<Mode> {
    match byte {
        1 => Some(Mode::Running),
        2 => Some(Mode::Paused),
        3 => Some(Mode::Off),
        _ => None,
    }
}

pub struct Request {
    command: Command,
    expires: Instant,
    ack: mpsc::SyncSender<Mode>,
}

impl Request {
    pub fn apply(self, consume: impl FnOnce(Command) -> Mode) {
        if Instant::now() < self.expires {
            let _ = self.ack.send(consume(self.command));
        }
    }
}

pub struct Server {
    stop: Arc<OwnedHandle>,
    worker: Option<JoinHandle<()>>,
}

struct Endpoint {
    name: Vec<u16>,
    user_sid: String,
    logon_sid: String,
    session: u32,
}

impl Endpoint {
    fn current() -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: OpenProcessToken writes one handle, owned by this scope on success.
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let token = owned(token)?;
        let user = token_data(&token, TokenUser)?;
        let groups = token_data(&token, TokenLogonSid)?;
        let id = token_data(&token, TokenSessionId)?;
        // SAFETY: GetTokenInformation filled these correctly aligned buffers for
        // these exact classes. It keeps its embedded SID pointers in the buffers.
        let user_sid = sid_text(unsafe { (*user.as_ptr().cast::<TOKEN_USER>()).User.Sid })?;
        let groups = unsafe { &*groups.as_ptr().cast::<TOKEN_GROUPS>() };
        if groups.GroupCount != 1 {
            return Err(io::Error::other("no unique current Windows logon SID"));
        }
        let logon_sid = sid_text(groups.Groups[0].Sid)?;
        let session = unsafe { *id.as_ptr().cast::<u32>() };
        Ok(Self {
            name: wide(&format!(
                r"\\.\pipe\CornerLamp.Playback.v1.{session}.{logon_sid}"
            )),
            user_sid,
            logon_sid,
            session,
        })
    }

    fn create_pipe(&self) -> io::Result<OwnedHandle> {
        let sddl = wide(&format!(
            "O:{}D:P(A;;GRGW;;;{})",
            self.user_sid, self.logon_sid
        ));
        let mut descriptor = Local(null_mut());
        // SAFETY: SDDL is a terminated UTF-16 string; output is held until pipe creation returns.
        if unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor.0,
                null_mut(),
            )
        } == 0
        {
            return Err(io::Error::last_os_error());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor.0,
            bInheritHandle: 0,
        };
        owned(unsafe {
            CreateNamedPipeW(
                self.name.as_ptr(),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE | FILE_FLAG_OVERLAPPED,
                PIPE_TYPE_MESSAGE | PIPE_READMODE_MESSAGE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                32,
                32,
                IO_MS,
                &attributes,
            )
        })
    }

    fn open(&self) -> io::Result<OwnedHandle> {
        let open = || {
            owned(unsafe {
                CreateFileW(
                    self.name.as_ptr(),
                    GENERIC_READ | GENERIC_WRITE,
                    0,
                    null(),
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    null_mut(),
                )
            })
        };
        let pipe = match open() {
            Err(err) if err.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                if unsafe { WaitNamedPipeW(self.name.as_ptr(), IO_MS) } == 0 {
                    return Err(io::Error::last_os_error());
                }
                open()?
            }
            result => result?,
        };
        let mut session = 0;
        let mut owner = null_mut();
        let mut descriptor = Local(null_mut());
        // SAFETY: The pipe stays open and the descriptor keeps the returned SID alive.
        if unsafe { GetNamedPipeServerSessionId(raw(&pipe), &mut session) } == 0
            || session != self.session
        {
            return Err(io::Error::other(
                "Corner Lamp endpoint is outside this Windows session",
            ));
        }
        let error = unsafe {
            GetSecurityInfo(
                raw(&pipe),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut descriptor.0,
            )
        };
        if error != 0 {
            return Err(io::Error::from_raw_os_error(error as i32));
        }
        if owner.is_null() || sid_text(owner)? != self.user_sid {
            return Err(io::Error::other(
                "Corner Lamp endpoint belongs to another user",
            ));
        }
        Ok(pipe)
    }
}

fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}

fn token_data(token: &OwnedHandle, class: TOKEN_INFORMATION_CLASS) -> io::Result<Vec<usize>> {
    let mut len = 0;
    // SAFETY: First query obtains bounds; usize provides pointer alignment for token structures.
    unsafe { GetTokenInformation(raw(token), class, null_mut(), 0, &mut len) };
    if len == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = vec![0_usize; (len as usize).div_ceil(size_of::<usize>())];
    if unsafe { GetTokenInformation(raw(token), class, bytes.as_mut_ptr().cast(), len, &mut len) }
        == 0
    {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

struct Local(*mut c_void);

impl Drop for Local {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: The pointer came from a Win32 LocalAlloc-family API.
            unsafe { LocalFree(self.0) };
        }
    }
}

fn sid_text(sid: PSID) -> io::Result<String> {
    let mut text = null_mut();
    // SAFETY: Callers pass an OS-provided SID that remains alive for this call.
    if unsafe { ConvertSidToStringSidW(sid, &mut text) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let _text = Local(text.cast());
    // SAFETY: ConvertSidToStringSidW returned a terminated, allocated string.
    Ok(unsafe {
        std::ffi::OsString::from_wide(std::slice::from_raw_parts(
            text,
            (0..).find(|&i| *text.add(i) == 0).unwrap(),
        ))
    }
    .to_string_lossy()
    .into_owned())
}

use std::os::windows::ffi::OsStringExt as _;

fn raw(handle: &OwnedHandle) -> HANDLE {
    handle.as_raw_handle()
}

fn owned(handle: HANDLE) -> io::Result<OwnedHandle> {
    if handle.is_null() || handle == INVALID_HANDLE_VALUE {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: This is a fresh, valid OS handle. Exactly one OwnedHandle takes it.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle) })
}

fn event() -> io::Result<OwnedHandle> {
    owned(unsafe { CreateEventW(null(), 1, 0, null()) })
}

// Operations are serialized per pipe handle. Regardless of return path, a
// pending OVERLAPPED and its I/O buffer stay alive until completion/cancellation.
fn operation(
    pipe: &OwnedHandle,
    stop: Option<&OwnedHandle>,
    timeout: u32,
    start: impl FnOnce(*mut OVERLAPPED) -> i32,
) -> io::Result<u32> {
    let done = event()?;
    let mut overlap = OVERLAPPED {
        hEvent: raw(&done),
        ..Default::default()
    };
    if start(&mut overlap) == 0 {
        let cause = io::Error::last_os_error();
        if cause.raw_os_error() != Some(ERROR_IO_PENDING as i32) {
            return Err(cause);
        }
        let wait = unsafe {
            match stop {
                Some(stop) => {
                    let events = [raw(&done), raw(stop)];
                    WaitForMultipleObjects(2, events.as_ptr(), 0, timeout)
                }
                None => WaitForSingleObject(raw(&done), timeout),
            }
        };
        if wait != WAIT_OBJECT_0 {
            let err = if wait == WAIT_TIMEOUT {
                io::Error::new(io::ErrorKind::TimedOut, "playback pipe timed out")
            } else if stop.is_some() && wait == WAIT_OBJECT_0 + 1 {
                io::Error::new(io::ErrorKind::Interrupted, "playback pipe is closing")
            } else {
                io::Error::last_os_error()
            };
            // SAFETY: CancelIoEx is asynchronous. The wait below also drains a
            // completion racing cancellation before overlap and buffer leave scope.
            unsafe {
                CancelIoEx(raw(pipe), &overlap);
                GetOverlappedResult(raw(pipe), &overlap, &mut 0, 1);
            }
            return Err(err);
        }
    }
    let mut bytes = 0;
    if unsafe { GetOverlappedResult(raw(pipe), &overlap, &mut bytes, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn read_byte(pipe: &OwnedHandle, stop: Option<&OwnedHandle>) -> io::Result<u8> {
    let mut byte = 0;
    let count = operation(pipe, stop, IO_MS, |overlap| unsafe {
        ReadFile(raw(pipe), &mut byte, 1, null_mut(), overlap)
    })?;
    if count == 1 {
        Ok(byte)
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

fn write_byte(pipe: &OwnedHandle, stop: Option<&OwnedHandle>, byte: u8) -> io::Result<()> {
    let count = operation(pipe, stop, IO_MS, |overlap| unsafe {
        WriteFile(raw(pipe), &byte, 1, null_mut(), overlap)
    })?;
    if count == 1 {
        Ok(())
    } else {
        Err(io::ErrorKind::WriteZero.into())
    }
}

impl Server {
    pub fn start(ctx: egui::Context, tx: mpsc::SyncSender<Request>) -> io::Result<Self> {
        Self::start_at(Endpoint::current()?, ctx, tx)
    }

    fn start_at(
        endpoint: Endpoint,
        ctx: egui::Context,
        tx: mpsc::SyncSender<Request>,
    ) -> io::Result<Self> {
        let pipe = endpoint.create_pipe()?;
        let stop = Arc::new(event()?);
        let signal = stop.clone();
        let worker = thread::Builder::new()
            .name("Corner Lamp playback".into())
            .spawn(move || {
                while unsafe { WaitForSingleObject(raw(&signal), 0) } == WAIT_TIMEOUT {
                    let connected = operation(&pipe, Some(&signal), INFINITE, |overlap| unsafe {
                        ConnectNamedPipe(raw(&pipe), overlap)
                    });
                    if let Err(err) = connected
                        && err.raw_os_error() != Some(ERROR_PIPE_CONNECTED as i32)
                    {
                        if err.kind() == io::ErrorKind::Interrupted {
                            break;
                        }
                        // A client may open and close before the first ConnectNamedPipe.
                        if err.raw_os_error()
                            == Some(windows_sys::Win32::Foundation::ERROR_NO_DATA as i32)
                        {
                            unsafe { DisconnectNamedPipe(raw(&pipe)) };
                            continue;
                        }
                        eprintln!("Corner Lamp playback pipe: {err}");
                        break;
                    }
                    let mut session = 0;
                    if unsafe { GetNamedPipeClientSessionId(raw(&pipe), &mut session) } != 0
                        && session == endpoint.session
                        && let Ok(byte) = read_byte(&pipe, Some(&signal))
                    {
                        let command = if byte == STATUS {
                            Some(Command::Status)
                        } else {
                            decode_mode(byte).map(Command::Set)
                        };
                        let answer = command
                            .and_then(|command| {
                                let (ack, rx) = mpsc::sync_channel(1);
                                tx.try_send(Request {
                                    command,
                                    expires: Instant::now() + COMMAND_WAIT,
                                    ack,
                                })
                                .ok()?;
                                ctx.request_repaint_of(egui::ViewportId::ROOT);
                                rx.recv_timeout(COMMAND_WAIT).ok().map(mode_byte)
                            })
                            .unwrap_or(REJECTED);
                        if write_byte(&pipe, Some(&signal), answer).is_ok() {
                            // DisconnectNamedPipe discards unread replies. Let the client
                            // close after reading, but never wait indefinitely for it.
                            let _ = read_byte(&pipe, Some(&signal));
                        }
                    }
                    unsafe { DisconnectNamedPipe(raw(&pipe)) };
                }
            })?;
        Ok(Self {
            stop,
            worker: Some(worker),
        })
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        unsafe { SetEvent(raw(&self.stop)) };
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn transact(endpoint: &Endpoint, command: u8) -> io::Result<Mode> {
    let pipe = endpoint.open().map_err(|err| match err.raw_os_error() {
        Some(code) if code == ERROR_FILE_NOT_FOUND as i32 => io::Error::new(
            io::ErrorKind::NotFound,
            "no controllable Corner Lamp in this Windows logon session",
        ),
        _ => err,
    })?;
    write_byte(&pipe, None, command)?;
    decode_mode(read_byte(&pipe, None)?).ok_or_else(|| {
        io::Error::other("Corner Lamp did not acknowledge playback; retry status to reconcile")
    })
}

pub fn send(command: Command) -> crate::Result<()> {
    let mode = transact(
        &Endpoint::current()?,
        match command {
            Command::Status => STATUS,
            Command::Set(mode) => mode_byte(mode),
        },
    )?;
    if matches!(command, Command::Set(expected) if mode != expected) {
        return Err("Corner Lamp acknowledged a different playback mode".into());
    }
    let status = match mode {
        Mode::Running => "running",
        Mode::Paused => "paused",
        Mode::Off => "off",
    };
    println!("{status}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_pipe_waits_for_ui_acceptance_and_refuses_out_of_protocol_bytes() {
        let endpoint = || {
            let mut endpoint = Endpoint::current().unwrap();
            endpoint.name.pop();
            endpoint
                .name
                .extend(wide(&format!(".test.{}", std::process::id())));
            endpoint
        };
        let ctx = egui::Context::default();
        let (wakes, wake) = mpsc::channel();
        ctx.set_request_repaint_callback(move |event| {
            assert_eq!(event.viewport_id, egui::ViewportId::ROOT);
            let _ = wakes.send(());
        });
        let (tx, rx) = mpsc::sync_channel(1);
        let server = Server::start_at(endpoint(), ctx, tx).unwrap();
        assert!(
            Server::start_at(
                endpoint(),
                egui::Context::default(),
                mpsc::sync_channel(1).0
            )
            .is_err()
        );
        let client = thread::spawn(move || transact(&endpoint(), mode_byte(Mode::Off)).unwrap());
        wake.recv_timeout(COMMAND_WAIT).unwrap();
        let request = rx.recv_timeout(COMMAND_WAIT).unwrap();
        assert!(!client.is_finished());
        request.apply(|command| {
            assert_eq!(command, Command::Set(Mode::Off));
            Mode::Off
        });
        assert_eq!(client.join().unwrap(), Mode::Off);

        let client = thread::spawn(move || transact(&endpoint(), STATUS).unwrap());
        rx.recv_timeout(COMMAND_WAIT).unwrap().apply(|command| {
            assert_eq!(command, Command::Status);
            Mode::Off
        });
        assert_eq!(client.join().unwrap(), Mode::Off);

        let client = thread::spawn(move || transact(&endpoint(), mode_byte(Mode::Running)));
        let expired = rx.recv_timeout(COMMAND_WAIT).unwrap();
        assert!(client.join().unwrap().is_err());
        expired.apply(|_| panic!("a timed-out request must not change the lamp"));
        assert!(transact(&endpoint(), 0xff).is_err());
        assert!(rx.try_recv().is_err());
        drop(server);
        assert_eq!(
            transact(&endpoint(), STATUS).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}

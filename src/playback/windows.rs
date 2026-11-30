//! A single local, non-inheritable named pipe. Access is scoped to the current
//! logon SID, not to anyone on loopback or anyone using the same machine.
use std::{
    ffi::c_void,
    io,
    os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle},
    ptr::{null, null_mut},
    sync::{Arc, OnceLock, mpsc},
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
            ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, GetNamedPipeClientProcessId,
            GetNamedPipeClientSessionId, GetNamedPipeServerProcessId, GetNamedPipeServerSessionId,
            PIPE_READMODE_MESSAGE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_MESSAGE, PIPE_WAIT,
            WaitNamedPipeW,
        },
        Threading::{
            CreateEventW, GetCurrentProcess, INFINITE, OpenProcess, OpenProcessToken,
            PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, QueryFullProcessImageNameW,
            SetEvent, WaitForMultipleObjects, WaitForSingleObject,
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
    // Keep the first/only pipe instance reserved for the whole application
    // lifetime even if the worker exits after an unexpected OS error.
    _pipe: Arc<OwnedHandle>,
    stop: Arc<OwnedHandle>,
    worker: Option<JoinHandle<()>>,
    wake: Arc<OnceLock<egui::Context>>,
    requests: mpsc::Receiver<Request>,
}

#[derive(PartialEq, Eq)]
struct LogonIdentity {
    user_sid: String,
    logon_sid: String,
    session: u32,
}

impl LogonIdentity {
    fn read(process: HANDLE) -> io::Result<Self> {
        let mut token = null_mut();
        // SAFETY: The caller keeps a valid process handle alive; the token is owned on success.
        if unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token) } == 0 {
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
            user_sid,
            logon_sid,
            session,
        })
    }
}

struct Endpoint {
    name: Vec<u16>,
    logon: LogonIdentity,
}

impl Endpoint {
    fn current() -> io::Result<Self> {
        let logon = LogonIdentity::read(unsafe { GetCurrentProcess() })?;
        Ok(Self {
            name: wide(&format!(
                r"\\.\pipe\CornerLamp.Playback.v1.{}.{}",
                logon.session, logon.logon_sid
            )),
            logon,
        })
    }

    fn create_pipe(&self) -> io::Result<OwnedHandle> {
        // OWNER RIGHTS replaces the account owner's implicit WRITE_DAC grant.
        // Another logon of the same account must not be able to widen this ACL.
        let sddl = wide(&format!(
            "O:{}D:P(A;;RC;;;OW)(A;;GRGW;;;{})",
            self.logon.user_sid, self.logon.logon_sid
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
        Ok(pipe)
    }

    fn authenticate(&self, pipe: &OwnedHandle, expected_image: &[u16]) -> io::Result<OwnedHandle> {
        let mut session = 0;
        let mut owner = null_mut();
        let mut descriptor = Local(null_mut());
        // SAFETY: The pipe stays open and the descriptor keeps the returned SID alive.
        if unsafe { GetNamedPipeServerSessionId(raw(pipe), &mut session) } == 0
            || session != self.logon.session
        {
            return Err(io::Error::other(
                "Corner Lamp endpoint is outside this Windows session",
            ));
        }
        let error = unsafe {
            GetSecurityInfo(
                raw(pipe),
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
        if owner.is_null() || sid_text(owner)? != self.logon.user_sid {
            return Err(io::Error::other(
                "Corner Lamp endpoint belongs to another user",
            ));
        }
        // Authenticate the kernel-reported peer of this connection itself,
        // not the pipe name/ACL owner or any bytes sent by the peer. Keep the
        // queried process object alive through the command exchange.
        let pid = server_pid(pipe)?;
        let process = owned(unsafe {
            OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
                0,
                pid,
            )
        })?;
        if process_image(raw(&process))? != expected_image {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Corner Lamp endpoint is not running the same executable path",
            ));
        }
        if LogonIdentity::read(raw(&process))? != self.logon {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "Corner Lamp endpoint has a different user, logon, or session token",
            ));
        }
        if server_pid(pipe)? != pid
            || unsafe { WaitForSingleObject(raw(&process), 0) } != WAIT_TIMEOUT
        {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "Corner Lamp endpoint process changed or exited",
            ));
        }
        Ok(process)
    }
}

fn authenticated_client(pipe: &OwnedHandle, expected: &LogonIdentity) -> io::Result<OwnedHandle> {
    let denied = || io::Error::new(io::ErrorKind::PermissionDenied, "different client logon");
    let mut session = 0;
    let mut pid = 0;
    // SAFETY: These slots are valid for the kernel's IDs from this connection.
    if unsafe { GetNamedPipeClientSessionId(raw(pipe), &mut session) } == 0
        || session != expected.session
        || unsafe { GetNamedPipeClientProcessId(raw(pipe), &mut pid) } == 0
        || pid == 0
    {
        return Err(denied());
    }
    let process = owned(unsafe {
        OpenProcess(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE,
            0,
            pid,
        )
    })?;
    let mut check = 0;
    if LogonIdentity::read(raw(&process))? != *expected
        || unsafe { GetNamedPipeClientProcessId(raw(pipe), &mut check) } == 0
        || check != pid
        || unsafe { WaitForSingleObject(raw(&process), 0) } != WAIT_TIMEOUT
    {
        return Err(denied());
    }
    Ok(process)
}

fn server_pid(pipe: &OwnedHandle) -> io::Result<u32> {
    let mut pid = 0;
    // SAFETY: A connected pipe handle and a writable PID slot.
    if unsafe { GetNamedPipeServerProcessId(raw(pipe), &mut pid) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if pid == 0 {
        return Err(io::Error::other(
            "Corner Lamp endpoint has no server process",
        ));
    }
    Ok(pid)
}

fn process_image(process: HANDLE) -> io::Result<Vec<u16>> {
    // Use the same Win32 query on both process objects; do not trust argv,
    // filenames supplied by the caller, or an on-disk path canonicalization.
    let mut path = vec![0_u16; 32_768];
    let mut length = path.len() as u32;
    // SAFETY: The caller keeps the process handle and buffer alive for the query.
    if unsafe { QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut length) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if length == 0 || length as usize >= path.len() {
        return Err(io::Error::other("invalid process image path length"));
    }
    path.truncate(length as usize);
    Ok(path)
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
    // The kernel can write this storage until drain completes. Keep one raw
    // address throughout; never form a new Rust reference after starting I/O.
    let overlap = std::ptr::addr_of_mut!(overlap);
    if start(overlap) == 0 {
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
                let mut drained = 0;
                CancelIoEx(raw(pipe), overlap);
                GetOverlappedResult(raw(pipe), overlap, &mut drained, 1);
            }
            return Err(err);
        }
    }
    let mut bytes = 0;
    if unsafe { GetOverlappedResult(raw(pipe), overlap, &mut bytes, 0) } == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(bytes)
}

fn read_byte(pipe: &OwnedHandle, stop: Option<&OwnedHandle>) -> io::Result<u8> {
    let mut byte = 0;
    let count = operation(pipe, stop, IO_MS, |overlap| unsafe {
        ReadFile(
            raw(pipe),
            std::ptr::addr_of_mut!(byte),
            1,
            null_mut(),
            overlap,
        )
    })?;
    if count == 1 {
        Ok(byte)
    } else {
        Err(io::ErrorKind::UnexpectedEof.into())
    }
}

fn write_byte(pipe: &OwnedHandle, stop: Option<&OwnedHandle>, byte: u8) -> io::Result<()> {
    let count = operation(pipe, stop, IO_MS, |overlap| unsafe {
        WriteFile(raw(pipe), std::ptr::addr_of!(byte), 1, null_mut(), overlap)
    })?;
    if count == 1 {
        Ok(())
    } else {
        Err(io::ErrorKind::WriteZero.into())
    }
}

impl Server {
    pub fn reserve() -> io::Result<Self> {
        Self::start_at(Endpoint::current()?)
    }

    pub fn mount(&self, ctx: &egui::Context) {
        assert!(self.wake.set(ctx.clone()).is_ok(), "mount playback once");
    }

    pub fn take_request(&self) -> Option<Request> {
        self.requests.try_recv().ok()
    }

    fn start_at(endpoint: Endpoint) -> io::Result<Self> {
        let reservation = Arc::new(endpoint.create_pipe()?);
        let pipe = reservation.clone();
        let stop = Arc::new(event()?);
        let signal = stop.clone();
        let wake = Arc::new(OnceLock::<egui::Context>::new());
        let target = wake.clone();
        let (tx, requests) = mpsc::sync_channel(1);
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
                    if let Ok(_client) = authenticated_client(&pipe, &endpoint.logon)
                        && let Ok(byte) = read_byte(&pipe, Some(&signal))
                    {
                        let command = if byte == STATUS {
                            Some(Command::Status)
                        } else {
                            decode_mode(byte).map(Command::Set)
                        };
                        let answer = command
                            .and_then(|command| {
                                // Reservation precedes eframe. No intent can be queued
                                // against a not-yet-mounted playback owner.
                                let ctx = target.get()?;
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
            _pipe: reservation,
            stop,
            worker: Some(worker),
            wake,
            requests,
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

fn transact(endpoint: &Endpoint, expected_image: &[u16], command: u8) -> io::Result<Mode> {
    let pipe = endpoint.open().map_err(|err| match err.raw_os_error() {
        Some(code) if code == ERROR_FILE_NOT_FOUND as i32 => io::Error::new(
            io::ErrorKind::NotFound,
            "no controllable Corner Lamp in this Windows logon session",
        ),
        _ => err,
    })?;
    let _server = endpoint.authenticate(&pipe, expected_image)?;
    write_byte(&pipe, None, command)?;
    decode_mode(read_byte(&pipe, None)?).ok_or_else(|| {
        io::Error::other("Corner Lamp did not acknowledge playback; retry status to reconcile")
    })
}

pub fn send(command: Command) -> crate::Result<()> {
    let caller_image = process_image(unsafe { GetCurrentProcess() })?;
    let mode = transact(
        &Endpoint::current()?,
        &caller_image,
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

    fn test_endpoint(name: &str) -> Endpoint {
        let mut endpoint = Endpoint::current().unwrap();
        endpoint.name.pop();
        endpoint
            .name
            .extend(wide(&format!(".test.{}.{name}", std::process::id())));
        endpoint
    }

    fn current_image() -> Vec<u16> {
        process_image(unsafe { GetCurrentProcess() }).unwrap()
    }

    #[test]
    fn server_admits_its_client_logon_not_just_the_same_user_and_session() {
        let mut endpoint = test_endpoint("client-logon");
        let pipe = endpoint.create_pipe().unwrap();
        use windows_sys::Win32::Storage::FileSystem::WRITE_DAC;
        // An account-owner client cannot reopen the pipe with an ACL-writing grant.
        let write_dac = owned(unsafe {
            CreateFileW(
                endpoint.name.as_ptr(),
                WRITE_DAC,
                0,
                null(),
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                null_mut(),
            )
        });
        assert_eq!(
            write_dac.unwrap_err().kind(),
            io::ErrorKind::PermissionDenied
        );
        let _client = endpoint.open().unwrap();
        let connected = operation(&pipe, None, IO_MS, |overlap| unsafe {
            ConnectNamedPipe(raw(&pipe), overlap)
        });
        assert!(
            connected.is_ok()
                || connected.unwrap_err().raw_os_error() == Some(ERROR_PIPE_CONNECTED as i32)
        );
        assert!(authenticated_client(&pipe, &endpoint.logon).is_ok());
        endpoint.logon.logon_sid.push_str("-1");
        assert_eq!(
            authenticated_client(&pipe, &endpoint.logon)
                .unwrap_err()
                .kind(),
            io::ErrorKind::PermissionDenied
        );
    }

    #[test]
    fn reservation_rejects_a_competitor_before_mount_and_releases_for_a_successor() {
        let endpoint = || test_endpoint("reservation");
        let first = Server::start_at(endpoint()).unwrap();
        assert!(Server::start_at(endpoint()).is_err());
        // Before eframe mounts, even the correct binary cannot enqueue a change.
        assert!(transact(&endpoint(), &current_image(), mode_byte(Mode::Off)).is_err());
        assert!(first.take_request().is_none());
        drop(first);
        assert_eq!(
            transact(&endpoint(), &current_image(), STATUS)
                .unwrap_err()
                .kind(),
            io::ErrorKind::NotFound
        );

        let next = Server::start_at(endpoint()).unwrap();
        next.mount(&egui::Context::default());
        let client =
            thread::spawn(move || transact(&endpoint(), &current_image(), STATUS).unwrap());
        next.requests
            .recv_timeout(COMMAND_WAIT)
            .unwrap()
            .apply(|command| {
                assert_eq!(command, Command::Status);
                Mode::Running
            });
        assert_eq!(client.join().unwrap(), Mode::Running);
    }

    #[test]
    fn connected_pipe_refuses_wrong_image_and_logon_before_sending_a_command() {
        let endpoint = || test_endpoint("identity");
        let server = Server::start_at(endpoint()).unwrap();
        server.mount(&egui::Context::default());
        let mut wrong_image = current_image();
        wrong_image.extend(".wrong.exe".encode_utf16());
        let wrong = transact(&endpoint(), &wrong_image, mode_byte(Mode::Off)).unwrap_err();
        assert_eq!(wrong.kind(), io::ErrorKind::PermissionDenied);
        assert!(wrong.to_string().contains("same executable path"));
        assert!(server.take_request().is_none());

        // Keep the real pipe name, DACL owner, and session. Only the expected
        // logon SID differs, so the refusal must come from the process token.
        let mut wrong_logon = endpoint();
        wrong_logon.logon.logon_sid.push_str("-1");
        let wrong = transact(&wrong_logon, &current_image(), mode_byte(Mode::Off)).unwrap_err();
        assert_eq!(wrong.kind(), io::ErrorKind::PermissionDenied);
        assert!(
            wrong
                .to_string()
                .contains("different user, logon, or session token")
        );
        assert!(server.take_request().is_none());

        let client =
            thread::spawn(move || transact(&endpoint(), &current_image(), STATUS).unwrap());
        server
            .requests
            .recv_timeout(COMMAND_WAIT)
            .unwrap()
            .apply(|command| {
                assert_eq!(command, Command::Status);
                Mode::Running
            });
        assert_eq!(client.join().unwrap(), Mode::Running);
    }

    #[test]
    fn native_pipe_waits_for_ui_acceptance_and_refuses_out_of_protocol_bytes() {
        let endpoint = || test_endpoint("ack");
        let ctx = egui::Context::default();
        let (wakes, wake) = mpsc::channel();
        ctx.set_request_repaint_callback(move |event| {
            assert_eq!(event.viewport_id, egui::ViewportId::ROOT);
            let _ = wakes.send(());
        });
        let server = Server::start_at(endpoint()).unwrap();
        server.mount(&ctx);
        let client = thread::spawn(move || {
            transact(&endpoint(), &current_image(), mode_byte(Mode::Off)).unwrap()
        });
        wake.recv_timeout(COMMAND_WAIT).unwrap();
        let request = server.requests.recv_timeout(COMMAND_WAIT).unwrap();
        assert!(!client.is_finished());
        request.apply(|command| {
            assert_eq!(command, Command::Set(Mode::Off));
            Mode::Off
        });
        assert_eq!(client.join().unwrap(), Mode::Off);

        let client =
            thread::spawn(move || transact(&endpoint(), &current_image(), STATUS).unwrap());
        server
            .requests
            .recv_timeout(COMMAND_WAIT)
            .unwrap()
            .apply(|command| {
                assert_eq!(command, Command::Status);
                Mode::Off
            });
        assert_eq!(client.join().unwrap(), Mode::Off);

        let client = thread::spawn(move || {
            transact(&endpoint(), &current_image(), mode_byte(Mode::Running))
        });
        let expired = server.requests.recv_timeout(COMMAND_WAIT).unwrap();
        assert!(client.join().unwrap().is_err());
        expired.apply(|_| panic!("a timed-out request must not change the lamp"));
        assert!(transact(&endpoint(), &current_image(), 0xff).is_err());
        assert!(server.take_request().is_none());
    }
}

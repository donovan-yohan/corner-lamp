//! Native shell icon and popup menu. The modal Win32 menu never runs on the
//! eframe thread; it sends only an Open Preferences intent back to the app.
use std::{
    cell::Cell,
    io,
    ptr::{null, null_mut},
    sync::mpsc::{self, Receiver, SyncSender},
    thread::{self, JoinHandle},
    time::Duration,
};

use eframe::egui;
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Shell::{
                NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_SETFOCUS,
                NIM_SETVERSION, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
                NOTIFYICONIDENTIFIER, Shell_NotifyIconGetRect, Shell_NotifyIconW,
            },
            WindowsAndMessaging::*,
        },
    },
    w,
};

use super::preferences::Signal;

const ICON: u32 = 1;
const CALLBACK: u32 = WM_APP + 1;
const PREFERENCES: usize = 1;
const RETRY: usize = 1;
const CLASS: *const u16 = w!("CornerLamp.NotificationArea");
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

pub(super) struct Tray {
    hwnd: HWND,
    finished: Receiver<()>,
    worker: Option<JoinHandle<()>>,
}

impl Tray {
    pub(super) fn start(ctx: egui::Context, request: Signal) -> io::Result<Self> {
        let (ready, receive) = mpsc::sync_channel(1);
        let (complete, finished) = mpsc::sync_channel(1);
        let worker = thread::Builder::new()
            .name("corner-lamp-tray".into())
            .spawn(move || {
                run(ctx, request, ready);
                let _ = complete.send(());
            })?;
        let hwnd = receive.recv().map_err(io::Error::other)?? as HWND;
        Ok(Self {
            hwnd,
            finished,
            worker: Some(worker),
        })
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        if !worker.is_finished() {
            // The tray thread handles this even inside TrackPopupMenu's loop.
            unsafe {
                PostMessageW(self.hwnd, WM_CLOSE, 0, 0);
            }
        }
        // Don't prevent the lamp from exiting if a shell API is hung.
        if self
            .finished
            .recv_timeout(Duration::from_millis(500))
            .is_ok()
            || worker.is_finished()
        {
            let _ = worker.join();
        }
    }
}

struct NativeIcon(HICON);

impl Drop for NativeIcon {
    fn drop(&mut self) {
        unsafe {
            DestroyIcon(self.0);
        }
    }
}

struct Host {
    icon: NativeIcon,
    taskbar_created: u32,
    ctx: egui::Context,
    request: Signal,
    menu_open: Cell<bool>,
    closing: Cell<bool>,
}

fn run(ctx: egui::Context, request: Signal, ready: SyncSender<io::Result<usize>>) {
    let Some(icon) = make_icon() else {
        let _ = ready.send(Err(io::Error::last_os_error()));
        return;
    };
    // SAFETY: All HWND/menu/registration operations in this block are on the
    // owning thread. Host lives through the HWND's final synchronous callback.
    unsafe {
        let instance = GetModuleHandleW(null());
        let host = Host {
            icon,
            taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            ctx,
            request,
            menu_open: Cell::new(false),
            closing: Cell::new(false),
        };
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            let _ = ready.send(Err(io::Error::last_os_error()));
            return;
        }
        // Hidden top-level, not HWND_MESSAGE: Explorer's TaskbarCreated is a
        // broadcast to top-level windows. WS_EX_TOOLWINDOW keeps it out of Alt+Tab.
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("Corner Lamp tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            instance,
            null(),
        );
        if hwnd.is_null() {
            let _ = ready.send(Err(io::Error::last_os_error()));
        } else {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&raw const host) as isize);
            if ready.send(Ok(hwnd as usize)).is_ok() {
                if !register_icon(hwnd, &host) {
                    eprintln!("Corner Lamp tray: notification area not ready; retrying");
                }
                let mut message = MSG::default();
                while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
                    TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            // Also handles a GetMessage failure / early quit. Normal WM_CLOSE
            // has already destroyed the host before posting WM_QUIT.
            if IsWindow(hwnd) != 0 {
                DestroyWindow(hwnd);
            }
        }
        UnregisterClassW(CLASS, instance);
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: USERDATA is either empty or the address of the owning thread's
    // Host until WM_NCDESTROY. Only shared borrows (and Cells) cross Win32 calls
    // because TrackPopupMenu and Shell_NotifyIcon can re-enter this procedure.
    unsafe {
        let p = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Host;
        let Some(host) = p.as_ref() else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            CALLBACK => {
                if !host.closing.get()
                    && let Some(anchor) = menu_event(wp, lp)
                    && !host.menu_open.replace(true)
                {
                    let command = show_menu(hwnd, anchor, &host.closing);
                    host.menu_open.set(false);
                    if host.closing.get() {
                        DestroyWindow(hwnd);
                    } else if command == PREFERENCES {
                        host.request.request(&host.ctx);
                    } else {
                        Shell_NotifyIconW(NIM_SETFOCUS, &identity(hwnd));
                    }
                }
                0
            }
            WM_CLOSE => {
                host.closing.set(true);
                if host.menu_open.get() {
                    EndMenu();
                } else {
                    DestroyWindow(hwnd);
                }
                0
            }
            WM_DESTROY => {
                host.closing.set(true);
                KillTimer(hwnd, RETRY);
                Shell_NotifyIconW(NIM_DELETE, &identity(hwnd));
                PostQuitMessage(0);
                0
            }
            WM_NCDESTROY => {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_TIMER if wp == RETRY => {
                if !host.closing.get() {
                    register_icon(hwnd, host);
                }
                0
            }
            _ if msg == host.taskbar_created && !host.closing.get() => {
                register_icon(hwnd, host);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

fn identity(hwnd: HWND) -> NOTIFYICONDATAW {
    NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: ICON,
        ..Default::default()
    }
}

fn register_icon(hwnd: HWND, host: &Host) -> bool {
    let mut icon = NOTIFYICONDATAW {
        uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: CALLBACK,
        hIcon: host.icon.0,
        ..identity(hwnd)
    };
    for (out, src) in icon.szTip.iter_mut().zip("Corner Lamp".encode_utf16()) {
        *out = src;
    }
    // SAFETY: Fully initialized notification data; hwnd and icon are alive on
    // this thread. A failed add at sign-in is retried without waking eframe.
    unsafe {
        if Shell_NotifyIconW(NIM_ADD, &icon) == 0 {
            SetTimer(hwnd, RETRY, 2000, None);
            return false;
        }
        icon.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        Shell_NotifyIconW(NIM_SETVERSION, &icon);
        KillTimer(hwnd, RETRY);
        true
    }
}

// Decode both Shell v4 (event/id plus signed screen coordinates) and legacy
// callbacks, also used by some replacement taskbars. Ignore hover and balloons.
fn menu_event(wp: WPARAM, lp: LPARAM) -> Option<Option<POINT>> {
    let packed = lp as u32;
    let event = packed & 0xffff;
    if packed >> 16 == ICON {
        match event {
            WM_CONTEXTMENU => Some(None), // v4 doesn't specify coordinates for this event
            NIN_SELECT | NIN_KEYSELECT => Some(Some(POINT {
                x: wp as i16 as i32,
                y: (wp >> 16) as i16 as i32,
            })),
            _ => None,
        }
    } else if packed == event && wp == ICON as usize && matches!(event, WM_RBUTTONUP | WM_LBUTTONUP)
    {
        Some(None)
    } else {
        None
    }
}

fn show_menu(hwnd: HWND, anchor: Option<POINT>, closing: &Cell<bool>) -> usize {
    // SAFETY: popup is created and retired on the tray window's thread. Menu
    // returns the command directly, so a WM_COMMAND can't open Preferences.
    unsafe {
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return 0;
        }
        if AppendMenuW(menu, MF_STRING, PREFERENCES, w!("&Preferences…")) == 0 {
            DestroyMenu(menu);
            return 0;
        }
        let anchor = anchor.unwrap_or_else(|| {
            let id = NOTIFYICONIDENTIFIER {
                cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
                hWnd: hwnd,
                uID: ICON,
                ..Default::default()
            };
            let mut rect = RECT::default();
            let mut cursor = POINT::default();
            if Shell_NotifyIconGetRect(&id, &mut rect) >= 0 {
                POINT {
                    x: rect.left,
                    y: rect.top,
                }
            } else {
                GetCursorPos(&mut cursor);
                cursor
            }
        });
        SetForegroundWindow(hwnd);
        let command = if closing.get() {
            0
        } else {
            TrackPopupMenu(
                menu,
                TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON,
                anchor.x,
                anchor.y,
                0,
                hwnd,
                null(),
            )
        };
        PostMessageW(hwnd, WM_NULL, 0, 0);
        DestroyMenu(menu);
        command as usize
    }
}

// Editable 16-pixel silhouette: dark glass, warm wax, pale highlight.
const GLYPH: [&[u8; 16]; 16] = [
    b"................",
    b"......dddd......",
    b".....dggggd.....",
    b".....dgagdd.....",
    b".....dgaagd.....",
    b"....dggagggd....",
    b"....dggggggd....",
    b"....dgghgggd....",
    b"...dgghaagggd...",
    b"...dggaaaaggd...",
    b"...dgggaaagdd...",
    b"...dgagggggdd...",
    b"....daaaagdd....",
    b".....dddddd.....",
    b"....daaaaadd....",
    b"...dddddddddd...",
];

fn make_icon() -> Option<NativeIcon> {
    let mut bgra = [[0_u8; 4]; 16 * 16];
    let mut mask = [[0_u8; 2]; 16]; // Word-aligned 1bpp scanlines.
    for (y, row) in GLYPH.iter().enumerate() {
        for (x, pixel) in row.iter().enumerate() {
            bgra[y * 16 + x] = match *pixel {
                b'd' => [53, 30, 55, 255],
                b'g' => [120, 66, 154, 255],
                b'a' => [75, 144, 255, 255],
                b'h' => [174, 221, 255, 255],
                _ => {
                    mask[y][x / 8] |= 0x80 >> (x % 8);
                    [0; 4]
                }
            };
        }
    }
    // SAFETY: CreateIcon copies these properly sized color and mask buffers.
    let icon = unsafe {
        CreateIcon(
            null_mut(),
            16,
            16,
            1,
            32,
            mask.as_ptr().cast(),
            bgra.as_ptr().cast(),
        )
    };
    (!icon.is_null()).then(|| NativeIcon(icon))
}

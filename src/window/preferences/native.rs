use std::{
    sync::{Arc, Mutex, Weak, mpsc},
    time::Instant,
};

use eframe::egui::{self, ViewportCommand as Cmd, ViewportId};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Gdi::{GetMonitorInfoW, MONITORINFO},
    UI::WindowsAndMessaging::{
        EnumThreadWindows, FlashWindow, GetWindowTextW, GetWindowThreadProcessId,
        SetForegroundWindow,
    },
};
use winit::{
    platform::windows::MonitorHandleExtWindows as _,
    raw_window_handle::{HasWindowHandle as _, RawWindowHandle},
    window::Window,
};

use super::{Desktop, Request, Session, Signal, desktop};
use crate::{
    playback,
    window::{Lamp, tray::Tray},
};

const TITLE: &str = "Corner Lamp Preferences";

pub(in crate::window) struct DesktopApp {
    state: Arc<Mutex<State>>,
    request: Signal,
    tray: Option<Tray>,
    playback_server: Option<playback::Server>,
    playback_requests: mpsc::Receiver<playback::Request>,
}

struct State {
    lamp: Lamp,
    session: Session,
}

impl DesktopApp {
    pub(in crate::window) fn new(lamp: Lamp, ctx: &egui::Context) -> Self {
        let request = Signal::default();
        let tray = match Tray::start(ctx.clone(), request.clone()) {
            Ok(tray) => Some(tray),
            Err(err) => {
                eprintln!("Corner Lamp tray: {err}");
                None // Ctrl+, is still available if the notification area cannot start.
            }
        };
        let (tx, playback_requests) = mpsc::sync_channel(1);
        let playback_server = match playback::Server::start(ctx.clone(), tx) {
            Ok(server) => Some(server),
            Err(err) => {
                eprintln!("Corner Lamp playback command endpoint: {err}");
                None // A second window still has its own controls, not a second endpoint.
            }
        };
        Self {
            state: Arc::new(Mutex::new(State {
                lamp,
                session: Session::default(),
            })),
            request,
            tray,
            playback_server,
            playback_requests,
        }
    }
}

impl eframe::App for DesktopApp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let window = frame.winit_window();
        let ctx = ui.ctx().clone();
        let mut state = self.state.lock().unwrap();
        if let Some(generation) = state.session.active()
            && ctx.input(|input| {
                input
                    .raw
                    .viewports
                    .get(&viewport_id(generation))
                    .is_some_and(|i| i.close_requested())
            })
        {
            // The root also sees native close requests, even if the child is
            // currently minimized and its UI callback won't execute.
            state.session.close(generation);
        }
        let before = state
            .session
            .active()
            .map(|_| state.lamp.control_status(window.map(Arc::as_ref)));
        state.lamp.show(ui, window.map(Arc::as_ref));
        if ctx.embed_viewports() {
            return; // Never fall back to painting Preferences over the artwork.
        }
        let request = self.request.take().then(|| {
            state
                .session
                .request(|| window.and_then(|win| preferred_desktop(win)))
        });
        let Some(generation) = state.session.active() else {
            return;
        };
        let opening = state.session.opening();
        let update = before
            .is_some_and(|before| before != state.lamp.control_status(window.map(Arc::as_ref)));
        drop(state);

        // A deferred viewport shares eframe's render state/device, but repainting
        // the lamp alone does not paint the Preferences surface, or vice versa.
        let id = viewport_id(generation);
        let state = Arc::downgrade(&self.state);
        let weak_window = window.map(Arc::downgrade).unwrap_or_default();
        ctx.show_viewport_deferred(
            id,
            egui::ViewportBuilder::default()
                .with_title(TITLE)
                .with_inner_size([440.0, 480.0])
                .with_min_inner_size([280.0, 260.0])
                .with_taskbar(true)
                .with_visible(false),
            move |ui, _class| preferences_ui(ui, &state, &weak_window, generation),
        );
        if request == Some(Request::Open) {
            // eframe creates deferred native windows before the next native
            // turn. Ensure such a turn even when motion and feed are off.
            ctx.request_repaint();
        }
        if request == Some(Request::Raise) {
            raise(&ctx, id, window.map(Arc::as_ref));
        } else if opening || update {
            ctx.request_repaint_of(id);
        }
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let mut state = self.state.lock().unwrap();
        if let Ok(request) = self.playback_requests.try_recv() {
            let before = state.lamp.playback;
            request.apply(|command| {
                if let playback::Command::Set(mode) = command {
                    state.lamp.set_playback(mode);
                }
                state.lamp.playback
            });
            if before != state.lamp.playback
                && let Some(generation) = state.session.active()
            {
                ctx.request_repaint_of(viewport_id(generation));
            }
        }
        // A CLI Off or a change in the already-open child can be accepted on a
        // logic-only turn. Do not require a drawable root to send the black frame.
        if let Err(err) = state.lamp.service_black_feed(ctx) {
            state.lamp.feed_failed(err);
        }
        let Some(window) = frame
            .winit_window()
            .filter(|w| w.is_minimized() == Some(true))
        else {
            return;
        };
        // Keep the existing persistence debounce alive if a user minimizes the
        // artwork while the already-open Preferences surface is still in use.
        if let Some(wait) = state.lamp.appearance.tick(Instant::now()) {
            ctx.request_repaint_after(wait);
        }
        if let Some(generation) = state.session.active()
            && !state.session.opening()
            && self.request.take()
        {
            drop(state);
            raise(ctx, viewport_id(generation), Some(window));
        }
    }

    fn on_exit(&mut self) {
        drop(self.playback_server.take());
        drop(self.tray.take());
        self.state.lock().unwrap().lamp.appearance.flush();
    }
}

fn viewport_id(generation: u64) -> ViewportId {
    ViewportId::from_hash_of(("corner-lamp-preferences", generation))
}

fn preferences_ui(
    ui: &mut egui::Ui,
    state: &Weak<Mutex<State>>,
    window: &Weak<Window>,
    generation: u64,
) {
    let Some(state) = state.upgrade() else {
        return;
    };
    let mut state = state.lock().unwrap();
    if state.session.active() != Some(generation) {
        return;
    }
    let ctx = ui.ctx().clone();
    let close = ctx.input(|input| input.viewport().close_requested());
    if !close && let Some(target) = state.session.take_open(generation) {
        if let Some(target) = target {
            ctx.send_viewport_cmd(Cmd::OuterPosition(target.position(ctx.pixels_per_point())));
        }
        ctx.send_viewport_cmd(Cmd::Visible(true));
    }
    let window = window.upgrade();
    let before = state.lamp.control_status(window.as_deref());
    let done = !close && state.lamp.preferences_panel(ui, window.as_deref());
    if close || done {
        state.session.close(generation);
        ctx.send_viewport_cmd(Cmd::Visible(false));
    }
    if close || done || before != state.lamp.control_status(window.as_deref()) {
        // Commit through the existing root paint, feed and appearance debounce.
        ctx.request_repaint_of(ViewportId::ROOT);
    }
}

fn raise(ctx: &egui::Context, id: ViewportId, root: Option<&Window>) {
    if ctx.input(|input| {
        input
            .raw
            .viewports
            .get(&id)
            .is_some_and(|i| i.minimized == Some(true))
    }) {
        ctx.send_viewport_cmd_to(id, Cmd::Minimized(false));
    } else if let Some(root) = root {
        // Winit 0.30's Focus command injects Alt using SendInput on Windows.
        // Use ordinary foreground activation on the same thread's exact
        // Preferences HWND instead, respecting the OS focus policy.
        let Ok(handle) = root.window_handle() else {
            return;
        };
        let RawWindowHandle::Win32(root) = handle.as_raw() else {
            return;
        };
        let mut matches = Lookup::default();
        // SAFETY: EnumThreadWindows invokes the callback synchronously. Its
        // input points to this stack slot and callbacks retain no reference.
        unsafe {
            let thread = GetWindowThreadProcessId(root.hwnd.get() as HWND, std::ptr::null_mut());
            if thread != 0 {
                EnumThreadWindows(thread, Some(find_preferences), (&raw mut matches) as LPARAM);
            }
            if matches.count == 1 && SetForegroundWindow(matches.hwnd) == 0 {
                FlashWindow(matches.hwnd, 1);
            }
        }
    }
}

#[derive(Default)]
struct Lookup {
    hwnd: HWND,
    count: usize,
}

unsafe extern "system" fn find_preferences(hwnd: HWND, data: LPARAM) -> i32 {
    let mut title = [0_u16; 64];
    // SAFETY: Title is a writable buffer and data is the caller's Lookup.
    let len = unsafe { GetWindowTextW(hwnd, title.as_mut_ptr(), title.len() as i32) } as usize;
    if title[..len].iter().copied().eq(TITLE.encode_utf16()) {
        let found = unsafe { &mut *(data as *mut Lookup) };
        found.hwnd = hwnd;
        found.count += 1;
    }
    1
}

fn preferred_desktop(window: &Window) -> Option<Desktop> {
    let artwork = if window.fullscreen().is_some() {
        window.current_monitor()
    } else {
        None
    };
    let primary = window.primary_monitor();
    desktop(window.available_monitors().filter_map(|m| {
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // The handle comes from Winit's current enumeration. A hot unplug can
        // invalidate it; the failed lookup simply removes that candidate.
        if unsafe { GetMonitorInfoW(m.hmonitor() as _, &mut info) } == 0 {
            return None;
        }
        let r = info.rcWork;
        if r.left >= r.right || r.top >= r.bottom {
            return None;
        }
        let size = m.size();
        Some(Desktop {
            bounds: [r.left, r.top, r.right, r.bottom],
            narrow: size.width.saturating_mul(2) < size.height,
            primary: primary.as_ref() == Some(&m),
            fullscreen_artwork: artwork.as_ref() == Some(&m),
        })
    }))
}

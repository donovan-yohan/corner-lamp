//! Tray-to-app handoff and native Preferences window lifetime.

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use eframe::egui;

#[derive(Clone, Default)]
pub(super) struct Signal(Arc<AtomicBool>);

impl Signal {
    pub(super) fn request(&self, ctx: &egui::Context) {
        if !self.0.swap(true, Ordering::AcqRel) {
            ctx.request_repaint_of(egui::ViewportId::ROOT);
        }
    }

    pub(super) fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Desktop {
    bounds: [i32; 4],
    narrow: bool,
    primary: bool,
    fullscreen_artwork: bool,
}

impl Desktop {
    fn position(self, pixels_per_point: f32) -> egui::Pos2 {
        let [l, t, r, b] = self.bounds;
        let inset = |extent: i32| (extent / 8).min(extent - 1);
        // egui-winit applies OuterPosition using the child window's *current*
        // DPI, not the target monitor's DPI. Bounds are Win32 physical pixels.
        egui::pos2(
            (l + inset(r - l)) as f32 / pixels_per_point,
            (t + inset(b - t)) as f32 / pixels_per_point,
        )
    }
}

fn desktop(desktops: impl IntoIterator<Item = Desktop>) -> Option<Desktop> {
    desktops
        .into_iter()
        .min_by_key(|m| (m.narrow, m.fullscreen_artwork, !m.primary))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Request {
    Open,
    AlreadyOpening,
    Raise,
}

struct Active {
    id: u64,
    pending_open: Option<Option<Desktop>>,
}

#[derive(Default)]
struct Session {
    generation: u64,
    active: Option<Active>,
}

impl Session {
    fn request(&mut self, target: impl FnOnce() -> Option<Desktop>) -> Request {
        if let Some(active) = &self.active {
            return if active.pending_open.is_some() {
                Request::AlreadyOpening
            } else {
                Request::Raise
            };
        }
        self.generation += 1;
        self.active = Some(Active {
            id: self.generation,
            pending_open: Some(target()),
        });
        Request::Open
    }

    fn active(&self) -> Option<u64> {
        self.active.as_ref().map(|active| active.id)
    }

    fn opening(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.pending_open.is_some())
    }

    fn take_open(&mut self, id: u64) -> Option<Option<Desktop>> {
        let active = self.active.as_mut().filter(|active| active.id == id)?;
        active.pending_open.take()
    }

    fn close(&mut self, id: u64) -> bool {
        if self.active() != Some(id) {
            return false;
        }
        self.active = None;
        true
    }
}

#[cfg(target_os = "windows")]
mod native;
#[cfg(target_os = "windows")]
pub(super) use native::DesktopApp;

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Desktop = Desktop {
        bounds: [-1920, -200, 0, 840],
        narrow: false,
        primary: false,
        fullscreen_artwork: false,
    };
    const MAIN: Desktop = Desktop {
        bounds: [0, 0, 2560, 1400],
        narrow: false,
        primary: true,
        fullscreen_artwork: false,
    };
    const Y70: Desktop = Desktop {
        bounds: [2560, 0, 3242, 2520],
        narrow: true,
        primary: false,
        fullscreen_artwork: true,
    };

    #[test]
    fn placement_avoids_artwork_even_if_it_is_primary_and_handles_negative_origins() {
        assert_eq!(desktop([Y70, LEFT, MAIN]), Some(MAIN));
        let art_primary = Desktop {
            primary: true,
            fullscreen_artwork: true,
            ..MAIN
        };
        assert_eq!(desktop([Y70, art_primary, LEFT]), Some(LEFT));
        let pos = LEFT.position(1.5);
        assert_eq!(pos * 1.5, egui::pos2(-1680.0, -70.0));
        assert_eq!(desktop([Y70]), Some(Y70));
        let narrow_primary = Desktop {
            primary: true,
            fullscreen_artwork: false,
            ..Y70
        };
        assert_eq!(desktop([narrow_primary, LEFT]), Some(LEFT));
        assert_eq!(desktop([]), None);
    }

    #[test]
    fn menu_request_wakes_root_without_input_and_repeated_activation_is_coalesced() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };
        let ctx = egui::Context::default();
        let wakes = Arc::new(AtomicUsize::new(0));
        let observe = wakes.clone();
        ctx.set_request_repaint_callback(move |request| {
            assert_eq!(request.viewport_id, egui::ViewportId::ROOT);
            observe.fetch_add(1, Ordering::Relaxed);
        });
        let signal = Signal::default();
        let tray = signal.clone();
        std::thread::spawn(move || {
            tray.request(&ctx);
            tray.request(&ctx);
        })
        .join()
        .unwrap();
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
        assert!(signal.take());
        assert!(!signal.take());
    }

    #[test]
    fn one_window_refocuses_then_close_and_reopen_reject_stale_callbacks() {
        let mut session = Session::default();
        assert_eq!(session.active(), None);
        assert_eq!(session.request(|| Some(MAIN)), Request::Open);
        let first = session.active().unwrap();
        assert!(session.opening());
        assert_eq!(
            session.request(|| panic!("must reuse pending placement")),
            Request::AlreadyOpening
        );
        assert_eq!(session.take_open(first), Some(Some(MAIN)));
        assert_eq!(session.take_open(first), None);
        assert!(!session.opening());

        assert_eq!(
            session.request(|| panic!("must not reposition on raise")),
            Request::Raise
        );
        assert_eq!(session.active(), Some(first));
        assert!(session.close(first));
        assert_eq!(session.active(), None);

        assert_eq!(session.request(|| Some(LEFT)), Request::Open);
        let second = session.active().unwrap();
        assert_ne!(first, second);
        assert!(!session.close(first));
        assert_eq!(session.take_open(first), None);
        assert_eq!(session.take_open(second), Some(Some(LEFT)));
    }
}

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

mod appearance;
mod pacing;
#[cfg(any(target_os = "windows", test))]
mod preferences;
#[cfg(target_os = "windows")]
mod tray;

use appearance::Appearance;
use chrono::Timelike;
use eframe::{egui, egui_wgpu};
use pacing::Pacing;
use winit::{
    monitor::MonitorHandle,
    window::{Fullscreen, Window},
};

use crate::{
    Result, feed,
    gpu::{Base, FeedCapture, Gpu},
    playback::Mode,
    scene::{
        self, Canvas, DEFAULT_GLOW, DEFAULT_INTENSITY, NOMINAL_TANK, PRESETS, START_TIME, Uniforms,
    },
    solar::{self, Location, SolarDay},
    startup::{self, Startup},
    wax::Timeline,
};

const PALETTE_TICK: Duration = Duration::from_secs(15);
const RETRY_TICK: Duration = Duration::from_millis(16);
const CONTROLS_SHORTCUT: egui::KeyboardShortcut = egui::KeyboardShortcut::new(
    if cfg!(target_os = "macos") {
        egui::Modifiers::MAC_CMD.plus(egui::Modifiers::COMMAND)
    } else {
        egui::Modifiers::CTRL.plus(egui::Modifiers::COMMAND)
    },
    egui::Key::Comma,
);

#[derive(Default)]
pub struct Launch {
    pub feed: bool,
    pub mode: StartupMode,
    pub solar_location: Option<Location>,
}

#[derive(Default)]
pub enum StartupMode {
    #[default]
    Saved,
    Windowed,
    Fullscreen(Option<usize>),
}

pub fn launch(launch: Launch) -> Result<()> {
    // The first/only pipe instance is the interactive launch admission. Do
    // not start eframe, the tray, artwork or feed if admission fails.
    #[cfg(target_os = "windows")]
    let playback = crate::playback::Server::reserve().map_err(|err| {
        format!(
            "could not reserve the playback endpoint; another Corner Lamp may be running: {err}"
        )
    })?;
    let (startup, error) = Startup::load();
    let solar_override = launch.solar_location.is_some();
    let (solar_location, solar_error) = match (launch.solar_location, startup::platform_directory())
    {
        (Some(location), _) => (Some(location), None),
        (None, Some(directory)) => {
            match Location::read(&directory.join("Corner Lamp").join("solar-location.txt")) {
                Ok(location) => (location, None),
                Err(error) => (
                    None,
                    Some(format!("Could not read solar-location.txt: {error}")),
                ),
            }
        }
        (None, None) => (None, None),
    };
    let mut setup = egui_wgpu::WgpuSetupCreateNew::without_display_handle();
    setup.power_preference = wgpu::PowerPreference::LowPower;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(NOMINAL_TANK)
            .with_min_inner_size([220.0, 320.0]),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: egui_wgpu::WgpuConfiguration {
            wgpu_setup: setup.into(),
            ..Default::default()
        },
        persist_window: false,
        dithering: false, // The base shader already dithers in source pixel space.
        ..Default::default()
    };
    eframe::run_native(
        "Corner Lamp",
        options,
        Box::new(move |cc| {
            let state = cc
                .wgpu_render_state
                .clone()
                .ok_or("no native GPU renderer")?;
            let mut lamp = Lamp::new(state, &cc.egui_ctx, launch)?;
            lamp.feed_wanted |= startup.feed;
            lamp.startup = startup;
            lamp.startup_error = error;
            (lamp.appearance, lamp.settings) =
                Appearance::load(solar_location.is_some(), solar_override);
            lamp.solar_clock = solar::Clock::new(solar_location);
            lamp.solar_error = solar_error;
            #[cfg(target_os = "windows")]
            let lamp = preferences::DesktopApp::new(lamp, &cc.egui_ctx, playback);
            Ok(Box::new(lamp))
        }),
    )
    .map_err(|err| err.to_string().into())
}

#[derive(Clone, Copy, PartialEq)]
struct Settings {
    palette: [u32; 4],
    follow_time: bool,
    intensity: f32,
    saturation: f32,
    glow: f32,
    motion: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            palette: PRESETS[0].colors,
            follow_time: false,
            intensity: DEFAULT_INTENSITY,
            saturation: scene::DEFAULT_SATURATION,
            glow: DEFAULT_GLOW,
            motion: 1.0,
        }
    }
}

impl Settings {
    fn uniforms(
        self,
        canvas: Canvas,
        clock: f64,
        timeline: &mut Timeline,
        solar: Option<(SolarDay, f64)>,
    ) -> Uniforms {
        let (colors, intensity) = if self.follow_time {
            let (day, at) = solar.unwrap_or_else(|| {
                (
                    SolarDay::FIXED_LOCAL,
                    f64::from(chrono::Local::now().num_seconds_from_midnight()),
                )
            });
            scene::solar_palette(day, at, self.intensity)
        } else {
            (scene::colors(self.palette), self.intensity)
        };
        let uniforms =
            Uniforms::with_timeline(canvas, clock, colors, intensity, self.glow, timeline)
                .with_saturation(self.saturation);
        if self.follow_time {
            uniforms.with_solar_glass()
        } else {
            uniforms
        }
    }
}

// Keep the last artwork used by the compositor intact when eframe skips a
// surface frame. Both slots use the same renderer, device and artwork pipeline.
struct ArtSlot {
    base: Base,
    texture: egui::TextureId,
    frame: Option<ArtFrame>,
}

struct ArtFrame {
    canvas: Canvas,
    clock: f64,
    timeline: Timeline,
}

// egui-wgpu calls paint only after it acquires a drawable surface (prepare
// runs earlier). A skipped presentation must not promote the candidate slot.
struct Composited(Arc<AtomicUsize>, Option<usize>);

impl egui_wgpu::CallbackTrait for Composited {
    fn paint(
        &self,
        _: egui::PaintCallbackInfo,
        _: &mut wgpu::RenderPass<'static>,
        _: &egui_wgpu::CallbackResources,
    ) {
        self.0
            .store(self.1.map_or(0, |index| index + 1), Ordering::Release);
    }
}

struct Lamp {
    gpu: Gpu,
    render_state: egui_wgpu::RenderState,
    art: [ArtSlot; 2],
    selected: Option<usize>,
    composited: Arc<AtomicUsize>,
    playback: Mode,
    resume_origin: Option<(f64, Timeline)>,
    settings: Settings,
    appearance: Appearance,
    last_settings: Settings,
    last_canvas: Option<Canvas>,
    clock: f64,
    timeline: Timeline,
    last_paint: Option<Instant>,
    last_animation_attempt: Option<Instant>,
    next_animation: Option<Instant>,
    pacing: Pacing,
    art_busy: Arc<AtomicBool>,
    controls: bool,
    monitor: Option<MonitorHandle>,
    initial_mode: Option<StartupMode>,
    startup: Startup,
    startup_error: Option<String>,
    display_error: Option<String>,
    solar_clock: solar::Clock,
    solar_error: Option<String>,
    feed_wanted: bool,
    feed_extent: [u32; 2],
    black_pending: bool,
    publisher: Option<feed::Publisher>,
    capture: Option<FeedCapture>,
    feed_error: Option<String>,
    #[cfg(test)]
    work: Work,
}

#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Work {
    submissions: usize,
    polls: usize,
    pacing_observations: usize,
}

impl Lamp {
    #[cfg(any(target_os = "windows", test))]
    fn preferences_panel(&mut self, ui: &mut egui::Ui, window: Option<&Window>) -> bool {
        egui::CentralPanel::default()
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .show(ui, |ui| {
                        self.panel(ui, window, window.is_some_and(|w| w.fullscreen().is_some()))
                    })
                    .inner
            })
            .inner
    }

    #[cfg(target_os = "windows")]
    fn control_status(&self, window: Option<&Window>) -> impl PartialEq + use<> {
        (
            self.settings,
            self.playback,
            self.feed_wanted,
            self.monitor.clone(),
            window.is_some_and(|w| w.fullscreen().is_some()),
            self.startup.fullscreen_on.clone(),
            self.startup_error.clone(),
            self.display_error.clone(),
            self.appearance.error.clone(),
            self.feed_error.clone(),
        )
    }

    fn new(
        render_state: egui_wgpu::RenderState,
        ctx: &egui::Context,
        launch: Launch,
    ) -> Result<Self> {
        let gpu = Gpu::from_device(
            &render_state.adapter,
            render_state.device.clone(),
            render_state.queue.clone(),
        )?;
        let art = std::array::from_fn(|_| {
            let base = gpu.new_base([1, 1]);
            let texture = render_state.renderer.write().register_native_texture(
                &gpu.device,
                &base.target.view,
                wgpu::FilterMode::Linear,
            );
            ArtSlot {
                base,
                texture,
                frame: None,
            }
        });
        ctx.set_visuals(egui::Visuals {
            window_fill: egui::Color32::from_rgb(35, 25, 31),
            ..egui::Visuals::dark()
        });
        Ok(Self {
            gpu,
            render_state,
            art,
            selected: None,
            composited: Arc::default(),
            playback: Mode::Running,
            resume_origin: None,
            settings: Settings::default(),
            appearance: Appearance::default(),
            last_settings: Settings::default(),
            last_canvas: None,
            clock: START_TIME,
            timeline: Timeline::default(),
            last_paint: None,
            last_animation_attempt: None,
            next_animation: None,
            pacing: Pacing::default(),
            art_busy: Arc::default(),
            controls: false,
            monitor: None,
            initial_mode: Some(launch.mode),
            startup: Startup::default(),
            startup_error: None,
            display_error: None,
            solar_clock: solar::Clock::default(),
            solar_error: None,
            feed_wanted: launch.feed,
            feed_extent: render_size(egui::vec2(NOMINAL_TANK[0], NOMINAL_TANK[1]), 1.0),
            black_pending: false,
            publisher: None,
            capture: None,
            feed_error: None,
            #[cfg(test)]
            work: Work::default(),
        })
    }

    fn composited_art(&self) -> Option<usize> {
        self.composited.load(Ordering::Acquire).checked_sub(1)
    }

    fn set_playback(&mut self, mode: Mode) {
        if mode == self.playback {
            return;
        }
        if self.playback == Mode::Running {
            // There can be a newer render whose surface pass was skipped.
            // Pause/resume must begin at the frame we actually composed.
            if let Some(frame) = self
                .composited_art()
                .and_then(|i| self.art[i].frame.as_ref())
            {
                self.clock = frame.clock;
                self.timeline = frame.timeline.clone();
            } else if let Some((clock, timeline)) = self.resume_origin.take() {
                self.clock = clock;
                self.timeline = timeline;
            } else {
                self.clock = START_TIME;
                self.timeline = Timeline::default();
            }
            self.capture = None; // A pending colorful readback must never escape after stop.
            self.last_paint = None;
            self.last_animation_attempt = None;
            self.next_animation = None;
            self.pacing.reset_observations();
        }
        match mode {
            Mode::Running => {
                self.resume_origin = Some((self.clock, self.timeline.clone()));
            }
            Mode::Paused => self.selected = self.composited_art(),
            Mode::Off => {
                self.black_pending = self.feed_wanted;
                self.selected = None;
            }
        }
        self.playback = mode;
    }

    fn set_feed_enabled(&mut self, enabled: bool) {
        if self.feed_wanted != enabled {
            self.feed_wanted = enabled;
            self.black_pending = enabled && self.playback == Mode::Off;
            if !enabled {
                self.capture = None;
            }
        }
    }

    fn service_black_feed(&mut self, ctx: &egui::Context) -> Result<()> {
        if !self.black_pending {
            return Ok(());
        }
        if self.publisher.is_none() {
            // Clear the reservation before fallible I/O. There is no retry loop.
            self.black_pending = false;
            self.publisher = Some(feed::Publisher::new(feed::LIVE_PORT)?);
        }
        let publisher = self.publisher.as_mut().unwrap();
        let delay = publisher.delay();
        if !delay.is_zero() {
            // One bounded wake preserves the existing receiver rate contract.
            ctx.request_repaint_after_for(delay, egui::ViewportId::ROOT);
            return Ok(());
        }
        self.black_pending = false;
        publisher.publish_black(self.feed_extent)?;
        self.feed_error = None;
        Ok(())
    }

    fn feed_failed(&mut self, err: Box<dyn std::error::Error + Send + Sync>) {
        eprintln!("Corner Lamp feed: {err}");
        self.feed_error = Some(err.to_string());
        self.set_feed_enabled(false);
        self.controls = true;
    }

    fn sync_feed(&mut self) -> Result<()> {
        if self.playback != Mode::Running {
            return Ok(());
        }
        if self.art_busy.load(Ordering::Acquire)
            || self.capture.as_ref().is_some_and(|c| c.readback.pending())
        {
            #[cfg(test)]
            {
                self.work.polls += 1;
            }
            self.gpu.device.poll(wgpu::PollType::Poll)?;
        }
        if !self.feed_wanted || self.black_pending {
            // The one pending Off dispatch has priority over resumed color.
            // Never start or drain a colorful readback before it has been attempted.
            self.capture = None;
            return Ok(());
        }
        if self.capture.is_none() {
            // Keep the same publisher/rate limiter across an off-on toggle.
            if self.publisher.is_none() {
                self.publisher = Some(feed::Publisher::new(feed::LIVE_PORT)?);
            }
            self.capture = Some(FeedCapture::new(&self.gpu, feed::SIZE)?);
            self.feed_error = None;
        }
        if let (Some(capture), Some(publisher)) = (&mut self.capture, &mut self.publisher)
            && capture.readback.pending()
        {
            if let Some(rgb) = capture.readback.try_rgb()? {
                publisher.publish(&rgb, capture.source_extent)?;
            }
        }
        Ok(())
    }

    fn paint_art(&mut self, ctx: &egui::Context, logical: egui::Vec2, density: f32) {
        self.feed_extent = render_size(logical * density, 1.0);
        // A pending black dispatch belongs to the feed, not the current artwork mode.
        if let Err(err) = self.service_black_feed(ctx) {
            self.feed_failed(err);
        }
        if self.playback != Mode::Running {
            return;
        }
        if let Err(err) = self.sync_feed() {
            self.feed_failed(err);
        }
        let now = Instant::now();
        let busy = self.art_busy.load(Ordering::Acquire);
        let animated = self.settings.motion > 0.0;
        let animation_due = animated && self.next_animation.is_none_or(|at| now >= at);
        if animation_due {
            if let Some(last) = self.last_animation_attempt.replace(now) {
                #[cfg(test)]
                {
                    self.work.pacing_observations += 1;
                }
                self.pacing
                    .observe(now.saturating_duration_since(last), busy);
            }
            // Never issue catch-up draws when the game has held the GPU.
            self.next_animation = Some(now + self.pacing.quality().period);
        } else if !animated && self.last_animation_attempt.take().is_some() {
            self.next_animation = None;
            self.pacing.reset_observations();
        }
        let quality = self.pacing.quality();
        let canvas = scene_canvas(logical, density, quality.scale);
        let elapsed = self
            .last_paint
            .map_or(Duration::ZERO, |last| now.saturating_duration_since(last));
        let draw = self.last_paint.is_none()
            || self.last_canvas != Some(canvas)
            || self.last_settings != self.settings
            || animation_due
            || (self.settings.follow_time && elapsed >= PALETTE_TICK);
        let sample = self.capture.as_ref().is_some_and(|c| !c.readback.pending())
            && self.publisher.as_ref().is_some_and(|p| p.delay().is_zero());
        if !busy && (draw || sample) {
            let mut encoder = self.gpu.encoder();
            if draw {
                let index = self
                    .composited_art()
                    .map_or(self.selected.unwrap_or(0), |i| i ^ 1);
                let slot = &mut self.art[index];
                if slot.base.target.size != canvas.raster {
                    slot.base = self.gpu.new_base(canvas.raster);
                    self.render_state
                        .renderer
                        .write()
                        .update_egui_texture_from_wgpu_texture(
                            &self.gpu.device,
                            &slot.base.target.view,
                            wgpu::FilterMode::Linear,
                            slot.texture,
                        );
                }
                if self.last_settings.motion > 0.0 {
                    // Motion keeps its authored rate on any on-time tier. A
                    // real stall doesn't make the wax teleport to catch up.
                    let limit =
                        (quality.period + quality.period / 2).max(Duration::from_millis(80));
                    self.clock +=
                        elapsed.min(limit).as_secs_f64() * f64::from(self.settings.motion);
                }
                let solar = if self.settings.follow_time && self.solar_clock.configured() {
                    let at = chrono::Utc::now().timestamp() as f64;
                    self.solar_clock.day(at).map(|day| (day, at))
                } else {
                    None
                };
                self.gpu.draw_lamp(
                    &mut encoder,
                    &slot.base,
                    &self
                        .settings
                        .uniforms(canvas, self.clock, &mut self.timeline, solar),
                );
                slot.frame = Some(ArtFrame {
                    canvas,
                    clock: self.clock,
                    timeline: self.timeline.clone(),
                });
                self.selected = Some(index);
                self.last_settings = self.settings;
                self.last_canvas = Some(canvas);
                self.last_paint = Some(now);
            }
            let mut capture = self.capture.as_mut().filter(|_| sample);
            if let Some(capture) = capture.as_deref_mut() {
                let index = self.selected.expect("a running feed follows a valid draw");
                capture.encode(&mut encoder, &self.art[index].base);
                // The adaptive raster is internal; the feed's scene aspect
                // must not twitch when rounded texture dimensions change.
                capture.source_extent = self.feed_extent;
            }
            #[cfg(test)]
            {
                self.work.submissions += 1;
            }
            self.gpu.queue.submit([encoder.finish()]);
            if draw {
                self.art_busy.store(true, Ordering::Release);
                let art_busy = Arc::clone(&self.art_busy);
                self.gpu
                    .queue
                    .on_submitted_work_done(move || art_busy.store(false, Ordering::Release));
            }
            if let Some(capture) = capture {
                capture.readback.begin();
            }
        }
        let until_paint = |period: Duration| {
            period.saturating_sub(
                self.last_paint
                    .map_or(Duration::ZERO, |last| last.elapsed()),
            )
        };
        if let Some(next) = self.next_animation {
            // Read back the feed on the art cadence while moving; do not run
            // an extra full-window repaint loop just to check its GPU fence.
            ctx.request_repaint_after(next.saturating_duration_since(Instant::now()));
        } else {
            if busy && (draw || sample) {
                ctx.request_repaint_after(RETRY_TICK);
            } else if self.settings.follow_time {
                ctx.request_repaint_after(until_paint(PALETTE_TICK));
            }
            if let (Some(capture), Some(publisher)) = (&self.capture, &self.publisher) {
                let wait = if capture.readback.pending() || busy {
                    RETRY_TICK
                } else {
                    publisher.delay()
                };
                ctx.request_repaint_after(wait);
            }
        }
    }

    fn set_fullscreen(&mut self, window: &Window, fullscreen: bool) {
        if fullscreen
            && self
                .monitor
                .as_ref()
                .is_some_and(|m| !window.available_monitors().any(|a| &a == m))
        {
            self.display_error = Some("Selected display was disconnected.".into());
            self.controls = true;
            return;
        }
        self.display_error = None;
        window.set_fullscreen(fullscreen.then(|| Fullscreen::Borderless(self.monitor.clone())));
        if fullscreen {
            self.controls = false;
        }
    }

    fn apply_startup(&mut self, window: &Window, mode: StartupMode) {
        let target = match mode {
            StartupMode::Windowed => return,
            StartupMode::Fullscreen(None) => None,
            StartupMode::Fullscreen(Some(n)) => {
                let Some(monitor) = window.available_monitors().nth(n - 1) else {
                    self.display_error = Some("Requested display is unavailable.".into());
                    self.controls = true;
                    return;
                };
                Some(monitor)
            }
            StartupMode::Saved => {
                let Some(id) = &self.startup.fullscreen_on else {
                    self.controls = self.startup_error.is_some();
                    return;
                };
                let Some(monitor) = startup::unique(
                    window
                        .available_monitors()
                        .filter(|monitor| startup::display_id(monitor).as_ref() == Some(id)),
                ) else {
                    self.display_error =
                        Some("Saved display is unavailable. Opened in a window.".into());
                    self.controls = true;
                    return;
                };
                Some(monitor)
            }
        };
        self.monitor = target;
        self.set_fullscreen(window, true);
    }

    fn show_controls(&mut self, ctx: &egui::Context, window: Option<&Window>, full: bool) {
        if !self.controls {
            return;
        }
        egui::Window::new("Corner Lamp")
            .anchor(egui::Align2::RIGHT_BOTTOM, [-12.0, -12.0])
            .collapsible(false)
            .resizable(false)
            .default_width(246.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height((ctx.content_rect().height() - 64.0).max(80.0))
                    .show(ui, |ui| {
                        if self.panel(ui, window, full) {
                            self.controls = false;
                        }
                        ui.small(format!(
                            "{}: controls   ·   F11: full screen",
                            ui.ctx().format_shortcut(&CONTROLS_SHORTCUT)
                        ));
                    });
            });
    }

    // The same widgets and persistence for the inline controls and the separate viewport.
    // Return Done to the presenting surface; it must not close the other one.
    fn panel(&mut self, ui: &mut egui::Ui, window: Option<&Window>, full: bool) -> bool {
        let mut mode = self.playback;
        ui.label("Playback");
        ui.horizontal(|ui| {
            for choice in Mode::ALL {
                ui.selectable_value(&mut mode, choice, choice.label());
            }
        });
        self.set_playback(mode);
        ui.separator();
        let previous = self.settings;
        let selection = PRESETS
            .iter()
            .find(|p| p.colors == self.settings.palette)
            .map_or("Custom palette", |p| p.title);
        egui::ComboBox::from_id_salt("palettes")
            .width(180.0)
            .selected_text(selection)
            .show_ui(ui, |ui| {
                for p in PRESETS {
                    if ui.selectable_label(p.title == selection, p.title).clicked() {
                        self.settings.palette = p.colors;
                        self.settings.follow_time = false;
                    }
                }
            });
        let source = if self.solar_clock.configured() {
            "Follow the sun"
        } else {
            "Follow local time (fixed hours)"
        };
        ui.checkbox(&mut self.settings.follow_time, source);
        if let Some(error) = &self.solar_error {
            ui.colored_label(egui::Color32::LIGHT_RED, error);
        }
        for (index, label) in ["Base wax", "Middle wax", "Crown wax", "Glass tint"]
            .into_iter()
            .enumerate()
        {
            ui.horizontal(|ui| {
                let mut color = scene::rgb(self.settings.palette[index]);
                if ui.color_edit_button_srgb(&mut color).changed() {
                    self.settings.palette[index] =
                        u32::from_be_bytes([0, color[0], color[1], color[2]]);
                    self.settings.follow_time = false;
                }
                ui.label(label);
            });
        }
        for (label, value, range) in [
            ("Intensity", &mut self.settings.intensity, 0.2..=1.0),
            (
                "Saturation",
                &mut self.settings.saturation,
                scene::DEFAULT_SATURATION..=scene::MAX_SATURATION,
            ),
            ("Glow", &mut self.settings.glow, 0.0..=1.5),
            ("Motion", &mut self.settings.motion, 0.0..=1.5),
        ] {
            ui.add(
                egui::Slider::new(value, range)
                    .step_by(0.01)
                    .fixed_decimals(2)
                    .text(label),
            );
        }
        if self.settings != previous {
            self.appearance.edited(self.settings, Instant::now());
        }
        if let Some(err) = &self.appearance.error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
        ui.separator();
        let mut feed = self.feed_wanted;
        if ui
            .checkbox(&mut feed, "Publish lamp colors to Desktop Ambient")
            .changed()
            && self.save_startup(self.startup.fullscreen_on.clone(), feed)
        {
            self.set_feed_enabled(feed);
        }
        if let Some(err) = &self.feed_error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
        if let Some(window) = window {
            let monitors: Vec<_> = window.available_monitors().collect();
            let label = |index: usize, monitor: &MonitorHandle| {
                let size = monitor.size();
                format!(
                    "{} · {} · {}×{}",
                    index + 1,
                    monitor.name().as_deref().unwrap_or("Display"),
                    size.width,
                    size.height
                )
            };
            let selected = self
                .monitor
                .as_ref()
                .and_then(|m| monitors.iter().position(|a| a == m).map(|i| label(i, m)));
            ui.add_enabled_ui(!full, |ui| {
                egui::ComboBox::from_id_salt("display")
                    .width(180.0)
                    .selected_text(selected.as_deref().unwrap_or("Current display"))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.monitor, None, "Current display");
                        for (i, monitor) in monitors.iter().enumerate() {
                            let name = label(i, monitor);
                            ui.selectable_value(&mut self.monitor, Some(monitor.clone()), name);
                        }
                    });
            });
            self.startup_controls(ui, &monitors, label);
        }
        if let Some(err) = &self.startup_error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
        if let Some(err) = &self.display_error {
            ui.colored_label(egui::Color32::LIGHT_RED, err);
        }
        ui.horizontal(|ui| {
            if let Some(window) = window
                && ui
                    .button(if full {
                        "Exit full screen"
                    } else {
                        "Full screen"
                    })
                    .clicked()
            {
                self.set_fullscreen(window, !full);
            }
            ui.button("Done").clicked()
        })
        .inner
    }
    fn startup_controls(
        &mut self,
        ui: &mut egui::Ui,
        monitors: &[MonitorHandle],
        label: impl Fn(usize, &MonitorHandle) -> String,
    ) {
        let identities: Vec<_> = monitors.iter().map(startup::display_id).collect();
        let saved_label = self.startup.fullscreen_on.as_ref().and_then(|id| {
            startup::unique(
                identities
                    .iter()
                    .enumerate()
                    .filter(|(_, key)| key.as_ref() == Some(id)),
            )
            .map(|(i, _)| label(i, &monitors[i]))
        });
        let eligible = self.monitor.as_ref().and_then(|selected| {
            let index = monitors.iter().position(|monitor| monitor == selected)?;
            let key = identities[index].as_ref()?;
            startup::unique(
                identities
                    .iter()
                    .filter(|candidate| candidate.as_ref() == Some(key)),
            )?;
            Some(key.clone())
        });
        ui.separator();
        ui.label(match saved_label {
            Some(name) => format!("Startup: full screen on {name}"),
            None if self.startup.fullscreen_on.is_some() => {
                "Startup: saved display unavailable".into()
            }
            None => "Startup: windowed".into(),
        });
        if ui
            .add_enabled(
                eligible.is_some() && eligible != self.startup.fullscreen_on,
                egui::Button::new("Save selected display for full screen"),
            )
            .clicked()
        {
            self.save_startup(eligible, self.startup.feed);
        }
        if ui
            .add_enabled(
                self.startup.fullscreen_on.is_some() || self.startup_error.is_some(),
                egui::Button::new("Start windowed instead"),
            )
            .clicked()
        {
            self.save_startup(None, self.startup.feed);
        }
    }

    fn save_startup(&mut self, id: Option<startup::DisplayId>, feed: bool) -> bool {
        self.startup_error = self
            .startup
            .save(id, feed)
            .err()
            .map(|err| format!("Could not save startup preference: {err}"));
        self.startup_error.is_none()
    }

    fn show(&mut self, ui: &mut egui::Ui, window: Option<&Window>) {
        let ctx = ui.ctx().clone();
        if let Some(window) = window
            && let Some(mode) = self.initial_mode.take()
        {
            self.apply_startup(window, mode);
        }
        let rect = ctx.viewport_rect();
        let (toggle, escape, f11) = ctx.input(|i| {
            let toggle = i.events.iter().any(|event| {
                matches!(event, egui::Event::Key {
                    key,
                    pressed: true,
                    repeat: false,
                    modifiers,
                    ..
                } if *key == CONTROLS_SHORTCUT.logical_key
                    && *modifiers == CONTROLS_SHORTCUT.modifiers)
            });
            (
                toggle,
                i.key_pressed(egui::Key::Escape),
                i.key_pressed(egui::Key::F11),
            )
        });
        if toggle {
            self.controls = !self.controls;
        }
        if escape {
            self.controls = false;
        }
        if let Some(window) = window {
            let full = window.fullscreen().is_some();
            if f11 || (escape && full) {
                self.set_fullscreen(window, !full);
            }
        }
        self.show_controls(
            &ctx,
            window,
            window.is_some_and(|w| w.fullscreen().is_some()),
        );
        if let Some(wait) = self.appearance.tick(Instant::now()) {
            ctx.request_repaint_after(wait);
        }
        self.paint_art(&ctx, rect.size(), ctx.pixels_per_point());
        let painter = ui.painter();
        if let Some(index) = self.selected {
            let slot = &self.art[index];
            let [w, h] = slot.frame.as_ref().unwrap().canvas.logical;
            let original = egui::vec2(w, h);
            let artwork_rect = if original == rect.size() {
                rect
            } else {
                // A resize may outpace a running draw too. Use the same fit
                // in both modes so pressing Pause never changes the canvas.
                painter.rect_filled(rect, 0.0, egui::Color32::BLACK);
                let scale = (rect.width() / original.x).min(rect.height() / original.y);
                egui::Rect::from_center_size(rect.center(), scale * original)
            };
            painter.image(
                slot.texture,
                artwork_rect,
                egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                egui::Color32::WHITE,
            );
        } else {
            painter.rect_filled(rect, 0.0, egui::Color32::BLACK);
        }
        painter.add(egui_wgpu::Callback::new_paint_callback(
            rect,
            Composited(self.composited.clone(), self.selected),
        ));
    }
}

#[cfg(not(target_os = "windows"))]
impl eframe::App for Lamp {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.show(ui, frame.winit_window().map(|w| w.as_ref()));
    }

    fn on_exit(&mut self) {
        self.appearance.flush();
    }
}

fn scene_canvas(logical: egui::Vec2, pixels_per_point: f32, quality_scale: f32) -> Canvas {
    Canvas::new(
        render_size(logical * pixels_per_point, quality_scale),
        [logical.x, logical.y],
    )
}

fn render_size(pixels: egui::Vec2, quality_scale: f32) -> [u32; 2] {
    let (w, h) = (pixels.x.max(1.0), pixels.y.max(1.0));
    let scale = 0.5_f32.min(640.0 / w).min(1920.0 / h) * quality_scale;
    [
        (w * scale).round().max(1.0) as u32,
        (h * scale).round().max(1.0) as u32,
    ]
}

#[cfg(test)]
mod tests;

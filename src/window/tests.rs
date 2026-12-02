use super::*;
use crate::gpu::{self, Readback, Target};
use std::{
    net::{Ipv4Addr, UdpSocket},
    sync::Arc,
};

const SCREEN: [u32; 2] = [682, 2560];

#[test]
fn dpi_and_render_caps_change_sampling_not_lamp_geometry() {
    let logical = egui::vec2(682.0, 2560.0);
    let time = 3.0;
    let settings = Settings::default();
    let mut timeline = Timeline::default();
    let normal = settings.uniforms(scene_canvas(logical, 1.0, 1.0), time, &mut timeline, None);
    let retina = settings.uniforms(scene_canvas(logical, 2.0, 1.0), time, &mut timeline, None);
    let reduced = settings.uniforms(scene_canvas(logical, 1.0, 0.5), time, &mut timeline, None);
    assert_eq!(normal.viewport[..2], [341.0, 1280.0]);
    assert_eq!(retina.viewport[..2], [512.0, 1920.0]);
    assert_eq!(normal.optics, retina.optics);
    assert_eq!(normal.currents, retina.currents);
    assert_eq!(normal.bubbles, retina.bubbles);
    assert_eq!(reduced.viewport[..2], [171.0, 640.0]);
    assert_eq!(normal.optics, reduced.optics);
    assert_eq!(normal.currents, reduced.currents);
    assert_eq!(normal.bubbles, reduced.bubbles);

    let taller = scene_canvas(egui::vec2(682.0, 2560.25), 1.0, 1.0);
    let original = scene_canvas(logical, 1.0, 1.0);
    assert_eq!(taller.raster, original.raster);
    assert_ne!(
        settings.uniforms(taller, time, &mut timeline, None).optics,
        normal.optics
    );
}

fn fixture_lamp(ctx: &egui::Context) -> Lamp {
    let instance = gpu::instance();
    let adapter = Gpu::adapter(&instance, None).unwrap();
    let (device, queue) =
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).unwrap();
    let format = wgpu::TextureFormat::Rgba8Unorm;
    let renderer = egui_wgpu::Renderer::new(
        &device,
        format,
        egui_wgpu::RendererOptions {
            dithering: false,
            ..Default::default()
        },
    );
    let state = egui_wgpu::RenderState {
        instance,
        adapter,
        device,
        queue,
        target_format: format,
        available_adapters: vec![],
        renderer: Arc::new(egui::mutex::RwLock::new(renderer)),
        surface_config: eframe::SurfaceConfig {
            present_mode: wgpu::PresentMode::Fifo,
            desired_maximum_frame_latency: None,
        },
    };
    Lamp::new(state, ctx, Launch::default()).unwrap()
}

#[test]
fn animation_alarm_keeps_an_early_wake_from_becoming_an_immediate_repaint() {
    let ctx = egui::Context::default();
    for predicted_dt in [1.0 / 60.0, 1.0 / 144.0] {
        for ms in [33.333, 10.0, 3.0, 0.5, 0.0] {
            let input = || egui::RawInput {
                predicted_dt,
                ..Default::default()
            };
            for _ in 0..3 {
                // This timing fixture has no renderer to upload font textures to.
                ctx.run_ui(input(), |_| {}).textures_delta.clear();
            }
            let remaining = Duration::from_secs_f64(ms / 1000.0);
            let mut output = ctx.run_ui(input(), |ui| request_animation_after(ui.ctx(), remaining));
            output.textures_delta.clear();
            let repaint = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
            assert_eq!(
                repaint, remaining,
                "predicted_dt={predicted_dt}; {ms} ms until wax draw"
            );
        }
    }
}

#[test]
fn every_solar_phase_and_preview_use_the_same_default_and_saved_glow() {
    let canvas = Canvas::new([341, 1280], [682.0, 2560.0]);
    let day = SolarDay::FIXED_LOCAL;
    let settings = Settings::default();
    let default_glow = if cfg!(target_os = "windows") {
        2.75
    } else {
        1.12
    };
    for (settings, glow, spread) in [
        (settings, default_glow, 2.50),
        (
            Settings {
                glow: 4.5,
                glow_spread: 3.0,
                ..settings
            },
            4.50,
            3.00,
        ),
    ] {
        for (phase, at) in SolarPhase::ALL
            .into_iter()
            .zip([day.rise, 43200.0, day.set, 0.0])
        {
            let look = settings.solar_looks[phase];
            let (colors, intensity) = look.project(settings.intensity);
            let expected = Uniforms::new(canvas, START_TIME, colors, intensity, glow)
                .with_solar_glass()
                .with_glow_spread(spread);
            let preview =
                settings.preview_uniforms(canvas, START_TIME, &mut Timeline::default(), look);
            let scheduled = Settings {
                follow_time: true,
                ..settings
            }
            .uniforms(
                canvas,
                START_TIME,
                &mut Timeline::default(),
                Some((day, at)),
            );
            assert_eq!(
                bytemuck::bytes_of(&preview),
                bytemuck::bytes_of(&expected),
                "{phase:?}"
            );
            assert_eq!(
                bytemuck::bytes_of(&scheduled),
                bytemuck::bytes_of(&expected),
                "{phase:?}"
            );
        }
    }
}

#[test]
fn phase_drafts_are_visible_at_zero_motion_without_reaching_the_feed_or_pause() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    lamp.settings.motion = 0.0;
    let saved = lamp.settings;
    let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    lamp.publisher = Some(feed::Publisher::new(listener.local_addr().unwrap().port()).unwrap());
    lamp.set_feed_enabled(true);
    let target = Target::new(
        &lamp.gpu.device,
        "solar draft readback",
        [240, 360],
        wgpu::TextureUsages::COPY_SRC,
    );
    let normal = composite(&mut lamp, &ctx, &target, 0.0, vec![]);
    let expected_feed = packet_pixels_with_extent(&listener, [120, 180]);
    let owner = SettingsSurface::Separate;
    let mut seen = vec![];
    for (index, phase) in SolarPhase::ALL.into_iter().enumerate() {
        lamp.solar_editors[owner as usize].phase = Some(phase);
        lamp.preview_owner = Some(owner);
        let timer = crate::test_timer::Timer::new().unwrap();
        let delay = lamp.publisher.as_ref().unwrap().delay();
        if !delay.is_zero() {
            timer.wait(delay).unwrap();
        }
        let preview = composite(&mut lamp, &ctx, &target, index as f64 + 1.0, vec![]);
        assert!(preview != normal && !seen.contains(&preview), "{phase:?}");
        assert_eq!(
            packet_pixels_with_extent(&listener, [120, 180]),
            expected_feed
        );
        seen.push(preview);
    }
    let phase = SolarPhase::Night;
    lamp.solar_editors[owner as usize].edit(
        phase,
        saved.solar_looks[phase],
        SolarLook {
            colors: [0x963716, 0x926754, 0xe27436, 0x351832],
            brightness: 0.92,
        },
    );
    assert!(!seen.contains(&composite(&mut lamp, &ctx, &target, 5.0, vec![])));
    assert!(lamp.settings == saved);
    assert_eq!(lamp.clock, START_TIME);
    lamp.close_settings(owner);
    assert_eq!(composite(&mut lamp, &ctx, &target, 6.0, vec![]), normal);
    assert!(lamp.preview_frame.is_none());
    assert_eq!(
        lamp.solar_editors[owner as usize].look(phase, lamp.settings),
        saved.solar_looks[phase]
    );
    lamp.solar_editors[owner as usize].phase = Some(phase);
    lamp.preview_owner = Some(owner);
    assert_ne!(composite(&mut lamp, &ctx, &target, 7.0, vec![]), normal);
    lamp.set_playback(Mode::Paused);
    assert!(lamp.preview_look().is_none());
    assert_eq!(composite(&mut lamp, &ctx, &target, 8.0, vec![]), normal);
}

#[test]
fn saving_both_editors_preserves_disjoint_fields_and_does_not_persist_launch_override() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    let dir = std::env::temp_dir().join(format!("corner-lamp-looks-save-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let dir = Cleanup(dir);
    let path = Some(dir.0.join("appearance-v4.txt"));
    let v3 =
        "corner-lamp-appearance-v3\nffb35f,f16a36,ba3c57,441d32\nfalse\n0.82\n2.75\n0\n1\n2.5\n";
    std::fs::write(dir.0.join("appearance-v3.txt"), v3).unwrap();
    (lamp.appearance, lamp.settings) = Appearance::open(path.clone(), false);
    lamp.solar_override = true;
    assert!(lamp.effective_settings().follow_time && !lamp.settings.follow_time);
    let phase = SolarPhase::Sunrise;
    let original = lamp.settings.solar_looks[phase];
    let mut inline = original;
    inline.brightness = 0.73;
    let mut separate = original;
    separate.colors[3] = 0x38795b;
    lamp.solar_editors[SettingsSurface::Inline as usize].edit(phase, original, inline);
    lamp.solar_editors[SettingsSurface::Separate as usize].edit(phase, original, separate);
    lamp.save_daily_looks(SettingsSurface::Separate);
    assert_eq!(lamp.settings.solar_looks[phase], separate);
    let mut expected = separate;
    expected.brightness = inline.brightness;
    assert_eq!(
        lamp.solar_editors[SettingsSurface::Inline as usize].look(phase, lamp.settings),
        expected
    );
    lamp.save_daily_looks(SettingsSurface::Inline);
    assert!(lamp.effective_settings().follow_time);
    let (reopened, saved) = Appearance::open(path, false);
    assert!(reopened.error.is_none() && !saved.follow_time && saved == lamp.settings);
    assert_eq!(saved.solar_looks[phase], expected);
    assert_eq!(
        std::fs::read_to_string(dir.0.join("appearance-v3.txt")).unwrap(),
        v3
    );
    lamp.choose_palette_mode(false);
    assert!(!lamp.effective_settings().follow_time);
}

#[test]
fn separate_panel_edits_the_live_lamp_without_painting_or_closing_its_inline_controls() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    let start = Instant::now();
    // Inline controls may independently be open. Neither editing nor Done on
    // the Preferences surface should reset the artwork or close those controls.
    lamp.controls = true;
    let before = lamp.settings;
    let preferences = egui::ViewportId::from_hash_of("preferences-test");
    let mut frame = |events: Vec<egui::Event>| {
        let mut done = false;
        let mut raw = egui::RawInput {
            viewport_id: preferences,
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(440.0, 480.0),
            )),
            events,
            ..Default::default()
        };
        raw.viewports.insert(
            preferences,
            egui::ViewportInfo {
                parent: Some(egui::ViewportId::ROOT),
                ..Default::default()
            },
        );
        let mut output = ctx.run_ui(raw, |ui| done = lamp.preferences_panel(ui, None));
        // This fixture inspects UI geometry; it doesn't submit font textures.
        output.textures_delta.clear();
        (output, done)
    };
    fn label(shapes: &[egui::epaint::ClippedShape], name: &str) -> egui::Pos2 {
        fn find(shape: &egui::Shape, name: &str) -> Option<egui::Pos2> {
            match shape {
                egui::Shape::Text(text) if text.galley.text() == name => {
                    Some(text.pos + text.galley.rect.center().to_vec2())
                }
                egui::Shape::Vec(shapes) => shapes.iter().find_map(|shape| find(shape, name)),
                _ => None,
            }
        }
        shapes
            .iter()
            .find_map(|shape| find(&shape.shape, name))
            .unwrap_or_else(|| panic!("missing Preferences label: {name}"))
    }
    let pointer = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    };
    let (first, _) = frame(vec![]);
    let pause = label(&first.shapes, "Paused");
    frame(vec![egui::Event::PointerMoved(pause), pointer(pause, true)]);
    let (paused, _) = frame(vec![pointer(pause, false)]);
    let follow = label(&paused.shapes, "Follow the sun");
    frame(vec![
        egui::Event::PointerMoved(follow),
        pointer(follow, true),
    ]);
    let (edited, done) = frame(vec![pointer(follow, false)]);
    assert!(!done);
    let pos = label(&edited.shapes, "Done");
    frame(vec![egui::Event::PointerMoved(pos), pointer(pos, true)]);
    assert!(frame(vec![pointer(pos, false)]).1);

    assert!(
        lamp.settings
            == Settings {
                follow_time: true,
                ..before
            }
    );
    assert!(
        lamp.appearance.tick(start).is_some(),
        "the same persistence owner must get the edit"
    );
    assert!(lamp.controls);
    assert_eq!(lamp.playback, Mode::Paused);
    assert_eq!(lamp.clock, START_TIME);
    assert!(lamp.last_paint.is_none());
    assert!(lamp.capture.is_none() && lamp.publisher.is_none());
}

#[test]
fn native_controls_change_presentation_without_changing_the_live_feed() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    lamp.settings.motion = 0.0;
    let logical = egui::vec2(SCREEN[0] as f32, SCREEN[1] as f32);
    let scene = lamp.settings.uniforms(
        scene_canvas(logical, 1.0, 1.0),
        lamp.clock,
        &mut lamp.timeline,
        None,
    );
    assert!(scene.currents[..2].iter().all(|flow| flow.bounds[2] > 0.0));
    assert!(scene.currents[2..4].iter().any(|flow| flow.bounds[2] > 0.0));
    let target = Target::new(
        &lamp.gpu.device,
        "fixture presentation",
        SCREEN,
        wgpu::TextureUsages::COPY_SRC,
    );
    let first = composite(&mut lamp, &ctx, &target, 0.0, vec![]);
    assert!(!lamp.controls);
    assert!(
        lamp.capture.is_none() && lamp.publisher.is_none(),
        "default must not start a sender"
    );
    assert_eq!(render_size(logical, 1.0), [341, 1280]);
    let [width, height] = SCREEN.map(|n| n as usize);
    let at = |x, y| (y * width + x) * 3 + 1;
    assert!(
        first[at(width / 2, height - 1)].saturating_sub(first[at(width / 2, 0)]) > 50,
        "composite must present the tank upright"
    );

    let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    lamp.publisher = Some(feed::Publisher::new(listener.local_addr().unwrap().port()).unwrap());
    lamp.feed_wanted = true;
    let closed = composite(&mut lamp, &ctx, &target, 1.0, vec![]);
    let closed_feed = packet_pixels(&listener);

    lamp.feed_wanted = false;
    let shortcut = if cfg!(target_os = "macos") {
        egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND
    } else {
        egui::Modifiers::CTRL | egui::Modifiers::COMMAND
    };
    let key = |key, modifiers, pressed| egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false, // egui derives repeat from consecutive key-down events.
        modifiers,
    };
    for (key_code, modifiers) in [
        (egui::Key::C, egui::Modifiers::NONE),
        (egui::Key::Comma, egui::Modifiers::NONE),
        (egui::Key::Comma, shortcut | egui::Modifiers::SHIFT),
    ] {
        let frame = composite(
            &mut lamp,
            &ctx,
            &target,
            1.5,
            vec![
                key(key_code, modifiers, true),
                key(key_code, modifiers, false),
            ],
        );
        assert!(
            !lamp.controls,
            "{modifiers:?} + {key_code:?} opened controls"
        );
        assert_eq!(frame, closed);
    }
    let comma = |pressed| key(egui::Key::Comma, shortcut, pressed);
    composite(&mut lamp, &ctx, &target, 2.0, vec![comma(true)]);
    assert!(lamp.controls, "the platform shortcut must open controls");
    let timer = crate::test_timer::Timer::new().unwrap();
    loop {
        let delay = lamp.publisher.as_ref().unwrap().delay();
        if delay.is_zero() {
            break;
        }
        timer.wait(delay).unwrap();
    }
    lamp.feed_wanted = true;
    let open = composite(&mut lamp, &ctx, &target, 3.0, vec![comma(true)]);
    assert!(
        lamp.controls,
        "holding the shortcut must not toggle it again"
    );
    assert!(closed.iter().zip(&open).filter(|(a, b)| a != b).count() > 2_500);
    assert_eq!(packet_pixels(&listener), closed_feed);
    lamp.feed_wanted = false;
    let closed_again = composite(
        &mut lamp,
        &ctx,
        &target,
        4.0,
        vec![comma(false), comma(true)],
    );
    assert!(!lamp.controls);
    assert_eq!(
        closed_again, closed,
        "closing must restore the clean canvas"
    );

    // Simulate late redraw delivery, then exercise the real native rendering
    // and decoder at the new tier. Preserve the previously qualified tight
    // comparison of controls open/closed at normal quality above.
    lamp.settings.motion = 1.0;
    for i in 0..5 {
        let now = Instant::now();
        lamp.last_animation_attempt = Some(now - Duration::from_millis(70));
        lamp.next_animation = Some(now);
        composite(&mut lamp, &ctx, &target, 5.0 + 0.1 * f64::from(i), vec![]);
    }
    assert_eq!(
        lamp.art[lamp.selected.unwrap()].base.target.size,
        [256, 960]
    );
    lamp.settings.motion = 0.0;
    let delay = lamp.publisher.as_ref().unwrap().delay();
    if !delay.is_zero() {
        timer.wait(delay).unwrap();
    }
    lamp.feed_wanted = true;
    let reduced = composite(&mut lamp, &ctx, &target, 6.0, vec![]);
    assert!(reduced[at(width / 2, height - 1)].saturating_sub(reduced[at(width / 2, 0)]) > 50);
    assert!(packet_pixels(&listener).iter().any(|&byte| byte > 170));
}

#[test]
fn pause_keeps_the_last_composited_pixels_not_an_unpresented_draw() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    let size = [300, 560];
    let target = Target::new(
        &lamp.gpu.device,
        "paused reference",
        size,
        wgpu::TextureUsages::COPY_SRC,
    );
    let original = composite(&mut lamp, &ctx, &target, 0.0, vec![]);
    let original_slot = lamp.composited_art().unwrap();
    let original_clock = lamp.clock;
    let now = Instant::now();
    lamp.last_paint = Some(now - Duration::from_millis(33));
    lamp.last_animation_attempt = lamp.last_paint;
    lamp.next_animation = Some(now);
    // Actual egui producer + GPU submission; deliberately omit the surface
    // paint, as eframe does if there was no drawable swapchain image.
    root_pass(&mut lamp, &ctx, size, 1.0, vec![]);
    assert_ne!(lamp.selected, Some(original_slot));
    assert_eq!(lamp.composited_art(), Some(original_slot));
    assert!(lamp.clock > original_clock);
    assert_eq!(lamp.work.submissions, 2);
    assert_eq!(lamp.work.pacing_observations, 1);
    let before = lamp.work;

    lamp.set_playback(Mode::Paused);
    assert_eq!(lamp.clock, original_clock);
    lamp.settings.follow_time = true;
    lamp.settings.saturation = 1.6;
    for frame in 2..6 {
        assert_eq!(
            composite(&mut lamp, &ctx, &target, f64::from(frame), vec![]),
            original
        );
    }
    assert_eq!(lamp.work, before, "paused root ran lamp GPU or pacing work");
    assert_eq!(lamp.clock, original_clock);
    assert!(lamp.next_animation.is_none() && lamp.last_animation_attempt.is_none());
    let idle = root_pass(&mut lamp, &ctx, size, 7.0, vec![]);
    assert_eq!(
        idle.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );

    let wider = Target::new(
        &lamp.gpu.device,
        "paused resize",
        [440, size[1]],
        wgpu::TextureUsages::COPY_SRC,
    );
    let resized = composite(&mut lamp, &ctx, &wider, 8.0, vec![]);
    assert_eq!(lamp.work, before);
    let width = wider.size[0] as usize;
    let border = (width - size[0] as usize) / 2;
    for (row, expected) in resized
        .chunks_exact(3 * width)
        .zip(original.chunks_exact(3 * size[0] as usize))
    {
        assert!(row[..3 * border].iter().all(|&v| v == 0));
        assert_eq!(&row[3 * border..3 * border + expected.len()], expected);
        assert!(row[3 * border + expected.len()..].iter().all(|&v| v == 0));
    }

    lamp.set_playback(Mode::Running);
    let resumed = composite(&mut lamp, &ctx, &target, 3600.0, vec![]);
    assert_ne!(
        resumed, original,
        "deferred appearance must apply when running"
    );
    assert_eq!(
        lamp.clock, original_clock,
        "first resumed frame may not catch up"
    );
    assert_eq!(lamp.work.submissions, before.submissions + 1);
    assert_eq!(lamp.work.pacing_observations, before.pacing_observations);
    assert!(lamp.next_animation.is_some());
}

#[test]
fn off_blacks_only_the_lamp_and_emits_one_rate_limited_cpu_feed_frame() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener
        .set_read_timeout(Some(Duration::from_millis(400)))
        .unwrap();
    lamp.publisher = Some(feed::Publisher::new(listener.local_addr().unwrap().port()).unwrap());
    lamp.set_feed_enabled(true);
    let size = [240, 360];
    let target = Target::new(
        &lamp.gpu.device,
        "off reference",
        size,
        wgpu::TextureUsages::COPY_SRC,
    );
    let scene = composite(&mut lamp, &ctx, &target, 0.0, vec![]);
    assert!(scene.iter().any(|&v| v != 0));
    let extent = render_size(egui::vec2(size[0] as f32, size[1] as f32), 1.0);
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .any(|&v| v != 0)
    );
    let receive_none = || {
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            listener.recv(&mut [0; 8000]).unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        listener.set_nonblocking(false).unwrap();
    };
    let wait_until_due = |lamp: &Lamp| {
        let timer = crate::test_timer::Timer::new().unwrap();
        let delay = lamp.publisher.as_ref().unwrap().delay();
        if !delay.is_zero() {
            timer.wait(delay).unwrap();
        }
    };
    wait_until_due(&lamp);
    lamp.next_animation = Some(Instant::now());
    root_pass(&mut lamp, &ctx, size, 1.0, vec![]);
    assert!(
        lamp.capture.as_ref().unwrap().readback.pending(),
        "witness the colorful, unaccepted GPU readback"
    );
    lamp.set_playback(Mode::Paused);
    let before = lamp.work;
    assert_eq!(composite(&mut lamp, &ctx, &target, 2.0, vec![]), scene);
    assert!(lamp.capture.is_none());
    assert_eq!(lamp.work, before);
    receive_none();

    // Occupy the existing sender budget independently; the real Off consumer
    // must keep one pending frame rather than bypass the limiter.
    assert!(
        lamp.publisher
            .as_mut()
            .unwrap()
            .publish(&vec![120; 64 * 40 * 3], extent)
            .unwrap()
    );
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .all(|&v| v == 120)
    );
    lamp.set_playback(Mode::Off);
    root_pass(&mut lamp, &ctx, size, 3.0, vec![]);
    assert!(lamp.black_pending);
    receive_none();
    wait_until_due(&lamp);
    let black = composite(&mut lamp, &ctx, &target, 4.0, vec![]);
    assert!(black.iter().all(|&v| v == 0));
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .all(|&v| v == 0)
    );
    for frame in 5..9 {
        lamp.set_playback(Mode::Off); // Idempotent even when the caller retries.
        assert_eq!(
            composite(&mut lamp, &ctx, &target, f64::from(frame), vec![]),
            black
        );
    }
    assert_eq!(lamp.work, before);
    assert!(lamp.capture.is_none() && !lamp.black_pending);
    wait_until_due(&lamp);
    let idle = root_pass(&mut lamp, &ctx, size, 8.5, vec![]);
    assert_eq!(
        idle.viewport_output[&egui::ViewportId::ROOT].repaint_delay,
        Duration::MAX
    );
    assert_eq!(lamp.work, before);
    receive_none();

    lamp.set_feed_enabled(false);
    lamp.set_feed_enabled(true);
    wait_until_due(&lamp);
    assert_eq!(composite(&mut lamp, &ctx, &target, 9.0, vec![]), black);
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .all(|&v| v == 0)
    );
    lamp.set_playback(Mode::Paused);
    assert_eq!(composite(&mut lamp, &ctx, &target, 10.0, vec![]), black);
    assert_eq!(lamp.work, before);
    receive_none();

    wait_until_due(&lamp);
    lamp.set_playback(Mode::Running);
    let resumed = composite(&mut lamp, &ctx, &target, 11.0, vec![]);
    assert_eq!(resumed, scene);
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .any(|&v| v != 0)
    );
}

#[test]
fn rapid_off_then_running_preserves_black_before_resumed_color() {
    let ctx = egui::Context::default();
    let mut lamp = fixture_lamp(&ctx);
    lamp.settings.motion = 0.0;
    let listener = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    lamp.publisher = Some(feed::Publisher::new(listener.local_addr().unwrap().port()).unwrap());
    lamp.set_feed_enabled(true);
    let size = [240, 360];
    let extent = [120, 180];
    let target = Target::new(
        &lamp.gpu.device,
        "rapid playback",
        size,
        wgpu::TextureUsages::COPY_SRC,
    );
    let running = composite(&mut lamp, &ctx, &target, 0.0, vec![]);
    // Commands arrive after the colorful send, before its next send slot.
    assert!(!lamp.publisher.as_ref().unwrap().delay().is_zero());
    for _ in 0..2 {
        lamp.set_playback(Mode::Off);
        lamp.set_playback(Mode::Off);
        lamp.set_playback(Mode::Running);
        lamp.set_playback(Mode::Running);
    }
    let color = packet_pixels_with_extent(&listener, extent);
    assert!(color.iter().any(|&v| v != 0));
    assert!(
        lamp.black_pending,
        "Running must not cancel an accepted Off dispatch"
    );
    lamp.sync_feed().unwrap();
    assert!(
        lamp.capture.is_none(),
        "a new color readback cannot overtake pending black"
    );

    let timer = crate::test_timer::Timer::new().unwrap();
    let wait_for_slot = |lamp: &Lamp| loop {
        let delay = lamp.publisher.as_ref().unwrap().delay();
        if delay.is_zero() {
            break;
        }
        timer.wait(delay).unwrap();
    };
    wait_for_slot(&lamp);
    assert_eq!(composite(&mut lamp, &ctx, &target, 1.0, vec![]), running);
    assert!(
        packet_pixels_with_extent(&listener, extent)
            .iter()
            .all(|&v| v == 0)
    );
    assert!(!lamp.black_pending);
    wait_for_slot(&lamp);
    assert_eq!(composite(&mut lamp, &ctx, &target, 2.0, vec![]), running);
    assert_eq!(
        packet_pixels_with_extent(&listener, extent),
        color,
        "coalesced Off intents are followed by color, not another black packet"
    );
    listener.set_nonblocking(true).unwrap();
    assert_eq!(
        listener.recv(&mut [0; 8000]).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
}

fn root_pass(
    lamp: &mut Lamp,
    ctx: &egui::Context,
    size: [u32; 2],
    time: f64,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size[0] as f32, size[1] as f32),
            )),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| lamp.show(ui, None),
    )
}

fn composite(
    lamp: &mut Lamp,
    ctx: &egui::Context,
    target: &Target,
    time: f64,
    events: Vec<egui::Event>,
) -> Vec<u8> {
    let mut output = root_pass(lamp, ctx, target.size, time, events);
    let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
    if !lamp.controls
        && lamp.playback == Mode::Running
        && lamp.selected.is_some_and(|index| {
            lamp.art[index].frame.as_ref().unwrap().canvas.logical
                == target.size.map(|side| side as f32)
        })
    {
        assert_eq!(jobs.len(), 2, "only artwork and its compositor marker");
        let texture = lamp.preview_frame.as_ref().map_or_else(
            || lamp.art[lamp.selected.unwrap()].texture,
            |frame| frame.texture,
        );
        assert!(matches!(&jobs[0].primitive,
            egui::epaint::Primitive::Mesh(mesh) if mesh.texture_id == texture));
    }
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: target.size,
        pixels_per_point: output.pixels_per_point,
    };
    let Gpu { device, queue, .. } = &lamp.gpu;
    let mut encoder = lamp.gpu.encoder();
    let mut renderer = lamp.render_state.renderer.write();
    for (id, deltas) in &output.textures_delta.set {
        for delta in deltas {
            renderer.update_texture(device, queue, *id, delta);
        }
    }
    let callbacks = renderer.update_buffers(device, queue, &mut encoder, &jobs, &screen);
    {
        let mut pass = encoder
            .begin_render_pass(&wgpu::RenderPassDescriptor {
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                ..Default::default()
            })
            .forget_lifetime();
        renderer.render(&mut pass, &jobs, &screen);
    }
    for id in &output.textures_delta.free {
        renderer.free_texture(id);
    }
    output.textures_delta.clear();
    drop(renderer);
    let mut staging = Readback::new(device, target.size);
    staging.copy(&mut encoder, target);
    let submission = queue.submit(callbacks.into_iter().chain([encoder.finish()]));
    staging.begin();
    let pixels = staging.wait_rgb(device, submission).unwrap();
    lamp.sync_feed().unwrap(); // Drain the real asynchronous window path after GPU completion.
    pixels
}

fn packet_pixels(socket: &UdpSocket) -> Vec<u8> {
    let source = render_size(egui::vec2(SCREEN[0] as f32, SCREEN[1] as f32), 1.0);
    packet_pixels_with_extent(socket, source)
}

fn packet_pixels_with_extent(socket: &UdpSocket, source: [u32; 2]) -> Vec<u8> {
    let mut packet = [0; 8000];
    let n = socket.recv(&mut packet).unwrap();
    assert_eq!(n, 7700);
    assert_eq!(&packet[..4], b"CLF2");
    assert_eq!(
        u32::from_le_bytes(packet[12..16].try_into().unwrap()),
        source[0]
    );
    assert_eq!(
        u32::from_le_bytes(packet[16..20].try_into().unwrap()),
        source[1]
    );
    packet[20..n].to_vec()
}

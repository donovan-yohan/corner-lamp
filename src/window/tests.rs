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

#[test]
fn native_controls_change_presentation_without_changing_the_live_feed() {
    let ctx = egui::Context::default();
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
    let mut lamp = Lamp::new(state, &ctx, Launch::default()).unwrap();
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
    assert_eq!(lamp.base.target.size, [256, 960]);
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

fn composite(
    lamp: &mut Lamp,
    ctx: &egui::Context,
    target: &Target,
    time: f64,
    events: Vec<egui::Event>,
) -> Vec<u8> {
    let rect = egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(SCREEN[0] as f32, SCREEN[1] as f32),
    );
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(rect),
            time: Some(time),
            events,
            ..Default::default()
        },
        |ui| lamp.show(ui, None),
    );
    let jobs = ctx.tessellate(output.shapes, output.pixels_per_point);
    if !lamp.controls {
        assert_eq!(jobs.len(), 1, "only the artwork should be painted at idle");
        assert!(matches!(&jobs[0].primitive,
            egui::epaint::Primitive::Mesh(mesh) if mesh.texture_id == lamp.artwork));
    }
    let screen = egui_wgpu::ScreenDescriptor {
        size_in_pixels: SCREEN,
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
    let mut staging = Readback::new(device, SCREEN);
    staging.copy(&mut encoder, target);
    let submission = queue.submit(callbacks.into_iter().chain([encoder.finish()]));
    staging.begin();
    let pixels = staging.wait_rgb(device, submission).unwrap();
    lamp.sync_feed().unwrap(); // Drain the real asynchronous window path after GPU completion.
    pixels
}

fn packet_pixels(socket: &UdpSocket) -> Vec<u8> {
    let mut packet = [0; 8000];
    let n = socket.recv(&mut packet).unwrap();
    assert_eq!(n, 7700);
    assert_eq!(&packet[..4], b"CLF2");
    let source = render_size(egui::vec2(SCREEN[0] as f32, SCREEN[1] as f32), 1.0);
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

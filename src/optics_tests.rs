use crate::{
    flow::Flow,
    gpu::{Gpu, Readback, instance},
    scene::{Canvas, DEFAULT_GLOW, DEFAULT_INTENSITY, PRESETS, Uniforms, colors},
};

const SIZE: [u32; 2] = [320, 640];
const CENTER_Y: f32 = 1.10;

#[test]
fn saturation_adds_chroma_without_raising_luma_or_clipping() {
    use crate::scene::{MAX_SATURATION, solar_palette};

    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let day = crate::solar::SolarDay::FIXED_LOCAL;
    let (solar, intensity) = solar_palette(day, day.set, DEFAULT_INTENSITY);
    for (name, palette, intensity) in [
        ("amber", colors(PRESETS[0].colors), DEFAULT_INTENSITY),
        ("sunset", solar, intensity),
    ] {
        let frame = Uniforms::new(
            Canvas::new(SIZE, [682.0, 2560.0]),
            28.0,
            palette,
            intensity,
            DEFAULT_GLOW,
        );
        let base = render(&gpu, &frame, &format!("saturation-{name}-base"));
        let rich = render(
            &gpu,
            &frame.with_saturation(MAX_SATURATION),
            &format!("saturation-{name}-rich"),
        );
        let luma = |p: &[u8; 3]| {
            0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2])
        };
        let spread = |p: &[u8; 3]| u64::from(p.iter().max().unwrap() - p.iter().min().unwrap());
        let (mut before, mut after, mut max_luma_error) = (0, 0, 0.0_f32);
        for (a, b) in base.as_chunks::<3>().0.iter().zip(rich.as_chunks::<3>().0) {
            max_luma_error = max_luma_error.max((luma(a) - luma(b)).abs());
            assert!(a.iter().zip(b).all(|(&a, &b)| b != 255 || a == 255));
            before += spread(a);
            after += spread(b);
        }
        eprintln!(
            "{name}: chroma ratio {:.2}, max luma delta {max_luma_error:.3}/255",
            after as f64 / before as f64
        );
        assert!(after * 100 > before * 115 && max_luma_error <= 1.01);
    }
}

fn fixture() -> Uniforms {
    let mut frame = Uniforms::new(
        Canvas::new(SIZE, SIZE.map(|n| n as f32)),
        8.0,
        colors(PRESETS[0].colors),
        DEFAULT_INTENSITY,
        DEFAULT_GLOW,
    );
    // Keep the production floor and optics, without unrelated emitters.
    frame.currents.fill(Flow::default());
    frame.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
    frame
}

#[test]
fn moving_neck_glow_follows_the_spread_on_both_sides_of_the_cut() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    for solar in [false, true] {
        let mut empty = fixture();
        if solar {
            empty = empty.with_solar_glass();
        }
        empty.optics[0] = 2.75;
        for (slot, direction) in [
            (6, 0.0),
            (7, 0.0),
            (6, 2.0),
            (7, -2.0),
            (10, -2.0),
            (11, 2.0),
        ] {
            let mut frame = empty;
            frame.currents[slot] = Flow {
                bounds: [0.0, CENTER_Y, 0.08, 0.24],
                contour: [0.0, direction, 0.04, 0.0],
            };
            let tight = render(&gpu, &frame.with_glow_spread(1.0), "");
            let wide = render(&gpu, &frame.with_glow_spread(2.15), "");
            // Open glass beside the working cross-section, not the wax itself.
            let lift = (30..=40)
                .map(|x| luma_at(&wide, x, 0) - luma_at(&tight, x, 0))
                .sum::<f32>()
                / 11.0;
            eprintln!("solar {solar}, slot {slot}, direction {direction}, spread lift {lift}");
            assert!(
                lift > 1.0,
                "neck does not respond to the shared spread control"
            );
        }
    }
}

#[test]
fn both_reservoirs_keep_their_light_through_the_rendered_cut() {
    use crate::{flow::SOURCE_HALF_START, scene::SolarLook};
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let (palette, intensity) = SolarLook {
        colors: [0x299fff, 0x2c7dff, 0x4335d9, 0x574484],
        brightness: 0.64,
    }
    .project(0.64);
    let canvas = Canvas::new([341, 1280], [682.0, 2560.0]);
    let make = |tick: f64| {
        Uniforms::new(canvas, tick / 120.0, palette, intensity, 2.75)
            .with_solar_glass()
            .with_glow_spread(2.15)
    };
    for (end, cut) in [(0, 533.0), (1, 5653.0)] {
        let before = make(cut - 0.02);
        let after = make(cut + 0.02);
        assert_eq!(before.currents[SOURCE_HALF_START + end].bounds[2], 0.0);
        assert!(after.currents[SOURCE_HALF_START + end].bounds[2] > 0.0);
        let frames = [before, after].map(|scene| {
            let lit = render(&gpu, &scene, "");
            let mut off = scene;
            off.optics[0] = 0.0;
            let unlit = render(&gpu, &off, "");
            (lit, unlit)
        });
        // Exclude moving silhouettes: require visibly illuminated liquid on
        // both frames. Average over small patches to reject single-pixel AA.
        let lift = |frame: &(Vec<u8>, Vec<u8>), k: usize| {
            [0.213, 0.715, 0.072]
                .iter()
                .enumerate()
                .map(|(c, w)| w * (f32::from(frame.0[k + c]) - f32::from(frame.1[k + c])))
                .sum::<f32>()
        };
        let mut peak = 0.0_f32;
        let mut worst = (0, 0, 0.0);
        let mut count = 0;
        for y in ((if end == 0 { 640 } else { 0 })..(if end == 0 { 1277 } else { 637 })).step_by(3)
        {
            for x in (0..338).step_by(3) {
                let mut change = 0.0;
                let mut glass = true;
                for dy in 0..3 {
                    for dx in 0..3 {
                        let k = 3 * ((y + dy) * 341 + x + dx);
                        let [a, b] = frames.each_ref().map(|f| lift(f, k));
                        glass &= a.min(b) > 3.0
                            && (0..3).all(|c| frames[0].1[k + c].abs_diff(frames[1].1[k + c]) <= 2);
                        change += b - a;
                    }
                }
                if glass {
                    count += 1;
                    if change.abs() / 9.0 > peak {
                        peak = change.abs() / 9.0;
                        worst = (x, y, change / 9.0);
                    }
                }
            }
        }
        eprintln!(
            "end {end}, split tick {cut}, lit glass patches {count}, peak luma jump {peak:.2} at {worst:?}"
        );
        assert!(
            count > 100 && peak < 10.0,
            "abrupt change in the open glass at the cut"
        );
        if std::env::var_os("CORNER_LAMP_TEST_EVIDENCE").is_some() {
            for frame in 0..36 {
                render(
                    &gpu,
                    &make(cut - 51.0 + f64::from(frame) * 3.0),
                    &format!("break-{end}-{frame:02}"),
                );
            }
        }
    }
}

#[test]
fn recoiling_blob_glow_fades_across_the_open_glass() {
    use crate::scene::SolarLook;
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let (palette, intensity) = SolarLook {
        colors: [0x299fff, 0x2c7dff, 0x4335d9, 0x574484],
        brightness: 0.64,
    }
    .project(0.64);
    let frame = Uniforms::new(
        Canvas::new([341, 1280], [682.0, 2560.0]),
        5665.0 / 120.0,
        palette,
        intensity,
        2.75,
    )
    .with_solar_glass()
    .with_glow_spread(2.15);
    let lit = render(&gpu, &frame, "recoil-edge");
    let mut without = frame;
    without.currents[3].bounds[2] = 0.0;
    let control = render(&gpu, &without, "");
    // Isolate this blob's blue light in the open glass above its recoiling tip.
    // Average across the scanline so dithering is not measured as a hard edge.
    let row = |y: usize| {
        (20..320)
            .map(|x| {
                let k = 3 * (341 * y + x) + 2;
                f32::from(lit[k]) - f32::from(control[k])
            })
            .sum::<f32>()
            / 300.0
    };
    let peak = (261..300)
        .map(|y| (row(y) - row(y - 1)).abs())
        .fold(0.0, f32::max);
    eprintln!(
        "recoil halo: peak row step {peak:.2}, light above old edge {:.2}",
        row(276)
    );
    assert!(
        peak < 1.0 && row(276) > 2.0,
        "clipped or missing recoil halo"
    );
}

fn isolated_piece(frame: &mut Uniforms, slot: usize, x: f32) {
    frame.currents[slot].bounds = [x, CENTER_Y, 0.10, 0.115];
}

fn render(gpu: &Gpu, frame: &Uniforms, name: &str) -> Vec<u8> {
    let size = [frame.viewport[0] as u32, frame.viewport[1] as u32];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut encoder = gpu.encoder();
    gpu.draw_lamp(&mut encoder, &base, frame);
    readback.copy(&mut encoder, &base.target);
    let submission = gpu.queue.submit([encoder.finish()]);
    readback.begin();
    let rgb = readback.wait_rgb(&gpu.device, submission).unwrap();
    if !name.is_empty()
        && let Some(dir) = std::env::var_os("CORNER_LAMP_TEST_EVIDENCE")
    {
        let path = std::path::Path::new(&dir).join(format!("{name}.png"));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        let mut output = png::Encoder::new(std::io::BufWriter::new(file), size[0], size[1]);
        output.set_color(png::ColorType::Rgb);
        output.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut png = output.write_header().unwrap();
        png.write_image_data(&rgb).unwrap();
        png.finish().unwrap();
    }
    rgb
}

fn luma_at(rgb: &[u8], dx: i32, dy: i32) -> f32 {
    let x = SIZE[0] as i32 / 2 + dx;
    let y = SIZE[1] as i32 - (CENTER_Y * SIZE[0] as f32).round() as i32 + dy;
    let i = ((y * SIZE[0] as i32 + x) * 3) as usize;
    0.213 * f32::from(rgb[i]) + 0.715 * f32::from(rgb[i + 1]) + 0.072 * f32::from(rgb[i + 2])
}

fn pool(rgb: &[u8]) -> f32 {
    let luma: f32 = (-6..=6)
        .flat_map(|y| (-6..=6).map(move |x| luma_at(rgb, x, y)))
        .sum();
    luma / 169.0
}

#[test]
fn higher_glow_lights_the_glass_without_bleaching_wax() {
    use crate::scene::{MAX_GLOW, REFERENCE_SIZE, WINDOWS_DEFAULT_GLOW, solar_palette};

    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let day = crate::solar::SolarDay::FIXED_LOCAL;
    let (sunset, solar_intensity) = solar_palette(day, day.set, DEFAULT_INTENSITY);
    for (name, palette, intensity, solar) in [
        ("amber", colors(PRESETS[0].colors), DEFAULT_INTENSITY, false),
        ("sunset", sunset, solar_intensity, true),
    ] {
        let mut frame = fixture();
        frame.colors = palette;
        frame.viewport[3] = intensity;
        let mut portrait = Uniforms::new(
            Canvas::new(REFERENCE_SIZE, [682.0, 2560.0]),
            28.0,
            palette,
            intensity,
            1.5,
        );
        if solar {
            frame = frame.with_solar_glass();
            portrait = portrait.with_solar_glass();
        }
        isolated_piece(&mut frame, 2, 0.0);
        let [old, default, max] = [
            ("old", 1.5),
            ("default", WINDOWS_DEFAULT_GLOW),
            ("max", MAX_GLOW),
        ]
        .map(|(step, glow)| {
            frame.optics[0] = glow;
            if std::env::var_os("CORNER_LAMP_TEST_EVIDENCE").is_some() {
                portrait.optics[0] = glow;
                render(&gpu, &portrait, &format!("glow-{name}-{step}"));
            }
            render(&gpu, &frame, "")
        });
        let sample = |rgb: &[u8]| {
            (-5..=5)
                .flat_map(|y| (41..=51).map(move |x| luma_at(rgb, x, y)))
                .sum::<f32>()
                / 121.0
        };
        let [old_halo, default_halo, max_halo] = [&old, &default, &max].map(|p| sample(p));
        eprintln!(
            "{name} halo luma (8-bit): old max {old_halo:.2}, Windows default {default_halo:.2}, new max {max_halo:.2}",
        );
        assert!(default_halo > old_halo + 3.0 && max_halo > default_halo + 3.0);
        assert_eq!(luma_at(&old, 0, 0), luma_at(&max, 0, 0));
    }
}

#[test]
fn glow_spread_reaches_open_glass_without_a_dark_moat() {
    use crate::scene::{
        DEFAULT_GLOW_SPREAD, MAX_GLOW_SPREAD, MIN_GLOW_SPREAD, REFERENCE_SIZE,
        WINDOWS_DEFAULT_GLOW, solar_palette,
    };

    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let day = crate::solar::SolarDay::FIXED_LOCAL;
    let (sunset, sunset_intensity) = solar_palette(day, day.set, DEFAULT_INTENSITY);
    let (night, night_intensity) = solar_palette(day, 0.0, DEFAULT_INTENSITY);
    for (name, palette, intensity, solar) in [
        ("amber", colors(PRESETS[0].colors), DEFAULT_INTENSITY, false),
        ("sunset", sunset, sunset_intensity, true),
        ("night", night, night_intensity, true),
    ] {
        let mut fixture = fixture();
        fixture.colors = palette;
        fixture.viewport[3] = intensity;
        fixture.optics[0] = WINDOWS_DEFAULT_GLOW;
        if solar {
            fixture = fixture.with_solar_glass();
        }
        let mut body = fixture;
        body.currents[2].bounds = [0.0, CENTER_Y, 0.25, 0.25];
        let [tight, wide, max] = [MIN_GLOW_SPREAD, DEFAULT_GLOW_SPREAD, MAX_GLOW_SPREAD]
            .map(|spread| render(&gpu, &body.with_glow_spread(spread), ""));
        let far = |rgb: &[u8]| {
            (301..=313)
                .flat_map(|y| (-6..=6).map(move |x| luma_at(rgb, x, y)))
                .sum::<f32>()
                / 169.0
        };
        let [a, b, c] = [&tight, &wide, &max].map(|pixels| far(pixels));
        eprintln!("{name} outer glass (8-bit luma): tight {a:.2}, default {b:.2}, max {c:.2}");
        assert!(b > a + 3.5 && c > b + 1.25);
        assert_eq!(luma_at(&tight, 0, 0), luma_at(&max, 0, 0));
        // Subtract the same glass in a no-body control before comparing the
        // exterior profile. The broad light must not detach into a ring.
        let glass = render(&gpu, &fixture, "");
        for pixels in [&wide, &max] {
            let profile = [92, 104, 116, 128, 140, 152].map(|dx| {
                (-3..=3)
                    .map(|dy| luma_at(pixels, dx, dy) - luma_at(&glass, dx, dy))
                    .sum::<f32>()
                    / 7.0
            });
            eprintln!("{name} contour-to-glass profile: {profile:?}");
            assert!(profile.windows(2).all(|p| p[1] <= p[0] + 1.0));
            assert!(
                profile[5] < profile[2] * 0.88,
                "the middle of the bloom must visibly fall off, not plateau"
            );
        }
        // Isolate the two source slots. A bare rim must emit into the tank
        // without borrowing energy from an ordinary parcel or a neck.
        for end in [0, 1] {
            let mut pool = fixture;
            let center = [-0.07, 2.07][end];
            pool.currents[end].bounds = [0.0, center, 0.54, 0.27];
            let old = render(&gpu, &pool, "");
            let new = render(&gpu, &pool.with_glow_spread(DEFAULT_GLOW_SPREAD), "");
            let lift = |reference: &[u8], y: i32| {
                (-6..=6)
                    .map(|dx| luma_at(&new, dx, y) - luma_at(reference, dx, y))
                    .sum::<f32>()
                    / 13.0
            };
            // Probe outside the heater's highlight shoulder and past the
            // normal tight halo's footprint, on both sides of the tank.
            let (near, far) = [(144, -48), (-80, 112)][end];
            let a = lift(&glass, near);
            let b = lift(&glass, far);
            let extra = lift(&old, far);
            eprintln!(
                "{name} reservoir {end}: near {a:.2}, far {b:.2}, far above tight {extra:.2}"
            );
            assert!(
                a > b + 3.0 && extra > 3.0,
                "the reservoir must light adjacent glass and fade into the tank"
            );
        }
        assert_eq!(
            glass,
            render(&gpu, &fixture.with_glow_spread(MAX_GLOW_SPREAD), "")
        );
        body.optics[0] = 0.0;
        assert_eq!(
            render(&gpu, &body, ""),
            render(&gpu, &body.with_glow_spread(MAX_GLOW_SPREAD), "")
        );

        if solar && std::env::var_os("CORNER_LAMP_TEST_EVIDENCE").is_some() {
            let portrait = Uniforms::new(
                Canvas::new(REFERENCE_SIZE, [682.0, 2560.0]),
                28.0,
                palette,
                intensity,
                WINDOWS_DEFAULT_GLOW,
            )
            .with_solar_glass();
            for (label, spread) in [
                ("tight", MIN_GLOW_SPREAD),
                ("default", DEFAULT_GLOW_SPREAD),
                ("max", MAX_GLOW_SPREAD),
            ] {
                render(
                    &gpu,
                    &portrait.with_glow_spread(spread),
                    &format!("spread-{name}-{label}"),
                );
            }
        }
    }
}

#[test]
fn night_broad_wax_glow_falls_away_without_a_close_rim() {
    use crate::scene::{DEFAULT_GLOW_SPREAD, MAX_GLOW_SPREAD, MIN_GLOW_SPREAD, SolarLook};

    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let [w, h] = [682, 2560];
    let (palette, intensity) = SolarLook {
        colors: [0x299fff, 0x2c7dff, 0x4335d9, 0x574484],
        brightness: 0.64,
    }
    .project(0.64);
    let night = |time| {
        Uniforms::new(
            Canvas::new([w, h], [682.0, 2560.0]),
            time,
            palette,
            intensity,
            2.75,
        )
        .with_solar_glass()
        .with_glow_spread(2.15)
    };
    if std::env::var_os("CORNER_LAMP_TEST_EVIDENCE").is_some() {
        for time in [13, 28, 43, 59] {
            render(
                &gpu,
                &night(f64::from(time)),
                &format!("custom-night-motion-{time}"),
            );
        }
    }

    let mut empty = night(28.0);
    empty.currents.fill(Flow::default());
    empty.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
    let glass = render(&gpu, &empty, "custom-night-empty");
    let pixel = |rgb: &[u8], x: i32, y: i32| {
        let i = (y as usize * w as usize + x as usize) * 3;
        [rgb[i], rgb[i + 1], rgb[i + 2]]
    };
    let x = w as i32 / 2;
    let y = h as i32 / 2;
    for (slot, name, bounds, edge, direction, center) in [
        (
            2,
            "body",
            [0.0, 4.0, 0.25, 0.25],
            [x + 80, y],
            [1, 0],
            [x, y],
        ),
        (
            0,
            "base",
            [0.0, -0.035, 0.60, 0.285],
            [x, h as i32 - 80],
            [0, -1],
            [x, h as i32 - 16],
        ),
        (
            1,
            "crown",
            [0.0, 8.035, 0.60, 0.285],
            [x, 80],
            [0, 1],
            [x, 16],
        ),
    ] {
        let mut wax = empty;
        wax.currents[slot].bounds = bounds;
        wax.optics[0] = 0.0;
        let unlit = render(&gpu, &wax, &format!("custom-night-{name}-unlit"));
        wax.optics[0] = 2.75;
        let mut profiles = Vec::new();
        for (label, spread) in [
            ("tight", MIN_GLOW_SPREAD),
            ("saved", 2.15),
            ("default", DEFAULT_GLOW_SPREAD),
            ("wide", MAX_GLOW_SPREAD),
        ] {
            let lit = render(
                &gpu,
                &wax.with_glow_spread(spread),
                &format!("custom-night-{name}-{label}"),
            );
            assert_eq!(
                pixel(&unlit, center[0], center[1]),
                pixel(&lit, center[0], center[1])
            );
            let lift = [8, 28, 52, 96, 180, 244].map(|gap| {
                (-5..=5)
                    .map(|u| {
                        let px = edge[0] + direction[0] * gap + direction[1] * u;
                        let py = edge[1] + direction[1] * gap + direction[0] * u;
                        let a = pixel(&lit, px, py);
                        let b = pixel(&glass, px, py);
                        [0.213, 0.715, 0.072]
                            .iter()
                            .enumerate()
                            .map(|(i, k)| k * (f32::from(a[i]) - f32::from(b[i])))
                            .sum::<f32>()
                    })
                    .sum::<f32>()
                    / 11.0
            });
            eprintln!(
                "{:?} custom Night {name} {label}: {lift:?}",
                gpu.info.backend
            );
            profiles.push(lift);
        }
        for lift in &profiles {
            assert!(
                lift[0] - lift[1] < 9.0,
                "{name}: steep close-contour band: {lift:?}"
            );
            assert!(
                lift.windows(2).all(|p| p[1] <= p[0] + 1.0),
                "{name}: detached halo: {lift:?}"
            );
        }
        let [tight, saved, default, wide] = profiles.try_into().unwrap();
        assert!(
            saved[0] > saved[3] + 4.0 && saved[3] > saved[5] + 3.0 && saved[5] > 2.0,
            "{name}: the haze must fall off and retain a far tail: {saved:?}"
        );
        assert!(
            saved[5] > tight[5] + 2.0 && wide[5] > default[5] + 1.0,
            "{name}: reach control no longer extends the haze"
        );
    }
}

#[test]
fn two_wax_emitters_add_light_in_the_open_gap() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let empty = fixture();
    let mut left = empty;
    isolated_piece(&mut left, 2, -0.24);
    let mut right = empty;
    isolated_piece(&mut right, 3, 0.24);
    let mut both = left;
    isolated_piece(&mut both, 3, 0.24);
    let mut closer = empty;
    isolated_piece(&mut closer, 2, -0.19);
    isolated_piece(&mut closer, 3, 0.19);

    let dark = pool(&render(&gpu, &empty, "wax-empty"));
    let lone_left = pool(&render(&gpu, &left, "wax-left"));
    let lone_right = pool(&render(&gpu, &right, "wax-right"));
    let pair = pool(&render(&gpu, &both, "wax-both"));
    let approach = pool(&render(&gpu, &closer, "wax-closer"));
    let mut glow_off = both;
    glow_off.optics[0] = 0.0;
    let no_glow = pool(&render(&gpu, &glow_off, "wax-glow-off"));
    let independent = lone_left.min(lone_right) - dark;
    let overlap = pair - lone_left.max(lone_right);
    eprintln!(
        "{:?} open-gap luma (8-bit): empty {dark:.2}, left {lone_left:.2}, right {lone_right:.2}, pair {pair:.2}, closer {approach:.2}, pair glow-off {no_glow:.2}",
        gpu.info.backend
    );
    assert!(
        independent >= 2.0,
        "both individual glow sources should be visible in the gap"
    );
    assert!(
        overlap >= 1.5 && overlap >= independent * 0.35,
        "the second source should add light, not be replaced by the brightest source: contribution {overlap:.2} of {independent:.2}"
    );
    assert!(
        approach > pair + 1.0 && approach < 210.0,
        "closer halos should brighten the still-open gap without clipping"
    );
    assert!(
        (no_glow - dark).abs() < 1.0,
        "the extra light is glow, not an enlarged wax silhouette"
    );
}

#[test]
fn a_round_wax_drop_scatters_without_an_axis_aligned_smear() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let mut empty = fixture();
    // Hold emission and glass tint fixed across height to isolate the halo
    // rather than measuring the normal temperature gradient in the tank.
    empty.colors = colors([0xf16a36, 0xf16a36, 0xf16a36, 0x441d32]);
    let mut drop = empty;
    isolated_piece(&mut drop, 2, 0.0);
    drop.currents[2].bounds[3] = 0.10;
    let background = render(&gpu, &empty, "round-halo-empty");
    let frame = render(&gpu, &drop, "round-halo-drop");
    let at = |dx, dy| {
        (-3..=3)
            .flat_map(|y| (-3..=3).map(move |x| (x + dx, y + dy)))
            .map(|(x, y)| luma_at(&frame, x, y) - luma_at(&background, x, y))
            .sum::<f32>()
            / 49.0
    };
    // Compare patches at the same distance from a 32-pixel radius drop.
    let axes = [at(78, 0), at(-78, 0), at(0, 78), at(0, -78)];
    let horizontal = (axes[0] + axes[1]) * 0.5;
    let vertical = (axes[2] + axes[3]) * 0.5;
    eprintln!("round drop open-liquid halo lift by axis (8-bit): {axes:?}");
    assert!(
        horizontal.min(vertical) >= 1.0,
        "a broad, visible halo must reach around the round drop"
    );
    assert!(
        (0.74..=1.35).contains(&(horizontal / vertical)),
        "a round drop should not cast an intense smear along only one screen axis"
    );
}

fn contrast_profile(rgb: &[u8], background: &[u8]) -> (Vec<f32>, f32) {
    let mut response: Vec<_> = (-17..=17)
        .flat_map(|y| (-17..=17).map(move |x| luma_at(rgb, x, y) - luma_at(background, x, y)))
        .collect();
    let peak = response.iter().map(|value| value.abs()).fold(0.0, f32::max);
    assert!(
        peak >= 2.5,
        "the bubble should be distinguishable from empty liquid"
    );
    for value in &mut response {
        *value /= peak;
    }
    (response, peak)
}

#[test]
fn equal_sized_air_bubbles_have_distinct_optical_signatures() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let empty = fixture();
    let background = render(&gpu, &empty, "air-empty");
    let variants = [
        (2, "air-pin"),
        (9, "air-pearl"),
        (17, "air-glint"),
        (24, "air-lens"),
    ];
    let profiles = variants.map(|(slot, name)| {
        let mut frame = empty;
        // Same center, radius, and shear: size, trajectory, and absolute
        // brightness can't rescue identical optical profiles.
        frame.bubbles[slot] = [0.0, CENTER_Y, 0.045, 0.0];
        contrast_profile(&render(&gpu, &frame, name), &background)
    });
    for (a, b) in [(0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3)] {
        let (left, left_peak) = &profiles[a];
        let (right, right_peak) = &profiles[b];
        let difference = left
            .iter()
            .zip(right)
            .map(|(x, y)| (x - y).abs())
            .sum::<f32>()
            / left.len() as f32;
        let (a, b) = (variants[a].1, variants[b].1);
        eprintln!(
            "{a} vs {b}: normalized difference {difference:.3}, peaks {left_peak:.2}/{right_peak:.2}"
        );
        assert!(
            difference >= 0.035,
            "{a} and {b} still look like the same bubble profile"
        );
    }
}

#[test]
fn a_large_air_lens_has_visible_arcs_but_does_not_paint_over_wax() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let empty = fixture();
    let mut air = empty;
    air.bubbles[24] = [0.0, CENTER_Y, 0.035, 0.0];
    let clear = render(&gpu, &empty, "air-lens-clear");
    let lens = render(&gpu, &air, "air-lens-open");
    let delta = |dx, dy| luma_at(&lens, dx, dy) - luma_at(&clear, dx, dy);
    let bright = (-14..=14)
        .flat_map(|y| (-14..=14).map(move |x| delta(x, y)))
        .fold(0.0_f32, f32::max);
    assert!(
        bright >= 23.0 && delta(0, 0) < -1.0,
        "lens arc lift {bright}, core {}",
        delta(0, 0)
    );
    let mut wax = empty;
    isolated_piece(&mut wax, 2, 0.0);
    let wax_only = render(&gpu, &wax, "air-lens-wax-only");
    wax.bubbles = air.bubbles;
    let occluded = render(&gpu, &wax, "air-lens-hidden");
    assert!(
        wax_only == occluded,
        "background lens leaked through an opaque wax body"
    );
}

#[test]
fn a_subpixel_bubble_keeps_its_light_between_raster_samples() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let empty = fixture();
    let background = render(&gpu, &empty, "air-phase-empty");
    let density = SIZE[0] as f32;
    let anchor_y = (CENTER_Y * density).floor() + 0.5;
    let mut extremes = [f32::INFINITY, 0.0_f32];
    for (i, [x, y]) in [[0.5, 0.0], [0.75, 0.25], [1.0, 0.0], [0.5, 0.5], [1.0, 0.5]]
        .into_iter()
        .enumerate()
    {
        let mut frame = empty;
        frame.bubbles[2] = [x / density, (anchor_y + y) / density, 0.48 / density, 0.0];
        let image = render(&gpu, &frame, &format!("air-phase-{i}"));
        let integrated: f32 = (-4..=4)
            .flat_map(|dy| (-4..=4).map(move |dx| (dx, dy)))
            .map(|(dx, dy)| (luma_at(&image, dx, dy) - luma_at(&background, dx, dy)).max(0.0))
            .sum();
        extremes[0] = extremes[0].min(integrated);
        extremes[1] = extremes[1].max(integrated);
    }
    eprintln!("subpixel highlight, corner-to-center integrated range: {extremes:?}");
    assert!(
        extremes[1] >= 2.0 && extremes[0] >= 0.75 * extremes[1],
        "the tiny bubble shouldn't brighten and disappear as it crosses pixel boundaries"
    );
}

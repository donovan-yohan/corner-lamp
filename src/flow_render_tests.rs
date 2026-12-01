// Production-render checks for the two-dimensional liquid and its optical support.
use crate::{
    flow::{Flow, SATELLITE_START, SOURCE_HALF_START, TETHER_START},
    gpu::{Base, Gpu, Readback, instance},
    scene::{Canvas, DEFAULT_INTENSITY, PRESETS, Uniforms, colors},
};

fn pixels(gpu: &Gpu, base: &Base, readback: &mut Readback, uniforms: &Uniforms) -> Vec<u8> {
    let mut encoder = gpu.encoder();
    gpu.draw_lamp(&mut encoder, base, uniforms);
    readback.copy(&mut encoder, &base.target);
    let submission = gpu.queue.submit([encoder.finish()]);
    readback.begin();
    readback.wait_rgb(&gpu.device, submission).unwrap()
}

#[test]
fn visible_wax_connects_pinches_off_passes_and_rejoins() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let [w, h] = size.map(|n| n as usize);
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let canvas = Canvas::new(size, [682.0, 2560.0]);
    // Indices 0, 1 are the reservoirs; 2, 3 are the rising and falling bulbs.
    for (time, a, b, connected) in [
        (4.4, 2, 0, true),   // attached growing lobe
        (5.3, 2, 0, false),  // detached, both components still present
        (6.7, 3, 1, true),   // crown folds downward before release
        (10.8, 2, 3, true),  // the counterflows press into a soft bridge
        (15.0, 2, 3, false), // separate on the other side of the encounter
        (16.9, 2, 1, true),  // rising wax has joined the receiving crown
        (19.3, 3, 0, true),  // returning wax has joined the base
        (43.0, 3, 1, true),  // high adhesion: the long crown draw is still attached
        (47.9, 3, 1, false), // cohesion releases, with both wax masses still present
        (52.7, 2, 0, true),  // another draw from the lower pool
        (56.5, 2, 0, false), // the lower tether has let go
    ] {
        let scene = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        let samples = pixels(&gpu, &base, &mut readback, &scene);
        let at = |slot: usize| match slot {
            0 => (h - 2) * w + w / 2,
            1 => w + w / 2,
            _ => {
                let [x, y, _, _] = scene.currents[slot].bounds;
                let x = (w as f32 * 0.5 + 160.0 * x) as usize;
                let y = (h as f32 - 160.0 * y) as usize;
                y * w + x
            }
        };
        let (start, end) = (at(a), at(b));
        let mut unseen: Vec<_> = samples
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p[0] >= 171)
            .collect();
        assert!(
            unseen[start] && unseen[end],
            "missing core at {time}s: {a}, {b}"
        );
        unseen[start] = false;
        let mut pending = vec![start];
        while let Some(j) = pending.pop() {
            let (x, y) = (j % w, j / w);
            for neighbor in [
                (x > 0).then(|| j - 1),
                (x + 1 < w).then(|| j + 1),
                (y > 0).then(|| j - w),
                (y + 1 < h).then(|| j + w),
            ]
            .into_iter()
            .flatten()
            {
                if std::mem::replace(&mut unseen[neighbor], false) {
                    pending.push(neighbor);
                }
            }
        }
        assert_eq!(
            !unseen[end], connected,
            "unexpected painted connection at {time}s: {a}, {b}"
        );
    }
}

#[derive(Debug)]
struct Fill {
    core: f32,
    populated_bands: usize,
    longest_gap: f32,
}

fn component_widths(
    rgb: &[u8],
    [width, height]: [u32; 2],
    seeds: impl Iterator<Item = usize>,
) -> Vec<usize> {
    let [w, h] = [width as usize, height as usize];
    let mut unseen: Vec<_> = rgb.as_chunks::<3>().0.iter().map(|p| p[0] >= 171).collect();
    let mut pending = seeds
        .filter(|&j| std::mem::replace(&mut unseen[j], false))
        .collect::<Vec<_>>();
    let mut widths = vec![0; h];
    while let Some(j) = pending.pop() {
        let (x, y) = (j % w, j / w);
        widths[y] += 1;
        for next in [
            (x > 0).then(|| j - 1),
            (x + 1 < w).then(|| j + 1),
            (y > 0).then(|| j - w),
            (y + 1 < h).then(|| j + w),
        ]
        .into_iter()
        .flatten()
        {
            if std::mem::replace(&mut unseen[next], false) {
                pending.push(next);
            }
        }
    }
    widths
}

fn end_widths(rgb: &[u8], size: [u32; 2]) -> [Vec<usize>; 2] {
    let [w, h] = size.map(|n| n as usize);
    [false, true].map(|from_bottom| {
        let row = if from_bottom { (h - 1) * w } else { 0 };
        let mut widths = component_widths(rgb, size, row..row + w);
        if from_bottom {
            widths.reverse();
        }
        widths
    })
}

fn end_reach(rgb: &[u8], size: [u32; 2]) -> [usize; 2] {
    end_widths(rgb, size).map(|widths| {
        widths
            .iter()
            .rposition(|&width| width >= size[0] as usize / 12)
            .unwrap_or(0)
    })
}

#[test]
fn narrow_idle_pools_leave_room_for_recurring_long_strands() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [170, 640];
    let canvas = Canvas::new(size, [682.0, 2560.0]);
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut render = |time: f64| {
        let mut scene = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        scene.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
        end_reach(&pixels(&gpu, &base, &mut readback, &scene), size)
    };
    let idle = render(0.0);
    // Exclude cold start and require many complete cycles at a fixed cadence.
    let (mut total, mut extended, mut streak, mut longest) = (0, 0, 0, 0);
    let mut by_end = [0, 0];
    for tick in 16..240 {
        let reach = render(f64::from(tick) * 0.5);
        let long = reach.map(|end| end >= size[1] as usize * 11 / 100);
        extended += usize::from(
            reach
                .into_iter()
                .any(|end| end >= size[1] as usize * 15 / 100),
        );
        for (count, active) in by_end.iter_mut().zip(long) {
            *count += usize::from(active);
        }
        if long.contains(&true) {
            total += 1;
            streak = 0;
        } else {
            streak += 1;
            longest = longest.max(streak);
        }
    }
    eprintln!(
        "idle rims {idle:?}/640 px; an attached form in {total}/224, a deeper draw in {extended}/224, by end {by_end:?}, longest gap {longest} half-second samples"
    );
    assert!(
        idle.into_iter().all(|end| (13..=45).contains(&end)),
        "idle pools should be narrow visible rims, got {idle:?}"
    );
    assert!(
        total >= 112 && extended >= 75 && longest <= 12 && by_end.into_iter().all(|n| n >= 45),
        "real draws should recur at both ends without idle tongues filling the gaps"
    );
}

fn fill(rgb: &[u8], [width, height]: [u32; 2]) -> Fill {
    let w = width as usize;
    // Measure the living tank, not the bright heater or its nearby wax floor.
    // The shader's scale is in logical pixels so this exclusion is not a
    // fraction of the tank that would grow just because the tank got taller.
    let h = height as usize - 104;
    let mut core_pixels = 0;
    let mut bands = [(0, 0); 5];
    let mut gap = 0;
    let mut longest_gap = 0;
    for (y, row) in rgb.chunks_exact(w * 3).take(h).enumerate() {
        let wax = row
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|rgb| rgb[0] >= 171)
            .count();
        core_pixels += wax;
        let band = &mut bands[y * bands.len() / h];
        band.0 += wax;
        band.1 += w;
        gap = if wax < 24 { gap + 1 } else { 0 };
        longest_gap = longest_gap.max(gap);
    }
    Fill {
        core: core_pixels as f32 / (w * h) as f32,
        populated_bands: bands.iter().filter(|(a, b)| a * 40 >= *b).count(),
        longest_gap: longest_gap as f32 / h as f32,
    }
}

#[test]
fn portrait_is_carried_by_large_connected_forms_not_dots() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let phases = [
        0.0, 5.0, 10.0, 14.0, 19.0, 24.0, 30.0, 38.0, 46.0, 55.0, 66.0, 78.0, 91.0, 109.0, 132.0,
        156.0,
    ];
    let [w, h] = size.map(|n| n as usize);
    let rows = h - 52; // Exclude the heater, equivalent to 104 logical pixels.
    let mut rich_phases = 0;
    let mut largest = Vec::new();
    for time in phases {
        let frame = Uniforms::new(
            Canvas::new(size, [682.0, 2560.0]),
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        let rgb = pixels(&gpu, &base, &mut readback, &frame);
        let mut ink: Vec<bool> = rgb.as_chunks::<3>().0[..w * rows]
            .iter()
            .map(|sample| sample[0] >= 171)
            .collect();
        let mut components = Vec::new();
        let mut pending = Vec::new();
        for i in 0..ink.len() {
            if !std::mem::replace(&mut ink[i], false) {
                continue;
            }
            pending.push(i);
            let (mut lo_x, mut hi_x, mut lo_y, mut hi_y, mut area) = (w, 0, rows, 0, 0);
            while let Some(j) = pending.pop() {
                let (x, y) = (j % w, j / w);
                lo_x = lo_x.min(x);
                hi_x = hi_x.max(x);
                lo_y = lo_y.min(y);
                hi_y = hi_y.max(y);
                area += 1;
                for neighbor in [
                    (x > 0).then(|| j - 1),
                    (x + 1 < w).then(|| j + 1),
                    (y > 0).then(|| j - w),
                    (y + 1 < rows).then(|| j + w),
                ]
                .into_iter()
                .flatten()
                {
                    if std::mem::replace(&mut ink[neighbor], false) {
                        pending.push(neighbor);
                    }
                }
            }
            if area * 225 >= w * rows {
                components.push([hi_x - lo_x + 1, hi_y - lo_y + 1, area]);
            }
        }
        let majors = components
            .iter()
            .filter(|&&[span, height, area]| {
                span * 100 >= w * 42 && height * 100 >= h * 6 && area * 100 >= w * rows * 4
            })
            .count();
        rich_phases += usize::from(majors >= 2 && components.len() <= 5);
        largest.push(components.iter().map(|p| p[2]).max().unwrap_or(0));
        eprintln!(
            "t={time}: major forms {majors}, painted component dimensions/area: {components:?}"
        );
    }
    largest.sort_unstable();
    assert!(
        rich_phases >= 12,
        "only {rich_phases}/16 phases show multiple large forms instead of dots"
    );
    assert!(
        largest[8] * 100 >= w * rows * 7,
        "the biggest bodies are still small on the HYTE crop"
    );
}

#[test]
fn portrait_keeps_wax_at_the_ends_and_moves_through_the_middle() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    // Cold rest is covered by the idle rim check; it isn't circulation.
    let clock = [
        5.0, 10.0, 14.0, 19.0, 24.0, 30.0, 38.0, 46.0, 55.0, 66.0, 78.0, 91.0, 109.0, 132.0, 156.0,
    ];
    let scenarios = [
        ([341, 1280], 0.09, 0.19, 0.58),
        ([682, 2560], 0.12, 0.18, 0.67),
    ];
    let mut failures = Vec::new();
    for (size, min_floor, min_median, max_blank) in scenarios {
        let mut coverage = Vec::new();
        let mut populated = 0;
        let mut worst_gap = 0.0_f32;
        let base = gpu.new_base(size);
        let mut readback = Readback::new(&gpu.device, size);
        for time in clock {
            // No glow: lighting up empty glass cannot pass as more wax mass.
            let scene = Uniforms::new(
                Canvas::new(size, size.map(|value| value as f32)),
                time,
                colors(PRESETS[0].colors),
                DEFAULT_INTENSITY,
                0.0,
            );
            let actual = fill(&pixels(&gpu, &base, &mut readback, &scene), size);
            eprintln!("{:?} {size:?} t={time:>3} {actual:?}", gpu.info.backend);
            // When the next folds are still attached, clear liquid between
            // the two pools is intentional. Count circulation, not static fill.
            populated += usize::from(actual.populated_bands >= 3 && actual.longest_gap < max_blank);
            worst_gap = worst_gap.max(actual.longest_gap);
            coverage.push(actual.core);
        }
        coverage.sort_by(f32::total_cmp);
        let median = coverage[coverage.len() / 2];
        eprintln!(
            "{size:?} min={:.2}% median={:.2}% longest blank={:.2}% three-band frames={populated}/{}",
            coverage[0] * 100.0,
            median * 100.0,
            worst_gap * 100.0,
            clock.len(),
        );
        if coverage[0] < min_floor || median < min_median || populated < 8 {
            failures.push(format!("{size:?} leaves too much of the tank empty"));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("; "));
}

fn clear_tank(size: [u32; 2], time: f64) -> Uniforms {
    clear_canvas(Canvas::new(size, size.map(|value| value as f32)), time)
}

fn clear_canvas(canvas: Canvas, time: f64) -> Uniforms {
    let mut frame = Uniforms::new(
        canvas,
        time,
        colors(PRESETS[0].colors),
        DEFAULT_INTENSITY,
        0.0,
    );
    frame.currents.fill(Flow::default());
    frame.head_strain.fill(0.0);
    frame.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
    frame
}

#[test]
fn neck_load_falls_off_into_the_untouched_half_of_the_head() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [385, 768];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let [w, h] = size.map(|n| n as usize);
    for (slot, rear) in [(0, 1_isize), (1, -1)] {
        let mut frame = clear_tank(size, 12.0);
        frame.currents[2 + slot].bounds = [0.0, 1.20, 0.34, 0.38];
        let rest = pixels(&gpu, &base, &mut readback, &frame);
        frame.head_strain[slot] = 0.20;
        let pulled = pixels(&gpu, &base, &mut readback, &frame);
        let width =
            |rgb: &[u8], row: usize| (0..w).filter(|x| rgb[3 * (row * w + x)] >= 171).count();
        let center = h / 2;
        for offset in 6..=130 {
            let row = center.checked_add_signed(-rear * offset).unwrap();
            assert_eq!(
                &rest[3 * row * w..3 * (row + 1) * w],
                &pulled[3 * row * w..3 * (row + 1) * w],
                "the far half changed at offset {offset}"
            );
        }
        let losses = [23, 57, 91].map(|offset| {
            let row = center.checked_add_signed(rear * offset).unwrap();
            width(&rest, row) as isize - width(&pulled, row) as isize
        });
        let reach = |rgb: &[u8]| {
            (0..155)
                .rfind(|offset| width(rgb, center.checked_add_signed(rear * offset).unwrap()) >= 4)
                .unwrap()
        };
        let (before, after) = (reach(&rest), reach(&pulled));
        let area = |rgb: &[u8]| (0..h - 65).map(|row| width(rgb, row)).sum::<usize>();
        eprintln!("head {slot}: narrowing {losses:?}, rear reach {before} → {after}px");
        assert!(losses[0].abs() <= 3 && losses[1] >= 4 && losses[2] > losses[1] + 4);
        assert!(after >= before + 17);
        assert!(area(&pulled).abs_diff(area(&rest)) * 100 < area(&rest));
    }
}

#[test]
fn a_collapsed_neck_cannot_flash_as_a_bright_line() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [257, 480];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let empty = clear_tank(size, 12.0);
    let background = pixels(&gpu, &base, &mut readback, &empty);
    let mut render = |shift: f32, radius: f32| {
        let mut scene = empty;
        scene.currents[TETHER_START] = Flow {
            bounds: [shift / 320.0, 0.75, radius, 0.51],
            contour: [0.0, 0.0, 0.16, 0.0],
        };
        let rgb = pixels(&gpu, &base, &mut readback, &scene);
        (50..430)
            .flat_map(|y| (123..134).map(move |x| (y * 257 + x) * 3))
            .map(|j| rgb[j].abs_diff(background[j]))
            .max()
            .unwrap()
    };
    let on_axis = render(0.0, 0.0001);
    let between = render(0.5, 0.0001);
    let resolved = render(0.5, 0.028);
    eprintln!(
        "collapsed bridge red lift on/between pixel centers: {on_axis}/{between}; resolved {resolved}"
    );
    assert!(resolved > 60, "control neck is not visible");
    assert!(
        on_axis <= 8 && between <= 8,
        "a near-zero neck is still painted"
    );
}

#[test]
fn stretched_neck_narrows_in_the_gap_and_flares_into_both_masses() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [321, 640];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut frame = clear_tank(size, 12.0);
    for (slot, y) in [(2, 0.48), (3, 1.72)] {
        frame.currents[slot].bounds = [0.0, y, 0.29, 0.23];
    }
    frame.currents[TETHER_START] = Flow {
        bounds: [0.0, 1.10, 0.065, 0.78],
        contour: [0.0, 0.0, 0.16, 0.0],
    };
    let rgb = pixels(&gpu, &base, &mut readback, &frame);
    // On the reservoir side the flare now begins closer to the lip.
    let widths = [0.84_f32, 0.94, 1.10, 1.26, 1.57].map(|y| {
        let row = (size[1] as f32 - 320.0 * y) as usize;
        let w = size[0] as usize;
        let runs: Vec<_> = (0..w).map(|x| rgb[(row * w + x) * 3] >= 171).collect();
        assert!(runs[w / 2], "empty strand at y={y}");
        assert_eq!(runs.windows(2).filter(|pair| pair[0] != pair[1]).count(), 2);
        runs.into_iter().filter(|solid| *solid).count()
    });
    eprintln!("wax width from lower shoulder to upper shoulder: {widths:?}");
    let [lower, lower_mid, waist, upper_mid, upper] = widths;
    assert!(waist >= 5 && lower_mid >= waist && upper_mid >= waist);
    assert!(
        lower >= waist + 4 && upper >= waist + 4,
        "not a pinched profile: {widths:?}"
    );
}

#[test]
fn a_broad_neck_does_not_flare_out_past_its_head() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [385, 768];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let w = size[0] as usize;
    for direction in [1.0, -1.0] {
        let mut frame = clear_tank(size, 12.0);
        let y = 1.2 + direction * 0.39;
        let source_y = 1.2 - direction * 0.39;
        frame.currents[0].bounds = [0.0, source_y, 0.48, 0.31];
        frame.currents[2].bounds = [0.0, y, 0.30, 0.28];
        let bare = pixels(&gpu, &base, &mut readback, &frame);
        // A close large draw can reach 70% of the head radius before its
        // end flare. This used to produce a second, wider equator.
        frame.currents[TETHER_START] = Flow {
            bounds: [0.0, 1.20, 0.21, 0.55],
            contour: [0.0, 0.20, 0.16, direction * 0.015],
        };
        let joined = pixels(&gpu, &base, &mut readback, &frame);
        if let Some(dir) = std::env::var_os("CORNER_LAMP_TEST_EVIDENCE") {
            frame.colors = colors([0x9dff32, 0x53eb3c, 0x19d68e, 0x89620d]);
            frame.optics[0] = crate::scene::DEFAULT_GLOW;
            let rgb = pixels(&gpu, &base, &mut readback, &frame.with_solar_glass());
            let path = std::path::Path::new(&dir).join(format!("broad-neck-{direction}.png"));
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
                .unwrap();
            let mut encoder = png::Encoder::new(file, size[0], size[1]);
            encoder.set_color(png::ColorType::Rgb);
            encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
            let mut png = encoder.write_header().unwrap();
            png.write_image_data(&rgb).unwrap();
            png.finish().unwrap();
        }
        let width = |rgb: &[u8], y: f32| {
            let row = (size[1] as f32 - 320.0 * y) as usize;
            (0..w).filter(|x| rgb[3 * (row * w + x)] >= 171).count()
        };
        let head = width(&bare, y);
        let wings = (0..=20)
            .map(|n| width(&joined, y + direction * n as f32 / 320.0))
            .max()
            .unwrap();
        // From the equator toward the waist, look for the smaller double
        // shoulder that can stay below the overall head width.
        let rebound = [(y, -direction), (source_y, direction)].map(|(center, sign)| {
            (0..=105)
                .step_by(3)
                .map(|n| width(&joined, center + sign * n as f32 / 320.0))
                .fold((usize::MAX, 0), |(narrowest, rebound), row| {
                    (
                        narrowest.min(row),
                        rebound.max(row.saturating_sub(narrowest)),
                    )
                })
                .1
        });
        let waist = width(&joined, 1.2);
        eprintln!(
            "direction {direction}: bare head {head}, joined shoulder {wings}, rebounds {rebound:?}, waist {waist}"
        );
        assert!(waist >= 65, "the broad bridge was lost");
        assert!(wings <= head + 4, "connector forms wings outside the head");
        assert!(
            rebound.into_iter().all(|rise| rise <= 2),
            "connector narrows, then swells again before the waist"
        );
    }
}

fn only_draw(frame: &mut Uniforms, end: usize) {
    frame.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
    for (slot, flow) in frame.currents.iter_mut().enumerate() {
        if ![end, 2 + end, TETHER_START + end, SOURCE_HALF_START + end].contains(&slot) {
            *flow = Flow::default();
        }
    }
}

#[test]
fn the_late_crown_draw_gets_thinner_before_it_breaks() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let canvas = Canvas::new(size, size.map(|value| value as f32));
    let [early, late, released] = [45.70, 47.06, 47.21].map(|time| {
        let mut scene = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        only_draw(&mut scene, 1);
        let rgb = pixels(&gpu, &base, &mut readback, &scene);
        // Both bodies are on either side of this ruler throughout the draw.
        // Only wax connected to the crown counts, not a nearby droplet.
        let [crown, _] = end_widths(&rgb, size);
        crown[80..540].iter().copied().min().unwrap()
    });
    eprintln!("late crown draw: {early} → {late} → {released} connected pixels");
    assert!(
        late >= 5 && late + 8 <= early,
        "the draw does not thin while connected"
    );
    assert_eq!(released, 0, "the neck does not separate");
}

#[test]
fn a_large_draw_starts_broad_and_stretches_before_pinching() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let canvas = Canvas::new(size, size.map(|value| value as f32));
    let w = size[0] as usize;
    let samples = [43.93, 44.30, 45.80, 47.06, 47.20].map(|time| {
        let mut frame = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        only_draw(&mut frame, 1);
        let [x, y, _, _] = frame.currents[3].bounds;
        let seed =
            (size[1] as f32 - 320.0 * y) as usize * w + (w as f32 * 0.5 + 320.0 * x) as usize;
        let drawn = pixels(&gpu, &base, &mut readback, &frame);
        frame.currents[TETHER_START..SATELLITE_START].fill(Flow::default());
        let bare = pixels(&gpu, &base, &mut readback, &frame);
        let rim = component_widths(&bare, size, 0..w);
        let head = component_widths(&bare, size, std::iter::once(seed));
        let start = rim.iter().rposition(|&width| width >= 4).unwrap();
        let end = head.iter().position(|&width| width >= 4).unwrap();
        assert!(end > start + 1, "no exposed span in control at {time}s");
        let connected = component_widths(&drawn, size, 0..w);
        let waist = connected[start + 1..end].iter().copied().min().unwrap();
        (end - start, waist, *head.iter().max().unwrap())
    });
    eprintln!("crown draw (exposed length, waist, head width): {samples:?}");
    let [
        (initial_gap, initial, head),
        (short_gap, broad, _),
        (long_gap, middle, _),
        (stretch, thin, _),
        (_, cut, _),
    ] = samples;
    assert!(
        initial * 5 >= head && broad * 6 >= head,
        "the visible neck starts too thin"
    );
    // Near rupture the pulled face can move back into the gap. The span can
    // settle slightly without losing the long connected draw.
    assert!(initial_gap < short_gap && short_gap < long_gap && 25 * stretch >= 24 * long_gap);
    assert!(5 * stretch >= 6 * initial_gap);
    assert!(broad < initial && middle < broad && thin < middle && thin >= 5 && cut == 0);
}

#[test]
fn crown_connector_has_no_second_bulb_in_the_reported_pose() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut sample = clear_canvas(Canvas::new(size, [682.0, 2560.0]), 110.733333333);
    // The crown, its traveling head and their tether from frame 37 of the
    // one-sided preview. Freeze geometry separately from the retimed solver.
    sample.currents[1] = Flow {
        bounds: [2.6218711e-5, 8.449487, 1.0234423, 0.7939702],
        contour: [4.457181e-6, -4.9815553e-6, -0.11, 0.0],
    };
    sample.currents[3] = Flow {
        bounds: [-0.23990214, 4.437411, 0.80136836, 0.9200414],
        contour: [0.1, 0.0, -0.08, 0.03],
    };
    sample.currents[TETHER_START + 1] = Flow {
        bounds: [-0.22994214, 6.0987053, 0.4382962, 1.8212945],
        contour: [0.0099599855, 0.68860346, 0.16, 0.4458931],
    };
    sample.head_strain[1] = 0.08285318;
    let rgb = pixels(&gpu, &base, &mut readback, &sample);
    if let Some(dir) = std::env::var_os("CORNER_LAMP_TEST_EVIDENCE") {
        let path = std::path::Path::new(&dir).join("reservoir-matched-crown.png");
        let mut encoder =
            png::Encoder::new(std::fs::File::create_new(path).unwrap(), size[0], size[1]);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_source_srgb(png::SrgbRenderingIntent::Perceptual);
        let mut png = encoder.write_header().unwrap();
        png.write_image_data(&rgb).unwrap();
        png.finish().unwrap();
    }
    let [top, _] = end_widths(&rgb, size);
    let (_, second_bulb) =
        top[44..220]
            .iter()
            .copied()
            .fold((usize::MAX, 0), |(narrowest, peak), width| {
                (
                    narrowest.min(width),
                    peak.max(width.saturating_sub(narrowest)),
                )
            });
    let w = size[0] as usize;
    let mut inward = [0.0_f32; 2];
    let mut backtrack = 0.0_f32;
    let mut traced = Vec::new();
    for row in (24..=192).step_by(8) {
        let row = &rgb[3 * row * w..3 * (row + 1) * w];
        let lit = |x| row[3 * x] >= 171;
        let left = (0..w).find(|&x| lit(x)).unwrap();
        let right = (0..w).rfind(|&x| lit(x)).unwrap();
        let edge = [left as f32, (w - 1 - right) as f32];
        for i in 0..2 {
            backtrack = backtrack.max(inward[i] - edge[i]);
            inward[i] = inward[i].max(edge[i]);
        }
        traced.push(edge);
    }
    let turn = traced
        .windows(3)
        .flat_map(|rows| (0..2).map(|i| (rows[2][i] - 2.0 * rows[1][i] + rows[0][i]).abs()))
        .fold(0.0_f32, f32::max);
    eprintln!("source edges: maximum inward reversal {backtrack}px; tangent step {turn}px");
    assert!(
        backtrack <= 1.0,
        "a source edge turns back out into a second shoulder"
    );
    assert!(turn <= 10.0, "source has a shelf where it enters the neck");
    let left = (385..=513)
        .step_by(8)
        .map(|row| {
            let rgb = &rgb[row * w * 3..(row + 1) * w * 3];
            let x = (1..w).find(|&x| rgb[3 * x] >= 171).unwrap();
            let below = f32::from(rgb[3 * (x - 1)]);
            x as f32 - 1.0 + (171.0 - below) / (f32::from(rgb[3 * x]) - below)
        })
        .collect::<Vec<_>>();
    let curvature = left
        .windows(3)
        .map(|x| (x[2] - 2.0 * x[1] + x[0]).abs())
        .fold(0.0_f32, f32::max);
    eprintln!(
        "crown lip secondary swell: {second_bulb}px; left transition step: {curvature:.2}px; neck width {}px",
        top[220]
    );
    assert!(
        top[220] >= 40 && top[480] >= 80,
        "the joined neck must retain its working width"
    );
    assert!(second_bulb <= 2, "a second bulb grows below the crown");
    assert!(curvature < 1.75, "left join has an abrupt change of slope");
}

#[test]
fn a_large_draw_paints_a_connected_neck_to_the_canvas_middle() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let canvas = Canvas::new(size, [682.0, 2560.0]);
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let [w, h] = size.map(|n| n as usize);
    for (end, time) in [(0, 162.71667), (1, 112.83334)] {
        let sample = |at| {
            let mut frame = Uniforms::new(
                canvas,
                at,
                colors(PRESETS[0].colors),
                DEFAULT_INTENSITY,
                0.0,
            );
            only_draw(&mut frame, end);
            frame
        };
        let frame = sample(time);
        let [x, y, _, _] = frame.currents[2 + end].bounds;
        let row = (h as f32 - 160.0 * y) as usize;
        let col = (w as f32 * 0.5 + 160.0 * x) as usize;
        assert!(row.abs_diff(h / 2) <= h / 28);
        let rgb = pixels(&gpu, &base, &mut readback, &frame);
        let a = component_widths(&rgb, size, std::iter::once(row * w + col));
        let source_row = if end == 0 { h - 1 } else { 0 };
        assert!(
            a[source_row] >= 30,
            "the midpoint head is not attached to its source"
        );
        let parted = sample(time + 0.18);
        let [x, y, _, _] = parted.currents[2 + end].bounds;
        let row = (h as f32 - 160.0 * y) as usize;
        let col = (w as f32 * 0.5 + 160.0 * x) as usize;
        let after = pixels(&gpu, &base, &mut readback, &parted);
        let b = component_widths(&after, size, std::iter::once(row * w + col));
        assert!(
            b[row] > 30 && b[source_row] == 0,
            "the head doesn't separate"
        );
    }
}

#[test]
fn both_ends_pull_their_own_half_back_after_the_neck_splits() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let canvas = Canvas::new(size, size.map(|value| value as f32));
    let [w, h] = size.map(|n| n as usize);
    for (end, times) in [(1, [47.1167, 47.24, 47.51]), (0, [4.49, 4.60, 4.86])] {
        let samples = times.map(|time| {
            let mut frame = Uniforms::new(
                canvas,
                time,
                colors(PRESETS[0].colors),
                DEFAULT_INTENSITY,
                0.0,
            );
            only_draw(&mut frame, end);
            let [x, y, _, _] = frame.currents[2 + end].bounds;
            let seed = (h as f32 - 320.0 * y) as usize * w + (w as f32 * 0.5 + 320.0 * x) as usize;
            let measure = |rgb: &[u8]| {
                let rim_row = if end == 0 { (h - 1) * w } else { 0 };
                let mut source = component_widths(rgb, size, rim_row..rim_row + w);
                let mut head = component_widths(rgb, size, std::iter::once(seed));
                if end == 0 {
                    source.reverse();
                    head.reverse();
                }
                let source_tip = source.iter().rposition(|&width| width >= 4).unwrap();
                let head_tip = head.iter().position(|&width| width >= 4).unwrap();
                assert_eq!(head[0], 0, "the head has not split from the rim at {time}s");
                (source_tip, head_tip)
            };
            let rgb = pixels(&gpu, &base, &mut readback, &frame);
            frame.currents[TETHER_START..SATELLITE_START].fill(Flow::default());
            let bare = pixels(&gpu, &base, &mut readback, &frame);
            (measure(&rgb), measure(&bare))
        });
        eprintln!("end {end}, post-split (source, head) tips with and without tether: {samples:?}");
        let [
            ((source, head), (rim, bare_head)),
            ((source_later, head_later), _),
            (rest, bare_rest),
        ] = samples;
        assert!(source >= rim + 9, "the source half leaves with the head");
        assert!(head + 9 <= bare_head, "no remainder on the departing head");
        assert!(
            source_later + 8 <= source && head_later >= head + 8,
            "the two tips do not recoil to opposite ends"
        );
        assert!(
            head > source && head - source + 16 <= head_later.saturating_sub(source_later),
            "the space across the cut does not open"
        );
        assert!(
            rest.0.abs_diff(bare_rest.0) <= 2 && rest.1.abs_diff(bare_rest.1) <= 2,
            "the neck halves do not settle into their own masses"
        );
    }
}

#[test]
fn fractional_snap_frames_keep_the_source_taper_until_the_cut() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let [w, h] = size.map(|n| n as usize);
    let canvas = Canvas::new(size, size.map(|n| n as f32));
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    for (end, near) in [(0, 4.45), (1, 47.11)] {
        let frame = |tick: f64, glow| {
            let mut scene = Uniforms::new(
                canvas,
                tick * (1.0 / 120.0),
                colors(PRESETS[0].colors),
                DEFAULT_INTENSITY,
                glow,
            );
            only_draw(&mut scene, end);
            scene
        };
        let near = (near * 120.0) as i32;
        let cut = f64::from(
            (near - 8..=near + 8)
                .find(|&tick| {
                    let a = frame(f64::from(tick) - 0.999999, 0.0);
                    let b = frame(f64::from(tick) + 0.000001, 0.0);
                    a.currents[SOURCE_HALF_START + end].bounds[2] == 0.0
                        && b.currents[SOURCE_HALF_START + end].bounds[2] > 0.0
                })
                .expect("find the first split tick"),
        );
        for glow in [0.0, crate::scene::DEFAULT_GLOW] {
            let rim = if end == 0 { (h - 1) * w } else { 0 };
            let reaches = |rgb: &[u8]| {
                let mut rows = component_widths(rgb, size, rim..rim + w);
                if end == 0 {
                    rows.reverse();
                }
                rows
            };
            let first = frame(cut - 0.999999, glow);
            let source = reaches(&pixels(&gpu, &base, &mut readback, &first));
            let mut bare = first;
            bare.currents[TETHER_START + end] = Flow::default();
            let lip = reaches(&pixels(&gpu, &base, &mut readback, &bare))
                .iter()
                .rposition(|&width| width >= 4)
                .unwrap();
            let witness = lip + 20;
            assert!(source[witness] >= 6, "no taper before the cut");
            let widths = [0.12, 0.24, 0.38, 0.49, 0.51, 0.72, 0.95, 1.00001, 1.40].map(|f| {
                let sample = frame(cut - 1.0 + f, glow);
                reaches(&pixels(&gpu, &base, &mut readback, &sample))[witness]
            });
            eprintln!(
                "end {end}, glow {glow}, taper width {} before cut {cut}: {widths:?}",
                source[witness]
            );
            assert!(
                widths[..7]
                    .iter()
                    .all(|width| width.abs_diff(source[witness]) <= 8),
                "the source changes shape abruptly before the cut"
            );
            assert!(
                widths.into_iter().all(|width| width >= 4),
                "the source briefly collapses to its bare lip during the split"
            );
        }
    }
}

#[test]
fn the_recoiling_neck_does_not_paint_a_sideways_spike() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let canvas = Canvas::new(size, size.map(|value| value as f32));
    let mut active_recoil = false;
    for time in [47.115, 47.15, 47.185, 47.23] {
        let mut scene = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        scene.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
        let tail = scene.currents[TETHER_START + 1];
        active_recoil |= tail.bounds[2] > 0.0 && tail.contour[1].abs() > 1.0;
        let actual = pixels(&gpu, &base, &mut readback, &scene);
        scene.currents[TETHER_START + 1] = Flow::default();
        let separate = pixels(&gpu, &base, &mut readback, &scene);
        let false_wax = (310..350)
            .flat_map(|y| (0..35).map(move |x| 3 * (y * size[0] as usize + x)))
            .filter(|&j| actual[j] >= 171 && separate[j] < 140)
            .count();
        assert_eq!(
            false_wax, 0,
            "recoil paints extra wax at the side at {time}s"
        );
    }
    assert!(active_recoil, "did not sample a live recoiling neck");
}

#[test]
fn thin_neck_glow_does_not_run_past_its_tip() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [321, 640];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut frame = clear_tank(size, 12.0);
    frame.optics[0] = crate::scene::DEFAULT_GLOW;
    let empty = pixels(&gpu, &base, &mut readback, &frame);
    for phase in [0.0, 0.5] {
        frame.currents[TETHER_START] = Flow {
            bounds: [phase / 320.0, 1.00, 0.022, 0.48],
            contour: [0.0, 0.0, 0.16, 0.0],
        };
        let rgb = pixels(&gpu, &base, &mut readback, &frame);
        let lift = |y: f32, from: usize, to: usize| {
            let row = (size[1] as f32 - 320.0 * y) as usize;
            (from..to)
                .map(|x| {
                    let j = (row * size[0] as usize + x) * 3;
                    rgb[j].saturating_sub(empty[j])
                })
                .max()
                .unwrap()
        };
        let side = lift(1.0, 172, 186);
        let beyond = lift(1.84, 145, 176);
        eprintln!("thin neck phase {phase}: side halo +{side}, beyond tip +{beyond}");
        assert!(
            side >= 3,
            "positive control: the visible strand still emits some light"
        );
        assert!(beyond <= 2, "thin neck emits a streak far beyond its tip");
    }
}

#[test]
fn a_pinch_off_and_an_impact_paint_detached_wax_not_just_a_glint() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [341, 1280];
    let [w, h] = size.map(|n| n as usize);
    let canvas = Canvas::new(size, [682.0, 2560.0]);
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut reverse = Vec::new();
    for time in [4.90, 17.25, 47.24, 47.58] {
        let mut scene = Uniforms::new(
            canvas,
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            0.0,
        );
        scene.bubbles.fill([-4.0, -4.0, 0.01, 0.0]);
        let samples = pixels(&gpu, &base, &mut readback, &scene);
        let mut ink: Vec<_> = samples
            .as_chunks::<3>()
            .0
            .iter()
            .map(|p| p[0] >= 171)
            .collect();
        let mut detached = false;
        for s in &scene.currents[SATELLITE_START..] {
            let [x, y, rx, _] = s.bounds;
            if rx == 0.0 || y <= 0.0 || y >= 8.0 {
                continue;
            }
            let x = (0.5 * w as f32 + 160.0 * x) as usize;
            let y = (h as f32 - 160.0 * y) as usize;
            let at = y * w + x;
            if x >= w || !std::mem::replace(&mut ink[at], false) {
                continue;
            }
            let mut pending = vec![at];
            let mut area = 0;
            while let Some(j) = pending.pop() {
                area += 1;
                let (x, y) = (j % w, j / w);
                for next in [
                    (x > 0).then(|| j - 1),
                    (x + 1 < w).then(|| j + 1),
                    (y > 0).then(|| j - w),
                    (y + 1 < h).then(|| j + w),
                ]
                .into_iter()
                .flatten()
                {
                    if std::mem::replace(&mut ink[next], false) {
                        pending.push(next);
                    }
                }
            }
            eprintln!("{time:.2}s: wax component at ejecta center has {area} pixels");
            detached |= (700..3300).contains(&area);
            if (700..3300).contains(&area) && time > 44.0 {
                let main_y = scene.currents[3].bounds[1];
                assert!(
                    (y as f32) < h as f32 * 0.35,
                    "reverse bead must come from the crown"
                );
                reverse.push((y, main_y));
            }
        }
        assert!(detached, "no separate small wax body at {time}s");
    }
    assert_eq!(reverse.len(), 2);
    assert!(
        reverse[1].0 < reverse[0].0 && reverse[1].1 < reverse[0].1,
        "bead must rise while the larger crown drop descends"
    );
}

fn pixel_delta(a: &[u8], b: &[u8], size: [u32; 2], center: [f32; 2]) -> f32 {
    let [width, height] = size.map(|x| x as usize);
    let x = (0.5 * width as f32 + 320.0 * center[0]).round() as usize;
    let y = (height as f32 - 320.0 * center[1]).round() as usize;
    let mut sum = 0;
    for py in y - 4..=y + 4 {
        let start = (py * width + x - 4) * 3;
        let end = start + 9 * 3;
        sum += a[start..end]
            .iter()
            .zip(&b[start..end])
            .map(|(m, n)| u32::from(m.abs_diff(*n)))
            .sum::<u32>();
    }
    sum as f32 / 243.0
}

#[test]
fn a_large_wax_body_lights_its_own_perimeter() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [640, 960];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut body = clear_tank(size, 23.0);
    body.colors = colors([0xf16a36, 0xf16a36, 0xf16a36, 0x441d32]);
    body.currents[0].bounds = [0.0, 1.50, 0.34, 0.34];
    let glow_off = pixels(&gpu, &base, &mut readback, &body);
    body.optics[0] = crate::scene::DEFAULT_GLOW;
    let glow_on = pixels(&gpu, &base, &mut readback, &body);
    let mut empty = body;
    empty.currents.fill(Flow::default());
    let liquid = pixels(&gpu, &base, &mut readback, &empty);
    let near = [[-0.45, 1.50], [0.45, 1.50], [0.0, 1.05], [0.0, 1.95]];
    let lift = near.map(|p| pixel_delta(&glow_on, &liquid, size, p));
    let distant = pixel_delta(&glow_on, &liquid, size, [0.88, 1.50]);
    eprintln!(
        "major-body exterior glow: {lift:?} RGB codes at the perimeter, distant {distant:.2}"
    );
    assert!(
        near.into_iter()
            .all(|p| pixel_delta(&glow_off, &liquid, size, p) <= 1.0)
    );
    assert!(
        lift.into_iter()
            .all(|codes| codes >= 10.0 && codes > distant * 3.0),
        "the major form doesn't have a visible local halo"
    );
    assert!(
        pixel_delta(&glow_on, &glow_off, size, [0.0, 1.50]) <= 3.0,
        "the external glow shouldn't bleach the wax face"
    );
}

#[test]
fn approaching_wax_forms_one_contiguous_surface_without_a_layer_order() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [480, 800];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let empty = clear_tank(size, 17.0);
    let mut sample = |scene| pixels(&gpu, &base, &mut readback, &scene);
    let liquid = sample(empty);
    let mut pair = empty;
    pair.currents[0].bounds = [-0.251, 1.31, 0.24, 0.52];
    pair.currents[1].bounds = [0.251, 1.31, 0.24, 0.52];
    let joined = sample(pair);
    pair.currents.swap(0, 1);
    let reversed = sample(pair);
    pair.currents[0].bounds[0] += 0.10;
    pair.currents[1].bounds[0] -= 0.10;
    let separated = sample(pair);
    let at = [0.0, 1.31];
    let neck = pixel_delta(&joined, &liquid, size, at);
    eprintln!(
        "{:?} smooth neck {neck:.2} RGB codes above liquid",
        gpu.info.backend
    );
    assert!(neck > 40.0, "the approaching forms never join in the gap");
    assert!(pixel_delta(&separated, &liquid, size, at) <= 1.0);
    assert!(
        joined
            .iter()
            .zip(reversed)
            .all(|(&x, y)| x.abs_diff(y) <= 1)
    );
    for point in [[-0.12, 1.31], [0.12, 1.31]] {
        assert!(
            (neck - pixel_delta(&joined, &liquid, size, point)).abs() <= 2.0,
            "the joined wax should not have a seam or face tint at the contact"
        );
    }
}

#[test]
fn open_edge_does_not_mirror_inboard_wax() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [640, 960];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let empty = clear_tank(size, 10.0);

    let mut inboard = empty;
    for (slot, x) in [-0.65, 0.65].into_iter().enumerate() {
        inboard.currents[slot].bounds = [x, 1.50, 0.09, 0.25];
    }
    // No glow from the witness: compare at the former reflection's own
    // minimum intensity setting, so real inboard scattering cannot fail it.
    let flat = pixels(&gpu, &base, &mut readback, &empty);
    let scene = pixels(&gpu, &base, &mut readback, &inboard);
    let [w, h] = size.map(|n| n as usize);
    let edge = (h / 3..2 * h / 3)
        .flat_map(|y| [0, 1, 4, w - 5, w - 2, w - 1].map(move |x| (y * w + x) * 3))
        .map(|i| scene[i].abs_diff(flat[i]))
        .max()
        .unwrap();
    assert!(pixel_delta(&scene, &flat, size, [0.65, 1.50]) > 20.0);
    eprintln!("inboard wax induced {edge} red codes at former side bevels");
    assert!(edge <= 1, "the viewport edge still reflects unrelated wax");
}

#[test]
fn open_edge_is_the_same_scene_as_a_wider_crop() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [640, 960];
    let mut frame = clear_tank(size, 18.0);
    frame.optics[0] = crate::scene::DEFAULT_GLOW;
    for (slot, x, y) in [(0, -1.08, 1.65), (1, 1.06, 1.20)] {
        frame.currents[slot] = Flow {
            bounds: [x, y, 0.32, 0.26],
            contour: [0.22, -0.34, 0.15, 0.27],
        };
    }
    // Put a contributor in the old mirror's sampling footprint, too.
    frame.currents[2].bounds = [-0.65, 2.17, 0.09, 0.215];
    let render = |size, frame| {
        let base = gpu.new_base(size);
        let mut readback = Readback::new(&gpu.device, size);
        pixels(&gpu, &base, &mut readback, &frame)
    };
    let cropped = render(size, frame);
    let wide_size = [960, size[1]];
    frame.viewport[0] = wide_size[0] as f32;
    frame.optics[1] = wide_size[0] as f32 / 320.0;
    let wide = render(wide_size, frame);
    let [w, h] = size.map(|n| n as usize);
    let wide_w = wide_size[0] as usize;
    let offset = (wide_w - w) / 2;
    for x in [0, w - 1] {
        let present = (h / 3..2 * h / 3)
            .filter(|y| cropped[(y * w + x) * 3] > 170)
            .count();
        assert!(present >= 40, "no real wax was rendered across edge {x}");
    }
    let mut peak = 0;
    for (a, b) in cropped
        .chunks_exact(w * 3)
        .zip(wide.chunks_exact(wide_w * 3))
    {
        for (&original, &extended) in a.iter().zip(&b[offset * 3..][..w * 3]) {
            peak = peak.max(original.abs_diff(extended));
        }
    }
    eprintln!("same-world crop parity: peak {peak} channel codes");
    assert!(
        peak <= 3,
        "something other than the crop changes at the edge"
    );
}

#[test]
fn wax_pigment_has_no_interior_tonal_cut() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    let size = [640, 960];
    let base = gpu.new_base(size);
    let mut readback = Readback::new(&gpu.device, size);
    let mut empty = clear_tank(size, 23.0);
    empty.colors = colors([0xf16a36, 0xf16a36, 0xf16a36, 0x441d32]);
    let mut wax = empty;
    wax.currents[0].bounds = [0.0, 1.50, 0.38, 0.27];
    let background = pixels(&gpu, &base, &mut readback, &empty);
    let paint = pixels(&gpu, &base, &mut readback, &wax);
    let width = size[0] as usize;
    let green = |x: f32, y: f32| {
        let cx = (0.5 * size[0] as f32 + x * 320.0).round() as usize;
        let cy = (size[1] as f32 - y * 320.0).round() as usize;
        (cy - 3..=cy + 3)
            .flat_map(|row| (cx - 3..=cx + 3).map(move |col| (row * width + col) * 3 + 1))
            .map(|at| f32::from(paint[at]) - f32::from(background[at]))
            .sum::<f32>()
            / 49.0
    };
    let face = [-0.235, -0.12, 0.0, 0.12, 0.235].map(|x| green(x, 1.50));
    let min = face.into_iter().fold(f32::INFINITY, f32::min);
    let max = face.into_iter().fold(f32::NEG_INFINITY, f32::max);
    eprintln!(
        "wax face across the interior: {face:?} green codes, range {:.1}",
        max - min
    );
    assert!(min >= 25.0, "a dark or invisible body is not matte pigment");
    assert!(
        (1.0..=6.0).contains(&(max - min)),
        "wax face should vary gently through its thickness"
    );
    assert!(
        face[2] > face[0] && face[2] > face[4],
        "the interior, not the edge, carries the light"
    );
    assert!(
        face.windows(2).all(|pair| (pair[0] - pair[1]).abs() <= 3.5),
        "a tonal cut divides the wax face"
    );
}

#[test]
fn the_same_wax_body_keeps_its_rendered_size_on_resize() {
    let gpu = Gpu::new(&Gpu::adapter(&instance(), None).unwrap()).unwrap();
    for slot in [2, 3] {
        let mut extents = Vec::new();
        for (raster, logical, scale) in [
            ([512, 1280], [512.0, 1280.0], 1),
            ([682, 1280], [682.0, 1280.0], 1),
            ([682, 2560], [682.0, 2560.0], 1),
            ([341, 1280], [682.0, 2560.0], 2),
        ] {
            let mut frame = clear_canvas(Canvas::new(raster, logical), 10.0);
            let own = Uniforms::new(
                Canvas::new(raster, logical),
                10.0,
                frame.colors,
                DEFAULT_INTENSITY,
                0.0,
            )
            .currents[slot];
            assert!(own.bounds[2] > 0.0);
            frame.currents[slot] = own;
            // Fit the full asymmetric contour, not its centerline, into every ruler viewport.
            let [lo, hi] = own.x_span();
            let centered_x = own.bounds[0] - 0.5 * (lo + hi);
            frame.currents[slot].bounds[..2].copy_from_slice(&[centered_x, 0.5 * frame.optics[2]]);
            frame.colors = colors([0xf16a36, 0xf16a36, 0xf16a36, 0x441d32]);
            let base = gpu.new_base(raster);
            let mut readback = Readback::new(&gpu.device, raster);
            let rgb = pixels(&gpu, &base, &mut readback, &frame);
            let [width, height] = raster.map(|n| n as usize);
            let (mut min_x, mut max_x, mut min_y, mut max_y) = (width, 0, height, 0);
            for y in height / 4..height * 3 / 4 {
                for x in 0..width {
                    if rgb[(y * width + x) * 3] >= 171 {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            assert!(
                max_x > min_x && max_y > min_y,
                "tracked wax missing from render"
            );
            let extent = [(1 + max_x - min_x) * scale, (1 + max_y - min_y) * scale];
            eprintln!("slot {slot}: {raster:?} raster, {logical:?} canvas → {extent:?} logical px");
            extents.push(extent);
        }
        for extent in &extents[1..] {
            assert!(
                extent
                    .iter()
                    .zip(extents[0])
                    .all(|(a, b)| a.abs_diff(b) <= 4),
                "body stretched after resize: {:?} vs {extent:?}",
                extents[0]
            );
        }
    }
}

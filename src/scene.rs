use bytemuck::{Pod, Zeroable};
use std::{f64::consts::TAU, sync::LazyLock};

use crate::flow::{self, Flow};
use crate::solar::SolarDay;
use crate::wax::Timeline;

type Colors = [u32; 4];

#[derive(Clone, Copy)]
pub struct Preset {
    pub key: &'static str,
    pub title: &'static str,
    pub colors: Colors,
}

pub const PRESETS: [Preset; 5] = [
    Preset {
        key: "amber",
        title: "Molten amber",
        colors: [0xffb35f, 0xf16a36, 0xba3c57, 0x441d32],
    },
    Preset {
        key: "radio",
        title: "Railside radio",
        colors: [0xffc547, 0xff6828, 0xf63b4e, 0x194b49],
    },
    Preset {
        key: "jade",
        title: "Jade ember",
        colors: [0xefc778, 0x74b683, 0x47bc9a, 0x203c3d],
    },
    Preset {
        key: "citron",
        title: "Citron",
        colors: [0xffee91, 0xb7d936, 0xbddd4e, 0x74601c],
    },
    Preset {
        key: "dusk",
        title: "Violet dusk",
        colors: [0xff9c6b, 0xdc60ac, 0x8580e7, 0x2d264c],
    },
];

// The original Y70 reference: 682×2560 display pixels, rendered at 0.5 scale.
pub const REFERENCE_SIZE: [u32; 2] = [341, 1280];
pub const NOMINAL_TANK: [f32; 2] = [320.0, 780.0];
const Y_UNITS: f32 = NOMINAL_TANK[1] / NOMINAL_TANK[0];
pub const START_TIME: f64 = 3.0;
pub const DEFAULT_INTENSITY: f32 = 0.82;
pub const DEFAULT_SATURATION: f32 = 1.0;
pub const MAX_SATURATION: f32 = 1.8;
pub const DEFAULT_GLOW: f32 = 1.12;
pub const MAX_GLOW: f32 = 4.5;
pub const MIN_GLOW_SPREAD: f32 = 1.0;
pub const DEFAULT_GLOW_SPREAD: f32 = 2.5;
pub const MAX_GLOW_SPREAD: f32 = 3.0;
#[cfg(any(target_os = "windows", test))]
pub const WINDOWS_DEFAULT_GLOW: f32 = 2.75;

// Bottom wax, transition wax, top wax and glass. The glass stays darker than
// the wax even where neighboring hues overlap as the palette turns.
const NIGHT: (Colors, f32) = ([0x27e5ff, 0x2c7dff, 0x2338d7, 0x72248f], 0.64);
const DAWN: (Colors, f32) = ([0xff782e, 0xc288fa, 0x42bbff, 0xaa3f71], 0.90);
const DAY: (Colors, f32) = ([0x9dff32, 0x53eb3c, 0x19d68e, 0x89620d], 1.0);
const DUSK: (Colors, f32) = ([0xff8920, 0xfa279e, 0x831af2, 0x823022], 0.93);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SolarPhase {
    Sunrise,
    Day,
    Sunset,
    Night,
}

impl SolarPhase {
    pub const ALL: [Self; 4] = [Self::Sunrise, Self::Day, Self::Sunset, Self::Night];

    pub fn label(self) -> &'static str {
        match self {
            Self::Sunrise => "Sunrise",
            Self::Day => "Day",
            Self::Sunset => "Sunset",
            Self::Night => "Night",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolarLook {
    pub colors: Colors,
    pub brightness: f32,
}

impl SolarLook {
    pub const MIN_BRIGHTNESS: f32 = 0.2;
    pub const MAX_BRIGHTNESS: f32 = 1.0;

    pub fn project(self, intensity: f32) -> ([[f32; 4]; 4], f32) {
        (colors(self.colors), intensity * self.brightness)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SolarLooks([SolarLook; 4]);

impl Default for SolarLooks {
    fn default() -> Self {
        Self([DAWN, DAY, DUSK, NIGHT].map(|(colors, brightness)| SolarLook { colors, brightness }))
    }
}

impl std::ops::Index<SolarPhase> for SolarLooks {
    type Output = SolarLook;

    fn index(&self, phase: SolarPhase) -> &SolarLook {
        &self.0[phase as usize]
    }
}

impl std::ops::IndexMut<SolarPhase> for SolarLooks {
    fn index_mut(&mut self, phase: SolarPhase) -> &mut SolarLook {
        &mut self.0[phase as usize]
    }
}

pub fn solar_palette(day: SolarDay, at: f64, intensity: f32) -> ([[f32; 4]; 4], f32) {
    SolarLooks::default().at(day, at, intensity)
}

impl SolarLooks {
    pub fn at(self, day: SolarDay, at: f64, intensity: f32) -> ([[f32; 4]; 4], f32) {
        use SolarPhase::{Day, Night, Sunrise, Sunset};
        let stops = day.stops();
        let keys = [Night, Sunrise, Day, Day, Sunset, Night];
        let hi = stops.partition_point(|&stop| stop <= at);
        if hi == 0 || hi == stops.len() {
            return self[Night].project(intensity);
        }
        let [a, b] = [self[keys[hi - 1]], self[keys[hi]]];
        let t = ramp(stops[hi - 1], stops[hi], at) as f32;
        let [ac, bc] = [colors(a.colors), colors(b.colors)];
        let blend = if t == 0.0 || ac == bc {
            ac
        } else if t == 1.0 {
            bc
        } else {
            std::array::from_fn(|i| blend_hue(ac[i], bc[i], t))
        };
        (
            blend,
            intensity * (a.brightness + (b.brightness - a.brightness) * t),
        )
    }
}

fn hsv([r, g, b, _]: [f32; 4]) -> [f32; 3] {
    let top = r.max(g).max(b);
    let span = top - r.min(g).min(b);
    let hue = if span == 0.0 {
        0.0
    } else if top == r {
        (g - b) / span
    } else if top == g {
        2.0 + (b - r) / span
    } else {
        4.0 + (r - g) / span
    };
    [
        hue.rem_euclid(6.0),
        if top == 0.0 { 0.0 } else { span / top },
        top,
    ]
}

fn blend_hue(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    // Follow the short hue arc for each wax/glass role; an RGB crossfade across
    // opposing colors would desaturate the wax in the middle of a long fade.
    let [ha, sa, va] = hsv(a);
    let [hb, sb, vb] = hsv(b);
    let step = (hb - ha + 3.0).rem_euclid(6.0) - 3.0;
    let hue = (ha + step * t).rem_euclid(6.0);
    let v = va + (vb - va) * t;
    let span = v * (sa + (sb - sa) * t);
    let lo = v - span;
    let k = hue.fract() * span;
    match hue as u32 {
        1 => [v - k, v, lo, 0.0],
        2 => [lo, v, lo + k, 0.0],
        3 => [lo, v - k, v, 0.0],
        4 => [lo + k, lo, v, 0.0],
        5 => [v, lo, v - k, 0.0],
        _ => [v, lo + k, lo, 0.0],
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Uniforms {
    pub viewport: [f32; 4], // width, height, time, intensity
    pub optics: [f32; 4],   // glow, tank width, tank height, authored vertical unit
    pub colors: [[f32; 4]; 4],
    pub bubbles: [[f32; 4]; 26], // world x, y, radius, signed horizontal shear
    pub currents: [Flow; flow::COUNT],
    grade: [f32; 4], // saturation, separate solar glass, glow spread; reserved lane
    pub head_strain: [f32; flow::PARCELS], // axial extension of each neck-facing half
}

#[derive(Clone, Copy, PartialEq)]
pub struct Canvas {
    pub raster: [u32; 2],
    pub(crate) logical: [f32; 2],
}

impl Canvas {
    pub fn new(raster: [u32; 2], logical: [f32; 2]) -> Self {
        Self {
            raster,
            logical: logical.map(|extent| extent.max(1.0)),
        }
    }
}

pub fn rgb(color: u32) -> [u8; 3] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8]
}

pub fn colors(packed: Colors) -> [[f32; 4]; 4] {
    packed.map(|color| {
        let [r, g, b] = rgb(color).map(|value| f32::from(value) / 255.0);
        [r, g, b, 0.0]
    })
}

impl Uniforms {
    pub fn with_saturation(mut self, saturation: f32) -> Self {
        self.grade[0] = saturation;
        self
    }

    pub fn with_solar_glass(mut self) -> Self {
        self.grade[1] = 1.0;
        self
    }

    pub fn with_glow_spread(mut self, spread: f32) -> Self {
        self.grade[2] = spread;
        self
    }

    pub fn new(
        canvas: Canvas,
        time: f64,
        colors: [[f32; 4]; 4],
        intensity: f32,
        glow: f32,
    ) -> Self {
        Self::with_timeline(
            canvas,
            time,
            colors,
            intensity,
            glow,
            &mut Timeline::default(),
        )
    }

    pub fn with_timeline(
        canvas: Canvas,
        time: f64,
        colors: [[f32; 4]; 4],
        intensity: f32,
        glow: f32,
        timeline: &mut Timeline,
    ) -> Self {
        let [width, height] = canvas.logical.map(|n| n / NOMINAL_TANK[0]);
        let [w, h] = canvas.raster.map(|n| n as f32);
        let wax = timeline.sample(time, width.into(), height.into());
        Self {
            viewport: [w, h, time as f32, intensity],
            optics: [glow, width, height, Y_UNITS],
            colors,
            bubbles: air_bubbles(time, width.into(), height.into()),
            currents: wax.flows,
            grade: [DEFAULT_SATURATION, 0.0, MIN_GLOW_SPREAD, 0.0],
            head_strain: wax.head_strain,
        }
    }
}

// Independent of the wax lanes; all distances here are already in 320px world units.
fn air_bubbles(t: f64, width: f64, height: f64) -> [[f32; 4]; 26] {
    std::array::from_fn(|i| {
        let [lane, start, pace, size, curl] = SEEDS[i];
        // Shader ordering: pins, pearls, broken glints, and larger glass lenses.
        let (radius, period, sway, rhythm, shear_gain) = match i {
            0..6 => (
                0.0033 + 0.0052 * size * size,
                26.0 + 19.0 * pace,
                0.010 + 0.014 * curl,
                0.47 + 0.31 * pace,
                0.18 + 0.20 * curl,
            ),
            6..12 => (
                0.011 + 0.019 * size.powf(1.5),
                57.0 + 27.0 * pace,
                0.015 + 0.014 * curl,
                0.16 + 0.19 * pace,
                0.06 + 0.10 * curl,
            ),
            12..22 => (
                0.0035 + 0.0090 * size * size,
                34.0 + 35.0 * pace,
                0.006 + 0.007 * curl,
                0.34 + 0.31 * pace,
                0.20 + 0.28 * curl,
            ),
            _ => (
                0.023 + 0.020 * size,
                52.0 + 36.0 * pace,
                0.013 + 0.012 * curl,
                0.15 + 0.23 * pace,
                0.13 + 0.17 * curl,
            ),
        };

        // Integrate two smooth eddies into the ascent clock. Their derivative
        // contributes at most 44% of the base rise, so none of the paths backtrack.
        let slow = 0.068 + 0.043 * lane;
        let fast = 0.15 + 0.077 * curl;
        let surge = (0.24 + 0.10 * size) / slow * (t * slow + curl * TAU).sin()
            + 0.10 / fast * (t * fast + lane * TAU).sin();
        let fraction = (start + (t + surge) / period).rem_euclid(1.0);
        // Wrap only after the whole optical footprint clears the raster; the
        // floor wax masks the heater-side entry. Resize the span, not its margins.
        let clearance = 0.113;
        let y = fraction * (height + 2.0 * clearance) - clearance;

        // Time-based lateral eddies do not restart with ascent, even offscreen.
        let cross_rhythm = rhythm * (0.39 + 0.24 * curl);
        let cross = t * cross_rhythm + size * TAU;
        let (s, c) = (t * rhythm + start * TAU).sin_cos();
        let (cross_s, cross_c) = cross.sin_cos();
        let drift = sway * (s + 0.28 * cross_s) / 1.28;
        let shear = shear_gain * (rhythm * c + 0.28 * cross_rhythm * cross_c)
            / (rhythm + 0.28 * cross_rhythm);
        let x = if i >= 12 {
            // Broken glints drift through the liquid; no wall stream or
            // sign change at the center of the viewport.
            width * (0.86 * (lane - 0.5) + 0.13 * (t * 0.067 + start * TAU).sin()) + drift
        } else {
            (lane - 0.5) * (width - 2.0 * 0.14).max(0.0) + drift
        };
        [x as f32, y as f32, radius as f32, shear as f32]
    })
}

static SEEDS: LazyLock<[[f64; 5]; 26]> = LazyLock::new(|| {
    std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            let x = (((i * 6 + j + 3) as f64) * 78.23).sin() * 43758.5453;
            x - x.floor()
        })
    })
});

pub fn ramp(a: f64, b: f64, v: f64) -> f64 {
    let t = ((v - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn air_frame(raster: [u32; 2], logical: [f32; 2], time: f64) -> Uniforms {
        Uniforms::new(
            Canvas::new(raster, logical),
            time,
            colors(PRESETS[0].colors),
            DEFAULT_INTENSITY,
            DEFAULT_GLOW,
        )
    }

    #[test]
    fn uniform_layout_matches_the_2d_shader() {
        use std::mem::{offset_of, size_of};
        assert_eq!(offset_of!(Uniforms, viewport), 0);
        assert_eq!(offset_of!(Uniforms, optics), 16);
        assert_eq!(offset_of!(Uniforms, colors), 32);
        assert_eq!(offset_of!(Uniforms, bubbles), 96);
        assert_eq!(offset_of!(Uniforms, currents), 512);
        assert_eq!(size_of::<Flow>(), 32);
        assert_eq!(offset_of!(Uniforms, grade), 1056);
        assert_eq!(offset_of!(Uniforms, head_strain), 1072);
        assert_eq!(size_of::<Uniforms>(), 1088);
    }

    #[test]
    fn air_families_have_distinct_radii_and_signed_drift() {
        let frames: [_; 64] = std::array::from_fn(|step| {
            air_frame([320, 780], NOMINAL_TANK, START_TIME + step as f64).bubbles
        });
        for (indices, radius, shear_limit) in [
            (0..6, 0.0033..=0.0085, 0.40),
            (6..12, 0.011..=0.030, 0.18),
            (12..22, 0.0035..=0.0125, 0.50),
            (22..26, 0.023..=0.043, 0.30),
        ] {
            let mut radius_range = [f32::INFINITY, 0.0_f32];
            let mut shear_range = [f32::INFINITY, f32::NEG_INFINITY];
            for i in indices.clone() {
                let [_, _, r, shear] = frames[0][i];
                assert!(
                    radius.contains(&r),
                    "bubble {i} radius {r} not in {radius:?}"
                );
                radius_range = [radius_range[0].min(r), radius_range[1].max(r)];
                // Members read differently even on the same frame, not only in aggregate.
                assert!((i + 1..indices.end).all(|j| (frames[0][j][3] - shear).abs() > 0.0001));
                let mut member_shear = [f32::INFINITY, f32::NEG_INFINITY];
                for frame in &frames {
                    let shear = frame[i][3];
                    assert!(shear.abs() <= shear_limit, "bubble {i} shear {shear}");
                    member_shear = [member_shear[0].min(shear), member_shear[1].max(shear)];
                }
                assert!(member_shear[0] < -0.05 && member_shear[1] > 0.05);
                shear_range = [
                    shear_range[0].min(member_shear[0]),
                    shear_range[1].max(member_shear[1]),
                ];
            }
            eprintln!("air {indices:?}: radius {radius_range:?}; shear {shear_range:?}");
            assert!(radius_range[1] - radius_range[0] > 0.0015);
        }
    }

    #[test]
    fn air_paths_drift_freely_and_wrap_only_outside_the_raster() {
        for sizes in [[220, 320], [320, 780], [682, 2560]] {
            let logical = sizes.map(|v| v as f32);
            let initial = air_frame(sizes, logical, -8.0);
            let [_, width, height, _] = initial.optics;
            let mut previous = initial.bubbles;
            let mut wraps = [0_u32; 26];
            let mut rises = [[f32::INFINITY, 0.0_f32]; 26];
            let mut drift = [[f32::INFINITY, f32::NEG_INFINITY]; 26];
            let dt = 0.125;
            for step in 1..=1600 {
                let time = -8.0 + f64::from(step) * dt;
                let current = air_frame(sizes, logical, time).bubbles;
                for (i, ([x, y, r, shear], [px, py, pr, ps])) in
                    current.into_iter().zip(previous).enumerate()
                {
                    assert!(
                        x.abs() < width * 0.58 + 0.025,
                        "bubble {i} drift is unbounded"
                    );
                    assert!(
                        y >= -0.115 && y <= height + 0.115,
                        "{sizes:?} t={time} bubble {i} out of travel: {y}"
                    );

                    assert_eq!(r, pr, "bubble {i} radius changes in flight");
                    assert!((x - px).abs() < 0.010 && (shear - ps).abs() < 0.10);
                    drift[i][0] = drift[i][0].min(x);
                    drift[i][1] = drift[i][1].max(x);
                    if y < py {
                        wraps[i] += 1;
                        assert!(
                            py - 2.0 * r > height && y + 2.0 * r < 0.0,
                            "{sizes:?} t={time} bubble {i} wraps visibly: {py} -> {y}, r={r}"
                        );
                    } else {
                        let rate = (y - py) / dt as f32;
                        assert!(rate > 0.0 && rate < height * 0.10);
                        rises[i][0] = rises[i][0].min(rate);
                        rises[i][1] = rises[i][1].max(rate);
                    }
                }
                previous = current;
            }
            assert!(wraps.into_iter().all(|count| count >= 2));
            for indices in [0..6, 6..12, 12..26] {
                let rates = &rises[indices.clone()];
                assert!(rates.iter().all(|[lo, hi]| hi / lo > 1.15));
                let min = rates.iter().map(|r| r[0]).fold(f32::INFINITY, f32::min);
                let max = rates.iter().map(|r| r[1]).fold(0.0, f32::max);
                let drift_span = &drift[indices.clone()];
                assert!(drift_span.iter().all(|[lo, hi]| hi - lo > 0.008));
                if indices.start >= 12 {
                    assert!(drift_span.iter().all(|[lo, hi]| hi - lo > 0.17 * width));
                    assert!(
                        drift_span
                            .iter()
                            .filter(|[lo, hi]| *lo < 0.1 * width && *hi > -0.1 * width)
                            .count()
                            >= 6,
                        "broken glints are still glued to the edges"
                    );
                }
                let counts = &wraps[indices.clone()];
                assert!(counts.iter().min() != counts.iter().max());
                eprintln!(
                    "{sizes:?} air {indices:?}: rise {min:.5}..{max:.5} world/s; wraps {counts:?}"
                );
            }
            let mean = |range: std::ops::Range<usize>| {
                rises[range]
                    .iter()
                    .map(|[lo, hi]| (lo + hi) * 0.5)
                    .sum::<f32>()
                    / 6.0
            };
            assert!(mean(0..6) > 1.4 * mean(6..12));
        }
    }

    #[test]
    fn air_uniforms_are_deterministic_and_resize_in_one_logical_metric() {
        for time in [-5.0, START_TIME, 28.0, 67.0, 137.0] {
            let nominal = air_frame([320, 780], NOMINAL_TANK, time).bubbles;
            assert_eq!(nominal, air_frame([160, 390], NOMINAL_TANK, time).bubbles);
            assert_eq!(nominal, air_frame([320, 780], NOMINAL_TANK, time).bubbles);
            let min = air_frame([220, 320], [220.0, 320.0], time).bubbles;
            let tall = air_frame([682, 2560], [682.0, 2560.0], time).bubbles;
            let tall_narrow = air_frame([220, 2560], [220.0, 2560.0], time).bubbles;
            for i in 0..26 {
                assert_eq!(nominal[i][2..], min[i][2..]);
                assert_eq!(nominal[i][2..], tall[i][2..]);
                assert_eq!(min[i][0], tall_narrow[i][0]);
                assert_eq!(tall[i][1], tall_narrow[i][1]);
                let heights = [min[i][1], nominal[i][1], tall[i][1]];
                let rise_fraction = (heights[2] - heights[0]) / 7.0;
                assert!((0.0..=1.0).contains(&rise_fraction));
                assert!(
                    (heights[1] - heights[0] - rise_fraction * (460.0 / 320.0)).abs() < 0.000_002
                );
                if i >= 12 {
                    let slope = (tall[i][0] - min[i][0]) / (462.0 / 320.0);
                    assert!(
                        (nominal[i][0] - min[i][0] - slope * (100.0 / 320.0)).abs() < 0.000_002
                    );
                }
            }
        }
    }

    #[test]
    fn solar_palette_has_exact_anchors_and_smooth_saturated_transitions() {
        let day = SolarDay::FIXED_LOCAL;
        let sample = |at| solar_palette(day, at, 0.82);
        for (at, (palette, power)) in [
            (0.0, NIGHT),
            (day.rise, DAWN),
            (43200.0, DAY),
            (day.set, DUSK),
            (86400.0, NIGHT),
        ] {
            assert_eq!(sample(at), (colors(palette), power * 0.82));
        }
        let stops = day.stops();
        for at in stops {
            let (before, _) = sample(at - 1.0);
            let (after, _) = sample(at + 1.0);
            assert!(
                before
                    .iter()
                    .flatten()
                    .zip(after.iter().flatten())
                    .all(|(a, b)| (a - b).abs() < 0.000_01)
            );
        }
        for i in [0, 1, 3, 4] {
            let [a, b] = [stops[i], stops[i + 1]];
            let (middle, power) = sample(a.midpoint(b));
            assert_ne!(middle, sample(a).0);
            assert_ne!(middle, sample(b).0);
            assert!((power - sample(a).1.midpoint(sample(b).1)).abs() < 0.000_01);
            for rgb in &middle[..3] {
                let lo = rgb[0].min(rgb[1]).min(rgb[2]);
                let hi = rgb[0].max(rgb[1]).max(rgb[2]);
                assert!(lo / hi < 0.66 && hi > 0.7, "washed out wax: {rgb:?}");
            }
        }
    }

    #[test]
    fn customized_sunset_replaces_only_its_anchor_and_neighboring_fades() {
        let day = SolarDay::FIXED_LOCAL;
        let intensity = 0.82;
        let defaults = SolarLooks::default();
        let mut edited = defaults;
        edited[SolarPhase::Sunset] = SolarLook {
            colors: [0x365fff, 0xc980ea, 0xfc8291, 0x0f1543],
            brightness: 0.55,
        };
        let [_, _, _, end_day, sunset, start_night] = day.stops();
        let at = |looks: SolarLooks, time| looks.at(day, time, intensity);
        for time in [0.0, day.rise, 43200.0, end_day, start_night, 86400.0] {
            assert_eq!(at(edited, time), at(defaults, time));
        }
        assert_eq!(
            at(edited, sunset),
            edited[SolarPhase::Sunset].project(intensity)
        );
        for time in [end_day.midpoint(sunset), sunset.midpoint(start_night)] {
            assert_ne!(at(edited, time), at(defaults, time));
        }
        edited[SolarPhase::Sunset] = defaults[SolarPhase::Sunset];
        for time in (0..=86400).step_by(300) {
            assert_eq!(
                at(edited, time as f64),
                solar_palette(day, time as f64, intensity)
            );
        }
    }

    #[test]
    fn solar_wax_ends_and_glass_stay_distinct_throughout_the_day() {
        let hue_gap = |a: f32, b: f32| ((a - b + 3.0).rem_euclid(6.0) - 3.0).abs();
        for (palette, _) in [NIGHT, DAWN, DAY, DUSK] {
            let [bottom, _, top, glass] = colors(palette).map(hsv);
            assert!(hue_gap(bottom[0], top[0]) >= 0.7);
            assert!(hue_gap(bottom[0], glass[0]) >= 0.3);
            assert!(hue_gap(top[0], glass[0]) >= 0.7);
        }
        for minute in 0..=1440 {
            let (roles, _) = solar_palette(SolarDay::FIXED_LOCAL, f64::from(minute * 60), 0.82);
            let [bottom, _, top, glass] = roles.map(hsv);
            assert!(bottom[1] >= 0.5 && top[1] >= 0.5 && glass[1] >= 0.6);
            assert!(bottom[2].min(top[2]) - glass[2] >= 0.25);
        }
    }
}

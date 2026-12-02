use bytemuck::{Pod, Zeroable};

// World units of the drawing (one unit is 320 logical pixels), not fractions of a window.
// The shader only receives two-dimensional geometry; there is no ordering or depth.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Pod, Zeroable)]
pub struct Flow {
    pub bounds: [f32; 4], // center x, y; half-width scale, half-height
    // Blob: relative lean, crook, flare, waist.
    // Tether: world lean, pinch fraction, cap padding, world waist offset.
    // Split half: world lean, signed tip direction (±2), cap padding, recoil progress.
    pub contour: [f32; 4],
}

#[cfg(test)]
impl Flow {
    pub(crate) fn x_span(self) -> [f32; 2] {
        let [x, _, rx, _] = self.bounds;
        let [lean, crook, flare, waist] = self.contour;
        (0..=128).fold([f32::INFINITY, f32::NEG_INFINITY], |[lo, hi], step| {
            let t = step as f32 / 64.0 - 1.0;
            let belly = 1.0 - t * t;
            let center = x + rx * (lean * t + (crook + 0.33 * lean.clamp(-1.0, 1.0) * t) * belly);
            let pinch = (1.0 - ((t + 0.24 - 0.72 * flare) * 1.48).powi(2)).max(0.0);
            let w = rx
                * belly.sqrt()
                * (1.0 + flare * t - waist * pinch * pinch + 0.08 * crook.abs() * t * t);
            [lo.min(center - w), hi.max(center + w)]
        })
    }
}

// Two reservoirs, four parcels, the head and source sides of each tether,
// and bounded ejecta. Keep in sync with WGSL.
pub const PARCELS: usize = 4;
pub const SATELLITES: usize = 3;
pub const TETHER_START: usize = 2 + PARCELS;
pub const SOURCE_HALF_START: usize = TETHER_START + PARCELS;
pub const SATELLITE_START: usize = SOURCE_HALF_START + PARCELS;
pub const COUNT: usize = SATELLITE_START + SATELLITES;

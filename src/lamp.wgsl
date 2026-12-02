// A single luminous sheet of liquid wax. Geometry uses equal units on both axes, y up.
// The target stores display-encoded RGB, just like the approved WebGL canvas.
struct Flow {
    bounds: vec4f,  // world x, y, half-width, half-height
    contour: vec4f, // blob warp or tether profile (see flow.rs)
};

const FLOW_COUNT = 17u;
const TETHER_START = 6u;
const SOURCE_HALF_START = 10u;
const TETHER_END = 14u;

struct Scene {
    viewport: vec4f,
    optics: vec4f,
    colors: array<vec4f, 4>,
    bubbles: array<vec4f, 26>,
    currents: array<Flow, FLOW_COUNT>,
    grade: vec4f,
    head_strain: vec4f,
};
@group(0) @binding(0) var<uniform> scene: Scene;

@vertex fn vs(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    let p = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(p * 2.0 - vec2f(1.0), 0.0, 1.0);
}

fn palette(y: f32) -> vec3f {
    return mix(mix(scene.colors[0].rgb, scene.colors[1].rgb, smoothstep(.10, .54, y)), scene.colors[2].rgb, smoothstep(.49, .94, y));
}
fn sq(a: f32) -> f32 { return a * a; }
fn soft(x: f32, w: f32) -> f32 { return exp2(-sq(x / w)); }
fn sat(a: f32) -> f32 { return clamp(a, 0.0, 1.0); }
fn pigment(c: vec3f) -> vec3f { return c * c; }

fn tether_waist(neck: Flow) -> f32 {
    let pinch = neck.contour.y;
    // Carry some width through the working pull. Only the final pinch
    // converges to the original narrow break profile.
    let hold = .58 * pinch * (1.0 - smoothstep(.70, .90, pinch));
    return neck.bounds.z * .72 * (1.0 - pinch) * (1.0 + hold);
}
// Estimate signed world distance from a warped ellipse. The warp is a
// curved spine and changing width, not a surface normal or an extrusion.
fn flow_distance(delta: vec2f, size: vec2f, c: vec4f, pull: vec2f) -> f32 {
    var v = delta.y / size.y;
    var width_scale = 1.0;
    if (pull.x != 0.0) {
        // Inverse warp of the neck-facing half. Position, tangent and
        // curvature meet the untouched half at the equator. Keep the same
        // tangent beyond the tip for a continuous distance and glow falloff.
        let span = 1.0 + pull.x;
        let depth = max(0.0, v * pull.y) / span;
        let t = min(1.0, depth);
        let axial = sq(sq(t)) + 4.0 * max(0.0, depth - 1.0);
        v -= pull.y * pull.x * axial;
        // The inverse axial derivative trades width for length locally,
        // preserving the area of a deformed slice without resizing the nose.
        width_scale -= 4.0 * pull.x * t * t * t / span;
    }
    let t = clamp(v, -1.0, 1.0);
    let bend = c.y + .33 * clamp(c.x, -1.0, 1.0) * t;
    let belly = 1.0 - t * t;
    let spine = c.x * t + bend * belly;
    let waist = (t + .24 - .72 * c.z) * 1.48;
    let pinch = max(0.0, 1.0 - waist * waist);
    let shoulder = (1.0 + c.z * t - c.w * pinch * pinch + .08 * abs(c.y) * t * t) * width_scale;
    let u = (delta.x / size.x - spine) / shoulder;
    let r = length(vec2f(u, v));
    // Use the continuous cross-section metric for falloff. The exact warp
    // derivative jumps where the axial parameter is clamped beyond the tips;
    // feeding that derivative into emission draws false horizontal streaks.
    let metric = length(vec2f(u / (size.x * shoulder), v / size.y));
    return (r - 1.0) * max(.0001, r) / max(.0001, metric);
}

// Conservative support for flow_distance, whose metric is not Euclidean
// distance to the box. For r >= 1, distance >= (r - 1) * shortest_axis.
fn mass_glow_supported(delta: vec2f, size: vec2f, c: vec4f, pull: vec2f, reach: f32) -> bool {
    let span = 1.0 + pull.x;
    // Outside the strained tip the inverse warp continues at this slope.
    let slope = 1.0 - 4.0 * pull.x / span;
    let narrow = (1.0 - abs(c.z) - max(0.0, c.w)) * min(1.0, slope);
    let shortest_axis = min(size.x * narrow, size.y);
    if (shortest_axis <= 0.0 || slope <= 0.0) { return true; }
    let extra = reach / shortest_axis;
    let axial = select(1.0 + extra, span + extra / slope, delta.y * pull.y > 0.0);
    let wide = (1.0 + abs(c.z) + max(0.0, -c.w) + .08 * abs(c.y)) * max(1.0, slope);
    let spine = abs(c.x) + abs(c.y) + .33 * min(1.0, abs(c.x));
    return all(abs(delta) <= size * vec2f(spine + wide * (1.0 + extra), axial));
}

// A concave neck between two bearings, with short rounded ends buried in
// the masses. Neither the signed depth nor the halo uses the ellipse metric.
// Return signed distance and the local half-width used for emission.
fn tether_profile(delta: vec2f, size: vec2f, c: vec4f, waist_width: f32, source_sign: f32) -> vec2f {
    let span = max(.0001, size.y - c.z);
    let t = clamp(delta.y / span, -1.0, 1.0);
    let t2 = t * t;
    let spine = c.x * t * (1.5 - .5 * t2);
    let waist = clamp(c.w / span, -.83, .83);
    let run = select(1.0 - waist, 1.0 + waist, t < waist);
    let u = (t - waist) / run;
    let u2 = sq(u);
    let source_side = u * source_sign > 0.0;
    // The uploaded bridge can be 70% of the head's radius. Keep its
    // buried flare below the head's equator instead of giving the bridge
    // its own, wider silhouette. The waist and its stretch are unchanged.
    let shoulder = select(1.10, 1.28, source_side) * size.x - waist_width;
    // The reservoir already has a rounded lip. Do not give the connector
    // its own shoulder there: flare monotonically into the buried root.
    let curve = select(u2 * (2.0 - u2), sq(u2) * u2, source_side);
    let curve_slope = select(4.0 * u * (1.0 - u2), 6.0 * u * sq(u2), source_side);
    let flare = waist_width + shoulder * curve;
    // Ease the connector back into the body before its buried bearing.
    // This also avoids a wide cap competing with the head in the union.
    let burial_start = select(.75, .77, source_side);
    let burial_run = 1.0 - burial_start;
    let bury = sat((abs(u) - burial_start) / burial_run);
    let visibility = 1.0 - .72 * bury * bury * bury * (10.0 + bury * (6.0 * bury - 15.0));
    let width = flare * visibility;
    let across = delta.x - spine;
    let excess = max(0.0, abs(delta.y) - span);
    // Both side tangents flatten at the caps. Use a world-space axial
    // distance there, never an extrapolation of the thin sides.
    let cap = min(width, c.z);
    let axial = excess * (width / max(.0001, cap));
    let side = across * inverseSqrt(max(.00000001, sq(across) + sq(.20 * width)));
    let width_slope = shoulder * curve_slope * visibility
        - flare * (.72 * 30.0 / burial_run) * sq(bury * (1.0 - bury)) * sign(u);
    let slope = (1.5 * c.x * (1.0 - t2) + side * width_slope / run) / span;
    let side_distance = length(vec2f(across, axial)) - width;
    // Correct the normal near the contour only. A short recoiling neck can
    // have a steep shoulder; applying its local slope in open liquid makes
    // far-away pixels look adjacent and falsely joins them to a body.
    let slope2 = sq(slope);
    let normal_scale = inverseSqrt(1.0 + slope2 / (1.0 + slope2));
    let distance = side_distance * mix(normal_scale, 1.0, smoothstep(.01, .08, side_distance));
    return vec2f(distance, width);
}

// Once severed, each half has one buried bearing and one pointed tip. The
// tip has no bulb or cap that could travel with the wrong mass.
fn recoil_profile(delta: vec2f, size: vec2f, c: vec4f) -> vec2f {
    let span = max(.0001, size.y - c.z);
    let toward_tip = delta.y * sign(c.y);
    let u = sat(.5 + .5 * toward_tip / span);
    let spine = c.x * (2.0 * smoothstep(0.0, 1.0, u) - 1.0) * sign(c.y);
    let width = size.x * sq(1.0 - sq(u));
    let root_axial = max(0.0, -toward_tip - span) * max(1.0, size.x / max(.0001, c.z));
    let tip_axial = max(0.0, toward_tip - span);
    let distance = length(vec2f(delta.x - spine, root_axial + tip_axial)) - width;
    return vec2f(distance, width);
}

fn reservoir_edges(pool: Flow, v: f32) -> vec2f {
    let c = pool.contour;
    let belly = 1.0 - v * v;
    let spine = c.x * v + (c.y + .33 * clamp(c.x, -1.0, 1.0) * v) * belly;
    let pinch = max(0.0, 1.0 - sq((v + .24 - .72 * c.z) * 1.48));
    let width = sqrt(belly) * (1.0 + c.z * v - c.w * sq(pinch) + .08 * abs(c.y) * v * v);
    return pool.bounds.x + pool.bounds.z * (vec2f(spine) + vec2f(-width, width));
}

fn draw_end(neck: Flow, snapped: bool) -> vec2f {
    let span = max(.0001, neck.bounds.w - neck.contour.z);
    if (snapped) {
        return neck.bounds.xy + sign(neck.contour.y) * vec2f(neck.contour.x, span);
    }
    let waist = clamp(neck.contour.w / span, -.83, .83);
    return neck.bounds.xy + vec2f(neck.contour.x * waist * (1.5 - .5 * sq(waist)), waist * span);
}

// The source's facing contour continues to the waist as one interval. It
// never draws the closed pool lip plus a second bulb over that lip.
fn reservoir_draw(p: vec2f, pool: Flow, tip: vec2f, direction: f32, waist_width: f32, snapped: bool) -> vec2f {
    let v = direction * (p.y - pool.bounds.y) / pool.bounds.w;
    let seam = .52;
    let v_end = direction * (tip.y - pool.bounds.y) / pool.bounds.w;
    let run = max(.001, v_end - seam);
    let start = reservoir_edges(pool, direction * seam);
    let tip_edges = tip.x + vec2f(-waist_width, waist_width);
    let slope = (reservoir_edges(pool, direction * (seam + .005))
        - reservoir_edges(pool, direction * (seam - .005))) / .01;
    // Each edge matches the reservoir tangent. A rational remap lets the
    // same monotone taper cover a short or long pull without overshooting.
    let delta = tip_edges - start;
    let k = clamp(3.0 * abs(delta) / max(vec2f(.001), abs(slope) * run), vec2f(.12), vec2f(10.0));
    let t = sat((v - seam) / run);
    let remain = k * (1.0 - t) / (k * (1.0 - t) + t);
    let edge = tip_edges - delta * remain * remain * remain;
    let width = .5 * (edge.y - edge.x);
    let axial = max(0.0, direction * (p.y - tip.y));
    let gap = length(vec2f(p.x - .5 * (edge.x + edge.y), axial)) - width;
    let rest = flow_distance(p - pool.bounds.xy, pool.bounds.zw, pool.contour, vec2f(0.0));
    let retract = select(1.0, smoothstep(1.0, 1.28, v_end), snapped);
    let d = mix(rest, gap, smoothstep(seam, seam + .12, v) * retract);
    return vec2f(d, width);
}

fn outgoing_draw(slot: u32, pool: Flow, direction: f32, pitch: vec2f) -> bool {
    let head = scene.currents[2u + slot];
    let neck = scene.currents[TETHER_START + slot];
    let width = tether_waist(neck);
    let waist_y = draw_end(neck, false).y;
    return abs(neck.contour.y) <= 1.0 && head.bounds.z > 0.0
        && width >= .92 * pitch.x && neck.bounds.w >= .92 * pitch.y
        && direction * (head.bounds.y - neck.bounds.y) > 0.0
        && direction * (waist_y - pool.bounds.y) > 1.02 * pool.bounds.w;
}

fn recoiling_draw(slot: u32, direction: f32) -> bool {
    let half = scene.currents[SOURCE_HALF_START + slot];
    return half.bounds.z > 0.0 && direction * half.contour.y > 1.0;
}

fn source_draw_slot(i: u32, pitch: vec2f) -> u32 {
    let pool = scene.currents[i];
    let direction = select(1.0, -1.0, i == 1u);
    if (pool.bounds.z <= 0.0 || pool.bounds.w <= 0.0) { return FLOW_COUNT; }
    if (outgoing_draw(i, pool, direction, pitch)) { return TETHER_START + i; }
    if (outgoing_draw(i + 2u, pool, direction, pitch)) { return TETHER_START + i + 2u; }
    if (recoiling_draw(i, direction)) { return SOURCE_HALF_START + i; }
    if (recoiling_draw(i + 2u, direction)) { return SOURCE_HALF_START + i + 2u; }
    return FLOW_COUNT;
}

struct Wax {
    distance: f32,
    radiance: vec3f,
    bloom: vec3f,
};

// Use the same falloff for the pool, traveling wax, and local strand. Scale
// the strand by its thickness, not the length of its bounding box.
fn wax_glow(gap: f32, scale: f32, gain: vec2f, spread: f32, wide_gain: f32) -> f32 {
    let r = gap / scale;
    let reach = .74 * spread;
    let core = gain.x * exp2(-r / .145) * (1.0 - smoothstep(.44, .66, r));
    let tail = .61 * exp2(-r / (.076 * spread)) + .39 * exp2(-r / (.29 * spread));
    return core + .265 * wide_gain * gain.y * tail * (1.0 - smoothstep(.64 * reach, reach, r));
}

fn emitter_gain(radius: f32, strength: f32, core: f32) -> vec2f {
    return vec2f(core * strength, max(.36 * strength, smoothstep(.045, .24, radius)));
}

fn liquid_wax(p: vec2f, pitch: vec2f, scatter: bool) -> Wax {
    let time = scene.viewport.z;
    let floor = .080 + .017 * sin(p.x * 8.1 + time * .29) + .014 * sin(p.x * 17.3 - time * .49);
    let bed = p.y - floor;
    var closest = bed;
    var second = 1e3;
    var radiance = vec3f(0.0);
    var bloom = vec3f(0.0);
    let glow_spread = scene.grade.z;
    let bloom_gain = smoothstep(1.0, 3.0, glow_spread);
    let core_gain = select(.32, .060, scene.grade.y > .5);
    let bloom_reach = .74 * glow_spread;
    if (scatter) {
        radiance = pigment(scene.colors[0].rgb) * (.135 * soft(bed, .105) + .059 * soft(bed, .245));
    }
    let base_draw = source_draw_slot(0u, pitch);
    let crown_draw = source_draw_slot(1u, pitch);
    for (var i = 0u; i < FLOW_COUNT; i++) {
        let body = scene.currents[i];
        let size = body.bounds.zw;
        if (size.x <= 0.0 || size.y <= 0.0) { continue; }
        let delta = p - body.bounds.xy;
        // The contour and its soft support travel independently of the crop.
        let contour = body.contour;
        let tether = i >= TETHER_START && i < TETHER_END;
        let recoil = tether && abs(contour.y) > 1.0;
        let source_index = i % 2u;
        let source_sign = select(1.0, -1.0, source_index == 1u);
        let owned = select(base_draw, crown_draw, source_index == 1u);
        let from_pool = i < 2u && owned < FLOW_COUNT;
        let source_recoil = owned >= SOURCE_HALF_START && owned < TETHER_END;
        var tip = vec2f(0.0);
        var owns_contour = true;
        if (from_pool || owned == i) {
            if (source_recoil && !from_pool) { continue; }
            tip = draw_end(scene.currents[owned], source_recoil);
            owns_contour = source_recoil || ((source_sign * (p.y - tip.y) <= 0.0) == from_pool);
            if (!owns_contour && !scatter) { continue; }
        }
        var pull = vec2f(0.0);
        if (i >= 2u && i < TETHER_START) {
            pull = vec2f(scene.head_strain[i - 2u], select(-1.0, 1.0, i % 2u == 1u));
        }
        let lean = select(abs(contour.x) * size.x, abs(contour.x), tether);
        let limits = vec2f(2.12 * size.x + lean, size.y * (1.0 + max(0.0, pull.x)));
        let y_bound = select(abs(delta.y) - limits.y, max(-source_sign * delta.y - limits.y, source_sign * (p.y - tip.y)), from_pool);
        let outside = max(abs(delta.x) - limits.x, y_bound);
        let close_support = owns_contour && outside <= select(.12, .75, scatter);
        let radius = min(size.x, size.y);
        // Independent of the neck's one-sided contour ownership.
        let mass_support = scatter && !tether && mass_glow_supported(delta, size, contour, pull, bloom_reach);
        let strand_support = scatter && (tether || from_pool) && outside < .75;
        if (!close_support && !mass_support && !strand_support) { continue; }
        // Fade the pinched waist out of the field, including contact, before
        // its cross-section disappears into a single sampled column.
        let waist_width = select(size.x, tether_waist(body), tether && !recoil);
        let footprint = min(waist_width / pitch.x, size.y / pitch.y);
        let coverage = smoothstep(.12, .92, footprint);
        if (coverage <= 0.0) { continue; }
        var d = 1e3;
        var local_width = 0.0;
        if (from_pool && (close_support || strand_support)) {
            let width = select(tether_waist(scene.currents[owned]), 0.0, source_recoil);
            let profile = reservoir_draw(p, body, tip, source_sign, width, source_recoil);
            d = profile.x;
            local_width = profile.y;
        } else if (tether) {
            var profile: vec2f;
            if (recoil) {
                profile = recoil_profile(delta, size, contour);
            } else {
                let head = scene.currents[2u + (i - TETHER_START) % 4u].bounds;
                let source_sign = select(0.0, sign(body.bounds.y - head.y), head.z > 0.0);
                var sample_delta = delta;
                if (owned == i && !owns_contour) { sample_delta.y = tip.y - body.bounds.y; }
                profile = tether_profile(sample_delta, size, contour, waist_width, source_sign);
                if (owned == i && !owns_contour) {
                    profile.x = length(vec2f(max(0.0, profile.x), delta.y - sample_delta.y));
                }
            }
            d = profile.x;
            // A long filament is not a large emitter. Scale both halo widths
            // and brightness with its local cross-section, not its length.
            local_width = profile.y;
        } else if (!from_pool) {
            d = flow_distance(delta, size, contour, pull);
        }
        if (coverage < 1.0) {
            d = mix(max(d, -min(size.x, size.y)), d, coverage) + (1.0 - coverage) * .19;
        }
        if (close_support) {
            second = min(second, max(closest, d));
            closest = min(closest, d);
        }
        if (strand_support && local_width > .004) {
            var weight = 1.0;
            if (from_pool) {
                // Only the drawn extension is additional wax. Fade it out
                // as the resting pool takes over on recoil.
                weight *= smoothstep(.52, 1.12, source_sign * delta.y / size.y);
                // The wide shoulder is supplied by the reservoir. The extra
                // emitter cannot carry more wax than the connecting strand.
                local_width = min(local_width, scene.currents[owned].bounds.z);
                if (source_recoil) { weight *= smoothstep(1.0, 1.28, source_sign * (tip.y - body.bounds.y) / size.y); }
            }
            if (!source_recoil && (from_pool || owned == i)) {
                let head_weight = smoothstep(-.08, .08, source_sign * (p.y - tip.y));
                weight *= select(head_weight, 1.0 - head_weight, from_pool);
            }
            let scale = clamp(3.0 * local_width, .2, .55);
            let strength = smoothstep(.004, .085, local_width);
            let gain = emitter_gain(local_width, strength, core_gain);
            // Cross-section can change discontinuously when one neck becomes
            // two recoil contours. Carry the last pinched optical weight into
            // both halves, then recover with returned wax (not a wall clock).
            var neck = body;
            if (from_pool) { neck = scene.currents[owned]; }
            let openness = select(1.0 - smoothstep(.60, .92, neck.contour.y),
                smoothstep(0.0, .55, neck.contour.w), abs(neck.contour.y) > 1.0);
            weight *= mix(.18, 1.0, openness);
            let e = wax_glow(max(0.0, d), scale, gain, glow_spread, bloom_gain);
            let dye = pigment(palette(sat(p.y / scene.optics.z)));
            bloom += mix(dye, vec3f(.99, .39, .235), .10) * e * weight * coverage
                * (1.0 - smoothstep(.55, .75, outside));
        }
        if (mass_support) {
            // The thick pool carries its own light through the draw; don't
            // turn the extended, tapering neck into a wide area emitter.
            var bloom_distance = d;
            if (from_pool) {
                bloom_distance = flow_distance(delta, size, contour, vec2f(0.0));
            }
            let gap = max(0.0, bloom_distance);
            if (gap < bloom_reach) {
                let strength = smoothstep(.005, .14, sqrt(size.x * size.y));

                let glow_y = sat(body.bounds.y / scene.optics.z);
                let halo_color = mix(pigment(palette(glow_y)), vec3f(.99, .39, .235), .10);
                let scale = mix(.22, 1.0, smoothstep(.015, .075, radius));
                let energy = coverage * wax_glow(gap, scale, emitter_gain(radius, strength, core_gain), glow_spread, bloom_gain);
                bloom += halo_color * energy;
            }
        }
    }
    // A symmetric contact blend closes the neck between approaching shapes.
    // The whole connected surface uses the same pigment, never an overlaid face.
    let join = .155;
    let blend = sat(1.0 - (second - closest) / join);
    // Keep the contact strength at equal distances, but fade its curvature
    // to zero as it meets the unblended body contour.
    return Wax(closest - .25 * join * blend * blend * blend * (2.0 - blend), radiance, bloom);
}

// Quadratic B-spline footprint. Across pixel centers the weights sum to one
// even when the point crosses a pixel corner.
fn pixel_splat(delta: vec2f) -> f32 {
    let d = abs(delta);
    let tail = max(vec2f(0.0), vec2f(1.5) - d);
    let w = select(.5 * tail * tail, vec2f(.75) - d * d, d < vec2f(.5));
    return w.x * w.y;
}

// Air sits behind wax, independently of the forward scattering above.
fn air_optics(p: vec2f, pitch: vec2f, heater: f32) -> vec2f {
    let pixel_width = max(pitch.x, pitch.y);
    let filter_radius = .55 * pixel_width;
    let filter_r2 = sq(filter_radius);
    var highlights = 0.0;
    var shadows = 0.0;
    for (var i = 0u; i < 26u; i++) {
        let b = scene.bubbles[i];
        let delta = p - b.xy;
        // Enclose both the sheared, prefiltered lens and the subpixel splat.
        let reach = max(vec2f(1.8 * (b.z + filter_radius)), 1.5 * pitch);
        if (any(abs(delta) > reach)) { continue; }
        let r2 = sq(b.z);
        let filtered_r2 = r2 + filter_r2;
        let uv = delta * inverseSqrt(filtered_r2);
        let glass = i >= 22u;
        let glint = i >= 12u && !glass;
        let seed = fract(f32(i) * .618034) - .5;
        let stretch = select(select(1.0, 1.23 + .20 * seed, glint), 1.10 + .19 * seed, glass);
        let q = vec2f((uv.x - b.w * uv.y) * stretch, uv.y);
        let lens = dot(q, q);
        let support = 1.0 - smoothstep(1.0, 2.2, lens);
        let area = r2 / filtered_r2;
        let radius_px = b.z / pixel_width;
        let resolved = smoothstep(.50, 1.15, radius_px);

        var lit: f32;
        var shade: f32;
        if (glass) {
            // Air lenses catch short opposing arcs. Their centers tint the
            // liquid instead of filling in as another bright solid droplet.
            let angle = 2.36 + 2.0 * seed + .48 * b.w;
            let key = vec2f(cos(angle), sin(angle));
            let facing = dot(q, key);
            let arc = soft(lens - .83, .24 + .08 * seed);
            let bright = smoothstep(.32, .85, facing);
            let return_arc = smoothstep(.40, .91, -facing);
            lit = arc * (.34 * bright + .104 * return_arc) * (1.0 + .46 * seed);
            shade = .26 * (1.0 - smoothstep(.22, .94, lens)) * sat(.63 - .38 * facing);
        } else if (glint) {
            // Broken, off-center glints in drifting air; the slot picks the
            // orientation so crossing the viewport center never flips them.
            let angle = 6.2831853 * seed + .32 * b.w;
            let normal = vec2f(cos(angle), sin(angle));
            let along = dot(q, vec2f(-normal.y, normal.x));
            let across = dot(q, normal);
            let seam = soft(across - (.58 - .46 * sq(along)), .18);
            lit = seam * (.226 * soft(along - .38, .24) + .108 * soft(along + .40, .18));
            shade = .091 * (1.0 - smoothstep(.10, .89, lens)) * sat(.52 - .43 * across);
        } else if (i >= 6u) {
            let key = vec2f(-.78 + .30 * seed + .36 * b.w, .61 + .24 * seed);
            let facing = smoothstep(.14, .86, dot(q, key));
            let offset = q - key * .62;
            let dark_offset = q + key * .24;
            lit = (.237 + .090 * seed) * soft(lens - .78, .27 + .06 * seed) * facing
                + .124 * exp2(-16.0 * dot(offset, offset));
            shade = .24 * (1.0 - smoothstep(.13, .79, dot(dark_offset, dark_offset)));
        } else {
            // Tiny inclusions read as pinpoint reflections, not little donuts.
            let offset = q - vec2f(-.15 + .24 * seed, .16 - .14 * seed);
            lit = (.136 + .054 * seed) * exp2(-dot(offset * vec2f(4.8, 6.2), offset));
            shade = .025 * (1.0 - smoothstep(.14, .65, lens));
        }
        // Below the resolved-lens scale, distribute energy by exact raster
        // weights and let total brightness fall with the physical pixel area.
        let spark = .105 * sq(radius_px) * pixel_splat(delta / pitch);
        highlights += (.82 + .85 * heater) * mix(spark, area * support * lit, resolved);
        shadows += area * resolved * shade;
    }
    return vec2f(highlights, shadows);
}

@fragment fn fs_lamp(@builtin(position) pixel: vec4f) -> @location(0) vec4f {
    let dims = scene.viewport.xy;
    let frag = vec2f(pixel.x, dims.y - pixel.y); // match GL's bottom-left pixel centers
    let uv = frag / dims;
    let tank = scene.optics.yz;
    // Raster resolution (including HiDPI and render caps) only sets how
    // densely the live tank is sampled. One world unit is 320 logical pixels.
    let pitch = tank / dims;
    let p = (frag - vec2f(.5 * dims.x, 0.0)) * pitch;
    let x = p.x;
    let y = p.y / scene.optics.w;
    let glow = scene.optics.x;

    let dye = pigment(palette(uv.y));
    let base = pigment(scene.colors[0].rgb);
    let tint = pigment(scene.colors[3].rgb);
    let solar_glass = scene.grade.y > .5;
    let light = mix(select(dye, tint, solar_glass), vec3f(1.0, .96, .81), .18);
    let heater = soft(y - .017, .20) * soft(x + .045, .53);
    let liquid = vec3f(.006, .004, .007)
        + tint * (select(.21, .36, solar_glass) + .075 * soft(x + .09, .51))
        + dye * select(.024, .002, solar_glass) + base * (select(.063, .009, solar_glass) * heater);
    let field = liquid_wax(p, pitch, glow > 0.0);
    let aa = clamp(fwidth(field.distance) * .69, .0015, .023);
    let wax_alpha = 1.0 - smoothstep(-aa, aa, field.distance);
    let air = air_optics(p, pitch, heater);
    // Let wax glow along its contour without washing its pigment over the whole tank.
    let near_wax = 1.0 - smoothstep(.008, .10, field.distance);
    let spill = select(1.0, mix(.035, .50, near_wax), solar_glass);
    // Bloom is explicit reach, not extra contour light under the solar spill gate.
    let haze = glow * (field.radiance * spill + field.bloom * select(1.0, .78, solar_glass)
        + base * (select(.027, .004, solar_glass) * heater));
    let lit_liquid = liquid + light * air.x - liquid * min(.25, air.y)
        + haze / (1.0 + 1.38 * dot(haze, vec3f(.2126, .7152, .0722)));
    // Illuminated wax, not a hard-lit surface. A broad transmission term
    // stops the faces reading as flat cutouts, with no specular rim or stripe.
    let thermal = mix(dye, vec3f(.99, .70, .42), .18);
    let depth = smoothstep(0.0, .49, -field.distance);
    let up_light = 1.0 - smoothstep(.02, .77, uv.y);
    let wax = dye * (1.41 + .24 * depth + .23 * up_light + .46 * heater)
        + thermal * (.28 + .33 * heater);
    let col = mix(lit_liquid, wax, wax_alpha);
    let dither = fract(52.9829189 * fract(dot(frag, vec2f(.06711056, .00583715)))) - .5;
    let radiance = max(vec3f(0.0), col) * scene.viewport.w * 1.28;
    var encoded = sqrt(vec3f(1.0) - exp2(-2.0 * radiance));
    if (scene.grade.x > 1.0) {
        // The display shoulder compresses channel differences. Expand them
        // around encoded luma, with a common gain so no channel clips or
        // changes the hue on its own. Leave a little room for dithering.
        let luma = dot(encoded, vec3f(.2126, .7152, .0722));
        let chroma = encoded - vec3f(luma);
        let hi = max(chroma.r, max(chroma.g, chroma.b));
        let lo = -min(chroma.r, min(chroma.g, chroma.b));
        let room = min((.995 - luma) / max(hi, .000001), (luma - .005) / max(lo, .000001));
        let gain = 1.0 + min(scene.grade.x - 1.0, max(room - 1.0, 0.0) * .94);
        encoded = vec3f(luma) + chroma * gain;
    }
    return vec4f(clamp(encoded + vec3f(dither * .004), vec3f(0.0), vec3f(1.0)), 1.0);
}

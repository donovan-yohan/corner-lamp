// A single luminous sheet of liquid wax. Geometry uses equal units on both axes, y up.
// The target stores display-encoded RGB, just like the approved WebGL canvas.
struct Flow {
    bounds: vec4f,  // world x, y, half-width, half-height
    contour: vec4f, // lean, crook, flare, waist
};

const FLOW_COUNT = 13u;
const TETHER_START = 6u;
const TETHER_END = 10u;

struct Scene {
    viewport: vec4f,
    optics: vec4f,
    colors: array<vec4f, 4>,
    bubbles: array<vec4f, 26>,
    currents: array<Flow, FLOW_COUNT>,
    grade: vec4f,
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
// Estimate signed world distance from a warped ellipse. The warp is a
// curved spine and changing width, not a surface normal or an extrusion.
fn flow_distance(delta: vec2f, size: vec2f, c: vec4f) -> f32 {
    let v = delta.y / size.y;
    let t = clamp(v, -1.0, 1.0);
    let bend = c.y + .33 * clamp(c.x, -1.0, 1.0) * t;
    let belly = 1.0 - t * t;
    let spine = c.x * t + bend * belly;
    let waist = (t + .24 - .72 * c.z) * 1.48;
    let pinch = max(0.0, 1.0 - waist * waist);
    let shoulder = 1.0 + c.z * t - c.w * pinch * pinch + .08 * abs(c.y) * t * t;
    let u = (delta.x / size.x - spine) / shoulder;
    let r = length(vec2f(u, v));
    // Use the continuous cross-section metric for falloff. The exact warp
    // derivative jumps where the axial parameter is clamped beyond the tips;
    // feeding that derivative into emission draws false horizontal streaks.
    let metric = length(vec2f(u / (size.x * shoulder), v / size.y));
    return (r - 1.0) * max(.0001, r) / max(.0001, metric);
}

struct Wax {
    distance: f32,
    radiance: vec3f,
};

fn liquid_wax(p: vec2f, pitch: vec2f, scatter: bool) -> Wax {
    let time = scene.viewport.z;
    let floor = .080 + .017 * sin(p.x * 8.1 + time * .29) + .014 * sin(p.x * 17.3 - time * .49);
    let bed = p.y - floor;
    var closest = bed;
    var second = 1e3;
    var radiance = vec3f(0.0);
    if (scatter) {
        radiance = pigment(scene.colors[0].rgb) * (.135 * soft(bed, .105) + .059 * soft(bed, .245));
    }
    for (var i = 0u; i < FLOW_COUNT; i++) {
        let body = scene.currents[i];
        let size = body.bounds.zw;
        if (size.x <= 0.0 || size.y <= 0.0) { continue; }
        let delta = p - body.bounds.xy;
        // The contour and its soft support travel independently of the crop.
        var contour = body.contour;
        if (i >= TETHER_START && i < TETHER_END) { contour.x /= size.x; }
        let limits = vec2f((2.12 + abs(contour.x)) * size.x, size.y);
        let outside = max(abs(delta.x) - limits.x, abs(delta.y) - limits.y);
        if (outside > select(.12, .75, scatter)) { continue; }
        // A vanishingly thin ellipse can have an arbitrarily deep sampled
        // centerline even when its cross-section has no pixel coverage.
        // Fade it out of the field, including contact, before it aliases.
        let footprint = min(size.x / pitch.x, size.y / pitch.y);
        let coverage = smoothstep(.12, .92, footprint);
        if (coverage <= 0.0) { continue; }
        var d = flow_distance(delta, size, contour);
        if (coverage < 1.0) {
            d = mix(max(d, -min(size.x, size.y)), d, coverage) + (1.0 - coverage) * .19;
        }
        second = min(second, max(closest, d));
        closest = min(closest, d);
        if (scatter && d < .68) {
            let gap = max(0.0, d);
            let taper = (1.0 - smoothstep(.45, .68, gap)) * (1.0 - smoothstep(.55, .75, outside));
            let dye = pigment(palette(body.bounds.y / scene.optics.z));
            let glow_color = mix(dye, vec3f(.99, .39, .235), .10);
            // A close halo hugs the actual silhouette. A wider, softer lobe
            // falls into the surrounding liquid; emitters add in open space.
            let energy = .252 * soft(gap, .138) + .071 * soft(gap, .315);
            radiance += glow_color * energy * taper * coverage * smoothstep(.015, .14, sqrt(size.x * size.y));
        }
    }
    // A symmetric contact blend closes the neck between approaching shapes.
    // The whole connected surface uses the same pigment, never an overlaid face.
    let join = .155;
    let blend = sat(1.0 - (second - closest) / join);
    return Wax(closest - .25 * join * blend * blend, radiance);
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
    let haze = glow * (field.radiance * spill + base * (select(.027, .004, solar_glass) * heater));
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

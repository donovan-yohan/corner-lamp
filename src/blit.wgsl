// Source is exclusively the app's base scene texture, never the UI or surface.
@group(0) @binding(0) var artwork: texture_2d<f32>;
@group(0) @binding(1) var linear_sampler: sampler;

struct Vertex {
    @builtin(position) clip: vec4f,
    @location(0) uv: vec2f,
};

@vertex fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(uv * vec2f(2.0, -2.0) + vec2f(-1.0, 1.0), 0.0, 1.0), uv);
}

@fragment fn feed(v: Vertex) -> @location(0) vec4f {
    // 4×4 stratified filter within each output pixel's normalized footprint.
    // Derivatives measure the output footprint, not a change in lamp aspect.
    let footprint = abs(vec2f(dpdx(v.uv.x), dpdy(v.uv.y)));
    var total = vec4f(0.0);
    for (var y = 0u; y < 4u; y++) {
        for (var x = 0u; x < 4u; x++) {
            let offset = (vec2f(f32(x), f32(y)) + vec2f(.5)) * .25 - vec2f(.5);
            total += textureSampleLevel(artwork, linear_sampler, v.uv + offset * footprint, 0.0);
        }
    }
    return total / 16.0;
}

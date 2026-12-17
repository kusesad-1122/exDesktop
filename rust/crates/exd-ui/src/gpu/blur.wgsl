// Dual Kawase sampling uses linear filtering in a linear-light render target.
struct Params {
    inverse_source: vec2<f32>,
    dimensions: vec2<f32>,
    tint: vec4<f32>,
    radius: f32,
    intensity: f32,
    // Size of the guard band surrounding the panel.
    pad: vec2<f32>,
}

@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var bilinear: sampler;
@group(0) @binding(2) var<uniform> p: Params;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn fullscreen(@builtin(vertex_index) id: u32) -> Vertex {
    let uv = vec2<f32>(f32((id << 1u) & 2u), f32(id & 2u));
    return Vertex(vec4<f32>(uv * vec2<f32>(2., -2.) + vec2<f32>(-1., 1.), 0., 1.), uv);
}

fn read(uv: vec2<f32>) -> vec3<f32> {
    return textureSample(source, bilinear, uv).rgb;
}

@fragment
fn downsample(v: Vertex) -> @location(0) vec4<f32> {
    let d = p.inverse_source * 1.5;
    let uv = v.uv;
    let center = read(uv) * 4.;
    let corners = read(uv + d) + read(uv - d)
        + read(uv + vec2<f32>(d.x, -d.y)) + read(uv + vec2<f32>(-d.x, d.y));
    return vec4<f32>((center + corners) * 0.125, 1.);
}

@fragment
fn upsample(v: Vertex) -> @location(0) vec4<f32> {
    let src = p.dimensions + 2. * p.pad;
    let uv = (v.uv * p.dimensions + p.pad) / src;
    let d = p.inverse_source * 1.25;
    let diagonals = read(uv + d) + read(uv - d)
        + read(uv + vec2<f32>(d.x, -d.y)) + read(uv + vec2<f32>(-d.x, d.y));
    let cardinals = read(uv + vec2<f32>(d.x * 2., 0.))
        + read(uv - vec2<f32>(d.x * 2., 0.))
        + read(uv + vec2<f32>(0., d.y * 2.))
        + read(uv - vec2<f32>(0., d.y * 2.));
    let filtered = (diagonals * 2. + cardinals) / 12.;
    let half_size = p.dimensions * 0.5;
    let r = min(p.radius, min(half_size.x, half_size.y));
    let q = abs((v.uv - 0.5) * p.dimensions) - (half_size - r);
    let distance = length(max(q, vec2<f32>(0.))) + min(max(q.x, q.y), 0.) - r;
    let mask = 1. - smoothstep(-0.75, 0.75, distance);
    return vec4<f32>(mix(filtered, p.tint.rgb, p.intensity), mask);
}

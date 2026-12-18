struct Params {
    shape: vec4<f32>, // viewport width, height, radius, progress
    crop: vec4<f32>, // normalized image coverage, NV12 flag, BT.709 flag
    levels: vec4<f32>, // Y offset, Y gain, chroma scale, sRGB target flag
};

@group(0) @binding(0) var luma_or_rgba: texture_2d<f32>;
@group(0) @binding(1) var chroma: texture_2d<f32>;
@group(0) @binding(2) var bilinear: sampler;
@group(0) @binding(3) var<uniform> params: Params;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> Vertex {
    let uv = vec2<f32>(f32(i & 1u) * 2.0, f32(i >> 1u) * 2.0);
    return Vertex(vec4<f32>(2.0 * uv.x - 1.0, 1.0 - 2.0 * uv.y, 0.0, 1.0), uv);
}

fn linearize(srgb: vec3<f32>) -> vec3<f32> {
    return select(srgb / 12.92, pow((srgb + 0.055) / 1.055, vec3<f32>(2.4)),
        srgb > vec3<f32>(0.04045));
}

@fragment
fn fs(in: Vertex) -> @location(0) vec4<f32> {
    let size = params.shape.xy;
    let dist_from_center = (in.uv - 0.5) * size;
    let radius = min(params.shape.z, min(size.x, size.y) * 0.5);
    let d = abs(dist_from_center) - size * 0.5 + radius;
    let distance = length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - radius;
    let mask = clamp(0.5 - distance, 0.0, 1.0);
    let uv = (in.uv - 0.5) * params.crop.xy + 0.5;
    let pixel = textureSample(luma_or_rgba, bilinear, uv);
    var color = pixel;
    if params.crop.z > 0.5 {
        let y = (pixel.r - params.levels.x) * params.levels.y;
        let uv_plane = (textureSample(chroma, bilinear, uv).rg - 128.0 / 255.0) * params.levels.z;
        let c601 = vec3<f32>(1.402 * uv_plane.y, -0.344136 * uv_plane.x - 0.714136 * uv_plane.y, 1.772 * uv_plane.x);
        let c709 = vec3<f32>(1.5748 * uv_plane.y, -0.187324 * uv_plane.x - 0.468124 * uv_plane.y, 1.8556 * uv_plane.x);
        let rgb = clamp(vec3<f32>(y) + select(c601, c709, params.crop.w > 0.5), vec3<f32>(0.0), vec3<f32>(1.0));
        color = vec4<f32>(select(rgb, linearize(rgb), params.levels.w > 0.5), 1.0);
    }
    if params.shape.w >= 0.0 {
        let outer = min(size.x, size.y) * 0.5 - 1.5;
        let ring = 1.0 - smoothstep(0.5, 1.8, abs(length(dist_from_center) - outer));
        let angle = atan2(dist_from_center.x, -dist_from_center.y) / 6.2831853;
        let amount = select(angle + 1.0, angle, angle >= 0.0);
        let strength = select(0.30, 0.95, amount <= params.shape.w);
        color = vec4<f32>(mix(color.rgb, vec3<f32>(1.0), ring * strength), color.a);
    }
    return vec4<f32>(color.rgb, color.a * mask);
}

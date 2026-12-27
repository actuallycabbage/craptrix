// Shrinks a linear-light source and encodes it for display.

@group(0) @binding(0) var video: texture_2d<f32>;
@group(0) @binding(1) var video_sampler: sampler;

struct Vertex {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
}

@vertex
fn fullscreen(@builtin(vertex_index) i: u32) -> Vertex {
    let xy = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Vertex(vec4f(xy * 2.0 - 1.0, 0.0, 1.0), vec2f(xy.x, 1.0 - xy.y));
}

@fragment
fn encode(in: Vertex) -> @location(0) vec4f {
    // Derivatives pick the mip that matches how far the picture is shrunk.
    let linear = clamp(textureSample(video, video_sampler, in.uv).rgb, vec3f(0.0), vec3f(1.0));
    let low = linear * 12.92;
    let high = 1.055 * pow(linear, vec3f(1.0 / 2.4)) - 0.055;
    return vec4f(select(high, low, linear <= vec3f(0.0031308)), 1.0);
}

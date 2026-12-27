// Averages one zone's video over every fixture pixel, then blends the result
// over whatever earlier zones left in `colors`.

struct Pixel {
    center: vec4f,
    half_u: vec4f,
    half_v: vec4f,
}

struct Zone {
    world_to_uv: mat4x4f,
    crop_min: vec2f,
    crop_max: vec2f,
    opacity: f32,
    blend: u32, // 0 over, 1 add
    pixel_count: u32,
    max_taps: u32,
}

@group(0) @binding(0) var<storage, read> pixels: array<Pixel>;
@group(0) @binding(1) var<storage, read_write> colors: array<vec4f>;
@group(0) @binding(2) var<uniform> zone: Zone;
@group(0) @binding(3) var video: texture_2d<f32>;
@group(0) @binding(4) var video_sampler: sampler;

// Splits a footprint (side lengths in texels) into roughly square cells.
fn tap_grid(size: vec2f) -> vec2u {
    let budget = f32(zone.max_taps);
    let long = max(max(size.x, size.y), 1e-6);
    let short = min(size.x, size.y);
    let across = max(round(sqrt(budget * short / long)), 1.0);
    let along = max(floor(budget / across), 1.0);
    return select(
        vec2u(u32(across), u32(along)),
        vec2u(u32(along), u32(across)),
        size.x >= size.y,
    );
}

@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if id.x >= zone.pixel_count {
        return;
    }
    let pixel = pixels[id.x];
    let center = (zone.world_to_uv * vec4f(pixel.center.xyz, 1.0)).xy;
    let half_u = (zone.world_to_uv * vec4f(pixel.half_u.xyz, 0.0)).xy;
    let half_v = (zone.world_to_uv * vec4f(pixel.half_v.xyz, 0.0)).xy;

    let crop_size = zone.crop_max - zone.crop_min;
    let texels = vec2f(textureDimensions(video, 0)) * crop_size;
    let footprint = 2.0 * vec2f(length(half_u * texels), length(half_v * texels));
    let taps = tap_grid(footprint);
    let cell = footprint / vec2f(taps);
    let max_lod = f32(textureNumLevels(video) - 1u);
    let lod = clamp(log2(max(max(cell.x, cell.y), 1e-6)), 0.0, max_lod);

    // Keep filtering from reaching past the crop into neighbouring video.
    let inset = min(0.5 / vec2f(textureDimensions(video, u32(ceil(lod)))), crop_size * 0.5);
    let lo = zone.crop_min + inset;
    let hi = zone.crop_max - inset;

    var sum = vec4f(0.0);
    for (var y = 0u; y < taps.y; y++) {
        for (var x = 0u; x < taps.x; x++) {
            let p = (vec2f(f32(x), f32(y)) + 0.5) / vec2f(taps) * 2.0 - 1.0;
            let uv = center + p.x * half_u + p.y * half_v;
            // Taps that miss the zone add nothing, so edges fade out.
            if all(uv >= vec2f(0.0)) && all(uv <= vec2f(1.0)) {
                let source_uv = clamp(zone.crop_min + uv * crop_size, lo, hi);
                sum += textureSampleLevel(video, video_sampler, source_uv, lod);
            }
        }
    }
    let color = sum / f32(taps.x * taps.y) * zone.opacity;

    let below = colors[id.x];
    if zone.blend == 1u {
        colors[id.x] = vec4f(below.rgb + color.rgb, min(below.a + color.a, 1.0));
    } else {
        colors[id.x] = color + below * (1.0 - color.a);
    }
}

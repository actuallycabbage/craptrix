// Pass 1 (decode): video frame -> mip 0, in linear light.
// Pass 2 (downsample): mip N -> mip N+1.

struct Options {
    encoding: u32, // 0 linear, 1 sRGB, 2 power curve
    gamma: f32,
    flip_y: u32,
    _pad: u32,
}

@group(0) @binding(0) var input: texture_2d<f32>;
@group(0) @binding(1) var<uniform> options: Options;

@vertex
fn fullscreen(@builtin(vertex_index) i: u32) -> @builtin(position) vec4f {
    // One triangle that covers the whole target.
    let xy = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return vec4f(xy * 2.0 - 1.0, 0.0, 1.0);
}

fn srgb_to_linear(c: vec3f) -> vec3f {
    let low = c / 12.92;
    let high = pow((c + 0.055) / 1.055, vec3f(2.4));
    return select(high, low, c <= vec3f(0.04045));
}

@fragment
fn decode(@builtin(position) position: vec4f) -> @location(0) vec4f {
    var texel = vec2u(position.xy);
    if options.flip_y != 0u {
        texel.y = textureDimensions(input).y - 1u - texel.y;
    }
    var rgb = max(textureLoad(input, texel, 0).rgb, vec3f(0.0));
    if options.encoding == 1u {
        rgb = srgb_to_linear(rgb);
    } else if options.encoding == 2u {
        rgb = pow(rgb, vec3f(options.gamma));
    }
    // Sources are opaque for now, whatever their alpha channel says.
    return vec4f(rgb, 1.0);
}

// Halving an even size: each output texel covers exactly four inputs.
@fragment
fn downsample_even(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let first = vec2u(position.xy) * 2u;
    let sum = textureLoad(input, first, 0)
        + textureLoad(input, first + vec2u(1u, 0u), 0)
        + textureLoad(input, first + vec2u(0u, 1u), 0)
        + textureLoad(input, first + vec2u(1u, 1u), 0);
    return sum * 0.25;
}

// The same for any size, but several times slower. Halving an odd size means each output texel covers
// slightly more than two inputs, so up to three contribute per axis, weighted
// by overlap. A plain 2x2 average would lose the last row or column.
@fragment
fn downsample(@builtin(position) position: vec4f) -> @location(0) vec4f {
    let src_size = textureDimensions(input);
    let dst_size = max(src_size / 2u, vec2u(1u));
    let scale = vec2f(src_size) / vec2f(dst_size);
    let start = floor(position.xy) * scale;
    let end = start + scale;
    let first = vec2i(floor(start));

    var sum = vec4f(0.0);
    var total = 0.0;
    for (var y = 0; y < 3; y++) {
        for (var x = 0; x < 3; x++) {
            let texel = first + vec2i(x, y);
            let lo = vec2f(texel);
            let overlap = max(min(end, lo + 1.0) - max(start, lo), vec2f(0.0));
            let weight = overlap.x * overlap.y;
            if weight > 0.0 && all(texel < vec2i(src_size)) {
                sum += textureLoad(input, texel, 0) * weight;
                total += weight;
            }
        }
    }
    return sum / total;
}

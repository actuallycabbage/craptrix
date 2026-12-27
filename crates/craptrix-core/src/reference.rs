//! Brute-force area averaging: slow, simple, and the yardstick for the GPU.

use glam::{Vec2, Vec3, Vec4};

use crate::{LinearImage, Pixel, Zone};

/// Averages the source over the pixel's true footprint using at least two
/// samples per source texel along each axis. Returns linear light multiplied by
/// coverage, with coverage in `w`. Ignores the zone's opacity and blend mode.
pub fn average(image: &LinearImage, zone: &Zone, pixel: &Pixel) -> Vec4 {
    let to_uv = zone.world_to_uv();
    let center = to_uv.transform_point3(pixel.center).truncate();
    let half_u = to_uv.transform_vector3(pixel.half_u).truncate();
    let half_v = to_uv.transform_vector3(pixel.half_v).truncate();

    let crop_size = zone.crop.max - zone.crop.min;
    let texels = image.size() * crop_size;
    let steps = |half: Vec2| ((half * 2.0 * texels).length() * 2.0).ceil().max(32.0) as u32;
    let (nu, nv) = (steps(half_u), steps(half_v));

    let inset = 0.5 / image.size();
    let mut sum = Vec3::ZERO;
    let mut hits = 0u32;
    for y in 0..nv {
        let mut row = Vec3::ZERO;
        let v = (y as f32 + 0.5) / nv as f32 * 2.0 - 1.0;
        for x in 0..nu {
            let u = (x as f32 + 0.5) / nu as f32 * 2.0 - 1.0;
            let uv = center + half_u * u + half_v * v;
            if uv.cmpge(Vec2::ZERO).all() && uv.cmple(Vec2::ONE).all() {
                let source_uv = zone.crop.min + uv * crop_size;
                row +=
                    image.bilinear(source_uv.clamp(zone.crop.min + inset, zone.crop.max - inset));
                hits += 1;
            }
        }
        // Per-row totals keep f32 rounding out of large footprints.
        sum += row / nu as f32;
    }
    (sum / nv as f32).extend(hits as f32 / (nu * nv) as f32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Rgba8Image;

    #[test]
    fn averages_light_rather_than_encoded_values() {
        // Left half black, right half white.
        let image = Rgba8Image::from_fn(64, 64, |x, _| [if x < 32 { 0 } else { 255 }; 3]);
        let zone = Zone::front_facing(Vec3::ZERO, Vec2::ONE);
        let pixel = Pixel::front_facing(Vec3::ZERO, Vec2::splat(0.5), 0.0);
        let got = average(&image.to_linear(), &zone, &pixel);
        assert!(
            got.abs_diff_eq(Vec4::new(0.5, 0.5, 0.5, 1.0), 1e-3),
            "{got}"
        );
    }

    #[test]
    fn reports_partial_coverage() {
        let image = Rgba8Image::solid(8, 8, [255; 3]);
        let zone = Zone::front_facing(Vec3::ZERO, Vec2::ONE);
        let pixel = Pixel::front_facing(Vec3::new(0.5, 0.0, 0.0), Vec2::splat(0.5), 0.0);
        let got = average(&image.to_linear(), &zone, &pixel);
        assert!(got.abs_diff_eq(Vec4::splat(0.5), 1e-3), "{got}");
    }
}

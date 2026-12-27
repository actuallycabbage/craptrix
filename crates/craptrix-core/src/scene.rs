use glam::{Affine3A, Mat3, Mat4, Vec2, Vec3};

/// One controllable light element: an oriented rectangle in world space.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pixel {
    pub center: Vec3,
    /// Centre to edge along the pixel's local width.
    pub half_u: Vec3,
    /// Centre to edge along the pixel's local height.
    pub half_v: Vec3,
}

impl Pixel {
    /// A `size` metre pixel facing the front (the XZ plane), rotated
    /// anticlockwise by `angle` radians as seen by the viewer.
    pub fn front_facing(center: Vec3, size: Vec2, angle: f32) -> Self {
        let (sin, cos) = angle.sin_cos();
        Self {
            center,
            half_u: Vec3::new(cos, 0.0, sin) * (size.x * 0.5),
            half_v: Vec3::new(-sin, 0.0, cos) * (size.y * 0.5),
        }
    }
}

/// A normalised region with its origin at the top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub min: Vec2,
    pub max: Vec2,
}

impl Rect {
    pub const FULL: Self = Self {
        min: Vec2::ZERO,
        max: Vec2::ONE,
    };
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlendMode {
    #[default]
    Over,
    Add,
}

/// A rectangle in the world that a video source is projected from. The
/// projection is planar: it reaches infinitely far along the zone's normal.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Zone {
    /// Zone space to world space. In zone space the origin is the centre of
    /// the picture, +X is picture right, +Y is picture up and +Z is the normal.
    pub transform: Affine3A,
    /// Metres.
    pub size: Vec2,
    /// Which part of the source fills the zone.
    pub crop: Rect,
    pub opacity: f32,
    pub blend: BlendMode,
}

impl Zone {
    /// A full-frame, upright zone in the XZ plane, viewed from the front (-Y).
    pub fn front_facing(center: Vec3, size: Vec2) -> Self {
        let axes = Mat3::from_cols(Vec3::X, Vec3::Z, Vec3::NEG_Y);
        Self {
            transform: Affine3A::from_mat3_translation(axes, center),
            size,
            crop: Rect::FULL,
            opacity: 1.0,
            blend: BlendMode::Over,
        }
    }

    /// Maps world positions to 0..1 across the zone, origin at the top left.
    pub fn world_to_uv(&self) -> Mat4 {
        let uv_from_local = Mat4::from_translation(Vec3::new(0.5, 0.5, 0.0))
            * Mat4::from_scale(Vec3::new(1.0 / self.size.x, -1.0 / self.size.y, 1.0));
        uv_from_local * Mat4::from(self.transform.inverse())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zone_corners_map_to_uv_corners() {
        let zone = Zone::front_facing(Vec3::new(1.0, 5.0, 2.0), Vec2::new(4.0, 2.0));
        let uv = |x, y, z| {
            zone.world_to_uv()
                .transform_point3(Vec3::new(x, y, z))
                .truncate()
        };
        assert!(uv(-1.0, 5.0, 3.0).abs_diff_eq(Vec2::ZERO, 1e-6));
        assert!(uv(3.0, 5.0, 1.0).abs_diff_eq(Vec2::ONE, 1e-6));
        // Depth is ignored by a planar projection.
        assert!(uv(1.0, -20.0, 2.0).abs_diff_eq(Vec2::splat(0.5), 1e-6));
    }

    #[test]
    fn pixel_rotates_anticlockwise_for_the_viewer() {
        let p = Pixel::front_facing(Vec3::ZERO, Vec2::new(2.0, 1.0), std::f32::consts::FRAC_PI_2);
        assert!(p.half_u.abs_diff_eq(Vec3::Z, 1e-6));
        assert!(p.half_v.abs_diff_eq(Vec3::new(-0.5, 0.0, 0.0), 1e-6));
    }
}

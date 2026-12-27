use glam::{Vec2, Vec3};

pub fn srgb_to_linear(v: f32) -> f32 {
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

pub fn linear_to_srgb(v: f32) -> f32 {
    if v <= 0.0031308 {
        v * 12.92
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// An sRGB-encoded image, top row first.
#[derive(Clone, Debug)]
pub struct Rgba8Image {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl Rgba8Image {
    pub fn from_fn(width: u32, height: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> Self {
        let data = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| {
                let [r, g, b] = f(x, y);
                [r, g, b, 255]
            })
            .collect();
        Self {
            width,
            height,
            data,
        }
    }

    pub fn solid(width: u32, height: u32, rgb: [u8; 3]) -> Self {
        Self::from_fn(width, height, |_, _| rgb)
    }

    /// Red ramps left to right, green ramps top to bottom.
    pub fn gradient(width: u32, height: u32) -> Self {
        let ramp = |i: u32, n: u32| (i * 255 / (n - 1).max(1)) as u8;
        Self::from_fn(width, height, |x, y| [ramp(x, width), ramp(y, height), 64])
    }

    pub fn checker(width: u32, height: u32, cell: u32) -> Self {
        Self::from_fn(width, height, |x, y| {
            [if (x / cell + y / cell).is_multiple_of(2) {
                255
            } else {
                0
            }; 3]
        })
    }

    /// A saturated hue sweep that dims towards the bottom. Raising `phase` from
    /// 0 to 1 scrolls it left through one full cycle.
    pub fn rainbow(width: u32, height: u32, phase: f32) -> Self {
        let wave = |hue: f32| ((hue.rem_euclid(1.0) * 6.0 - 3.0).abs() - 1.0).clamp(0.0, 1.0);
        let columns: Vec<[f32; 3]> = (0..width)
            .map(|x| {
                let hue = x as f32 / width as f32 + phase;
                [wave(hue), wave(hue - 1.0 / 3.0), wave(hue - 2.0 / 3.0)]
            })
            .collect();
        Self::from_fn(width, height, |x, y| {
            let brightness = 1.0 - 0.8 * y as f32 / height as f32;
            columns[x as usize].map(|c| (c * brightness * 255.0).round() as u8)
        })
    }

    /// Glossy discs from red to yellow, crowded on one side and with black
    /// between them on the other. The right edge carries on at the left.
    pub fn discs(width: u32, height: u32) -> Self {
        const COLUMNS: i32 = 8;
        let spacing = width as f32 / COLUMNS as f32;
        // As in a honeycomb, where every second row is half a disc along.
        let row_height = spacing * 0.866;
        let middle = |column: i32, row: i32| {
            let shift = if row.rem_euclid(2) == 1 { 0.5 } else { 0.0 };
            Vec2::new(
                (column as f32 + shift) * spacing,
                (row as f32 + 0.3) * row_height,
            )
        };
        Self::from_fn(width, height, |x, y| {
            let p = Vec2::new(x as f32, y as f32) + 0.5;
            let near = (p / Vec2::new(spacing, row_height)).floor().as_ivec2();
            let mut color = [0; 3];
            // Lower rows are in front of the ones above.
            for row in near.y - 1..=near.y + 1 {
                for column in near.x - 1..=near.x + 1 {
                    let turn = column.rem_euclid(COLUMNS) as f32 / COLUMNS as f32;
                    // 1 where they are crowded, 0 on the other side.
                    let crowd = 0.5 + 0.5 * (turn * std::f32::consts::TAU).cos();
                    let away = p - middle(column, row);
                    let radius = spacing * (0.38 + 0.24 * crowd);
                    let out = away.length() / radius;
                    if out >= 1.0 {
                        continue;
                    }
                    // Lit from above, with a darker rim.
                    let light = 0.85 - 0.2 * away.y / radius - 0.35 * out.powi(4);
                    let other = 0.12 * (row.rem_euclid(3) - 1) as f32;
                    let green = (0.95 - 0.68 * crowd + other).clamp(0.2, 1.0);
                    color = [1.0, green, 0.0].map(|c| (c * light.min(1.0) * 255.0) as u8);
                }
            }
            color
        })
    }

    /// Full-contrast random texels: the harshest case for any area filter.
    pub fn noise(width: u32, height: u32) -> Self {
        Self::from_fn(width, height, |x, y| {
            let mut h = x.wrapping_mul(0x9E37_79B1) ^ y.wrapping_mul(0x85EB_CA77);
            h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
            h = (h ^ (h >> 12)).wrapping_mul(0x297A_2D39);
            h ^= h >> 15;
            [h as u8, (h >> 8) as u8, (h >> 16) as u8]
        })
    }

    pub fn to_linear(&self) -> LinearImage {
        let texels = self
            .data
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| Vec3::from_array([p[0], p[1], p[2]].map(|c| srgb_to_linear(c as f32 / 255.0))))
            .collect();
        LinearImage {
            width: self.width,
            height: self.height,
            texels,
        }
    }
}

/// An image in linear light, top row first.
#[derive(Clone, Debug)]
pub struct LinearImage {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<Vec3>,
}

impl LinearImage {
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width as f32, self.height as f32)
    }

    pub fn mean(&self) -> Vec3 {
        let sum: glam::DVec3 = self.texels.iter().map(|t| t.as_dvec3()).sum();
        (sum / self.texels.len() as f64).as_vec3()
    }

    /// Bilinear lookup with clamped edges, matching GPU conventions.
    pub fn bilinear(&self, uv: Vec2) -> Vec3 {
        let p = uv * self.size() - 0.5;
        let base = p.floor();
        let f = p - base;
        let at = |dx: f32, dy: f32| {
            let x = (base.x + dx).clamp(0.0, self.width as f32 - 1.0) as usize;
            let y = (base.y + dy).clamp(0.0, self.height as f32 - 1.0) as usize;
            self.texels[y * self.width as usize + x]
        };
        at(0.0, 0.0)
            .lerp(at(1.0, 0.0), f.x)
            .lerp(at(0.0, 1.0).lerp(at(1.0, 1.0), f.x), f.y)
    }
}

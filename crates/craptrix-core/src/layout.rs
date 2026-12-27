//! How pixels are arranged inside a fixture, in the order it receives them.

use glam::Vec2;
use serde::Deserialize;

/// Millimetres, centred on the fixture, with X right and Y up.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "lowercase", deny_unknown_fields)]
pub enum Layout {
    /// Left to right.
    Line {
        count: u32,
        pitch: f32,
        pixel_size: Option<[f32; 2]>,
    },
    Matrix {
        columns: u32,
        rows: u32,
        /// Between columns, then between rows.
        pitch: [f32; 2],
        pixel_size: Option<[f32; 2]>,
        #[serde(default)]
        start: Corner,
        #[serde(default)]
        direction: Runs,
        /// Every second run goes back the other way.
        #[serde(default)]
        serpentine: bool,
    },
    Ring {
        count: u32,
        diameter: f32,
        pixel_size: [f32; 2],
        /// Where the first pixel is, in degrees: 0 is the right, 90 the top.
        #[serde(default = "top")]
        start: f32,
        #[serde(default)]
        clockwise: bool,
    },
    /// Anything else: every pixel by itself.
    Points {
        points: Vec<Point>,
        /// For points without a size of their own.
        pixel_size: [f32; 2],
    },
}

/// Just `[x, y]`, or `{ at = [x, y], size = [w, h], rotation = 30 }`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
#[serde(from = "PointText")]
pub struct Point {
    pub at: [f32; 2],
    pub size: Option<[f32; 2]>,
    /// Degrees anticlockwise.
    pub rotation: f32,
}

#[derive(Deserialize)]
#[serde(
    untagged,
    deny_unknown_fields,
    expecting = "a point is [x, y] or { at = [x, y], size = [w, h], rotation = 0 }"
)]
enum PointText {
    Center([f32; 2]),
    Full {
        at: [f32; 2],
        size: Option<[f32; 2]>,
        #[serde(default)]
        rotation: f32,
    },
}

impl From<PointText> for Point {
    fn from(text: PointText) -> Self {
        match text {
            PointText::Center(at) => at.into(),
            PointText::Full { at, size, rotation } => Self { at, size, rotation },
        }
    }
}

impl From<[f32; 2]> for Point {
    fn from(at: [f32; 2]) -> Self {
        Self {
            at,
            size: None,
            rotation: 0.0,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Corner {
    #[default]
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Runs {
    #[default]
    Rows,
    Columns,
}

/// A pixel within its fixture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub center: Vec2,
    pub size: Vec2,
    /// Radians anticlockwise.
    pub angle: f32,
}

impl Cell {
    /// Mirrored about the middle of the fixture.
    pub fn flipped(mut self, horizontal: bool, vertical: bool) -> Self {
        if horizontal {
            self.center.x = -self.center.x;
            self.angle = -self.angle;
        }
        if vertical {
            self.center.y = -self.center.y;
            self.angle = std::f32::consts::PI - self.angle;
        }
        self
    }
}

/// The corners of the smallest upright box around all of these.
pub fn bounds(cells: &[Cell]) -> (Vec2, Vec2) {
    let mut min = Vec2::INFINITY;
    let mut max = Vec2::NEG_INFINITY;
    for cell in cells {
        let half = cell.size * 0.5;
        let (sin, cos) = cell.angle.sin_cos();
        let reach = Vec2::new(
            (cos * half.x).abs() + (sin * half.y).abs(),
            (sin * half.x).abs() + (cos * half.y).abs(),
        );
        min = min.min(cell.center - reach);
        max = max.max(cell.center + reach);
    }
    (min, max)
}

fn top() -> f32 {
    90.0
}

impl Layout {
    pub fn count(&self) -> u64 {
        match self {
            Self::Line { count, .. } | Self::Ring { count, .. } => *count as u64,
            Self::Matrix { columns, rows, .. } => *columns as u64 * *rows as u64,
            Self::Points { points, .. } => points.len() as u64,
        }
    }

    /// Defaults to filling the space between pixels. Points can differ from it.
    pub fn pixel_size(&self) -> Vec2 {
        match self {
            Self::Line {
                pitch, pixel_size, ..
            } => pixel_size.map_or(Vec2::splat(*pitch), Vec2::from),
            Self::Matrix {
                pitch, pixel_size, ..
            } => pixel_size.unwrap_or(*pitch).into(),
            Self::Ring { pixel_size, .. } | Self::Points { pixel_size, .. } => (*pixel_size).into(),
        }
    }

    pub fn cells(&self) -> Vec<Cell> {
        let size = self.pixel_size();
        let upright = |center| Cell {
            center,
            size,
            angle: 0.0,
        };
        match self {
            Self::Line { count, pitch, .. } => (0..*count)
                .map(|i| upright(Vec2::new(centered(i, *count) * pitch, 0.0)))
                .collect(),
            Self::Matrix {
                columns,
                rows,
                pitch,
                start,
                direction,
                serpentine,
                ..
            } => {
                let (runs, length) = match direction {
                    Runs::Rows => (*rows, *columns),
                    Runs::Columns => (*columns, *rows),
                };
                let from_right = matches!(start, Corner::TopRight | Corner::BottomRight);
                let from_bottom = matches!(start, Corner::BottomLeft | Corner::BottomRight);
                (0..runs)
                    .flat_map(|run| (0..length).map(move |i| (run, i)))
                    .map(|(run, i)| {
                        let i = if *serpentine && run % 2 == 1 {
                            length - 1 - i
                        } else {
                            i
                        };
                        let (column, row) = match direction {
                            Runs::Rows => (i, run),
                            Runs::Columns => (run, i),
                        };
                        let x = centered(column, *columns) * pitch[0];
                        let y = -centered(row, *rows) * pitch[1];
                        upright(Vec2::new(
                            if from_right { -x } else { x },
                            if from_bottom { -y } else { y },
                        ))
                    })
                    .collect()
            }
            Self::Ring {
                count,
                diameter,
                start,
                clockwise,
                ..
            } => (0..*count)
                .map(|i| {
                    let turn = i as f32 / *count as f32 * std::f32::consts::TAU;
                    let at = start.to_radians() + if *clockwise { -turn } else { turn };
                    Cell {
                        center: Vec2::from_angle(at) * diameter * 0.5,
                        size,
                        // Each pixel's top faces outwards.
                        angle: at - std::f32::consts::FRAC_PI_2,
                    }
                })
                .collect(),
            Self::Points { points, .. } => points
                .iter()
                .map(|p| Cell {
                    center: p.at.into(),
                    size: p.size.map_or(size, Vec2::from),
                    angle: p.rotation.to_radians(),
                })
                .collect(),
        }
    }
}

/// Steps from the middle of `count` evenly spaced items to item `i`.
pub(crate) fn centered(i: u32, count: u32) -> f32 {
    i as f32 - (count as f32 - 1.0) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cell centres as (column, row) from the top left of a 3x2 matrix.
    fn order(start: Corner, direction: Runs, serpentine: bool) -> Vec<(i32, i32)> {
        Layout::Matrix {
            columns: 3,
            rows: 2,
            pitch: [10.0, 20.0],
            pixel_size: None,
            start,
            direction,
            serpentine,
        }
        .cells()
        .iter()
        .map(|c| {
            (
                (c.center.x / 10.0 + 1.0).round() as i32,
                (0.5 - c.center.y / 20.0).round() as i32,
            )
        })
        .collect()
    }

    #[test]
    fn matrix_follows_its_wiring() {
        use Corner::*;
        assert_eq!(
            order(TopLeft, Runs::Rows, false),
            [(0, 0), (1, 0), (2, 0), (0, 1), (1, 1), (2, 1)]
        );
        assert_eq!(
            order(BottomRight, Runs::Rows, true),
            [(2, 1), (1, 1), (0, 1), (0, 0), (1, 0), (2, 0)]
        );
        assert_eq!(
            order(BottomLeft, Runs::Columns, true),
            [(0, 1), (0, 0), (1, 0), (1, 1), (2, 1), (2, 0)]
        );
    }

    #[test]
    fn ring_starts_at_the_top_and_faces_outwards() {
        let cells = Layout::Ring {
            count: 4,
            diameter: 100.0,
            pixel_size: [5.0, 5.0],
            start: 90.0,
            clockwise: true,
        }
        .cells();
        assert!(cells[0].center.abs_diff_eq(Vec2::new(0.0, 50.0), 1e-3));
        assert!(cells[0].angle.abs() < 1e-6);
        assert!(cells[1].center.abs_diff_eq(Vec2::new(50.0, 0.0), 1e-3));
    }

    #[test]
    fn points_can_have_a_size_and_rotation_of_their_own() {
        let read = |points: &str| {
            let text = format!("type = 'points'\npixel_size = [5, 6]\npoints = [{points}]");
            toml::from_str::<Layout>(&text)
        };
        let cells = read("[1, 2], { at = [3, 4], size = [7, 8], rotation = 90 }")
            .unwrap()
            .cells();
        assert_eq!((cells[0].size, cells[0].angle), (Vec2::new(5.0, 6.0), 0.0));
        assert_eq!(cells[1].center, Vec2::new(3.0, 4.0));
        assert_eq!(cells[1].size, Vec2::new(7.0, 8.0));
        assert!((cells[1].angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6);
        let problem = read("{ at = [3, 4], turn = 90 }").unwrap_err().to_string();
        assert!(problem.contains("a point is [x, y] or"), "{problem}");
    }
}

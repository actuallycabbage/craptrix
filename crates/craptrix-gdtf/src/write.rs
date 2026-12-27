//! Writes what was found as the text of a profile.

use craptrix_core::{
    layout::{Cell, Corner, Layout, Runs},
    project::{BitDepth, Component, FixedChannel},
};
use glam::Vec2;

use crate::{Fixture, Pixels};

/// How far off a pixel can be, in millimetres, and still be in line.
const TOLERANCE: f32 = 0.15;

/// A profile with these of the fixture's modes. Any that can't be used are
/// left out.
pub fn to_toml(fixture: &Fixture, modes: &[usize]) -> String {
    let maker = format!("{} {}", fixture.manufacturer, fixture.name);
    let mut text = format!("# {}, from its GDTF file. ", one_line(&maker));
    text += "Sizes are in millimetres.\n";
    for mode in modes.iter().filter_map(|i| fixture.modes.get(*i)) {
        if let Ok(pixels) = &mode.pixels {
            write_mode(&mut text, &mode.name, pixels);
        }
    }
    text
}

fn write_mode(text: &mut String, name: &str, pixels: &Pixels) {
    let name = toml_edit::Value::from(one_line(name));
    let keys: Vec<String> = pixels
        .components
        .iter()
        .map(|c| format!("{:?}", key(*c)))
        .collect();
    *text += &format!(
        "\n[[modes]]\nname = {name}\ncomponents = [{}]\n",
        keys.join(", ")
    );
    if pixels.bit_depth == BitDepth::Sixteen {
        *text += "bit_depth = 16\n";
    }
    write_fixed(text, "before", &pixels.before);
    write_fixed(text, "after", &pixels.after);
    *text += "\n[modes.layout]\n";
    write_layout(text, &pixels.cells);
}

fn write_fixed(text: &mut String, key: &str, channels: &[FixedChannel]) {
    if channels.is_empty() {
        return;
    }
    *text += &format!("{key} = [\n");
    for FixedChannel { value, name } in channels {
        let name = toml_edit::Value::from(one_line(name));
        *text += &format!("  {{ name = {name}, value = {value} }},\n");
    }
    *text += "]\n";
}

/// Names come from the file, and can have anything in them.
fn one_line(text: &str) -> String {
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|word| !word.is_empty())
        .collect();
    words.join(" ")
}

fn key(component: Component) -> &'static str {
    match component {
        Component::Red => "r",
        Component::Green => "g",
        Component::Blue => "b",
        Component::White => "w",
        Component::WarmWhite => "ww",
        Component::Amber => "a",
        Component::Lime => "lime",
        Component::Cyan => "cyan",
        Component::Uv => "uv",
        Component::Intensity => "i",
        Component::Off => "off",
    }
}

fn round(v: f32) -> f32 {
    // Adding zero gets rid of minus zero.
    (v * 100.0).round() / 100.0 + 0.0
}

fn pair(v: Vec2) -> String {
    format!("[{}, {}]", round(v.x), round(v.y))
}

fn write_layout(text: &mut String, cells: &[Cell]) {
    match regular(cells) {
        Some(Layout::Line { count, pitch, .. }) => {
            let (pitch, size) = (round(pitch), pair(cells[0].size));
            *text += &format!(
                "type = \"line\"\ncount = {count}\npitch = {pitch}\npixel_size = {size}\n"
            );
        }
        Some(Layout::Matrix {
            columns,
            rows,
            pitch,
            start,
            direction,
            serpentine,
            ..
        }) => {
            let start = match start {
                Corner::TopLeft => "top-left",
                Corner::TopRight => "top-right",
                Corner::BottomLeft => "bottom-left",
                Corner::BottomRight => "bottom-right",
            };
            let direction = match direction {
                Runs::Rows => "rows",
                Runs::Columns => "columns",
            };
            let (pitch, size) = (pair(pitch.into()), pair(cells[0].size));
            *text += &format!(
                "type = \"matrix\"\ncolumns = {columns}\nrows = {rows}\npitch = {pitch}\n\
                 pixel_size = {size}\nstart = \"{start}\"\ndirection = \"{direction}\"\n\
                 serpentine = {serpentine}\n"
            );
        }
        _ => write_points(text, cells),
    }
}

fn write_points(text: &mut String, cells: &[Cell]) {
    let same = |size: Vec2| cells.iter().filter(|c| pair(c.size) == pair(size)).count();
    let mut sizes: Vec<Vec2> = Vec::new();
    for cell in cells {
        if !sizes.iter().any(|s| pair(*s) == pair(cell.size)) {
            sizes.push(cell.size);
        }
    }
    let usual = sizes.into_iter().max_by_key(|s| same(*s));
    let usual = usual.map_or(String::new(), pair);
    *text += &format!("type = \"points\"\npixel_size = {usual}\npoints = [\n");
    for cell in cells {
        let (at, size) = (pair(cell.center), pair(cell.size));
        let rotation = round(cell.angle.to_degrees());
        let mut extra = String::new();
        if size != usual {
            extra += &format!(", size = {size}");
        }
        if rotation != 0.0 {
            extra += &format!(", rotation = {rotation}");
        }
        *text += &match extra.is_empty() {
            true => format!("  {at},\n"),
            false => format!("  {{ at = {at}{extra} }},\n"),
        };
    }
    *text += "]\n";
}

/// A line or matrix with its pixels in just these places, if there is one.
fn regular(cells: &[Cell]) -> Option<Layout> {
    let first = cells.first()?;
    let is_near = |a: Vec2, b: Vec2| (a - b).abs().max_element() < TOLERANCE;
    let is_even = |c: &Cell| c.angle.abs() < 0.002 && is_near(c.size, first.size);
    if !cells.iter().all(is_even) {
        return None;
    }
    let (columns, across) = steps(cells.iter().map(|c| c.center.x));
    let (rows, down) = steps(cells.iter().map(|c| c.center.y));
    if u64::from(columns) * u64::from(rows) != cells.len() as u64 {
        return None;
    }
    // With just one of them, there is nothing to measure.
    let pitch = [
        if columns > 1 { across } else { first.size.x },
        if rows > 1 { down } else { first.size.y },
    ];
    let pixel_size = Some(first.size.to_array());
    let line = (rows == 1).then_some(Layout::Line {
        count: columns,
        pitch: pitch[0],
        pixel_size,
    });
    let corners = [
        Corner::TopLeft,
        Corner::TopRight,
        Corner::BottomLeft,
        Corner::BottomRight,
    ];
    let matrices = [Runs::Rows, Runs::Columns]
        .into_iter()
        .flat_map(|direction| [false, true].map(|serpentine| (direction, serpentine)))
        .flat_map(|(direction, serpentine)| {
            corners.map(|start| Layout::Matrix {
                columns,
                rows,
                pitch,
                pixel_size,
                start,
                direction,
                serpentine,
            })
        });
    line.into_iter().chain(matrices).find(|layout| {
        let mut pairs = layout.cells().into_iter().zip(cells);
        pairs.all(|(a, b)| is_near(a.center, b.center))
    })
}

/// How many different values there are, and the average distance between them.
fn steps(values: impl Iterator<Item = f32>) -> (u32, f32) {
    let mut values: Vec<f32> = values.collect();
    values.sort_by(f32::total_cmp);
    let count = 1 + values
        .windows(2)
        .filter(|w| w[1] - w[0] > TOLERANCE)
        .count() as u32;
    let span = values.last().unwrap_or(&0.0) - values.first().unwrap_or(&0.0);
    (count, span / (count - 1).max(1) as f32)
}

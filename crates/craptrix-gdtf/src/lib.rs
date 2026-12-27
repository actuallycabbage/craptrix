//! Turns GDTF files, which describe a whole fixture in 3D, into profiles.
//!
//! See <https://github.com/mvrdevelopment/spec/blob/main/gdtf-spec.md>.

mod channels;
mod geometry;
mod write;

use std::io::{Cursor, Read};

use craptrix_core::{
    layout::Cell,
    project::{BitDepth, Component, FixedChannel},
};
use roxmltree::{Document, Node};

pub use write::to_toml;

/// Far more than any real description.
const MAX_XML: u64 = 100 << 20;

#[derive(Debug, thiserror::Error)]
pub enum GdtfError {
    #[error("this isn't a GDTF file: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("can't read its description: {0}")]
    Read(#[from] std::io::Error),
    #[error("can't make sense of its description: {0}")]
    Xml(#[from] roxmltree::Error),
    #[error("it has no {0}")]
    Missing(&'static str),
}

#[derive(Clone, Debug)]
pub struct Fixture {
    pub manufacturer: String,
    pub name: String,
    pub modes: Vec<Mode>,
}

#[derive(Clone, Debug)]
pub struct Mode {
    pub name: String,
    /// Or why it can't be used.
    pub pixels: Result<Pixels, String>,
}

/// The parts of a mode that a profile has.
#[derive(Clone, Debug)]
pub struct Pixels {
    pub components: Vec<Component>,
    pub bit_depth: BitDepth,
    /// Channels before the pixels.
    pub before: Vec<FixedChannel>,
    pub after: Vec<FixedChannel>,
    /// In millimetres, seen from the front, in the order of their channels.
    pub cells: Vec<Cell>,
    /// What to know before relying on it.
    pub notes: Vec<String>,
}

pub fn read(file: &[u8]) -> Result<Fixture, GdtfError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(file))?;
    let mut xml = String::new();
    archive
        .by_name("description.xml")?
        .take(MAX_XML)
        .read_to_string(&mut xml)?;
    read_description(&xml)
}

fn read_description(xml: &str) -> Result<Fixture, GdtfError> {
    let document = Document::parse(xml.trim_start_matches('\u{feff}'))?;
    let fixture =
        child(document.root_element(), "FixtureType").ok_or(GdtfError::Missing("fixture type"))?;
    let geometries = child(fixture, "Geometries").ok_or(GdtfError::Missing("geometry"))?;
    let modes = child(fixture, "DMXModes").ok_or(GdtfError::Missing("DMX modes"))?;
    let models = geometry::Models::new(fixture);
    let text = |key| fixture.attribute(key).unwrap_or_default().trim().to_owned();
    let mut names: Vec<String> = Vec::new();
    let mut modes: Vec<Mode> = children(modes, "DMXMode")
        .enumerate()
        .map(|(i, mode)| {
            let mut name = mode.attribute("Name").unwrap_or_default().trim().to_owned();
            if name.is_empty() || names.contains(&name) {
                name = format!("{name} {}", i + 1).trim().to_owned();
            }
            names.push(name.clone());
            let pixels = geometry::Tree::new(geometries, mode.attribute("Geometry"), &models)
                .and_then(|tree| channels::read(mode, &tree));
            Mode { name, pixels }
        })
        .collect();
    compare_orders(&mut modes);
    Ok(Fixture {
        manufacturer: text("Manufacturer"),
        name: text("Name"),
        modes,
    })
}

/// Points out a mode with its pixels in another order than the rest.
fn compare_orders(modes: &mut [Mode]) {
    let centers = |mode: &Mode| {
        let cells = mode.pixels.as_ref().map_or(&[][..], |p| &p.cells);
        cells.iter().map(|c| c.center).collect::<Vec<_>>()
    };
    let all: Vec<Vec<glam::Vec2>> = modes.iter().map(centers).collect();
    let is_same = |a: &[glam::Vec2], b: &[glam::Vec2]| {
        a.iter().zip(b).all(|(a, b)| a.distance(*b) < 1.0) // Millimetres
    };
    for (i, mode) in modes.iter_mut().enumerate() {
        let others = (0..all.len()).filter(|o| *o != i && all[*o].len() == all[i].len());
        let others: Vec<usize> = others.collect();
        if let Ok(pixels) = &mut mode.pixels
            && others.len() > 1
            && !others.iter().any(|o| is_same(&all[*o], &all[i]))
        {
            pixels.notes.push(
                "Its pixels are in another order than in the other modes, which may be a mistake \
                 in the file. Check it against the manual."
                    .into(),
            );
        }
    }
}

fn children<'a, 'i>(node: Node<'a, 'i>, tag: &'static str) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(move |n| n.has_tag_name(tag))
}

fn child<'a, 'i>(node: Node<'a, 'i>, tag: &'static str) -> Option<Node<'a, 'i>> {
    children(node, tag).next()
}

#[cfg(test)]
mod tests;

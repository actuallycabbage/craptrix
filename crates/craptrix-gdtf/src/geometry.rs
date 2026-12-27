//! Where everything in a fixture is.
//!
//! GDTF fixtures hang from their base: metres, with X right, Y away from the
//! viewer and Z up. Light leaves a beam along its -Z.

use std::collections::HashMap;

use craptrix_core::layout::Cell;
use glam::{Affine3A, Mat3, Vec2, Vec3};
use roxmltree::Node;

use crate::{child, children};

const MILLIMETRES: f32 = 1000.0;
/// Far more than any real fixture, against files that refer to themselves.
const MAX_PARTS: usize = 100_000;
const MAX_DEPTH: usize = 64;

/// Length and width of every model that has them, in metres.
pub struct Models<'a>(HashMap<&'a str, Vec2>);

impl<'a> Models<'a> {
    pub fn new(fixture: Node<'a, '_>) -> Self {
        let models = child(fixture, "Models").into_iter();
        let models = models.flat_map(|m| children(m, "Model"));
        Self(
            models
                .filter_map(|m| {
                    let size = Vec2::new(number(m, "Length")?, number(m, "Width")?);
                    let is_real = size.is_finite() && size.min_element() > 0.0;
                    is_real.then_some((m.attribute("Name")?, size))
                })
                .collect(),
        )
    }
}

/// The start of a referenced geometry's channels, for one group of addresses.
#[derive(Clone, Copy)]
pub struct Break {
    pub number: u32,
    pub offset: u32,
}

/// A geometry in its place. Those that are referred to appear once for each
/// reference.
pub struct Part<'a> {
    pub name: &'a str,
    pub parent: Option<usize>,
    /// Of the references that it is in, from the outside in.
    pub breaks: Vec<Vec<Break>>,
    transform: Affine3A,
    /// Set if light comes out of it.
    beam: Option<Vec2>,
}

/// All the parts of a mode, with parents before their children.
pub struct Tree<'a> {
    pub parts: Vec<Part<'a>>,
}

struct Builder<'a, 'i, 'm> {
    top: HashMap<&'a str, Node<'a, 'i>>,
    models: &'m Models<'a>,
    parts: Vec<Part<'a>>,
}

impl<'a> Tree<'a> {
    pub fn new(
        geometries: Node<'a, '_>,
        root: Option<&str>,
        models: &Models<'a>,
    ) -> Result<Self, String> {
        let all = || geometries.children().filter(Node::is_element);
        let named = |n: Node<'a, '_>| n.attribute("Name");
        let start = match root {
            Some(root) => all().find(|n| named(*n) == Some(root)),
            None => all().next(),
        };
        let start = start.ok_or("The geometry that it is about is missing")?;
        let mut builder = Builder {
            top: all()
                .filter_map(|n| Some((n.attribute("Name")?, n)))
                .collect(),
            models,
            parts: Vec::new(),
        };
        builder.add(start, None, placement(start)?, &[], None, 0)?;
        Ok(Self {
            parts: builder.parts,
        })
    }

    pub fn is_inside(&self, part: usize, other: usize) -> bool {
        let mut at = self.parts[part].parent;
        while let Some(i) = at {
            if i == other {
                return true;
            }
            at = self.parts[i].parent;
        }
        false
    }

    /// The part itself, if it is one, and all beams inside.
    fn beams(&self, part: usize) -> impl Iterator<Item = (&Part<'a>, Vec2)> {
        let inside = (part..self.parts.len()).take_while(move |i| {
            // Parts are listed depth first.
            *i == part || self.is_inside(*i, part)
        });
        inside.filter_map(|i| Some((&self.parts[i], self.parts[i].beam?)))
    }

    /// What each of these parts looks like from the front, as one rectangle.
    pub fn cells(&self, parts: &[usize], notes: &mut Vec<String>) -> Result<Vec<Cell>, String> {
        let ways: Vec<Vec3> = parts
            .iter()
            .flat_map(|p| self.beams(*p))
            .map(|(beam, _)| {
                let way = beam.transform.transform_vector3(Vec3::NEG_Z);
                way.normalize_or_zero()
            })
            .collect();
        let out = ways.iter().sum::<Vec3>().normalize_or_zero();
        if out == Vec3::ZERO {
            return Err("It doesn't say where the light comes out".into());
        }
        if ways.iter().any(|way| way.dot(out) < 0.5) {
            notes.push("Some of the pixels face other ways. This is a flattened view.".into());
        }
        // Look straight at it, with up on top.
        let up = if out.z.abs() > 0.7 { Vec3::Y } else { Vec3::Z };
        let right = (-out).cross(up).normalize();
        let up = right.cross(-out);
        let flat = |v: Vec3| Vec2::new(v.dot(right), v.dot(up)) * MILLIMETRES;

        let mut cells = Vec::with_capacity(parts.len());
        for part in parts {
            let quads: Vec<(Vec2, Vec2, Vec2)> = self
                .beams(*part)
                .map(|(beam, size)| {
                    let at = |v| flat(beam.transform.transform_vector3(v));
                    let center = flat(beam.transform.translation.into());
                    (center, at(Vec3::X * size.x), at(Vec3::Y * size.y))
                })
                .collect();
            cells.push(match quads[..] {
                [] => return Err("Some of its pixels have no light in them".into()),
                [(center, u, v)] => Cell {
                    center,
                    size: Vec2::new(u.length(), v.length()),
                    angle: upright(u.to_angle()),
                },
                _ => {
                    let mut min = Vec2::INFINITY;
                    let mut max = Vec2::NEG_INFINITY;
                    for (center, u, v) in quads {
                        let reach = (u.abs() + v.abs()) * 0.5;
                        min = min.min(center - reach);
                        max = max.max(center + reach);
                    }
                    Cell {
                        center: (min + max) * 0.5,
                        size: max - min,
                        angle: 0.0,
                    }
                }
            });
        }
        if cells
            .iter()
            .any(|c| !c.center.is_finite() || c.size.min_element().is_nan())
        {
            return Err("Some of its positions aren't numbers".into());
        }
        if cells.iter().any(|c| c.size.min_element() < 0.1) {
            return Err("Some of its pixels have no size".into());
        }
        let min = cells.iter().fold(Vec2::INFINITY, |m, c| m.min(c.center));
        let max = cells
            .iter()
            .fold(Vec2::NEG_INFINITY, |m, c| m.max(c.center));
        for cell in &mut cells {
            cell.center -= (min + max) * 0.5;
        }
        Ok(cells)
    }
}

/// The same rectangle, turned by a quarter at most.
fn upright(angle: f32) -> f32 {
    use std::f32::consts::{FRAC_PI_2, PI};
    let turned = (angle + FRAC_PI_2).rem_euclid(PI) - FRAC_PI_2;
    // Just short of upside down is as good as upright.
    if turned.abs() < 1e-3 { 0.0 } else { turned }
}

impl<'a, 'i> Builder<'a, 'i, '_> {
    fn add(
        &mut self,
        node: Node<'a, 'i>,
        parent: Option<usize>,
        transform: Affine3A,
        breaks: &[Vec<Break>],
        model: Option<&'a str>,
        depth: usize,
    ) -> Result<(), String> {
        if depth > MAX_DEPTH || self.parts.len() >= MAX_PARTS {
            return Err("Its geometry is too complex, or refers to itself".into());
        }
        let model = model.or(node.attribute("Model"));
        let beam = node
            .has_tag_name("Beam")
            .then(|| beam_size(node, model.and_then(|m| self.models.0.get(m).copied())));
        let index = self.parts.len();
        self.parts.push(Part {
            name: node.attribute("Name").unwrap_or_default(),
            parent,
            breaks: breaks.to_vec(),
            transform,
            beam,
        });
        for child in node.children().filter(Node::is_element) {
            // Only geometries have one. Wiring does too, but no light.
            let is_reference = child.has_tag_name("GeometryReference");
            if child.has_tag_name("Break") || child.has_tag_name("WiringObject") {
                continue;
            }
            let transform = transform * placement(child)?;
            if !is_reference {
                self.add(child, Some(index), transform, breaks, None, depth + 1)?;
                continue;
            }
            let name = child.attribute("Geometry").unwrap_or_default();
            let target = *self
                .top
                .get(name)
                .ok_or_else(|| format!("Its geometry {name:?} is missing"))?;
            let own = children(child, "Break").map(|b| {
                let read = |key| b.attribute(key).and_then(|v| v.trim().parse().ok());
                Break {
                    number: read("DMXBreak").unwrap_or(1),
                    offset: read("DMXOffset").unwrap_or(1),
                }
            });
            let breaks = [breaks, &[own.collect()]].concat();
            let model = child.attribute("Model").filter(|m| !m.is_empty());
            self.add(target, Some(index), transform, &breaks, model, depth + 1)?;
        }
        Ok(())
    }
}

/// Its lens if there is a model of that, or else the start of its beam.
fn beam_size(beam: Node, model: Option<Vec2>) -> Vec2 {
    model.unwrap_or_else(|| {
        let across = 2.0 * number(beam, "BeamRadius").unwrap_or(0.05);
        match beam.attribute("BeamType") {
            Some("Rectangle") => {
                let ratio = number(beam, "RectangleRatio").unwrap_or(1.7777);
                Vec2::new(across, across / ratio.max(1e-3))
            }
            _ => Vec2::splat(across),
        }
    })
}

/// `{ux,uy,uz,x}{vx,vy,vz,y}{wx,wy,wz,z}{0,0,0,1}`: each row starts with one of
/// the axes. The specification is vague about it, but this is how the official
/// library reads them.
fn placement(node: Node) -> Result<Affine3A, String> {
    let Some(text) = node.attribute("Position").filter(|t| !t.trim().is_empty()) else {
        return Ok(Affine3A::IDENTITY);
    };
    let numbers: Option<Vec<f32>> = text
        .split(['{', '}', ','])
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| part.parse().ok().filter(|v: &f32| v.is_finite()))
        .collect();
    match numbers.as_deref() {
        Some([0.0]) => Ok(Affine3A::IDENTITY),
        Some([a, b, c, x, d, e, f, y, g, h, i, z, ..]) => Ok(Affine3A::from_mat3_translation(
            Mat3::from_cols_array(&[*a, *b, *c, *d, *e, *f, *g, *h, *i]),
            Vec3::new(*x, *y, *z),
        )),
        _ => Err(format!("Can't read the position {text:?}")),
    }
}

fn number(node: Node, key: &str) -> Option<f32> {
    node.attribute(key)?.trim().parse().ok()
}

//! The box around whatever is selected, and pulling on it.
//!
//! Pulling on a single fixture or zone changes its size. Pulling on several
//! fixtures, or on a group, spreads them out: lights don't grow when the rig
//! does.

use std::sync::Arc;

use craptrix_core::{
    arrange::{self, Spot},
    project::{Arrangement, Project},
};
use eframe::egui::{CursorIcon, Modifiers, Pos2, Vec2 as Points, vec2};
use glam::Vec2;

use super::{
    canvas::View,
    edit,
    groups::{Draft, inside},
    place::{Pose, Target, is_inside, tidy_degrees, turn},
};

/// How far outside of the selection its box is drawn, in points.
const MARGIN: f32 = 6.0;
/// Half of the smallest box to draw, which leaves room to grab what is in it.
const SMALLEST: f32 = 15.0;
/// Shorter sides than this have no grip in the middle.
const ROOM: f32 = 44.0;
/// How far from a corner still turns it.
const TURNING: f32 = 24.0;
/// Things closer together than this, in metres, are in the same place.
const SAME: f32 = 0.001;

/// A box in the world that may be turned.
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    pub center: Vec2,
    pub half: Vec2,
    pub degrees: f32,
}

impl Frame {
    pub fn around(points: impl Iterator<Item = Vec2>, degrees: f32) -> Option<Self> {
        let turned = points.filter(|p| p.is_finite()).map(|p| turn(p, -degrees));
        let (min, max) = turned
            .map(|p| (p, p))
            .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
        Some(Self {
            center: turn((min + max) * 0.5, degrees),
            half: (max - min) * 0.5,
            degrees,
        })
    }

    /// Around the corners of a rectangle, turned the way that it is.
    pub fn of([a, b, _, d]: [Vec2; 4]) -> Option<Self> {
        let (along, up) = (b - a, d - a);
        let frame = Self {
            center: (b + d) * 0.5,
            half: Vec2::new(along.length(), up.length()) * 0.5,
            degrees: along.y.atan2(along.x).to_degrees(),
        };
        (frame.center.is_finite() && frame.half.is_finite()).then_some(frame)
    }

    fn local(self, p: Vec2) -> Vec2 {
        turn(p - self.center, -self.degrees)
    }
}

/// A [`Frame`] as drawn, a little larger.
#[derive(Clone, Copy)]
pub struct Outline {
    pub center: Pos2,
    right: Points,
    up: Points,
    half: Points,
}

impl Outline {
    pub fn new(view: View, frame: Frame) -> Self {
        let (sin, cos) = frame.degrees.to_radians().sin_cos();
        let half = frame.half * view.scale + MARGIN;
        Self {
            center: view.to_screen(frame.center),
            right: vec2(cos, -sin),
            up: vec2(-sin, -cos),
            half: vec2(half.x, half.y).max(Points::splat(SMALLEST)),
        }
    }

    /// `at` is -1 to 1 along each side.
    pub fn at(self, at: Vec2) -> Pos2 {
        self.center + self.right * (at.x * self.half.x) + self.up * (at.y * self.half.y)
    }

    pub fn corners(self) -> [Pos2; 4] {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| self.at(Vec2::new(x, y)))
    }

    /// Whether dragging from there turns it: just outside of any corner.
    pub fn turns_at(self, p: Pos2) -> bool {
        let from_middle = p - self.center;
        let is_outside = from_middle.dot(self.right).abs() > self.half.x
            || from_middle.dot(self.up).abs() > self.half.y;
        is_outside && self.corners().iter().any(|c| c.distance(p) <= TURNING)
    }

    /// Which way a grip moves.
    pub fn cursor(self, grip: Vec2) -> CursorIcon {
        let way = self.right * grip.x + self.up * grip.y;
        let degrees = (-way.y).atan2(way.x).to_degrees().rem_euclid(180.0);
        match degrees {
            22.5..67.5 => CursorIcon::ResizeNeSw,
            67.5..112.5 => CursorIcon::ResizeVertical,
            112.5..157.5 => CursorIcon::ResizeNwSe,
            _ => CursorIcon::ResizeHorizontal,
        }
    }
}

/// The upright box around some points.
pub fn bounds(points: &[Vec2]) -> (Vec2, Vec2) {
    let min = points.iter().copied().fold(Vec2::INFINITY, Vec2::min);
    let max = points.iter().copied().fold(Vec2::NEG_INFINITY, Vec2::max);
    (min, max)
}

/// The sides of pictures, which what is pulled on sticks to.
pub struct Edges {
    pub pictures: Vec<(Vec2, Vec2)>,
    /// From how far away, in metres.
    pub reach: f32,
}

/// Everything there is to pull on.
#[derive(Clone)]
pub struct Selected {
    pub frame: Frame,
    pub targets: Vec<Target>,
    /// What it turns around.
    pub pivot: Vec2,
    /// From the middle of the frame to the first and last of what is
    /// stretched: the edges of a single thing, or the middles of several.
    range: (Vec2, Vec2),
    pub spreads: bool,
    /// Circles have to stay round.
    keeps_shape: bool,
    /// It is on a spot of a group, and shouldn't move off it.
    keeps_place: bool,
}

impl Selected {
    /// `outlines` are the corners of every fixture or zone in `targets`.
    pub fn new(project: &Project, targets: Vec<Target>, outlines: &[[Vec2; 4]]) -> Option<Self> {
        let spreads = !matches!(targets[..], [Target::Fixture(_) | Target::Zone(_)]);
        let degrees = match targets[..] {
            [target] => target.world(project).degrees,
            _ => 0.0,
        };
        let frame = match outlines {
            [corners] if !spreads => Frame::of(*corners)?,
            _ => Frame::around(outlines.iter().flatten().copied(), degrees)?,
        };
        let range = if spreads {
            let middles = outlines.iter().map(|c| frame.local((c[0] + c[2]) * 0.5));
            middles
                .map(|p| (p, p))
                .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?
        } else {
            (-frame.half, frame.half)
        };
        let is_round = |target: &Target| {
            let Target::Group(i) = target else {
                return false;
            };
            let name = &project.groups[*i].name;
            project.groups.iter().any(|g| {
                matches!(g.arrangement, Some(Arrangement::Circle { .. }))
                    && is_inside(project, Some(&g.name), name)
            })
        };
        Some(Self {
            frame,
            pivot: match targets[..] {
                [target] => target.world(project).at,
                _ => frame.center,
            },
            range,
            spreads,
            keeps_shape: targets.iter().any(is_round),
            keeps_place: match targets[..] {
                [Target::Fixture(i)] => arrange::spots(project)[i].is_some(),
                _ => false,
            },
            targets,
        })
    }

    /// Where it can be pulled: -1, 0 or 1 along each side.
    pub fn grips(&self, view: View) -> Vec<Vec2> {
        let span = self.range.1 - self.range.0;
        let (wide, high) = (span.x > SAME, span.y > SAME);
        let size = self.frame.half * 2.0 * view.scale;
        let mut grips = Vec::new();
        for (x, y) in [
            (-1.0, -1.0),
            (1.0, -1.0),
            (1.0, 1.0),
            (-1.0, 1.0),
            (0.0, -1.0),
            (1.0, 0.0),
            (0.0, 1.0),
            (-1.0, 0.0),
        ] {
            let fits = if x != 0.0 && y != 0.0 {
                wide && high
            } else if self.keeps_shape {
                false
            } else if x != 0.0 {
                // The only way to pull a line, so there however short.
                wide && (!high || size.y >= ROOM)
            } else {
                high && (!wide || size.x >= ROOM)
            };
            if fits {
                grips.push(Vec2::new(x, y));
            }
        }
        grips
    }

    /// How much pulling `grip` along `moved` stretches it.
    pub fn pull(
        &self,
        grip: Vec2,
        moved: Vec2,
        step: Option<f32>,
        edges: &Edges,
        held: Modifiers,
        locked: bool,
    ) -> Stretch {
        let moved = turn(moved, -self.frame.degrees);
        let (first, last) = self.range;
        let span = last - first;
        let from_middle = held.alt || held.shift || self.keeps_place;
        let mut by = Vec2::ONE;
        let mut fixed = (first + last) * 0.5;
        let mut sticks = [false; 2];
        for axis in 0..2 {
            if grip[axis] == 0.0 || span[axis] <= SAME {
                continue;
            }
            let mut outwards = moved[axis] * grip[axis];
            if let Some(edge) = self.edge_near(axis, grip[axis], outwards, edges) {
                outwards = edge;
                sticks[axis] = true;
            }
            let grown = outwards * if from_middle { 2.0 } else { 1.0 };
            let mut size = span[axis] + grown;
            if let Some(step) = step
                && !sticks[axis]
            {
                // One that is hardly pulled on doesn't jump to a round number.
                size = match grown.abs() < step * 0.5 {
                    true => span[axis],
                    false => ((size / step).round() * step).max(step),
                };
            }
            by[axis] = size.max(SAME * 2.0) / span[axis];
            if !from_middle {
                fixed[axis] = if grip[axis] > 0.0 { first } else { last }[axis];
            }
        }
        if held.shift || self.keeps_shape || locked {
            let most = match sticks {
                [true, false] => by.x,
                [false, true] => by.y,
                _ if grip.y == 0.0 => by.x,
                _ if grip.x == 0.0 => by.y,
                _ if (by.x - 1.0).abs() > (by.y - 1.0).abs() => by.x,
                _ => by.y,
            };
            by = Vec2::splat(most);
        }
        Stretch {
            fixed: self.frame.center + turn(fixed, self.frame.degrees),
            by,
            degrees: self.frame.degrees,
        }
    }

    /// How far out a side has to go to be on the edge of a picture, if that is
    /// about as far as it was pulled.
    fn edge_near(&self, axis: usize, side: f32, outwards: f32, edges: &Edges) -> Option<f32> {
        let mut out = Vec2::ZERO;
        out[axis] = side;
        let at = self.frame.center + turn(out * self.frame.half, self.frame.degrees);
        let way = turn(out, self.frame.degrees);
        let across = (0..2).find(|i| way[*i].abs() > 0.9999)?;
        let sides = edges.pictures.iter().flat_map(|(min, max)| [min, max]);
        sides
            .map(|p| (p[across] - at[across]) * way[across].signum())
            .filter(|far| (far - outwards).abs() <= edges.reach)
            .min_by(|a, b| (a - outwards).abs().total_cmp(&(b - outwards).abs()))
    }
}

/// Makes the world larger or smaller around a point.
#[derive(Clone, Copy, Debug)]
pub struct Stretch {
    fixed: Vec2,
    pub by: Vec2,
    /// Which way `by.x` goes.
    degrees: f32,
}

impl Stretch {
    fn point(self, p: Vec2) -> Vec2 {
        self.fixed + self.along(p - self.fixed, 0.0)
    }

    /// A distance, along axes that are turned by `degrees`.
    fn along(self, v: Vec2, degrees: f32) -> Vec2 {
        let turned = degrees - self.degrees;
        turn(turn(v, turned) * self.by, -turned)
    }

    fn arrangement(self, arrangement: &Arrangement, degrees: f32) -> Arrangement {
        let mut new = arrangement.clone();
        match &mut new {
            Arrangement::Line { step, .. } => {
                *step = self.along(Vec2::from(*step), degrees).to_array();
            }
            Arrangement::Grid { spacing, .. } => {
                spacing[0] *= self.along(Vec2::X, degrees).length();
                spacing[1] *= self.along(Vec2::Y, degrees).length();
            }
            Arrangement::Circle { radius, .. } => *radius *= self.by.x,
        }
        new
    }
}

impl Draft<'_> {
    pub fn set_size(&mut self, i: usize, size: Option<[f32; 2]>) {
        self.project.fixtures[i].size = size;
        match size {
            Some(size) => edit::set(self.doc, &edit::fixture(i), "size", edit::numbers(&size)),
            None => edit::unset(self.doc, &edit::fixture(i), "size"),
        }
    }

    /// Moves something to a place in the world. `spots` are where all the
    /// fixtures would be on their own.
    pub fn place_at(&mut self, target: Target, world: Pose, spots: &[Option<Spot>]) {
        let mut local = target.parent(&self.project).locate(world);
        if let Target::Fixture(i) = target
            && let Some(spot) = spots[i]
        {
            local.at -= spot.at;
            local.degrees -= spot.degrees;
        }
        self.set_pose(target, local);
    }

    pub fn stretch(&mut self, selected: &Selected, stretch: Stretch) {
        if selected.spreads {
            self.spread(&selected.targets, stretch);
        } else {
            self.resize(selected, stretch);
        }
    }

    /// Changes how large a single thing is.
    fn resize(&mut self, selected: &Selected, stretch: Stretch) {
        let size = selected.frame.half * 2.0 * stretch.by;
        let [target] = selected.targets[..] else {
            return;
        };
        let start = target.local(&self.project);
        let mut world = target.world(&self.project);
        let before = world.at;
        world.at = stretch.point(world.at);
        // Otherwise rounding would write down a position nobody changed.
        let pose = if world.at.distance(before) < 1e-5 {
            start
        } else {
            let parent = target.parent(&self.project).degrees;
            Pose {
                at: start.at + turn(world.at - before, -parent),
                ..start
            }
        };
        self.set_pose(target, pose);
        match target {
            Target::Fixture(i) => self.set_size(i, Some(size.to_array())),
            Target::Zone(i) => {
                let size = edit::numbers(&size.to_array());
                edit::set(self.doc, &edit::zone(i), "size", size);
            }
            Target::Group(_) => {}
        }
    }

    /// Moves things apart or together, along with whatever is in them.
    fn spread(&mut self, targets: &[Target], stretch: Stretch) {
        let start = self.project.clone();
        let spots = arrange::spots(&start);
        let mut seen = vec![false; start.groups.len()];
        // Outer groups first, as the places of the others depend on them.
        let mut left: Vec<Target> = targets.to_vec();
        while let Some(target) = left.pop() {
            let local = target.local(&start);
            let mut place = local;
            if let Target::Fixture(i) = target
                && let Some(spot) = spots[i]
            {
                place.at += spot.at;
            }
            let mut world = target.parent(&start).place(place);
            world.at = stretch.point(world.at);
            let mut at = target.parent(&self.project).locate(world).at;
            if let Target::Fixture(i) = target
                && let Some(spot) = spots[i]
            {
                at -= spot.at;
            }
            self.set_pose(target, Pose { at, ..local });
            let Target::Group(i) = target else {
                continue;
            };
            if std::mem::replace(&mut seen[i], true) {
                continue;
            }
            let group = &start.groups[i];
            let within = inside(&start, &group.name).into_iter();
            if let Some(arrangement) = &group.arrangement {
                let new = stretch.arrangement(arrangement, world.degrees);
                let path = edit::arrangement(i);
                let (key, value) = match &new {
                    Arrangement::Line { step, .. } => ("step", edit::numbers(step)),
                    Arrangement::Grid { spacing, .. } => ("spacing", edit::numbers(spacing)),
                    Arrangement::Circle { radius, .. } => ("radius", edit::number(*radius)),
                };
                edit::set(self.doc, &path, key, value);
                self.project.groups[i].arrangement = Some(new);
                left.extend(within.filter(|t| matches!(t, Target::Group(_))));
            } else {
                left.extend(within);
            }
        }
    }

    /// Turns things around a point, all by as much.
    pub fn spin(&mut self, targets: &[Target], pivot: Vec2, degrees: f32) {
        let start = self.project.clone();
        let spots = arrange::spots(&start);
        for target in targets {
            let mut world = target.world(&start);
            world.at = pivot + turn(world.at - pivot, degrees);
            world.degrees = tidy_degrees(world.degrees + degrees);
            self.place_at(*target, world, &spots);
        }
    }

    /// Adds fixtures in a row from `a` to `b`, which can be rearranged later.
    pub fn arrange_row(&mut self, fixtures: &[usize], name: &str, a: Vec2, b: Vec2) -> usize {
        let targets: Vec<Target> = fixtures.iter().map(|i| Target::Fixture(*i)).collect();
        let group = self.add_group(name, None, (a + b) * 0.5);
        self.regroup(&targets, Some(name));
        let gaps = fixtures.len().saturating_sub(1).max(1) as f32;
        let line = Arrangement::Line {
            step: ((b - a) / gaps).to_array(),
            rotation_step: 0.0,
        };
        self.arrange(group, Some(line));
        group
    }
}

/// Pulling on a grip, from where it was grabbed.
pub struct Resize {
    pub from: Vec2,
    pub grip: Vec2,
    pub start: Arc<Project>,
    pub selected: Selected,
}

/// Turning things by their handle.
pub struct Spin {
    pub from_degrees: f32,
    pub start: Arc<Project>,
    pub targets: Vec<Target>,
    pub pivot: Vec2,
}

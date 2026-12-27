//! Groups that place what is in them: lines, grids and circles.
//!
//! An arrangement has numbered spots, and the group's fixtures take them in
//! the order they are listed. A fixture's own position and rotation are then
//! small changes from its spot, so they last when the arrangement changes.

use glam::Vec2;

use crate::{
    layout::centered,
    project::{Arrangement, Project},
};

/// Where a fixture goes in its group before its own adjustments.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spot {
    /// Counting from 1.
    pub number: u32,
    pub at: Vec2,
    /// Anticlockwise.
    pub degrees: f32,
}

impl Arrangement {
    /// The place of spot `i`, counting from 0, out of `count`.
    fn place(&self, i: u32, count: u32) -> (Vec2, f32) {
        match self {
            Self::Line {
                step,
                rotation_step,
            } => (
                Vec2::from(*step) * centered(i, count),
                rotation_step * i as f32,
            ),
            Self::Grid {
                columns,
                spacing: [x, y],
            } => {
                let columns = (*columns).max(1);
                let rows = count.div_ceil(columns);
                let at = Vec2::new(
                    x * centered(i % columns, columns),
                    -y * centered(i / columns, rows),
                );
                (at, 0.0)
            }
            Self::Circle {
                radius,
                start,
                arc,
                rotate,
            } => {
                // A full circle must not put the last one on top of the first.
                let gaps = if arc.abs() >= 360.0 {
                    count
                } else {
                    count.saturating_sub(1).max(1)
                };
                let degrees = start + arc * i as f32 / gaps as f32;
                let at = Vec2::from_angle(degrees.to_radians()) * *radius;
                (at, if *rotate { degrees - 90.0 } else { 0.0 })
            }
        }
    }
}

/// The spot of every fixture, or `None` for those that aren't in an arranged
/// group.
pub fn spots(project: &Project) -> Vec<Option<Spot>> {
    let mut spots = vec![None; project.fixtures.len()];
    for group in &project.groups {
        let Some(arrangement) = &group.arrangement else {
            continue;
        };
        let mut next = 1;
        let mut taken = Vec::new();
        for (i, fixture) in project.fixtures.iter().enumerate() {
            if fixture.group.as_ref() == Some(&group.name) {
                let number = fixture.spot.unwrap_or(next).max(1);
                next = number.saturating_add(1);
                taken.push((i, number));
            }
        }
        let last = taken.iter().map(|(_, number)| *number).max();
        let count = last.max(group.spots).unwrap_or(0);
        for (i, number) in taken {
            let (at, turn) = arrangement.place(number - 1, count);
            spots[i] = Some(Spot {
                number,
                at,
                degrees: turn + group.member_rotation,
            });
        }
    }
    spots
}

/// The fixtures in a group in order: its own by spot, then those of the
/// groups inside it.
pub fn members(project: &Project, group: &str) -> Vec<usize> {
    let spots = spots(project);
    let mut found = Vec::new();
    let mut seen = Vec::new();
    collect(project, &spots, group, &mut seen, &mut found);
    found
}

fn collect<'a>(
    project: &'a Project,
    spots: &[Option<Spot>],
    group: &'a str,
    seen: &mut Vec<&'a str>,
    found: &mut Vec<usize>,
) {
    // A project with mistakes can have groups in a loop.
    if seen.contains(&group) {
        return;
    }
    seen.push(group);
    let is_inside = |parent: &Option<String>| parent.as_deref() == Some(group);
    let own = (0..project.fixtures.len()).filter(|i| is_inside(&project.fixtures[*i].group));
    let mut own: Vec<usize> = own.collect();
    own.sort_by_key(|i| spots[*i].map(|spot| spot.number));
    found.extend(own);
    for inner in &project.groups {
        if is_inside(&inner.group) {
            collect(project, spots, &inner.name, seen, found);
        }
    }
}

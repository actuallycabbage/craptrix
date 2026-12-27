//! Where things are in the plane, and moving them without disturbing others.

use craptrix_core::{
    arrange,
    project::{Group, Project},
};
use glam::Vec2;
use toml_edit::DocumentMut;

use super::{Selection, edit};

/// A place within some parent: metres right and up, and degrees anticlockwise.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Pose {
    pub at: Vec2,
    pub degrees: f32,
}

pub fn turn(v: Vec2, degrees: f32) -> Vec2 {
    Vec2::from_angle(degrees.to_radians()).rotate(v)
}

impl Pose {
    pub fn new(at: [f32; 2], degrees: f32) -> Self {
        Self {
            at: at.into(),
            degrees,
        }
    }

    /// Where something placed at `child` within this ends up.
    pub fn place(self, child: Self) -> Self {
        Self {
            at: self.at + turn(child.at, self.degrees),
            degrees: self.degrees + child.degrees,
        }
    }

    /// The reverse of [`Self::place`].
    pub fn locate(self, world: Self) -> Self {
        Self {
            at: turn(world.at - self.at, -self.degrees),
            degrees: world.degrees - self.degrees,
        }
    }
}

pub fn tidy_degrees(degrees: f32) -> f32 {
    let wrapped = (degrees + 180.0).rem_euclid(360.0) - 180.0;
    if wrapped == -180.0 { 180.0 } else { wrapped }
}

/// The world pose of a group, or of the world itself for `None`.
pub fn group_pose(project: &Project, name: Option<&str>) -> Pose {
    let mut pose = Pose::default();
    let mut next = name;
    // Bounded, because a project with mistakes can have groups in a loop.
    for _ in 0..=project.groups.len() {
        let Some(group) = next.and_then(|n| project.groups.iter().find(|g| g.name == n)) else {
            break;
        };
        pose = Pose::new(group.position, group.rotation).place(pose);
        next = group.group.as_deref();
    }
    pose
}

/// Something with a position and rotation in the project file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Target {
    Fixture(usize),
    Group(usize),
    Zone(usize),
}

impl Target {
    pub fn all(selection: &Selection) -> Vec<Self> {
        match selection {
            Selection::Fixtures(set) => set.iter().map(|i| Self::Fixture(*i)).collect(),
            Selection::Group(i) => vec![Self::Group(*i)],
            Selection::Zone(i) => vec![Self::Zone(*i)],
            _ => Vec::new(),
        }
    }

    /// As [`Self::all`], but where everything in an arranged group is selected,
    /// the group itself, so that moving it leaves the arrangement tidy.
    pub fn movable(selection: &Selection, project: &Project) -> Vec<Self> {
        Self::merged(selection, project, |group| group.arrangement.is_some())
    }

    /// As [`Self::movable`], but with every group that is entirely selected.
    pub fn whole(selection: &Selection, project: &Project) -> Vec<Self> {
        Self::merged(selection, project, |_| true)
    }

    fn merged(
        selection: &Selection,
        project: &Project,
        counts: impl Fn(&Group) -> bool,
    ) -> Vec<Self> {
        let Selection::Fixtures(set) = selection else {
            return Self::all(selection);
        };
        let mut whole: Vec<(usize, Vec<usize>)> = (0..project.groups.len())
            .filter(|i| counts(&project.groups[*i]))
            .map(|i| (i, arrange::members(project, &project.groups[i].name)))
            .filter(|(_, inside)| inside.len() > 1 && inside.iter().all(|i| set.contains(i)))
            .collect();
        // Outer groups first, as they take the inner ones along.
        whole.sort_by_key(|(_, inside)| std::cmp::Reverse(inside.len()));
        let mut rest = set.clone();
        let mut targets = Vec::new();
        for (group, inside) in whole {
            if inside.iter().all(|i| rest.contains(i)) {
                rest.retain(|i| !inside.contains(i));
                targets.push(Self::Group(group));
            }
        }
        targets.extend(rest.into_iter().map(Self::Fixture));
        targets
    }

    /// The numbers in the file. For a fixture in an arranged group, they are
    /// how far it is from its spot.
    pub fn local(self, project: &Project) -> Pose {
        match self {
            Self::Fixture(i) => {
                let fixture = &project.fixtures[i];
                Pose::new(fixture.position, fixture.rotation)
            }
            Self::Group(i) => {
                let group = &project.groups[i];
                Pose::new(group.position, group.rotation)
            }
            Self::Zone(i) => {
                let zone = &project.zones[i];
                Pose::new(zone.position, zone.rotation)
            }
        }
    }

    /// The world pose of the group it is in, whose axes those numbers follow.
    pub fn parent(self, project: &Project) -> Pose {
        match self {
            Self::Fixture(i) => group_pose(project, project.fixtures[i].group.as_deref()),
            Self::Group(i) => group_pose(project, project.groups[i].group.as_deref()),
            Self::Zone(_) => Pose::default(),
        }
    }

    pub fn world(self, project: &Project) -> Pose {
        let mut local = self.local(project);
        if let Self::Fixture(i) = self
            && let Some(spot) = arrange::spots(project)[i]
        {
            local.at += spot.at;
            local.degrees += spot.degrees;
        }
        self.parent(project).place(local)
    }

    pub fn set(self, doc: &mut DocumentMut, pose: Pose) {
        let degrees = tidy_degrees(pose.degrees);
        let path = match self {
            Self::Fixture(i) => edit::fixture(i),
            Self::Group(i) => edit::group(i),
            Self::Zone(i) => edit::zone(i),
        };
        let at = edit::numbers(&pose.at.to_array());
        edit::set_unless_default(doc, &path, "position", at, pose.at == Vec2::ZERO);
        let rotation = edit::number(degrees);
        edit::set_unless_default(doc, &path, "rotation", rotation, degrees == 0.0);
    }
}

/// Whether something in the group `name` is, however deeply, in `group`.
pub fn is_inside(project: &Project, name: Option<&str>, group: &str) -> bool {
    let find = |n: &str| project.groups.iter().find(|g| g.name == n);
    let mut next = name;
    for _ in 0..=project.groups.len() {
        match next {
            None => return false,
            Some(n) if n == group => return true,
            Some(n) => next = find(n).and_then(|g: &Group| g.group.as_deref()),
        }
    }
    false
}

/// `"bar"` becomes `"bar 2"`, then `"bar 3"`.
pub fn unused_name(name: &str, taken: &[String]) -> String {
    let is_free = |n: &String| !taken.contains(n);
    let plain = name.to_owned();
    if is_free(&plain) {
        return plain;
    }
    let base = match name.rsplit_once(' ') {
        Some((base, number)) if number.parse::<u32>().is_ok() => base,
        _ => name,
    };
    (2..)
        .map(|n| format!("{base} {n}"))
        .find(is_free)
        .unwrap_or(plain)
}

/// The innermost group that has all of these in it.
pub fn shared_group<'a>(project: &'a Project, targets: &[Target]) -> Option<&'a str> {
    let groups: Vec<Option<&str>> = targets
        .iter()
        .map(|target| match target {
            Target::Fixture(i) => project.fixtures[*i].group.as_deref(),
            Target::Group(i) => project.groups[*i].group.as_deref(),
            Target::Zone(_) => None,
        })
        .collect();
    let mut next = *groups.first()?;
    for _ in 0..=project.groups.len() {
        let name = next?;
        if groups.iter().all(|g| is_inside(project, *g, name)) {
            return Some(name);
        }
        let group = project.groups.iter().find(|g| g.name == name);
        next = group.and_then(|g| g.group.as_deref());
    }
    None
}

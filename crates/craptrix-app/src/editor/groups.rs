//! Moving fixtures in and out of groups, and between the spots of those that
//! are arranged.
//!
//! Several changes in a row each have to see what the last one did, so these
//! all keep a copy of the project in step with the text.

use craptrix_core::{
    address::Address,
    arrange,
    project::{Arrangement, Group, Project},
};
use glam::Vec2;
use toml_edit::{DocumentMut, Table, Value};

use super::{
    addressing::{next_free, next_id},
    edit,
    place::{Pose, Target, group_pose, is_inside, tidy_degrees, unused_name},
};

/// Which spot fixtures are on.
type Spots = Vec<(usize, u32)>;

pub struct Draft<'a> {
    pub doc: &'a mut DocumentMut,
    pub project: Project,
}

pub const KINDS: [&str; 4] = ["Free", "Line", "Grid", "Circle"];

pub fn kind(arrangement: Option<&Arrangement>) -> &'static str {
    match arrangement {
        None => KINDS[0],
        Some(Arrangement::Line { .. }) => KINDS[1],
        Some(Arrangement::Grid { .. }) => KINDS[2],
        Some(Arrangement::Circle { .. }) => KINDS[3],
    }
}

/// Every name in use, of fixtures and groups.
pub fn names(project: &Project) -> Vec<String> {
    let fixtures = project.fixtures.iter().map(|f| f.name.clone());
    let groups = project.groups.iter().map(|g| g.name.clone());
    fixtures.chain(groups).collect()
}

/// The fixtures directly in an arranged group, in the order they are listed.
pub fn on_spots(project: &Project, group: &str) -> Spots {
    let spots = arrange::spots(project);
    let own = |i: &usize| project.fixtures[*i].group.as_deref() == Some(group);
    (0..project.fixtures.len())
        .filter(own)
        .filter_map(|i| Some((i, spots[i]?.number)))
        .collect()
}

fn last(spots: &Spots) -> u32 {
    spots.iter().map(|(_, n)| *n).max().unwrap_or(0)
}

/// Moves everything after spot `n` up, unless someone else is still on it.
/// Says whether it did.
fn close_up(spots: &mut Spots, n: u32) -> bool {
    let is_free = spots.iter().all(|(_, other)| *other != n);
    if is_free {
        for (_, other) in spots.iter_mut().filter(|(_, other)| *other > n) {
            *other -= 1;
        }
    }
    is_free
}

impl<'a> Draft<'a> {
    pub fn new(doc: &'a mut DocumentMut, project: &Project) -> Self {
        Self {
            doc,
            project: project.clone(),
        }
    }

    fn group_index(&self, name: &str) -> Option<usize> {
        self.project.groups.iter().position(|g| g.name == name)
    }

    fn is_arranged(&self, name: &str) -> bool {
        self.group_index(name)
            .is_some_and(|i| self.project.groups[i].arrangement.is_some())
    }

    pub fn set_pose(&mut self, target: Target, pose: Pose) {
        target.set(self.doc, pose);
        let (at, degrees) = (pose.at.to_array(), tidy_degrees(pose.degrees));
        match target {
            Target::Fixture(i) => {
                let fixture = &mut self.project.fixtures[i];
                (fixture.position, fixture.rotation) = (at, degrees);
            }
            Target::Group(i) => {
                let group = &mut self.project.groups[i];
                (group.position, group.rotation) = (at, degrees);
            }
            Target::Zone(_) => {}
        }
    }

    fn set_spot(&mut self, i: usize, spot: Option<u32>) {
        self.project.fixtures[i].spot = spot;
        match spot {
            Some(n) => edit::set(self.doc, &edit::fixture(i), "spot", i64::from(n)),
            None => edit::unset(self.doc, &edit::fixture(i), "spot"),
        }
    }

    /// Writes down who is where, which is only needed when it isn't simply the
    /// next spot.
    fn assign(&mut self, mut spots: Spots) {
        spots.sort_unstable();
        let mut next = 1;
        for (i, n) in spots {
            self.set_spot(i, (n != next).then_some(n));
            next = n + 1;
        }
    }

    fn spot_count(&self, group: &str) -> u32 {
        let spots = self.group_index(group);
        let spots = spots.and_then(|i| self.project.groups[i].spots);
        last(&on_spots(&self.project, group)).max(spots.unwrap_or(0))
    }

    /// Moves everything up so that no spot is empty.
    pub fn close_gaps(&mut self, group: &str) {
        let mut spots = on_spots(&self.project, group);
        for n in (1..=last(&spots)).rev() {
            close_up(&mut spots, n);
        }
        self.assign(spots);
        self.set_spots(group, 0);
    }

    /// Has a group keep `count` spots, even if the last ones are empty. One
    /// with nothing in it has no use for them.
    pub fn set_spots(&mut self, group: &str, count: u32) {
        let Some(i) = self.group_index(group) else {
            return;
        };
        let used = last(&on_spots(&self.project, group));
        let count = Some(count).filter(|n| used > 0 && *n > used);
        self.project.groups[i].spots = count;
        match count {
            Some(n) => edit::set(self.doc, &edit::group(i), "spots", i64::from(n)),
            None => edit::unset(self.doc, &edit::group(i), "spots"),
        }
    }

    /// Puts a fixture on a spot of its group. If that is taken, whoever is
    /// there and after it moves along.
    pub fn move_to_spot(&mut self, i: usize, spot: u32) {
        let Some(group) = self.project.fixtures[i].group.clone() else {
            return;
        };
        let mut spots = on_spots(&self.project, &group);
        let Some(at) = spots.iter().position(|(f, _)| *f == i) else {
            return;
        };
        let (_, old) = spots.remove(at);
        close_up(&mut spots, old);
        if spots.iter().any(|(_, n)| *n == spot) {
            for (_, n) in spots.iter_mut().filter(|(_, n)| *n >= spot) {
                *n += 1;
            }
        }
        spots.push((i, spot));
        self.assign(spots);
    }

    /// Puts things in a group, or in none. They don't appear to move, unless
    /// the group is arranged: then fixtures take the spots after the last.
    /// The spots they leave stay empty, so that nothing else moves.
    pub fn regroup(&mut self, targets: &[Target], group: Option<&str>) {
        let worlds: Vec<Pose> = targets.iter().map(|t| t.world(&self.project)).collect();
        for (target, world) in targets.iter().zip(worlds) {
            let (path, old) = match target {
                Target::Fixture(i) => (edit::fixture(*i), &mut self.project.fixtures[*i].group),
                Target::Group(i) => (edit::group(*i), &mut self.project.groups[*i].group),
                Target::Zone(_) => continue,
            };
            if old.as_deref() == group {
                continue;
            }
            let old = old.clone();
            let mut left = Spots::new();
            let mut count = 0;
            if let (Target::Fixture(i), Some(old)) = (target, &old) {
                left = on_spots(&self.project, old);
                count = self.spot_count(old);
                left.retain(|(f, _)| f != i);
                self.set_spot(*i, None);
            }
            // Before it joins, as that alone would shift those listed after it.
            let joined = group.filter(|name| self.is_arranged(name));
            let joined = joined.map(|name| on_spots(&self.project, name));
            let new = group.map(str::to_owned);
            match target {
                Target::Fixture(i) => self.project.fixtures[*i].group = new,
                Target::Group(i) => self.project.groups[*i].group = new,
                Target::Zone(_) => {}
            }
            match group {
                Some(name) => edit::set(self.doc, &path, "group", name),
                None => edit::unset(self.doc, &path, "group"),
            }
            self.assign(left);
            if let Some(old) = &old {
                self.set_spots(old, count);
            }
            match (target, joined) {
                (Target::Fixture(i), Some(mut spots)) => {
                    self.set_pose(*target, Pose::default());
                    spots.push((*i, last(&spots) + 1));
                    self.assign(spots);
                }
                _ => {
                    let pose = group_pose(&self.project, group).locate(world);
                    self.set_pose(*target, pose);
                }
            }
        }
    }

    /// For a fixture that is new, and so listed after all the others.
    fn take_last_spot(&mut self, i: usize, group: &str) {
        let mut spots = on_spots(&self.project, group);
        spots.retain(|(f, _)| *f != i);
        spots.push((i, last(&spots) + 1));
        self.assign(spots);
    }

    /// Copies fixtures, and returns the copies. In an arranged group they go
    /// on the end, and elsewhere next to the original. If the originals have
    /// addresses, the copies get the next free ones after them.
    pub fn duplicate(&mut self, fixtures: &[usize]) -> Vec<usize> {
        let mut taken = names(&self.project);
        let mut copies = Vec::new();
        let mut patched = Vec::new();
        let last = fixtures
            .iter()
            .filter_map(|i| self.project.fixtures[*i].address)
            .max();
        for i in fixtures {
            let mut fixture = self.project.fixtures[*i].clone();
            fixture.name = unused_name(&fixture.name, &taken);
            taken.push(fixture.name.clone());
            edit::duplicate_fixture(self.doc, *i, &fixture.name);
            let copy = self.project.fixtures.len();
            if fixture.address.take().is_some() {
                edit::unset(self.doc, &edit::fixture(copy), "address");
                patched.push(copy);
            }
            fixture.id = 0;
            let group = fixture.group.clone();
            let [x, up] = fixture.position;
            self.project.fixtures.push(fixture);
            match group.filter(|name| self.is_arranged(name)) {
                Some(name) => {
                    self.set_pose(Target::Fixture(copy), Pose::default());
                    self.take_last_spot(copy, &name);
                }
                None => {
                    // Offset, so that the copy doesn't hide the original.
                    let mut pose = Target::Fixture(copy).local(&self.project);
                    pose.at = Vec2::new(x + 0.5, up - 0.5);
                    self.set_pose(Target::Fixture(copy), pose);
                }
            }
            copies.push(copy);
        }
        if let Some(last) = last {
            self.patch_next(&patched, last.position());
        }
        self.number(&copies, next_id(&self.project));
        copies
    }

    /// Gives fixtures an address, or none, each its own.
    pub fn patch(&mut self, fixtures: &[usize], addresses: &[Option<Address>]) {
        for (i, address) in fixtures.iter().zip(addresses) {
            self.project.fixtures[*i].address = *address;
            let path = edit::fixture(*i);
            match address {
                Some(address) => edit::set(self.doc, &path, "address", address.to_string()),
                None => edit::unset(self.doc, &path, "address"),
            }
        }
    }

    /// The next free addresses from there on.
    pub fn patch_next(&mut self, fixtures: &[usize], from: u64) {
        let addresses = next_free(&self.project, fixtures, from);
        self.patch(fixtures, &addresses);
    }

    /// Counts up from `first`. Any others with those IDs get the old ones in
    /// exchange.
    pub fn number(&mut self, fixtures: &[usize], first: u32) {
        for (i, id) in fixtures.iter().zip(first..=u32::MAX) {
            let old = self.project.fixtures[*i].id;
            let holder = self.project.fixtures.iter().position(|f| f.id == id);
            if let Some(other) = holder.filter(|other| other != i) {
                let free = match old {
                    0 => next_id(&self.project),
                    old => old,
                };
                self.set_id(other, free);
            }
            self.set_id(*i, id);
        }
    }

    fn set_id(&mut self, i: usize, id: u32) {
        self.project.fixtures[i].id = id;
        edit::set(self.doc, &edit::fixture(i), "id", i64::from(id));
    }

    /// Adds several fixtures of a kind, called `name` and numbered if there are
    /// more, and returns them. They aren't patched yet.
    pub fn insert(
        &mut self,
        profile: &str,
        mode: Option<&str>,
        name: &str,
        count: usize,
        at: Vec2,
    ) -> Vec<usize> {
        let mut taken = names(&self.project);
        let (base, mut number) = match name.rsplit_once(' ') {
            Some((base, n)) if n.parse::<u32>().is_ok() => (base, n.parse().unwrap_or(1)),
            _ => (name, 1),
        };
        let mut new = Vec::new();
        for n in 0..count {
            let name = if count == 1 {
                unused_name(name, &taken)
            } else {
                loop {
                    let name = format!("{base} {number}");
                    number += 1;
                    if !taken.contains(&name) {
                        break name;
                    }
                }
            };
            let i = self.add_unpatched(&name, profile, None, at + Vec2::X * (n as f32 * 0.5));
            taken.push(name);
            if let Some(mode) = mode {
                edit::set(self.doc, &edit::fixture(i), "mode", mode);
                self.project.fixtures[i].mode = Some(mode.to_owned());
            }
            new.push(i);
        }
        new
    }

    /// Adds a fixture on the last spot of an arranged group, or at `at`, with
    /// the next ID and the next free address.
    #[cfg(test)]
    pub fn add(&mut self, profile: &str, group: Option<&str>, at: Vec2) -> usize {
        let name = unused_name(profile, &names(&self.project));
        let i = self.add_unpatched(&name, profile, group, at);
        self.number(&[i], next_id(&self.project));
        self.patch_next(&[i], super::addressing::beginning());
        i
    }

    fn add_unpatched(&mut self, name: &str, profile: &str, group: Option<&str>, at: Vec2) -> usize {
        let i = self.project.fixtures.len();
        let mut entries = vec![("name", Value::from(name)), ("profile", profile.into())];
        entries.extend(group.map(|group| ("group", group.into())));
        let mut fixture = craptrix_core::project::Fixture::new(name, profile);
        fixture.group = group.map(str::to_owned);
        edit::append(self.doc, &[], "fixtures", Table::from_iter(entries));
        self.project.fixtures.push(fixture);
        match group.filter(|name| self.is_arranged(name)) {
            Some(name) => self.take_last_spot(i, name),
            None => self.set_pose(Target::Fixture(i), Pose { at, degrees: 0.0 }),
        }
        i
    }

    /// Deletes fixtures. Those after them on an arranged group
    /// move up, unless `keep_gaps`.
    pub fn delete(&mut self, fixtures: &[usize], keep_gaps: bool) {
        let arranged = self
            .project
            .groups
            .iter()
            .filter(|g| g.arrangement.is_some());
        let arranged: Vec<String> = arranged.map(|g| g.name.clone()).collect();
        for group in &arranged {
            let mut spots = on_spots(&self.project, group);
            let mut gone: Vec<u32> = spots
                .iter()
                .filter(|(i, _)| fixtures.contains(i))
                .map(|(_, n)| *n)
                .collect();
            if gone.is_empty() {
                continue;
            }
            let mut count = self.spot_count(group);
            spots.retain(|(i, _)| !fixtures.contains(i));
            if !keep_gaps {
                gone.sort_unstable();
                gone.dedup();
                for n in gone.into_iter().rev() {
                    count -= u32::from(close_up(&mut spots, n));
                }
            }
            for i in fixtures {
                if self.project.fixtures[*i].group.as_ref() == Some(group) {
                    self.project.fixtures[*i].group = None;
                }
            }
            self.assign(spots);
            self.set_spots(group, count);
        }
        let mut fixtures = fixtures.to_vec();
        fixtures.sort_unstable();
        for i in fixtures.into_iter().rev() {
            self.project.fixtures.remove(i);
            edit::remove(self.doc, &[], "fixtures", i);
        }
    }

    /// Deletes a group and everything in it.
    pub fn delete_group(&mut self, i: usize) {
        let name = self.project.groups[i].name.clone();
        self.delete(&arrange::members(&self.project, &name), false);
        for i in (0..self.project.groups.len()).rev() {
            let inner = self.project.groups[i].name.clone();
            if is_inside(&self.project, Some(&inner), &name) {
                edit::remove(self.doc, &[], "groups", i);
                // The rest still have to find their way up to the outer one.
                self.project.groups[i].group = Some(name.clone()).filter(|n| *n != inner);
            }
        }
        let project = self.project.clone();
        self.project
            .groups
            .retain(|g| !is_inside(&project, Some(&g.name), &name));
    }

    /// Adds copies of the last fixture in a group, or deletes the last ones.
    pub fn set_count(&mut self, group: &str, count: usize) {
        let mut spots = on_spots(&self.project, group);
        spots.sort_by_key(|(_, n)| *n);
        if let Some((i, _)) = spots.last()
            && count > spots.len()
        {
            self.duplicate(&vec![*i; count - spots.len()]);
        } else {
            let extra: Vec<usize> = spots.iter().skip(count).map(|(i, _)| *i).collect();
            self.delete(&extra, false);
        }
    }

    /// Changes how a group is arranged. Freeing it leaves everything in place.
    pub fn arrange(&mut self, i: usize, arrangement: Option<Arrangement>) {
        let name = self.project.groups[i].name.clone();
        let own = |f: &usize| self.project.fixtures[*f].group.as_ref() == Some(&name);
        let own: Vec<usize> = (0..self.project.fixtures.len()).filter(own).collect();
        let before = self.project.clone();
        let worlds: Vec<Pose> = own
            .iter()
            .map(|i| Target::Fixture(*i).world(&before))
            .collect();
        let was_free = before.groups[i].arrangement.is_none();
        self.project.groups[i].arrangement = arrangement.clone();
        let path = edit::group(i);
        if let Some(arrangement) = arrangement {
            edit::set(self.doc, &path, "arrangement", written(&arrangement));
            if was_free {
                // Their old places would be nonsense as distances from a spot,
                // but keep them turned the way they all are.
                let parent = group_pose(&self.project, Some(&name)).degrees;
                let turns: Vec<f32> = worlds
                    .iter()
                    .map(|w| tidy_degrees(w.degrees - parent))
                    .collect();
                if let [first, rest @ ..] = &turns[..]
                    && rest.iter().all(|t| (t - first).abs() < 0.01)
                {
                    self.set_member_rotation(i, *first);
                }
                for i in own {
                    self.set_pose(Target::Fixture(i), Pose::default());
                }
            }
            return;
        }
        for key in ["arrangement", "spots", "member_rotation"] {
            edit::unset(self.doc, &path, key);
        }
        self.project.groups[i].spots = None;
        self.project.groups[i].member_rotation = 0.0;
        let parent = group_pose(&self.project, Some(&name));
        for (i, world) in own.into_iter().zip(worlds) {
            self.set_spot(i, None);
            self.set_pose(Target::Fixture(i), parent.locate(world));
        }
    }

    pub fn set_member_rotation(&mut self, i: usize, degrees: f32) {
        self.project.groups[i].member_rotation = degrees;
        let value = edit::number(degrees);
        let path = edit::group(i);
        edit::set_unless_default(self.doc, &path, "member_rotation", value, degrees == 0.0);
    }

    /// Removes a group, handing what was in it to the one around it.
    pub fn dissolve(&mut self, i: usize) {
        let group = self.project.groups[i].clone();
        self.arrange(i, None);
        // Not to an arranged one, as that would put them on its spots.
        let outer = self.free_group(group.group.filter(|name| *name != group.name));
        let targets = inside(&self.project, &group.name);
        self.regroup(&targets, outer.as_deref());
        self.project.groups.remove(i);
        edit::remove(self.doc, &[], "groups", i);
    }

    /// The closest group around something in `group` that isn't arranged.
    fn free_group(&self, group: Option<String>) -> Option<String> {
        let mut next = group;
        for _ in 0..=self.project.groups.len() {
            let i = self.group_index(next.as_deref()?)?;
            let group = &self.project.groups[i];
            if group.arrangement.is_none() {
                return next;
            }
            next = group.group.clone();
        }
        None
    }

    pub fn rename_group(&mut self, i: usize, name: &str) {
        let old = self.project.groups[i].name.clone();
        for target in inside(&self.project, &old) {
            match target {
                Target::Fixture(i) => edit::set(self.doc, &edit::fixture(i), "group", name),
                Target::Group(i) => edit::set(self.doc, &edit::group(i), "group", name),
                Target::Zone(_) => {}
            }
        }
        edit::set(self.doc, &edit::group(i), "name", name);
    }

    pub fn rename_fixture(&mut self, i: usize, name: &str) {
        self.project.fixtures[i].name = name.to_owned();
        edit::set(self.doc, &edit::fixture(i), "name", name);
    }

    /// Adds an empty group.
    pub fn add_group(&mut self, name: &str, outer: Option<&str>, at: Vec2) -> usize {
        let mut entries = vec![
            ("name", Value::from(name)),
            ("position", edit::numbers(&at.to_array())),
        ];
        entries.extend(outer.map(|outer| ("group", outer.into())));
        edit::append(self.doc, &[], "groups", Table::from_iter(entries));
        self.project.groups.push(Group {
            name: name.to_owned(),
            group: outer.map(str::to_owned),
            position: at.to_array(),
            depth: 0.0,
            rotation: 0.0,
            arrangement: None,
            spots: None,
            member_rotation: 0.0,
        });
        self.project.groups.len() - 1
    }

    /// Makes an arranged group out of fixtures, or out of copies of one.
    pub fn arrange_fixtures(&mut self, fixtures: &[usize], kind: &str) -> usize {
        let first = &self.project.fixtures[fixtures[0]];
        let outer = self.free_group(first.group.clone());
        let parent = group_pose(&self.project, outer.as_deref());
        let targets: Vec<Target> = fixtures.iter().map(|i| Target::Fixture(*i)).collect();
        let places: Vec<Pose> = targets
            .iter()
            .map(|t| parent.locate(t.world(&self.project)))
            .collect();
        let points: Vec<Vec2> = places.iter().map(|p| p.at).collect();
        let middle = points.iter().sum::<Vec2>() / points.len() as f32;
        let arrangement = like(kind, 4.max(points.len()), &points);

        let base = match first.name.rsplit_once(' ') {
            Some((base, number)) if number.parse::<u32>().is_ok() => base,
            _ => &first.name,
        };
        let alone = fixtures.len() == 1;
        let old = first.name.clone();
        let mut taken = names(&self.project);
        if alone {
            // The group takes over the name.
            taken.retain(|name| *name != old);
        }
        let name = unused_name(base, &taken);
        let group = self.add_group(&name, outer.as_deref(), middle);
        self.regroup(&targets, Some(&name));
        self.arrange(group, arrangement);
        if alone {
            taken.push(name.clone());
            let renamed = unused_name(&format!("{name} 1"), &taken);
            self.rename_fixture(fixtures[0], &renamed);
            self.set_count(&name, 4);
        }
        group
    }
}

/// An arrangement to start from, roughly the size of what is there.
pub fn like(kind: &str, count: usize, points: &[Vec2]) -> Option<Arrangement> {
    let round = |v: f32| (v * 10.0).round() / 10.0;
    let middle = points.iter().sum::<Vec2>() / points.len().max(1) as f32;
    let reach = points
        .iter()
        .map(|p| p.distance(middle))
        .fold(0.0, f32::max);
    match kind {
        "Line" => {
            let ends = points.first().zip(points.last());
            let gaps = points.len().saturating_sub(1).max(1) as f32;
            let step = ends
                .map_or(Vec2::ZERO, |(a, b)| (*b - *a) / gaps)
                .map(round);
            Some(Arrangement::Line {
                step: if step.length() < 0.1 { Vec2::X } else { step }.to_array(),
                rotation_step: 0.0,
            })
        }
        "Grid" => Some(Arrangement::Grid {
            columns: (count as f32).sqrt().ceil().max(1.0) as u32,
            spacing: [1.0, 1.0],
        }),
        "Circle" => Some(Arrangement::Circle {
            radius: if reach < 0.2 { 1.5 } else { round(reach) },
            start: 90.0,
            arc: 360.0,
            rotate: true,
        }),
        _ => None,
    }
}

fn written(arrangement: &Arrangement) -> Value {
    match arrangement {
        Arrangement::Line { step, .. } => {
            edit::inline([("type", "line".into()), ("step", edit::numbers(step))])
        }
        Arrangement::Grid { columns, spacing } => edit::inline([
            ("type", "grid".into()),
            ("columns", i64::from(*columns).into()),
            ("spacing", edit::numbers(spacing)),
        ]),
        Arrangement::Circle { radius, .. } => {
            edit::inline([("type", "circle".into()), ("radius", edit::number(*radius))])
        }
    }
}

/// What is directly inside a group.
pub fn inside(project: &Project, group: &str) -> Vec<Target> {
    let inside = |g: &Option<String>| g.as_deref() == Some(group);
    let fixtures = (0..project.fixtures.len())
        .filter(|i| inside(&project.fixtures[*i].group))
        .map(Target::Fixture);
    let groups = (0..project.groups.len())
        .filter(|i| inside(&project.groups[*i].group))
        .map(Target::Group);
    fixtures.chain(groups).collect()
}

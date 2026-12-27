//! Copying parts of the rig, and pasting them somewhere else.
//!
//! What goes on the clipboard is a piece of project file, so it can be pasted
//! in another project, or in a text editor.

use std::collections::HashMap;

use craptrix_core::{arrange, project::Project};
use eframe::egui::{Context, Event, Id};
use glam::Vec2;
use toml_edit::{DocumentMut, value};

use super::{
    Editor, Selection, Workspace,
    addressing::{beginning, next_id},
    edit,
    groups::{Draft, names},
    place::{Target, unused_name},
};

/// From the original to a copy that isn't put anywhere in particular.
const ASIDE: Vec2 = Vec2::new(0.5, -0.5);

/// Writes `targets`, with everything in them, as a project of their own. What
/// isn't in one of those groups gets its place in the world instead.
fn write(doc: &mut DocumentMut, project: &Project, targets: &[Target]) -> String {
    let mut part = DocumentMut::new();
    let mut groups = Vec::new();
    let mut fixtures = Vec::new();
    for target in targets {
        match target {
            Target::Fixture(i) => fixtures.push(*i),
            Target::Group(i) => {
                let name = &project.groups[*i].name;
                groups.extend((0..project.groups.len()).filter(|g| {
                    super::place::is_inside(project, Some(&project.groups[*g].name), name)
                }));
                fixtures.extend(arrange::members(project, name));
            }
            Target::Zone(i) => {
                if let Some(table) = edit::table(doc, &edit::zone(*i)) {
                    edit::append(&mut part, &[], "zones", table);
                }
            }
        }
    }
    // In the order of the file, which spots go by.
    groups.sort_unstable();
    fixtures.sort_unstable();
    let all = groups.into_iter().map(Target::Group);
    let all = all.chain(fixtures.into_iter().map(Target::Fixture));
    let (mut group_count, mut fixture_count) = (0, 0);
    for target in all {
        let (path, key, copy) = match target {
            Target::Group(i) => {
                group_count += 1;
                (edit::group(i), "groups", Target::Group(group_count - 1))
            }
            Target::Fixture(i) => {
                fixture_count += 1;
                let copy = Target::Fixture(fixture_count - 1);
                (edit::fixture(i), "fixtures", copy)
            }
            Target::Zone(_) => continue,
        };
        let Some(mut table) = edit::table(doc, &path) else {
            continue;
        };
        let is_loose = targets.contains(&target);
        if is_loose {
            table.remove("group");
            table.remove("spot");
        }
        edit::append(&mut part, &[], key, table);
        if is_loose {
            copy.set(&mut part, target.world(project));
        }
    }
    part.to_string()
}

/// Where the things in a copied part are, from their middle.
fn middle(part: &Project) -> Option<Vec2> {
    let groups = part.groups.iter().filter(|g| g.group.is_none());
    let fixtures = part.fixtures.iter().filter(|f| f.group.is_none());
    let places = groups
        .map(|g| g.position)
        .chain(fixtures.map(|f| f.position));
    let places = places.chain(part.zones.iter().map(|z| z.position));
    let (min, max) = places
        .map(|p| (Vec2::from(p), Vec2::from(p)))
        .reduce(|(a, b), (c, d)| (a.min(c), b.max(d)))?;
    Some((min + max) * 0.5)
}

impl Draft<'_> {
    /// Adds everything in `part` under names that are still free, `moved` from
    /// where it was. They get the next IDs, and those that had an address the next free ones.
    fn paste(&mut self, part: &mut DocumentMut, parsed: &Project, moved: Vec2) -> Selection {
        let mut taken = names(&self.project);
        let mut renamed = HashMap::new();
        for group in &parsed.groups {
            let name = unused_name(&group.name, &taken);
            taken.push(name.clone());
            renamed.insert(group.name.clone(), name);
        }
        let (mut loose, mut fixtures) = (Vec::new(), Vec::new());
        for (i, group) in parsed.groups.iter().enumerate() {
            let Some(mut table) = edit::table(part, &edit::group(i)) else {
                continue;
            };
            let mut group = group.clone();
            group.name = renamed[&group.name].clone();
            group.group = group.group.and_then(|name| renamed.get(&name).cloned());
            table.insert("name", value(&group.name));
            match &group.group {
                Some(outer) => table.insert("group", value(outer)),
                None => table.remove("group"),
            };
            edit::append(self.doc, &[], "groups", table);
            let target = Target::Group(self.project.groups.len());
            if group.group.is_none() {
                loose.push(target);
            }
            self.project.groups.push(group);
        }
        let mut patched = Vec::new();
        for (i, fixture) in parsed.fixtures.iter().enumerate() {
            let Some(mut table) = edit::table(part, &edit::fixture(i)) else {
                continue;
            };
            let mut fixture = fixture.clone();
            let copy = self.project.fixtures.len();
            fixture.name = unused_name(&fixture.name, &taken);
            taken.push(fixture.name.clone());
            fixture.group = fixture.group.and_then(|name| renamed.get(&name).cloned());
            table.insert("name", value(&fixture.name));
            match &fixture.group {
                Some(group) => table.insert("group", value(group)),
                None => table.remove("group"),
            };
            table.remove("id");
            table.remove("address");
            fixture.id = 0;
            if fixture.address.take().is_some() {
                patched.push(copy);
            }
            edit::append(self.doc, &[], "fixtures", table);
            if fixture.group.is_none() {
                loose.push(Target::Fixture(copy));
            }
            self.project.fixtures.push(fixture);
            fixtures.push(copy);
        }
        for target in &loose {
            let mut pose = target.local(&self.project);
            pose.at += moved;
            self.set_pose(*target, pose);
        }
        // After the originals, or wherever there is room in another project.
        let last = parsed.fixtures.iter().filter_map(|f| f.address).max();
        self.patch_next(&patched, last.map_or(beginning(), |a| a.position()));
        self.number(&fixtures, next_id(&self.project));
        match loose[..] {
            [Target::Group(i)] => Selection::Group(i),
            _ => Selection::Fixtures(fixtures.into_iter().collect()),
        }
    }
}

impl Editor {
    /// What is selected, as text.
    pub(super) fn copied(&self) -> Option<String> {
        let targets = Target::whole(&self.selection, &self.document.project);
        if targets.is_empty() {
            return None;
        }
        let mut doc = self.document.parsed();
        Some(write(&mut doc, &self.document.project, &targets))
    }

    pub(super) fn copy(&self, ctx: &Context) -> bool {
        let text = self.copied();
        let any = text.is_some();
        if let Some(text) = text {
            ctx.copy_text(text);
        }
        any
    }

    pub(super) fn cut(&mut self, ctx: &Context) {
        if self.copy(ctx) {
            self.delete(false);
        }
    }

    /// Puts copied things around `at`, or next to where they were.
    pub(super) fn paste(&mut self, text: &str, at: Option<Vec2>) {
        // Whatever else people copy isn't meant for us.
        let Some(part) = Project::parse_part(text) else {
            return;
        };
        let Some(middle) = middle(&part) else {
            return;
        };
        let moved = at.map_or(ASIDE, |at| self.canvas.snapped(at - middle, false));
        self.add_part(text, &part, moved, None);
    }

    /// Copies the selection to right where it is, and selects the copy.
    pub(super) fn copy_in_place(&mut self, control: Id) {
        if let Some(text) = self.copied()
            && let Some(part) = Project::parse_part(&text)
        {
            self.add_part(&text, &part, Vec2::ZERO, Some(control));
        }
    }

    /// Copies whole groups as groups of their own.
    pub(super) fn duplicate_aside(&mut self) {
        if let Some(text) = self.copied() {
            self.paste(&text, None);
        }
    }

    fn add_part(&mut self, text: &str, part: &Project, moved: Vec2, control: Option<Id>) {
        let Ok(mut doc) = text.parse::<DocumentMut>() else {
            return;
        };
        if self.workspace == Workspace::Video {
            let first = self.document.project.zones.len();
            let missing = |name: &String| !self.document.project.sources.contains_key(name);
            if let Some(zone) = part.zones.iter().find(|z| missing(&z.source)) {
                self.message = Some(format!("No source called {:?} here.", zone.source));
                return;
            }
            self.document.edit(control, |d| {
                for (i, zone) in part.zones.iter().enumerate() {
                    if let Some(table) = edit::table(&mut doc, &edit::zone(i)) {
                        edit::append(d, &[], "zones", table);
                        let at = Vec2::from(zone.position) + moved;
                        let at = edit::numbers(&at.to_array());
                        edit::set(d, &edit::zone(first + i), "position", at);
                    }
                }
            });
            if !part.zones.is_empty() {
                self.selection = Selection::Zone(first + part.zones.len() - 1);
            }
            return;
        }
        if part.fixtures.is_empty() && part.groups.is_empty() {
            return;
        }
        let project = self.document.with_all_profiles();
        let unknown = |name: &&String| !project.profiles.contains_key(*name);
        if let Some(name) = part.fixtures.iter().map(|f| &f.profile).find(unknown) {
            self.message = Some(format!("No profile called {name:?} here. Add it first."));
            return;
        }
        let mut selection = Selection::None;
        self.document.edit(control, |d| {
            selection = Draft::new(d, &project).paste(&mut doc, part, moved);
        });
        self.selection = selection;
    }

    /// Copy, cut and paste, which the system has its own keys for.
    pub(super) fn clipboard_events(&mut self, ctx: &Context) {
        for event in ctx.input(|i| i.events.clone()) {
            match event {
                Event::Copy => {
                    self.copy(ctx);
                }
                Event::Cut => self.cut(ctx),
                Event::Paste(text) => {
                    let pointer = ctx.input(|i| i.pointer.latest_pos());
                    // Unless that was for a clipboard with nothing on it.
                    let menu = self.pasting_at.take();
                    let menu = menu.filter(|(_, asked)| asked.elapsed().as_secs() < 1);
                    let at = match menu {
                        // The pointer is only where the menu was.
                        Some((at, _)) => at,
                        None => pointer.and_then(|p| self.stage_position(p)),
                    };
                    self.paste(&text, at);
                }
                _ => {}
            }
        }
    }
}

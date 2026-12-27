//! Details of whatever is selected.

use craptrix_core::{
    BlendMode, arrange,
    dmx::UNIVERSE_SIZE,
    project::{Arrangement, Look, Mode, Project, Source},
};
use craptrix_source::ndi;
use eframe::egui::{Id, Response, ScrollArea, Ui, color_picker::color_edit_button_rgb};
use toml_edit::Value;

use super::{
    Editor, Selection, Workspace, addressing, edit,
    fields::{
        ACROSS, SIDES, choose, count, drag, field, footer, heading, resized, row, section, stack,
        text, title,
    },
    groups::{Draft, KINDS, kind, like, on_spots},
    place::{Pose, Target},
    placing::natural_box,
    rig::zone_name,
};
use crate::engine::lock;

pub const NO_GROUP: &str = "(none)";

impl Editor {
    pub(super) fn inspector(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            let project = self.document.project.clone();
            let on_stage = self.workspace == Workspace::Stage;
            match self.selection.clone() {
                Selection::None | Selection::Node(_) => {
                    ui.weak(match self.workspace {
                        Workspace::Video => "Select a source or zone to edit it",
                        Workspace::Profiles => "Select a profile to edit it",
                        Workspace::Stage => "Select a fixture or group to edit it",
                        _ => "Select a fixture to edit it",
                    });
                }
                Selection::Fixtures(set) => match Vec::from_iter(set)[..] {
                    [i] if on_stage => self.inspect_placing(ui, &project, i),
                    [i] => self.inspect_fixture(ui, &project, i),
                    ref many => self.inspect_many(ui, &project, many),
                },
                Selection::Group(i) => self.inspect_group(ui, &project, i),
                Selection::Zone(i) => self.inspect_zone(ui, &project, i),
                Selection::Source(name) => self.inspect_source(ui, &project, &name),
                Selection::Profile(name) => self.inspect_profile(ui, &name),
            }
        });
    }

    /// Position and rotation, which most things have.
    fn pose_rows(&mut self, ui: &mut Ui, target: Target) {
        let mut pose = target.local(&self.document.project);
        let spot = match target {
            Target::Fixture(i) => arrange::spots(&self.document.project)[i],
            _ => None,
        };
        title(ui, if spot.is_some() { "Offset" } else { "Position" }).on_hover_text(
            match (
                spot,
                target.parent(&self.document.project) == Pose::default(),
            ) {
                (Some(_), _) => "From its spot",
                (_, false) => "From the middle of its group",
                (_, true) => "Right and up from 0, 0",
            },
        );
        let mut at = pose.at.to_array();
        if let Some((r, _)) = row(ui, &mut at, &ACROSS, 0.02, " m", None) {
            pose.at = at.into();
            self.document.edit(Some(r.id), |d| target.set(d, pose));
        }
        title(ui, "Rotation");
        if let Some(r) = drag(ui, &mut pose.degrees, 0.5, "°") {
            self.document.edit(Some(r.id), |d| target.set(d, pose));
        }
    }

    /// Shows how large the first one is, and changes all of them.
    fn dimensions_row(&mut self, ui: &mut Ui, project: &Project, fixtures: &[usize]) {
        let first = &project.fixtures[fixtures[0]];
        let profile = project.profiles.get(&first.profile);
        let natural = profile.and_then(|p| natural_box(p, first.mode.as_deref()));
        let Some(mut size) = first.size.or(natural.map(|(_, size)| size.to_array())) else {
            return;
        };
        title(ui, "Size");
        let lock = Some(&mut self.keep_shape);
        if let Some((r, side)) = row(ui, &mut size, &SIDES, 0.005, " m", lock) {
            self.set_sizes(project, fixtures, r.id, side, size[side]);
        }
        if fixtures.iter().any(|i| project.fixtures[*i].size.is_some())
            && ui
                .button("Reset size")
                .on_hover_text("Back to the profile's")
                .clicked()
        {
            self.reset_sizes(fixtures);
        }
    }

    fn group_row(&mut self, ui: &mut Ui, project: &Project, targets: &[Target], current: &str) {
        // In the panel of a group, that would be its own name.
        title(
            ui,
            match targets {
                [Target::Group(_)] => "Inside",
                _ => "Group",
            },
        );
        let names = project.groups.iter().map(|g| g.name.clone());
        let options: Vec<String> = std::iter::once(NO_GROUP.to_owned())
            .chain(names.filter(|name| {
                // A group can't go inside itself.
                !targets.iter().any(|t| match t {
                    Target::Group(i) => {
                        super::place::is_inside(project, Some(name), &project.groups[*i].name)
                    }
                    _ => false,
                })
            }))
            .collect();
        if let Some(name) = choose(ui, "group", current, &options) {
            let group = Some(name.as_str()).filter(|n| *n != NO_GROUP);
            self.document
                .edit(None, |d| Draft::new(d, project).regroup(targets, group));
        }
    }

    fn inspect_fixture(&mut self, ui: &mut Ui, project: &Project, i: usize) {
        let fixture = &project.fixtures[i];
        let path = edit::fixture(i);
        heading(ui, "Fixture");
        stack(ui, "fixture", |ui| {
            title(ui, "Name");
            if let Some(name) = text(ui, "name", &fixture.name) {
                self.rename_fixtures(project, &[i], &name);
            }

            title(ui, "Profile");
            ui.horizontal(|ui| {
                ui.spacing_mut().combo_width -= 50.0;
                let profiles = self.document.profile_names();
                if let Some(profile) = choose(ui, "profile", &fixture.profile, &profiles) {
                    self.set_profile(project, &[i], &profile);
                }
                if ui.button("Edit").clicked() {
                    let profile = project.profiles.get(&fixture.profile);
                    let mode = profile.and_then(|p| {
                        let named = |m: &Mode| Some(&m.name) == fixture.mode.as_ref();
                        p.modes.iter().position(named)
                    });
                    self.open_profile(&fixture.profile, mode.unwrap_or(0));
                }
            });
            if let Some(profile) = project.profiles.get(&fixture.profile)
                && profile.modes.len() > 1
            {
                title(ui, "Mode");
                let modes: Vec<String> = profile.modes.iter().map(|m| m.name.clone()).collect();
                let current = fixture.mode.as_ref().unwrap_or(&modes[0]);
                if let Some(mode) = choose(ui, "mode", current, &modes) {
                    self.document
                        .edit(None, |d| edit::set(d, &path, "mode", mode));
                }
            }
            section(ui, "DMX");
            title(ui, "ID");
            self.id_field(ui, project, &[i], i, ui.available_width());
            title(ui, "Address").on_hover_text("Universe.channel");
            let current = fixture.address.map_or(String::new(), |a| a.to_string());
            if let Some(text) = field(ui, "address", &current, ui.available_width(), "not patched")
            {
                self.set_address(project, &[i], &text);
            }
        });
        self.patch_section(ui, project, &[i]);
        stack(ui, "fixture output", |ui| {
            section(ui, "Output");
            title(ui, "Flip");
            ui.horizontal(|ui| self.flip_fields(ui, project, &[i], i, false));
            let size = addressing::mode(project, i)
                .map_or(0, |m| m.layout.count() as usize * m.pixel_channels());
            let mut split = fixture.split_pixels;
            if size > UNIVERSE_SIZE || split {
                ui.add_space(4.0);
                if ui
                    .checkbox(&mut split, "Split pixels")
                    .on_hover_text("Let a pixel cross from one universe into the next")
                    .changed()
                {
                    self.document.edit(None, |d| {
                        edit::set_unless_default(d, &path, "split_pixels", split, !split);
                    });
                }
            }
            self.brightness_row(ui, project, &[i]);

            title(ui, "Colour").on_hover_text("Balances it with the other fixtures");
            let mut gain = fixture.gain;
            ui.horizontal(|ui| {
                let picked = ui.scope(|ui| {
                    ui.spacing_mut().interact_size.x = 26.0;
                    color_edit_button_rgb(ui, &mut gain)
                });
                let picked = picked.inner.changed().then_some(picked.inner.id);
                let typed = row(ui, &mut gain, &["R", "G", "B"], 0.01, "", None);
                if let Some(id) = picked.or(typed.map(|(r, _)| r.id)) {
                    let gain = gain.map(|v| v.max(0.0));
                    self.document.edit(Some(id), |d| {
                        let value = edit::numbers(&gain);
                        edit::set_unless_default(d, &path, "gain", value, gain == [1.0; 3]);
                    });
                }
            });
        });
        self.fixture_buttons(ui, project, &[i]);
    }

    /// The same fixture as seen from the stage.
    fn inspect_placing(&mut self, ui: &mut Ui, project: &Project, i: usize) {
        let fixture = &project.fixtures[i];
        heading(ui, "Fixture");
        let address = fixture.address.map_or(String::new(), |a| a.to_string());
        stack(ui, "placing", |ui| {
            title(ui, "Name");
            if let Some(name) = text(ui, "name", &fixture.name) {
                self.rename_fixtures(project, &[i], &name);
            }
            title(ui, "Profile");
            let profiles = self.document.profile_names();
            if let Some(profile) = choose(ui, "profile", &fixture.profile, &profiles) {
                self.set_profile(project, &[i], &profile);
            }
            title(ui, "Address").on_hover_text("Universe.channel");
            if let Some(text) = field(ui, "address", &address, ui.available_width(), "not patched")
            {
                self.set_address(project, &[i], &text);
            }
            section(ui, "Placement");
            let group = fixture.group.as_deref().unwrap_or(NO_GROUP);
            self.group_row(ui, project, &[Target::Fixture(i)], group);
            if let Some(spot) = arrange::spots(project)[i] {
                title(ui, "Spot");
                self.spot_field(ui, project, i, spot.number);
            }
            self.pose_rows(ui, Target::Fixture(i));
            self.dimensions_row(ui, project, &[i]);
        });
        self.fixture_buttons(ui, project, &[i]);
    }

    /// Ways to find an address.
    fn patch_section(&mut self, ui: &mut Ui, project: &Project, fixtures: &[usize]) {
        ui.add_space(4.0);
        ui.horizontal_wrapped(|ui| self.patch_buttons(ui, project, fixtures));
    }

    fn brightness_row(&mut self, ui: &mut Ui, project: &Project, fixtures: &[usize]) {
        title(ui, "Brightness");
        self.brightness_field(ui, project, fixtures[0], fixtures);
    }

    /// Shows the brightness of `shown`, and changes that of `fixtures`.
    pub(super) fn brightness_field(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        shown: usize,
        fixtures: &[usize],
    ) {
        let mut percent = project.fixtures[shown].brightness * 100.0;
        if let Some(r) = drag(ui, &mut percent, 0.5, " %") {
            let v = (percent / 100.0).clamp(0.0, 1.0);
            self.document.edit(Some(r.id), |d| {
                for i in fixtures {
                    let path = edit::fixture(*i);
                    edit::set_unless_default(d, &path, "brightness", edit::number(v), v == 1.0);
                }
            });
        }
    }

    fn fixture_buttons(&mut self, ui: &mut Ui, project: &Project, fixtures: &[usize]) {
        let mut delete = vec!["Delete"];
        if self.workspace == Workspace::Stage {
            section(ui, "Arrange");
            ui.horizontal(|ui| {
                for kind in &KINDS[1..] {
                    if ui.button(*kind).clicked() {
                        self.arrange_fixtures(fixtures, kind);
                    }
                }
            });
            let spots = arrange::spots(project);
            if fixtures.iter().any(|i| spots[*i].is_some()) {
                delete.push("Delete, leave gap");
            }
        }
        match footer(ui, &["Duplicate"], &delete, None) {
            Some("Duplicate") => self.duplicate_selection(),
            Some("Delete") => self.delete(false),
            Some(_) => self.delete(true),
            None => {}
        }
    }

    pub(super) fn arrange_fixtures(&mut self, fixtures: &[usize], kind: &str) {
        let project = self.document.project.clone();
        self.document.edit(None, |d| {
            Draft::new(d, &project).arrange_fixtures(fixtures, kind);
        });
        self.selection = Selection::Group(project.groups.len());
    }

    /// How large things were when a drag on a field began. The other side goes
    /// by that, or rounding would bend the shape a little more every time.
    pub(super) fn sizes_before(&mut self, control: Id, now: Vec<[f32; 2]>) -> Vec<[f32; 2]> {
        match &self.sizing {
            Some((id, sizes)) if *id == control && sizes.len() == now.len() => sizes.clone(),
            _ => {
                self.sizing = Some((control, now.clone()));
                now
            }
        }
    }

    pub(super) fn arrange_group(&mut self, i: usize, kind: &str) {
        let project = self.document.project.clone();
        let own = on_spots(&project, &project.groups[i].name).len();
        let members = arrange::members(&project, &project.groups[i].name);
        let points: Vec<glam::Vec2> = members
            .iter()
            .map(|i| Target::Fixture(*i).world(&project).at)
            .collect();
        let arrangement = like(kind, own.max(points.len()), &points);
        self.document
            .edit(None, |d| Draft::new(d, &project).arrange(i, arrangement));
    }

    fn inspect_arrangement(&mut self, ui: &mut Ui, project: &Project, i: usize) {
        let group = &project.groups[i];
        stack(ui, "arrangement", |ui| {
            title(ui, "Arrangement");
            let current = kind(group.arrangement.as_ref());
            if let Some(kind) = choose(ui, "arrangement", current, &KINDS.map(str::to_owned)) {
                self.arrange_group(i, &kind);
            }
            let Some(arrangement) = &group.arrangement else {
                return;
            };
            let path = edit::arrangement(i);
            let doc = &mut self.document;
            // Each row edits one key of the arrangement's table.
            let mut set = |response: Option<Response>, key: &str, value: Value| {
                if let Some(r) = response {
                    doc.edit(Some(r.id), |d| edit::set(d, &path, key, value));
                }
            };
            match arrangement {
                Arrangement::Line {
                    step,
                    rotation_step,
                } => {
                    let (mut step, mut turn) = (*step, *rotation_step);
                    title(ui, "Step");
                    let r = row(ui, &mut step, &ACROSS, 0.02, " m", None);
                    set(r.map(|(r, _)| r), "step", edit::numbers(&step));
                    title(ui, "Rotation step");
                    let r = drag(ui, &mut turn, 0.5, "°");
                    set(r, "rotation_step", edit::number(turn));
                }
                Arrangement::Grid { columns, spacing } => {
                    let (mut columns, mut spacing) = (*columns, *spacing);
                    title(ui, "Columns");
                    let r = count(ui, &mut columns, 1..=1000);
                    set(r, "columns", i64::from(columns).into());
                    title(ui, "Spacing");
                    let r = row(ui, &mut spacing, &ACROSS, 0.02, " m", None);
                    set(r.map(|(r, _)| r), "spacing", edit::numbers(&spacing));
                }
                Arrangement::Circle {
                    radius,
                    start,
                    arc,
                    rotate,
                } => {
                    for (name, key, value, speed, suffix) in [
                        ("Radius", "radius", *radius, 0.02, " m"),
                        ("Start", "start", *start, 0.5, "°"),
                        ("Arc", "arc", *arc, 0.5, "°"),
                    ] {
                        let mut value = value;
                        title(ui, name);
                        let r = drag(ui, &mut value, speed, suffix);
                        set(r, key, edit::number(value));
                    }
                    let mut rotate = *rotate;
                    ui.add_space(4.0);
                    let r = ui.checkbox(&mut rotate, "Face outwards");
                    set(r.changed().then_some(r), "rotate", rotate.into());
                }
            }
            title(ui, "Rotate each");
            let mut turn = group.member_rotation;
            if let Some(r) = drag(ui, &mut turn, 0.5, "°") {
                self.document.edit(Some(r.id), |d| {
                    Draft::new(d, project).set_member_rotation(i, turn);
                });
            }

            let spots = on_spots(project, &group.name);
            title(ui, "Fixtures");
            let mut fixtures = spots.len() as u32;
            if fixtures == 0 {
                ui.weak("None");
            } else if let Some(r) = count(ui, &mut fixtures, 1..=10_000) {
                self.document.edit(Some(r.id), |d| {
                    Draft::new(d, project).set_count(&group.name, fixtures as usize);
                });
            }
            title(ui, "Spots").on_hover_text("More than there are fixtures leaves room");
            let used = spots.iter().map(|(_, n)| *n).max().unwrap_or(0);
            let mut all = used.max(group.spots.unwrap_or(0));
            if let Some(r) = count(ui, &mut all, used..=10_000) {
                self.document.edit(Some(r.id), |d| {
                    Draft::new(d, project).set_spots(&group.name, all);
                });
            }
            if all as usize > spots.len() && ui.button("Close gaps").clicked() {
                self.document
                    .edit(None, |d| Draft::new(d, project).close_gaps(&group.name));
            }
        });
    }

    fn inspect_many(&mut self, ui: &mut Ui, project: &Project, fixtures: &[usize]) {
        heading(ui, &format!("{} fixtures", fixtures.len()));
        if self.workspace == Workspace::Stage {
            let targets: Vec<Target> = fixtures.iter().map(|i| Target::Fixture(*i)).collect();
            let group = |i: usize| project.fixtures[i].group.as_deref().unwrap_or(NO_GROUP);
            let first = group(fixtures[0]);
            let same = fixtures.iter().all(|i| group(*i) == first);
            let current = if same { first } else { "(several)" };
            stack(ui, "many", |ui| {
                self.group_row(ui, project, &targets, current);
                self.address_row(ui, project);
                self.dimensions_row(ui, project, fixtures);
            });
        } else {
            stack(ui, "many", |ui| {
                self.address_row(ui, project);
                self.brightness_row(ui, project, fixtures);
            });
            // In the order that the sheet has them.
            self.patch_section(ui, project, &self.chosen());
        }
        self.fixture_buttons(ui, project, fixtures);
    }

    /// One address to patch everything selected from.
    fn address_row(&mut self, ui: &mut Ui, project: &Project) {
        title(ui, "Address").on_hover_text("One after another from here");
        if let Some(text) = field(ui, "addresses", "", ui.available_width(), "From") {
            self.set_address(project, &self.chosen(), &text);
        }
    }

    fn inspect_group(&mut self, ui: &mut Ui, project: &Project, i: usize) {
        let group = &project.groups[i];
        heading(ui, "Group");
        stack(ui, "group settings", |ui| {
            title(ui, "Name");
            if let Some(name) = text(ui, "group name", &group.name) {
                self.rename_group(i, &name);
            }
            let outer = group.group.as_deref().unwrap_or(NO_GROUP);
            self.group_row(ui, project, &[Target::Group(i)], outer);
            self.pose_rows(ui, Target::Group(i));
        });
        section(ui, "Arrange");
        self.inspect_arrangement(ui, project, i);
        if group.arrangement.is_some() {
            ui.add_space(4.0);
            let freeze = ui.button("Freeze");
            if freeze
                .on_hover_text("Stop arranging, and leave everything in place")
                .clicked()
            {
                self.arrange_group(i, KINDS[0]);
            }
        }
        match footer(ui, &["Duplicate", "Ungroup"], &["Delete"], None) {
            Some("Duplicate") => self.duplicate_selection(),
            Some("Ungroup") => self.ungroup(),
            Some(_) => self.delete_selection(),
            None => {}
        }
    }

    fn inspect_zone(&mut self, ui: &mut Ui, project: &Project, i: usize) {
        let zone = &project.zones[i];
        let path = edit::zone(i);
        heading(ui, "Zone");
        stack(ui, "zone", |ui| {
            title(ui, "Name");
            let hint = zone_name(project, i);
            let current = zone.name.as_deref().unwrap_or("");
            if let Some(name) = field(ui, "zone name", current, ui.available_width(), &hint) {
                self.rename_zone(i, &name);
            }
            title(ui, "Source");
            let sources: Vec<String> = project.sources.keys().cloned().collect();
            if let Some(source) = choose(ui, "source", &zone.source, &sources) {
                self.document
                    .edit(None, |d| edit::set(d, &path, "source", source));
            }
            section(ui, "Placement");
            self.pose_rows(ui, Target::Zone(i));

            title(ui, "Size");
            let mut size = zone.size;
            let lock = Some(&mut self.keep_shape);
            if let Some((r, side)) = row(ui, &mut size, &SIDES, 0.02, " m", lock) {
                let before = self.sizes_before(r.id, vec![zone.size])[0];
                let size = resized(before, side, size[side], 0.01, self.keep_shape);
                self.document.edit(Some(r.id), |d| {
                    edit::set(d, &path, "size", edit::numbers(&size));
                });
            }
            let preview = picture_size(self, &zone.source);
            if let Some((wide, high)) = preview
                && ui
                    .button("Match picture")
                    .on_hover_text("Sets the height so that it isn't stretched")
                    .clicked()
            {
                let [left, top, right, bottom] = zone.crop;
                let shape = (high as f32 * (bottom - top)) / (wide as f32 * (right - left));
                let size = [zone.size[0], zone.size[0] * shape];
                self.document
                    .edit(None, |d| edit::set(d, &path, "size", edit::numbers(&size)));
            }

            section(ui, "Picture");
            title(ui, "Crop");
            let mut crop = zone.crop.map(|v| v * 100.0);
            let mut cropped = None;
            for (first, names) in [(0, ["Left", "Top"]), (2, ["Right", "Bottom"])] {
                let r = row(ui, &mut crop[first..first + 2], &names, 0.2, " %", None);
                cropped = cropped.or(r.map(|(r, i)| (r, first + i)));
            }
            if let Some((r, side)) = cropped {
                let mut crop = crop.map(|v| (v / 100.0).clamp(0.0, 1.0));
                // Never quite lets the picture vanish.
                if side < 2 {
                    crop[side] = crop[side].min(crop[side + 2] - 0.001);
                } else {
                    crop[side] = crop[side].max(crop[side - 2] + 0.001);
                }
                self.document.edit(Some(r.id), |d| {
                    edit::set(d, &path, "crop", edit::numbers(&crop));
                });
            }

            title(ui, "Opacity");
            let mut percent = zone.opacity * 100.0;
            if let Some(r) = drag(ui, &mut percent, 0.5, " %") {
                let v = (percent / 100.0).clamp(0.0, 1.0);
                self.document.edit(Some(r.id), |d| {
                    edit::set_unless_default(d, &path, "opacity", edit::number(v), v == 1.0);
                });
            }

            title(ui, "Blend");
            let current = match zone.blend {
                BlendMode::Over => "Over",
                BlendMode::Add => "Add",
            };
            let options = ["Over", "Add"].map(str::to_owned);
            if let Some(blend) = choose(ui, "blend", current, &options) {
                self.document
                    .edit(None, |d| edit::set(d, &path, "blend", blend.to_lowercase()));
            }
        });
        match footer(ui, &["Duplicate"], &["Delete"], None) {
            Some("Duplicate") => self.duplicate_selection(),
            Some(_) => self.delete_selection(),
            None => {}
        }
    }

    fn inspect_source(&mut self, ui: &mut Ui, project: &Project, name: &str) {
        let source = &project.sources[name];
        let path = edit::source(name);
        heading(ui, "Source");
        stack(ui, "source settings", |ui| {
            title(ui, "Name");
            if let Some(new) = text(ui, "source name", name) {
                self.rename_source(name, &new);
            }
            title(ui, "Type");
            let current = match source {
                Source::Syphon { .. } => "Syphon",
                Source::Ndi { .. } => "NDI",
                Source::Pattern { .. } => "Pattern",
            };
            let options = ["Syphon", "NDI", "Pattern"].map(str::to_owned);
            if let Some(kind) = choose(ui, "type", current, &options) {
                self.document.edit(None, |d| {
                    edit::unset(d, &path, "name");
                    edit::unset(d, &path, "flip");
                    edit::unset(d, &path, "look");
                    edit::set(d, &path, "type", kind.to_lowercase());
                });
            }
            let sender = match source {
                Source::Syphon { name, .. } => Some((name, "Newest", syphon_senders())),
                // The source's status says so if NDI isn't installed.
                Source::Ndi { name } => Some((name, "Any", ndi::senders().unwrap_or_default())),
                Source::Pattern { .. } => None,
            };
            if let Some((sender, any, found)) = sender {
                title(ui, "Sender");
                let options: Vec<String> = std::iter::once(any.to_owned()).chain(found).collect();
                let current = sender.as_deref().unwrap_or(any);
                if let Some(sender) = choose(ui, "sender", current, &options) {
                    self.document.edit(None, |d| {
                        if sender == any {
                            edit::unset(d, &path, "name");
                        } else {
                            edit::set(d, &path, "name", sender);
                        }
                    });
                }
            }
            if let Source::Pattern { look } = source {
                title(ui, "Look");
                let current = match look {
                    Look::Rainbow => "Rainbow",
                    Look::Discs => "Discs",
                };
                let options = ["Rainbow", "Discs"].map(str::to_owned);
                if let Some(look) = choose(ui, "look", current, &options) {
                    self.document.edit(None, |d| {
                        let look = look.to_lowercase();
                        let is_usual = look == "rainbow";
                        edit::set_unless_default(d, &path, "look", look, is_usual);
                    });
                }
            }
            if let Source::Syphon { flip, .. } = source {
                ui.add_space(4.0);
                let mut flip = *flip;
                if ui.checkbox(&mut flip, "Upside down").changed() {
                    self.document.edit(None, |d| {
                        edit::set_unless_default(d, &path, "flip", flip, !flip);
                    });
                }
            }
        });
        ui.label(self.source_state(name).colored());
        if let Source::Ndi { .. } = source {
            // NDI's licence asks for both of these wherever it is used.
            ui.hyperlink_to("ndi.video", "https://ndi.video");
            ui.weak("NDI® is a registered trademark of Vizrt NDI AB");
        }
        let used = project.zones.iter().any(|z| z.source == name);
        let in_use = used.then_some("In use by a zone");
        match footer(ui, &["Duplicate"], &["Delete"], in_use) {
            Some("Duplicate") => self.duplicate_source(name),
            Some(_) => self.delete_selection(),
            None => {}
        }
    }
}

/// How large the picture of a source is, if it has one.
fn picture_size(editor: &Editor, source: &str) -> Option<(u32, u32)> {
    let previews = lock(&editor.shared.previews);
    previews.get(source).map(|p| p.size)
}

/// Application names that a source can follow, as well as any server names.
fn syphon_senders() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let servers = craptrix_source::syphon::servers();
        let names = servers.into_iter().flat_map(|s| [s.app_name, s.name]);
        let mut names: Vec<String> = names.filter(|n| !n.is_empty()).collect();
        names.sort();
        names.dedup();
        names
    }
    #[cfg(not(target_os = "macos"))]
    Vec::new()
}

//! Every fixture as a row, to sort, filter and change many at once.
//!
//! Selected rows can be edited, and a change to one goes for all of them. The
//! selection is the same one that the canvas has. The patch has one with
//! addresses, and the stage one with positions.

use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
};

use craptrix_core::{
    address::Address,
    arrange::{self, Spot},
    patch::{Build, Segment},
    project::{Fixture, Project},
};
use eframe::egui::{
    Align, Button, Id, Label, Layout, Modifiers, Popup, RichText, Sense, SetOpenCommand, TextEdit,
    TextWrapMode, Ui,
};
use egui_extras::{Column as Width, TableBuilder};

use super::{
    ERROR, Editor, Selection, WARNING, Workspace, addressing, edit,
    fields::{blank, choose, drag, field, label, number as number_field, set_label},
    groups::{Draft, names},
    inspector::NO_GROUP,
    items::item,
    math::evaluate,
    nodes::patched,
    place::{Pose, Target},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Column {
    Id,
    Name,
    Profile,
    Mode,
    Address,
    Last,
    Flip,
    Group,
    Spot,
    Position,
    Rotation,
    Size,
    Brightness,
}

const COLUMNS: [(Column, &str, f32, &str); 13] = {
    use Column::*;
    [
        (Id, "ID", 45.0, "Several count up from the first"),
        (Name, "Name", 130.0, "Several are numbered in this order"),
        (Profile, "Profile", 130.0, ""),
        (Mode, "Mode", 100.0, ""),
        (Address, "Address", 75.0, "Universe.channel"),
        (Last, "Last", 65.0, ""),
        (Flip, "Flip", 85.0, ""),
        (Group, "Group", 110.0, ""),
        (Spot, "Spot", 45.0, ""),
        (
            Position,
            "Position",
            125.0,
            "Metres, from its group or spot",
        ),
        (Rotation, "Rotation", 65.0, "Anticlockwise"),
        (Size, "Size", 125.0, "Metres"),
        (Brightness, "Brightness", 75.0, ""),
    ]
};

/// A direction to mirror pixels in.
#[derive(Clone, Copy)]
enum Axis {
    Horizontal,
    Vertical,
}

impl Axis {
    const BOTH: [Self; 2] = [Self::Horizontal, Self::Vertical];

    fn name(self) -> &'static str {
        match self {
            Self::Horizontal => "Horizontal",
            Self::Vertical => "Vertical",
        }
    }

    fn hint(self) -> &'static str {
        match self {
            Self::Horizontal => "Left to right",
            Self::Vertical => "Top to bottom",
        }
    }

    /// What it is called in the file.
    fn key(self) -> &'static str {
        match self {
            Self::Horizontal => "flip_horizontal",
            Self::Vertical => "flip_vertical",
        }
    }

    fn get(self, fixture: &Fixture) -> bool {
        match self {
            Self::Horizontal => fixture.flip_horizontal,
            Self::Vertical => fixture.flip_vertical,
        }
    }
}

/// Which columns there are, and whether each can be changed there or only read.
fn access(workspace: Workspace, column: Column) -> Option<bool> {
    use Column::*;
    let on_stage = workspace == Workspace::Stage;
    match column {
        Name => Some(true),
        Id => Some(!on_stage),
        Group | Spot | Position | Rotation | Size => on_stage.then_some(true),
        Profile | Mode | Address | Last | Flip | Brightness => (!on_stage).then_some(true),
    }
}

/// Which part of the patch to look at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Show {
    #[default]
    All,
    Unpatched,
    Universe(u16),
}

#[derive(Default)]
pub struct Sheet {
    pub filter: String,
    show: Show,
    /// The rows as last shown, whose order addresses are given out in.
    rows: Vec<usize>,
    /// Which column to go by, and whether backwards.
    sort: Option<(Column, bool)>,
    /// Where a range started, for Shift.
    anchor: Option<usize>,
    /// The selection we last showed, to scroll to new ones.
    shown: Selection,
}

impl Sheet {
    /// Hides nothing.
    pub fn show_everything(&mut self) {
        self.filter.clear();
        self.show = Show::All;
    }
}

/// Compares numbers inside names as numbers, so that "bar 10" is after "bar 9".
pub fn natural(a: &str, b: &str) -> Ordering {
    let (mut a, mut b) = (a, b);
    loop {
        let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let (da, db) = (digits(a), digits(b));
        if da > 0 && db > 0 {
            let (na, nb) = (
                a[..da].trim_start_matches('0'),
                b[..db].trim_start_matches('0'),
            );
            let order = na.len().cmp(&nb.len()).then_with(|| na.cmp(nb));
            if order.is_ne() {
                return order;
            }
            (a, b) = (&a[da..], &b[db..]);
            continue;
        }
        let (ca, cb) = (a.chars().next(), b.chars().next());
        let lower = |c: Option<char>| c.map(|c| c.to_ascii_lowercase());
        let order = lower(ca).cmp(&lower(cb));
        let (Some(ca), Some(cb), Ordering::Equal) = (ca, cb, order) else {
            return order;
        };
        (a, b) = (&a[ca.len_utf8()..], &b[cb.len_utf8()..]);
    }
}

/// What there is to know about each fixture besides the project.
struct Facts<'a> {
    project: &'a Project,
    spots: Vec<Option<Spot>>,
    segments: HashMap<usize, &'a Segment>,
    clashes: HashSet<usize>,
    /// In metres, for those that could be placed.
    sizes: HashMap<usize, [f32; 2]>,
}

impl<'a> Facts<'a> {
    fn mode(&self, i: usize) -> &str {
        let fixture = &self.project.fixtures[i];
        let profile = self.project.profiles.get(&fixture.profile);
        let first = profile.and_then(|p| p.modes.first());
        fixture
            .mode
            .as_deref()
            .or(first.map(|m| m.name.as_str()))
            .unwrap_or("")
    }

    fn text(&self, i: usize, column: Column) -> String {
        let fixture = &self.project.fixtures[i];
        let number = |v: f32| ((v * 1000.0).round() / 1000.0 + 0.0).to_string();
        match column {
            Column::Name => fixture.name.clone(),
            Column::Profile => fixture.profile.clone(),
            Column::Mode => self.mode(i).to_owned(),
            Column::Group => fixture.group.clone().unwrap_or_default(),
            Column::Spot => self.spots[i].map_or(String::new(), |s| s.number.to_string()),
            Column::Position => {
                let [x, up] = fixture.position.map(number);
                format!("{x}, {up}")
            }
            Column::Rotation => number(fixture.rotation) + "°",
            Column::Size => self.sizes.get(&i).map_or(String::new(), |size| {
                let [width, height] = size.map(number);
                format!("{width} × {height}")
            }),
            Column::Brightness => number(fixture.brightness * 100.0) + " %",
            Column::Id => fixture.id.to_string(),
            Column::Address => match fixture.address {
                Some(address) => address.to_string(),
                None => "-".into(),
            },
            Column::Last => self
                .segments
                .get(&i)
                .map_or(String::new(), |s| s.last.to_string()),
            Column::Flip => match (fixture.flip_horizontal, fixture.flip_vertical) {
                (false, false) => "",
                (true, false) => "H",
                (false, true) => "V",
                (true, true) => "H V",
            }
            .into(),
        }
    }

    fn compare(&self, a: usize, b: usize, column: Column) -> Ordering {
        let [fa, fb] = [a, b].map(|i| &self.project.fixtures[i]);
        match column {
            Column::Group | Column::Spot => {
                let spot = |i: usize| self.spots[i].map(|s| s.number);
                let group = natural(
                    fa.group.as_deref().unwrap_or(""),
                    fb.group.as_deref().unwrap_or(""),
                );
                let spot = spot(a).cmp(&spot(b));
                if column == Column::Group {
                    group.then(spot)
                } else {
                    spot.then(group)
                }
            }
            Column::Position => {
                let [xa, ya] = fa.position;
                let [xb, yb] = fb.position;
                xa.total_cmp(&xb).then(ya.total_cmp(&yb))
            }
            Column::Rotation => fa.rotation.total_cmp(&fb.rotation),
            Column::Size => {
                let area = |i: usize| self.sizes.get(&i).map_or(0.0, |[w, h]| w * h);
                area(a).total_cmp(&area(b))
            }
            Column::Brightness => fa.brightness.total_cmp(&fb.brightness),
            Column::Id => fa.id.cmp(&fb.id),
            Column::Address | Column::Last => {
                let key = |a: Option<Address>| (a.is_none(), a);
                key(fa.address).cmp(&key(fb.address))
            }
            _ => natural(&self.text(a, column), &self.text(b, column)),
        }
    }
}

impl Editor {
    pub(super) fn sheet(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        let build = self.document.build.clone();
        let facts = Facts {
            project: &project,
            spots: arrange::spots(&project),
            segments: build.segments.iter().map(|s| (s.entry, s)).collect(),
            clashes: addressing::clashes(&project),
            sizes: build
                .fixtures
                .iter()
                .map(|f| {
                    let [a, b, _, d] = f.corners;
                    (f.entry, [a.distance(b), a.distance(d)])
                })
                .collect(),
        };

        let workspace = self.workspace;
        let in_patch = workspace == Workspace::Patch;
        let columns: Vec<_> = COLUMNS
            .into_iter()
            .filter(|(column, ..)| access(workspace, *column).is_some())
            .collect();
        let words = self.sheet.filter.to_lowercase();
        let mut rows: Vec<usize> = (0..project.fixtures.len())
            .filter(|i| {
                let f = &project.fixtures[*i];
                // Nothing is found by what can't be seen.
                let group = f.group.as_deref().filter(|_| !in_patch).unwrap_or("");
                let id = facts.text(*i, Column::Id);
                let all = [&id, &f.name, &f.profile, facts.mode(*i), group].join("\n");
                let all = all.to_lowercase();
                let shown = match self.sheet.show {
                    Show::All => true,
                    // Only the patch has the menu for these.
                    _ if !in_patch => true,
                    Show::Unpatched => f.address.is_none(),
                    Show::Universe(u) => facts
                        .segments
                        .get(i)
                        .is_some_and(|s| (s.first.universe..=s.last.universe).contains(&u)),
                };
                shown && words.split_whitespace().all(|word| all.contains(word))
            })
            .collect();
        if let Some((column, backwards)) = self.sheet.sort
            && access(workspace, column).is_some()
        {
            rows.sort_by(|a, b| {
                let order = facts.compare(*a, *b, column);
                if backwards { order.reverse() } else { order }
            });
        }

        self.sheet.rows.clone_from(&rows);
        let chosen = self.chosen();
        ui.horizontal(|ui| {
            let hint = "Filter";
            let filter = TextEdit::singleline(&mut self.sheet.filter).hint_text(hint);
            ui.add(filter.desired_width(230.0));
            if in_patch {
                label(ui, "On");
                self.show_menu(ui, &build);
            }
            if ui.button("Select all").clicked() {
                self.selection = match rows.is_empty() {
                    true => Selection::None,
                    false => Selection::Fixtures(rows.iter().copied().collect()),
                };
            }
            let hidden = chosen.iter().filter(|i| !rows.contains(i)).count();
            match (chosen.len(), hidden) {
                (0, _) => ui.weak("None selected"),
                (n, 0) => ui.weak(format!("{n} selected")),
                (n, hidden) => ui.colored_label(WARNING, format!("{n} selected, {hidden} hidden")),
            };
        });
        if project.fixtures.is_empty() {
            if in_patch {
                let rect = ui.available_rect_before_wrap();
                blank(ui, rect, "No fixtures yet", |ui| self.add_button(ui));
            } else {
                ui.weak("No fixtures yet");
            }
            return;
        }
        if rows.is_empty() {
            ui.weak("No match");
        }
        ui.add_space(2.0);

        // Bring whatever was just selected elsewhere into view.
        let mut scroll_to = None;
        if self.sheet.shown != self.selection {
            self.sheet.shown = self.selection.clone();
            scroll_to = rows.iter().position(|i| self.is_selected(*i));
        }
        let mut menu = false;
        let highlighted: Vec<bool> = (0..project.fixtures.len())
            .map(|i| self.is_selected(i))
            .collect();

        ui.style_mut().wrap_mode = Some(TextWrapMode::Truncate);
        let height = ui.spacing().interact_size.y + 2.0;
        eframe::egui::ScrollArea::horizontal()
            .id_salt("sheet")
            .show(ui, |ui| {
                let mut table = TableBuilder::new(ui)
                    .id_salt(("fixtures", in_patch))
                    .striped(true)
                    .resizable(true)
                    .sense(Sense::click())
                    .auto_shrink(false)
                    .cell_layout(Layout::left_to_right(Align::Center));
                for (_, _, width, _) in &columns {
                    table = table.column(Width::initial(*width).at_least(40.0).clip(true));
                }
                if let Some(row) = scroll_to {
                    table = table.scroll_to_row(row, None);
                }
                let mut labels = vec![Id::NULL; columns.len()];
                let table = table.header(height, |mut header| {
                    for ((column, title, _, hint), label) in columns.iter().zip(&mut labels) {
                        header.col(|ui| *label = self.sheet_heading(ui, *column, title, hint));
                    }
                });
                table.body(|body| {
                    body.rows(height, rows.len(), |mut row| {
                        let i = rows[row.index()];
                        row.set_selected(highlighted[i]);
                        // Only selected rows can be changed, so a stray click
                        // can't do any harm.
                        let editing = chosen.contains(&i);
                        for ((column, ..), label) in columns.iter().zip(&labels) {
                            row.col(|ui| {
                                ui.push_id((i, *column as usize), |ui| {
                                    set_label(ui, *label);
                                    let mut text = RichText::new(facts.text(i, *column));
                                    if *column == Column::Address && facts.clashes.contains(&i) {
                                        text = text.color(ERROR);
                                    }
                                    let editing =
                                        editing && access(workspace, *column) == Some(true);
                                    if !editing || !self.cell(ui, &facts, &chosen, i, *column) {
                                        ui.add(Label::new(text).selectable(false));
                                    }
                                });
                            });
                        }
                        // Fields take clicks of their own, but the menu is for
                        // the row as a whole.
                        let response = row.response();
                        let is_on = response.ctx.input(|i| {
                            let at = i.pointer.interact_pos();
                            i.pointer.secondary_clicked()
                                && at.is_some_and(|p| response.interact_rect.contains(p))
                        });
                        if is_on && response.contains_pointer() {
                            menu = true;
                            if !highlighted[i] {
                                self.click_row(&rows, i, Modifiers::NONE);
                            }
                        }
                        if row.response().clicked() {
                            let modifiers = row.response().ctx.input(|i| i.modifiers);
                            self.click_row(&rows, i, modifiers);
                        }
                    });
                });
            });
        self.menu_at_pointer(ui, "sheet menu", menu);
        // Its own changes needn't scroll it.
        self.sheet.shown = self.selection.clone();
    }

    /// The selected fixtures, in the order that the sheet has them, then any
    /// that it hides.
    pub(super) fn chosen(&self) -> Vec<usize> {
        let Selection::Fixtures(set) = &self.selection else {
            return Vec::new();
        };
        let rows = &self.sheet.rows;
        let shown = rows.iter().copied().filter(|i| set.contains(i));
        let hidden = set.iter().copied().filter(|i| !rows.contains(i));
        shown.chain(hidden).collect()
    }

    fn show_menu(&mut self, ui: &mut Ui, build: &Build) {
        let name = |show: Show| match show {
            Show::All => "All universes".to_owned(),
            Show::Unpatched => "Not patched".to_owned(),
            Show::Universe(n) => format!("Universe {n}"),
        };
        let universes = patched(build).into_iter().map(Show::Universe);
        let options: Vec<Show> = [Show::All, Show::Unpatched]
            .into_iter()
            .chain(universes)
            .collect();
        let names: Vec<String> = options.iter().map(|o| name(*o)).collect();
        if let Some(picked) = choose(ui, "show", &name(self.sheet.show), &names)
            && let Some(at) = names.iter().position(|n| *n == picked)
        {
            self.sheet.show = options[at];
        }
    }

    /// The same as [`Self::patch_buttons`], in a menu.
    pub(super) fn patch_items(&mut self, ui: &mut Ui) {
        let picked = [
            item("Next free address").show(ui),
            item("Next free universe").letter('v').show(ui),
            item("Unpatch").show(ui),
        ];
        let project = self.document.project.clone();
        self.patch_actions(&project, &self.chosen(), picked);
    }

    fn patch_actions(&mut self, project: &Project, chosen: &[usize], picked: [bool; 3]) {
        let addresses = match picked {
            [true, ..] => addressing::next_free(project, chosen, addressing::beginning()),
            [_, true, _] => addressing::next_universe(project, chosen),
            [.., true] => vec![None; chosen.len()],
            _ => return,
        };
        self.document
            .edit(None, |d| Draft::new(d, project).patch(chosen, &addresses));
    }

    /// Brings up the menu for the selection where the pointer is. For places
    /// that consist of many things to click.
    pub(super) fn menu_at_pointer(&mut self, ui: &Ui, name: &str, opens: bool) {
        let area = ui.interact(ui.max_rect(), Id::unique(name), Sense::hover());
        let name = self.nameable();
        let shown = Popup::menu(&area)
            .open_memory(opens.then_some(SetOpenCommand::Bool(true)))
            .at_pointer_fixed()
            .show(|ui| self.selection_menu(ui, None, name.as_ref()));
        if let Some(Some(action)) = shown.map(|shown| shown.inner) {
            action(self);
        }
    }

    pub(super) fn patch_buttons(&mut self, ui: &mut Ui, project: &Project, chosen: &[usize]) {
        let clicked = |button: &str| ui.button(button).clicked();
        self.patch_actions(
            project,
            chosen,
            ["Next free address", "Next free universe", "Unpatch"].map(clicked),
        );
        // One has its own checkboxes for that.
        if chosen.len() < 2 {
            return;
        }
        ui.menu_button("Flip", |ui| {
            for axis in Axis::BOTH {
                ui.weak(axis.name());
                for (label, every, flipped) in [
                    ("All", 1, true),
                    ("Every other", 2, true),
                    ("None", 1, false),
                ] {
                    if ui
                        .push_id(axis.name(), |ui| super::items::item(label).show(ui))
                        .inner
                    {
                        self.flip(chosen, axis, |n| flipped && (n + 1) % every == 0);
                    }
                }
            }
        });
    }

    fn flip(&mut self, chosen: &[usize], axis: Axis, flipped: impl Fn(usize) -> bool) {
        self.document.edit(None, |d| {
            for (n, i) in chosen.iter().enumerate() {
                let (path, value) = (edit::fixture(*i), flipped(n));
                edit::set_unless_default(d, &path, axis.key(), value, !value);
            }
        });
    }

    /// A checkbox for each direction.
    pub(super) fn flip_fields(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        chosen: &[usize],
        shown: usize,
        is_short: bool,
    ) {
        for axis in Axis::BOTH {
            let mut flipped = axis.get(&project.fixtures[shown]);
            let label = if is_short {
                &axis.name()[..1]
            } else {
                axis.name()
            };
            if ui
                .checkbox(&mut flipped, label)
                .on_hover_text(axis.hint())
                .changed()
            {
                self.flip(chosen, axis, |_| flipped);
            }
        }
    }

    pub(super) fn id_field(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        chosen: &[usize],
        shown: usize,
        width: f32,
    ) {
        let current = project.fixtures[shown].id.to_string();
        let Some(text) = field(ui, "id", &current, width, "") else {
            return;
        };
        let first = evaluate(&text).filter(|v| (1.0..=f64::from(u32::MAX)).contains(v));
        match first.map(|v| v.round() as u32) {
            Some(first) => self
                .document
                .edit(None, |d| Draft::new(d, project).number(chosen, first)),
            _ if text.is_empty() => self.message = Some("Fixtures need an ID.".into()),
            _ => self.message = Some(format!("{text:?} isn't an ID.")),
        }
    }

    fn sheet_heading(&mut self, ui: &mut Ui, column: Column, title: &str, hint: &str) -> Id {
        let arrow = match self.sheet.sort {
            Some((c, backwards)) if c == column => {
                if backwards {
                    " ⏷"
                } else {
                    " ⏶"
                }
            }
            _ => "",
        };
        let text = RichText::new(format!("{title}{arrow}")).strong();
        let mut heading = ui.add(Button::new(text).frame(false));
        if !hint.is_empty() {
            heading = heading.on_hover_text(hint);
        }
        if heading.clicked() {
            // Forwards, backwards, then as in the file.
            self.sheet.sort = match self.sheet.sort {
                Some((c, false)) if c == column => Some((column, true)),
                Some((c, true)) if c == column => None,
                _ => Some((column, false)),
            };
        }
        heading.id
    }

    /// Selects the row after the selected ones, or before them.
    pub(super) fn step_row(&mut self, down: bool) {
        let rows = &self.sheet.rows;
        let mut selected = (0..rows.len()).filter(|n| self.is_selected(rows[*n]));
        let next = match down {
            true => selected.next_back().map_or(0, |n| n + 1),
            false => selected.next().unwrap_or(rows.len()).saturating_sub(1),
        };
        if let Some(i) = rows.get(next).copied() {
            self.selection = Selection::fixture(i);
            self.sheet.anchor = Some(i);
        }
    }

    fn click_row(&mut self, rows: &[usize], i: usize, modifiers: eframe::egui::Modifiers) {
        let place = |i: usize| rows.iter().position(|r| *r == i);
        let anchor = self.sheet.anchor.and_then(place);
        if let (true, Some(from), Some(to)) = (modifiers.shift, anchor, place(i)) {
            let range = &rows[from.min(to)..=from.max(to)];
            let mut set = match &self.selection {
                Selection::Fixtures(set) if modifiers.command => set.clone(),
                _ => Default::default(),
            };
            set.extend(range);
            self.selection = Selection::Fixtures(set);
            return;
        }
        if modifiers.command {
            self.selection.toggle_fixture(i);
        } else {
            self.selection = Selection::fixture(i);
        }
        self.sheet.anchor = Some(i);
    }

    /// A field for one cell of a selected row, that changes all of `chosen`.
    /// Returns false if there is nothing to change.
    fn cell(
        &mut self,
        ui: &mut Ui,
        facts: &Facts,
        chosen: &[usize],
        i: usize,
        column: Column,
    ) -> bool {
        let project = facts.project;
        let fixture = &project.fixtures[i];
        let width = ui.available_width();
        match column {
            Column::Name => {
                if let Some(name) = field(ui, "name", &fixture.name, width, "")
                    && !name.is_empty()
                {
                    self.rename_fixtures(project, chosen, &name);
                }
            }
            Column::Profile => {
                let profiles = self.document.profile_names();
                if let Some(profile) = choose(ui, "profile", &fixture.profile, &profiles) {
                    self.set_profile(project, chosen, &profile);
                }
            }
            Column::Mode => {
                let Some(profile) = project.profiles.get(&fixture.profile) else {
                    return false;
                };
                if profile.modes.len() < 2 {
                    return false;
                }
                let modes: Vec<String> = profile.modes.iter().map(|m| m.name.clone()).collect();
                if let Some(mode) = choose(ui, "mode", facts.mode(i), &modes) {
                    self.document.edit(None, |d| {
                        for i in chosen {
                            if project.fixtures[*i].profile == fixture.profile {
                                edit::set(d, &edit::fixture(*i), "mode", mode.as_str());
                            }
                        }
                    });
                }
            }
            Column::Group => {
                let groups = project.groups.iter().map(|g| g.name.clone());
                let options: Vec<String> =
                    std::iter::once(NO_GROUP.to_owned()).chain(groups).collect();
                let current = fixture.group.as_deref().unwrap_or(NO_GROUP);
                if let Some(name) = choose(ui, "group", current, &options) {
                    let targets: Vec<Target> = chosen.iter().map(|i| Target::Fixture(*i)).collect();
                    let group = Some(name.as_str()).filter(|n| *n != NO_GROUP);
                    self.document
                        .edit(None, |d| Draft::new(d, project).regroup(&targets, group));
                }
            }
            Column::Spot => {
                let Some(spot) = facts.spots[i] else {
                    return false;
                };
                self.spot_field(ui, project, i, spot.number);
            }
            Column::Position => {
                let mut at = fixture.position;
                for axis in 0..2 {
                    if let Some(r) = drag(ui, &mut at[axis], 0.02, "") {
                        let value = at[axis];
                        self.set_poses(project, chosen, r.id, |pose| pose.at[axis] = value);
                    }
                }
            }
            Column::Rotation => {
                let mut degrees = fixture.rotation;
                if let Some(r) = drag(ui, &mut degrees, 0.5, "°") {
                    self.set_poses(project, chosen, r.id, |pose| pose.degrees = degrees);
                }
            }
            Column::Size => {
                let Some(mut size) = facts.sizes.get(&i).copied() else {
                    return false;
                };
                for (axis, side) in size.iter_mut().enumerate() {
                    if let Some(r) = drag(ui, side, 0.005, "") {
                        self.set_sizes(project, chosen, r.id, axis, *side);
                    }
                }
            }
            Column::Brightness => self.brightness_field(ui, project, i, chosen),
            Column::Id => self.id_field(ui, project, chosen, i, width),
            Column::Flip => self.flip_fields(ui, project, chosen, i, true),
            Column::Address => {
                let current = fixture.address.map_or(String::new(), |a| a.to_string());
                if facts.clashes.contains(&i) {
                    ui.visuals_mut().override_text_color = Some(ERROR);
                }
                if let Some(text) = field(ui, "address", &current, width, "") {
                    self.set_address(project, chosen, &text);
                }
            }
            Column::Last => return false,
        }
        true
    }

    fn set_poses(
        &mut self,
        project: &Project,
        chosen: &[usize],
        control: Id,
        change: impl Fn(&mut Pose),
    ) {
        self.document.edit(Some(control), |d| {
            for i in chosen {
                let target = Target::Fixture(*i);
                let mut pose = target.local(project);
                change(&mut pose);
                target.set(d, pose);
            }
        });
    }

    pub(super) fn spot_field(&mut self, ui: &mut Ui, project: &Project, i: usize, current: u32) {
        let mut spot = current;
        let field = number_field(&mut spot, "").speed(0.05).range(1..=10_000);
        let r = super::fields::add_labelled(ui, field);
        if r.changed() && spot != current {
            self.document
                .edit(Some(r.id), |d| Draft::new(d, project).move_to_spot(i, spot));
        }
    }

    pub(super) fn set_profile(&mut self, project: &Project, chosen: &[usize], profile: &str) {
        self.document.edit(None, |d| {
            for i in chosen {
                if project.fixtures[*i].profile != profile {
                    edit::set(d, &edit::fixture(*i), "profile", profile);
                    edit::unset(d, &edit::fixture(*i), "mode");
                }
            }
        });
    }

    /// Several are called "name 1", "name 2" and so on.
    pub(super) fn rename_fixtures(&mut self, project: &Project, chosen: &[usize], name: &str) {
        let new: Vec<String> = match chosen {
            [_] => vec![name.to_owned()],
            many => {
                let base = match name.rsplit_once(' ') {
                    Some((base, n)) if n.parse::<u32>().is_ok() => base,
                    _ => name,
                };
                (1..=many.len()).map(|n| format!("{base} {n}")).collect()
            }
        };
        let mut others = names(project);
        others.retain(|n| !chosen.iter().any(|i| project.fixtures[*i].name == *n));
        if let Some(taken) = new.iter().find(|n| others.contains(n)) {
            self.message = Some(format!("{taken:?} is taken."));
            return;
        }
        self.document.edit(None, |d| {
            let mut draft = Draft::new(d, project);
            // In two steps, in case some swap names with each other.
            for i in chosen {
                draft.rename_fixture(*i, &format!("\u{1}{i}"));
            }
            for (i, name) in chosen.iter().zip(&new) {
                draft.rename_fixture(*i, name);
            }
        });
    }

    /// Patches fixtures one after another from what was typed.
    pub(super) fn set_address(&mut self, project: &Project, chosen: &[usize], text: &str) {
        let addresses = if text.is_empty() {
            vec![None; chosen.len()]
        } else {
            match text.parse() {
                Ok(first) => addressing::in_a_row(project, chosen, first),
                Err(problem) => {
                    self.message = Some(problem.to_string());
                    return;
                }
            }
        };
        if !text.is_empty() && addresses.contains(&None) {
            self.message = Some("Not enough universes left.".into());
            return;
        }
        self.document
            .edit(None, |d| Draft::new(d, project).patch(chosen, &addresses));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sorts_numbers_in_names() {
        let mut names = ["par 10", "Par 9", "par", "bar 2 b", "bar 02 a", "par 1"];
        names.sort_by(|a, b| natural(a, b));
        let want = ["bar 02 a", "bar 2 b", "par", "par 1", "Par 9", "par 10"];
        assert_eq!(names, want);
    }
}

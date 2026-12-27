//! Lists of what is in the project, for the left of each workspace.

use std::collections::HashMap;

use craptrix_core::{
    arrange,
    project::{Node, Project},
};
use eframe::egui::{
    Align2, Button, Color32, FontId, Frame, Id, Key, Label, Margin, Modifiers, Rect, Response,
    RichText, ScrollArea, Sense, Shape, Stroke, TextEdit, TextStyle, TextWrapMode, Ui, UiBuilder,
    WidgetInfo, WidgetText,
    accesskit::Role,
    pos2,
    text::{CCursor, CCursorRange},
    vec2,
};
use toml_edit::{Table, Value};

use super::{
    ERROR, Editor, Selection, WARNING, Workspace,
    edit::{self, At},
    fields::{at_right, blank},
    groups::{Draft, names},
    items,
    place::{Pose, Target, group_pose, shared_group, unused_name},
    profile::TEMPLATES,
    style::bold,
};
use crate::engine::{CONNECTED, lock};

/// How high a line of a list is.
const ROW: f32 = 24.0;
/// How far lists stay from the edge of the panel. Highlights go all the way.
const MARGIN: f32 = super::style::EDGE as f32;
/// How much further in the lines of a group are, and room for its arrow.
const INDENT: f32 = 14.0;
/// For sources and nodes that work.
pub(super) const GOOD: Color32 = Color32::from_rgb(90, 190, 110);

/// How a line of a list looks.
#[derive(Default)]
pub(super) struct Line<'a> {
    pub text: &'a str,
    /// Small and out of the way, at the right.
    pub note: String,
    pub color: Option<Color32>,
    /// How many groups it is in.
    pub depth: usize,
    /// In lists with groups, whether it is one that can be opened, and is.
    pub arrow: Option<Option<bool>>,
    /// Some of what is selected belongs to it.
    pub is_part: bool,
    pub dot: Option<Color32>,
}

/// What a menu does to the project.
pub type Action = fn(&mut Editor);

/// The list of groups and fixtures, as it was last drawn.
#[derive(Default)]
pub struct Listed {
    /// From top to bottom, and whether each is a group with its lines showing.
    rows: Vec<(Target, bool)>,
    clicked: Option<Target>,
    /// Where a range starts.
    anchor: Option<Target>,
    /// Groups that were opened or closed by hand, by name.
    open: HashMap<String, bool>,
    /// What was selected last time, to notice when that changes.
    selection: Selection,
    /// The selection has to be scrolled to.
    reveal: bool,
    /// Picked from the menu of a line. It waits until all of the list is
    /// there, which is drawn from the project as it was before.
    action: Option<Action>,
}

/// A new name for a line of a list, while it is being typed.
pub struct Renaming {
    item: Selection,
    pub(super) text: String,
    /// It has yet to get the keyboard.
    is_new: bool,
}

/// What to call a zone, which needn't have a name.
pub fn zone_name(project: &Project, i: usize) -> String {
    let zone = &project.zones[i];
    let name = zone.name.clone().filter(|name| !name.is_empty());
    name.unwrap_or_else(|| format!("{}: {}", i + 1, zone.source))
}

impl Editor {
    /// One line of a list, which says if it was clicked. Double-click it to
    /// rename it, and right-click it for the rest.
    pub(super) fn list_line(
        &mut self,
        ui: &mut Ui,
        item: &Selection,
        name: &str,
        line: &Line,
    ) -> bool {
        let (rect, row) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), Sense::click());
        let left = rect.left() + MARGIN + line.depth as f32 * INDENT;
        let text_left = left + line.arrow.map_or(0.0, |_| INDENT + 2.0);
        if self.renaming.as_ref().is_some_and(|r| r.item == *item) {
            let area = Rect::from_min_max(
                pos2(text_left - 4.0, rect.top() + 1.0),
                pos2(rect.right() - 4.0, rect.bottom() - 1.0),
            );
            if self.renaming.as_ref().is_some_and(|r| r.is_new) {
                ui.scroll_to_rect(rect, None);
            }
            ui.scope_builder(UiBuilder::new().max_rect(area), |ui| self.rename_field(ui));
            return false;
        }
        let project = self.document.project.clone();
        let is_selected = match item {
            Selection::Group(i) => self.is_listed_selected(&project, Target::Group(*i)),
            Selection::Fixtures(set) => set.iter().all(|i| self.selection.has_fixture(*i)),
            Selection::Node(n) => self.node == *n,
            other => self.selection == *other,
        };
        let label = match line.note.is_empty() {
            true => line.text.to_owned(),
            false => format!("{}  {}", line.text, line.note),
        };
        row.widget_info(|| WidgetInfo::selected(Role::Button, true, is_selected, &label));
        if (is_selected || line.is_part) && std::mem::take(&mut self.listed.reveal) {
            ui.scroll_to_rect(rect, None);
        }

        if ui.is_rect_visible(rect) {
            let visuals = ui.visuals();
            let accent = visuals.selection.bg_fill;
            let fill = match (is_selected, line.is_part, row.hovered()) {
                (true, ..) => accent,
                (_, true, _) => accent.gamma_multiply(0.3),
                (_, _, true) => Color32::from_white_alpha(10),
                _ => Color32::TRANSPARENT,
            };
            let quiet = match is_selected {
                true => Color32::from_white_alpha(200),
                false => visuals.weak_text_color(),
            };
            let color = match (is_selected, line.color, line.arrow) {
                (true, ..) => Color32::WHITE,
                (_, Some(color), _) => color,
                (_, _, Some(Some(_))) => visuals.strong_text_color(),
                _ => Color32::from_gray(200),
            };
            let painter = ui.painter();
            painter.rect_filled(rect, 0.0, fill);
            let mut right = rect.right() - MARGIN;
            if let Some(dot) = line.dot {
                painter.circle_filled(pos2(right - 3.0, rect.center().y), 3.0, dot);
                right -= 14.0;
            }
            if !line.note.is_empty() {
                let at = pos2(right, rect.center().y);
                let font = FontId::proportional(11.0);
                let note = painter.text(at, Align2::RIGHT_CENTER, &line.note, font, quiet);
                right = note.left() - 8.0;
            }
            let text = WidgetText::from(line.text).into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                (right - text_left).max(0.0),
                TextStyle::Button,
            );
            let top = rect.center().y - text.size().y / 2.0;
            painter.galley(pos2(text_left, top), text, color);
            if let Some(Some(is_open)) = line.arrow {
                let center = pos2(left + INDENT / 2.0 - 2.0, rect.center().y);
                let points = [vec2(-1.5, -3.5), vec2(2.0, 0.0), vec2(-1.5, 3.5)];
                let points = points.map(|p| match is_open {
                    true => center + vec2(p.y, p.x),
                    false => center + p,
                });
                painter.add(Shape::line(points.to_vec(), Stroke::new(1.5, quiet)));
            }
        }

        if row.double_clicked() && ui.input(|i| i.modifiers.is_none()) {
            self.start_renaming(item, name);
        }
        // What is selected already stays selected together.
        if row.secondary_clicked() && !is_selected {
            match item {
                Selection::Profile(name) => self.open_profile(name, 0),
                Selection::Node(n) => self.node = *n,
                item => self.selection = item.clone(),
            }
        }
        row.context_menu(|ui| self.list_menu(ui, item, name));
        // On top of the line, so that a click here doesn't select it.
        if let Some(Some(is_open)) = line.arrow {
            let area = rect.with_max_x(text_left - 2.0);
            let arrow = ui.interact(area, row.id.with("arrow"), Sense::click());
            let action = if is_open { "Close" } else { "Open" };
            arrow.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("{action} {name}"))
            });
            if arrow.clicked() {
                self.listed.open.insert(name.to_owned(), !is_open);
            }
        }
        row.clicked()
    }

    fn list_menu(&mut self, ui: &mut Ui, item: &Selection, name: &str) {
        if let Selection::Fixtures(_) | Selection::Group(_) | Selection::Zone(_) = item {
            let name = (item.clone(), name.to_owned());
            if let Some(action) = self.selection_menu(ui, None, Some(&name)) {
                self.listed.action = Some(action);
            }
            return;
        }
        if items::item("Rename").show(ui) {
            self.start_renaming(item, name);
        }
        let keys = match item {
            // There, they are for ports.
            Selection::Node(_) => String::new(),
            _ => ui.ctx().format_shortcut(&super::DUPLICATE),
        };
        if items::item("Duplicate").shortcut(keys).show(ui) {
            self.listed.action = Some(match item {
                Selection::Node(_) => Editor::duplicate_node,
                _ => Editor::duplicate_selection,
            });
        }
        ui.separator();
        let in_use = match item {
            Selection::Profile(name) if self.document.is_profile_used(name) => {
                Some("In use by fixtures")
            }
            Selection::Source(name) => {
                let mut zones = self.document.project.zones.iter();
                zones
                    .any(|z| z.source == *name)
                    .then_some("In use by a zone")
            }
            _ => None,
        };
        let delete = items::delete_item().enabled(in_use.is_none());
        if delete.hint(in_use.unwrap_or_default()).show(ui) {
            self.listed.action = Some(match item {
                Selection::Node(_) => Editor::delete_node,
                _ => |editor| match editor.selection.clone() {
                    Selection::Profile(name) => editor.document.delete_profile(&name),
                    _ => editor.delete_selection(),
                },
            });
        }
    }

    /// What is selected, if it is one thing with a name in the list beside it.
    pub(super) fn nameable(&self) -> Option<(Selection, String)> {
        let project = &self.document.project;
        let name = match (&self.selection, self.workspace) {
            (Selection::Fixtures(set), Workspace::Stage) if set.len() == 1 => {
                project.fixtures.get(*set.first()?)?.name.clone()
            }
            (Selection::Group(i), Workspace::Stage) => project.groups.get(*i)?.name.clone(),
            (Selection::Zone(i), Workspace::Video) if *i < project.zones.len() => {
                zone_name(project, *i)
            }
            _ => return None,
        };
        Some((self.selection.clone(), name))
    }

    pub(super) fn start_renaming(&mut self, item: &Selection, name: &str) {
        // Its line has to be there to type in.
        let project = &self.document.project;
        let mut outer = match item {
            Selection::Fixtures(set) => {
                set.first().and_then(|i| project.fixtures[*i].group.clone())
            }
            Selection::Group(i) => project.groups[*i].group.clone(),
            _ => None,
        };
        for _ in 0..project.groups.len() {
            let Some(name) = outer else { break };
            outer = (project.groups.iter().find(|g| g.name == name)).and_then(|g| g.group.clone());
            self.listed.open.insert(name, true);
        }
        self.renaming = Some(Renaming {
            item: item.clone(),
            text: name.to_owned(),
            is_new: true,
        });
    }

    fn rename_field(&mut self, ui: &mut Ui) {
        let Some(mut renaming) = self.renaming.take() else {
            return;
        };
        let id = Id::unique("rename");
        let mut field = TextEdit::singleline(&mut renaming.text)
            .id(id)
            .desired_width(ui.available_width())
            .show(ui);
        if std::mem::take(&mut renaming.is_new) {
            field.response.request_focus();
            let end = CCursor::new(renaming.text.chars().count());
            let all = CCursorRange::two(CCursor::default(), end);
            field.state.cursor.set_char_range(Some(all));
            field.state.store(ui.ctx(), id);
        } else if field.response.lost_focus() {
            if !ui.input(|i| i.key_pressed(Key::Escape)) {
                self.rename(&renaming.item, renaming.text.trim());
            }
            return;
        }
        self.renaming = Some(renaming);
    }

    fn rename(&mut self, item: &Selection, name: &str) {
        let project = self.document.project.clone();
        match item {
            Selection::Zone(i) => self.rename_zone(*i, name),
            _ if name.is_empty() => {}
            Selection::Fixtures(set) => {
                let fixtures = Vec::from_iter(set.iter().copied());
                let is_same = |i: &usize| project.fixtures.get(*i).is_none_or(|f| f.name == name);
                if !fixtures.iter().any(is_same) {
                    self.rename_fixtures(&project, &fixtures, name);
                }
            }
            Selection::Group(i) => self.rename_group(*i, name),
            Selection::Node(n) => self.rename_node(*n, name),
            Selection::Source(old) => self.rename_source(old, name),
            Selection::Profile(old) => self.rename_profile(old, name),
            Selection::None => {}
        }
    }

    pub(super) fn rename_group(&mut self, i: usize, name: &str) {
        let project = self.document.project.clone();
        if project.groups.get(i).is_none_or(|g| g.name == name) {
            return;
        }
        if names(&project).iter().any(|n| n == name) {
            self.message = Some(format!("{name:?} is taken."));
            return;
        }
        if let Some(is_open) = self.listed.open.remove(&project.groups[i].name) {
            self.listed.open.insert(name.to_owned(), is_open);
        }
        self.document
            .edit(None, |d| Draft::new(d, &project).rename_group(i, name));
    }

    /// Without a name, it goes by its number and source again.
    pub(super) fn rename_zone(&mut self, i: usize, name: &str) {
        let project = self.document.project.clone();
        let Some(zone) = project.zones.get(i) else {
            return;
        };
        let current = zone.name.as_deref().unwrap_or_default();
        if name == current || name == zone_name(&project, i) {
            return;
        }
        self.document.edit(None, |d| match name {
            "" => edit::unset(d, &edit::zone(i), "name"),
            name => edit::set(d, &edit::zone(i), "name", name),
        });
    }

    /// The zones that show it follow along.
    pub(super) fn rename_source(&mut self, old: &str, new: &str) {
        let project = self.document.project.clone();
        if old == new || !project.sources.contains_key(old) {
            return;
        }
        if project.sources.contains_key(new) {
            self.message = Some(format!("{new:?} is taken."));
            return;
        }
        self.document.edit(None, |d| {
            edit::rename_key(d, &[At::Key("sources")], old, new);
            for (i, zone) in project.zones.iter().enumerate() {
                if zone.source == old {
                    edit::set(d, &edit::zone(i), "source", new);
                }
            }
        });
        if self.selection == Selection::Source(old.to_owned()) {
            self.selection = Selection::Source(new.to_owned());
        }
    }

    pub(super) fn duplicate_source(&mut self, name: &str) {
        let taken: Vec<String> = self.document.project.sources.keys().cloned().collect();
        let copy = unused_name(name, &taken);
        self.document
            .edit(None, |d| edit::copy_source(d, name, &copy));
        self.selection = Selection::Source(copy);
    }

    pub(super) fn profile_library(&mut self, ui: &mut Ui) {
        ui.spacing_mut().item_spacing.y = 0.0;
        self.profiles_heading(ui);
        list(ui, |ui| self.list_profiles(ui));
        self.finish_list();
    }

    pub(super) fn stage_parts(&mut self, ui: &mut Ui) {
        let spacing = std::mem::take(&mut ui.spacing_mut().item_spacing.y);
        if self.placing.is_some() {
            Frame::new()
                .inner_margin(Margin::same(MARGIN as i8))
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = spacing;
                    self.placing_options(ui);
                });
            ui.separator();
        }
        heading(ui, "Fixtures", |ui| {
            let count = self.document.project.fixtures.len();
            ui.weak(count.to_string());
        });
        list(ui, |ui| self.list_fixtures(ui));
        self.finish_list();
    }

    pub(super) fn video_parts(&mut self, ui: &mut Ui) {
        list(ui, |ui| {
            self.list_sources(ui);
            ui.add_space(10.0);
            self.list_zones(ui);
        });
        self.finish_list();
    }

    pub(super) fn finish_list(&mut self) {
        if let Some(action) = self.listed.action.take() {
            action(self);
            // What comes next is drawn from the project as it is now.
            self.check_selection();
        }
    }

    /// Fixtures and groups, inside the groups that they are in.
    fn list_fixtures(&mut self, ui: &mut Ui) {
        if self.listed.selection != self.selection {
            self.listed.selection = self.selection.clone();
            self.listed.reveal = true;
        }
        let project = self.document.project.clone();
        self.listed.rows.clear();
        let mut seen = vec![false; project.groups.len()];
        let is_top = |group: &Option<String>| {
            let known = |name: &String| project.groups.iter().any(|g| g.name == *name);
            !group.as_ref().is_some_and(known)
        };
        for (i, group) in project.groups.iter().enumerate() {
            if is_top(&group.group) {
                self.list_group(ui, &project, i, 0, &mut seen);
            }
        }
        // Groups that are inside themselves by mistake have no top.
        for i in 0..project.groups.len() {
            self.list_group(ui, &project, i, 0, &mut seen);
        }
        for (i, fixture) in project.fixtures.iter().enumerate() {
            if is_top(&fixture.group) {
                self.list_fixture(ui, &project, i, 0, None);
            }
        }
        // It may be in none of the lines, such as with a zone.
        self.listed.reveal = false;
        if let Some(target) = self.listed.clicked.take() {
            let modifiers = ui.input(|i| i.modifiers);
            self.click_listed(&project, target, modifiers);
        }
    }

    /// The fixtures that a line of the list stands for.
    fn listed_fixtures(project: &Project, target: Target) -> Vec<usize> {
        match target {
            Target::Fixture(i) => vec![i],
            Target::Group(i) => {
                let group = project.groups.get(i);
                group.map_or(Vec::new(), |g| arrange::members(project, &g.name))
            }
            Target::Zone(_) => Vec::new(),
        }
    }

    fn is_listed_selected(&self, project: &Project, target: Target) -> bool {
        match (&self.selection, target) {
            (Selection::Group(i), Target::Group(j)) => *i == j,
            (Selection::Fixtures(set), _) => {
                let own = Self::listed_fixtures(project, target);
                !own.is_empty() && own.iter().all(|i| set.contains(i))
            }
            _ => false,
        }
    }

    fn click_listed(&mut self, project: &Project, target: Target, modifiers: Modifiers) {
        let rows = std::mem::take(&mut self.listed.rows);
        let place = |target: Target| rows.iter().position(|(t, _)| *t == target);
        // Unless something else was selected since, such as on the stage.
        let anchor = self
            .listed
            .anchor
            .filter(|t| place(*t).is_some() && self.is_listed_selected(project, *t));
        let anchor = anchor.or_else(|| {
            let mut shown = rows.iter().map(|(t, _)| *t);
            shown.find(|t| self.is_listed_selected(project, *t))
        });
        let mut set = match &self.selection {
            _ if !modifiers.command => Default::default(),
            Selection::Fixtures(set) => set.clone(),
            Selection::Group(i) => Self::listed_fixtures(project, Target::Group(*i))
                .into_iter()
                .collect(),
            _ => std::collections::BTreeSet::new(),
        };
        if let (true, Some(anchor)) = (modifiers.shift, anchor)
            && let (Some(from), Some(to)) = (place(anchor), place(target))
            && (from != to || modifiers.command)
        {
            let range = &rows[from.min(to)..=from.max(to)];
            for (i, (target, is_open)) in range.iter().enumerate() {
                // What is in an open group has lines of its own, of which the
                // range may only have some.
                if !is_open || i + 1 == range.len() {
                    set.extend(Self::listed_fixtures(project, *target));
                }
            }
            self.listed.anchor = Some(anchor);
        } else {
            self.listed.anchor = Some(target);
            if !modifiers.command {
                self.selection = match target {
                    Target::Group(i) => Selection::Group(i),
                    Target::Fixture(i) => Selection::fixture(i),
                    Target::Zone(i) => Selection::Zone(i),
                };
                return;
            }
            let own = Self::listed_fixtures(project, target);
            if own.iter().all(|i| set.contains(i)) {
                set.retain(|i| !own.contains(i));
            } else {
                set.extend(own);
            }
        }
        self.selection = match set.is_empty() {
            true => Selection::None,
            false => Selection::Fixtures(set),
        };
    }

    /// Whether some of what is selected is in here.
    fn is_listed_part(&self, project: &Project, target: Target) -> bool {
        let own = Self::listed_fixtures(project, target);
        match &self.selection {
            Selection::Fixtures(set) => own.iter().any(|i| set.contains(i)),
            Selection::Group(i) => {
                let selected = Self::listed_fixtures(project, Target::Group(*i));
                own.iter().any(|i| selected.contains(i))
            }
            _ => false,
        }
    }

    fn list_group(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        i: usize,
        depth: usize,
        seen: &mut [bool],
    ) {
        if std::mem::replace(&mut seen[i], true) {
            return;
        }
        let group = &project.groups[i];
        let is_inside = |parent: &Option<String>| parent.as_ref() == Some(&group.name);
        // Groups of groups show those, but a long list of fixtures can wait.
        let has_groups = project.groups.iter().any(|g| is_inside(&g.group));
        let is_open = self.listed.open.get(&group.name).copied();
        let is_open = is_open.unwrap_or(has_groups);
        let count = arrange::members(project, &group.name).len();
        let target = Target::Group(i);
        self.listed.rows.push((target, is_open));
        let line = Line {
            text: &group.name,
            note: count.to_string(),
            depth,
            arrow: Some(Some(is_open)),
            is_part: self.is_listed_part(project, target),
            ..Line::default()
        };
        if self.list_line(ui, &Selection::Group(i), &group.name, &line) {
            self.listed.clicked = Some(target);
        }
        if !is_open {
            // Or those in here would be taken for ones without a top.
            for (i, seen) in seen.iter_mut().enumerate() {
                *seen |=
                    super::place::is_inside(project, Some(&project.groups[i].name), &group.name);
            }
            return;
        }
        for (i, inner) in project.groups.iter().enumerate() {
            if is_inside(&inner.group) {
                self.list_group(ui, project, i, depth + 1, seen);
            }
        }
        let spots = arrange::spots(project);
        let mut own: Vec<usize> = (0..project.fixtures.len())
            .filter(|i| is_inside(&project.fixtures[*i].group))
            .collect();
        own.sort_by_key(|i| spots[*i].map(|s| s.number));
        for i in own {
            let spot = spots[i].map(|s| s.number);
            self.list_fixture(ui, project, i, depth + 1, spot);
        }
    }

    fn list_fixture(
        &mut self,
        ui: &mut Ui,
        project: &Project,
        i: usize,
        depth: usize,
        spot: Option<u32>,
    ) {
        let name = &project.fixtures[i].name;
        // Only worth saying if the name doesn't.
        let said = |n: u32| name.rsplit(' ').next() == Some(n.to_string().as_str());
        let note = match spot {
            Some(n) if !said(n) => format!("spot {n}"),
            _ => String::new(),
        };
        let target = Target::Fixture(i);
        self.listed.rows.push((target, false));
        let line = Line {
            text: name,
            note,
            depth,
            arrow: Some(None),
            is_part: self.is_listed_part(project, target),
            ..Line::default()
        };
        if self.list_line(ui, &Selection::fixture(i), name, &line) {
            self.listed.clicked = Some(target);
        }
    }

    #[cfg(test)]
    pub(super) fn add_fixture(&mut self, profile: &str) {
        let project = self.document.with_all_profiles();
        self.document.edit(None, |d| {
            Draft::new(d, &project).add(profile, None, glam::Vec2::ZERO);
        });
        self.selection = Selection::fixture(project.fixtures.len());
    }

    fn profiles_heading(&mut self, ui: &mut Ui) {
        heading(ui, "Profiles", |ui| {
            self.add_profile_menu(ui, "Add");
            self.import_button(ui);
        });
    }

    fn list_profiles(&mut self, ui: &mut Ui) {
        for name in self.document.profile_names() {
            let line = Line {
                text: &name,
                color: self.document.profiles[&name].is_err().then_some(ERROR),
                ..Line::default()
            };
            let item = Selection::Profile(name.clone());
            if self.list_line(ui, &item, &name, &line) && self.selection != item {
                self.open_profile(&name, 0);
            }
        }
    }

    /// Groups the selected fixtures around their middle.
    pub(super) fn add_group(&mut self) {
        let project = self.document.project.clone();
        let name = unused_name("group", &names(&project));
        let targets = match &self.selection {
            Selection::Fixtures(_) => Target::all(&self.selection),
            _ => Vec::new(),
        };
        let sum: glam::Vec2 = targets.iter().map(|t| t.world(&project).at).sum();
        let middle = sum / targets.len().max(1) as f32;
        // It stays in the group that all of them are in.
        let outer = shared_group(&project, &targets);
        let middle = group_pose(&project, outer).locate(Pose {
            at: middle,
            degrees: 0.0,
        });
        let at = (middle.at * 100.0).round() / 100.0;
        self.document.edit(None, |d| {
            let mut draft = Draft::new(d, &project);
            draft.add_group(&name, outer, at);
            draft.regroup(&targets, Some(&name));
        });
        self.selection = Selection::Group(project.groups.len());
    }

    fn list_zones(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        heading(ui, "Zones", |ui| self.add_zone_button(ui, "Add"));
        for i in 0..project.zones.len() {
            let name = zone_name(&project, i);
            let line = Line {
                text: &name,
                ..Line::default()
            };
            if self.list_line(ui, &Selection::Zone(i), &name, &line) {
                self.selection = Selection::Zone(i);
            }
        }
    }

    fn list_sources(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        heading(ui, "Sources", |ui| self.add_source_menu(ui, "Add"));
        for name in project.sources.keys() {
            let item = Selection::Source(name.clone());
            let state = self.source_state(name);
            let line = Line {
                text: name,
                dot: state.dot,
                ..Line::default()
            };
            if self.list_line(ui, &item, name, &line) {
                self.selection = item;
            }
            if state.is_bad() {
                remark(ui, state.colored());
            }
        }
    }

    pub(super) fn add_zone_button(&mut self, ui: &mut Ui, text: &str) {
        let source = self.document.project.sources.keys().next().cloned();
        let add = ui.add_enabled(source.is_some(), Button::new(text));
        if add.on_disabled_hover_text("Add a source first").clicked()
            && let Some(source) = source
        {
            let at = self.view_center();
            let new = self.document.project.zones.len();
            self.document.edit(None, |d| {
                let zone = [
                    ("source", Value::from(source.as_str())),
                    ("position", edit::numbers(&at)),
                    ("size", edit::numbers(&[4.0, 2.25])),
                ];
                edit::append(d, &[], "zones", Table::from_iter(zone));
            });
            self.selection = Selection::Zone(new);
        }
    }

    pub(super) fn add_source_menu(&mut self, ui: &mut Ui, text: &str) {
        ui.menu_button(text, |ui| {
            for (label, kind) in [
                ("Syphon", "syphon"),
                ("NDI®", "ndi"),
                ("Test pattern", "pattern"),
            ] {
                if items::item(label).show(ui) {
                    let sources = &self.document.project.sources;
                    let taken: Vec<String> = sources.keys().cloned().collect();
                    let name = unused_name(kind, &taken);
                    self.document
                        .edit(None, |d| edit::add_source(d, &name, kind));
                    self.selection = Selection::Source(name);
                }
            }
        });
    }

    fn add_profile_menu(&mut self, ui: &mut Ui, text: &str) {
        ui.menu_button(text, |ui| {
            for (label, name, mode) in TEMPLATES {
                if items::item(label).show(ui) {
                    self.new_profile(name, mode);
                }
            }
        });
    }

    /// What to begin with, while there are no profiles.
    pub(super) fn no_profiles(&mut self, ui: &mut Ui, rect: Rect) {
        blank(ui, rect, "No profiles yet", |ui| {
            self.add_profile_menu(ui, "Add profile");
            self.import_button(ui);
        });
    }

    fn import_button(&mut self, ui: &mut Ui) {
        let import = ui.button("Import");
        let import = import.on_hover_text("GDTF, or drop one on the window");
        if import.clicked() {
            self.pick_gdtf();
        }
    }
}

/// How a source or a node is doing, which looks the same wherever it is shown.
pub(super) struct State {
    pub text: String,
    /// None if there is nothing to say about whether it works.
    pub dot: Option<Color32>,
}

impl State {
    pub fn is_bad(&self) -> bool {
        self.dot == Some(WARNING)
    }

    /// Yellow if something is wrong, or else as grey as the rest.
    pub fn colored(&self) -> RichText {
        let text = RichText::new(&self.text);
        match self.is_bad() {
            true => text.color(WARNING),
            false => text.weak(),
        }
    }
}

impl Editor {
    pub(super) fn source_state(&self, name: &str) -> State {
        let status = lock(&self.shared.status).sources.get(name).cloned();
        let dot = status.as_ref().map(|status| match status == CONNECTED {
            true => GOOD,
            false => WARNING,
        });
        let status = status.unwrap_or_else(|| "starting".to_owned());
        let mut rest = status.chars();
        let first = rest.next().map(|c| c.to_uppercase().to_string());
        let text = first.unwrap_or_default() + rest.as_str();
        State { text, dot }
    }

    pub(super) fn node_state(&self, node: &Node) -> State {
        let (text, dot) = match (node.enabled, self.answers(node)) {
            (false, _) => ("Off", None),
            (_, Some(false)) => ("Not found on the network", Some(WARNING)),
            (_, found) => (
                if self.output {
                    "Sending"
                } else {
                    "Not sending"
                },
                found.map(|_| GOOD),
            ),
        };
        State {
            text: text.to_owned(),
            dot,
        }
    }
}

/// Above a list, with what it can do or say at the right.
pub(super) fn heading(ui: &mut Ui, text: &str, add: impl FnOnce(&mut Ui)) {
    row(ui, bold(text), add);
}

pub(super) fn row(ui: &mut Ui, text: RichText, add: impl FnOnce(&mut Ui)) {
    let margin = Margin::symmetric(MARGIN as i8, 6);
    Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(text);
            at_right(ui, add);
        });
    });
}

/// Something to say in a list, small and out of the way.
pub(super) fn remark(ui: &mut Ui, text: impl Into<RichText>) -> Response {
    let margin = Margin::symmetric(MARGIN as i8, 0);
    let shown = Frame::new().inner_margin(margin).show(ui, |ui| {
        ui.add(Label::new(text.into().size(11.0).weak()).wrap())
    });
    shown.inner
}

/// Lines right below each other, which scroll.
pub(super) fn list(ui: &mut Ui, add: impl FnOnce(&mut Ui)) {
    ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        add(ui);
    });
}

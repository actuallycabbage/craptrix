//! The one place to add fixtures from: find a profile, then say what to do with
//! it. On the stage they are placed by clicking, and in the patch they go in
//! all at once.

use std::{cmp::Reverse, collections::HashMap};

use craptrix_core::{
    address::Address,
    project::{Mode, Project},
};
use eframe::egui::{
    Button, Color32, Context, Id, Key, Modal, Modifiers, Popup, RichText, ScrollArea, TextEdit, Ui,
    vec2,
};

use super::{
    ERROR, Editor, Selection, Workspace, addressing,
    fields::{add_labelled, at_right, choose, labelled, number, primary, stack, swatches, title},
    groups::{Draft, KINDS},
    import::picture,
    profile::MAX_DRAWN,
    sheet::natural,
    style::bold,
    workspace::PatchView,
};

const MAX: usize = 1000;
const LOOSE: &str = "Not grouped";
const HEIGHT: f32 = 590.0;
/// What a new profile starts as, and what it is called.
const STARTER: (&str, &str) = (
    "new-profile",
    r#"components = ["r", "g", "b"]
layout = { type = "line", count = 6, pitch = 100 }"#,
);
const ROW: f32 = 26.0;
const SEARCH: &str = "search profiles";

/// What is filled in so far.
pub struct Insert {
    pub search: String,
    /// Has just been opened, or moved along the list by key.
    is_new: bool,
    scroll: bool,
    /// Empty if nothing matches.
    pub profile: String,
    pub(super) mode: Option<String>,
    /// What it is called unless something was typed.
    name: Option<String>,
    count: usize,
    id: Option<u32>,
    address: Option<String>,
    layout: String,
}

impl Insert {
    #[cfg(test)]
    pub fn set(&mut self, profile: &str, name: &str, count: usize, address: &str) {
        self.profile = profile.to_owned();
        self.name = Some(name.to_owned());
        self.count = count;
        self.address = Some(address.to_owned());
    }

    fn pick(&mut self, profile: &str) {
        if self.profile != profile {
            profile.clone_into(&mut self.profile);
            self.mode = None;
        }
    }

    fn name(&self) -> String {
        self.name.clone().unwrap_or_else(|| self.profile.clone())
    }

    /// The project with these added to the end, to try addresses on.
    fn preview(&self, project: &Project) -> (Project, Vec<usize>) {
        let mut project = project.clone();
        let mut fixture = craptrix_core::project::Fixture::new("", &self.profile);
        fixture.mode.clone_from(&self.mode);
        let first = project.fixtures.len();
        let new = std::iter::repeat_n(fixture, self.count);
        project.fixtures.extend(new);
        let all = (first..first + self.count).collect();
        (project, all)
    }

    /// Addresses for all of them, or what is wrong with the one typed.
    fn addresses(&self, project: &Project) -> Result<Vec<Option<Address>>, String> {
        let (project, new) = self.preview(project);
        let Some(text) = self.address.as_deref().map(str::trim) else {
            return Ok(addressing::next_free(
                &project,
                &new,
                addressing::beginning(),
            ));
        };
        if text.is_empty() {
            return Ok(vec![None; new.len()]);
        }
        let first = text.parse().map_err(|_| "Write it like 3.101".to_owned())?;
        let row = addressing::in_a_row(&project, &new, first);
        if row.contains(&None) {
            return Err("Not enough universes left".into());
        }
        match addressing::in_the_way(&project, &new, &row) {
            Some(i) => Err(format!("{} is in the way", project.fixtures[i].name)),
            None => Ok(row),
        }
    }
}

/// How well a profile fits a search, lower being better, or `None` if it doesn't.
/// Every word has to be somewhere in its name or those of its modes.
fn fit(search: &str, name: &str, modes: &[Mode]) -> Option<u8> {
    let plain = |text: &str| text.to_lowercase().replace(['-', '_'], " ");
    let (search, name) = (plain(search), plain(name));
    let search = search.trim();
    let mut words = search.split_whitespace();
    if name.starts_with(search) {
        return Some(0);
    }
    if words.clone().all(|word| name.contains(word)) {
        return Some(1);
    }
    let modes: Vec<String> = modes.iter().map(|m| plain(&m.name)).collect();
    let is_there = |word: &str| name.contains(word) || modes.iter().any(|m| m.contains(word));
    words.all(is_there).then_some(2)
}

/// `60 pixels, 240 channels`
fn summary(mode: &Mode) -> String {
    let pixels = mode.layout.count() as usize;
    let channels = mode.before.len() + pixels * mode.pixel_channels() + mode.after.len();
    let plural = |n: usize| if n == 1 { "" } else { "s" };
    format!(
        "{pixels} pixel{}, {channels} channel{}",
        plural(pixels),
        plural(channels)
    )
}

impl Editor {
    /// Asks what to add, starting with a profile if there is one in mind.
    pub(super) fn start_insert(&mut self, profile: Option<&str>) {
        if self.workspace == Workspace::Patch && self.patch_view == PatchView::Nodes {
            // They should show up once they are in.
            self.patch_view = PatchView::Sheet;
        }
        let profile = profile.map(str::to_owned);
        self.insert = Some(Insert {
            search: String::new(),
            is_new: true,
            scroll: true,
            profile: profile
                .or_else(|| self.last_added.clone())
                .unwrap_or_default(),
            mode: None,
            name: None,
            count: 1,
            id: None,
            address: None,
            layout: KINDS[1].to_owned(),
        });
    }

    /// Profiles that match, best first and then by whether they are in use.
    /// Also how many fixtures use each.
    fn find_to_add(&self, search: &str) -> Vec<(String, usize)> {
        let mut uses: HashMap<&str, usize> = HashMap::new();
        for fixture in &self.document.project.fixtures {
            *uses.entry(&fixture.profile).or_default() += 1;
        }
        let profiles = self.document.profiles.iter();
        let mut found: Vec<_> = profiles
            .filter_map(|(name, profile)| {
                let modes = profile.as_ref().map_or(&[][..], |p| &p.modes);
                let uses = uses.get(name.as_str()).copied().unwrap_or(0);
                Some((fit(search, name, modes)?, name, uses))
            })
            .collect();
        found.sort_by(|(fit_a, a, uses_a), (fit_b, b, uses_b)| {
            let key = |fit: &u8, uses: &usize| (*fit, Reverse(*uses > 0));
            key(fit_a, uses_a)
                .cmp(&key(fit_b, uses_b))
                .then_with(|| natural(a, b))
        });
        let found = found.into_iter();
        found.map(|(_, name, uses)| (name.clone(), uses)).collect()
    }

    pub(super) fn insert_window(&mut self, ctx: &Context) {
        let Some(mut insert) = self.insert.take() else {
            return;
        };
        let (mut done, mut closed, mut is_new) = (false, false, false);
        let modal = Modal::new(Id::unique("add fixtures"))
            .frame(super::style::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(720.0);
                ui.horizontal(|ui| {
                    ui.heading("Add fixtures");
                    at_right(ui, |ui| is_new = ui.button("New profile").clicked());
                });
                closed |= is_new;
                ui.add_space(6.0);
                done |= self.search_field(ui, &mut insert);
                let found = self.find_to_add(&insert.search);
                let is_there = found.iter().any(|(name, _)| *name == insert.profile);
                if !is_there {
                    // The best match, so that Enter adds it.
                    insert.profile = found
                        .first()
                        .map_or(String::new(), |(name, _)| name.clone());
                    insert.mode = None;
                    insert.scroll = true;
                }
                ui.add_space(6.0);
                // Small windows have less room.
                let height = (ctx.content_rect().height() - 190.0).clamp(120.0, HEIGHT);
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        ui.set_width(340.0);
                        ui.set_height(height);
                        done |= self.list_to_add(ui, &mut insert, &found);
                    });
                    ui.add_space(12.0);
                    ui.vertical(|ui| {
                        ui.set_width(ui.available_width());
                        ui.set_height(height);
                        ScrollArea::vertical()
                            .id_salt("profile to add")
                            .auto_shrink(false)
                            .show(ui, |ui| self.describe_new(ui, &mut insert));
                    });
                });
                ui.separator();
                let is_ready = self.can_add(&insert);
                ui.horizontal(|ui| {
                    at_right(ui, |ui| {
                        let (text, hint) = match self.workspace {
                            Workspace::Stage => ("Place", "Then click where they go"),
                            _ => ("Add", "Enter"),
                        };
                        let button = primary(ui, is_ready, text);
                        done |= button.on_hover_text(hint).clicked();
                        closed |= ui.button("Cancel").clicked();
                    })
                });
                done &= is_ready;
            });
        if is_new {
            let (name, mode) = STARTER;
            self.new_profile(name, mode);
            // It is what gets added next, once it is ready.
            if let Selection::Profile(name) = &self.selection {
                self.last_added = Some(name.clone());
            }
        }
        if done {
            self.last_added = Some(insert.profile.clone());
            if self.workspace == Workspace::Stage {
                self.start_placing(&insert.profile, insert.mode.clone(), insert.name.clone());
                return;
            }
            let project = self.document.with_profile(&insert.profile);
            if let Ok(addresses) = insert.addresses(&project) {
                self.insert_fixtures(&project, &insert, &addresses);
            }
        } else if !closed && !modal.should_close() {
            self.insert = Some(insert);
        }
    }

    /// What to look for. The keys that choose from the list work from here, and
    /// this says if it was Enter.
    fn search_field(&self, ui: &mut Ui, insert: &mut Insert) -> bool {
        let id = Id::unique(SEARCH);
        // Clicking next to things leaves nothing with the keyboard.
        if insert.is_new || (ui.memory(|m| m.focused().is_none()) && !Popup::is_any_open(ui.ctx()))
        {
            ui.memory_mut(|m| m.request_focus(id));
        }
        let mut steps = 0;
        if ui.memory(|m| m.has_focus(id)) {
            let pressed =
                |key| ui.input_mut(|i| i.count_and_consume_key(Modifiers::NONE, key)) as isize;
            steps = pressed(Key::ArrowDown) - pressed(Key::ArrowUp);
        }
        let count = self.document.profiles.len();
        let field = TextEdit::singleline(&mut insert.search)
            .id(id)
            .hint_text(format!("Search {count} profiles"))
            .desired_width(f32::INFINITY);
        let r = ui.add(field);
        // It can't have the keyboard while the popup is still being laid out.
        insert.is_new &= ui.is_sizing_pass() || !r.has_focus();
        if r.changed() {
            // Go for the best match, whatever was picked before.
            insert.profile.clear();
        } else if steps != 0 {
            let found = self.find_to_add(&insert.search);
            let at = found.iter().position(|(name, _)| *name == insert.profile);
            let to = at.unwrap_or(0).saturating_add_signed(steps);
            if let Some((name, _)) = found.get(to.min(found.len().saturating_sub(1))) {
                insert.pick(name);
                insert.scroll = true;
            }
        }
        r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
    }

    /// Says if one was double-clicked.
    fn list_to_add(&self, ui: &mut Ui, insert: &mut Insert, found: &[(String, usize)]) -> bool {
        if found.is_empty() {
            ui.weak(match self.document.profiles.is_empty() {
                true => "No profiles yet",
                false => "No match",
            });
            return false;
        }
        let mut done = false;
        ui.spacing_mut().item_spacing.y = 0.0;
        let mut area = ScrollArea::vertical()
            .id_salt("profiles to add")
            .auto_shrink(false);
        if std::mem::take(&mut insert.scroll)
            && let Some(at) = found.iter().position(|(name, _)| *name == insert.profile)
        {
            area = area
                .vertical_scroll_offset((at as f32 * ROW - ui.available_height() / 2.0).max(0.0));
        }
        area.show_rows(ui, ROW, found.len(), |ui, rows| {
            for (name, uses) in &found[rows] {
                let mut text = RichText::new(name);
                if self.document.profiles[name].is_err() {
                    text = text.color(ERROR);
                }
                let mut row = Button::selectable(*name == insert.profile, text);
                row = row.right_text(match uses {
                    0 => RichText::new(""),
                    n => {
                        let text = RichText::new(format!("{n} in use")).size(11.0);
                        match *name == insert.profile {
                            true => text.color(Color32::from_white_alpha(200)),
                            false => text.weak(),
                        }
                    }
                });
                let row = ui.add_sized(vec2(ui.available_width(), ROW), row);
                if row.clicked() {
                    insert.pick(name);
                    // So that the keys go on from here.
                    ui.memory_mut(|m| m.request_focus(Id::unique(SEARCH)));
                }
                done |= row.double_clicked();
            }
        });
        done
    }

    /// The profile that is picked, and how to add it.
    fn describe_new(&self, ui: &mut Ui, insert: &mut Insert) {
        let profile = match self.document.profiles.get(&insert.profile) {
            None => return,
            Some(Err(problem)) => {
                ui.colored_label(ERROR, format!("Can't read this. {problem}"));
                return;
            }
            Some(Ok(profile)) => profile,
        };
        let mode = match &insert.mode {
            Some(name) => profile.modes.iter().find(|m| m.name == *name),
            None => profile.modes.first(),
        };
        let Some(mode) = mode else {
            ui.colored_label(ERROR, "No modes");
            return;
        };
        ui.label(bold(insert.profile.as_str()));
        let size = vec2(ui.available_width(), 170.0);
        if mode.layout.count() > MAX_DRAWN {
            ui.weak(summary(mode));
        } else {
            let real = picture(ui, &mode.layout.cells(), size, false);
            let (width, height) = (real.x, real.y);
            ui.weak(format!("{}, {width:.0} × {height:.0} mm", summary(mode)));
        }
        swatches(ui, &mode.components);
        let in_patch = self.workspace != Workspace::Stage;
        let project = self.document.with_profile(&insert.profile);
        stack(ui, "insert", |ui| {
            if profile.modes.len() > 1 {
                title(ui, "Mode");
                let modes: Vec<String> = profile.modes.iter().map(|m| m.name.clone()).collect();
                if let Some(mode) = choose(ui, "new mode", &mode.name, &modes) {
                    insert.mode = Some(mode);
                }
            }
            title(ui, "Name");
            let mut name = insert.name();
            let r = ui.add(TextEdit::singleline(&mut name).desired_width(f32::INFINITY));
            if labelled(ui, r).changed() {
                insert.name = Some(name);
            }
            if in_patch {
                patch_fields(ui, insert, &project);
            }
        });
        if !in_patch {
            return;
        }
        match insert.addresses(&project) {
            Err(problem) => {
                ui.colored_label(ERROR, problem);
            }
            Ok(all) => {
                let first = all.first().copied().flatten();
                let ends = first.zip(all.last().copied().flatten());
                ui.weak(match ends {
                    None => "Not patched".to_owned(),
                    Some((first, last)) if first == last => format!("At {first}"),
                    Some((first, last)) => format!("{first} to {last}"),
                });
            }
        }
    }

    fn can_add(&self, insert: &Insert) -> bool {
        let Some(Ok(profile)) = self.document.profiles.get(&insert.profile) else {
            return false;
        };
        if profile.modes.is_empty() || insert.name().trim().is_empty() {
            return false;
        }
        self.workspace == Workspace::Stage
            || insert
                .addresses(&self.document.with_profile(&insert.profile))
                .is_ok()
    }

    fn insert_fixtures(
        &mut self,
        project: &Project,
        insert: &Insert,
        addresses: &[Option<Address>],
    ) {
        let at = self.view_center().into();
        let mut selection = Selection::None;
        self.document.edit(None, |d| {
            let mut draft = Draft::new(d, project);
            let id = insert.id.unwrap_or(addressing::next_id(project));
            let name = insert.name();
            let mode = insert.mode.as_deref();
            let new = draft.insert(&insert.profile, mode, name.trim(), insert.count, at);
            draft.number(&new, id);
            draft.patch(&new, addresses);
            selection = if new.len() > 1 && insert.layout != LOOSE {
                Selection::Group(draft.arrange_fixtures(&new, &insert.layout))
            } else {
                Selection::Fixtures(new.into_iter().collect())
            };
        });
        self.selection = selection;
    }
}

/// How many, and where they go in the patch.
fn patch_fields(ui: &mut Ui, insert: &mut Insert, project: &Project) {
    title(ui, "Quantity");
    let field = number(&mut insert.count, "").range(1..=MAX).speed(0.1);
    add_labelled(ui, field);
    title(ui, "First ID");
    let mut id = insert.id.unwrap_or(addressing::next_id(project));
    let field = number(&mut id, "").range(1..=u32::MAX).speed(0.1);
    if add_labelled(ui, field).changed() {
        insert.id = Some(id);
    }
    title(ui, "Address").on_hover_text("Empty leaves them unpatched");
    let mut address = insert.address.clone().unwrap_or_else(|| {
        let free = insert.addresses(project).ok();
        let first = free.and_then(|all| *all.first()?);
        first.map_or(String::new(), |a| a.to_string())
    });
    let r = ui.add(TextEdit::singleline(&mut address).desired_width(f32::INFINITY));
    if labelled(ui, r).changed() {
        insert.address = Some(address);
    }
    if insert.count > 1 {
        title(ui, "Layout");
        let mut options: Vec<String> = KINDS[1..].iter().map(|k| (*k).to_owned()).collect();
        options.push(LOOSE.to_owned());
        if let Some(layout) = choose(ui, "layout", &insert.layout, &options) {
            insert.layout = layout;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn searches_by_word() {
        let name = "robe-lighting-robin-tarrantula";
        assert_eq!(fit("", name, &[]), Some(0));
        assert_eq!(fit("Robe li", name, &[]), Some(0));
        assert_eq!(fit("tarr robe", name, &[]), Some(1));
        assert_eq!(fit("robe-tarr", name, &[]), Some(1));
        assert_eq!(fit("spiider", name, &[]), None);
    }
}

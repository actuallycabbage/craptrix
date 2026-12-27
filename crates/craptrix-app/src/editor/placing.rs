//! Adding fixtures by clicking where they are, without leaving the stage.

use craptrix_core::{
    layout::bounds,
    project::{Profile, Project},
};
use eframe::egui::{
    Align2, FontId, Mesh, Painter, PointerButton, Rect, Response, Stroke, Ui, vec2,
};
use glam::Vec2;

use super::{
    Editor, Selection, addressing,
    canvas::{ACCENT, BACKGROUND, Drag, View, WHITE, outline, quad},
    edit,
    fields::{add_labelled, choose, drag, number, primary, resized, stack, title},
    groups::{Draft, names},
    place::{Pose, Target, tidy_degrees, turn, unused_name},
    style::bold,
};

const MM: f32 = 0.001;

/// What the next click adds.
#[derive(Clone)]
pub struct Placing {
    pub profile: String,
    /// What to call them.
    name: String,
    mode: Option<String>,
    /// How many a drag adds.
    pub row: usize,
    pub degrees: f32,
    /// Where a drag started.
    from: Option<Vec2>,
}

impl Placing {
    pub fn turn(&mut self) {
        self.degrees = tidy_degrees(self.degrees + 90.0);
    }

    pub fn more(&mut self, by: isize) {
        self.row = self.row.saturating_add_signed(by).clamp(2, 1000);
    }

    /// Where they go if the pointer is let go at `to`.
    fn places(&self, to: Vec2) -> Vec<Vec2> {
        match self.from {
            Some(from) if from != to => {
                let gaps = (self.row - 1) as f32;
                let place = |i: usize| from.lerp(to, i as f32 / gaps);
                (0..self.row).map(place).collect()
            }
            _ => vec![to],
        }
    }
}

/// The middle and size of a fixture in metres, going by its profile.
pub fn natural_box(profile: &Profile, mode: Option<&str>) -> Option<(Vec2, Vec2)> {
    let mode = match mode {
        Some(name) => profile.modes.iter().find(|m| m.name == name)?,
        None => profile.modes.first()?,
    };
    let (min, max) = bounds(&mode.layout.cells());
    (min.is_finite() && max.is_finite()).then_some(((min + max) * 0.5 * MM, (max - min) * MM))
}

impl Editor {
    /// How to place what was picked, while that goes on.
    pub(super) fn placing_options(&mut self, ui: &mut Ui) {
        let Some(mut placing) = self.placing.take() else {
            return;
        };
        ui.label(bold(format!("Adding {}", placing.profile)));
        stack(ui, "placing options", |ui| {
            let modes: Vec<String> = match self.document.profiles.get(&placing.profile) {
                Some(Ok(p)) => p.modes.iter().map(|m| m.name.clone()).collect(),
                _ => Vec::new(),
            };
            if modes.len() > 1 {
                title(ui, "Mode");
                let current = placing.mode.as_ref().unwrap_or(&modes[0]);
                if let Some(mode) = choose(ui, "placing mode", current, &modes) {
                    placing.mode = Some(mode);
                }
            }
            title(ui, "In a row").on_hover_text("Drag to add a row. Up and down change this");
            let field = number(&mut placing.row, "").range(2..=1000).speed(0.1);
            add_labelled(ui, field);
            title(ui, "Rotation").on_hover_text("R turns it a quarter");
            drag(ui, &mut placing.degrees, 0.5, "°");
        });
        ui.add_space(4.0);
        if !primary(ui, true, "Done").on_hover_text("Esc").clicked() {
            self.placing = Some(placing);
        }
    }

    pub(super) fn start_placing(
        &mut self,
        profile: &str,
        mode: Option<String>,
        name: Option<String>,
    ) {
        self.placing = Some(Placing {
            name: name.map_or(profile.to_owned(), |name| name.trim().to_owned()),
            profile: profile.to_owned(),
            mode,
            row: self.placing.as_ref().map_or(4, |p| p.row),
            degrees: 0.0,
            from: None,
        });
    }

    /// In place of selecting and moving things.
    pub(super) fn place_with(&mut self, ui: &Ui, response: &Response, view: View) {
        let command = ui.input(|i| i.modifiers.command);
        let space = ui.input(|i| i.key_down(eframe::egui::Key::Space));
        let at = |p| self.canvas.snapped(view.to_world(p), command);
        let pointer = response.interact_pointer_pos().map(at);
        let pressed = ui.input(|i| i.pointer.press_origin()).map(at);
        let Some(placing) = &mut self.placing else {
            return;
        };
        if response.drag_started() {
            if response.drag_started_by(PointerButton::Primary) && !space {
                placing.from = pressed;
            } else {
                self.canvas.drag = Drag::Pan;
            }
        }
        let done = response.drag_stopped() && placing.from.is_some() || response.clicked();
        let places = pointer.map(|p| placing.places(p));
        if response.drag_stopped() {
            self.canvas.drag = Drag::None;
            placing.from = None;
        }
        if done && let Some(places) = places {
            self.place(&places);
        }
    }

    /// Adds fixtures there, numbered and patched. Several are a group.
    fn place(&mut self, places: &[Vec2]) {
        let Some(placing) = self.placing.clone() else {
            return;
        };
        let project = self.document.with_profile(&placing.profile);
        let mut selection = Selection::None;
        self.document.edit(None, |d| {
            let mut draft = Draft::new(d, &project);
            let (profile, name) = (&placing.profile, &placing.name);
            let mode = placing.mode.as_deref();
            let new = draft.insert(profile, mode, name, places.len(), places[0]);
            for (i, at) in new.iter().zip(places) {
                let degrees = placing.degrees;
                draft.set_pose(Target::Fixture(*i), Pose { at: *at, degrees });
            }
            draft.number(&new, addressing::next_id(&project));
            draft.patch_next(&new, addressing::beginning());
            selection = if let [first, .., last] = places {
                let name = unused_name(&format!("{name} row"), &names(&draft.project));
                Selection::Group(draft.arrange_row(&new, &name, *first, *last))
            } else {
                Selection::Fixtures(new.into_iter().collect())
            };
        });
        self.selection = selection;
    }

    /// Where they would go, and what to press.
    pub(super) fn draw_placing(&self, ui: &Ui, painter: &Painter, response: &Response, view: View) {
        let Some(placing) = &self.placing else {
            return;
        };
        let rect = response.rect;
        let text = format!(
            "Click to add one, drag for {}. R turns, Esc stops.",
            placing.row
        );
        let font = FontId::proportional(13.0);
        let text = painter.layout(text, font, ACCENT, rect.width() - 80.0);
        let area = Align2::CENTER_TOP.anchor_size(rect.center_top() + vec2(0.0, 26.0), text.size());
        painter.rect_filled(area.expand2(vec2(8.0, 4.0)), 4.0, BACKGROUND);
        painter.galley(area.min, text, ACCENT);

        let Some(pointer) = response.hover_pos().or(response.interact_pointer_pos()) else {
            return;
        };
        let Some(Ok(profile)) = self.document.profiles.get(&placing.profile) else {
            return;
        };
        let Some((middle, size)) = natural_box(profile, placing.mode.as_deref()) else {
            return;
        };
        let command = ui.input(|i| i.modifiers.command);
        let to = self.canvas.snapped(view.to_world(pointer), command);
        let mut mesh = Mesh::default();
        let places = placing.places(to);
        for at in &places {
            let corners = [(-0.5, -0.5), (0.5, -0.5), (0.5, 0.5), (-0.5, 0.5)].map(|(x, y)| {
                let corner = middle + size * Vec2::new(x, y);
                view.to_screen(*at + turn(corner, placing.degrees))
            });
            quad(&mut mesh, corners, [WHITE; 4], ACCENT.gamma_multiply(0.35));
            if Rect::from_points(&corners).intersects(rect) {
                outline(painter, corners, Stroke::new(1.0, ACCENT));
            }
        }
        painter.add(mesh);
        let note = match places[..] {
            [at] => format!("{:.2}, {:.2} m", at.x, at.y),
            [first, .., last] => {
                let gap = first.distance(last) / (places.len() - 1) as f32;
                format!("{} × {gap:.2} m apart", places.len())
            }
            [] => return,
        };
        self.canvas.note(painter, pointer, &note);
    }

    /// Changes one side of how large fixtures are.
    pub(super) fn set_sizes(
        &mut self,
        project: &Project,
        fixtures: &[usize],
        control: eframe::egui::Id,
        axis: usize,
        value: f32,
    ) {
        let size = |i: &usize| {
            let fixture = &project.fixtures[*i];
            let profile = project.profiles.get(&fixture.profile)?;
            let (_, natural) = natural_box(profile, fixture.mode.as_deref())?;
            Some((*i, fixture.size.unwrap_or(natural.to_array())))
        };
        let (fixtures, now): (Vec<usize>, Vec<[f32; 2]>) = fixtures.iter().filter_map(size).unzip();
        let before = self.sizes_before(control, now);
        let locked = self.keep_shape;
        self.document.edit(Some(control), |d| {
            let mut draft = Draft::new(d, project);
            for (i, size) in fixtures.into_iter().zip(before) {
                draft.set_size(i, Some(resized(size, axis, value, 0.001, locked)));
            }
        });
    }

    pub(super) fn reset_sizes(&mut self, fixtures: &[usize]) {
        self.document.edit(None, |d| {
            for i in fixtures {
                edit::unset(d, &edit::fixture(*i), "size");
            }
        });
    }
}

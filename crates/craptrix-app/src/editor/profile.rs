//! Making and changing fixture profiles: a front view of one fixture, and the
//! details of its modes.

use craptrix_core::{
    dmx::Response as Curve,
    layout::{Cell, Corner, Layout, Point, Runs},
    patch::mode_problems,
    project::{BitDepth, Component, FixedChannel, Mode, Profile},
};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Id, Mesh, Painter, PointerButton, Popup, Pos2,
    Response, RichText, Sense, SetOpenCommand, Shape, Stroke, Ui, vec2,
};
use glam::Vec2;
use std::sync::Arc;
use toml_edit::{DocumentMut, InlineTable, Value};

use super::{
    ERROR, Editor, Selection, Workspace,
    canvas::{ACCENT, BACKGROUND, Canvas, Drag, View, WHITE, hits, outline, quad},
    edit::{self, At},
    fields::{
        ACROSS, SIDES, choose, count, danger, drag, field, footer, heading, labelled, light,
        number, resized, row, set_label, stack, swatch, text, title,
    },
    items::{Item, delete_item, item},
    style::{self, bold},
    transform::bounds,
};

const FIRST: Color32 = Color32::from_rgb(50, 150, 85);
const LAST: Color32 = Color32::from_rgb(185, 60, 60);
const OTHERS: Color32 = Color32::from_gray(75);
/// How far apart arrows are along the data, at least, in points.
const ARROWS: f32 = 26.0;
/// How wide the numbers of channels are.
const NUMBERS: f32 = 56.0;
/// More than this is only drawn as a box.
pub const MAX_DRAWN: u64 = 20_000;
/// More than this is no use as a list of separate points.
const MAX_POINTS: u64 = 2000;
/// Metres per millimetre.
const MM: f32 = 0.001;

const COMPONENTS: [(Component, &str, &str); 11] = [
    (Component::Red, "r", "Red"),
    (Component::Green, "g", "Green"),
    (Component::Blue, "b", "Blue"),
    (Component::White, "w", "White"),
    (Component::WarmWhite, "ww", "Warm white"),
    (Component::Amber, "a", "Amber"),
    (Component::Lime, "lime", "Lime"),
    (Component::Cyan, "cyan", "Cyan"),
    (Component::Uv, "uv", "UV"),
    (Component::Intensity, "i", "Intensity"),
    (Component::Off, "off", "Unused"),
];

const ORDERS: [(&str, &[&str]); 10] = [
    ("RGB", &["r", "g", "b"]),
    ("GRB", &["g", "r", "b"]),
    ("BGR", &["b", "g", "r"]),
    ("RGBW", &["r", "g", "b", "w"]),
    ("GRBW", &["g", "r", "b", "w"]),
    ("RGBA", &["r", "g", "b", "a"]),
    ("RGBWA", &["r", "g", "b", "w", "a"]),
    ("RGBWA + UV", &["r", "g", "b", "w", "a", "uv"]),
    ("Warm + cool white", &["ww", "w"]),
    ("Intensity only", &["i"]),
];

/// Things to start a new profile from.
pub const TEMPLATES: [(&str, &str, &str); 4] = [
    (
        "Single light",
        "light",
        r#"components = ["r", "g", "b"]
layout = { type = "line", count = 1, pitch = 200 }"#,
    ),
    (
        "Pixel bar",
        "bar",
        r#"components = ["g", "r", "b"]
layout = { type = "line", count = 60, pitch = 16.67 }"#,
    ),
    (
        "Panel",
        "panel",
        r#"components = ["g", "r", "b"]
layout = { type = "matrix", columns = 16, rows = 16, pitch = [10, 10], serpentine = true }"#,
    ),
    (
        "Ring",
        "ring",
        r#"components = ["g", "r", "b"]
layout = { type = "ring", count = 24, diameter = 100, pixel_size = [5, 5] }"#,
    ),
];

/// What the profile editor is showing.
pub struct ProfileView {
    pub canvas: Canvas,
    pub mode: usize,
    /// The selected pixel, in layouts where each has its own position.
    pub point: Option<usize>,
    shown: Option<(String, usize)>,
    /// The box around its pixels when it was last drawn.
    reach: Option<(Vec2, Vec2)>,
    /// Whether pixels keep their proportions when resized.
    keep_shape: bool,
    /// Where the pointer and the pixel were when a drag began.
    moving: Option<(Vec2, Vec2)>,
}

impl Default for ProfileView {
    fn default() -> Self {
        Self {
            canvas: Canvas::for_profiles(),
            mode: 0,
            point: None,
            shown: None,
            reach: None,
            keep_shape: false,
            moving: None,
        }
    }
}

fn component_item(component: Component, name: &str) -> Item<'_> {
    let new = item(name).colors(vec![light(component)]);
    match component {
        // Its other letters belong to white and amber.
        Component::WarmWhite => new.letter('h'),
        _ => new,
    }
}

fn component_name(component: Component) -> &'static str {
    let found = COMPONENTS.iter().find(|(c, ..)| *c == component);
    found.map_or("?", |(_, _, name)| name)
}

fn mode_label(i: usize, mode: &Mode) -> String {
    match mode.name.as_str() {
        "" => format!("{}. (unnamed)", i + 1),
        name => format!("{}. {name}", i + 1),
    }
}

/// `"1-4"`, or just `"1"`.
fn span(first: usize, length: usize) -> String {
    match length {
        1 => first.to_string(),
        _ => format!("{first}-{}", first + length - 1),
    }
}

/// How far apart pixels are, more or less.
fn spacing(layout: &Layout) -> f32 {
    match layout {
        Layout::Line { pitch, .. } => *pitch,
        Layout::Matrix { pitch, .. } => pitch[0],
        Layout::Ring { .. } | Layout::Points { .. } => layout.pixel_size().x,
    }
}

fn kind(layout: &Layout) -> &'static str {
    match layout {
        Layout::Line { .. } => "Line",
        Layout::Matrix { .. } => "Matrix",
        Layout::Ring { .. } => "Ring",
        Layout::Points { .. } => "Points",
    }
}

/// A layout of another kind that is as close as possible to this one.
fn convert(layout: &Layout, to: &str) -> Value {
    let pixels = layout.count().max(1);
    let pitch = spacing(layout);
    let size = edit::numbers(&layout.pixel_size().to_array());
    let whole = |n: u64| Value::from(n as i64);
    match to {
        "Line" => edit::inline([
            ("type", "line".into()),
            ("count", whole(pixels)),
            ("pitch", edit::number(pitch)),
            ("pixel_size", size),
        ]),
        "Matrix" => {
            let columns = (pixels as f64).sqrt().ceil() as u64;
            edit::inline([
                ("type", "matrix".into()),
                ("columns", whole(columns)),
                ("rows", whole(pixels.div_ceil(columns))),
                ("pitch", edit::numbers(&[pitch, pitch])),
                ("pixel_size", size),
            ])
        }
        "Ring" => {
            let around = pixels as f32 * pitch / std::f32::consts::PI;
            edit::inline([
                ("type", "ring".into()),
                ("count", whole(pixels)),
                ("diameter", edit::number(around.round().max(1.0))),
                ("pixel_size", size),
            ])
        }
        _ => {
            let cells = layout.cells().into_iter();
            let point = |c: Cell| Point {
                at: c.center.to_array(),
                size: Some(c.size.to_array()).filter(|s| *s != layout.pixel_size().to_array()),
                rotation: c.angle.to_degrees(),
            };
            let points: toml_edit::Array = cells.map(|c| point_value(&point(c))).collect();
            edit::inline([
                ("type", "points".into()),
                ("points", points.into()),
                ("pixel_size", size),
            ])
        }
    }
}

/// To a hundredth of a millimetre, as converted positions can be anything.
fn point_value(point: &Point) -> Value {
    let round = |v: f32| (v * 100.0).round() / 100.0;
    let at = edit::numbers(&point.at.map(round));
    let rotation = round(point.rotation);
    if point.size.is_none() && rotation == 0.0 {
        return at;
    }
    let mut table = InlineTable::from_iter([("at", at)]);
    if let Some(size) = point.size {
        table.insert("size", edit::numbers(&size.map(round)));
    }
    if rotation != 0.0 {
        table.insert("rotation", edit::number(rotation));
    }
    table.into()
}

/// Green where the data comes in, and red where it ends.
pub fn pixel_color(i: usize, count: usize) -> Color32 {
    match i {
        _ if count == 1 => OTHERS,
        0 => FIRST,
        _ if i + 1 == count => LAST,
        _ => OTHERS,
    }
}

/// A line through all the pixels, with arrows along it.
pub fn draw_flow(painter: &Painter, path: Vec<Pos2>) {
    let mut since = ARROWS;
    let mut arrows = Vec::new();
    for ends in path.windows(2) {
        let way = ends[1] - ends[0];
        let length = way.length();
        since += length;
        if since < ARROWS || length < 1.0 {
            continue;
        }
        since = 0.0;
        let along = way / length;
        let size = (length * 0.35).clamp(4.0, 8.0);
        let middle = ends[0] + way * 0.5;
        let back = middle - along * size * 0.5;
        let side = along.rot90() * size * 0.5;
        let corners = vec![middle + along * size * 0.5, back + side, back - side];
        arrows.push(Shape::convex_polygon(corners, ACCENT, Stroke::NONE));
    }
    let line = Stroke::new(1.0, ACCENT.gamma_multiply(0.6));
    painter.add(Shape::line(path, line));
    painter.extend(arrows);
}

fn fixed_value(channel: &FixedChannel) -> Value {
    let value = Value::from(i64::from(channel.value));
    match channel.name.as_str() {
        "" => value,
        name => edit::inline([("name", name.into()), ("value", value)]),
    }
}

/// The corners of a pixel, in metres.
pub fn corners(cell: &Cell) -> [Vec2; 4] {
    let (half, turn) = (cell.size * 0.5, Vec2::from_angle(cell.angle));
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|(x, y)| (cell.center + turn.rotate(half * Vec2::new(x, y))) * MM)
}

impl Editor {
    /// The profile and mode on show, if they can be read.
    fn current_mode(&self) -> Option<(String, Arc<Profile>, usize)> {
        let Selection::Profile(name) = &self.selection else {
            return None;
        };
        let profile = self.document.profiles.get(name)?.as_ref().ok()?.clone();
        let mode = self.profile.mode.min(profile.modes.len().checked_sub(1)?);
        Some((name.clone(), profile, mode))
    }

    pub(super) fn open_profile(&mut self, name: &str, mode: usize) {
        self.go(Workspace::Profiles);
        self.selection = Selection::Profile(name.to_owned());
        self.profile.mode = mode;
        self.profile.point = None;
    }

    pub(super) fn new_profile(&mut self, name: &str, mode: &str) {
        let name = self.document.unused_profile_name(name);
        let text = format!("# Sizes are in millimetres.\n\n[[modes]]\n{mode}\n");
        self.document.add_profile(&name, &text);
        self.open_profile(&name, 0);
    }

    pub(super) fn rename_profile(&mut self, old: &str, new: &str) {
        if old == new || !self.document.profiles.contains_key(old) {
            return;
        }
        if let Some(problem) = self.document.profile_name_problem(new, old) {
            self.message = Some(problem);
            return;
        }
        self.document.rename_profile(old, new);
        if self.selection == Selection::Profile(old.to_owned()) {
            self.selection = Selection::Profile(new.to_owned());
        }
    }

    pub(super) fn duplicate_profile(&mut self, name: &str) {
        let copy = self.document.unused_profile_name(name);
        self.document.duplicate_profile(name, &copy);
        self.open_profile(&copy, self.profile.mode);
    }

    /// `change` is given the path of the mode on show.
    fn edit_mode(&mut self, control: Option<Id>, change: impl FnOnce(&mut DocumentMut, &[At])) {
        if let Some((name, _, mode)) = self.current_mode() {
            self.document.edit_profile(&name, control, |doc, base| {
                change(doc, &[base, &[At::Key("modes"), At::Nth(mode)]].concat());
            });
        }
    }

    fn edit_layout(&mut self, control: Option<Id>, change: impl FnOnce(&mut DocumentMut, &[At])) {
        self.edit_mode(control, |doc, mode| {
            change(doc, &[mode, &[At::Key("layout")]].concat());
        });
    }

    /// Sets one of the layout's keys if its field was changed.
    fn set_layout(&mut self, response: Option<Response>, key: &str, value: Value) {
        if let Some(r) = response {
            self.edit_layout(Some(r.id), |doc, layout| edit::set(doc, layout, key, value));
        }
    }

    // --- The picture

    pub(super) fn show_profile(&mut self, ui: &mut Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = response.rect;
        painter.rect_filled(rect, CornerRadius::ZERO, BACKGROUND);
        let Some((name, profile, mode)) = self.current_mode() else {
            if let Selection::Profile(name) = &self.selection {
                let problem = match self.document.profiles.get(name) {
                    Some(Err(e)) => e.as_str(),
                    _ => "This profile has no modes.",
                };
                let font = FontId::proportional(14.0);
                painter.text(rect.center(), Align2::CENTER_CENTER, problem, font, ERROR);
            } else if self.document.profiles.is_empty() {
                self.no_profiles(ui, rect);
            }
            return;
        };
        let layout = &profile.modes[mode].layout;
        let shown = Some((name, mode));
        if self.profile.shown != shown {
            self.profile.shown = shown;
            self.profile.point = None;
            self.profile.reach = None;
            self.profile.canvas.fit();
        }
        let is_large = layout.count() > MAX_DRAWN;
        let cells = if is_large { Vec::new() } else { layout.cells() };
        let corners = |i: usize| corners(&cells[i]);
        let points: Vec<Vec2> = (0..cells.len()).flat_map(corners).collect();
        // Not while a pixel is on the pointer, or it would jump away from it.
        if self.profile.moving.is_none() {
            let reach = (!points.is_empty()).then(|| bounds(&points));
            if let (Some(before), Some(now)) = (self.profile.reach, reach) {
                self.profile.canvas.follow(rect, before, now);
            }
            self.profile.reach = reach;
        }
        let view = self.profile.canvas.begin(ui, &response, points.into_iter());
        self.profile.canvas.grid(&painter, view, rect);

        let hit = |p: Pos2| {
            (0..cells.len()).rfind(|i| hits(corners(*i).map(|c| view.to_screen(c)), p, 2.0))
        };
        if let Layout::Points { points, .. } = layout {
            self.move_points(ui, &response, view, points, hit);
        } else {
            self.profile.point = None;
            self.profile.canvas.pan_with_any_button(&response);
        }

        let mut mesh = Mesh::default();
        for i in 0..cells.len() {
            let color = pixel_color(i, cells.len());
            let corners = corners(i).map(|c| view.to_screen(c));
            quad(&mut mesh, corners, [WHITE; 4], color);
        }
        painter.add(Shape::mesh(mesh));
        let path: Vec<Pos2> = cells
            .iter()
            .map(|c| view.to_screen(c.center * MM))
            .collect();
        draw_flow(&painter, path.clone());
        for (i, center) in path.into_iter().enumerate() {
            let room = cells[i].size.min_element() * MM * view.scale;
            // Pixels next to each other would otherwise look like one.
            if room > 4.0 {
                let corners = corners(i).map(|c| view.to_screen(c));
                outline(&painter, corners, Stroke::new(1.0, BACKGROUND));
            }
            if room > 22.0 && rect.contains(center) {
                let font = FontId::proportional((room * 0.35).clamp(9.0, 16.0));
                let number = (i + 1).to_string();
                painter.text(center, Align2::CENTER_CENTER, number, font, Color32::WHITE);
            }
        }
        if let Some(i) = self.profile.point.filter(|i| *i < cells.len()) {
            let corners = corners(i).map(|c| view.to_screen(c));
            outline(&painter, corners, Stroke::new(2.0, ACCENT));
        }

        self.profile.canvas.origin(&painter, view);
        let selected = self.profile.point.filter(|i| *i < cells.len());
        let selected = selected.map_or(Vec::new(), |i| corners(i).to_vec());
        self.profile.canvas.controls(ui, &painter, &selected);

        let font = FontId::proportional(12.0);
        let hint = if is_large {
            "Too many pixels to draw"
        } else if cells.len() == 1 {
            "Front view"
        } else {
            "Front view. Data runs from green to red."
        };
        let mut lines = vec![hint.to_owned()];
        if matches!(layout, Layout::Points { .. }) {
            lines.push("Double-click to add a pixel".into());
        }
        if let Some(p) = response.hover_pos() {
            let at = view.to_world(p) / MM;
            let mut line = format!("{:.1}, {:.1} mm", at.x, at.y);
            if let Some(i) = hit(p) {
                let width = profile.modes[mode].pixel_channels();
                let first = profile.modes[mode].before.len() + i * width + 1;
                line = format!("Pixel {}, channels {}   {line}", i + 1, span(first, width));
            }
            lines.push(line);
        }
        painter.text(
            rect.left_bottom() + vec2(8.0, -6.0),
            Align2::LEFT_BOTTOM,
            lines.join("\n"),
            font,
            Color32::from_gray(170),
        );
    }

    fn move_points(
        &mut self,
        ui: &Ui,
        response: &Response,
        view: View,
        points: &[Point],
        hit: impl Fn(Pos2) -> Option<usize>,
    ) {
        if response.drag_started() {
            let origin = ui.input(|i| i.pointer.press_origin());
            let over = origin.and_then(|p| Some((p, hit(p)?)));
            match over {
                Some((p, i)) if response.drag_started_by(PointerButton::Primary) => {
                    self.profile.point = Some(i);
                    self.profile.moving = Some((view.to_world(p) / MM, points[i].at.into()));
                }
                _ => self.profile.canvas.drag = Drag::Pan,
            }
        }
        if let (Some((from, start)), Some(i), Some(p)) = (
            self.profile.moving,
            self.profile.point,
            response.interact_pointer_pos(),
        ) && response.dragged()
        {
            let command = ui.input(|i| i.modifiers.command);
            let at = start + view.to_world(p) / MM - from;
            let at = self.profile.canvas.snapped(at * MM, command) / MM;
            self.move_point(Some(response.id), i, at);
        }
        if response.drag_stopped() {
            self.profile.moving = None;
            self.profile.canvas.drag = Drag::None;
        }
        if let Some(p) = response.interact_pointer_pos() {
            if response.double_clicked() && hit(p).is_none() {
                let at = self.profile.canvas.snapped(view.to_world(p), false) / MM;
                self.add_point(points.len(), &at.to_array().into());
            } else if response.clicked() {
                self.profile.point = hit(p);
            }
        }
    }

    fn set_point(&mut self, control: Option<Id>, i: usize, point: &Point) {
        self.edit_layout(control, |doc, layout| {
            edit::replace(doc, layout, "points", i, point_value(point));
        });
    }

    fn move_point(&mut self, control: Option<Id>, i: usize, at: Vec2) {
        if let Some((_, _, point)) = self.selected_point().filter(|(n, ..)| *n == i) {
            let at = at.to_array();
            self.set_point(control, i, &Point { at, ..point });
        }
    }

    fn add_point(&mut self, count: usize, point: &Point) {
        self.edit_layout(None, |doc, layout| {
            edit::push(doc, layout, "points", point_value(point));
        });
        self.profile.point = Some(count);
    }

    /// With the size that points have unless they say otherwise.
    fn selected_point(&self) -> Option<(usize, [f32; 2], Point)> {
        let (_, profile, mode) = self.current_mode()?;
        let Layout::Points { points, pixel_size } = &profile.modes[mode].layout else {
            return None;
        };
        let i = self.profile.point?;
        Some((i, *pixel_size, *points.get(i)?))
    }

    pub(super) fn delete_point(&mut self) {
        if let Some((i, ..)) = self.selected_point() {
            self.edit_layout(None, |doc, layout| edit::remove(doc, layout, "points", i));
            self.profile.point = None;
        }
    }

    pub(super) fn nudge_point(&mut self, direction: Vec2) {
        if let Some((i, _, point)) = self.selected_point() {
            let step = self.profile.canvas.step / MM;
            self.move_point(None, i, Vec2::from(point.at) + direction * step);
        }
    }

    // --- The details

    pub(super) fn inspect_profile(&mut self, ui: &mut Ui, name: &str) {
        let project = self.document.project.clone();
        heading(ui, "Profile");
        stack(ui, "profile name", |ui| {
            title(ui, "Name");
            if let Some(new) = text(ui, "profile name", name) {
                self.rename_profile(name, &new);
            }
        });
        let users = project.fixtures.iter().filter(|f| f.profile == name);
        let users = users.count();
        ui.weak(match users {
            0 => "Not in use".to_owned(),
            1 => "Used by 1 fixture".to_owned(),
            n => format!("Used by {n} fixtures"),
        });
        ui.horizontal(|ui| {
            let add = ui.button("Add to rig");
            if add.clicked() {
                self.go(Workspace::Patch);
                self.start_insert(Some(name));
            }
        });
        // One of the buttons may have moved us on.
        if self.selection != Selection::Profile(name.to_owned()) {
            return;
        }
        if let Some(Err(problem)) = self.document.profiles.get(name) {
            ui.colored_label(ERROR, problem);
        }
        if let Some((_, profile, m)) = self.current_mode() {
            self.profile_rows(ui, &profile, m);
        }
        let in_use = (users > 0).then_some("In use by fixtures");
        match footer(ui, &["Duplicate"], &["Delete"], in_use) {
            Some("Duplicate") => self.duplicate_profile(name),
            Some(_) => self.document.delete_profile(name),
            None => {}
        }
    }

    fn profile_rows(&mut self, ui: &mut Ui, profile: &Profile, m: usize) {
        let mode = &profile.modes[m];
        style::divide(ui);
        self.mode_rows(ui, profile, m);
        for problem in mode_problems(mode) {
            ui.colored_label(ERROR, problem.message);
        }
        style::divide(ui);
        self.layout_rows(ui, &mode.layout);
        style::divide(ui);
        self.output_rows(ui, mode);
        style::divide(ui);
        self.channel_rows(ui, mode);
    }

    fn mode_rows(&mut self, ui: &mut Ui, profile: &Profile, m: usize) {
        let modes = &profile.modes;
        stack(ui, "modes", |ui| {
            title(ui, "Mode");
            let labels = modes.iter().enumerate().map(|(i, m)| mode_label(i, m));
            let labels: Vec<String> = labels.collect();
            if let Some(picked) = choose(ui, "mode", &labels[m], &labels) {
                self.profile.mode = labels.iter().position(|l| *l == picked).unwrap_or(0);
            }
            title(ui, "Mode name");
            if let Some(name) = text(ui, "mode name", &modes[m].name) {
                if modes.iter().any(|m| m.name == name) {
                    self.message = Some(format!("{name:?} is taken."));
                } else {
                    self.rename_mode(&modes[m].name, &name);
                }
            }
        });
        ui.horizontal(|ui| {
            if ui.button("Add mode").clicked() {
                let taken: Vec<String> = modes.iter().map(|m| m.name.clone()).collect();
                let name = super::place::unused_name(&format!("mode {}", modes.len() + 1), &taken);
                if let Some((profile, ..)) = self.current_mode() {
                    self.document.edit_profile(&profile, None, |doc, base| {
                        edit::duplicate_mode(doc, base, m, &name);
                    });
                }
                self.profile.mode = modes.len();
            }
            if ui
                .add_enabled(modes.len() > 1, danger("Delete mode"))
                .clicked()
            {
                self.delete_mode(m, &modes[m].name);
            }
        });
    }

    /// Changes the mode's name here and in the fixtures that ask for it.
    fn rename_mode(&mut self, old: &str, new: &str) {
        let Some((name, _, mode)) = self.current_mode() else {
            return;
        };
        self.document
            .edit_mode_of(&name, old, Some(new), |doc, base| {
                let path = [base, &[At::Key("modes"), At::Nth(mode)]].concat();
                edit::set(doc, &path, "name", new);
            });
    }

    /// Fixtures that asked for the mode go back to the profile's first one.
    fn delete_mode(&mut self, mode: usize, old: &str) {
        if let Some((name, ..)) = self.current_mode() {
            self.document.edit_mode_of(&name, old, None, |doc, base| {
                edit::remove(doc, base, "modes", mode);
            });
            self.profile.mode = 0;
        }
    }

    fn output_rows(&mut self, ui: &mut Ui, mode: &Mode) {
        stack(ui, "channels", |ui| {
            title(ui, "Resolution");
            let options = ["8 bit", "16 bit"].map(str::to_owned);
            let is_wide = mode.bit_depth == BitDepth::Sixteen;
            let current = &options[is_wide as usize];
            if let Some(depth) = choose(ui, "bit depth", current, &options) {
                let bits = if depth == options[1] { 16 } else { 8 };
                self.edit_mode(None, |doc, m| edit::set(doc, m, "bit_depth", bits));
            }

            title(ui, "Dimming curve");
            let options = ["Linear", "Video (sRGB)", "Gamma"].map(str::to_owned);
            let current = match mode.response {
                Curve::Linear => 0,
                Curve::Srgb => 1,
                Curve::Gamma(_) => 2,
            };
            if let Some(curve) = choose(ui, "curve", &options[current], &options) {
                let value = match options.iter().position(|o| *o == curve) {
                    Some(0) => "linear".into(),
                    Some(1) => "srgb".into(),
                    _ => edit::inline([("gamma", edit::number(2.2))]),
                };
                self.edit_mode(None, |doc, m| edit::set(doc, m, "response", value));
            }
            if let Curve::Gamma(mut gamma) = mode.response {
                title(ui, "Gamma");
                if let Some(r) = drag(ui, &mut gamma, 0.01, "") {
                    let value = edit::inline([("gamma", edit::number(gamma.max(0.1)))]);
                    self.edit_mode(Some(r.id), |doc, m| edit::set(doc, m, "response", value));
                }
            }
        });
    }

    /// Every channel in order, like the table in a fixture's manual.
    fn channel_rows(&mut self, ui: &mut Ui, mode: &Mode) {
        let pixels = mode.layout.count() as usize;
        let width = mode.pixel_channels();
        let first = mode.before.len() + 1;
        let after = first + pixels * width;
        ui.label(bold(format!("Channels: {}", after - 1 + mode.after.len())));
        ui.add_space(4.0);
        self.fixed_rows(ui, mode, true, 1);
        self.add_menu(ui, "before", "Add channel before");
        ui.add_space(4.0);
        egui::Frame::new()
            .fill(Color32::from_gray(38))
            .corner_radius(4)
            .inner_margin(6)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                self.component_rows(ui, mode, first, pixels);
            });
        ui.add_space(4.0);
        self.fixed_rows(ui, mode, false, after);
        self.add_menu(ui, "after", "Add channel after");
    }

    /// The channels of the first pixel, which the others repeat.
    fn component_rows(&mut self, ui: &mut Ui, mode: &Mode, first: usize, pixels: usize) {
        let each = match mode.bit_depth {
            BitDepth::Eight => 1,
            BitDepth::Sixteen => 2,
        };
        let width = mode.pixel_channels();
        ui.horizontal(|ui| {
            ui.label(bold(match pixels {
                1 => "1 pixel".to_owned(),
                n => format!("{n} pixels × {width}"),
            }));
            ui.menu_button("Order", |ui| {
                for (name, keys) in ORDERS {
                    let named = |key: &&str| COMPONENTS.iter().find(|(_, k, _)| k == key);
                    let kinds = keys.iter().filter_map(named).map(|(c, ..)| light(*c));
                    if item(name).colors(kinds.collect()).show(ui) {
                        let keys: toml_edit::Array = keys.iter().copied().collect();
                        self.edit_mode(None, |doc, m| edit::set(doc, m, "components", keys));
                    }
                }
            });
        });
        for (i, component) in mode.components.iter().enumerate() {
            ui.horizontal(|ui| {
                channel_number(ui, &span(first + i * each, each));
                swatch(ui, light(*component));
                ui.menu_button(component_name(*component), |ui| {
                    self.component_menu(ui, mode, i);
                });
            });
        }
        ui.horizontal(|ui| {
            channel_number(ui, "");
            ui.menu_button("Add colour", |ui| {
                for (component, key, name) in COMPONENTS {
                    if component_item(component, name).show(ui) {
                        self.edit_mode(None, |doc, m| edit::push(doc, m, "components", key));
                    }
                }
            });
        });
        if pixels > 1 && width > 0 {
            ui.horizontal(|ui| {
                channel_number(ui, &span(first + width, (pixels - 1) * width));
                ui.label(match pixels {
                    2 => "Pixel 2".to_owned(),
                    n => format!("Pixels 2-{n}"),
                });
            });
        }
    }

    fn fixed_rows(&mut self, ui: &mut Ui, mode: &Mode, is_before: bool, first: usize) {
        let (key, channels) = match is_before {
            true => ("before", &mode.before),
            false => ("after", &mode.after),
        };
        for (i, channel) in channels.iter().enumerate() {
            ui.push_id((key, i), |ui| {
                ui.horizontal(|ui| {
                    let text = RichText::new((first + i).to_string()).monospace();
                    let size = [40.0, ui.spacing().interact_size.y];
                    let button = ui
                        .add_sized(size, egui::Button::new(text))
                        .on_hover_text("Add, move, delete");
                    set_label(ui, button.id);
                    let clicked = button.clicked() || button.secondary_clicked();
                    Popup::menu(&button)
                        .open_memory(clicked.then_some(SetOpenCommand::Toggle))
                        .show(|ui| self.fixed_menu(ui, mode, is_before, i));

                    let mut new = channel.clone();
                    let widget = number(&mut new.value, "");
                    let r = ui.add_sized([44.0, size[1]], widget);
                    let r = labelled(ui, r);
                    if r.changed() {
                        self.set_fixed(Some(r.id), key, i, &new);
                    }
                    let room = ui.available_width() - 12.0;
                    let hint = "Name";
                    let named = ui.scope(|ui| field(ui, "name", &channel.name, room, hint));
                    // Long ones don't fit.
                    if !channel.name.is_empty() {
                        named.response.on_hover_text(&channel.name);
                    }
                    if let Some(name) = named.inner {
                        new.name = name;
                        self.set_fixed(None, key, i, &new);
                    }
                });
            });
        }
    }

    fn set_fixed(&mut self, control: Option<Id>, key: &str, i: usize, channel: &FixedChannel) {
        self.edit_mode(control, |doc, m| {
            edit::replace(doc, m, key, i, fixed_value(channel));
        });
    }

    fn fixed_menu(&mut self, ui: &mut Ui, mode: &Mode, is_before: bool, i: usize) {
        let (key, other, channels) = match is_before {
            true => ("before", "after", &mode.before),
            false => ("after", "before", &mode.after),
        };
        let value = fixed_value(&channels[i]);
        let is_last = i + 1 == channels.len();
        let take_out = |doc: &mut DocumentMut, m: &[At]| match channels.len() {
            1 => edit::unset(doc, m, key),
            _ => edit::remove(doc, m, key, i),
        };
        if item("Add above").show(ui) {
            self.edit_mode(None, |doc, m| edit::insert(doc, m, key, i, 0));
        }
        if item("Add below").letter('b').show(ui) {
            self.edit_mode(None, |doc, m| edit::insert(doc, m, key, i + 1, 0));
        }
        ui.separator();
        // Past the pixels, it goes to the other list.
        if (i > 0 || !is_before) && item("Move up").letter('u').show(ui) {
            self.edit_mode(None, |doc, m| match i {
                0 => {
                    take_out(doc, m);
                    edit::push(doc, m, other, value.clone());
                }
                _ => edit::swap(doc, m, key, i, i - 1),
            });
        }
        if (!is_last || is_before) && item("Move down").letter('d').show(ui) {
            self.edit_mode(None, |doc, m| match is_last {
                true => {
                    take_out(doc, m);
                    edit::insert(doc, m, other, 0, value.clone());
                }
                false => edit::swap(doc, m, key, i, i + 1),
            });
        }
        ui.separator();
        if delete_item().show(ui) {
            self.edit_mode(None, take_out);
        }
    }

    fn add_menu(&mut self, ui: &mut Ui, key: &str, text: &str) {
        const KINDS: [(&str, &str, u8); 3] = [
            ("Dimmer, at full", "Dimmer", 255),
            ("Strobe, off", "Strobe", 0),
            ("Something else, at 0", "", 0),
        ];
        ui.menu_button(text, |ui| {
            for (label, name, value) in KINDS {
                if item(label).show(ui) {
                    let name = name.to_owned();
                    let value = fixed_value(&FixedChannel { name, value });
                    self.edit_mode(None, |doc, m| edit::push(doc, m, key, value));
                }
            }
        });
    }

    fn component_menu(&mut self, ui: &mut Ui, mode: &Mode, i: usize) {
        for (component, key, name) in COMPONENTS {
            let is_on = mode.components[i] == component;
            if component_item(component, name).on(is_on).show(ui) {
                self.edit_mode(None, |doc, m| edit::replace(doc, m, "components", i, key));
            }
        }
        ui.separator();
        if i > 0 && item("Move earlier").show(ui) {
            self.edit_mode(None, |doc, m| edit::swap(doc, m, "components", i, i - 1));
        }
        if i + 1 < mode.components.len() && item("Move later").letter('t').show(ui) {
            self.edit_mode(None, |doc, m| edit::swap(doc, m, "components", i, i + 1));
        }
        if mode.components.len() > 1 && delete_item().show(ui) {
            self.edit_mode(None, |doc, m| edit::remove(doc, m, "components", i));
        }
    }

    fn layout_rows(&mut self, ui: &mut Ui, layout: &Layout) {
        ui.label(bold("Pixels"));
        stack(ui, "layout", |ui| {
            title(ui, "Layout");
            let options = ["Line", "Matrix", "Ring", "Points"].map(str::to_owned);
            if let Some(to) = choose(ui, "layout", kind(layout), &options) {
                self.convert_layout(layout, &to);
            }
            match layout {
                Layout::Line {
                    count: n,
                    pitch,
                    pixel_size,
                } => {
                    let (mut n, mut pitch) = (*n, *pitch);
                    title(ui, "Count");
                    let r = count(ui, &mut n, 1..=10_000);
                    self.set_layout(r, "count", i64::from(n).into());
                    title(ui, "Spacing");
                    let r = drag(ui, &mut pitch, 0.1, " mm");
                    self.set_layout(r, "pitch", edit::number(pitch.max(0.1)));
                    self.size_row(ui, layout, pixel_size.is_some());
                }
                Layout::Matrix {
                    columns,
                    rows,
                    pitch,
                    pixel_size,
                    start,
                    direction,
                    serpentine,
                } => {
                    let (mut columns, mut rows, mut pitch) = (*columns, *rows, *pitch);
                    title(ui, "Columns");
                    let r = count(ui, &mut columns, 1..=1000);
                    self.set_layout(r, "columns", i64::from(columns).into());
                    title(ui, "Rows");
                    let r = count(ui, &mut rows, 1..=1000);
                    self.set_layout(r, "rows", i64::from(rows).into());
                    title(ui, "Spacing");
                    let r = row(ui, &mut pitch, &ACROSS, 0.1, " mm", None);
                    let pitch = pitch.map(|v| v.max(0.1));
                    self.set_layout(r.map(|(r, _)| r), "pitch", edit::numbers(&pitch));
                    self.size_row(ui, layout, pixel_size.is_some());
                    self.matrix_wiring_rows(ui, *start, *direction, *serpentine);
                }
                Layout::Ring {
                    count: n,
                    diameter,
                    start,
                    clockwise,
                    ..
                } => {
                    let (mut n, mut diameter, mut start) = (*n, *diameter, *start);
                    let mut clockwise = *clockwise;
                    title(ui, "Count");
                    let r = count(ui, &mut n, 1..=10_000);
                    self.set_layout(r, "count", i64::from(n).into());
                    title(ui, "Diameter");
                    let r = drag(ui, &mut diameter, 0.5, " mm");
                    self.set_layout(r, "diameter", edit::number(diameter.max(0.1)));
                    self.size_row(ui, layout, false);
                    title(ui, "First pixel");
                    let r = drag(ui, &mut start, 0.5, "°");
                    self.set_layout(r, "start", edit::number(start));
                    ui.add_space(4.0);
                    let r = ui.checkbox(&mut clockwise, "Clockwise");
                    self.set_layout(r.changed().then_some(r), "clockwise", clockwise.into());
                }
                Layout::Points { points, .. } => {
                    self.size_row(ui, layout, false);
                    self.point_rows(ui, points);
                }
            }
        });
    }

    /// Changes the kind of layout, keeping the pixels much as they were.
    pub(super) fn convert_layout(&mut self, layout: &Layout, to: &str) {
        if to == "Points" && layout.count() > MAX_POINTS {
            self.message = Some(format!(
                "{} pixels are too many for Points, which take up to {MAX_POINTS}.",
                layout.count()
            ));
            return;
        }
        let value = convert(layout, to);
        self.edit_mode(None, |doc, m| edit::set(doc, m, "layout", value));
    }

    fn size_row(&mut self, ui: &mut Ui, layout: &Layout, can_fill: bool) {
        title(ui, "Pixel size").on_hover_text("The area it averages");
        let now = layout.pixel_size().to_array();
        let mut size = now;
        let lock = Some(&mut self.profile.keep_shape);
        if let Some((r, side)) = row(ui, &mut size, &SIDES, 0.1, " mm", lock) {
            let before = self.sizes_before(r.id, vec![now])[0];
            let size = resized(before, side, size[side], 0.1, self.profile.keep_shape);
            self.set_layout(Some(r), "pixel_size", edit::numbers(&size));
        }
        if can_fill
            && ui
                .button("Fill")
                .on_hover_text("No gaps between pixels")
                .clicked()
        {
            self.edit_layout(None, |doc, layout| edit::unset(doc, layout, "pixel_size"));
        }
    }

    fn matrix_wiring_rows(&mut self, ui: &mut Ui, start: Corner, runs: Runs, mut zigzag: bool) {
        const CORNERS: [(Corner, &str, &str); 4] = [
            (Corner::TopLeft, "Top left", "top-left"),
            (Corner::TopRight, "Top right", "top-right"),
            (Corner::BottomLeft, "Bottom left", "bottom-left"),
            (Corner::BottomRight, "Bottom right", "bottom-right"),
        ];
        title(ui, "First pixel");
        let options = CORNERS.map(|(_, name, _)| name.to_owned());
        let current = CORNERS.iter().position(|(c, ..)| *c == start).unwrap_or(0);
        if let Some(picked) = choose(ui, "corner", &options[current], &options)
            && let Some((_, _, key)) = CORNERS.iter().find(|(_, name, _)| *name == picked)
        {
            self.edit_layout(None, |doc, layout| edit::set(doc, layout, "start", *key));
        }
        title(ui, "Data direction");
        let options = ["Rows", "Columns"].map(str::to_owned);
        let current = &options[(runs == Runs::Columns) as usize];
        if let Some(runs) = choose(ui, "runs", current, &options) {
            self.edit_layout(None, |doc, layout| {
                edit::set(doc, layout, "direction", runs.to_lowercase())
            });
        }
        ui.add_space(4.0);
        let r = ui.checkbox(&mut zigzag, "Back and forth");
        self.set_layout(r.changed().then_some(r), "serpentine", zigzag.into());
    }

    fn point_rows(&mut self, ui: &mut Ui, points: &[Point]) {
        title(ui, "Count");
        ui.horizontal(|ui| {
            ui.label(points.len().to_string());
            if ui.button("Add pixel").clicked() {
                // Carries on in the direction of the last two.
                let at = match points {
                    [.., a, b] => Vec2::from(b.at) * 2.0 - Vec2::from(a.at),
                    [a] => Vec2::from(a.at) + Vec2::new(10.0, 0.0),
                    [] => Vec2::ZERO,
                };
                let last = points.last().copied().unwrap_or([0.0; 2].into());
                let at = at.to_array();
                self.add_point(points.len(), &Point { at, ..last });
            }
        });
        let Some((i, usual, mut point)) = self.selected_point() else {
            return;
        };
        title(ui, &format!("Pixel {}", i + 1));
        if let Some((r, _)) = row(ui, &mut point.at, &ACROSS, 0.1, " mm", None) {
            self.set_point(Some(r.id), i, &point);
        }
        title(ui, "Size");
        let now = point.size.unwrap_or(usual);
        let mut size = now;
        let lock = Some(&mut self.profile.keep_shape);
        if let Some((r, side)) = row(ui, &mut size, &SIDES, 0.1, " mm", lock) {
            let before = self.sizes_before(r.id, vec![now])[0];
            let size = resized(before, side, size[side], 0.1, self.profile.keep_shape);
            point.size = Some(size);
            self.set_point(Some(r.id), i, &point);
        }
        if point.size.is_some()
            && ui
                .button("Reset size")
                .on_hover_text("Same as the others")
                .clicked()
        {
            point.size = None;
            self.set_point(None, i, &point);
        }
        title(ui, "Rotation");
        if let Some(r) = drag(ui, &mut point.rotation, 0.5, "°") {
            self.set_point(Some(r.id), i, &point);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let mut swap = |ui: &mut Ui, name: &str, other: Option<usize>| {
                let button = ui.add_enabled(other.is_some(), egui::Button::new(name));
                if let Some(other) = other
                    && button.clicked()
                {
                    self.edit_layout(None, |doc, layout| {
                        edit::swap(doc, layout, "points", i, other);
                    });
                    self.profile.point = Some(other);
                }
            };
            swap(ui, "Earlier", i.checked_sub(1));
            swap(ui, "Later", Some(i + 1).filter(|n| *n < points.len()));
            if ui.add_enabled(points.len() > 1, danger("Delete")).clicked() {
                self.delete_point();
            }
        });
    }
}

/// The numbers of some channels, in a column.
fn channel_number(ui: &mut Ui, text: &str) {
    let size = [NUMBERS, ui.spacing().interact_size.y];
    ui.add_sized(size, egui::Label::new(RichText::new(text).monospace()));
}

//! The front view of the rig: drawing it, and moving things about in it.

use std::{collections::HashMap, sync::Arc, time::Instant};

use craptrix_core::patch::PlacedFixture;
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontId, Id, Key, Mesh, Modifiers, Painter, PointerButton,
    Pos2, Rect, Response, Sense, Shape, Stroke, StrokeKind, Ui, epaint::Vertex, pos2, vec2,
};
use glam::{Vec2, Vec3};

use super::{
    Editor, Selection, Workspace,
    fields::{add_labelled, blank, label, number},
    groups::Draft,
    place::{Pose, Target, is_inside, tidy_degrees},
    rig::{Action, zone_name},
    transform::{Edges, Outline, Resize, Selected, Spin, bounds},
};
use crate::engine::lock;

pub const BACKGROUND: Color32 = Color32::from_gray(16);
const UNLIT: Color32 = Color32::from_gray(45);
pub const ACCENT: Color32 = Color32::from_rgb(90, 170, 255);
/// Where to find plain white in the font texture, for shapes without one.
pub const WHITE: Pos2 = egui::epaint::WHITE_UV;
/// Points per metre.
const SCALES: std::ops::RangeInclusive<f32> = 1.0..=100_000.0;
/// How close, in points, still counts as a hit.
const REACH: f32 = 4.0;
const ROTATION_STEP: f32 = 5.0;
pub const ZOOM_STEP: f32 = 1.4;
/// Right, up and the origin, in the colours that Blender has for them.
const AXIS_RIGHT: Color32 = Color32::from_rgb(200, 65, 80);
const AXIS_UP: Color32 = Color32::from_rgb(65, 125, 210);
const ORIGIN: Color32 = Color32::from_rgb(255, 160, 50);

pub struct Canvas {
    /// The world position in the middle of the view, in metres.
    center: Vec2,
    /// Points per metre.
    scale: f32,
    /// Fit everything in view on the next frame.
    fit: bool,
    pub drag: Drag,
    /// Whether everything is in view because of that, and not moved since.
    fitted: bool,
    /// Where on screen it was last drawn.
    area: Rect,
    /// How large the window was then.
    window: egui::Vec2,
    /// Frames left in which panels may still be adapting to a new window size.
    settling: u8,
    /// The size and scale that a resized window zooms in or out from.
    zoomed_at: (egui::Vec2, f32),
    snap: bool,
    /// In metres.
    pub step: f32,
    /// Whether this shows a profile, which is measured in millimetres.
    is_profile: bool,
    /// How brightly to show the video behind the fixtures.
    pub(super) video: f32,
    /// Where in the world the menu was opened.
    menu_at: Vec2,
}

#[derive(Default)]
pub enum Drag {
    #[default]
    None,
    Pan,
    Select {
        from: Vec2,
        /// What was selected already, when adding to it.
        base: Selection,
    },
    Move {
        from: Vec2,
        targets: Vec<(Target, Pose)>,
    },
    Resize(Resize),
    Spin(Spin),
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            center: Vec2::ZERO,
            scale: 50.0,
            fit: true,
            drag: Drag::None,
            fitted: false,
            area: Rect::ZERO,
            window: egui::Vec2::ZERO,
            settling: 0,
            zoomed_at: (egui::Vec2::ZERO, 50.0),
            snap: true,
            step: 0.1,
            is_profile: false,
            video: 0.35,
            menu_at: Vec2::ZERO,
        }
    }
}

/// Converts between the world and the screen.
#[derive(Clone, Copy)]
pub struct View {
    middle: Pos2,
    center: Vec2,
    pub scale: f32,
}

impl View {
    pub fn to_screen(self, p: Vec2) -> Pos2 {
        let d = (p - self.center) * self.scale;
        self.middle + vec2(d.x, -d.y)
    }

    pub fn to_world(self, p: Pos2) -> Vec2 {
        let d = (p - self.middle) / self.scale;
        self.center + Vec2::new(d.x, -d.y)
    }

    fn corners(self, corners: [Vec3; 4]) -> [Pos2; 4] {
        corners.map(|c| self.to_screen(front(c)))
    }
}

/// The front view leaves out depth.
fn front(p: Vec3) -> Vec2 {
    Vec2::new(p.x, p.z)
}

/// Whether `p` is in a parallelogram, or within `reach` of it.
pub fn hits(corners: [Pos2; 4], p: Pos2, reach: f32) -> bool {
    let along = |side: egui::Vec2| {
        let length = side.length().max(1e-3);
        let distance = (p - corners[0]).dot(side / length);
        (-reach..=length + reach).contains(&distance)
    };
    along(corners[1] - corners[0]) && along(corners[3] - corners[0])
}

impl Canvas {
    pub fn for_profiles() -> Self {
        Self {
            step: 0.001,
            is_profile: true,
            ..Default::default()
        }
    }

    /// Fits `points` in view if that is due, deals with panning and zooming,
    /// and returns the view that results.
    pub fn begin(
        &mut self,
        ui: &Ui,
        response: &Response,
        points: impl Iterator<Item = Vec2>,
    ) -> View {
        self.move_to(response.rect, ui.ctx().content_rect().size());
        if std::mem::take(&mut self.fit) {
            self.fit_to(response.rect, points);
            self.fitted = true;
            self.zoomed_at = (response.rect.size(), self.scale);
        }
        let before = (self.center, self.scale);
        self.navigate(ui, response);
        if before != (self.center, self.scale) {
            self.fitted = false;
            self.zoomed_at = (response.rect.size(), self.scale);
        }
        self.view(response.rect)
    }

    /// For when there is nothing to drag but the view.
    pub fn pan_with_any_button(&mut self, response: &Response) {
        if response.drag_started() {
            self.drag = Drag::Pan;
        }
        if response.drag_stopped() {
            self.drag = Drag::None;
        }
    }

    /// Rounds to whole steps, if snapping is on. `invert` turns it around.
    pub fn snapped(&self, at: Vec2, invert: bool) -> Vec2 {
        if self.snap != invert {
            (at / self.step).round() * self.step
        } else {
            at
        }
    }

    pub fn fit(&mut self) {
        self.fit = true;
    }

    /// Shows everything again if it has grown out of view. What was out of
    /// view already is left there, as somebody zoomed in on the rest.
    pub fn follow(&mut self, area: Rect, before: (Vec2, Vec2), now: (Vec2, Vec2)) {
        let view = self.view(area);
        // Left, bottom, right and top. Up is down on screen.
        let sides = |(min, max): (Vec2, Vec2)| {
            let (min, max) = (view.to_screen(min), view.to_screen(max));
            [
                min.x >= area.left(),
                min.y <= area.bottom(),
                max.x <= area.right(),
                max.y >= area.top(),
            ]
        };
        let was_in = sides(before).into_iter();
        self.fit |= was_in.zip(sides(now)).any(|(was, is)| was && !is);
    }

    /// For when there is suddenly more or less room.
    pub fn keep_fitted(&mut self) {
        self.fit |= self.fitted;
    }

    pub fn zoom(&mut self, by: f32) {
        self.scale = (self.scale * by).clamp(*SCALES.start(), *SCALES.end());
        self.fitted = false;
        self.zoomed_at = (self.area.size(), self.scale);
    }

    /// Fills the view with `points`, within reason.
    pub fn zoom_to(&mut self, points: &[Vec2]) {
        let least = if self.is_profile { 0.01 } else { 0.5 };
        let around = |p: &Vec2| [*p - least, *p + least];
        self.fit_to(self.area, points.iter().flat_map(around));
        self.fitted = false;
        self.zoomed_at = (self.area.size(), self.scale);
    }

    /// Buttons in the corner to zoom with, and how long a metre is. `selected`
    /// is what there is to zoom in on.
    pub fn controls(&mut self, ui: &mut Ui, painter: &Painter, selected: &[Vec2]) {
        let rect = painter.clip_rect().intersect(self.area);
        let corner = rect.right_bottom() - vec2(8.0, 8.0);
        let row = Rect::from_min_max(corner - vec2(210.0, 24.0), corner);
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(row).layout(layout));
        if ui.button("+").on_hover_text("+").clicked() {
            self.zoom(ZOOM_STEP);
        }
        if ui.button("−").on_hover_text("-").clicked() {
            self.zoom(1.0 / ZOOM_STEP);
        }
        let fit = ui.button("Fit").on_hover_text("F");
        if fit.clicked() {
            self.fit = true;
        }
        if !selected.is_empty()
            && ui
                .button("Zoom to selection")
                .on_hover_text("Shift+F")
                .clicked()
        {
            self.zoom_to(selected);
        }

        let end = pos2(ui.min_rect().left() - 12.0, corner.y - 7.0);
        let lengths = [0.001, 0.002, 0.005, 0.01, 0.02, 0.05, 0.1, 0.2, 0.5];
        let lengths = lengths.into_iter().chain([1.0, 2.0, 5.0, 10.0, 20.0, 50.0]);
        let Some(length) = lengths.into_iter().find(|l| l * self.scale >= 50.0) else {
            return;
        };
        let start = end - vec2(length * self.scale, 0.0);
        let stroke = Stroke::new(1.0, Color32::from_gray(170));
        let tick = vec2(0.0, 4.0);
        painter.line_segment([start, end], stroke);
        painter.line_segment([start - tick, start + tick], stroke);
        painter.line_segment([end - tick, end + tick], stroke);
        let text = if self.is_profile {
            format!("{} mm", (length * 1000.0).round())
        } else {
            format!("{length} m")
        };
        let font = FontId::proportional(11.0);
        let middle = start.lerp(end, 0.5) - vec2(0.0, 3.0);
        painter.text(middle, Align2::CENTER_BOTTOM, text, font, stroke.color);
    }

    /// Says something next to the pointer.
    pub fn note(&self, painter: &Painter, pointer: Pos2, text: &str) {
        let font = FontId::proportional(13.0);
        let galley = painter.layout_no_wrap(text.to_owned(), font, Color32::WHITE);
        let area = Rect::from_min_size(pointer + vec2(16.0, 14.0), galley.size());
        painter.rect_filled(area.expand2(vec2(5.0, 3.0)), 3.0, BACKGROUND);
        painter.galley(area.min, galley, Color32::WHITE);
    }

    /// Marks where everything is measured from.
    pub fn origin(&self, painter: &Painter, view: View) {
        let at = view.to_screen(Vec2::ZERO);
        painter.circle_stroke(at, 5.0, Stroke::new(1.5, ORIGIN));
        painter.circle_filled(at, 1.5, ORIGIN);
    }

    pub fn toolbar(&mut self, ui: &mut Ui) {
        ui.checkbox(&mut self.snap, "Snap")
            .on_hover_text("Cmd-drag does the opposite");
        label(ui, "to");
        if self.is_profile {
            let mut step = self.step * 1000.0;
            let field = number(&mut step, " mm").range(0.1..=100.0).speed(0.1);
            if add_labelled(ui, field).changed() {
                self.step = step / 1000.0;
            }
            return;
        }
        let field = number(&mut self.step, " m").range(0.01..=5.0).speed(0.01);
        add_labelled(ui, field);
    }

    /// For the right end of a bar, where the last one goes first.
    pub fn picture_slider(&mut self, ui: &mut Ui) {
        let slider = ui.scope(|ui| {
            ui.spacing_mut().slider_width = 70.0;
            ui.add(egui::Slider::new(&mut self.video, 0.0..=1.0).show_value(false))
        });
        let name = ui.label("Picture");
        let _ = slider.inner.labelled_by(name.id);
        name.on_hover_text("Brightness of the video behind the fixtures");
    }

    fn view(&self, rect: Rect) -> View {
        View {
            middle: rect.center(),
            center: self.center,
            scale: self.scale,
        }
    }

    /// Adapts to a new place on screen. When the window resizes, the middle of
    /// the view stays in the middle and zooms along. When only the panels
    /// around us do, things stay where they are, or they would slip out from
    /// under the pointer.
    fn move_to(&mut self, area: Rect, window: egui::Vec2) {
        if self.window != window {
            self.window = window;
            self.settling = 3;
        }
        let resized = self.settling > 0;
        self.settling = self.settling.saturating_sub(1);
        let before = std::mem::replace(&mut self.area, area);
        if before == area || before == Rect::ZERO {
            return;
        }
        if !resized {
            let moved = area.center() - before.center();
            self.center += Vec2::new(moved.x, -moved.y) / self.scale;
            self.zoomed_at = (area.size(), self.scale);
        } else if self.fitted {
            self.fit = true;
        } else {
            // From where it started and not from the last frame, so that
            // sizing the window back again also gets the old view back.
            let (size, scale) = self.zoomed_at;
            let grown = area.size().max(egui::Vec2::splat(1.0)) / size.max(egui::Vec2::splat(1.0));
            self.scale = (scale * grown.min_elem()).clamp(*SCALES.start(), *SCALES.end());
        }
    }

    fn fit_to(&mut self, rect: Rect, points: impl Iterator<Item = Vec2>) {
        let points = points.filter(|p| p.is_finite());
        let Some((min, max)) = points.fold(None, |bounds: Option<(Vec2, Vec2)>, p| {
            let (min, max) = bounds.unwrap_or((p, p));
            Some((min.min(p), max.max(p)))
        }) else {
            return;
        };
        let space = Vec2::new(rect.width() - 48.0, rect.height() - 48.0).max(Vec2::ONE);
        self.center = (min + max) * 0.5;
        self.scale = (space / (max - min).max(Vec2::splat(0.001)))
            .min_element()
            .clamp(*SCALES.start(), *SCALES.end());
    }

    fn navigate(&mut self, ui: &Ui, response: &Response) {
        if response.hovered() {
            let (scroll, zoom, pointer) = ui.input(|i| {
                (
                    i.smooth_scroll_delta(),
                    i.zoom_delta(),
                    i.pointer.hover_pos(),
                )
            });
            if zoom != 1.0
                && let Some(pointer) = pointer
            {
                // Whatever is under the pointer stays there.
                let before = self.view(response.rect).to_world(pointer);
                self.scale = (self.scale * zoom).clamp(*SCALES.start(), *SCALES.end());
                let after = self.view(response.rect).to_world(pointer);
                self.center += before - after;
            } else {
                self.center += Vec2::new(-scroll.x, scroll.y) / self.scale;
            }
        }
        if matches!(self.drag, Drag::Pan) {
            let moved = response.drag_delta();
            self.center += Vec2::new(-moved.x, moved.y) / self.scale;
            ui.set_cursor_icon(CursorIcon::Grabbing);
        }
    }

    pub fn grid(&self, painter: &Painter, view: View, rect: Rect) {
        // The smallest round spacing that isn't too dense.
        let spacing = [0.001, 0.005, 0.01, 0.05, 0.1, 0.5, 1.0, 5.0, 10.0, 50.0]
            .into_iter()
            .find(|s| s * view.scale >= 24.0)
            .unwrap_or(100.0);
        let from = view.to_world(rect.left_bottom());
        let to = view.to_world(rect.right_top());
        let lines = |a: f32, b: f32| (a / spacing).ceil() as i32..=(b / spacing).floor() as i32;
        let stroke = |i: i32, axis: Color32| match i {
            0 => Stroke::new(1.0, axis),
            _ => Stroke::new(1.0, Color32::from_white_alpha(9)),
        };
        // Numbers along the edges, where there is room for them.
        let every = [1, 2, 5, 10, 20]
            .into_iter()
            .find(|n| *n as f32 * spacing * view.scale >= 55.0)
            .unwrap_or(50);
        let number = |at: Pos2, align: Align2, i: i32| {
            let unit = if self.is_profile { 1000.0 } else { 1.0 };
            let value = (i as f32 * spacing * unit * 1000.0).round() / 1000.0;
            let font = FontId::proportional(10.0);
            painter.text(at, align, value, font, Color32::from_gray(120));
        };
        for i in lines(from.x, to.x) {
            let x = view.to_screen(Vec2::new(i as f32 * spacing, 0.0)).x;
            painter.vline(x, rect.y_range(), stroke(i, AXIS_UP.gamma_multiply(0.7)));
            if i % every == 0 {
                number(pos2(x + 3.0, rect.top() + 3.0), Align2::LEFT_TOP, i);
            }
        }
        for i in lines(from.y, to.y) {
            let y = view.to_screen(Vec2::new(0.0, i as f32 * spacing)).y;
            painter.hline(rect.x_range(), y, stroke(i, AXIS_RIGHT));
            if i % every == 0 && y > rect.top() + 20.0 {
                number(pos2(rect.left() + 3.0, y - 1.0), Align2::LEFT_BOTTOM, i);
            }
        }
    }
}

pub fn quad(mesh: &mut Mesh, corners: [Pos2; 4], uvs: [Pos2; 4], color: Color32) {
    let first = mesh.vertices.len() as u32;
    mesh.vertices
        .extend(corners.iter().zip(uvs).map(|(pos, uv)| Vertex {
            pos: *pos,
            uv,
            color,
        }));
    mesh.add_triangle(first, first + 1, first + 2);
    mesh.add_triangle(first, first + 2, first + 3);
}

pub fn outline(painter: &Painter, corners: [Pos2; 4], stroke: Stroke) {
    painter.add(Shape::closed_line(corners.to_vec(), stroke));
}

fn to_color([r, g, b, _]: [f32; 4]) -> Color32 {
    let encode =
        |v: f32| (craptrix_core::image::linear_to_srgb(v.clamp(0.0, 1.0)) * 255.0).round() as u8;
    Color32::from_rgb(encode(r), encode(g), encode(b))
}

/// How to draw the fixtures.
#[derive(Clone, Copy, PartialEq)]
enum Look {
    Sampled,
    /// Out of the way of the video.
    Faint,
    /// With whatever makes them darker on the way out.
    Sent,
}

impl Editor {
    /// Everything there is to fit in view.
    fn outer_points(&self) -> Vec<Vec2> {
        let build = &self.document.build;
        let fixtures = build.fixtures.iter().flat_map(|f| f.corners).map(front);
        let zones = (0..build.zones.len()).flat_map(|i| self.zone_corners(i));
        fixtures.chain(zones).collect()
    }

    /// The rig as it runs, to look at and nothing else.
    pub(super) fn show_live(&mut self, ui: &mut Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let points = self.outer_points();
        let view = self.live.begin(ui, &response, points.into_iter());
        self.live.pan_with_any_button(&response);
        painter.rect_filled(response.rect, 0.0, BACKGROUND);
        self.draw_zones(&painter, view, self.live.video);
        self.draw_fixtures(&painter, view, response.rect, Look::Sent);
        self.live.controls(ui, &painter, &[]);
    }

    pub(super) fn show_canvas(&mut self, ui: &mut Ui) {
        let (response, painter) = ui.allocate_painter(ui.available_size(), Sense::click_and_drag());
        let rect = response.rect;
        let points = self.outer_points();
        let view = self.canvas.begin(ui, &response, points.into_iter());
        let placing = self.placing.is_some() && self.workspace == Workspace::Stage;
        if placing {
            self.place_with(ui, &response, view);
        } else {
            self.interact(ui, &response, view);
            self.canvas_menu(&response, view);
        }

        painter.rect_filled(rect, 0.0, BACKGROUND);
        let (picture, look) = match self.workspace {
            Workspace::Video => (1.0, Look::Faint),
            _ => (self.canvas.video, Look::Sampled),
        };
        self.draw_zones(&painter, view, picture);
        self.canvas.grid(&painter, view, rect);
        self.draw_fixtures(&painter, view, rect, look);
        self.canvas.origin(&painter, view);
        self.draw_selection(&painter, view, !placing);
        self.draw_placing(ui, &painter, &response, view);
        if let (Drag::Select { from, .. }, Some(to)) =
            (&self.canvas.drag, response.interact_pointer_pos())
        {
            let area = Rect::from_two_pos(view.to_screen(*from), to);
            painter.rect(
                area,
                0.0,
                ACCENT.gamma_multiply(0.1),
                Stroke::new(1.0, ACCENT),
                StrokeKind::Middle,
            );
        }
        if let Some(pointer) = response.hover_pos() {
            self.describe(ui, &painter, view, rect, pointer);
        }
        if !placing && let Some(pointer) = response.hover_pos().or(response.interact_pointer_pos())
        {
            self.draw_turning(&painter, view, pointer);
        }
        if let Some(pointer) = response.interact_pointer_pos()
            && let Some(note) = self.drag_note()
        {
            self.canvas.note(&painter, pointer, &note);
        }
        let selected = self.selected_points();
        self.canvas.controls(ui, &painter, &selected);
        if !placing {
            self.nothing_on_canvas(ui, rect);
        }
    }

    /// What to begin with, while there is nothing to see.
    fn nothing_on_canvas(&mut self, ui: &mut Ui, rect: Rect) {
        let project = self.document.project.clone();
        if self.workspace == Workspace::Stage && project.fixtures.is_empty() {
            blank(ui, rect, "No fixtures yet", |ui| self.add_button(ui));
        } else if self.workspace == Workspace::Video && project.sources.is_empty() {
            blank(ui, rect, "No video yet", |ui| {
                self.add_source_menu(ui, "Add source");
            });
        } else if self.workspace == Workspace::Video && project.zones.is_empty() {
            blank(ui, rect, "Zones put video on the stage", |ui| {
                self.add_zone_button(ui, "Add zone");
            });
        }
    }

    fn zone_corners(&self, i: usize) -> [Vec2; 4] {
        let (_, zone) = &self.document.build.zones[i];
        let half = zone.size * 0.5;
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(|(x, y)| {
            front(
                zone.transform
                    .transform_point3(Vec3::new(x * half.x, y * half.y, 0.0)),
            )
        })
    }

    fn draw_zones(&self, painter: &Painter, view: View, picture: f32) {
        for (i, (source, zone)) in self.document.build.zones.iter().enumerate() {
            let corners = self.zone_corners(i);
            if !corners.iter().all(|c| c.is_finite()) {
                continue;
            }
            let corners = corners.map(|c| view.to_screen(c));
            if let Some((texture, _)) = self.textures.get(source) {
                let (min, max) = (zone.crop.min, zone.crop.max);
                let uvs = [
                    pos2(min.x, max.y),
                    pos2(max.x, max.y),
                    pos2(max.x, min.y),
                    pos2(min.x, min.y),
                ];
                let mut mesh = Mesh::with_texture(texture.id());
                let tint = Color32::WHITE.gamma_multiply(picture * zone.opacity);
                quad(&mut mesh, corners, uvs, tint);
                painter.add(Shape::mesh(mesh));
            }
            outline(
                painter,
                corners,
                Stroke::new(1.0, Color32::from_white_alpha(40)),
            );
            if self.workspace == Workspace::Video {
                painter.text(
                    corners[3] + vec2(6.0, 4.0),
                    egui::Align2::LEFT_TOP,
                    zone_name(&self.document.project, i),
                    egui::FontId::proportional(13.0),
                    Color32::WHITE,
                );
            }
        }
    }

    /// Takes note of the latest colours, and which pixels they are for.
    pub(super) fn keep_colors(&mut self) {
        let colors = &lock(&self.shared.frame).colors;
        let build = &self.document.build;
        if colors.len() == build.pixels.len() {
            self.lit = (build.clone(), colors.clone());
        } else if colors.len() == self.lit.1.len() {
            self.lit.1.clone_from(colors);
        }
    }

    /// The colour of every pixel, where there is one yet. Just after an edit,
    /// the engine is still on the old pixels, so fixtures keep what they had.
    pub(super) fn pixel_colors(&self) -> Vec<Option<[f32; 4]>> {
        let build = &self.document.build;
        let (old, colors) = &self.lit;
        if Arc::ptr_eq(old, build) && colors.len() == build.pixels.len() {
            return colors.iter().copied().map(Some).collect();
        }
        let ranges: HashMap<&str, _> = old
            .fixtures
            .iter()
            .map(|f| (f.name.as_str(), f.pixels.clone()))
            .collect();
        let mut new = vec![None; build.pixels.len()];
        for fixture in &build.fixtures {
            if let Some(range) = ranges.get(fixture.name.as_str())
                && range.len() == fixture.pixels.len()
            {
                for (to, from) in fixture.pixels.clone().zip(range.clone()) {
                    new[to as usize] = colors.get(from as usize).copied();
                }
            }
        }
        new
    }

    fn draw_fixtures(&self, painter: &Painter, view: View, rect: Rect, look: Look) {
        let build = &self.document.build;
        let colors = self.pixel_colors();
        let mut mesh = Mesh::default();
        let blank = [WHITE; 4];
        for fixture in &build.fixtures {
            let corners = view.corners(fixture.corners);
            if !Rect::from_points(&corners).intersects(rect) {
                continue;
            }
            let project = &self.document.project;
            let level = match look {
                Look::Sent if self.blackout => Vec3::ZERO,
                Look::Sent => {
                    let fixture = &project.fixtures[fixture.entry];
                    Vec3::from(fixture.gain) * fixture.brightness * project.brightness
                }
                _ => Vec3::ONE,
            };
            let fade = |color: Color32| match look {
                Look::Faint => color.gamma_multiply(0.25),
                _ => color,
            };
            // A backing, so that unlit fixtures can still be seen.
            quad(&mut mesh, corners, blank, fade(UNLIT));
            for i in fixture.pixels.clone() {
                let pixel = &build.pixels[i as usize];
                let center = view.to_screen(front(pixel.center));
                // Never thinner than a dot, however far out the view is, and
                // with a gap in between once there is room for one.
                let half = |v: Vec3| {
                    let v = front(v) * view.scale;
                    let v = vec2(v.x, -v.y);
                    let length = v.length().max(1e-6);
                    let gap = if length > 3.0 { 0.5 } else { 0.0 };
                    v * ((length - gap).max(0.6) / length)
                };
                let (u, v) = (half(pixel.half_u), half(pixel.half_v));
                let color = colors[i as usize].map_or(UNLIT, |[r, g, b, a]| {
                    to_color([r * level.x, g * level.y, b * level.z, a])
                });
                let corners = [
                    center - u - v,
                    center + u - v,
                    center + u + v,
                    center - u + v,
                ];
                quad(&mut mesh, corners, blank, fade(color));
            }
        }
        painter.add(Shape::mesh(mesh));
        // Dark fixtures on dark video would be invisible otherwise.
        for fixture in &build.fixtures {
            let stroke = Stroke::new(1.0, Color32::from_white_alpha(50));
            outline(painter, view.corners(fixture.corners), stroke);
        }
    }

    /// The corners of everything that is selected.
    pub(super) fn selected_points(&self) -> Vec<Vec2> {
        let targets = Target::all(&self.selection).into_iter();
        targets.flat_map(|t| self.outlines(t)).flatten().collect()
    }

    /// The selection as something to pull on and turn.
    fn selected(&self) -> Option<Selected> {
        let project = &self.document.project;
        let targets = Target::movable(&self.selection, project);
        let outlines: Vec<_> = targets.iter().flat_map(|t| self.outlines(*t)).collect();
        Selected::new(project, targets, &outlines)
    }

    /// Every upright picture, by its bottom left and top right.
    fn pictures(&self) -> Vec<(Vec2, Vec2)> {
        (0..self.document.project.zones.len())
            .map(|i| bounds(&self.zone_corners(i)))
            .filter(|(min, max)| min.is_finite() && max.is_finite())
            .collect()
    }

    /// A bent arrow in place of the pointer, where dragging turns things.
    fn draw_turning(&self, painter: &Painter, view: View, pointer: Pos2) {
        let middle = match &self.canvas.drag {
            Drag::Spin(spin) => view.to_screen(spin.pivot),
            Drag::None => match self.selected() {
                Some(selected) => {
                    let outline = Outline::new(view, selected.frame);
                    if grip_at(view, &selected, pointer).is_some() || !outline.turns_at(pointer) {
                        return;
                    }
                    view.to_screen(selected.pivot)
                }
                None => return,
            },
            _ => return,
        };
        // Bent around what it turns, however far away that is.
        let away = (pointer - middle).normalized();
        let hub = pointer - away * 9.0;
        let at = |degrees: f32| {
            let (sin, cos) = degrees.to_radians().sin_cos();
            hub + vec2(away.x * cos - away.y * sin, away.x * sin + away.y * cos) * 9.0
        };
        let arc: Vec<Pos2> = (-6..=6).map(|i| at(i as f32 * 10.0)).collect();
        for (width, color) in [(4.5, BACKGROUND), (2.0, Color32::WHITE)] {
            painter.add(Shape::line(arc.clone(), Stroke::new(width, color)));
            for side in [-1.0, 1.0] {
                let tip = at(side * 95.0);
                let base = at(side * 58.0);
                let across = (base - hub).normalized() * 4.5;
                let points = vec![tip, base + across, base - across];
                let edge = Stroke::new(width - 2.0, color);
                painter.add(Shape::convex_polygon(points, color, edge));
            }
        }
    }

    /// What to say while something is being pulled on.
    fn drag_note(&self) -> Option<String> {
        let selected = || self.selected();
        match &self.canvas.drag {
            Drag::Resize(resize) => {
                let size = selected()?.frame.half * 2.0;
                let what = if resize.selected.spreads {
                    "overall"
                } else {
                    ""
                };
                Some(
                    format!("{:.3} × {:.3} m {what}", size.x, size.y)
                        .trim_end()
                        .to_owned(),
                )
            }
            Drag::Spin(spin) => match spin.targets[..] {
                [target] => {
                    let degrees = target.world(&self.document.project).degrees;
                    Some(format!("{:.1}°", tidy_degrees(degrees)))
                }
                _ => None,
            },
            Drag::Move { targets, .. } => {
                let (target, _) = targets.first()?;
                let at = target.world(&self.document.project).at;
                Some(format!("{:.2}, {:.2} m", at.x, at.y))
            }
            _ => None,
        }
    }

    fn outlines(&self, target: Target) -> Vec<[Vec2; 4]> {
        let project = &self.document.project;
        let wanted = |f: &&PlacedFixture| match target {
            Target::Fixture(i) => f.entry == i,
            Target::Group(i) => {
                let group = project.fixtures[f.entry].group.as_deref();
                is_inside(project, group, &project.groups[i].name)
            }
            Target::Zone(_) => false,
        };
        if let Target::Zone(i) = target {
            return vec![self.zone_corners(i)];
        }
        let fixtures = self.document.build.fixtures.iter();
        fixtures
            .filter(wanted)
            .map(|f| f.corners.map(front))
            .collect()
    }

    fn draw_selection(&self, painter: &Painter, view: View, can_edit: bool) {
        if self.workspace == Workspace::Video {
            // Only to show where they are.
            for corners in Target::all(self.rig_selection())
                .into_iter()
                .flat_map(|t| self.outlines(t))
            {
                let stroke = Stroke::new(1.0, ACCENT.gamma_multiply(0.5));
                outline(painter, corners.map(|c| view.to_screen(c)), stroke);
            }
        }
        for target in Target::all(&self.selection) {
            for corners in self.outlines(target) {
                outline(
                    painter,
                    corners.map(|c| view.to_screen(c)),
                    Stroke::new(1.5, ACCENT),
                );
            }
        }
        if !can_edit {
            return;
        }
        let Some(selected) = self.selected() else {
            return;
        };
        let box_ = Outline::new(view, selected.frame);
        outline(
            painter,
            box_.corners(),
            Stroke::new(1.0, ACCENT.gamma_multiply(0.5)),
        );
        for grip in selected.grips(view) {
            let square = Rect::from_center_size(box_.at(grip), egui::Vec2::splat(7.0));
            let stroke = Stroke::new(1.0, ACCENT);
            painter.rect(square, 1.0, Color32::WHITE, stroke, StrokeKind::Middle);
        }
        // What it turns around.
        painter.circle_filled(view.to_screen(selected.pivot), 2.5, ORIGIN);
    }

    /// The pointer's position, and the fixture under it.
    fn describe(&self, ui: &Ui, painter: &Painter, view: View, rect: Rect, pointer: Pos2) {
        let at = view.to_world(pointer);
        let mut text = format!("{:.2}, {:.2} m", at.x, at.y);
        if let Some(hit) = self.hit(view, pointer) {
            text = format!("{}   {text}", hit.name);
        }
        painter.text(
            rect.left_bottom() + vec2(8.0, -6.0),
            egui::Align2::LEFT_BOTTOM,
            text,
            egui::TextStyle::Small.resolve(ui.style()),
            Color32::from_gray(170),
        );
    }

    fn hit(&self, view: View, p: Pos2) -> Option<&PlacedFixture> {
        // Later fixtures are drawn on top.
        self.document
            .build
            .fixtures
            .iter()
            .rfind(|f| hits(view.corners(f.corners), p, REACH))
    }

    /// What can be picked at a point. Everything else is locked: zones on the
    /// stage, and fixtures when working on the video.
    fn target_at(&self, view: View, p: Pos2) -> Option<Target> {
        if self.workspace == Workspace::Video {
            let zones = 0..self.document.build.zones.len();
            let is_hit = |i: &usize| hits(self.zone_corners(*i).map(|c| view.to_screen(c)), p, 0.0);
            return zones.rev().find(is_hit).map(Target::Zone);
        }
        self.hit(view, p).map(|f| Target::Fixture(f.entry))
    }

    fn interact(&mut self, ui: &Ui, response: &Response, view: View) {
        let modifiers = ui.input(|i| i.modifiers);
        let adding = modifiers.shift || modifiers.command;
        if let Some(p) = response.hover_pos()
            && matches!(self.canvas.drag, Drag::None)
            && let Some(selected) = self.selected()
        {
            let outline = Outline::new(view, selected.frame);
            if let Some(grip) = grip_at(view, &selected, p) {
                ui.set_cursor_icon(outline.cursor(grip));
            } else if outline.turns_at(p) {
                ui.set_cursor_icon(CursorIcon::None);
            }
        }
        if matches!(self.canvas.drag, Drag::Spin(_)) {
            ui.set_cursor_icon(CursorIcon::None);
        }
        if response.drag_started() {
            // Where the button went down, not where it was noticed as a drag.
            let origin = ui.input(|i| i.pointer.press_origin());
            let space = ui.input(|i| i.key_down(Key::Space));
            self.canvas.drag = match origin {
                Some(p) if response.drag_started_by(PointerButton::Primary) && !space => {
                    self.start_drag(response.id, view, p, modifiers)
                }
                _ => Drag::Pan,
            };
        }
        if let Some(pointer) = response.interact_pointer_pos()
            && response.dragged()
        {
            self.continue_drag(response.id, view, pointer, modifiers);
        }
        if response.drag_stopped() {
            self.canvas.drag = Drag::None;
        }

        let pointer = response.interact_pointer_pos();
        if response.double_clicked()
            && self.workspace == Workspace::Stage
            && let Some(hit) = pointer.and_then(|p| self.hit(view, p))
            && let Some(group) = &self.document.project.fixtures[hit.entry].group
            && let Some(i) = (self.document.project.groups.iter()).position(|g| g.name == *group)
        {
            self.selection = Selection::Group(i);
        } else if response.clicked()
            && let Some(p) = pointer
        {
            match self.target_at(view, p) {
                Some(Target::Zone(i)) => self.selection = Selection::Zone(i),
                Some(Target::Fixture(i)) if adding => self.selection.toggle_fixture(i),
                Some(Target::Fixture(i)) => self.selection = Selection::fixture(i),
                _ if adding => {}
                _ => self.selection = Selection::None,
            }
        }
    }

    /// What the right button brings up.
    fn canvas_menu(&mut self, response: &Response, view: View) {
        if response.secondary_clicked()
            && let Some(p) = response.interact_pointer_pos()
        {
            self.canvas.menu_at = view.to_world(p);
            // Already selected things stay selected together.
            let inside = |c: [Vec2; 4]| hits(c.map(|c| view.to_screen(c)), p, REACH);
            let mut selected = Target::all(&self.selection).into_iter();
            if !selected.any(|t| self.outlines(t).into_iter().any(inside)) {
                self.selection = match self.target_at(view, p) {
                    Some(Target::Fixture(i)) => Selection::fixture(i),
                    Some(Target::Zone(i)) => Selection::Zone(i),
                    _ => Selection::None,
                };
            }
        }
        let name = self.nameable();
        let mut action = None;
        response.context_menu(|ui| {
            action = self.selection_menu(ui, Some(self.canvas.menu_at), name.as_ref());
        });
        if let Some(action) = action {
            action(self);
        }
    }

    /// What can be done with the selection, wherever it is right-clicked. `at`
    /// is where on the stage things get pasted, if it was there, and `name` what
    /// can be renamed. Returns what to do about the project, for once whatever
    /// is still drawn from it is there.
    pub(super) fn selection_menu(
        &mut self,
        ui: &mut Ui,
        at: Option<Vec2>,
        name: Option<&(Selection, String)>,
    ) -> Option<Action> {
        let mut action: Option<Action> = None;
        let any = !Target::all(&self.selection).is_empty();
        let on_stage = self.workspace == Workspace::Stage;
        let ctx = ui.ctx().clone();
        let key =
            |modifiers, key| ctx.format_shortcut(&egui::KeyboardShortcut::new(modifiers, key));
        let item = |ui: &mut Ui, text: &str, keys: String, enabled: bool| {
            let new = match text {
                "Delete" => super::items::delete_item(),
                "Cut" => super::items::item(text).letter('t'),
                "Add group" => super::items::item(text).letter('g'),
                _ => super::items::item(text),
            };
            new.shortcut(keys).enabled(enabled).show(ui)
        };
        let in_patch = self.workspace == Workspace::Patch;
        if on_stage || in_patch {
            if item(ui, "Add fixtures", key(Modifiers::NONE, Key::A), true) {
                self.start_insert(None);
            }
            ui.separator();
        }
        if !in_patch
            && item(ui, "Rename", String::new(), name.is_some())
            && let Some((item, name)) = name
        {
            self.start_renaming(item, name);
        }
        if item(ui, "Cut", key(Modifiers::COMMAND, Key::X), any) && self.copy(&ctx) {
            action = Some(Editor::delete_selection);
        }
        if item(ui, "Copy", key(Modifiers::COMMAND, Key::C), any) {
            self.copy(&ctx);
        }
        if item(ui, "Paste", key(Modifiers::COMMAND, Key::V), true) {
            // The system only hands over the clipboard when asked.
            self.pasting_at = Some((at, Instant::now()));
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
        }
        if item(ui, "Duplicate", key(Modifiers::COMMAND, Key::D), any) {
            action = Some(Editor::duplicate_selection);
        }
        if on_stage {
            let is_group = matches!(self.selection, Selection::Group(_));
            if is_group {
                if item(
                    ui,
                    "Ungroup",
                    key(Modifiers::COMMAND | Modifiers::SHIFT, Key::G),
                    true,
                ) {
                    action = Some(Editor::ungroup);
                }
            } else if any {
                if item(ui, "Group", key(Modifiers::COMMAND, Key::G), true) {
                    action = Some(Editor::add_group);
                }
            } else if item(ui, "Add group", String::new(), true) {
                action = Some(Editor::add_group);
            }
        }
        if in_patch && let Selection::Fixtures(_) = self.selection {
            ui.separator();
            self.patch_items(ui);
        }
        ui.separator();
        if item(ui, "Delete", key(Modifiers::NONE, Key::Delete), any) {
            action = Some(Editor::delete_selection);
        }
        action
    }

    /// The world position under a point on screen, if that is on the canvas.
    pub(super) fn stage_position(&self, p: Pos2) -> Option<Vec2> {
        let is_shown = matches!(self.workspace, Workspace::Stage | Workspace::Video);
        let area = self.canvas.area;
        (is_shown && area.contains(p)).then(|| self.canvas.view(area).to_world(p))
    }

    fn start_drag(&mut self, control: Id, view: View, p: Pos2, modifiers: Modifiers) -> Drag {
        let adding = modifiers.shift || modifiers.command;
        if let Some(selected) = self.selected() {
            let start = self.document.project.clone();
            if let Some(grip) = grip_at(view, &selected, p) {
                return Drag::Resize(Resize {
                    from: view.to_world(p),
                    grip,
                    start,
                    selected,
                });
            }
            if Outline::new(view, selected.frame).turns_at(p) {
                return Drag::Spin(Spin {
                    from_degrees: degrees_from(view.to_screen(selected.pivot), p),
                    start,
                    targets: selected.targets,
                    pivot: selected.pivot,
                });
            }
        }
        let from = view.to_world(p);
        // Things already selected can be moved by any part of them.
        let on_selection = Target::all(&self.selection).into_iter().any(|target| {
            let corners = self.outlines(target).into_iter();
            corners
                .map(|c| c.map(|c| view.to_screen(c)))
                .any(|c| hits(c, p, REACH))
        });
        if !on_selection {
            match self.target_at(view, p) {
                Some(Target::Zone(i)) => self.selection = Selection::Zone(i),
                Some(Target::Fixture(i)) if adding && !self.selection.has_fixture(i) => {
                    self.selection.toggle_fixture(i);
                }
                Some(Target::Fixture(i)) => self.selection = Selection::fixture(i),
                _ if self.workspace == Workspace::Video => return Drag::Pan,
                _ => {
                    let base = if adding {
                        self.selection.clone()
                    } else {
                        Selection::None
                    };
                    return Drag::Select { from, base };
                }
            }
        }
        if modifiers.alt {
            self.copy_in_place(control);
        }
        let project = self.document.project.clone();
        let targets = Target::movable(&self.selection, &project);
        Drag::Move {
            from,
            targets: targets
                .into_iter()
                .map(|t| (t, t.local(&project)))
                .collect(),
        }
    }

    fn continue_drag(&mut self, control: Id, view: View, pointer: Pos2, modifiers: Modifiers) {
        let snap = self.canvas.snap != modifiers.command;
        let step = self.canvas.step;
        let project = self.document.project.clone();
        match &self.canvas.drag {
            Drag::None | Drag::Pan => {}
            Drag::Select { from, base } => {
                let area = Rect::from_two_pos(view.to_screen(*from), pointer);
                let build = &self.document.build;
                let mut chosen = match base {
                    Selection::Fixtures(set) => set.clone(),
                    _ => Default::default(),
                };
                let touched = |f: &&PlacedFixture| {
                    Rect::from_points(&view.corners(f.corners)).intersects(area)
                };
                chosen.extend(build.fixtures.iter().filter(touched).map(|f| f.entry));
                self.selection = if chosen.is_empty() {
                    Selection::None
                } else {
                    Selection::Fixtures(chosen)
                };
            }
            Drag::Move { from, targets } => {
                let mut moved = view.to_world(pointer) - *from;
                // The first one lands on round numbers and the rest keep their
                // distance from it.
                if snap && let Some((target, start)) = targets.first() {
                    let parent = target.parent(&project).degrees;
                    let wanted = start.at + super::place::turn(moved, -parent);
                    let snapped = (wanted / step).round() * step;
                    moved = super::place::turn(snapped - start.at, parent);
                }
                self.document.edit(Some(control), |d| {
                    for (target, start) in targets {
                        let parent = target.parent(&project).degrees;
                        let at = start.at + super::place::turn(moved, -parent);
                        target.set(d, Pose { at, ..*start });
                    }
                });
            }
            Drag::Resize(resize) => {
                let selected = &resize.selected;
                let step = match selected.targets[..] {
                    // Fixtures are small next to the distances between them.
                    [Target::Fixture(_)] => step * 0.1,
                    _ => step,
                };
                let moved = view.to_world(pointer) - resize.from;
                let step = snap.then_some(step);
                let is_zone = matches!(selected.targets[..], [Target::Zone(_)]);
                let locked = self.keep_shape && !selected.spreads;
                let edges = Edges {
                    pictures: match snap && !is_zone {
                        true => self.pictures(),
                        false => Vec::new(),
                    },
                    reach: 2.0 * REACH / view.scale,
                };
                let stretch = selected.pull(resize.grip, moved, step, &edges, modifiers, locked);
                self.document.edit(Some(control), |d| {
                    Draft::new(d, &resize.start).stretch(selected, stretch);
                });
            }
            Drag::Spin(spin) => {
                let turned = degrees_from(view.to_screen(spin.pivot), pointer) - spin.from_degrees;
                let step = if snap { ROTATION_STEP } else { 0.1 };
                let round = |degrees: f32| tidy_degrees((degrees / step).round() * step);
                self.document
                    .edit(Some(control), |d| match spin.targets[..] {
                        [target] => {
                            let start = target.local(&spin.start);
                            let degrees = round(start.degrees + turned);
                            target.set(d, Pose { degrees, ..start });
                        }
                        ref many => {
                            Draft::new(d, &spin.start).spin(many, spin.pivot, round(turned));
                        }
                    });
            }
        }
    }

    /// Moves the selection by whole steps.
    pub(super) fn nudge(&mut self, direction: Vec2) {
        if self.workspace == Workspace::Profiles {
            return self.nudge_point(direction);
        }
        let project = self.document.project.clone();
        let targets = Target::movable(&self.selection, &project);
        let moved = direction * self.canvas.step;
        self.document.edit(None, |d| {
            for target in targets {
                let start = target.local(&project);
                let at = start.at + super::place::turn(moved, -target.parent(&project).degrees);
                target.set(d, Pose { at, ..start });
            }
        });
    }

    /// The middle of the view, for placing new things.
    pub(super) fn view_center(&self) -> [f32; 2] {
        let step = self.canvas.step;
        ((self.canvas.center / step).round() * step).to_array()
    }
}

/// Which grip is at a point.
fn grip_at(view: View, selected: &Selected, p: Pos2) -> Option<Vec2> {
    let outline = Outline::new(view, selected.frame);
    let near = |grip: &Vec2| outline.at(*grip).distance(p) <= 3.0 + REACH;
    selected.grips(view).into_iter().find(near)
}

fn degrees_from(center: Pos2, p: Pos2) -> f32 {
    let d = p - center;
    (-d.y).atan2(d.x).to_degrees()
}

#[cfg(test)]
impl Editor {
    pub fn screen_position(&self, x: f32, up: f32) -> Pos2 {
        self.canvas
            .view(self.canvas.area)
            .to_screen(Vec2::new(x, up))
    }

    pub fn canvas_area(&self) -> Rect {
        self.canvas.area
    }

    /// As dragging the background with the right button would.
    pub fn pan_by(&mut self, moved: egui::Vec2) {
        self.canvas.center += Vec2::new(-moved.x, moved.y) / self.canvas.scale;
    }

    pub fn profile_area(&self) -> Rect {
        self.profile.canvas.area
    }

    pub fn profile_position(&self, x: f32, up: f32) -> Pos2 {
        let canvas = &self.profile.canvas;
        canvas
            .view(canvas.area)
            .to_screen(Vec2::new(x, up) / 1000.0)
    }

    /// Just outside of the top right corner.
    pub fn rotate_handle(&self) -> Option<Pos2> {
        let view = self.canvas.view(self.canvas.area);
        let outline = Outline::new(view, self.selected()?.frame);
        let corner = outline.at(Vec2::ONE);
        Some(corner + (corner - outline.center).normalized() * 14.0)
    }

    pub fn grip(&self, x: f32, up: f32) -> Option<Pos2> {
        let view = self.canvas.view(self.canvas.area);
        let selected = self.selected()?;
        let grip = Vec2::new(x, up);
        let is_there = selected.grips(view).contains(&grip);
        is_there.then(|| Outline::new(view, selected.frame).at(grip))
    }
}

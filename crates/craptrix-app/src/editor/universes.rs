//! Every universe as a grid of channels, on which fixtures can be dragged
//! about, much like the DMX output of Resolume. And as a list with a line for
//! each, for when there are many. Fixtures can be dragged in and between both.

use std::{
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

use craptrix_core::{
    address::{Address, CHANNELS},
    dmx::Universe,
    project::{Project, UNIVERSES},
};
use eframe::egui::{
    Align2, Button, CentralPanel, Color32, CursorIcon, FontId, Frame, Id, LayerId, Margin, Order,
    Painter, Panel, Pos2, Rect, Response, RichText, ScrollArea, Sense, Slider, Stroke, StrokeKind,
    Ui, Vec2, pos2, vec2,
};

use super::{
    ERROR, Editor, Selection, WARNING, addressing,
    canvas::ACCENT,
    fields::{add_labelled, blank, field, label},
    groups::Draft,
    math::evaluate,
    nodes::{Receiver, receivers},
    style::bold,
};
use crate::engine::lock;

const COLUMNS: u64 = 32;
const ROWS: u64 = CHANNELS / COLUMNS;
const HEADER: f32 = 20.0;
const GAP: f32 = 16.0;
/// The height of a universe in the list, and the room for its number.
const LINE: f32 = 24.0;
const NUMBER: f32 = 48.0;
/// And for who gets it.
const RECEIVER: f32 = 84.0;
/// How many channels off something can be dropped on the list and still snap.
/// They are too narrow there to hit just one. On the grids they aren't.
const LIST_SNAP: u64 = 6;
/// How close to the edge a drag starts to scroll.
const EDGE: f32 = 30.0;

/// What is being dragged.
enum Drag {
    /// Fixtures, held by one of them, so many channels after its first.
    Fixtures { held: usize, offset: u64 },
    /// A box to select with, from here on the content, on top of what was
    /// selected.
    Box { from: Vec2, base: BTreeSet<usize> },
}

#[derive(Default)]
pub struct UniverseView {
    /// The menu for the selection has to come up.
    menu: bool,
    /// The size of a channel, or `None` to fit two universes side by side.
    pub size: Option<f32>,
    /// Empty ones that were asked for.
    extra: BTreeSet<u16>,
    scroll_to: Option<u16>,
    /// The one that was clicked last, to say more about.
    current: Option<u16>,
    drag: Option<Drag>,
    /// Where the fixtures in the air would go if they were dropped now.
    plan: Option<Vec<(usize, Address)>>,
    /// Where each universe's channels were last drawn, and how much of that
    /// could be seen.
    grids: Vec<(u16, Rect)>,
    grids_clip: Option<Rect>,
    lines: Vec<(u16, Rect)>,
    lines_clip: Option<Rect>,
    /// Where to drop what should be unpatched.
    tray: Option<Rect>,
    /// What was selected before the last click on the list.
    before_click: Vec<usize>,
}

impl UniverseView {
    pub fn toolbar(&mut self, ui: &mut Ui) {
        if ui.button("Fit").on_hover_text("F").clicked() {
            self.size = None;
        }
        label(ui, "Size");
        ui.scope(|ui| {
            ui.spacing_mut().slider_width = 100.0;
            let mut size = self.size.unwrap_or(13.0);
            let slider = Slider::new(&mut size, 5.0..=40.0).show_value(false);
            if add_labelled(ui, slider).changed() {
                self.size = Some(size);
            }
        });
    }

    /// Scrolls the grids to a universe.
    pub fn reveal(&mut self, universe: u16) {
        self.scroll_to = Some(universe);
        self.current = Some(universe);
    }

    /// Lets go without changing anything. Says whether there was a drag.
    pub fn cancel(&mut self) -> bool {
        self.plan = None;
        self.drag.take().is_some()
    }

    /// The channel at a point on the screen, as a position, and from how many
    /// channels away to snap there.
    fn channel_at(&self, p: Pos2) -> Option<(u64, u64)> {
        let find = |all: &[(u16, Rect)], clip: Option<Rect>| {
            let mut all = all.iter().filter(|_| clip.is_some_and(|c| c.contains(p)));
            all.find(|(_, area)| area.contains(p)).copied()
        };
        let start = |universe: u16| u64::from(universe) * CHANNELS;
        if let Some((universe, grid)) = find(&self.grids, self.grids_clip) {
            let along = (p - grid.min) / grid.size();
            let column = ((along.x * COLUMNS as f32) as u64).min(COLUMNS - 1);
            let row = ((along.y * ROWS as f32) as u64).min(ROWS - 1);
            return Some((start(universe) + row * COLUMNS + column, 0));
        }
        let (universe, line) = find(&self.lines, self.lines_clip)?;
        let along = (p.x - line.left()) / line.width();
        let channel = ((along * CHANNELS as f32) as u64).min(CHANNELS - 1);
        // At least a few points, however narrow the list is.
        let snap = LIST_SNAP.max((8.0 / line.width() * CHANNELS as f32) as u64);
        Some((start(universe) + channel, snap))
    }

    /// The middle of a channel on the screen.
    #[cfg(test)]
    pub fn screen_position(&self, address: &str) -> Pos2 {
        let address: Address = address.parse().unwrap();
        let grids = self.grids.iter();
        let (_, grid) = grids
            .copied()
            .find(|(u, _)| *u == address.universe)
            .unwrap();
        cell(grid, u64::from(address.channel) - 1).center()
    }

    /// As [`Self::screen_position`], in the list.
    #[cfg(test)]
    pub fn list_position(&self, address: &str) -> Pos2 {
        let address: Address = address.parse().unwrap();
        let mut lines = self.lines.iter();
        let (_, line) = lines.find(|(u, _)| *u == address.universe).unwrap();
        let along = (f32::from(address.channel) - 0.5) / CHANNELS as f32;
        pos2(line.left() + line.width() * along, line.center().y)
    }
}

/// Where a channel is, counting from 0.
fn cell(grid: Rect, channel: u64) -> Rect {
    let size = grid.size() / vec2(COLUMNS as f32, ROWS as f32);
    let at = vec2((channel % COLUMNS) as f32, (channel / COLUMNS) as f32);
    Rect::from_min_size(grid.min + at * size, size)
}

/// The rows that channels `from` up to `to` take up.
fn rows(from: u64, to: u64) -> impl Iterator<Item = (u64, u64)> {
    (from / COLUMNS..to.div_ceil(COLUMNS)).map(move |row| {
        let start = row * COLUMNS;
        (start.max(from), (start + COLUMNS).min(to))
    })
}

fn span(grid: Rect, (from, to): (u64, u64)) -> Rect {
    cell(grid, from).union(cell(grid, to - 1))
}

/// Draws around channels that wrap from one row to the next.
fn outline(painter: &Painter, grid: Rect, from: u64, to: u64, stroke: Stroke) {
    for (a, b) in rows(from, to) {
        let row = span(grid, (a, b));
        painter.vline(row.left(), row.y_range(), stroke);
        painter.vline(row.right(), row.y_range(), stroke);
        // Leave out what borders on the row above or below.
        let top = b.min(from + COLUMNS);
        if a < top {
            let edge = span(grid, (a, top));
            painter.hline(edge.x_range(), edge.top(), stroke);
        }
        let bottom = a.max(to.saturating_sub(COLUMNS));
        if bottom < b {
            let edge = span(grid, (bottom, b));
            painter.hline(edge.x_range(), edge.bottom(), stroke);
        }
    }
}

/// A fixture's channels on one universe, counting from 0.
struct Block {
    entry: usize,
    from: u64,
    to: u64,
    /// How many of its channels are on earlier universes.
    before: u64,
}

fn blocks(spans: &[(u64, u64, usize)], universe: u16) -> Vec<Block> {
    let base = u64::from(universe) * CHANNELS;
    let on_it = spans
        .iter()
        .filter(|(start, end, _)| *start < base + CHANNELS && *end > base);
    on_it
        .map(|(start, end, entry)| Block {
            entry: *entry,
            from: start.saturating_sub(base),
            to: (end - base).min(CHANNELS),
            before: base.saturating_sub(*start),
        })
        .collect()
}

/// The value of every channel, by fixture, so that it can be shown on those that
/// are being moved.
struct Levels {
    /// Where each fixture's channels are sent from.
    starts: HashMap<usize, u64>,
    universes: HashMap<u64, Universe>,
}

impl Levels {
    /// How far up a fixture's channel is, from 0 to 1.
    fn get(&self, fixture: usize, channel: u64) -> f32 {
        let value = || {
            let at = self.starts.get(&fixture)? + channel;
            let universe = self.universes.get(&(at / CHANNELS))?;
            Some(universe.data[(at % CHANNELS) as usize])
        };
        f32::from(value().unwrap_or(0)) / 255.0
    }
}

/// What to draw on every universe.
struct Scene {
    /// The universe that was clicked last.
    current: u16,
    /// Who gets each universe, in short, or `None` if it is needed but nobody
    /// does.
    receivers: HashMap<u16, Option<String>>,
    /// With fixtures where they would be if they were dropped now.
    project: Arc<Project>,
    spans: Vec<(u64, u64, usize)>,
    /// Those in the air.
    moving: Vec<usize>,
    levels: Levels,
}

/// `left 4` for port 4 of that node.
fn short(project: &Project, universe: u16, is_used: bool) -> Option<String> {
    let name = |r: &Receiver| {
        let name = &project.nodes[r.node].name;
        r.port.map_or(name.clone(), |port| format!("{name} {port}"))
    };
    match &receivers(project, universe, is_used)[..] {
        [] if is_used => None,
        [] => Some(String::new()),
        [only] => Some(name(only)),
        [first, rest @ ..] => Some(format!("{} +{}", name(first), rest.len())),
    }
}

impl Editor {
    /// The universe that was clicked last, or else the first there is.
    pub(super) fn current_universe(&self) -> u16 {
        let first = || {
            self.shown_universes(&self.document.project)
                .first()
                .copied()
        };
        let current = self.universe_view.current.or_else(first);
        current.unwrap_or(*UNIVERSES.start())
    }

    /// Works out where whatever is being dragged would go, and puts it there
    /// once it is let go of. Comes before anything is drawn, so places are from
    /// the last frame, which is what the pointer was over.
    pub(super) fn drag_universes(&mut self, ui: &Ui) {
        let project = self.document.project.clone();
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let target = pointer.and_then(|p| self.universe_view.channel_at(p));
        let tray = self.universe_view.tray.take();
        // Whichever views are shown will fill these in again.
        self.universe_view.grids.clear();
        self.universe_view.lines.clear();
        self.universe_view.plan = None;
        let Some(Drag::Fixtures { held, offset }) = &self.universe_view.drag else {
            return;
        };
        let (held, offset) = (*held, *offset);
        if held >= project.fixtures.len() {
            self.universe_view.drag = None;
            return;
        }
        let plan = target.and_then(|(channel, snap)| {
            let free = ui.input(|i| i.modifiers.command);
            let to = channel.saturating_sub(offset);
            let snap = if free { 0 } else { snap };
            addressing::moved(&project, &self.chosen(), held, to, snap)
        });
        let unpatch = pointer.zip(tray).is_some_and(|(p, tray)| tray.contains(p));

        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
        let hint = match plan.iter().flatten().find(|(i, _)| *i == held) {
            Some((_, address)) => address.to_string(),
            None if unpatch => "Unpatch".into(),
            None => "Not here".into(),
        };
        if let Some(p) = pointer {
            self.drag_hint(ui, p, &format!("{}  {hint}", project.fixtures[held].name));
        }
        if ui.input(|i| i.pointer.any_down()) {
            self.universe_view.plan = plan;
            return;
        }
        self.universe_view.drag = None;
        if let Some(plan) = plan {
            self.apply_plan(&project, plan);
        } else if unpatch {
            let fixtures = self.chosen();
            self.document.edit(None, |d| {
                Draft::new(d, &project).patch(&fixtures, &vec![None; fixtures.len()]);
            });
        }
    }

    fn apply_plan(&mut self, project: &Project, plan: Vec<(usize, Address)>) {
        let (fixtures, addresses): (Vec<_>, Vec<_>) =
            plan.into_iter().map(|(i, a)| (i, Some(a))).unzip();
        self.document.edit(None, |d| {
            Draft::new(d, project).patch(&fixtures, &addresses)
        });
    }

    fn scene(&self) -> Scene {
        let mut project = self.document.project.clone();
        let plan = self.universe_view.plan.as_deref().unwrap_or_default();
        if !plan.is_empty() {
            let project = Arc::make_mut(&mut project);
            for (i, address) in plan {
                project.fixtures[*i].address = Some(*address);
            }
        }
        let spans = addressing::spans(&project);
        let shown = self.shown_universes(&project).into_iter();
        Scene {
            current: self.current_universe(),
            receivers: shown
                .map(|u| (u, short(&project, u, !blocks(&spans, u).is_empty())))
                .collect(),
            spans,
            project,
            moving: plan.iter().map(|(i, _)| *i).collect(),
            levels: self.levels(),
        }
    }

    /// The grids, and beside them the list to find one's way with.
    pub(super) fn show_universes(&mut self, ui: &mut Ui) {
        Panel::left("universe list")
            .default_size(330.0)
            .frame(super::style::panel(ui))
            .show(ui, |ui| {
                Panel::bottom("not patched")
                    .frame(Frame::NONE.inner_margin(Margin::symmetric(0, 6)))
                    .show(ui, |ui| self.unpatched(ui));
                self.list_universes(ui);
            });
        let universes = self.shown_universes(&self.document.project);
        let scene = self.scene();
        CentralPanel::default()
            .frame(Frame::NONE.fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                ScrollArea::vertical()
                    .id_salt("universes")
                    .auto_shrink(false)
                    .content_margin(Margin {
                        top: 8,
                        ..Margin::ZERO
                    })
                    .show(ui, |ui| self.grids(ui, &universes, &scene));
                let opens = std::mem::take(&mut self.universe_view.menu);
                self.menu_at_pointer(ui, "universes menu", opens);
                if self.document.project.fixtures.is_empty() {
                    let rect = ui.max_rect();
                    blank(ui, rect, "No fixtures yet", |ui| self.add_button(ui));
                }
            });
    }

    fn list_universes(&mut self, ui: &mut Ui) {
        self.universe_field(ui);
        ui.spacing_mut().item_spacing.y = 2.0;
        let universes = self.shown_universes(&self.document.project);
        let scene = self.scene();
        ScrollArea::vertical()
            .id_salt("universe list")
            .auto_shrink(false)
            .show_rows(ui, LINE, universes.len(), |ui, rows| {
                self.universe_view.lines_clip = Some(ui.clip_rect());
                for universe in &universes[rows] {
                    self.line(ui, *universe, &scene);
                }
                self.scroll_while_dragging(ui);
            });
    }

    fn line(&mut self, ui: &mut Ui, universe: u16, scene: &Scene) {
        let size = vec2(ui.available_width(), LINE);
        let (row, _) = ui.allocate_exact_size(size, Sense::hover());
        let (number, line) = row.split_left_right_at_x(row.left() + NUMBER);
        let line = Rect::from_min_max(line.min + vec2(0.0, 1.0), line.max - vec2(RECEIVER, 1.0));
        self.universe_view.lines.push((universe, line));
        let is_current = universe == scene.current;
        let mut text = RichText::new(universe.to_string());
        if is_current {
            text = text.color(ACCENT);
        }
        let label = ui.put(number, Button::new(text).frame(false));
        if label.clicked() {
            self.universe_view.reveal(universe);
        }

        let visuals = ui.visuals();
        let painter = ui.painter();
        let (text, color) = match scene.receivers.get(&universe) {
            Some(None) => ("no node", WARNING),
            Some(Some(text)) => (text.as_str(), visuals.weak_text_color()),
            None => ("", visuals.weak_text_color()),
        };
        let beside = Rect::from_min_max(line.right_top() + vec2(6.0, 0.0), row.max);
        painter
            .with_clip_rect(beside.intersect(ui.clip_rect()))
            .text(
                beside.left_center(),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional(11.0),
                color,
            );
        painter.rect_filled(line, 2.0, visuals.extreme_bg_color);
        let x = |channel: u64| line.left() + line.width() * channel as f32 / CHANNELS as f32;
        let area = |from, to| Rect::from_x_y_ranges(x(from)..=x(to), line.y_range());
        let blocks = blocks(&scene.spans, universe);
        for block in &blocks {
            let area = area(block.from, block.to);
            let fill = if self.is_selected(block.entry) {
                visuals.selection.bg_fill
            } else {
                visuals.widgets.inactive.bg_fill
            };
            let stroke = Stroke::new(1.0, visuals.extreme_bg_color);
            painter.rect(area, 2.0, fill, stroke, StrokeKind::Inside);
            // Names that don't fit are cut off, and there is still the tooltip.
            if area.width() > 24.0 {
                let inside = area.shrink(2.0).intersect(ui.clip_rect());
                painter.with_clip_rect(inside).text(
                    area.left_center() + vec2(4.0, 0.0),
                    Align2::LEFT_CENTER,
                    &scene.project.fixtures[block.entry].name,
                    FontId::proportional(11.0),
                    visuals.strong_text_color(),
                );
            }
        }
        // They are in order of where they start.
        let mut taken = 0;
        for block in &blocks {
            if block.from < taken {
                let clash = area(block.from, taken.min(block.to));
                painter.rect_filled(clash, 0.0, ERROR);
            }
            taken = taken.max(block.to);
        }

        let response = ui.interact(
            line,
            ui.scope_id().with(("line", universe)),
            Sense::click_and_drag(),
        );
        let before = self.chosen();
        let channel = self.pick_at(ui, &response, scene);
        if let Some(channel) = channel.filter(|_| response.double_clicked()) {
            // The first click of the two may have picked what is here.
            let chosen = std::mem::take(&mut self.universe_view.before_click);
            if let Some(first) = Address::at(channel).filter(|_| !chosen.is_empty()) {
                self.selection = Selection::Fixtures(chosen.iter().copied().collect());
                let project = self.document.project.clone();
                let addresses = addressing::in_a_row(&project, &chosen, first);
                self.document
                    .edit(None, |d| Draft::new(d, &project).patch(&chosen, &addresses));
            }
        } else if response.clicked() {
            self.universe_view.before_click = before;
            self.universe_view.reveal(universe);
        }
    }

    fn universe_field(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            label(ui, "Universe");
            if let Some(text) = field(ui, "show universe", "", 50.0, "") {
                let number = evaluate(&text).map(|v| v.round() as u16);
                match number {
                    Some(universe) if UNIVERSES.contains(&universe) => {
                        self.universe_view.extra.insert(universe);
                        self.universe_view.reveal(universe);
                    }
                    _ => {
                        self.message = Some(format!(
                            "There is no universe {text:?}, only {} to {}.",
                            UNIVERSES.start(),
                            UNIVERSES.end()
                        ));
                    }
                }
            }
        });
    }

    /// Fixtures without an address, to drag onto a universe. Others can be
    /// dropped here to take theirs away.
    pub(super) fn unpatched(&mut self, ui: &mut Ui) {
        let project = self.document.project.clone();
        let unpatched: Vec<usize> = (0..project.fixtures.len())
            .filter(|i| project.fixtures[*i].address.is_none())
            .collect();
        let tray = ui.scope(|ui| {
            ui.label(bold("Not patched"));
            if unpatched.is_empty() {
                ui.weak("Drop here to unpatch");
                return;
            }
            ScrollArea::vertical()
                .id_salt("not patched")
                .max_height(200.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for i in unpatched {
                        let chip = Button::selectable(
                            self.is_selected(i),
                            project.fixtures[i].name.as_str(),
                        )
                        .sense(Sense::click_and_drag());
                        let chip = ui.add(chip);
                        self.pick(ui, &chip, Some(i), 0);
                    }
                });
        });
        self.universe_view.tray = Some(tray.response.rect);
    }

    /// Those with something on them, or that a node sends, and one more to have
    /// somewhere new to put things.
    fn shown_universes(&self, project: &Project) -> Vec<u16> {
        let spans = addressing::spans(project);
        let used = spans
            .iter()
            .flat_map(|(start, end, _)| start / CHANNELS..=(end - 1) / CHANNELS)
            .filter_map(|u| u16::try_from(u).ok());
        let mut shown: BTreeSet<u16> = used.collect();
        let next = shown.last().map_or(1, |last| last.saturating_add(1));
        shown.insert(next);
        let ports = project.nodes.iter().flat_map(|n| n.ports.iter().flatten());
        shown.extend(ports.map(|p| p.universe));
        shown.extend(&self.universe_view.extra);
        shown.retain(|u| UNIVERSES.contains(u));
        shown.into_iter().collect()
    }

    /// What is being sent now, wherever fixtures may be going.
    fn levels(&self) -> Levels {
        let (patch, colors) = {
            let frame = lock(&self.shared.frame);
            (frame.patch.clone(), frame.colors.clone())
        };
        // While there are errors, that is still an earlier patch.
        let segments = patch.segments.iter();
        let starts: HashMap<&str, u64> = segments
            .map(|s| (s.fixture.as_str(), s.first.position()))
            .collect();
        let fixtures = self.document.project.fixtures.iter().enumerate();
        Levels {
            starts: fixtures
                .filter_map(|(i, f)| Some((i, *starts.get(f.name.as_str())?)))
                .collect(),
            universes: patch
                .pack(&colors)
                .into_iter()
                .map(|u| (u64::from(u.number), u))
                .collect(),
        }
    }

    fn grids(&mut self, ui: &mut Ui, universes: &[u16], scene: &Scene) {
        self.universe_view.grids_clip = Some(ui.clip_rect());
        let width = ui.available_width() - GAP;
        let fitting = if width > 480.0 { 2.0 } else { 1.0 };
        let size = self
            .universe_view
            .size
            .unwrap_or((width / fitting - GAP) / COLUMNS as f32)
            .max(5.0);
        if ui.rect_contains_pointer(ui.clip_rect()) {
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom != 1.0 {
                self.universe_view.size = Some((size * zoom).clamp(5.0, 40.0));
            }
        }
        let grid = vec2(COLUMNS as f32, ROWS as f32) * size;
        let step = grid + vec2(GAP, GAP + HEADER);
        // A little more, or rounding could make two that fit exactly into one.
        let across = ((width + 1.0) / step.x).floor().max(1.0) as usize;
        let height = universes.len().div_ceil(across) as f32 * step.y;
        let area = vec2(ui.available_width().max(step.x + GAP), height);
        let (area, response) = ui.allocate_exact_size(area, Sense::click_and_drag());
        self.universe_view.grids = universes
            .iter()
            .enumerate()
            .map(|(n, universe)| {
                let at = vec2((n % across) as f32, (n / across) as f32) * step;
                let min = area.min + at + vec2(GAP, HEADER);
                (*universe, Rect::from_min_size(min, grid))
            })
            .collect();

        let grids = self.universe_view.grids.clone();
        if let Some(universe) = self.universe_view.scroll_to.take()
            && let Some((_, grid)) = grids.iter().find(|(u, _)| *u == universe)
        {
            ui.scroll_to_rect(grid.expand(HEADER), None);
        }
        for (universe, grid) in &grids {
            if ui.is_rect_visible(grid.expand(HEADER)) {
                self.universe(ui, *universe, *grid, scene);
            }
        }
        self.grid_input(ui, &response, scene);
    }

    /// Selects or picks up the fixture under the pointer. Returns the channel
    /// there, as a position.
    fn pick_at(&mut self, ui: &Ui, response: &Response, scene: &Scene) -> Option<u64> {
        // Where the button went down is what was meant.
        let at = match response.drag_started() {
            true => ui.input(|i| i.pointer.press_origin()),
            false => response.interact_pointer_pos().or(response.hover_pos()),
        };
        let (channel, _) = at.and_then(|p| self.universe_view.channel_at(p))?;
        // The last one is what is on top.
        let mut spans = scene.spans.iter().rev();
        let found = spans.find(|(start, end, _)| (*start..*end).contains(&channel));
        if let Some((start, _, i)) = found {
            self.pick(ui, response, Some(*i), channel - start);
        } else if response.secondary_clicked() {
            self.selection = Selection::None;
            self.universe_view.menu = true;
        }
        if self.universe_view.drag.is_none()
            && response.hovered()
            && let Some(address) = Address::at(channel)
        {
            let hint = match found {
                Some((_, _, i)) => format!("{address}  {}", scene.project.fixtures[*i].name),
                None => format!("{address}  free"),
            };
            response.clone().on_hover_text_at_pointer(hint);
        }
        Some(channel)
    }

    /// Scrolls when something is held near the top or bottom edge.
    fn scroll_while_dragging(&self, ui: &Ui) {
        let clip = ui.clip_rect();
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let Some(p) = pointer.filter(|p| clip.contains(*p)) else {
            return;
        };
        if self.universe_view.drag.is_none() {
            return;
        }
        if p.y > clip.bottom() - EDGE {
            ui.scroll_with_delta(vec2(0.0, -8.0));
        } else if p.y < clip.top() + EDGE {
            ui.scroll_with_delta(vec2(0.0, 8.0));
        }
    }

    fn grid_input(&mut self, ui: &mut Ui, response: &Response, scene: &Scene) {
        let origin = response.rect.min;
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let channel = self.pick_at(ui, response, scene);
        let found = channel.filter(|channel| {
            let mut spans = scene.spans.iter();
            spans.any(|(start, end, _)| (*start..*end).contains(channel))
        });
        let at = match response.drag_started() {
            true => ui.input(|i| i.pointer.press_origin()),
            false => response.interact_pointer_pos(),
        };

        let heading =
            |grid: &Rect| Rect::from_min_max(grid.min - vec2(0.0, HEADER), grid.right_top());
        if response.clicked() || response.drag_started() {
            let mut grids = self.universe_view.grids.iter();
            let on = grids.find(|(_, grid)| {
                at.is_some_and(|p| grid.contains(p) || heading(grid).contains(p))
            });
            if let Some((universe, _)) = on {
                self.universe_view.current = Some(*universe);
            }
        }
        if found.is_none() && response.clicked() {
            // Headings pick everything on their universe.
            let mut grids = self.universe_view.grids.iter();
            let on = grids.find(|(_, grid)| at.is_some_and(|p| heading(grid).contains(p)));
            let on = on.map_or(Vec::new(), |(universe, _)| blocks(&scene.spans, *universe));
            self.selection = match on.is_empty() {
                true => Selection::None,
                false => Selection::Fixtures(on.iter().map(|b| b.entry).collect()),
            };
        }
        if found.is_none()
            && response.drag_started()
            && let Some(p) = at
        {
            let base = match &self.selection {
                Selection::Fixtures(set) if ui.input(|i| i.modifiers.shift) => set.clone(),
                _ => BTreeSet::new(),
            };
            self.universe_view.drag = Some(Drag::Box {
                from: p - origin,
                base,
            });
        }

        self.scroll_while_dragging(ui);
        if let (Some(Drag::Box { from, base }), Some(p)) = (&self.universe_view.drag, pointer) {
            let area = Rect::from_two_pos(origin + *from, p);
            let mut chosen = base.clone();
            for (universe, grid) in &self.universe_view.grids {
                if !grid.intersects(area) {
                    continue;
                }
                let touched = blocks(&scene.spans, *universe).into_iter().filter(|b| {
                    // Not by just touching the edge.
                    let area = area.shrink(0.5);
                    rows(b.from, b.to).any(|row| span(*grid, row).intersects(area))
                });
                chosen.extend(touched.map(|b| b.entry));
            }
            let visuals = &ui.visuals().selection;
            ui.painter().rect(
                area,
                0.0,
                visuals.bg_fill.gamma_multiply(0.2),
                visuals.stroke,
                StrokeKind::Inside,
            );
            self.selection = match chosen.is_empty() {
                true => Selection::None,
                false => Selection::Fixtures(chosen),
            };
            if ui.input(|i| !i.pointer.any_down()) {
                self.universe_view.drag = None;
            }
        }
    }

    /// Selects a fixture that is clicked, and picks it up if it is dragged,
    /// along with everything else that is selected.
    fn pick(&mut self, ui: &Ui, response: &Response, fixture: Option<usize>, offset: u64) {
        let Some(i) = fixture else {
            return;
        };
        let adding = ui.input(|i| i.modifiers.shift || i.modifiers.command);
        if response.secondary_clicked() {
            // Already selected ones stay selected together.
            if !self.is_selected(i) {
                self.selection = Selection::fixture(i);
            }
            self.universe_view.menu = true;
        }
        if response.clicked() {
            match adding {
                true => self.selection.toggle_fixture(i),
                false => self.selection = Selection::fixture(i),
            }
        }
        if response.drag_started() {
            if !self.is_selected(i) {
                match adding {
                    true => self.selection.toggle_fixture(i),
                    false => self.selection = Selection::fixture(i),
                }
            }
            self.universe_view.drag = Some(Drag::Fixtures { held: i, offset });
        }
    }

    fn universe(&self, ui: &Ui, universe: u16, grid: Rect, scene: &Scene) {
        let visuals = ui.visuals();
        let painter = ui.painter();
        let blocks = blocks(&scene.spans, universe);
        let mut uses = [0u8; CHANNELS as usize];
        for block in &blocks {
            for n in &mut uses[block.from as usize..block.to as usize] {
                *n = n.saturating_add(1);
            }
        }

        let heading = painter.text(
            grid.left_top() - vec2(0.0, 3.0),
            Align2::LEFT_BOTTOM,
            format!("Universe {universe}"),
            FontId::proportional(13.0),
            match universe == scene.current {
                true => ACCENT,
                false => visuals.strong_text_color(),
            },
        );
        let free = painter.text(
            pos2(heading.right() + 8.0, heading.bottom()),
            Align2::LEFT_BOTTOM,
            format!("{} free", uses.iter().filter(|n| **n == 0).count()),
            FontId::proportional(11.0),
            visuals.weak_text_color(),
        );
        let (text, color) = match scene.receivers.get(&universe) {
            Some(None) => ("no node".to_owned(), WARNING),
            Some(Some(text)) if !text.is_empty() => {
                (format!("to {text}"), visuals.weak_text_color())
            }
            _ => (String::new(), visuals.weak_text_color()),
        };
        let room = Rect::from_min_max(
            pos2(free.right() + 10.0, grid.top() - HEADER),
            grid.right_top(),
        );
        painter
            .with_clip_rect(room.intersect(painter.clip_rect()))
            .text(
                pos2(room.left(), heading.bottom()),
                Align2::LEFT_BOTTOM,
                text,
                FontId::proportional(11.0),
                color,
            );
        painter.rect_filled(grid, 0.0, visuals.extreme_bg_color);
        let size = cell(grid, 0).size();
        let faint = Stroke::new(1.0, visuals.faint_bg_color);
        for column in 0..=COLUMNS {
            painter.vline(grid.left() + size.x * column as f32, grid.y_range(), faint);
        }
        for row in 0..=ROWS {
            painter.hline(grid.x_range(), grid.top() + size.y * row as f32, faint);
        }

        // Those being moved go on top.
        let (moving, still): (Vec<&Block>, Vec<&Block>) =
            blocks.iter().partition(|b| scene.moving.contains(&b.entry));
        for block in still.into_iter().chain(moving) {
            let selected = self.is_selected(block.entry);
            let (fill, bar) = if selected {
                let color = visuals.selection.bg_fill;
                (
                    color.gamma_multiply(0.75),
                    color.lerp_to_gamma(Color32::WHITE, 0.35),
                )
            } else {
                let color = visuals.widgets.inactive.bg_fill;
                (color, color.lerp_to_gamma(Color32::WHITE, 0.2))
            };
            for row in rows(block.from, block.to) {
                painter.rect_filled(span(grid, row), 0.0, fill);
            }
            for channel in block.from..block.to {
                let level = scene
                    .levels
                    .get(block.entry, (channel + block.before) - block.from);
                if level > 0.0 {
                    let mut area = cell(grid, channel).shrink2(vec2(0.5, 0.0));
                    area.min.y = area.bottom() - area.height() * level;
                    painter.rect_filled(area, 0.0, bar);
                }
            }
            let stroke = if selected {
                Stroke::new(1.5, visuals.selection.stroke.color)
            } else {
                Stroke::new(1.0, visuals.extreme_bg_color)
            };
            outline(painter, grid, block.from, block.to, stroke);
            self.block_label(painter, grid, block, scene, visuals.strong_text_color());
        }
        for (channel, _) in uses.iter().enumerate().filter(|(_, n)| **n > 1) {
            let area = cell(grid, channel as u64);
            painter.rect_filled(area, 0.0, ERROR.gamma_multiply(0.7));
        }
    }

    fn block_label(
        &self,
        painter: &Painter,
        grid: Rect,
        block: &Block,
        scene: &Scene,
        color: Color32,
    ) {
        // On the first row, unless the second has far more room.
        let mut lines = rows(block.from, block.to).map(|row| span(grid, row));
        let Some(first) = lines.next() else {
            return;
        };
        let room = lines
            .next()
            .filter(|second| first.width() < 60.0 && second.width() > first.width())
            .unwrap_or(first);
        if room.width() < 12.0 || room.height() < 9.0 {
            return;
        }
        let name = &scene.project.fixtures[block.entry].name;
        let text = if block.before == 0 {
            name.clone()
        } else {
            format!("… {name}")
        };
        painter
            .with_clip_rect(room.intersect(painter.clip_rect()))
            .text(
                room.left_center() + vec2(3.0, 0.0),
                Align2::LEFT_CENTER,
                text,
                FontId::proportional((room.height() - 2.0).clamp(8.0, 12.0)),
                color,
            );
    }

    fn drag_hint(&self, ui: &Ui, at: Pos2, text: &str) {
        let layer = LayerId::new(Order::Tooltip, Id::unique("universe drag"));
        let painter = ui.ctx().layer_painter(layer);
        let visuals = ui.visuals();
        let color = visuals.strong_text_color();
        let galley = painter.layout_no_wrap(text.to_owned(), FontId::proportional(13.0), color);
        let area = Rect::from_min_size(at + vec2(14.0, 14.0), galley.size()).expand(5.0);
        painter.rect_filled(area, 3.0, visuals.window_fill);
        painter.galley(area.min + Vec2::splat(5.0), galley, color);
    }

    /// Moves what is selected by a few channels, `rows` down and `columns` right.
    pub(super) fn nudge_address(&mut self, columns: i64, rows: i64) {
        let project = self.document.project.clone();
        let fixtures = self.chosen();
        let held = fixtures
            .iter()
            .filter_map(|i| Some((project.fixtures[*i].address?, *i)))
            .min();
        let Some((first, held)) = held else {
            return;
        };
        let by = columns + rows * COLUMNS as i64;
        let to = first.position().saturating_add_signed(by);
        if let Some(plan) = addressing::moved(&project, &fixtures, held, to, 0) {
            self.apply_plan(&project, plan);
        }
    }
}

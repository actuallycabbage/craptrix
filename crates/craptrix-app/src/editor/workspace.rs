//! Places to work in, one for each job, in the order that a rig gets set up, and
//! then the library of profiles, which isn't part of any one rig. Only one is on
//! show at a time.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use craptrix_core::patch::{Severity, Subject};
use eframe::egui::{
    self, Button, CentralPanel, Color32, Context, Key, KeyboardShortcut, Modifiers, Panel,
    RichText, ScrollArea, Ui,
};
use toml_edit::DocumentMut;

use super::{
    ERROR, Editor, Selection, WARNING,
    canvas::Drag,
    edit,
    fields::{at_right, drag, heading, section, stack, title},
    rig::State,
    style,
};
use crate::engine::{CONNECTED, lock};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workspace {
    /// What is in the rig, at which address, and which node that goes to.
    Patch,
    /// Where fixtures are.
    Stage,
    /// Which picture lands where.
    Video,
    /// Running it.
    Show,
    /// What each kind of fixture is.
    Profiles,
}

/// Workspaces that select the same kinds of thing share their selection.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Rig,
    Video,
    Profiles,
}

impl Workspace {
    pub const ALL: [Self; 5] = [
        Self::Patch,
        Self::Stage,
        Self::Video,
        Self::Show,
        Self::Profiles,
    ];

    fn side(self) -> Side {
        match self {
            Self::Video => Side::Video,
            Self::Profiles => Side::Profiles,
            _ => Side::Rig,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Patch => "Patch",
            Self::Stage => "Stage",
            Self::Video => "Video",
            Self::Show => "Show",
            Self::Profiles => "Profiles",
        }
    }

    pub fn shortcut(self) -> KeyboardShortcut {
        let key = match self {
            Self::Patch => Key::Num1,
            Self::Stage => Key::Num2,
            Self::Video => Key::Num3,
            Self::Show => Key::Num4,
            Self::Profiles => Key::Num5,
        };
        KeyboardShortcut::new(Modifiers::COMMAND, key)
    }
}

/// What the patch workspace has in the middle.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PatchView {
    #[default]
    Sheet,
    Universes,
    /// Where the universes are sent.
    Nodes,
}

/// Where to note which workspace each project was last in. That is about the
/// person and not the project, so it isn't in the project's file.
pub fn memory_file() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let dir = match cfg!(target_os = "macos") {
        true => "Library/Application Support/Craptrix",
        false => ".local/state/craptrix",
    };
    Some(home.join(dir).join("workspaces.toml"))
}

pub fn recall(memory: &Path, project: &Path) -> Option<Workspace> {
    let project = project.canonicalize().ok()?;
    let doc: DocumentMut = fs::read_to_string(memory).ok()?.parse().ok()?;
    let name = doc.get(project.to_str()?)?.as_str()?;
    Workspace::ALL.into_iter().find(|w| w.name() == name)
}

pub fn remember(memory: &Path, project: &Path, workspace: Workspace) -> io::Result<()> {
    // New projects have no file until they are saved.
    let Ok(project) = project.canonicalize() else {
        return Ok(());
    };
    let Some(project) = project.to_str() else {
        return Ok(());
    };
    let text = fs::read_to_string(memory).unwrap_or_default();
    let mut doc: DocumentMut = text.parse().unwrap_or_default();
    doc.retain(|path, _| Path::new(path).exists());
    doc[project] = toml_edit::value(workspace.name());
    if let Some(dir) = memory.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(memory, doc.to_string())
}

/// What clicking on a problem does.
enum Fix {
    GoTo(Subject),
    GoToSource(String),
    StopIdentify,
    /// Only goes to where it can be turned on, as that lights up the room.
    GoToOutput,
}

/// Something to fix, and how, if we know.
struct Problem {
    color: Color32,
    message: String,
    fix: Option<Fix>,
}

/// How wide the lists on the left are to begin with.
const LIST: f32 = 220.0;

/// Goes on above the canvas, so that things there have the same place in every
/// workspace, whatever is above the list.
fn skip_list(ui: &mut Ui) {
    let used = ui.cursor().left() - ui.max_rect().left();
    ui.add_space((LIST - used).max(0.0));
}

impl Editor {
    pub fn go(&mut self, to: Workspace) {
        self.universe_view.cancel();
        self.canvas.drag = Drag::None;
        self.placing = None;
        self.renaming = None;
        // Each side's selection waits for it to come back.
        let (from, side) = (self.workspace.side(), to.side());
        if from != side {
            self.parked[from as usize] = std::mem::take(&mut self.selection);
            self.selection = std::mem::take(&mut self.parked[side as usize]);
        }
        self.workspace = to;
        self.check_selection();
        if to == Workspace::Patch {
            self.reveal_selection();
        }
        self.note_workspace();
    }

    /// Brings up the universe of the first fixture that is selected.
    pub(super) fn reveal_selection(&mut self) {
        let fixtures = &self.document.project.fixtures;
        let selected = self.chosen().into_iter();
        if let Some(first) = selected.filter_map(|i| fixtures[i].address).min() {
            self.universe_view.reveal(first.universe);
        }
    }

    /// It is no loss if this fails, so nobody hears of it.
    pub(super) fn note_workspace(&self) {
        if let Some(memory) = &self.memory {
            let _ = remember(memory, &self.document.path, self.workspace);
        }
    }

    /// The fixtures or group that are selected, whatever is on show.
    pub(super) fn rig_selection(&self) -> &Selection {
        match self.workspace.side() {
            Side::Rig => &self.selection,
            _ => &self.parked[Side::Rig as usize],
        }
    }

    /// Brings up where universes are sent, for one of the nodes.
    pub(super) fn go_to_nodes(&mut self, node: Option<usize>) {
        self.go(Workspace::Patch);
        self.patch_view = PatchView::Nodes;
        if let Some(node) = node {
            self.node = node;
        }
    }

    /// Whether nodes are what is being worked on, and not fixtures.
    pub(super) fn has_nodes(&self) -> bool {
        self.workspace == Workspace::Patch && self.patch_view == PatchView::Nodes
    }

    pub(super) fn has_grids(&self) -> bool {
        self.workspace == Workspace::Patch && self.patch_view == PatchView::Universes
    }

    pub(super) fn workspace_shortcuts(&mut self, ctx: &Context) {
        for workspace in Workspace::ALL {
            if ctx.input_mut(|i| i.consume_shortcut(&workspace.shortcut())) {
                // Whatever is being typed takes effect first, as it would if
                // the field was left in any other way.
                ctx.memory_mut(|m| {
                    if let Some(field) = m.focused() {
                        m.surrender_focus(field);
                    }
                });
                self.switching = Some(workspace);
            }
        }
    }

    // --- What stays the same everywhere

    pub(super) fn workspace_tabs(&mut self, ui: &mut Ui) {
        ui.scope(|ui| {
            // Larger than what is inside of them.
            ui.spacing_mut().button_padding = egui::vec2(12.0, 5.0);
            ui.spacing_mut().item_spacing.x = 4.0;
            for workspace in Workspace::ALL {
                let name = style::medium(workspace.name()).size(15.0);
                let keys = ui.ctx().format_shortcut(&workspace.shortcut());
                let tab = ui.selectable_label(self.workspace == workspace, name);
                if tab.on_hover_text(keys).clicked() {
                    self.go(workspace);
                }
            }
        });
    }

    fn problems(&self) -> Vec<Problem> {
        let mut problems = Vec::new();
        if let Some(error) = &self.document.error {
            problems.push(Problem {
                color: ERROR,
                message: error.clone(),
                fix: None,
            });
        }
        let diagnostics = match &self.document.build.patch {
            Ok(patch) => &patch.warnings,
            Err(problems) => problems,
        };
        problems.extend(diagnostics.iter().map(|d| Problem {
            color: match d.severity {
                Severity::Error => ERROR,
                Severity::Warning => WARNING,
            },
            message: d.message.clone(),
            fix: Some(Fix::GoTo(d.about.clone())),
        }));
        if let Some(problem) = &*lock(&self.shared.problem) {
            problems.push(Problem {
                color: ERROR,
                message: format!("Output: {problem}"),
                fix: Some(Fix::GoTo(Subject::Nodes)),
            });
        }
        let project = &self.document.project;
        for (name, status) in &lock(&self.shared.status).sources {
            // One that no zone shows is missed by nobody.
            let is_used = project.zones.iter().any(|z| z.source == *name);
            if is_used && status != CONNECTED {
                problems.push(Problem {
                    color: WARNING,
                    message: format!("{name}: {status}"),
                    fix: Some(Fix::GoToSource(name.clone())),
                });
            }
        }
        for (i, node) in project.nodes.iter().enumerate() {
            if self.output && node.enabled && self.answers(node) == Some(false) {
                problems.push(Problem {
                    color: WARNING,
                    message: format!("{}: not found on the network", node.name),
                    fix: Some(Fix::GoTo(Subject::Node(i))),
                });
            }
        }
        // Not wrong as such, but easy to forget about.
        if !self.output {
            problems.push(Problem {
                color: WARNING,
                message: "Send to nodes is off".to_owned(),
                fix: Some(Fix::GoToOutput),
            });
        }
        if self.identify {
            problems.push(Problem {
                color: WARNING,
                message: "Identify is on".to_owned(),
                fix: Some(Fix::StopIdentify),
            });
        }
        problems
    }

    pub(super) fn problem_menu(&mut self, ui: &mut Ui) {
        let problems = self.problems();
        let is_broken = self.document.build.patch.is_err() || self.document.error.is_some();
        if problems.is_empty() {
            return;
        }
        let errors = problems.iter().filter(|p| p.color == ERROR).count();
        let counted = |n: usize, what: &str| match n {
            0 => None,
            1 => Some(format!("1 {what}")),
            n => Some(format!("{n} {what}s")),
        };
        let counts = [
            counted(errors, "error"),
            counted(problems.len() - errors, "warning"),
        ];
        let title = counts.into_iter().flatten().collect::<Vec<_>>().join(", ");
        let worst = if errors > 0 { ERROR } else { WARNING };
        let mut picked = None;
        ui.separator();
        ui.menu_button(RichText::new(title).color(worst), |ui| {
            ui.set_width(440.0);
            ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
                for problem in problems {
                    let Some(fix) = problem.fix else {
                        ui.colored_label(problem.color, problem.message);
                        continue;
                    };
                    let hint = match fix {
                        Fix::StopIdentify => "Turn it off",
                        _ => "Show me",
                    };
                    let new = super::items::item(&problem.message);
                    if new.color(problem.color).hint(hint).show(ui) {
                        picked = Some(fix);
                    }
                }
                if is_broken {
                    ui.separator();
                    ui.weak("The last working version keeps running.");
                }
            });
        });
        match picked {
            Some(Fix::GoTo(about)) => self.go_to_problem(about),
            Some(Fix::GoToSource(name)) => {
                self.go(Workspace::Video);
                self.selection = Selection::Source(name);
            }
            Some(Fix::StopIdentify) => self.identify = false,
            Some(Fix::GoToOutput) => self.go(Workspace::Show),
            None => {}
        }
    }

    /// Brings up whatever has to change, where it can be changed.
    pub(super) fn go_to_problem(&mut self, about: Subject) {
        match about {
            // Brightness and frame rate.
            Subject::Project => self.go(Workspace::Show),
            Subject::Fixtures(fixtures) => {
                self.go(Workspace::Patch);
                // Nothing may hide them.
                self.sheet.show_everything();
                self.patch_view = PatchView::Sheet;
                self.selection = Selection::Fixtures(fixtures.into_iter().collect());
                self.check_selection();
                self.reveal_selection();
            }
            Subject::Placing(fixtures) => {
                self.go(Workspace::Stage);
                self.canvas.fit();
                self.selection = Selection::Fixtures(fixtures.into_iter().collect());
            }
            Subject::Group(i) => {
                self.go(Workspace::Stage);
                self.selection = Selection::Group(i);
            }
            Subject::Profile(name) => {
                self.open_profile(&name, 0);
            }
            Subject::Zones => self.go(Workspace::Video),
            Subject::Zone(i) => {
                self.go(Workspace::Video);
                self.selection = Selection::Zone(i);
            }
            Subject::Nodes => self.go_to_nodes(None),
            Subject::Node(i) => self.go_to_nodes(Some(i)),
        }
        self.check_selection();
    }

    // --- What each of them consists of

    /// The settings for how things are shown, which differ.
    pub(super) fn tools(&mut self, ui: &mut Ui) {
        match self.workspace {
            Workspace::Patch => {
                self.add_button(ui);
                ui.separator();
                for (view, name) in [
                    (PatchView::Sheet, "Fixture sheet"),
                    (PatchView::Universes, "Universes"),
                    (PatchView::Nodes, "Nodes"),
                ] {
                    if ui
                        .selectable_value(&mut self.patch_view, view, name)
                        .changed()
                    {
                        self.universe_view.cancel();
                        self.reveal_selection();
                    }
                }
                if self.has_grids() {
                    ui.separator();
                    self.universe_view.toolbar(ui);
                }
            }
            Workspace::Stage => {
                self.add_button(ui);
                skip_list(ui);
                self.canvas.toolbar(ui);
                // How it looks, away from what changes the rig.
                at_right(ui, |ui| {
                    // At the very end, which is where Show has it too.
                    self.canvas.picture_slider(ui);
                    ui.separator();
                    let sheet = ui.toggle_value(&mut self.position_sheet, "Position sheet");
                    if sheet.changed() {
                        self.canvas.keep_fitted();
                    }
                });
            }
            Workspace::Video => {
                skip_list(ui);
                self.canvas.toolbar(ui);
            }
            Workspace::Profiles => {
                skip_list(ui);
                self.profile.canvas.toolbar(ui);
            }
            Workspace::Show => {
                at_right(ui, |ui| self.live.picture_slider(ui));
            }
        }
    }

    pub(super) fn add_button(&mut self, ui: &mut Ui) {
        let button = ui.button("Add fixtures");
        if button.on_hover_text("A").clicked() {
            self.start_insert(None);
        }
    }

    pub(super) fn show_workspace(&mut self, ui: &mut Ui) {
        match self.workspace {
            Workspace::Patch if self.has_nodes() => {
                Panel::left("node list")
                    .default_size(LIST)
                    .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill))
                    .show(ui, |ui| self.list_nodes(ui));
                Panel::right("inspector")
                    .default_size(300.0)
                    .frame(style::panel(ui))
                    .show(ui, |ui| self.inspect_node(ui));
                CentralPanel::default()
                    .frame(style::panel(ui))
                    .show(ui, |ui| self.node_ports(ui));
            }
            Workspace::Patch => {
                self.inspector_panel(ui);
                match self.patch_view {
                    PatchView::Sheet => {
                        CentralPanel::default()
                            .frame(style::panel(ui))
                            .show(ui, |ui| self.sheet(ui));
                    }
                    PatchView::Universes => {
                        CentralPanel::no_frame().show(ui, |ui| self.show_universes(ui));
                    }
                    PatchView::Nodes => {}
                }
            }
            Workspace::Stage => {
                Panel::left("stage parts")
                    .default_size(LIST)
                    .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill))
                    .show(ui, |ui| self.stage_parts(ui));
                self.inspector_panel(ui);
                if self.position_sheet {
                    Panel::bottom("position sheet")
                        .resizable(true)
                        .default_size(240.0)
                        .frame(style::panel(ui))
                        .show(ui, |ui| self.sheet(ui));
                }
                CentralPanel::no_frame().show(ui, |ui| self.show_canvas(ui));
            }
            Workspace::Video => {
                Panel::left("video parts")
                    .default_size(LIST)
                    .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill))
                    .show(ui, |ui| self.video_parts(ui));
                self.inspector_panel(ui);
                CentralPanel::no_frame().show(ui, |ui| self.show_canvas(ui));
            }
            Workspace::Profiles => {
                Panel::left("profiles")
                    .default_size(LIST)
                    .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill))
                    .show(ui, |ui| self.profile_library(ui));
                self.inspector_panel(ui);
                CentralPanel::no_frame().show(ui, |ui| self.show_profile(ui));
            }
            Workspace::Show => {
                Panel::right("running")
                    .default_size(300.0)
                    .frame(style::panel(ui))
                    .show(ui, |ui| self.running(ui));
                CentralPanel::no_frame().show(ui, |ui| self.show_live(ui));
            }
        }
    }

    fn inspector_panel(&mut self, ui: &mut Ui) {
        // Wide enough for whatever gets selected. If it had to grow, everything
        // beside it would move while it is being dragged.
        Panel::right("inspector")
            .default_size(300.0)
            .frame(style::panel(ui))
            .show(ui, |ui| {
                if self.has_grids() {
                    self.universe_receivers(ui);
                    style::divide(ui);
                }
                self.inspector(ui);
            });
    }

    /// Everything to know and do while a show runs.
    fn running(&mut self, ui: &mut Ui) {
        ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            heading(ui, "Show");
            self.master(ui);
            if self.document.build.patch.is_err() {
                ui.weak("Fix the errors for Master to take effect.");
            }
            ui.add_space(6.0);
            let (text, fill) = match self.blackout {
                true => ("End blackout", ERROR.gamma_multiply(0.6)),
                false => ("Blackout", ui.visuals().widgets.inactive.weak_bg_fill),
            };
            let size = egui::vec2(ui.available_width(), 44.0);
            let button = Button::new(style::medium(text).size(14.0)).fill(fill);
            if ui.add_sized(size, button).on_hover_text("B").clicked() {
                self.blackout = !self.blackout;
            }
            ui.add_space(6.0);
            ui.checkbox(&mut self.output, "Send to nodes");

            let project = self.document.project.clone();
            let performance = lock(&self.shared.status).performance.clone();
            section(ui, "Sources");
            for name in project.sources.keys() {
                state_line(ui, name, &self.source_state(name));
            }
            section(ui, "Nodes");
            if project.nodes.is_empty() {
                ui.weak("None");
            }
            for node in &project.nodes {
                state_line(ui, &node.name, &self.node_state(node));
            }
            self.frame_rate(ui);
            if !performance.is_empty() {
                section(ui, "Performance");
                ui.weak(&performance);
            }
        });
    }

    /// How often everything is sent, which the engine takes in as it starts.
    fn frame_rate(&mut self, ui: &mut Ui) {
        section(ui, "Output");
        let project = self.document.project.clone();
        stack(ui, "engine", |ui| {
            title(ui, "Frame rate");
            let mut fps = project.fps as f32;
            if let Some(r) = drag(ui, &mut fps, 0.5, " fps") {
                let fps = fps.clamp(1.0, 240.0);
                self.document
                    .edit(Some(r.id), |d| edit::set(d, &[], "fps", edit::number(fps)));
            }
        });
        if (project.fps - self.started_fps).abs() > 0.001 {
            ui.colored_label(WARNING, "Restart Craptrix to use this.");
        }
    }

    /// The brightness of the whole rig.
    fn master(&mut self, ui: &mut Ui) {
        use super::{
            edit,
            fields::{add_labelled, title},
            math::evaluate,
        };
        title(ui, "Master");
        ui.scope(|ui| {
            // With exactly the room that the longest number takes. Any less, and the
            // panel would grow to fit, again and again.
            let font = egui::TextStyle::Button.resolve(ui.style());
            let longest = ui
                .painter()
                .layout_no_wrap("100.0 %".to_owned(), font, Color32::WHITE);
            let spacing = ui.spacing_mut();
            let number = (longest.size().x + 2.0 * spacing.button_padding.x).ceil();
            spacing.interact_size.x = number;
            let room = number + spacing.item_spacing.x;
            ui.spacing_mut().slider_width = (ui.available_width() - room).max(60.0);
            let mut percent = self.document.project.brightness * 100.0;
            let slider = egui::Slider::new(&mut percent, 0.0..=100.0)
                // Looking at more than that from the file mustn't change it.
                .clamping(egui::SliderClamping::Edits)
                .max_decimals(1)
                .custom_parser(|text| evaluate(text.trim().trim_end_matches('%')))
                .suffix(" %");
            let r = add_labelled(ui, slider);
            if r.changed() {
                let v = (percent / 100.0).clamp(0.0, 1.0);
                self.document.edit(Some(r.id), |d| {
                    edit::set_unless_default(d, &[], "brightness", edit::number(v), v == 1.0);
                });
            }
        });
    }
}

/// Something that runs, and how it is doing. What is wrong can take more room.
fn state_line(ui: &mut Ui, name: &str, state: &State) {
    ui.horizontal(|ui| {
        ui.label(name);
        at_right(ui, |ui| {
            if let Some(color) = state.dot {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(6.0, 6.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 3.0, color);
            }
            if !state.is_bad() {
                ui.label(state.colored().size(11.0));
            }
        });
    });
    if state.is_bad() {
        ui.label(state.colored().size(11.0));
    }
}

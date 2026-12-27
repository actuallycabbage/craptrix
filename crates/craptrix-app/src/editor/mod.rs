//! The 2D patch editor.

mod addressing;
mod canvas;
mod clipboard;
mod document;
mod edit;
mod fields;
mod files;
mod groups;
#[cfg(test)]
mod groups_tests;
mod import;
mod insert;
mod inspector;
mod items;
mod math;
mod menu;
mod nodes;
mod place;
mod placing;
mod ports;
mod profile;
mod recovery;
mod rig;
mod sheet;
#[cfg(test)]
mod tests;
mod transform;
mod universes;
mod workspace;

use std::{
    collections::{BTreeSet, HashMap},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Sender},
    },
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

use anyhow::{Result, anyhow};
use craptrix_core::{
    arrange,
    patch::{Build, Patch},
};
use craptrix_gpu::GpuContext;
use craptrix_output::{
    discovery::Discovery,
    network::{Network, networks},
};
use eframe::egui::{
    self, Color32, Context, Key, KeyboardShortcut, Modifiers, Panel, RichText, TextureHandle,
    TextureOptions, Ui, ViewportCommand,
};

use self::{
    canvas::Canvas,
    document::Document,
    files::{Leaving, Lost, Naming, Opening, Picking},
    groups::Draft,
    import::Import,
    insert::Insert,
    place::Target,
    placing::Placing,
    profile::ProfileView,
    sheet::Sheet,
    universes::UniverseView,
    workspace::{PatchView, Workspace},
};
use crate::{
    engine::{self, Shared, lock},
    show::Show,
};

const REDRAW: Duration = Duration::from_millis(33);
const DISK_CHECK: Duration = Duration::from_millis(500);
/// The most that a crash can lose.
const KEEP: Duration = Duration::from_secs(2);
const ERROR: Color32 = Color32::from_rgb(240, 100, 90);
const WARNING: Color32 = Color32::from_rgb(230, 180, 80);

const QUIT: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Q);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);
const DUPLICATE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::D);
const GROUP: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::G);
const UNGROUP: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::G);
const SELECT_ALL: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::A);

/// Opens the editor window, with the show running behind it, until closed.
pub fn run(path: &Path, output: bool, quit: Arc<AtomicBool>) -> Result<()> {
    let document = Document::open(path)?;
    let gpu = GpuContext::headless()?;
    let engine = Engine::start(&gpu, &document, output)?;

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1360.0, 860.0])
            .with_min_inner_size([800.0, 500.0]),
        ..Default::default()
    };
    // The default menu's Quit ends the program on the spot, without asking
    // about unsaved edits. We handle Cmd+Q ourselves.
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::EventLoopBuilderExtMacOS;
        options.event_loop_builder = Some(Box::new(|builder| {
            builder.with_default_menu(false);
        }));
    }
    // The window gets a GPU device of its own. If it shared the engine's, any
    // frame that started during a resize would bring the program down.
    eframe::run_native(
        "Craptrix",
        options,
        Box::new(move |cc| {
            fields::set_colors(&cc.egui_ctx);
            let mut editor = Editor::new(document, engine, output, quit);
            if let Some(memory) = workspace::memory_file() {
                if let Some(last) = workspace::recall(&memory, &editor.document.path) {
                    editor.go(last);
                }
                editor.memory = Some(memory);
                editor.note_recent();
            }
            editor.look_for_lost();
            if editor.lost.is_none() {
                editor.look_for_untitled();
            }
            #[cfg(target_os = "macos")]
            {
                editor.menu = Some(menu::MenuBar::new(&cc.egui_ctx)?);
            }
            Ok(Box::new(editor))
        }),
    )
    .map_err(|e| anyhow!("the editor window failed: {e}"))
}

/// What to run to begin with. Errors in the project are for the editor to show
/// and fix.
fn starting_show(document: &Document) -> Show {
    document.show().unwrap_or_else(|| Show {
        fps: if (1.0..=240.0).contains(&document.project.fps) {
            document.project.fps
        } else {
            40.0
        },
        sources: document.project.sources.clone(),
        patch: Arc::new(Patch::default()),
    })
}

/// The show as it should go out.
fn as_sent(show: &Show, output: bool, blackout: bool) -> Show {
    let mut show = show.clone();
    if blackout {
        show.patch = Arc::new(show.patch.blacked_out());
    }
    if !output {
        Arc::make_mut(&mut show.patch).outputs.clear();
    }
    show
}

/// The show, running on its own thread. Dropping this stops it, which leaves
/// the lights dark.
pub struct Engine {
    gpu: GpuContext,
    shared: Arc<Shared>,
    updates: Sender<Show>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<Result<()>>>,
}

impl Engine {
    pub fn start(gpu: &GpuContext, document: &Document, output: bool) -> Result<Self> {
        Self::start_after(gpu, document, output, None)
    }

    /// Takes over from another one. Its lights go out before these come on,
    /// which takes a while, so that isn't waited for here.
    fn replace(&mut self, document: &Document) -> Result<()> {
        self.stop.store(true, Ordering::Relaxed);
        let old = self.thread.take();
        *self = Self::start_after(&self.gpu, document, false, old)?;
        Ok(())
    }

    fn start_after(
        gpu: &GpuContext,
        document: &Document,
        output: bool,
        old: Option<JoinHandle<Result<()>>>,
    ) -> Result<Self> {
        let show = as_sent(&starting_show(document), output, false);
        let shared = Arc::new(Shared::new(&show, true));
        let stop = Arc::new(AtomicBool::new(false));
        let (updates, inbox) = mpsc::channel();
        let thread = thread::Builder::new().name("engine".into()).spawn({
            let (gpu, shared, stop) = (gpu.clone(), shared.clone(), stop.clone());
            move || {
                if let Some(old) = old {
                    finish(old);
                }
                // Something else may have been opened in the meantime.
                if stop.load(Ordering::Relaxed) {
                    return Ok(());
                }
                engine::run(&gpu, show, &inbox, &shared, &stop)
            }
        })?;
        Ok(Self {
            gpu: gpu.clone(),
            shared,
            updates,
            stop,
            thread: Some(thread),
        })
    }

    /// Why it stopped by itself, reported once.
    fn failure(&mut self) -> Option<String> {
        let thread = self.thread.take_if(|t| t.is_finished())?;
        Some(match thread.join() {
            Ok(Ok(())) => "the engine stopped".into(),
            Ok(Err(e)) => format!("the engine stopped: {e:#}"),
            Err(_) => "the engine crashed".into(),
        })
    }

    fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(thread) = self.thread.take() {
            finish(thread);
        }
    }
}

fn finish(engine: JoinHandle<Result<()>>) {
    if !matches!(engine.join(), Ok(Ok(()))) {
        eprintln!("The engine did not stop cleanly.");
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop();
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Selection {
    #[default]
    None,
    /// By index into the project's fixtures.
    Fixtures(BTreeSet<usize>),
    Group(usize),
    Zone(usize),
    Source(String),
    /// Shown in place of the rig.
    Profile(String),
    /// Names a line in the list of nodes. Which of them is open is kept apart,
    /// as fixtures stay selected meanwhile.
    Node(usize),
}

impl Selection {
    pub fn fixture(i: usize) -> Self {
        Self::Fixtures(BTreeSet::from([i]))
    }

    pub fn has_fixture(&self, i: usize) -> bool {
        match self {
            Self::Fixtures(set) => set.contains(&i),
            _ => false,
        }
    }

    pub fn toggle_fixture(&mut self, i: usize) {
        if let Self::Fixtures(set) = self {
            if !set.remove(&i) {
                set.insert(i);
            }
            if set.is_empty() {
                *self = Self::None;
            }
        } else {
            *self = Self::fixture(i);
        }
    }
}

pub struct Editor {
    pub document: Document,
    /// What the window is called now.
    titled: String,
    workspace: Workspace,
    /// To go to once this frame is done.
    switching: Option<Workspace>,
    /// A file that remembers the workspace for next time.
    memory: Option<PathBuf>,
    /// Projects that were open lately.
    recent: Vec<PathBuf>,
    #[cfg(target_os = "macos")]
    menu: Option<menu::MenuBar>,
    /// From the menus, for the next frame to do.
    picked: Vec<menu::Command>,
    pub selection: Selection,
    listed: rig::Listed,
    /// What is being renamed in a list.
    renaming: Option<rig::Renaming>,
    /// Whether fixtures and zones keep their proportions when resized.
    keep_shape: bool,
    /// The sizes that a drag on a field began with.
    sizing: Option<(egui::Id, Vec<[f32; 2]>)>,
    /// What was last selected on each side: fixtures, video and profiles.
    parked: [Selection; 3],
    engine: Engine,
    shared: Arc<Shared>,
    /// The last version of the project without errors.
    running: Show,
    /// The revision, output setting and blackout that the engine has.
    sent: (u64, bool, bool),
    /// The video of each source, and the picture it was made from.
    textures: HashMap<String, (TextureHandle, Arc<Vec<u8>>)>,
    /// The last colours that came in, and the pixels they are for.
    lit: (Arc<Build>, Arc<Vec<[f32; 4]>>),
    canvas: Canvas,
    /// The view while running, which has nothing to do with the other.
    live: Canvas,
    profile: ProfileView,
    sheet: Sheet,
    insert: Option<Insert>,
    /// The profile that was picked there last.
    last_added: Option<String>,
    /// What clicking on the stage adds, instead of selecting.
    placing: Option<Placing>,
    /// Where the next thing pasted goes, if not at the pointer.
    pasting_at: Option<(Option<glam::Vec2>, Instant)>,
    import: Option<Import>,
    universe_view: UniverseView,
    patch_view: PatchView,
    /// Whether the stage has its sheet pulled up.
    position_sheet: bool,
    /// The node whose ports are on show.
    node: usize,
    ports: ports::PortsView,
    output: bool,
    blackout: bool,
    identify: bool,
    /// The last thing that went wrong, until dismissed.
    message: Option<String>,
    disk_checked: Instant,
    networks: Vec<Network>,
    /// Looks for nodes while they are on show.
    discovery: Discovery,
    /// Set from outside, by Ctrl-C.
    quit: Arc<AtomicBool>,
    /// What waits for an answer about unsaved edits.
    asking: Option<Leaving>,
    naming: Option<Naming>,
    /// Edits that a crash has left behind, and what to do with them.
    lost: Option<Lost>,
    /// When unsaved edits were last kept, and whether that failed.
    kept: (Instant, bool),
    /// The frame rate that the engine runs at.
    started_fps: f64,
    opening: Option<Opening>,
    picking: Option<Picking>,
    may_close: bool,
}

impl Editor {
    pub fn new(document: Document, engine: Engine, output: bool, quit: Arc<AtomicBool>) -> Self {
        let started_fps = starting_show(&document).fps;
        Self {
            sent: (document.revision, output, false),
            running: starting_show(&document),
            workspace: Workspace::Stage,
            switching: None,
            memory: None,
            recent: Vec::new(),
            #[cfg(target_os = "macos")]
            menu: None,
            picked: Vec::new(),
            lit: (document.build.clone(), Arc::default()),
            document,
            titled: String::new(),
            selection: Selection::None,
            listed: rig::Listed::default(),
            renaming: None,
            keep_shape: false,
            sizing: None,
            parked: Default::default(),
            shared: engine.shared.clone(),
            engine,
            textures: HashMap::new(),
            canvas: Canvas::default(),
            live: Canvas::default(),
            profile: ProfileView::default(),
            sheet: Sheet::default(),
            insert: None,
            last_added: None,
            placing: None,
            pasting_at: None,
            import: None,
            universe_view: UniverseView::default(),
            patch_view: PatchView::default(),
            position_sheet: false,
            node: 0,
            ports: Default::default(),
            output,
            blackout: false,
            identify: false,
            message: None,
            disk_checked: Instant::now(),
            networks: networks().unwrap_or_default(),
            discovery: Discovery::default(),
            quit,
            asking: None,
            naming: None,
            lost: None,
            kept: (Instant::now(), false),
            started_fps,
            opening: None,
            picking: None,
            may_close: false,
        }
    }

    /// The one in the middle of the window.
    fn active_canvas(&mut self) -> &mut Canvas {
        match self.workspace {
            Workspace::Profiles => &mut self.profile.canvas,
            Workspace::Show => &mut self.live,
            _ => &mut self.canvas,
        }
    }

    /// Edits and undo can leave the selection pointing at nothing.
    fn check_selection(&mut self) {
        let project = &self.document.project;
        let profiles = &self.document.profiles;
        let check = |selection: &mut Selection| {
            let valid = match selection {
                Selection::None => true,
                Selection::Fixtures(set) => {
                    set.retain(|i| *i < project.fixtures.len());
                    !set.is_empty()
                }
                Selection::Group(i) => *i < project.groups.len(),
                Selection::Zone(i) => *i < project.zones.len(),
                Selection::Source(name) => project.sources.contains_key(name),
                Selection::Profile(name) => profiles.contains_key(name),
                Selection::Node(_) => false,
            };
            if !valid {
                *selection = Selection::None;
            }
        };
        self.parked.iter_mut().for_each(check);
        check(&mut self.selection);
        match self.workspace {
            // The patch has fixtures, and nothing to say about groups.
            Workspace::Patch if matches!(self.selection, Selection::Group(_)) => {
                let fixtures = 0..project.fixtures.len();
                let inside: BTreeSet<usize> = fixtures.filter(|i| self.is_selected(*i)).collect();
                self.selection = match inside.is_empty() {
                    true => Selection::None,
                    false => Selection::Fixtures(inside),
                };
            }
            // There is always one open.
            Workspace::Profiles if self.selection == Selection::None => {
                if let Some(name) = self.document.profiles.keys().next() {
                    self.selection = Selection::Profile(name.clone());
                }
            }
            _ => {}
        }
    }

    pub fn delete_selection(&mut self) {
        self.delete(false);
    }

    /// `keep_gaps` leaves the spots of arranged fixtures empty.
    pub fn delete(&mut self, keep_gaps: bool) {
        if self.workspace == Workspace::Profiles {
            // Deleting a whole profile takes its own button.
            return self.delete_point();
        }
        let project = self.document.project.clone();
        match std::mem::take(&mut self.selection) {
            Selection::None | Selection::Profile(_) | Selection::Node(_) => {}
            Selection::Fixtures(set) => {
                let fixtures = Vec::from_iter(set);
                self.document.edit(None, |d| {
                    Draft::new(d, &project).delete(&fixtures, keep_gaps);
                });
            }
            Selection::Group(i) => self
                .document
                .edit(None, |d| Draft::new(d, &project).delete_group(i)),
            Selection::Zone(i) => self
                .document
                .edit(None, |d| edit::remove(d, &[], "zones", i)),
            Selection::Source(name) => self
                .document
                .edit(None, |d| edit::unset(d, &[edit::At::Key("sources")], &name)),
        }
    }

    /// Leaves everything in the group where it is.
    pub fn ungroup(&mut self) {
        let Selection::Group(i) = self.selection else {
            return;
        };
        let project = self.document.project.clone();
        let members = arrange::members(&project, &project.groups[i].name);
        self.document
            .edit(None, |d| Draft::new(d, &project).dissolve(i));
        self.selection = match members.is_empty() {
            true => Selection::None,
            false => Selection::Fixtures(members.into_iter().collect()),
        };
    }

    pub fn duplicate_selection(&mut self) {
        match self.selection.clone() {
            Selection::Profile(name) => return self.duplicate_profile(&name),
            Selection::Source(name) => return self.duplicate_source(&name),
            _ => {}
        }
        let project = self.document.project.clone();
        // The patch has nothing to say about groups.
        let whole = match self.workspace {
            Workspace::Patch => Vec::new(),
            _ => Target::whole(&self.selection, &project),
        };
        if whole.iter().any(|t| !matches!(t, Target::Fixture(_))) {
            return self.duplicate_aside();
        }
        let Selection::Fixtures(set) = &self.selection else {
            return;
        };
        let fixtures: Vec<usize> = set.iter().copied().collect();
        let mut copies = Vec::new();
        self.document.edit(None, |d| {
            copies = Draft::new(d, &project).duplicate(&fixtures);
        });
        self.selection = Selection::Fixtures(copies.into_iter().collect());
    }

    /// Whether a fixture is selected, by itself or as part of a group.
    pub fn is_selected(&self, i: usize) -> bool {
        let project = &self.document.project;
        match self.rig_selection() {
            Selection::Group(g) => {
                let group = project.fixtures[i].group.as_deref();
                place::is_inside(project, group, &project.groups[*g].name)
            }
            selection => selection.has_fixture(i),
        }
    }

    fn shortcuts(&mut self, ctx: &Context) {
        // It covers everything that they are about.
        if self.insert.is_some()
            || self.import.is_some()
            || self.asking.is_some()
            || self.naming.is_some()
            || self.lost.is_some()
            || self.opening.is_some()
            || self.picking.is_some()
        {
            return;
        }
        if ctx.input_mut(|i| i.consume_shortcut(&SAVE)) {
            self.save_then(ctx, None);
        }
        self.workspace_shortcuts(ctx);
        // In a text field, these belong to the text. Buttons and sliders can
        // have the keyboard as well, but have no use for them.
        if ctx.text_edit_focused() {
            return;
        }
        // The longer shortcut has to come first, as undo is part of redo.
        if ctx.input_mut(|i| i.consume_shortcut(&REDO)) {
            self.document.redo();
        }
        if ctx.input_mut(|i| i.consume_shortcut(&UNDO)) {
            self.document.undo();
        }
        // An open menu has letters of its own, and Escape closes it.
        if egui::Popup::is_any_open(ctx) {
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        let has_fixtures = matches!(self.workspace, Workspace::Patch | Workspace::Stage);
        if has_fixtures && pressed(Key::A) {
            // Or it would be the first thing typed in there.
            ctx.input_mut(|i| i.events.retain(|e| !matches!(e, egui::Event::Text(_))));
            self.start_insert(None);
            return;
        }
        if pressed(Key::I) {
            self.identify = !self.identify;
        }
        let zoom_to = KeyboardShortcut::new(Modifiers::SHIFT, Key::F);
        if ctx.input_mut(|i| i.consume_shortcut(&zoom_to)) {
            let points = self.selected_points();
            if !points.is_empty() && matches!(self.workspace, Workspace::Stage | Workspace::Video) {
                self.canvas.zoom_to(&points);
            }
        }
        if pressed(Key::Plus) || pressed(Key::Equals) {
            self.active_canvas().zoom(canvas::ZOOM_STEP);
        }
        if pressed(Key::Minus) {
            self.active_canvas().zoom(1.0 / canvas::ZOOM_STEP);
        }
        if pressed(Key::F) {
            if self.has_grids() {
                self.universe_view.size = None;
            } else {
                self.active_canvas().fit();
            }
        }
        if self.has_nodes() {
            self.port_shortcuts(ctx);
            return;
        }
        let pressed = |key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, key));
        if pressed(Key::Escape)
            && self.renaming.take().is_none()
            && self.placing.take().is_none()
            && !self.universe_view.cancel()
            && self.profile.point.take().is_none()
            && self.workspace != Workspace::Profiles
        {
            self.selection = Selection::None;
        }
        // Nothing else can be selected or moved in the others.
        match self.workspace {
            Workspace::Patch | Workspace::Stage | Workspace::Video | Workspace::Profiles => {}
            Workspace::Show if pressed(Key::B) => {
                self.blackout = !self.blackout;
                return;
            }
            Workspace::Show => return,
        }
        if ctx.input_mut(|i| i.consume_shortcut(&DUPLICATE)) {
            self.duplicate_selection();
        }
        if self.workspace != Workspace::Profiles {
            self.clipboard_events(ctx);
        }
        if self.workspace == Workspace::Stage {
            if ctx.input_mut(|i| i.consume_shortcut(&UNGROUP)) {
                self.ungroup();
            }
            if ctx.input_mut(|i| i.consume_shortcut(&GROUP))
                && matches!(self.selection, Selection::Fixtures(_))
            {
                self.add_group();
            }
            if let Some(placing) = &mut self.placing {
                if pressed(Key::R) {
                    placing.turn();
                }
                if pressed(Key::ArrowUp) {
                    placing.more(1);
                }
                if pressed(Key::ArrowDown) {
                    placing.more(-1);
                }
            }
        }
        let has_fixtures = matches!(self.workspace, Workspace::Patch | Workspace::Stage);
        if has_fixtures && ctx.input_mut(|i| i.consume_shortcut(&SELECT_ALL)) {
            let all = 0..self.document.project.fixtures.len();
            self.selection = Selection::Fixtures(all.collect());
            self.check_selection();
        }
        if pressed(Key::Delete) || pressed(Key::Backspace) {
            self.delete_selection();
        }
        for (key, right, up) in [
            (Key::ArrowLeft, -1.0, 0.0),
            (Key::ArrowRight, 1.0, 0.0),
            (Key::ArrowUp, 0.0, 1.0),
            (Key::ArrowDown, 0.0, -1.0),
        ] {
            if !pressed(key) {
                continue;
            }
            if self.workspace != Workspace::Patch {
                self.nudge(glam::Vec2::new(right, up));
            } else if self.has_grids() {
                self.nudge_address(right as i64, -up as i64);
            } else if up != 0.0 {
                self.step_row(up < 0.0);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            self.workspace_tabs(ui);
            ui.separator();
            ui.toggle_value(&mut self.identify, "Identify")
                .on_hover_text("Flash the selection (I)");
            // Easy to forget about, from anywhere else.
            if self.blackout && self.workspace != Workspace::Show {
                let button = egui::Button::new(RichText::new("End blackout").color(ERROR));
                if ui.add(button).clicked() {
                    self.blackout = false;
                }
            }
            self.problem_menu(ui);
            let right = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(right, |ui| self.status(ui));
        });
    }

    /// What the window is called, which is the only place that names the
    /// project.
    fn title(&self) -> String {
        let name = self.document.name();
        match self.document.is_dirty() {
            true => format!("Craptrix - {name} — Edited"),
            false => format!("Craptrix - {name}"),
        }
    }

    fn status(&self, ui: &mut Ui) {
        let performance = lock(&self.shared.status).performance.clone();
        if let Some(rate) = performance.split(',').next().filter(|r| !r.is_empty()) {
            ui.weak(rate).on_hover_text(&performance);
        }
    }

    /// Things that need attention, above everything else.
    fn banners(&mut self, ui: &mut Ui) {
        if self.document.has_conflict() {
            ui.horizontal_wrapped(|ui| {
                let names = self.document.conflicting_names();
                ui.colored_label(WARNING, format!("{names} changed on disk."));
                if ui.button("Load it").clicked() {
                    self.document.resolve_conflict(true);
                }
                if ui.button("Keep my edits").clicked() {
                    self.document.resolve_conflict(false);
                }
            });
        }
        if let Some(message) = &self.message {
            let mut dismissed = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ERROR, message);
                dismissed = ui.button("Dismiss").clicked();
            });
            if dismissed {
                self.message = None;
            }
        }
    }

    /// Uploads whatever new pictures the engine has made.
    fn update_textures(&mut self, ctx: &Context) {
        let previews = lock(&self.shared.previews).clone();
        self.textures.retain(|name, _| previews.contains_key(name));
        for (name, preview) in previews {
            let image = || {
                let size = [preview.size.0 as usize, preview.size.1 as usize];
                egui::ColorImage::from_rgba_premultiplied(size, &preview.rgba)
            };
            match self.textures.get_mut(&name) {
                Some((_, shown)) if Arc::ptr_eq(shown, &preview.rgba) => {}
                Some((texture, shown)) => {
                    texture.set(image(), TextureOptions::LINEAR);
                    *shown = preview.rgba;
                }
                None => {
                    let texture = ctx.load_texture(&name, image(), TextureOptions::LINEAR);
                    self.textures.insert(name, (texture, preview.rgba));
                }
            }
        }
    }

    /// Passes on whatever changed this frame.
    fn update_engine(&mut self) {
        let wanted = (self.document.revision, self.output, self.blackout);
        if self.sent != wanted {
            let new = self.document.show();
            // Turning things off has to work even while there are errors.
            let switched = (self.sent.1, self.sent.2) != (wanted.1, wanted.2);
            if new.is_some() || switched {
                self.running = new.unwrap_or_else(|| self.running.clone());
                let show = as_sent(&self.running, self.output, self.blackout);
                // Fails only once the engine has stopped, which is reported
                // below.
                let _ = self.engine.updates.send(show);
            }
            self.sent = wanted;
        }
        if let Some(failure) = self.engine.failure() {
            self.message = Some(format!("{failure}. Save, then restart Craptrix."));
        }
        let flashing = if self.identify {
            let fixtures = self.document.build.fixtures.iter();
            fixtures
                .filter(|f| self.is_selected(f.entry))
                .map(|f| f.pixels.clone())
                .collect()
        } else {
            Vec::new()
        };
        *lock(&self.shared.identify) = flashing;
    }
}

impl eframe::App for Editor {
    /// Everything that has to go on while the window is hidden.
    fn logic(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        if self.quit.swap(false, Ordering::Relaxed) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        if self.disk_checked.elapsed() >= DISK_CHECK {
            self.document.check_disk();
            self.networks = networks().unwrap_or_default();
            self.disk_checked = Instant::now();
        }
        if self.kept.0.elapsed() >= KEEP {
            self.keep_edits();
        }
        let title = self.title();
        if self.titled != title {
            ctx.send_viewport_cmd(ViewportCommand::Title(title.clone()));
            self.titled = title;
        }
        self.check_selection();
        self.update_engine();
        self.discover();
        ctx.request_repaint_after(REDRAW);
    }

    fn on_exit(&mut self) {
        // Logging out, or Quit in the Dock, gives us no chance to ask.
        match self.may_close {
            true => self.document.forget_kept(),
            false => self.keep_edits(),
        }
        self.note_workspace();
        // The process may end right after this, without dropping anything.
        self.engine.stop();
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.menus(&ctx);
        if ctx.input_mut(|i| i.consume_shortcut(&QUIT)) {
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
        self.check_picked(&ctx);
        self.closing(&ctx);
        self.naming_window(&ctx);
        self.lost_window(&ctx);
        self.opening_window(&ctx);
        if self.asking.is_none() {
            self.shortcuts(&ctx);
        }
        self.check_selection();
        self.update_textures(&ctx);
        self.keep_colors();
        self.drag_universes(ui);

        Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(2.0);
            self.toolbar(ui);
            self.banners(ui);
            ui.add_space(2.0);
        });
        Panel::top("tools").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| self.tools(ui));
            ui.add_space(4.0);
        });
        self.show_workspace(ui);

        self.insert_window(&ctx);
        self.dropped_files(&ctx);
        if self.workspace == Workspace::Profiles {
            self.import_window(&ctx);
        }
        if let Some(workspace) = self.switching.take() {
            self.go(workspace);
        }

        if !ctx.input(|i| i.pointer.any_down()) {
            self.sizing = None;
        }
        if !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            self.document.finish_edit();
        }
    }
}

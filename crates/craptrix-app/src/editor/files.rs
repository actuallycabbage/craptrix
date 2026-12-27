//! Starting, opening and saving projects, one at a time in the same window.

use std::{
    fs,
    path::{Path, PathBuf},
    pin::Pin,
    sync::mpsc::{self, Receiver, TryRecvError},
    task::{self, Poll, Waker},
    thread,
    time::{Duration, Instant},
};

use anyhow::Result;
use eframe::egui::{Color32, Context, Frame, Id, Key, Modal, Modifiers, TextEdit, ViewportCommand};
use toml_edit::{Array, DocumentMut};

use super::{
    Editor, Selection,
    canvas::Drag,
    document::Document,
    fields::{self, add_labelled, at_right, danger, primary, stack},
    profile::ProfileView,
    recovery::{self, Found},
    starting_show, workspace,
    workspace::Workspace,
};

const MAX_RECENT: usize = 10;
/// How long opening a project takes before it is worth mentioning.
const SLOW: Duration = Duration::from_millis(200);

/// What to do once unsaved edits have been seen to.
#[derive(Clone, Debug, PartialEq)]
pub enum Leaving {
    Quit,
    New,
    /// Asks which one.
    Open,
    OpenThis(PathBuf),
}

/// The project's name, while it is being typed.
pub struct Naming {
    text: String,
    /// It is for a new project, which starts once this is done.
    starts: bool,
}

/// Edits that a crash has left behind, until it is decided what to do with them.
pub struct Lost {
    found: Found,
    /// Their project was never saved.
    is_untitled: bool,
}

/// The system's file dialog, while it is up. Everything else goes on meanwhile.
pub struct Picking {
    answer: Pin<Box<dyn Future<Output = Option<PathBuf>>>>,
    purpose: Purpose,
}

pub enum Purpose {
    Open,
    Gdtf,
    /// And what to do after that.
    Save(Option<Leaving>),
}

/// A project that is being read.
pub struct Opening {
    name: String,
    document: Receiver<Result<Document>>,
    since: Instant,
}

/// What to suggest for the file of a new project.
fn file_name_for(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| {
            if "/\\:".contains(c) || c.is_control() {
                '-'
            } else {
                c
            }
        })
        .collect();
    match name.trim_start_matches('.') {
        "" => "project.toml".to_owned(),
        name => format!("{name}.toml"),
    }
}

/// The projects that were open last, newest first, without any that are gone.
pub fn recent(file: &Path) -> Vec<PathBuf> {
    let text = fs::read_to_string(file).unwrap_or_default();
    let doc: DocumentMut = text.parse().unwrap_or_default();
    let list = doc.get("projects").and_then(|list| list.as_array());
    let paths = list.into_iter().flatten().filter_map(|path| path.as_str());
    paths.map(PathBuf::from).filter(|p| p.exists()).collect()
}

fn write_recent(file: &Path, paths: &[PathBuf]) -> std::io::Result<()> {
    let mut doc = DocumentMut::new();
    let list: Array = paths.iter().filter_map(|path| path.to_str()).collect();
    doc["projects"] = toml_edit::value(list);
    if let Some(dir) = file.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(file, doc.to_string())
}

fn dialog() -> rfd::AsyncFileDialog {
    rfd::AsyncFileDialog::new().add_filter("Craptrix project", &["toml"])
}

impl Editor {
    /// Beside the note of which workspace each was in.
    fn recent_file(&self) -> Option<PathBuf> {
        Some(self.memory.as_ref()?.with_file_name("recent.toml"))
    }

    /// It is no loss if this fails, so nobody hears of it.
    pub(super) fn note_recent(&mut self) {
        let Some(file) = self.recent_file() else {
            return;
        };
        let mut paths = recent(&file);
        if let Ok(path) = self.document.path.canonicalize() {
            paths.retain(|other| *other != path);
            paths.insert(0, path);
            paths.truncate(MAX_RECENT);
            let _ = write_recent(&file, &paths);
        }
        self.recent = paths;
    }

    pub(super) fn forget_recent(&mut self) {
        if let Some(file) = self.recent_file() {
            let _ = write_recent(&file, &[]);
        }
        self.recent.clear();
    }

    /// Shows a file dialog, and sees to the answer in a later frame.
    pub(super) fn pick_file(
        &mut self,
        purpose: Purpose,
        dialog: impl Future<Output = Option<rfd::FileHandle>> + 'static,
    ) {
        let answer = async move { dialog.await.map(|file| file.path().to_owned()) };
        self.picking = Some(Picking {
            answer: Box::pin(answer),
            purpose,
        });
    }

    pub(super) fn check_picked(&mut self, ctx: &Context) {
        let Some(mut picking) = self.picking.take() else {
            return;
        };
        // There is a new frame soon anyway, so nothing has to wake us up.
        let mut context = task::Context::from_waker(Waker::noop());
        let Poll::Ready(path) = picking.answer.as_mut().poll(&mut context) else {
            self.picking = Some(picking);
            return;
        };
        let Some(path) = path else {
            return;
        };
        match picking.purpose {
            Purpose::Open => self.open(&path),
            Purpose::Gdtf => self.open_gdtf(&path),
            Purpose::Save(then) => {
                if self.save_as(&path)
                    && let Some(to) = then
                {
                    self.proceed(ctx, to);
                }
            }
        }
    }

    /// Saves, and then does what was waiting for that. New projects need a
    /// file first.
    pub(super) fn save_then(&mut self, ctx: &Context, then: Option<Leaving>) {
        if self.document.is_untitled {
            self.ask_save_as(then);
        } else if self.save()
            && let Some(to) = then
        {
            self.proceed(ctx, to);
        }
    }

    /// Says whether it is saved now.
    fn save(&mut self) -> bool {
        let result = self.document.save();
        // One that is new has only just got a file.
        if result.is_ok() && !self.recent.contains(&self.document.path) {
            self.note_recent();
        }
        self.report(result)
    }

    pub(super) fn save_as(&mut self, path: &Path) -> bool {
        let result = self.document.save_as(path);
        self.note_recent();
        self.note_workspace();
        self.report(result)
    }

    fn report(&mut self, result: Result<()>) -> bool {
        if let Err(e) = &result {
            self.message = Some(format!("{e:#}"));
        }
        result.is_ok()
    }

    pub(super) fn ask_save_as(&mut self, then: Option<Leaving>) {
        let path = &self.document.path;
        let mut dialog = dialog().set_file_name(match self.document.is_untitled {
            true => file_name_for(self.document.own_name()),
            false => self.document.file_name(),
        });
        if let Some(folder) = path.parent().filter(|p| p.is_dir())
            && !self.document.is_untitled
        {
            dialog = dialog.set_directory(folder);
        }
        self.pick_file(Purpose::Save(then), dialog.save_file());
    }

    /// Asks about unsaved edits first, if there are any.
    pub(super) fn leave(&mut self, ctx: &Context, to: Leaving) {
        self.naming = None;
        if self.document.is_dirty() {
            self.asking = Some(to);
        } else {
            self.proceed(ctx, to);
        }
    }

    fn proceed(&mut self, ctx: &Context, to: Leaving) {
        match to {
            Leaving::Quit => {
                self.may_close = true;
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            Leaving::New => {
                self.naming = Some(Naming {
                    text: String::new(),
                    starts: true,
                });
            }
            Leaving::Open => self.pick_file(Purpose::Open, dialog().pick_file()),
            Leaving::OpenThis(path) => self.open(&path),
        }
    }

    pub(super) fn ask_name(&mut self) {
        if self.asking.is_none() {
            self.naming = Some(Naming {
                text: self.document.own_name().to_owned(),
                starts: false,
            });
        }
    }

    /// Asks for the name of the project, which may be a new one.
    pub(super) fn naming_window(&mut self, ctx: &Context) {
        let Some(mut naming) = self.naming.take() else {
            return;
        };
        let (title, action, hint) = match naming.starts {
            true => ("New project", "Create", "Untitled".to_owned()),
            false => ("Rename project", "Rename", self.document.file_name()),
        };
        let (mut done, mut cancel) = (false, false);
        let modal = Modal::new(Id::unique("naming"))
            .frame(super::style::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(title);
                stack(ui, "project name", |ui| {
                    fields::title(ui, "Name");
                    let id = Id::unique("name of the project");
                    // There is nothing else in here to type in.
                    if ui.memory(|m| m.focused() != Some(id)) {
                        ui.memory_mut(|m| m.request_focus(id));
                    }
                    // Before the field sees it, which would let go of the keyboard.
                    done = ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
                    let field = TextEdit::singleline(&mut naming.text)
                        .id(id)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY);
                    add_labelled(ui, field);
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    at_right(ui, |ui| {
                        done |= primary(ui, true, action).clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            });
        if done {
            let name = naming.text.trim();
            match naming.starts {
                true => self.start_untitled(name),
                false => self.document.rename(name),
            }
        } else if !cancel && !modal.should_close() {
            self.naming = Some(naming);
        }
    }

    /// Where a project goes that has no place of its own yet.
    fn untitled_path(&self) -> PathBuf {
        let memory = self.memory.as_ref().and_then(|file| file.parent());
        let folder = memory.map_or_else(std::env::temp_dir, Path::to_owned);
        folder.join("Untitled").join("Untitled.toml")
    }

    /// Looks for edits to this project that a crash has left behind.
    pub(super) fn look_for_lost(&mut self) {
        match self.document.find_lost() {
            Ok(found) => {
                self.lost = found.map(|found| Lost {
                    found,
                    is_untitled: false,
                });
            }
            Err(e) => self.message = Some(format!("{e:#}")),
        }
    }

    /// The same for a project that was never saved.
    pub(super) fn look_for_untitled(&mut self) {
        match recovery::find(&self.untitled_path()) {
            Ok(found) => {
                self.lost = found.map(|found| Lost {
                    found,
                    is_untitled: true,
                });
            }
            Err(e) => self.message = Some(format!("{e:#}")),
        }
    }

    pub(super) fn keep_edits(&mut self) {
        let result = self.document.keep();
        // Once is enough, as it goes on trying.
        if let Err(e) = &result
            && !self.kept.1
        {
            self.message = Some(format!("Unsaved edits are not safe from a crash: {e:#}"));
        }
        self.kept = (Instant::now(), result.is_err());
    }

    pub(super) fn lost_window(&mut self, ctx: &Context) {
        let Some(lost) = self.lost.take() else {
            return;
        };
        let (mut restore, mut discard) = (false, false);
        Modal::new(Id::unique("lost"))
            .frame(super::style::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(format!("Restore unsaved edits to {}?", lost.found.name));
                ui.weak(format!(
                    "Craptrix closed without saving, {}.",
                    lost.found.age()
                ));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    discard = ui.add(danger("Discard")).clicked();
                    at_right(ui, |ui| restore = primary(ui, true, "Restore").clicked());
                });
                restore |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            });
        if discard {
            lost.found.remove();
            // There may be older ones.
            match lost.is_untitled {
                true => self.look_for_untitled(),
                false => self.look_for_lost(),
            }
        } else if !restore {
            self.lost = Some(lost);
        } else if lost.is_untitled {
            let (name, path) = (lost.found.name.clone(), self.untitled_path());
            self.load(name, move || {
                let mut document = Document::untitled(&path, "")?;
                document.restore(lost.found)?;
                Ok(document)
            });
        } else {
            let result = self.document.restore(lost.found);
            self.report(result);
        }
    }

    fn start_untitled(&mut self, name: &str) {
        let path = self.untitled_path();
        let (name, title) = (name.to_owned(), "new project".to_owned());
        self.load(title, move || Document::untitled(&path, &name));
    }

    /// Leaves everything as it is if the project can't be read.
    pub(super) fn open(&mut self, path: &Path) {
        let name = path.file_name().unwrap_or_default();
        let (name, path) = (name.to_string_lossy().into_owned(), path.to_owned());
        // Or a wrong name in here would start a new project.
        self.load(name, move || match path.exists() {
            true => Document::open(&path),
            false => Err(anyhow::anyhow!("{} is gone", path.display())),
        });
    }

    /// Reads a project on a thread of its own, as disks can be slow. The one
    /// that is open goes on until then.
    pub(super) fn load(
        &mut self,
        name: String,
        read: impl FnOnce() -> Result<Document> + Send + 'static,
    ) {
        let (done, document) = mpsc::channel();
        let reader = thread::Builder::new().name("open".into()).spawn(move || {
            // Nobody is waiting for it any more after Cancel.
            let _ = done.send(read());
        });
        match reader {
            Ok(_) => {
                self.opening = Some(Opening {
                    name,
                    document,
                    since: Instant::now(),
                });
            }
            Err(e) => self.message = Some(format!("Could not open {name}: {e}")),
        }
    }

    /// Switches to the project that is being read, once it is there.
    pub(super) fn opening_window(&mut self, ctx: &Context) {
        let Some(opening) = self.opening.take() else {
            return;
        };
        match opening.document.try_recv() {
            Ok(document) => {
                let result = document.map(|document| self.switch(document));
                self.report(result);
                return;
            }
            Err(TryRecvError::Disconnected) => {
                self.message = Some(format!("Could not open {}.", opening.name));
                return;
            }
            Err(TryRecvError::Empty) => {}
        }
        // It keeps clicks from the old project right away, but usually this is
        // over before there is any point in saying so.
        let id = Id::unique("opening");
        let is_slow = opening.since.elapsed() > SLOW;
        let modal = match is_slow {
            true => Modal::new(id).frame(super::style::dialog(ctx)),
            false => Modal::new(id)
                .backdrop_color(Color32::TRANSPARENT)
                .frame(Frame::NONE),
        };
        let mut cancel = false;
        modal.show(ctx, |ui| {
            if !is_slow {
                return;
            }
            ui.set_width(340.0);
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(format!("Opening {}", opening.name));
                at_right(ui, |ui| cancel = ui.button("Cancel").clicked());
            });
            cancel |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
        });
        if !cancel {
            self.opening = Some(opening);
        }
    }

    /// Has this project take the place of the one that is open.
    fn switch(&mut self, document: Document) {
        self.note_workspace();
        // The old one's lights go out before the new one's come on. Its engine
        // starts without output, so that a blackout isn't interrupted.
        // Whatever is still unsaved in the old one isn't wanted.
        self.document.forget_kept();
        self.message = None;
        if let Err(e) = self.engine.replace(&document) {
            self.message = Some(format!("{e:#}. Restart Craptrix."));
        }
        self.shared = self.engine.shared.clone();
        self.sent = (document.revision, false, false);
        self.running = starting_show(&document);
        self.started_fps = self.running.fps;
        self.lit = (document.build.clone(), Default::default());
        self.document = document;

        self.selection = Selection::None;
        self.parked = Default::default();
        self.listed = Default::default();
        self.sheet = Default::default();
        self.universe_view = Default::default();
        self.ports = Default::default();
        self.profile = ProfileView::default();
        self.node = 0;
        (self.insert, self.last_added) = (None, None);
        (self.placing, self.pasting_at, self.import) = (None, None, None);
        self.identify = false;
        for canvas in [&mut self.canvas, &mut self.live] {
            canvas.drag = Drag::None;
            canvas.fit();
        }
        self.disk_checked = Instant::now();

        let memory = self.memory.as_deref();
        let last = memory.and_then(|memory| workspace::recall(memory, &self.document.path));
        self.go(last.unwrap_or(Workspace::Stage));
        self.note_recent();
        if !self.document.is_untitled {
            self.look_for_lost();
        }
    }

    /// Asks what to do with unsaved edits, if something is waiting for that.
    pub(super) fn closing(&mut self, ctx: &Context) {
        if ctx.input(|i| i.viewport().close_requested())
            && self.document.is_dirty()
            && !self.may_close
        {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.asking = Some(Leaving::Quit);
        }
        if self.asking.is_none() {
            return;
        }
        let (mut save, mut discard, mut cancel) = (false, false, false);
        let modal = Modal::new(Id::unique("closing"))
            .frame(super::style::dialog(ctx))
            .show(ctx, |ui| {
                ui.set_width(340.0);
                ui.heading(format!("Save your changes to {}?", self.document.name()));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    discard = ui.add(danger("Don't save")).clicked();
                    at_right(ui, |ui| {
                        save = primary(ui, true, "Save").clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
                save |= ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Enter));
            });
        cancel |= modal.should_close();
        if save || discard || cancel {
            let to = self.asking.take();
            if let Some(to) = to
                && !cancel
            {
                match discard {
                    true => self.proceed(ctx, to),
                    false => self.save_then(ctx, Some(to)),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::file_name_for;

    #[test]
    fn suggests_a_file_name() {
        assert_eq!(file_name_for("My show"), "My show.toml");
        assert_eq!(file_name_for("24/7: main"), "24-7- main.toml");
        assert_eq!(file_name_for(""), "project.toml");
    }
}

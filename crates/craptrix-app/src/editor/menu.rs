//! What the menus at the top of the screen do, and on macOS, the menus.
//!
//! An item with a shortcut takes that key before the window hears of it. Most
//! items therefore just press the key again on the inside, so that it goes to a
//! text field, a popup or the stage exactly as if there were no menu.

use std::path::PathBuf;

use eframe::egui::{Context, Event, Key, KeyboardShortcut, Modifiers, ViewportCommand, gui_zoom};

use super::{Editor, files::Leaving, workspace::Workspace};

#[derive(Clone, Debug)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub enum Command {
    Leave(Leaving),
    ForgetRecent,
    SaveAs,
    Rename,
    Press(KeyboardShortcut),
    Cut,
    Copy,
    Paste,
    /// Of the whole window: 1 larger, -1 smaller, 0 back to normal.
    Scale(i8),
    AddFixtures,
    Output,
    Blackout,
}

/// Whatever about the menus depends on the editor.
#[derive(Clone, Debug, Default, PartialEq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub struct State {
    can_undo: bool,
    can_redo: bool,
    can_group: bool,
    output: bool,
    blackout: bool,
    recent: Vec<PathBuf>,
}

impl Editor {
    pub(super) fn menu_state(&self, ctx: &Context) -> State {
        // Text fields have an undo of their own.
        let is_typing = ctx.text_edit_focused();
        State {
            can_undo: is_typing || self.document.can_undo(),
            can_redo: is_typing || self.document.can_redo(),
            can_group: self.workspace == Workspace::Stage,
            output: self.output,
            blackout: self.blackout,
            recent: self.recent.clone(),
        }
    }

    /// Does whatever was picked from the menus since the last frame.
    pub(super) fn menus(&mut self, ctx: &Context) {
        #[cfg(target_os = "macos")]
        if let Some(menu) = &self.menu {
            self.picked.extend(menu.picked());
        }
        for command in std::mem::take(&mut self.picked) {
            self.command(ctx, command);
        }
        #[cfg(target_os = "macos")]
        if let Some(menu) = self.menu.take() {
            // Keys pressed in a file dialog end up here as well, and weren't
            // meant for the project.
            menu.picked();
            menu.update(&self.menu_state(ctx));
            self.menu = Some(menu);
        }
    }

    fn command(&mut self, ctx: &Context, command: Command) {
        // There is a question to answer first.
        // The menus still work while a file dialog is up, and get its keys too.
        if self.asking.is_some()
            || self.lost.is_some()
            || self.opening.is_some()
            || self.picking.is_some()
        {
            return;
        }
        match command {
            Command::Leave(to) => self.leave(ctx, to),
            Command::ForgetRecent => self.forget_recent(),
            Command::SaveAs => {
                self.ask_save_as(None);
            }
            Command::Rename => self.ask_name(),
            Command::Press(shortcut) => press(ctx, shortcut),
            Command::Cut => ctx.input_mut(|i| i.events.push(Event::Cut)),
            Command::Copy => ctx.input_mut(|i| i.events.push(Event::Copy)),
            Command::Paste => ctx.send_viewport_cmd(ViewportCommand::RequestPaste),
            Command::Scale(1) => gui_zoom::zoom_in(ctx),
            Command::Scale(-1) => gui_zoom::zoom_out(ctx),
            Command::Scale(_) => ctx.set_zoom_factor(1.0),
            Command::AddFixtures => {
                if !matches!(self.workspace, Workspace::Patch | Workspace::Stage) {
                    self.go(Workspace::Stage);
                }
                if self.insert.is_none() {
                    self.start_insert(None);
                }
            }
            Command::Output => self.output = !self.output,
            Command::Blackout => self.blackout = !self.blackout,
        }
    }
}

fn press(ctx: &Context, shortcut: KeyboardShortcut) {
    let mut modifiers = shortcut.modifiers;
    modifiers.mac_cmd = cfg!(target_os = "macos") && modifiers.command;
    ctx.input_mut(|i| {
        i.events.extend([true, false].map(|pressed| Event::Key {
            key: shortcut.logical_key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        }));
    });
}

const DELETE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::Backspace);

#[cfg(target_os = "macos")]
pub use mac::MenuBar;

#[cfg(target_os = "macos")]
mod mac {
    use std::{
        cell::RefCell,
        collections::HashMap,
        path::Path,
        sync::{
            Arc,
            mpsc::{Receiver, channel},
        },
    };

    use anyhow::Result;
    use muda::{
        AboutMetadata, CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem,
        Submenu,
        accelerator::{Key as MenuKey, KeyAccelerator, Modifiers as MenuModifiers},
    };

    use super::{
        super::{DUPLICATE, GROUP, QUIT, REDO, SAVE, SELECT_ALL, UNDO, UNGROUP},
        *,
    };

    const fn cmd(key: Key) -> KeyboardShortcut {
        KeyboardShortcut::new(Modifiers::COMMAND, key)
    }

    const NEW: KeyboardShortcut = cmd(Key::N);
    const OPEN: KeyboardShortcut = cmd(Key::O);
    const SAVE_AS: KeyboardShortcut =
        KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::S);

    /// The menus, which are gone once this is dropped.
    pub struct MenuBar {
        _bar: Menu,
        commands: RefCell<HashMap<MenuId, Command>>,
        picked: Receiver<MenuId>,
        undo: MenuItem,
        redo: MenuItem,
        group: MenuItem,
        ungroup: MenuItem,
        output: CheckMenuItem,
        blackout: CheckMenuItem,
        recent: Submenu,
        shown: RefCell<Option<Vec<PathBuf>>>,
    }

    fn accelerator(shortcut: KeyboardShortcut) -> KeyAccelerator {
        let mut modifiers = MenuModifiers::empty();
        modifiers.set(MenuModifiers::META, shortcut.modifiers.command);
        modifiers.set(MenuModifiers::SHIFT, shortcut.modifiers.shift);
        let key = match shortcut.logical_key {
            Key::Plus => "+".to_owned(),
            Key::Minus => "-".to_owned(),
            key => key.name().to_lowercase(),
        };
        KeyAccelerator::new(modifiers, MenuKey::Character(key))
    }

    /// The folder too, as the files themselves tend to have the same name.
    fn short(path: &Path) -> String {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        match path.parent().and_then(|p| p.file_name()) {
            Some(folder) => format!("{}/{name}", folder.to_string_lossy()),
            None => name.into_owned(),
        }
    }

    impl MenuBar {
        /// Has to be called from the main thread, with the program running.
        pub fn new(ctx: &Context) -> Result<Self> {
            let mut commands = HashMap::new();
            let mut item = |text: &str, keys: Option<KeyboardShortcut>, command| {
                let item = MenuItem::new(text, true, None);
                item.set_key_accelerator(keys.map(accelerator))?;
                commands.insert(item.id().clone(), command);
                anyhow::Ok(item)
            };
            let line = PredefinedMenuItem::separator;

            let about = AboutMetadata {
                name: Some("Craptrix".into()),
                version: Some(env!("CARGO_PKG_VERSION").into()),
                ..Default::default()
            };
            let app = Submenu::with_items(
                "Craptrix",
                true,
                &[
                    &PredefinedMenuItem::about(Some("About Craptrix"), Some(about)),
                    &line(),
                    &PredefinedMenuItem::hide(Some("Hide Craptrix")),
                    &PredefinedMenuItem::hide_others(None),
                    &PredefinedMenuItem::show_all(None),
                    &line(),
                    // The system's own would end the program without asking.
                    &item("Quit Craptrix", Some(QUIT), Command::Press(QUIT))?,
                ],
            )?;

            let recent = Submenu::new("Open Recent", true);
            let file = Submenu::with_items(
                "File",
                true,
                &[
                    &item("New Project…", Some(NEW), Command::Leave(Leaving::New))?,
                    &item("Open…", Some(OPEN), Command::Leave(Leaving::Open))?,
                    &recent,
                    &line(),
                    &item("Save", Some(SAVE), Command::Press(SAVE))?,
                    &item("Save As…", Some(SAVE_AS), Command::SaveAs)?,
                    &item("Rename Project…", None, Command::Rename)?,
                    &line(),
                    &PredefinedMenuItem::close_window(None),
                ],
            )?;

            let undo = item("Undo", Some(UNDO), Command::Press(UNDO))?;
            let redo = item("Redo", Some(REDO), Command::Press(REDO))?;
            let group = item("Group", Some(GROUP), Command::Press(GROUP))?;
            let ungroup = item("Ungroup", Some(UNGROUP), Command::Press(UNGROUP))?;
            let edit = Submenu::with_items(
                "Edit",
                true,
                &[
                    &undo,
                    &redo,
                    &line(),
                    &item("Cut", Some(cmd(Key::X)), Command::Cut)?,
                    &item("Copy", Some(cmd(Key::C)), Command::Copy)?,
                    &item("Paste", Some(cmd(Key::V)), Command::Paste)?,
                    &item("Duplicate", Some(DUPLICATE), Command::Press(DUPLICATE))?,
                    &item("Delete", None, Command::Press(DELETE))?,
                    &item("Select All", Some(SELECT_ALL), Command::Press(SELECT_ALL))?,
                    &line(),
                    &item("Add Fixtures…", None, Command::AddFixtures)?,
                    &group,
                    &ungroup,
                ],
            )?;

            let view = Submenu::new("View", true);
            for workspace in Workspace::ALL {
                let keys = workspace.shortcut();
                view.append(&item(workspace.name(), Some(keys), Command::Press(keys))?)?;
            }
            view.append_items(&[
                &line(),
                &item("Larger", Some(cmd(Key::Plus)), Command::Scale(1))?,
                &item("Smaller", Some(cmd(Key::Minus)), Command::Scale(-1))?,
                &item("Actual Size", Some(cmd(Key::Num0)), Command::Scale(0))?,
                &line(),
                &PredefinedMenuItem::fullscreen(None),
            ])?;

            let output = CheckMenuItem::new("Send to Nodes", true, false, None);
            commands.insert(output.id().clone(), Command::Output);
            let blackout = CheckMenuItem::new("Blackout", true, false, None);
            commands.insert(blackout.id().clone(), Command::Blackout);
            let show = Submenu::with_items("Output", true, &[&output, &blackout])?;

            let window = Submenu::with_items(
                "Window",
                true,
                &[
                    &PredefinedMenuItem::minimize(None),
                    &PredefinedMenuItem::maximize(Some("Zoom")),
                    &line(),
                    &PredefinedMenuItem::bring_all_to_front(None),
                ],
            )?;

            let bar = Menu::with_items(&[&app, &file, &edit, &view, &show, &window])?;
            bar.init_for_nsapp();
            window.set_as_windows_menu_for_nsapp();

            let (sender, picked) = channel();
            let ctx = ctx.clone();
            MenuEvent::set_event_handler(Some(Arc::new(move |event| {
                // Fails only once the window is gone.
                let _ = sender.send(event.id);
                ctx.request_repaint();
            })));
            Ok(Self {
                _bar: bar,
                commands: commands.into(),
                picked,
                undo,
                redo,
                group,
                ungroup,
                output,
                blackout,
                recent,
                shown: None.into(),
            })
        }

        /// What was picked since the last time.
        pub fn picked(&self) -> Vec<Command> {
            let commands = self.commands.borrow();
            let ids = self.picked.try_iter();
            ids.filter_map(|id| commands.get(&id).cloned()).collect()
        }

        pub fn update(&self, state: &State) {
            for (item, wanted) in [
                (&self.undo, state.can_undo),
                (&self.redo, state.can_redo),
                (&self.group, state.can_group),
                (&self.ungroup, state.can_group),
            ] {
                if item.is_enabled() != wanted {
                    item.set_enabled(wanted);
                }
            }
            for (item, wanted) in [
                (&self.output, state.output),
                (&self.blackout, state.blackout),
            ] {
                if item.is_checked() != wanted {
                    item.set_checked(wanted);
                }
            }
            if self.shown.borrow().as_ref() != Some(&state.recent) {
                self.list_recent(&state.recent);
                *self.shown.borrow_mut() = Some(state.recent.clone());
            }
        }

        fn list_recent(&self, paths: &[PathBuf]) {
            let mut commands = self.commands.borrow_mut();
            while let Some(old) = self.recent.remove_at(0) {
                commands.remove(old.id());
            }
            let mut add = |text: &str, enabled, command| {
                let item = MenuItem::new(text, enabled, None);
                commands.insert(item.id().clone(), command);
                // It is only a shorter way to open them.
                let _ = self.recent.append(&item);
            };
            for path in paths {
                let name = short(path);
                let is_clear = paths.iter().filter(|p| short(p) == name).count() == 1;
                let name = match is_clear {
                    true => name,
                    false => path.display().to_string(),
                };
                // An ampersand would be left out, as it marks a key on Windows.
                let open = Command::Leave(Leaving::OpenThis(path.clone()));
                add(&name.replace('&', "&&"), true, open);
            }
            if !paths.is_empty() {
                let _ = self.recent.append(&PredefinedMenuItem::separator());
            }
            add("Clear Menu", !paths.is_empty(), Command::ForgetRecent);
        }
    }
}

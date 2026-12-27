//! The project being edited.
//!
//! The TOML text of the project and its profiles is the only state there is.
//! Every edit changes the text and rebuilds the rest from it, so undo is just
//! a list of earlier texts, and what is on screen can't drift from what will
//! be saved.

use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Context, Result};
use craptrix_core::{
    patch::{Build, build},
    project::{LoadError, Profile, Project},
};
use eframe::egui::Id;
use toml_edit::DocumentMut;

use super::{
    edit::{self, At},
    place::unused_name,
    recovery::{self, Found, Kept},
};
use crate::show::{Show, Stamp, stamp};

const MAX_UNDO: usize = 500;

const NEW_PROJECT: &str = r#"# A Craptrix project. Positions are metres, [right, up]. Rotations are degrees
# anticlockwise.

[sources.main]
type = "pattern"

[[zones]]
source = "main"
size = [16, 9]
"#;

/// The project and its profiles, by path.
type Files = BTreeMap<PathBuf, Arc<str>>;

/// A profile, or why it can't be read.
type Read = Result<Arc<Profile>, String>;

/// What some files held before a change. `None` if they weren't there.
type Change = BTreeMap<PathBuf, Option<Arc<str>>>;

pub struct Document {
    /// The project file.
    pub path: PathBuf,
    /// Whether it still has to be given a name and a place. `path` is only a
    /// stand-in until then.
    pub is_untitled: bool,
    files: Files,
    /// What the files on disk held when we last read or wrote them.
    saved: Files,
    /// What a new project consists of before anything is done with it.
    blank: Arc<str>,
    /// When every file we have come across was last changed on disk.
    stamps: BTreeMap<PathBuf, Stamp>,
    undo: Vec<Change>,
    redo: Vec<Change>,
    /// The control being dragged or typed in. Its edits undo as one.
    ongoing: Option<Id>,
    pub project: Arc<Project>,
    pub build: Arc<Build>,
    /// Every profile there is, used or not, or why it can't be read.
    pub profiles: BTreeMap<String, Result<Arc<Profile>, String>>,
    /// Those with a file of their own, and the text that they were read from.
    read: BTreeMap<PathBuf, (Arc<str>, Read)>,
    /// The names of those that are written in the project file itself.
    inline: BTreeSet<String>,
    /// Why `project` is out of date with the text, if it is.
    pub error: Option<String>,
    /// Goes up whenever `build` changes.
    pub revision: u64,
    /// Newer versions on disk that clash with unsaved edits.
    conflicts: Files,
    /// The file that unsaved edits are kept in, in case of a crash.
    kept: Option<Kept>,
}

impl Drop for Document {
    fn drop(&mut self) {
        // The last chance to keep what was done in the last few seconds.
        if std::thread::panicking() {
            let _ = self.keep();
        }
    }
}

impl Document {
    /// Opens a project, or starts a new one if there is no file yet.
    pub fn open(path: &Path) -> Result<Self> {
        Self::open_or(path, NEW_PROJECT.into())
    }

    fn open_or(path: &Path, new: Arc<str>) -> Result<Self> {
        let exists = path
            .try_exists()
            .with_context(|| format!("could not look for {}", path.display()))?;
        let path = if exists {
            path.canonicalize()?
        } else {
            path.to_owned()
        };
        let file_stamp = stamp(&path);
        let text: Arc<str> = if exists {
            std::fs::read_to_string(&path)
                .with_context(|| format!("could not read {}", path.display()))?
                .into()
        } else {
            new.clone()
        };
        let (_, project) = Project::parse(&text, &path, |path| std::fs::read_to_string(path));
        let project = project?;
        let files = Files::from([(path.clone(), text)]);
        let mut document = Self {
            saved: if exists { files.clone() } else { Files::new() },
            files,
            stamps: BTreeMap::from([(path.clone(), file_stamp)]),
            path,
            is_untitled: false,
            blank: new,
            undo: Vec::new(),
            redo: Vec::new(),
            ongoing: None,
            build: Arc::new(build(&project)),
            project: Arc::new(project),
            profiles: BTreeMap::new(),
            read: BTreeMap::new(),
            inline: BTreeSet::new(),
            error: None,
            revision: 0,
            conflicts: Files::new(),
            kept: None,
        };
        document.find_profiles();
        document.rebuild();
        Ok(document)
    }

    /// Starts a new project without a place of its own yet. Unsaved edits are
    /// kept at `path` if there is no chance to ask about them.
    pub fn untitled(path: &Path, name: &str) -> Result<Self> {
        let text = match name {
            "" => NEW_PROJECT.to_owned(),
            name => {
                let line = format!("\nname = {}\n\n[", toml_edit::Value::from(name));
                NEW_PROJECT.replacen("\n[", &line, 1)
            }
        };
        let mut document = Self::open_or(path, text.into())?;
        document.is_untitled = true;
        // Edits that were kept there may have another name, or none.
        if !name.is_empty() {
            document.rename(name);
        }
        Ok(document)
    }

    /// What to call it: its own name, or else that of its file.
    pub fn name(&self) -> String {
        match self.own_name() {
            "" => self.file_name(),
            name => name.to_owned(),
        }
    }

    /// Empty if it has none.
    pub fn own_name(&self) -> &str {
        self.project.name.as_deref().unwrap_or_default().trim()
    }

    /// Without a name, it goes by that of its file.
    pub fn rename(&mut self, name: &str) {
        if name == self.own_name() {
            return;
        }
        self.edit(None, |d| match name {
            "" => edit::unset(d, &[], "name"),
            name => edit::set(d, &[], "name", name),
        });
    }

    pub fn file_name(&self) -> String {
        if self.is_untitled {
            return "Untitled".to_owned();
        }
        let name = self.path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    #[cfg(test)]
    pub fn text(&self) -> &str {
        &self.files[&self.path]
    }

    fn is_file_dirty(&self, path: &Path) -> bool {
        self.files.get(path) != self.saved.get(path)
    }

    pub fn is_dirty(&self) -> bool {
        if self.is_untitled {
            // It is no loss if nothing was done with it.
            return self.files.len() > 1 || self.files[&self.path] != self.blank;
        }
        self.files != self.saved
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The project file, to copy things out of.
    pub fn parsed(&self) -> DocumentMut {
        self.files[&self.path].parse().unwrap_or_default()
    }

    /// Applies one undoable change to the project. Edits in a row with the
    /// same `control` count as one, until [`Self::finish_edit`].
    pub fn edit(&mut self, control: Option<Id>, change: impl FnOnce(&mut DocumentMut)) {
        let mut files = self.files.clone();
        let mut is_changed = false;
        edit_file(&mut files, &self.path, |doc| {
            // First, or deleting one fixture would give others a new ID.
            edit::write_ids(doc);
            let before = doc.to_string();
            change(doc);
            is_changed = doc.to_string() != before;
            edit::write_ids(doc);
        });
        // IDs alone are no reason to have something to save.
        if is_changed {
            self.apply(control, files);
        }
    }

    /// As [`Self::edit`], for a profile. `change` is told where in the file
    /// the profile is, as profiles can also be inside the project.
    pub fn edit_profile(
        &mut self,
        name: &str,
        control: Option<Id>,
        change: impl FnOnce(&mut DocumentMut, &[At]),
    ) {
        let mut files = self.files.clone();
        if self.is_inline(name) {
            let base = [At::Key("profiles"), At::Key(name)];
            edit_file(&mut files, &self.path, |doc| change(doc, &base));
        } else {
            edit_file(&mut files, &self.profile_path(name), |doc| change(doc, &[]));
        }
        self.apply(control, files);
    }

    fn apply(&mut self, control: Option<Id>, files: Files) {
        let before = std::mem::replace(&mut self.files, files);
        let change = difference(&before, &self.files);
        if change.is_empty() {
            return;
        }
        match self.undo.last_mut() {
            Some(last) if control.is_some() && control == self.ongoing => {
                for (path, text) in change {
                    last.entry(path).or_insert(text);
                }
            }
            _ => self.undo.push(change),
        }
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.ongoing = control;
        self.rebuild();
    }

    /// Call when nothing is being dragged or typed.
    pub fn finish_edit(&mut self) {
        self.ongoing = None;
    }

    pub fn undo(&mut self) {
        if let Some(change) = self.undo.pop() {
            let reverse = self.go_back(change);
            self.redo.push(reverse);
        }
    }

    pub fn redo(&mut self) {
        if let Some(change) = self.redo.pop() {
            let reverse = self.go_back(change);
            self.undo.push(reverse);
        }
    }

    /// Reverses a change, and returns how to reverse that.
    fn go_back(&mut self, change: Change) -> Change {
        self.ongoing = None;
        let reverse = change
            .into_iter()
            .map(|(path, text)| {
                let now = match text {
                    Some(text) => self.files.insert(path.clone(), text),
                    None => self.files.remove(&path),
                };
                (path, now)
            })
            .collect();
        self.rebuild();
        reverse
    }

    fn rebuild(&mut self) {
        let mut new = Vec::new();
        let (_, project) = Project::parse(&self.files[&self.path], &self.path, |path| {
            if let Some(text) = self.files.get(path) {
                return Ok(text.to_string());
            }
            if self.saved.contains_key(path) {
                // Deleted here, though not on disk until we save.
                return Err(io::ErrorKind::NotFound.into());
            }
            let seen = stamp(path);
            let text = std::fs::read_to_string(path)?;
            new.push((path.to_owned(), seen, text.clone()));
            Ok(text)
        });
        for (path, seen, text) in new {
            self.discover(path, seen, text.into());
        }
        match project {
            Ok(project) => {
                self.build = Arc::new(build(&project));
                self.project = Arc::new(project);
                self.error = None;
                self.revision += 1;
            }
            Err(e) => self.error = Some(describe(e)),
        }
        self.read_profiles();
    }

    fn read_profiles(&mut self) {
        // There can be a great many, and most edits change none of them.
        let before = std::mem::take(&mut self.read);
        // Each is read by itself, so that they can be shown and fixed even
        // while something else is wrong with the project.
        let mut profiles = BTreeMap::new();
        if let Ok(mut doc) = self.files[&self.path].parse::<DocumentMut>() {
            for name in edit::keys(&mut doc, &[At::Key("profiles")]) {
                if let Some(text) = edit::extract_profile(&mut doc, &name) {
                    profiles.insert(name, read_profile(&text, &self.path));
                }
            }
        }
        self.inline = profiles.keys().cloned().collect();
        for (path, text) in &self.files {
            if let Some(name) = self.profile_name(path) {
                let known = before.get(path).filter(|(old, _)| Arc::ptr_eq(old, text));
                let read = known.map_or_else(|| read_profile(text, path), |(_, p)| p.clone());
                self.read.insert(path.clone(), (text.clone(), read.clone()));
                profiles.entry(name).or_insert(read);
            }
        }
        self.profiles = profiles;
    }

    fn profile_folder(&self) -> PathBuf {
        self.project.profile_folder(&self.path)
    }

    fn profile_path(&self, name: &str) -> PathBuf {
        self.profile_folder().join(format!("{name}.toml"))
    }

    fn profile_name(&self, path: &Path) -> Option<String> {
        if path == self.path || path.extension()? != "toml" {
            return None;
        }
        let name = path.strip_prefix(self.profile_folder()).ok()?;
        Some(name.with_extension("").to_str()?.to_owned())
    }

    /// Whether a profile is written in the project file itself.
    fn is_inline(&self, name: &str) -> bool {
        self.inline.contains(name)
    }

    /// A free name for a new profile, like `name`.
    pub fn unused_profile_name(&self, name: &str) -> String {
        let taken: Vec<String> = self.profiles.keys().cloned().collect();
        unused_name(name, &taken)
    }

    /// Why a profile can't be called this, if it can't.
    pub fn profile_name_problem(&self, name: &str, current: &str) -> Option<String> {
        if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\', ':']) {
            return Some(format!("{name:?} doesn't work as a file name."));
        }
        // Disks on macOS usually take "Bar" and "bar" for the same file.
        let same = |other: &String| other.to_lowercase() == name.to_lowercase();
        self.profiles
            .keys()
            .any(|other| other != current && same(other))
            .then(|| format!("{name:?} is taken."))
    }

    pub fn add_profile(&mut self, name: &str, text: &str) {
        let mut files = self.files.clone();
        files.insert(self.profile_path(name), text.into());
        self.apply(None, files);
    }

    /// Copies a profile into a file of its own.
    pub fn duplicate_profile(&mut self, name: &str, copy: &str) {
        let text = if self.is_inline(name) {
            let doc = self.files[&self.path].parse::<DocumentMut>();
            doc.ok()
                .and_then(|mut doc| edit::extract_profile(&mut doc, name))
        } else {
            let text = self.files.get(&self.profile_path(name));
            text.map(|text| text.to_string())
        };
        if let Some(text) = text {
            self.add_profile(copy, &text);
        }
    }

    pub fn rename_profile(&mut self, old: &str, new: &str) {
        let inline = self.is_inline(old);
        let mut files = self.files.clone();
        edit_file(&mut files, &self.path, |doc| {
            if inline {
                edit::rename_key(doc, &[At::Key("profiles")], old, new);
            }
            for (i, fixture) in self.project.fixtures.iter().enumerate() {
                if fixture.profile == old {
                    edit::set(doc, &edit::fixture(i), "profile", new);
                }
            }
        });
        if !inline && let Some(text) = files.remove(&self.profile_path(old)) {
            files.insert(self.profile_path(new), text);
        }
        self.apply(None, files);
    }

    /// Changes a profile, and has fixtures using its mode `old` use `new`.
    pub fn edit_mode_of(
        &mut self,
        name: &str,
        old: &str,
        new: Option<&str>,
        change: impl FnOnce(&mut DocumentMut, &[At]),
    ) {
        let mut files = self.files.clone();
        edit_file(&mut files, &self.path, |doc| {
            for (i, fixture) in self.project.fixtures.iter().enumerate() {
                if fixture.profile == name && fixture.mode.as_deref() == Some(old) {
                    match new {
                        Some(new) => edit::set(doc, &edit::fixture(i), "mode", new),
                        None => edit::unset(doc, &edit::fixture(i), "mode"),
                    }
                }
            }
        });
        if self.is_inline(name) {
            let base = [At::Key("profiles"), At::Key(name)];
            edit_file(&mut files, &self.path, |doc| change(doc, &base));
        } else {
            edit_file(&mut files, &self.profile_path(name), |doc| change(doc, &[]));
        }
        self.apply(None, files);
    }

    pub fn is_profile_used(&self, name: &str) -> bool {
        self.project.fixtures.iter().any(|f| f.profile == name)
    }

    pub fn delete_profile(&mut self, name: &str) {
        if self.is_inline(name) {
            self.edit(None, |doc| {
                edit::unset(doc, &[At::Key("profiles")], name);
            });
        } else {
            let mut files = self.files.clone();
            files.remove(&self.profile_path(name));
            self.apply(None, files);
        }
    }

    pub fn save(&mut self) -> Result<()> {
        self.check_disk();
        if self.has_conflict() {
            anyhow::bail!("files have changed on disk; choose which version to keep");
        }
        // Profiles go first, so that a failure halfway doesn't leave a project
        // that needs ones that aren't there. Removals go last, likewise.
        let mut changed: Vec<PathBuf> = difference(&self.saved, &self.files).into_keys().collect();
        changed.sort_by_key(|path| (!self.files.contains_key(path), *path == self.path));
        for path in changed {
            match self.files.get(&path) {
                Some(text) => {
                    write(&path, text)
                        .with_context(|| format!("could not save {}", path.display()))?;
                    self.saved.insert(path.clone(), text.clone());
                }
                None => {
                    // Other projects may share the folder, so never destroy it.
                    let aside = with_suffix(&path, ".removed");
                    match std::fs::rename(&path, aside) {
                        Err(e) if e.kind() != io::ErrorKind::NotFound => {
                            return Err(e)
                                .with_context(|| format!("could not remove {}", path.display()));
                        }
                        _ => {}
                    }
                    self.saved.remove(&path);
                }
            }
            self.stamps.insert(path.clone(), stamp(&path));
        }
        Ok(())
    }

    /// Saves everything in another place, and goes on from there. What the
    /// project was called before stays as it was last saved.
    pub fn save_as(&mut self, path: &Path) -> Result<()> {
        self.check_disk();
        if self.has_conflict() {
            anyhow::bail!("files have changed on disk; choose which version to keep");
        }
        let folder = path.parent().unwrap_or(Path::new(""));
        let folder = folder
            .canonicalize()
            .with_context(|| format!("could not find {}", folder.display()))?;
        let path = folder.join(path.file_name().context("a project needs a name")?);
        if path == self.path {
            self.save()?;
            self.is_untitled = false;
            return Ok(());
        }
        if self.files.contains_key(&path) {
            anyhow::bail!("{} is one of the project's profiles", path.display());
        }
        let (from, to) = (self.profile_folder(), self.project.profile_folder(&path));
        let is_same = from == to
            || matches!((from.canonicalize(), to.canonicalize()), (Ok(a), Ok(b)) if a == b);
        let own = self.path.clone();
        let moved = |old: &Path| {
            if old == own {
                return path.clone();
            }
            match old.strip_prefix(&from) {
                Ok(rest) if !is_same => to.join(rest),
                _ => old.to_owned(),
            }
        };
        let mut saved = self.saved.clone();
        saved.remove(&self.path);
        if !is_same {
            saved.retain(|old, _| moved(old) == *old);
            for (old, text) in &self.files {
                let new = moved(old);
                if *old == self.path || new == *old {
                    continue;
                }
                // Another project may well have its profiles there.
                match std::fs::read_to_string(&new) {
                    Ok(there) if there == **text => {
                        saved.insert(new, text.clone());
                    }
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    _ => anyhow::bail!(
                        "{} is there already, and not the same. Pick another folder.",
                        new.display()
                    ),
                }
            }
        }
        let rename = |changes: &[Change]| -> Vec<Change> {
            let one = |change: &Change| {
                let files = change.iter();
                files
                    .map(|(old, text)| (moved(old), text.clone()))
                    .collect()
            };
            changes.iter().map(one).collect()
        };
        let files: Files = self
            .files
            .iter()
            .map(|(old, text)| (moved(old), text.clone()))
            .collect();
        let known = files.keys().chain(saved.keys());
        let stamps = known.map(|path| (path.clone(), stamp(path))).collect();
        let (undo, redo) = (rename(&self.undo), rename(&self.redo));

        let before = (
            std::mem::replace(&mut self.path, path),
            std::mem::replace(&mut self.files, files),
            std::mem::replace(&mut self.saved, saved),
            std::mem::replace(&mut self.stamps, stamps),
            std::mem::replace(&mut self.undo, undo),
            std::mem::replace(&mut self.redo, redo),
        );
        let result = self.save();
        if result.is_err() {
            (
                self.path,
                self.files,
                self.saved,
                self.stamps,
                self.undo,
                self.redo,
            ) = before;
        } else {
            self.is_untitled = false;
        }
        self.rebuild();
        result
    }

    /// Keeps unsaved edits in a file of their own, in case of a crash. There is
    /// none if there is nothing to save.
    pub fn keep(&mut self) -> Result<()> {
        if !self.is_dirty() {
            self.forget_kept();
            return Ok(());
        }
        let changes = difference(&self.saved, &self.files).into_iter();
        let changes = changes.map(|(path, before)| {
            let after = self.files.get(&path).cloned();
            (path, (before, after))
        });
        let (changes, name) = (changes.collect(), self.name());
        Kept::update(&mut self.kept, &self.path, &name, changes)
    }

    pub fn forget_kept(&mut self) {
        if let Some(kept) = self.kept.take() {
            kept.remove();
        }
    }

    /// Looks for edits that a crash has left behind.
    pub fn find_lost(&self) -> Result<Option<Found>> {
        let Some(found) = recovery::find(&self.path)? else {
            return Ok(None);
        };
        // It may have happened right after saving.
        let mut changes = found.changes.iter();
        if changes.all(|(path, (_, after))| self.files.get(path) == after.as_ref()) {
            found.remove();
            return Ok(None);
        }
        Ok(Some(found))
    }

    /// Makes the edits again, as one that can be undone.
    pub fn restore(&mut self, found: Found) -> Result<()> {
        let mut files = self.files.clone();
        for (path, (before, after)) in &found.changes {
            // Somebody has changed the file since, so there is a choice to make.
            if let Some(now) = self.saved.get(path)
                && Some(now) != before.as_ref()
                && Some(now) != after.as_ref()
            {
                self.conflicts.insert(path.clone(), now.clone());
            }
            match after {
                Some(text) => files.insert(path.clone(), text.clone()),
                None => files.remove(path),
            };
        }
        self.apply(None, files);
        // Never without one or the other.
        self.keep()?;
        found.remove();
        Ok(())
    }

    /// Takes note of a file that has turned up on disk.
    fn discover(&mut self, path: PathBuf, seen: Stamp, text: Arc<str>) {
        self.stamps.insert(path.clone(), seen);
        self.files.insert(path.clone(), text.clone());
        self.saved.insert(path, text);
    }

    /// Looks for profiles we don't know of yet.
    fn find_profiles(&mut self) -> bool {
        let mut found = false;
        for path in list(&self.profile_folder()) {
            if path.extension().is_some_and(|e| e == "toml")
                && !self.files.contains_key(&path)
                && !self.saved.contains_key(&path)
            {
                let seen = stamp(&path);
                if let Ok(text) = std::fs::read_to_string(&path) {
                    self.discover(path, seen, text.into());
                    found = true;
                }
            }
        }
        found
    }

    /// Picks up changes made to the project or its profiles by other programs.
    pub fn check_disk(&mut self) {
        let mut changed = self.find_profiles();
        let mut paths: Vec<PathBuf> = self.files.keys().cloned().collect();
        paths.extend(self.saved.keys().cloned());
        paths.sort();
        paths.dedup();
        for path in paths {
            let now = stamp(&path);
            let before = self.stamps.insert(path.clone(), now).flatten();
            if now.is_none() {
                // A missing file is usually just another program halfway
                // through saving, so wait and see if it stays away.
                if before.is_none() && self.saved.contains_key(&path) {
                    changed |= self.accept_loss(&path);
                }
                continue;
            }
            if now == before {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let text: Arc<str> = text.into();
            if self.saved.get(&path) == Some(&text) {
                continue;
            }
            if self.is_file_dirty(&path) && self.files.get(&path) != Some(&text) {
                self.conflicts.insert(path, text);
            } else {
                changed |= self.accept(path, text);
            }
        }
        if changed {
            self.rebuild();
        }
    }

    /// A file is gone for good. Saving puts it back if it is still needed.
    fn accept_loss(&mut self, path: &Path) -> bool {
        let name = self.profile_name(path);
        let unwanted = name.is_some_and(|name| !self.is_profile_used(&name));
        if unwanted && !self.is_file_dirty(path) {
            self.files.remove(path);
            // So that it is noticed if it ever returns.
            self.stamps.remove(path);
        }
        self.saved.remove(path);
        unwanted
    }

    /// Takes over a version from disk. Says whether that changed anything.
    fn accept(&mut self, path: PathBuf, text: Arc<str>) -> bool {
        self.saved.insert(path.clone(), text.clone());
        if self.files.get(&path) == Some(&text) {
            return false;
        }
        let before = self.files.insert(path.clone(), text);
        self.undo.push(Change::from([(path, before)]));
        self.redo.clear();
        self.ongoing = None;
        true
    }

    pub fn has_conflict(&self) -> bool {
        !self.conflicts.is_empty()
    }

    pub fn conflicting_names(&self) -> String {
        let names = self.conflicts.keys().filter_map(|path| path.file_name());
        let names: Vec<_> = names.map(|name| name.to_string_lossy()).collect();
        names.join(", ")
    }

    pub fn resolve_conflict(&mut self, take_theirs: bool) {
        for (path, theirs) in std::mem::take(&mut self.conflicts) {
            if take_theirs {
                self.accept(path, theirs);
            } else {
                self.saved.insert(path, theirs);
            }
        }
        self.rebuild();
    }

    /// The project with every profile there is, not just those in use, for
    /// working out what a new fixture needs.
    pub fn with_all_profiles(&self) -> Project {
        let mut project = (*self.project).clone();
        for name in self.profiles.keys() {
            self.include(&mut project, name);
        }
        project
    }

    /// The project as if it used this profile already.
    pub fn with_profile(&self, name: &str) -> Project {
        let mut project = (*self.project).clone();
        self.include(&mut project, name);
        project
    }

    fn include(&self, project: &mut Project, name: &str) {
        if let Some(Ok(profile)) = self.profiles.get(name)
            && !project.profiles.contains_key(name)
        {
            let profile = (**profile).clone();
            project.profiles.insert(name.to_owned(), profile);
        }
    }

    /// What to run now, or `None` while the project has errors.
    pub fn show(&self) -> Option<Show> {
        Some(Show {
            fps: self.project.fps,
            sources: self.project.sources.clone(),
            patch: self.build.patch.as_ref().ok()?.clone(),
        })
    }

    pub fn profile_names(&self) -> Vec<String> {
        self.profiles.keys().cloned().collect()
    }
}

/// Applies a change to one file. Text that isn't TOML is left alone, as there
/// is no telling what it was meant to be.
fn edit_file(files: &mut Files, path: &Path, change: impl FnOnce(&mut DocumentMut)) {
    if let Some(text) = files.get_mut(path)
        && let Ok(mut doc) = text.parse::<DocumentMut>()
    {
        change(&mut doc);
        *text = doc.to_string().into();
    }
}

/// How to get from `new` back to `old`.
fn difference(old: &Files, new: &Files) -> Change {
    old.keys()
        .chain(new.keys())
        .filter(|path| old.get(*path) != new.get(*path))
        .map(|path| (path.clone(), old.get(path).cloned()))
        .collect()
}

/// Everything directly in a folder, or nothing if it isn't there.
fn list(folder: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    entries.map(|entry| entry.path())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(suffix);
    path.with_file_name(name)
}

/// Writes alongside and then swaps the file in, so that a crash or a full disk
/// can't leave half a project behind.
fn write(path: &Path, text: &str) -> io::Result<()> {
    // Following links means we don't replace one with a file.
    let path = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let temporary = with_suffix(&path, ".saving");
    std::fs::write(&temporary, text)?;
    std::fs::rename(&temporary, &path)
}

fn read_profile(text: &str, path: &Path) -> Result<Arc<Profile>, String> {
    Profile::parse(text, path).map(Arc::new).map_err(describe)
}

fn describe(error: LoadError) -> String {
    format!("{:#}", anyhow::Error::new(error))
}

#[cfg(test)]
mod tests {
    use toml_edit::{Table, Value};

    use craptrix_core::project::Port;

    use super::*;

    fn demo() -> Document {
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../craptrix-core/tests/rig/project.toml");
        Document::open(&path).unwrap()
    }

    /// Lines that `doc` gained and lost, compared with `before`.
    fn changes(before: &str, doc: &Document) -> Vec<String> {
        let lines = |text: &str| text.lines().map(str::to_owned).collect::<Vec<_>>();
        let (old, new) = (lines(before), lines(doc.text()));
        let gone = old.iter().filter(|l| !new.contains(l));
        let come = new.iter().filter(|l| !old.contains(l));
        gone.map(|l| format!("-{l}"))
            .chain(come.map(|l| format!("+{l}")))
            .collect()
    }

    #[test]
    fn small_edits_touch_only_their_own_line() {
        let mut doc = demo();
        // The first edit also writes down the IDs.
        doc.edit(None, |d| edit::set(d, &[], "fps", 41));
        doc.saved = doc.files.clone();
        let before = doc.text().to_owned();
        doc.edit(None, |d| {
            edit::set(d, &edit::group(0), "member_rotation", edit::number(45.0));
        });
        assert_eq!(
            changes(&before, &doc),
            [
                "-member_rotation = 90     # Bars point outwards instead of along the circle.",
                "+member_rotation = 45     # Bars point outwards instead of along the circle.",
            ]
        );
        doc.undo();
        assert_eq!(doc.text(), before);
        assert!(!doc.is_dirty());
        doc.redo();
        assert!(doc.is_dirty());
    }

    #[test]
    fn a_drag_undoes_as_one() {
        let mut doc = demo();
        let before = doc.text().to_owned();
        let control = Some(Id::unique("x"));
        for x in 1..20 {
            doc.edit(control, |d| {
                let at = edit::numbers(&[x as f32 * 0.1, -4.0]);
                edit::set(d, &edit::group(3), "position", at);
            });
        }
        doc.finish_edit();
        assert!(doc.text().contains("position = [1.9, -4]"));
        doc.edit(control, |d| {
            edit::set(d, &edit::group(3), "position", edit::numbers(&[3.0, 0.0]));
        });
        doc.undo();
        assert!(doc.text().contains("position = [1.9, -4]"));
        doc.undo();
        assert_eq!(doc.text(), before);
    }

    #[test]
    fn adds_to_projects_in_either_style() {
        let dir = std::env::temp_dir().join(format!("craptrix-styles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.toml");
        let profile = "profiles.dot.modes = [{ components = ['r'], layout = { type = 'line', count = 1, pitch = 1 } }]\n";
        for text in [
            String::from(profile),
            format!(
                "fixtures = [{{ name = 'a', profile = 'dot' }}]\nsources = {{}}\n\
                 nodes = [{{ name = 'n', ports = [1] }}]\n{profile}"
            ),
        ] {
            std::fs::write(&path, &text).unwrap();
            let mut doc = Document::open(&path).unwrap();
            let fixtures = doc.project.fixtures.len();
            doc.edit(None, |d| {
                edit::add_source(d, "cam", "pattern");
                let fixture = [("name", Value::from("new")), ("profile", "dot".into())];
                edit::append(d, &[], "fixtures", Table::from_iter(fixture));
                edit::append(d, &[], "nodes", Table::from_iter([("name", "c")]));
                let port = |universe, sent_as| Port { universe, sent_as };
                edit::set_ports(d, 0, Some(&[port(1, None), port(2, Some(7))]));
            });
            assert_eq!(doc.error, None, "{}", doc.text());
            assert_eq!(doc.project.fixtures.len(), fixtures + 1);
            assert!(doc.project.sources.contains_key("cam"));
            let written = "ports = [1, { universe = 2, sent_as = 7 }]";
            assert!(doc.text().contains(written), "{}", doc.text());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn saves_and_notices_other_programs() {
        let dir = std::env::temp_dir().join(format!("craptrix-doc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("new.toml");
        let mut doc = Document::open(&path).unwrap();
        assert!(doc.is_dirty(), "a new project has yet to be saved");
        doc.save().unwrap();
        assert!(!doc.is_dirty());

        let on_disk = || std::fs::read_to_string(&path).unwrap();
        let brightness = |doc: &mut Document, v: f32| {
            doc.edit(None, |d| edit::set(d, &[], "brightness", edit::number(v)));
        };
        // No unsaved edits, so an outside change is simply taken in.
        std::fs::write(&path, on_disk().replace("16, 9", "8, 4")).unwrap();
        doc.check_disk();
        assert_eq!(doc.project.zones[0].size, [8.0, 4.0]);
        assert!(!doc.is_dirty());

        // With unsaved edits, someone has to choose. Saving mustn't.
        brightness(&mut doc, 0.5);
        let theirs = on_disk().replace("8, 4", "3, 2");
        std::fs::write(&path, &theirs).unwrap();
        assert!(doc.save().is_err());
        assert_eq!(on_disk(), theirs);
        doc.resolve_conflict(false);
        doc.save().unwrap();
        assert!(on_disk().contains("brightness = 0.5") && on_disk().contains("8, 4"));

        brightness(&mut doc, 0.25);
        std::fs::write(&path, &theirs).unwrap();
        doc.check_disk();
        doc.resolve_conflict(true);
        assert_eq!(doc.text(), theirs);
        assert!(!doc.is_dirty());
        doc.undo();
        assert_eq!(doc.project.brightness, 0.25, "taking theirs can be undone");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A copy of the demo that can be saved.
    fn scratch(name: &str) -> (Document, PathBuf) {
        let demo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../craptrix-core/tests/rig");
        let dir = std::env::temp_dir().join(format!("craptrix-{name}-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        std::fs::copy(demo.join("project.toml"), dir.join("project.toml")).unwrap();
        for file in list(&demo.join("profiles")) {
            let name = file.file_name().unwrap();
            std::fs::copy(&file, dir.join("profiles").join(name)).unwrap();
        }
        let dir = dir.canonicalize().unwrap();
        (Document::open(&dir.join("project.toml")).unwrap(), dir)
    }

    fn set_count(doc: &mut Document, name: &str, count: i64) {
        doc.edit_profile(name, None, |d, base| {
            let layout = [base, &[At::Key("modes"), At::Nth(0), At::Key("layout")]].concat();
            edit::set(d, &layout, "count", count);
        });
    }

    #[test]
    fn profiles_share_undo_and_saving_with_the_project() {
        let (mut doc, dir) = scratch("profiles");
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
        let bar = "profiles/bar-60-rgbw.toml";
        let before = read(bar).unwrap();

        // The rig follows, but nothing is written yet.
        doc.edit(None, |d| edit::set(d, &[], "brightness", 0.5));
        set_count(&mut doc, "bar-60-rgbw", 30);
        assert_eq!(doc.build.fixtures[0].pixels, 0..30);
        assert!(doc.is_dirty());
        assert_eq!(read(bar).unwrap(), before);
        doc.undo();
        assert_eq!(doc.build.fixtures[0].pixels, 0..60);
        assert_eq!(doc.project.brightness, 0.5);
        doc.redo();
        doc.save().unwrap();
        assert!(!doc.is_dirty());
        assert_eq!(read(bar).unwrap(), before.replace("60, pitch", "30, pitch"));

        // A rename moves the file, and fixtures follow, all in one step.
        doc.rename_profile("bar-60-rgbw", "stick");
        assert!(doc.build.patch.is_ok());
        assert_eq!(doc.project.fixtures[0].profile, "stick");
        doc.undo();
        assert_eq!(doc.project.fixtures[0].profile, "bar-60-rgbw");
        assert!(doc.build.patch.is_ok() && !doc.is_dirty());
        doc.redo();
        doc.save().unwrap();
        assert!(read(bar).is_none() && read("profiles/stick.toml").is_some());
        assert!(
            read(&format!("{bar}.removed")).is_some(),
            "it is kept aside"
        );

        // Undoing past a save brings the old file back.
        doc.undo();
        doc.save().unwrap();
        assert!(read(bar).is_some() && read("profiles/stick.toml").is_none());
        let reopened = Document::open(&doc.path).unwrap();
        assert!(reopened.build.patch.is_ok() && !reopened.is_dirty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn profiles_that_change_on_disk_are_noticed() {
        let (mut doc, dir) = scratch("profile-disk");
        let bar = dir.join("profiles/bar-60-rgbw.toml");
        let text = std::fs::read_to_string(&bar).unwrap();
        std::fs::write(&bar, text.replace("60, pitch", "9, pitch")).unwrap();
        std::fs::write(dir.join("profiles/spare.toml"), &text).unwrap();
        doc.check_disk();
        assert_eq!(doc.build.fixtures[0].pixels, 0..9);
        assert!(doc.profiles.contains_key("spare") && !doc.is_dirty());

        // Someone else's change to a profile we are changing too.
        set_count(&mut doc, "bar-60-rgbw", 30);
        std::fs::write(&bar, text.replace("60, pitch", "1200, pitch")).unwrap();
        assert!(doc.save().is_err());
        assert_eq!(doc.conflicting_names(), "bar-60-rgbw.toml");
        doc.resolve_conflict(true);
        assert_eq!(doc.build.fixtures[0].pixels, 0..1200);

        // An unused profile can just go, but one in use has to be put back.
        std::fs::remove_file(dir.join("profiles/spare.toml")).unwrap();
        std::fs::remove_file(&bar).unwrap();
        doc.check_disk();
        assert!(!doc.is_dirty(), "it may be about to return");
        doc.check_disk();
        assert!(!doc.profiles.contains_key("spare"));
        assert!(doc.is_dirty());
        doc.save().unwrap();
        assert!(bar.exists() && !dir.join("profiles/spare.toml").exists());

        // A new profile must not replace a file that turned up meanwhile.
        doc.add_profile("new", "modes = []");
        std::fs::write(dir.join("profiles/new.toml"), &text).unwrap();
        assert!(doc.save().is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn profiles_inside_the_project_work_the_same() {
        let dir = std::env::temp_dir().join(format!("craptrix-inline-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.toml");
        std::fs::write(
            &path,
            "[[fixtures]]\nname = 'a'\nprofile = 'x'\nmode = 'm'\n\n\
             # Mine\n[[profiles.x.modes]]\nname = 'm'\ncomponents = ['r']\n\
             [profiles.x.modes.layout]\ntype = 'line'\ncount = 2\npitch = 5\n",
        )
        .unwrap();
        let mut doc = Document::open(&path).unwrap();
        set_count(&mut doc, "x", 7);
        assert_eq!(doc.build.pixels.len(), 7);
        doc.duplicate_profile("x", "y");
        let copy = doc.profiles["y"].as_ref().unwrap();
        assert_eq!(copy, doc.profiles["x"].as_ref().unwrap());

        let modes = [At::Key("modes"), At::Nth(0)];
        doc.edit_mode_of("x", "m", Some("n"), |d, base| {
            edit::set(d, &[base, &modes].concat(), "name", "n");
        });
        doc.rename_profile("x", "z");
        assert_eq!(doc.error, None, "{}", doc.text());
        assert_eq!(doc.project.fixtures[0].mode.as_deref(), Some("n"));
        assert_eq!(doc.build.pixels.len(), 7);
        assert!(doc.text().contains("# Mine"));

        // A layout written as a section can be swapped for another kind.
        doc.edit_profile("z", None, |d, base| {
            let points = edit::inline([
                ("type", "points".into()),
                ("points", [edit::numbers(&[1.0, 2.0])].into_iter().collect()),
                ("pixel_size", edit::numbers(&[5.0, 5.0])),
            ]);
            edit::set(d, &[base, &modes].concat(), "layout", points);
        });
        assert_eq!(doc.error, None, "{}", doc.text());
        assert_eq!(doc.build.pixels.len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

//! Unsaved edits, kept in a file of their own in case Craptrix crashes.
//!
//! The file is locked for as long as the program that wrote it runs. The system
//! lets go of the lock however that ends, so a file that isn't locked was left
//! behind by a crash.

use std::{
    collections::BTreeMap,
    fs::{self, File, TryLockError},
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use anyhow::{Context, Result};
use toml_edit::{ArrayOfTables, DocumentMut, Table, value};

const SUFFIX: &str = ".unsaved";

/// What each file held when it was last saved, and what it should hold now.
/// `None` if it isn't there.
pub type Changes = BTreeMap<PathBuf, (Option<Arc<str>>, Option<Arc<str>>)>;

/// The edits that are being kept right now.
pub struct Kept {
    path: PathBuf,
    /// Holds the lock.
    _file: File,
    changes: Changes,
    /// The folder, if it was made just for this.
    folder: Option<PathBuf>,
}

/// Edits that a crash has left behind.
pub struct Found {
    path: PathBuf,
    /// Holds the lock, so that no other window offers them too.
    _file: File,
    pub name: String,
    pub changes: Changes,
    pub since: Option<SystemTime>,
}

fn folder(project: &Path) -> &Path {
    match project.parent() {
        Some(folder) if folder != Path::new("") => folder,
        _ => Path::new("."),
    }
}

/// There can be several, such as when two windows have the same project open.
fn place(project: &Path, number: usize) -> PathBuf {
    let mut name = project.file_name().unwrap_or_default().to_owned();
    name.push(SUFFIX);
    if number > 1 {
        name.push(format!("-{number}"));
    }
    folder(project).join(name)
}

/// Swaps the file in, so that a crash halfway leaves the one before.
fn write(path: &Path, text: &str) -> io::Result<File> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".saving");
    let mut file = File::create(&temporary)?;
    file.write_all(text.as_bytes())?;
    // Some network disks have no locks. It is still worth having there.
    let _ = file.try_lock();
    fs::rename(&temporary, path)?;
    Ok(file)
}

impl Kept {
    /// Brings what is kept up to date.
    pub fn update(
        kept: &mut Option<Self>,
        project: &Path,
        name: &str,
        changes: Changes,
    ) -> Result<()> {
        if kept.as_ref().is_some_and(|k| k.changes == changes) {
            return Ok(());
        }
        let dir = folder(project);
        let made = (!dir.exists()).then(|| dir.to_owned());
        fs::create_dir_all(dir).with_context(|| format!("could not make {}", dir.display()))?;
        let (path, folder) = match &*kept {
            Some(kept) => (kept.path.clone(), kept.folder.clone()),
            // Any others belong to another window, or still have to be offered.
            None => {
                let mut places = (1..).map(|n| place(project, n));
                (places.find(|p| !p.exists()).unwrap_or_default(), made)
            }
        };
        let file = write(&path, &to_text(dir, name, &changes))
            .with_context(|| format!("could not write {}", path.display()))?;
        *kept = Some(Self {
            path,
            _file: file,
            changes,
            folder,
        });
        Ok(())
    }

    pub fn remove(self) {
        let _ = fs::remove_file(&self.path);
        if let Some(folder) = &self.folder {
            // Only if there is nothing else in it.
            let _ = fs::remove_dir(folder);
        }
    }
}

impl Found {
    pub fn remove(self) {
        let _ = fs::remove_file(&self.path);
    }

    pub fn age(&self) -> String {
        let age = self.since.and_then(|since| since.elapsed().ok());
        let minutes = age.unwrap_or_default().as_secs() / 60;
        let (count, unit) = match minutes {
            0 => return "just now".to_owned(),
            1..60 => (minutes, "minute"),
            60..1440 => (minutes / 60, "hour"),
            _ => (minutes / 1440, "day"),
        };
        let s = if count == 1 { "" } else { "s" };
        format!("{count} {unit}{s} ago")
    }
}

/// Looks for the newest edits that were left behind for a project. Fails if
/// there are some that can't be read.
pub fn find(project: &Path) -> Result<Option<Found>> {
    let first = place(project, 1);
    let first = first.file_name().unwrap_or_default().to_string_lossy();
    let entries = fs::read_dir(folder(project)).into_iter().flatten();
    let mut found: Option<Found> = None;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let is_one = name.to_str().and_then(|n| n.strip_prefix(&*first));
        let is_one = is_one.is_some_and(|rest| {
            let number = rest.strip_prefix('-');
            rest.is_empty() || number.is_some_and(|n| n.parse::<usize>().is_ok())
        });
        if !is_one {
            continue;
        }
        let path = entry.path();
        let one = read(folder(project), &path)
            .with_context(|| format!("could not read the unsaved edits in {}", path.display()))?;
        if let Some(one) = one
            && found.as_ref().is_none_or(|f| f.since < one.since)
        {
            found = Some(one);
        }
    }
    Ok(found)
}

/// `None` if they are of a window that is still open.
fn read(dir: &Path, path: &Path) -> Result<Option<Found>> {
    let file = File::open(path)?;
    if let Err(TryLockError::WouldBlock) = file.try_lock() {
        return Ok(None);
    }
    let since = file.metadata()?.modified().ok();
    let (name, changes) = from_text(dir, &fs::read_to_string(path)?)?;
    Ok(Some(Found {
        path: path.to_owned(),
        _file: file,
        name,
        changes,
        since,
    }))
}

fn to_text(dir: &Path, name: &str, changes: &Changes) -> String {
    let mut files = ArrayOfTables::new();
    for (path, (before, after)) in changes {
        // The folder may be somewhere else by the time that this is needed.
        let path = path.strip_prefix(dir).unwrap_or(path);
        let mut file = Table::new();
        file["path"] = value(path.to_string_lossy().into_owned());
        for (key, text) in [("before", before), ("after", after)] {
            if let Some(text) = text {
                file[key] = value(&**text);
            }
        }
        files.push(file);
    }
    let mut doc = DocumentMut::new();
    doc["name"] = value(name);
    doc["files"] = toml_edit::Item::ArrayOfTables(files);
    format!("# Unsaved edits. Craptrix offers to restore them if it crashes.\n{doc}")
}

fn from_text(dir: &Path, text: &str) -> Result<(String, Changes)> {
    let doc: DocumentMut = text.parse()?;
    let name = doc.get("name").and_then(|n| n.as_str()).unwrap_or_default();
    let files = doc.get("files").and_then(|f| f.as_array_of_tables());
    let mut changes = Changes::new();
    for file in files.context("there are no files in it")? {
        let text = |key: &str| file.get(key).and_then(|t| t.as_str());
        let path = dir.join(text("path").context("a file has no path")?);
        let [before, after] = ["before", "after"].map(|key| text(key).map(Arc::from));
        changes.insert(path, (before, after));
    }
    Ok((name.to_owned(), changes))
}

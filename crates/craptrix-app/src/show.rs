//! Loading a project, and noticing when its files change.

use std::{
    collections::BTreeMap,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::SystemTime,
};

use anyhow::{Result, anyhow};
use craptrix_core::{
    patch::{Diagnostic, Patch, compile},
    project::{Node, Project, Source},
};

/// Everything the engine needs from a project.
#[derive(Clone)]
pub struct Show {
    pub fps: f64,
    pub sources: BTreeMap<String, Source>,
    pub patch: Arc<Patch>,
}

/// Command-line changes to a project, reapplied every time it loads.
#[derive(Clone, Copy, Default)]
pub struct Overrides {
    pub pattern: bool,
    pub to: Option<IpAddr>,
}

pub struct Watcher {
    path: PathBuf,
    overrides: Overrides,
    /// Every file the last load read, or tried to.
    seen: Vec<(PathBuf, Stamp)>,
}

/// Modification time and size, or `None` for a missing file.
pub type Stamp = Option<(SystemTime, u64)>;

pub fn stamp(path: &Path) -> Stamp {
    let metadata = path.metadata().ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

impl Watcher {
    pub fn new(path: PathBuf, overrides: Overrides) -> Self {
        Self {
            path,
            overrides,
            seen: Vec::new(),
        }
    }

    pub fn load(&mut self) -> Result<Show> {
        // Stamped before reading, so a save in the middle counts as a change.
        let known: Vec<(PathBuf, Stamp)> = std::iter::once(&self.path)
            .chain(self.seen.iter().map(|(path, _)| path))
            .map(|path| (path.clone(), stamp(path)))
            .collect();
        let (paths, project) = Project::load(&self.path);
        self.seen = paths
            .into_iter()
            .map(|path| {
                let before = known.iter().find(|(known, _)| *known == path);
                let stamp = before.map_or_else(|| stamp(&path), |(_, stamp)| *stamp);
                (path, stamp)
            })
            .collect();

        let mut project = project?;
        if self.overrides.pattern {
            for source in project.sources.values_mut() {
                *source = Source::Pattern {
                    look: Default::default(),
                };
            }
        }
        if let Some(address) = self.overrides.to {
            // Nodes may well use the same numbers, which would clash there.
            project.nodes = vec![Node {
                address: Some(address),
                ..Node::new("everything")
            }];
        }
        let patch = compile(&project).map_err(|problems| anyhow!(lines(&problems)))?;
        Ok(Show {
            fps: project.fps,
            sources: project.sources,
            patch,
        })
    }

    pub fn reload_if_changed(&mut self) -> Option<Result<Show>> {
        let changed = self.seen.iter().any(|(path, seen)| stamp(path) != *seen);
        changed.then(|| self.load())
    }
}

fn lines(diagnostics: &[Diagnostic]) -> String {
    let lines: Vec<String> = diagnostics.iter().map(|d| d.to_string()).collect();
    lines.join("\n")
}

const HEADINGS: [&str; 4] = ["id", "fixture", "first", "last"];

impl Show {
    fn rows(&self) -> impl Iterator<Item = [String; 4]> {
        self.patch.segments.iter().map(|s| {
            [
                s.id.to_string(),
                s.fixture.clone(),
                s.first.to_string(),
                s.last.to_string(),
            ]
        })
    }

    pub fn print_table(&self) {
        let headings = HEADINGS.map(str::to_owned);
        let rows: Vec<_> = std::iter::once(headings).chain(self.rows()).collect();
        let widths: Vec<usize> = (0..HEADINGS.len())
            .map(|i| rows.iter().map(|r| r[i].chars().count()).max().unwrap_or(0))
            .collect();
        for row in rows {
            let cells: Vec<String> = row
                .iter()
                .zip(&widths)
                .map(|(cell, width)| format!("{cell:<width$}"))
                .collect();
            println!("{}", cells.join("  ").trim_end());
        }
    }

    pub fn print_csv(&self) {
        println!("{}", HEADINGS.join(","));
        for row in self.rows() {
            let cells = row.map(|cell| {
                if cell.contains([',', '"', '\n', '\r']) {
                    format!("\"{}\"", cell.replace('"', "\"\""))
                } else {
                    cell
                }
            });
            println!("{}", cells.join(","));
        }
    }

    /// Warnings go to stderr, which keeps them out of redirected output.
    pub fn print_summary(&self) {
        for warning in &self.patch.warnings {
            eprintln!("{warning}");
        }
        for output in &self.patch.outputs {
            // What to set on the nodes, which can differ from the numbers here.
            let numbers = match &output.feeds[..] {
                [] => String::new(),
                [only] => format!(" {}", only.sent_as),
                [first, .., last] => format!(" {} to {}", first.sent_as, last.sent_as),
            };
            println!(
                "{}: {} universes to {}, as {}{}{}",
                output.name,
                output.feeds.len(),
                output.route,
                output.route.protocol.name(),
                numbers,
                if output.enabled { "" } else { " (off)" }
            );
        }
        println!("{} pixels at {} fps", self.patch.pixels.len(), self.fps);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reloads_after_edits_and_survives_mistakes() {
        let dir = std::env::temp_dir().join(format!("craptrix-watch-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("profiles")).unwrap();
        let path = dir.join("project.toml");
        let write = |brightness: &str| {
            let text =
                format!("brightness = {brightness}\n[[fixtures]]\nname = 'a'\nprofile = 'dot'\n");
            std::fs::write(&path, text).unwrap();
        };
        let profile = dir.join("profiles/dot.toml");
        let mut watcher = Watcher::new(path.clone(), Overrides::default());

        write("2");
        assert!(watcher.load().is_err(), "the profile is missing");
        assert!(watcher.reload_if_changed().is_none());

        // Creating the missing file is enough to try again.
        std::fs::write(
            &profile,
            "[[modes]]\ncomponents = ['r', 'g', 'b']\n\
             layout = { type = 'line', count = 1, pitch = 10 }\n",
        )
        .unwrap();
        let pixels = |show: Option<Result<Show>>| show.unwrap().unwrap().patch.pixels.len();
        assert_eq!(pixels(watcher.reload_if_changed()), 1);
        assert!(watcher.reload_if_changed().is_none());

        write("oops");
        assert!(watcher.reload_if_changed().unwrap().is_err());
        assert!(watcher.reload_if_changed().is_none(), "complain only once");
        write("30");
        assert_eq!(pixels(watcher.reload_if_changed()), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

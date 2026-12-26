//! Where files brought into a game would land among what is installed: the
//! shared part of the placement of a fix (ADR 0094) and of an add-on
//! (ADR 0120).

use std::collections::{HashMap, HashSet};

use crate::{
    fix::{InstalledEntry, InstalledEntryKind},
    installation::RelativePath,
    start_correction::LAUNCHER_FOLDERS,
    translation::{GameFileChange, GameFileChangeKind},
};

/// The installed entries by folder and lower-case name.
pub struct InstalledTree<'a> {
    by_path: HashMap<&'a str, &'a InstalledEntry>,
    children: HashMap<&'a str, HashMap<String, Vec<&'a InstalledEntry>>>,
}

pub enum Found<'a> {
    /// The whole path is installed, as this entry.
    Entry(&'a InstalledEntry),
    /// Installed up to the folder `at` (`""` for the root); `rest` is not.
    Absent { at: String, rest: String },
    /// A part on the way is installed as a file or a link.
    Blocked(&'a InstalledEntry),
    /// A part fits more than one installed name.
    Clash(String),
}

/// Where one file goes, in the installed spelling.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Target {
    pub to: RelativePath,
    /// Whether an installed file is there.
    pub replaces: bool,
}

/// Why a file has no place in the game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TargetRefusal {
    NotAFile(RelativePath),
    InTheWay(RelativePath),
    CaseClash(String),
    LaunchersOwn(String),
}

impl<'a> InstalledTree<'a> {
    pub fn new(installed: &'a [InstalledEntry]) -> Self {
        let mut by_path = HashMap::new();
        let mut children: HashMap<&str, HashMap<String, Vec<&InstalledEntry>>> = HashMap::new();
        for entry in installed {
            let path = entry.path.as_str();
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
            by_path.insert(path, entry);
            children
                .entry(folder)
                .or_default()
                .entry(name.to_lowercase())
                .or_default()
                .push(entry);
        }
        Self { by_path, children }
    }

    /// The installed spelling of the root (`""`) and of each folder on the
    /// way to the start program's folder; None unless the program and the
    /// folders are installed as they are named.
    pub fn start_folders(&self, start: &RelativePath) -> Option<Vec<String>> {
        let parts = start.as_str().split('/').collect::<Vec<_>>();
        let mut folders = vec![String::new()];
        for (index, part) in parts.iter().enumerate() {
            let path = joined(folders.last().map_or("", String::as_str), part);
            let expected = if index + 1 == parts.len() {
                InstalledEntryKind::File
            } else {
                InstalledEntryKind::Folder
            };
            if self.by_path.get(path.as_str()).map(|entry| entry.kind) != Some(expected) {
                return None;
            }
            if expected == InstalledEntryKind::Folder {
                folders.push(path);
            }
        }
        Some(folders)
    }

    /// What lies directly in the installed folder `base`.
    pub fn children(&self, base: &str) -> impl Iterator<Item = &'a InstalledEntry> {
        self.children
            .get(base)
            .into_iter()
            .flat_map(|names| names.values().flatten().copied())
    }

    /// Follows `path` from the installed folder `base`, part by part.
    pub fn find(&self, base: &str, path: &str) -> Found<'a> {
        let parts = path.split('/').collect::<Vec<_>>();
        let mut at = base.to_owned();
        let mut index = 0;
        loop {
            let part = parts[index];
            let fitting = self
                .children
                .get(at.as_str())
                .and_then(|names| names.get(&part.to_lowercase()))
                .map_or(&[][..], Vec::as_slice);
            let entry = match fitting {
                [] => {
                    return Found::Absent {
                        at,
                        rest: parts[index..].join("/"),
                    };
                }
                [entry] => *entry,
                _ => return Found::Clash(joined(&at, part)),
            };
            index += 1;
            if index == parts.len() {
                return Found::Entry(entry);
            }
            if entry.kind != InstalledEntryKind::Folder {
                return Found::Blocked(entry);
            }
            at = entry.path.as_str().to_owned();
        }
    }

    /// Where the file `path` goes when its top is put in the installed
    /// folder `base`.
    pub fn target(
        &self,
        base: &str,
        path: &RelativePath,
        launchers: &LauncherPaths,
    ) -> Result<Target, TargetRefusal> {
        let (to, replaces) = match self.find(base, path.as_str()) {
            Found::Entry(entry) if entry.kind == InstalledEntryKind::File => {
                (entry.path.clone(), true)
            }
            Found::Entry(entry) => return Err(TargetRefusal::NotAFile(entry.path.clone())),
            Found::Blocked(entry) => return Err(TargetRefusal::InTheWay(entry.path.clone())),
            Found::Clash(path) => return Err(TargetRefusal::CaseClash(path)),
            Found::Absent { at, rest } => {
                let to = joined(&at, &rest);
                match RelativePath::parse(to.clone()) {
                    Ok(to) => (to, false),
                    Err(_) => return Err(TargetRefusal::CaseClash(to)),
                }
            }
        };
        if launchers.hold(to.as_str()) {
            return Err(TargetRefusal::LaunchersOwn(to.as_str().to_owned()));
        }
        Ok(Target { to, replaces })
    }
}

/// The paths of a game that are the launcher's: its own folders, the files
/// and folders it added, and the paths whose game file it moved away.
#[derive(Default)]
pub struct LauncherPaths {
    whole: HashSet<String>,
    files: HashSet<String>,
}

impl LauncherPaths {
    pub fn new(changes: &[GameFileChange]) -> Self {
        let mut paths = Self::default();
        for change in changes {
            let path = change.path.as_str().to_lowercase();
            match &change.kind {
                GameFileChangeKind::Added => {
                    paths.whole.insert(path);
                }
                GameFileChangeKind::Moved { to } => {
                    paths.whole.insert(path);
                    paths.whole.insert(to.as_str().to_lowercase());
                }
                GameFileChangeKind::Unpacked { .. } => {
                    paths.files.insert(path);
                }
                GameFileChangeKind::Changed { .. } | GameFileChangeKind::Patched { .. } => {}
            }
        }
        paths
    }

    pub fn hold(&self, path: &str) -> bool {
        let path = path.to_lowercase();
        self.files.contains(&path)
            || self.whole.contains(&path)
            || path
                .match_indices('/')
                .any(|(end, _)| self.whole.contains(&path[..end]))
            || path.split('/').any(|part| LAUNCHER_FOLDERS.contains(&part))
    }
}

/// The game's entries as they are without the launcher's translation and
/// cheats: what it added left out, what it moved away back in its place.
pub fn own_entries(
    entries: Vec<InstalledEntry>,
    changes: &[GameFileChange],
) -> Vec<InstalledEntry> {
    let back = changes
        .iter()
        .filter_map(|change| match &change.kind {
            GameFileChangeKind::Moved { to } => Some(GameFileChange {
                path: to.clone(),
                kind: GameFileChangeKind::Moved {
                    to: change.path.clone(),
                },
            }),
            _ => None,
        })
        .collect::<Vec<_>>();
    entries
        .into_iter()
        .filter_map(|mut entry| {
            let path = entry.path.as_str();
            if let Some(own) = back.iter().find_map(|moved| moved.moved(path)) {
                entry.path = own;
                return Some(entry);
            }
            let launchers = changes
                .iter()
                .any(|change| change.covers(path) || change.moved(path).is_some());
            (!launchers).then_some(entry)
        })
        .collect()
}

pub fn joined(folder: &str, rest: &str) -> String {
    if folder.is_empty() {
        rest.to_owned()
    } else {
        format!("{folder}/{rest}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_games_own_entries_have_no_change_of_the_launcher() {
        let path = |path: &str| RelativePath::parse(path).unwrap();
        let change = |at: &str, kind| GameFileChange {
            path: path(at),
            kind,
        };
        let entries = [
            "Data",
            "Data/Basic.wolf",
            "Data/Basic.wolf.aside",
            "Data/Basic",
            "Data/Basic/a.dat",
            "Data/Maps",
            "Data/Maps/new.mps",
            "Data/Maps.aside",
            "Data/Maps.aside/one.mps",
            "list.js",
        ]
        .map(|at| InstalledEntry {
            path: path(at),
            kind: InstalledEntryKind::File,
        });
        let own = own_entries(
            entries.to_vec(),
            &[
                change("Data/Basic", GameFileChangeKind::Added),
                change(
                    "Data/Basic.wolf",
                    GameFileChangeKind::Moved {
                        to: path("Data/Basic.wolf.aside"),
                    },
                ),
                change(
                    "Data/Maps",
                    GameFileChangeKind::Moved {
                        to: path("Data/Maps.aside"),
                    },
                ),
                change(
                    "list.js",
                    GameFileChangeKind::Changed {
                        original: Vec::new(),
                        written_sha256: String::new(),
                        written_bytes: 0,
                    },
                ),
            ],
        );
        assert_eq!(
            own.iter()
                .map(|entry| entry.path.as_str())
                .collect::<Vec<_>>(),
            [
                "Data",
                "Data/Basic.wolf",
                "Data/Maps",
                "Data/Maps/one.mps",
                "list.js"
            ]
        );
    }
}

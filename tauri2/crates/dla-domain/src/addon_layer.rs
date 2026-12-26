//! An add-on copied into its base game (ADR 0120): what was written, enough
//! to take it out again exactly, and whether it fits the installed version.

use std::collections::{HashMap, HashSet};

use crate::{
    CatalogRomContents,
    fix::{AppliedFixFile, FileHash, FixFileChange, release_files},
    installation::{InstallationId, RelativePath},
    package::PreparedPackageInstallation,
};

/// An add-on in the game it belongs to, or being copied in or taken out:
/// user-owned library state. Its folder aside, `.dla-addon-<operation id>`
/// beside the game's folder, is found from the operation id and the folder of
/// the moment; its path is never stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonLayer {
    pub operation_id: String,
    pub base_installation_id: InstallationId,
    /// The add-on's own entry; none once the Library no longer has it.
    pub addon_installation_id: Option<InstallationId>,
    pub addon_work: String,
    /// The order in which the add-ons of one game went in.
    pub position: u32,
    pub state: AddonLayerState,
    pub accepted: LayerFit,
    pub started_at: String,
    pub applied_at: Option<String>,
    /// When the game's prepared package was prepared: a new version or a
    /// repaired one does not hold the add-on.
    pub package_prepared_at: String,
    /// In the order they went in; taken out in the reverse order. None of
    /// them once dropped.
    pub files: Vec<AddonLayerFile>,
}

impl AddonLayer {
    /// Whether the folder the game is played from holds the add-on.
    pub fn of_package(&self, prepared: &PreparedPackageInstallation) -> bool {
        self.state != AddonLayerState::Dropped && self.package_prepared_at == prepared.prepared_at
    }

    /// Whether files may be half in: nothing starts meanwhile.
    pub fn unfinished(&self) -> bool {
        matches!(
            self.state,
            AddonLayerState::Applying | AddonLayerState::Undoing
        )
    }

    /// Whether the add-on was unpacked again, by an update or a repair of
    /// its own, after its files went into the game.
    pub fn older_than(&self, addon: &PreparedPackageInstallation) -> bool {
        // Without the Z, times of any precision compare as text.
        let time = |text: &str| text.trim_end_matches('Z').to_owned();
        self.state == AddonLayerState::Applied
            && self
                .applied_at
                .as_deref()
                .is_some_and(|applied| time(&addon.prepared_at) > time(applied))
    }

    /// What was at `path` when the add-on went in: none where it added the
    /// file. None at all for a path it has no file for.
    pub fn found_at(&self, path: &RelativePath) -> Option<Option<&FileHash>> {
        self.files
            .iter()
            .find(|file| file.path == *path)
            .and_then(|file| match &file.change {
                LayerFileChange::Moved(FixFileChange::Folder) => None,
                LayerFileChange::Moved(FixFileChange::Added { .. }) => Some(None),
                LayerFileChange::Moved(FixFileChange::Replaced { original, .. }) => {
                    Some(Some(original))
                }
                LayerFileChange::Same { written, .. } => Some(Some(written)),
            })
    }

    /// The game's own content of a file the add-on replaced.
    pub fn replaced(&self, path: &RelativePath) -> Option<&FileHash> {
        self.files.iter().find_map(|file| match &file.change {
            LayerFileChange::Moved(FixFileChange::Replaced { original, .. })
                if file.path == *path =>
            {
                Some(original)
            }
            _ => None,
        })
    }

    /// What was moved in the game's folder, as a fix records it.
    pub fn moved(&self) -> Vec<AppliedFixFile> {
        self.files
            .iter()
            .filter_map(|file| {
                let change = match &file.change {
                    LayerFileChange::Moved(change) => change.clone(),
                    LayerFileChange::Same { .. } => return None,
                };
                Some(AppliedFixFile {
                    path: file.path.clone(),
                    change,
                })
            })
            .collect()
    }

    /// The hash the add-on's file at `path` has, for a file it wrote.
    pub fn wrote(&self, path: &RelativePath) -> Option<&FileHash> {
        self.files.iter().find_map(|file| match &file.change {
            LayerFileChange::Moved(
                FixFileChange::Added { written, .. } | FixFileChange::Replaced { written, .. },
            ) if file.path == *path => Some(written),
            _ => None,
        })
    }

    /// Whether `path` was there already with the add-on's content.
    pub fn shares(&self, path: &RelativePath) -> bool {
        self.files
            .iter()
            .any(|file| file.path == *path && matches!(file.change, LayerFileChange::Same { .. }))
    }

    pub fn folders(&self) -> impl Iterator<Item = &RelativePath> {
        self.files.iter().filter_map(|file| {
            matches!(file.change, LayerFileChange::Moved(FixFileChange::Folder))
                .then_some(&file.path)
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddonLayerState {
    /// The intent is written and files may be moving: a start-up rolls it
    /// back.
    Applying,
    Applied,
    /// Taking it out began: a start-up completes it.
    Undoing,
    /// The game was updated or repaired since, and its folder does not hold
    /// the add-on.
    Dropped,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonLayerFile {
    /// From the game's root.
    pub path: RelativePath,
    /// From the add-on's root; none for a folder.
    pub from: Option<RelativePath>,
    pub change: LayerFileChange,
}

impl AddonLayerFile {
    /// The add-on's content of the file; none for a folder.
    pub fn written(&self) -> Option<&FileHash> {
        match &self.change {
            LayerFileChange::Moved(FixFileChange::Folder) => None,
            LayerFileChange::Moved(
                FixFileChange::Added { written, .. } | FixFileChange::Replaced { written, .. },
            )
            | LayerFileChange::Same { written, .. } => Some(written),
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LayerFileChange {
    /// A folder here is one the launcher made for this add-on, or for
    /// another that has files in it too: it goes when it is empty.
    Moved(FixFileChange),
    /// The file was there with the same content, the game's own or another
    /// add-on's. When that add-on goes, the file becomes this one's, and
    /// the original is kept as `old/<slot>`.
    Same { slot: u32, written: FileHash },
}

/// Why the launcher put an add-on into the installed version of its game.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayerFit {
    /// It replaces no file.
    ReplacesNothing,
    /// The files it replaces are the same in every version the catalog
    /// lists.
    SameInEveryVersion,
    /// The add-on and the installed version came out on one day.
    SameDay,
    /// The launcher could not tell, and this revision of the add-on's
    /// published place names the installed version (ADR 0121).
    Published(u32),
    /// The launcher could not tell, and the player went on.
    Player,
}

impl std::fmt::Display for LayerFit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::ReplacesNothing => formatter.write_str("replaces_nothing"),
            Self::SameInEveryVersion => formatter.write_str("same_in_every_version"),
            Self::SameDay => formatter.write_str("same_day"),
            Self::Published(revision) => write!(formatter, "published_place revision={revision}"),
            Self::Player => formatter.write_str("player"),
        }
    }
}

/// Whether each of `replaced`, a file of the installed game with its
/// content, is in every release of the game the catalog lists, at that path
/// with that content. `releases` has the scans of each release's archives.
/// A list that is not whole, or none, proves nothing.
///
/// Paths are read below the folders at the top that every file of a release
/// is in, any number of them, as the launcher's own install drops them.
pub fn same_in_every_release(
    replaced: &[(&RelativePath, &FileHash)],
    releases: &[Vec<CatalogRomContents>],
) -> bool {
    !releases.is_empty()
        && releases.iter().all(|scans| {
            let Some(files) = release_files(scans) else {
                return false;
            };
            readings(&files).any(|reading| {
                replaced.iter().all(|(path, hash)| {
                    reading.get(path.as_str()).is_some_and(|contents| {
                        contents
                            .iter()
                            .all(|(size, sha256)| *size == hash.bytes && *sha256 == hash.sha256)
                    })
                })
            })
        })
}

/// The content at each path; two when a release has two files there.
type Reading<'a> = HashMap<&'a str, Vec<(u64, &'a str)>>;

fn readings(files: &[(String, u64, String)]) -> impl Iterator<Item = Reading<'_>> {
    let first = files.first().map_or("", |(path, _, _)| path.as_str());
    let tops =
        std::iter::once(0).chain(first.match_indices('/').map(|(end, _)| end + 1).take_while(
            move |top| {
                files
                    .iter()
                    .all(|(path, _, _)| path.starts_with(&first[..*top]))
            },
        ));
    tops.map(move |top| {
        let mut reading = Reading::new();
        for (path, size, sha256) in files {
            reading
                .entry(&path[top..])
                .or_default()
                .push((*size, sha256));
        }
        reading
    })
}

/// The paths the launcher made or wrote, compared as Windows compares them.
pub fn written_paths(files: &[AppliedFixFile]) -> HashSet<String> {
    files
        .iter()
        .filter(|file| !matches!(file.change, FixFileChange::Folder))
        .map(|file| file.path.as_str().to_lowercase())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CatalogRomEntry;

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).unwrap()
    }

    fn hash(digit: char) -> FileHash {
        FileHash {
            sha256: digit.to_string().repeat(64),
            bytes: 3,
        }
    }

    fn scan(files: &[(&str, char)]) -> CatalogRomContents {
        CatalogRomContents {
            status: "complete".to_owned(),
            archive_format: "zip".to_owned(),
            entry_count: Some(files.len() as u64),
            total_uncompressed_size: None,
            truncated: false,
            entries: files
                .iter()
                .map(|(path, digit)| CatalogRomEntry {
                    entry_index: 0,
                    path: (*path).to_owned(),
                    extension: String::new(),
                    is_directory: false,
                    size: Some("3".to_owned()),
                    crc32: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: digit.to_string().repeat(64).to_uppercase(),
                    hash_status: "complete".to_owned(),
                })
                .collect(),
        }
    }

    fn holds(releases: &[Vec<CatalogRomContents>]) -> bool {
        let list = path("www/js/plugins.js");
        same_in_every_release(&[(&list, &hash('a'))], releases)
    }

    #[test]
    fn a_file_the_same_in_every_release_is_safe_to_replace() {
        let one = vec![scan(&[
            ("Game/www/js/plugins.js", 'a'),
            ("Game/Game.exe", 'b'),
        ])];
        let deeper = vec![scan(&[
            ("Pack/Game 2/www/js/plugins.js", 'a'),
            ("Pack/Game 2/Game.exe", 'c'),
        ])];
        assert!(holds(std::slice::from_ref(&one)));
        assert!(holds(&[one.clone(), deeper]));
        let parts = vec![
            scan(&[("Game/Game.exe", 'b')]),
            scan(&[("Game/www/js/plugins.js", 'a')]),
        ];
        assert!(holds(&[one, parts]));
    }

    #[test]
    fn anything_else_proves_nothing() {
        let same = vec![scan(&[("www/js/plugins.js", 'a'), ("Game.exe", 'b')])];
        let changed = vec![scan(&[("www/js/plugins.js", 'd'), ("Game.exe", 'b')])];
        let missing = vec![scan(&[("Game.exe", 'b')])];
        let elsewhere = vec![scan(&[("data/www/js/plugins.js", 'a'), ("Game.exe", 'b')])];
        let mut cut = same.clone();
        cut[0].truncated = true;
        let mut twice = same.clone();
        twice.push(scan(&[("www/js/plugins.js", 'd')]));
        assert!(!holds(&[]));
        for other in [changed, missing, elsewhere, cut, twice] {
            assert!(!holds(std::slice::from_ref(&other)));
            assert!(!holds(&[same.clone(), other]));
        }
    }

    #[test]
    fn a_layer_knows_what_it_wrote_and_what_it_shares() {
        let layer = AddonLayer {
            operation_id: "1".to_owned(),
            base_installation_id: InstallationId("game".to_owned()),
            addon_installation_id: None,
            addon_work: "RJ02".to_owned(),
            position: 0,
            state: AddonLayerState::Applied,
            accepted: LayerFit::ReplacesNothing,
            started_at: String::new(),
            applied_at: None,
            package_prepared_at: "then".to_owned(),
            files: vec![
                AddonLayerFile {
                    path: path("img"),
                    from: None,
                    change: LayerFileChange::Moved(FixFileChange::Folder),
                },
                AddonLayerFile {
                    path: path("img/a.png"),
                    from: Some(path("img/a.png")),
                    change: LayerFileChange::Moved(FixFileChange::Added {
                        slot: 0,
                        written: hash('a'),
                    }),
                },
                AddonLayerFile {
                    path: path("b.png"),
                    from: Some(path("b.png")),
                    change: LayerFileChange::Same {
                        slot: 1,
                        written: hash('b'),
                    },
                },
            ],
        };
        assert_eq!(layer.moved().len(), 2);
        assert_eq!(layer.wrote(&path("img/a.png")), Some(&hash('a')));
        assert_eq!(layer.wrote(&path("b.png")), None);
        assert!(layer.shares(&path("b.png")) && !layer.shares(&path("img/a.png")));
        assert_eq!(layer.folders().collect::<Vec<_>>(), [&path("img")]);
        assert!(!layer.unfinished());
        assert_eq!(layer.found_at(&path("img")), None);
        assert_eq!(layer.found_at(&path("img/a.png")), Some(None));
        assert_eq!(layer.found_at(&path("b.png")), Some(Some(&hash('b'))));
    }
}

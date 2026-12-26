//! Where an installed add-on's files go in its base (ADR 0120), read from
//! the two folders each time a screen asks. Nothing is written.

use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, PoisonError},
};

use dla_domain::{
    addon_place::{AddonPlacement, AddonRefusal, FoundPart, place_addon, place_parts},
    fix::{InstalledEntry, InstalledEntryKind, fix_version_day},
    installation::{Installation, InstallationId, LaunchActionKind, RelativePath},
    installed_tree::own_entries,
    package::PreparedPackageInstallation,
    published_place::PublishedPlace,
    translation::{GameFileChange, GameFileChangeKind},
};
use serde::{Deserialize, Serialize};

use super::{
    AddonError, AddonService,
    published::{MarkedFiles, PlaceIgnored, counts},
};
use crate::{launch::FixAtStart, maintenance::LauncherFileChanges, start_program::effective_start};

/// Reads the folders of an add-on and of its base.
pub trait AddonFolders: Send + Sync {
    /// Every file, folder and other entry under `root`, links not followed.
    fn entries(&self, root: &str) -> Result<Vec<InstalledEntry>, String>;

    /// Whether every pair, a file of the first folder and one of the
    /// second, has the same content.
    fn same_files(
        &self,
        from_root: &str,
        to_root: &str,
        pairs: &[(&RelativePath, &RelativePath)],
    ) -> Result<bool, String>;

    /// The sizes of files of `root`, in their order.
    fn sizes(&self, root: &str, files: &[&RelativePath]) -> Result<Vec<u64>, String>;

    /// Whether two names that differ only in case are two files here.
    fn case_counts(&self) -> bool;
}

/// Knows a game packed into its start program, which reads no file beside
/// it (ADR 0066).
pub trait PackedGames: Send + Sync {
    fn packed(&self, root: &str, program: &RelativePath) -> bool;
}

pub struct AddonPlaceTools {
    pub folders: Arc<dyn AddonFolders>,
    pub launcher_changes: Arc<dyn LauncherFileChanges>,
    pub packed_games: Arc<dyn PackedGames>,
}

/// Where an installed add-on goes in its base.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(
    tag = "state",
    rename_all = "snake_case",
    rename_all_fields = "camelCase"
)]
pub enum AddonPlace {
    Placed {
        /// What to copy, the folders first.
        items: Vec<String>,
        /// The folder of the add-on the items are in; None for its top.
        copy_from: Option<RelativePath>,
        /// The folder of the game they go into; None for its top.
        copy_into: Option<RelativePath>,
        /// The same from the start program's folder, where a published
        /// place names another one.
        inside: Option<RelativePath>,
        adds: usize,
        replaces: usize,
        /// Every file is in the game already, with the same content.
        already_in: bool,
    },
    NotPlaced {
        reason: AddonPlaceReason,
    },
}

/// Why the launcher does not say where an add-on goes. The screens show the
/// card they always did, whichever it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonPlaceReason {
    /// The work is no add-on, or this system reads no folders.
    NotAvailable,
    AddonNotInstalled,
    BaseNotInstalled,
    /// The work was added as a single file among others, so it has no folder
    /// of its own.
    NoOwnFolder,
    /// What Play starts in the base is not known, or is no program.
    StartUnknown,
    PackedGame,
    OwnProgram,
    NothingToCopy,
    SaveFile,
    LaunchersFile,
    /// A name differs from the game's in case only, on a system where a
    /// copy by hand would then end beside the game's own.
    Spelling,
    Unclear,
    /// It is published that this add-on is not to be placed (ADR 0121).
    TakenBack,
}

impl From<AddonRefusal> for AddonPlaceReason {
    fn from(refusal: AddonRefusal) -> Self {
        match refusal {
            AddonRefusal::NothingToCopy => Self::NothingToCopy,
            AddonRefusal::OwnProgram => Self::OwnProgram,
            AddonRefusal::SaveFile => Self::SaveFile,
            AddonRefusal::Unclear => Self::Unclear,
            AddonRefusal::LaunchersFile => Self::LaunchersFile,
            AddonRefusal::StartMissing => Self::StartUnknown,
        }
    }
}

/// The two folders the screens open.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AddonFolder {
    /// The add-on's, at the place to copy from.
    Addon,
    /// The game's, at the place to copy into.
    Game,
}

/// An add-on with its place in its base, both installed.
pub(crate) struct Found {
    pub placement: AddonPlacement,
    /// The revision of the published place that gave it, which names the
    /// installed version of the game.
    pub published: Option<u32>,
    pub addon_root: String,
    pub game_root: String,
    pub game: InstallationId,
    /// None for a game the launcher did not unpack.
    pub game_package: Option<PreparedPackageInstallation>,
    pub addon_package: Option<PreparedPackageInstallation>,
    /// What Play starts, from the game's folder.
    pub start: RelativePath,
    /// The launcher's own changes to the game's files.
    pub changes: Vec<GameFileChange>,
}

impl Found {
    /// Where the game's own file `path` is now.
    pub fn now_at(&self, path: &RelativePath) -> RelativePath {
        self.changes
            .iter()
            .find_map(|change| change.moved(path.as_str()))
            .unwrap_or_else(|| path.clone())
    }
}

impl AddonService {
    /// Where the installed add-on `installation_id` goes in its base.
    pub fn place(&self, installation_id: &InstallationId) -> Result<AddonPlace, AddonError> {
        let found = match self.found(installation_id, false)? {
            Ok(found) => found,
            Err(reason) => return Ok(AddonPlace::NotPlaced { reason }),
        };
        let case_counts = self
            .place_tools
            .as_ref()
            .is_some_and(|tools| tools.folders.case_counts());
        if !found.placement.spelled_alike && case_counts {
            return Ok(AddonPlace::NotPlaced {
                reason: AddonPlaceReason::Spelling,
            });
        }
        // One line names one folder to copy into.
        let published = found.placement.published.as_ref();
        if published.is_some_and(|place| place.parts > 1) {
            return Ok(AddonPlace::NotPlaced {
                reason: AddonPlaceReason::Unclear,
            });
        }
        let inside = published.and_then(|place| place.folder.clone());
        let already_in = self.already_in(&found)?;
        let replaces = found.placement.replaces();
        Ok(AddonPlace::Placed {
            adds: found.placement.files.len() - replaces,
            replaces,
            already_in,
            inside,
            items: found
                .placement
                .items
                .into_iter()
                .map(|item| item.name)
                .collect(),
            copy_from: found.placement.copy_from,
            copy_into: found.placement.copy_into,
        })
    }

    /// The folder to show for the add-on; None when it has no sure place.
    pub fn place_folder(
        &self,
        installation_id: &InstallationId,
        folder: AddonFolder,
    ) -> Result<Option<PathBuf>, AddonError> {
        Ok(self
            .found(installation_id, true)?
            .ok()
            .map(|found| match folder {
                AddonFolder::Addon => {
                    absolute(&found.addon_root, found.placement.copy_from.as_ref())
                }
                AddonFolder::Game => {
                    let placement = &found.placement;
                    let mut folder = absolute(&found.game_root, placement.copy_into.as_ref());
                    if placement
                        .published
                        .as_ref()
                        .is_some_and(|place| place.new_folder)
                    {
                        folder.pop();
                    }
                    folder
                }
            }))
    }

    /// The place among the game's files as they lie there, or, for
    /// `as_installed`, as they are without the launcher's translation and
    /// cheats, which go out before it writes there itself.
    pub(crate) fn found(
        &self,
        installation_id: &InstallationId,
        as_installed: bool,
    ) -> Result<Result<Found, AddonPlaceReason>, AddonError> {
        let Some(tools) = &self.place_tools else {
            return Ok(Err(AddonPlaceReason::NotAvailable));
        };
        let Some(addon) = self
            .installations
            .read(installation_id)
            .map_err(AddonError::library)?
        else {
            return Ok(Err(AddonPlaceReason::AddonNotInstalled));
        };
        let Some(base) = addon
            .effective_catalog_work_code()
            .map(|code| self.base_of(code))
            .transpose()?
            .flatten()
        else {
            return Ok(Err(AddonPlaceReason::NotAvailable));
        };
        let Some(addon) = self.in_place(addon)? else {
            return Ok(Err(AddonPlaceReason::AddonNotInstalled));
        };
        let Some(game) = self.installed_base(&base)? else {
            return Ok(Err(AddonPlaceReason::BaseNotInstalled));
        };
        let (Some(addon_folder), Some(game_folder)) = (addon.folder(), game.folder()) else {
            return Ok(Err(AddonPlaceReason::NoOwnFolder));
        };
        let start = effective_start(
            &game.installation,
            game.package.as_ref(),
            &FixAtStart::None,
            self.files.as_deref(),
        )
        .ok()
        .filter(|start| start.action == LaunchActionKind::LaunchExecutable)
        .and_then(|start| in_folder(&start.path, game_folder.inside));
        let Some(start) = start else {
            return Ok(Err(AddonPlaceReason::StartUnknown));
        };
        let changes = tools
            .launcher_changes
            .launcher_file_changes(&game.installation.id)
            .map_err(AddonError::library)?
            .into_iter()
            .filter_map(|change| {
                Some(GameFileChange {
                    path: in_folder(&change.path, game_folder.inside)?,
                    kind: change.kind,
                })
            })
            .collect::<Vec<_>>();
        let game_root = game_folder.path();
        if changes
            .iter()
            .any(|change| matches!(change.kind, GameFileChangeKind::Unpacked { .. }))
            || tools.packed_games.packed(&game_root, &start)
        {
            return Ok(Err(AddonPlaceReason::PackedGame));
        }
        let addon_root = addon_folder.path();
        let read = |root: &str| tools.folders.entries(root).map_err(AddonError::library);
        let addon_entries = read(&addon_root)?;
        let game_entries = read(&game_root)?;
        let (entries, others) = match as_installed {
            true => (own_entries(game_entries, &changes), &[][..]),
            false => (game_entries, &changes[..]),
        };
        let published = match self.published_for(&addon, &base, &game)? {
            Some(place) if place.put.is_empty() => return Ok(Err(AddonPlaceReason::TakenBack)),
            Some(place) => {
                let placed = self
                    .parts(tools, &addon, &addon_root, &addon_entries, &place)?
                    .and_then(|parts| {
                        place_parts(&start, &addon_entries, &parts, &entries, others)
                            .map_err(PlaceIgnored::Refused)
                    });
                if let Err(reason) = &placed {
                    self.ignored(&place, reason);
                }
                placed.ok().map(|placement| (placement, place.revision))
            }
            None => None,
        };
        let placement = match published {
            Some((placement, revision)) => Ok((placement, Some(revision))),
            None => place_addon(&start, &addon_entries, &entries, others)
                .map(|placement| (placement, None)),
        };
        Ok(match placement {
            Ok((placement, published)) => Ok(Found {
                placement,
                published,
                addon_root,
                game_root,
                game: game.installation.id,
                game_package: game.package,
                addon_package: addon.package,
                start,
                changes,
            }),
            Err(refusal) => Err(refusal.into()),
        })
    }

    /// The place published for the add-on, when it is one for the installed
    /// version of its base.
    fn published_for(
        &self,
        addon: &InPlace,
        base: &str,
        game: &InPlace,
    ) -> Result<Option<PublishedPlace>, AddonError> {
        let Some(place) = addon
            .installation
            .effective_catalog_work_code()
            .zip(self.published.as_ref())
            .and_then(|(code, published)| published.place(&code.to_ascii_uppercase()))
        else {
            return Ok(None);
        };
        if !place.base.eq_ignore_ascii_case(base) {
            self.ignored(&place, &PlaceIgnored::OtherBase);
            return Ok(None);
        }
        let day = match &game.package {
            Some(package) => {
                let mut failed = None;
                let day = fix_version_day(package, || {
                    self.catalog.read(base).unwrap_or_else(|error| {
                        failed = Some(error);
                        None
                    })
                });
                if let Some(error) = failed {
                    return Err(error.into());
                }
                day
            }
            None => None,
        };
        if !place.is_for(day.as_deref()) {
            self.ignored(&place, &PlaceIgnored::OtherDay);
            return Ok(None);
        }
        Ok(Some(place))
    }

    /// The parts of the add-on that `place` names. The sizes of an unpacked
    /// add-on's files are read once for each time it was unpacked.
    fn parts(
        &self,
        tools: &AddonPlaceTools,
        addon: &InPlace,
        root: &str,
        entries: &[InstalledEntry],
        place: &PublishedPlace,
    ) -> Result<Result<Vec<FoundPart>, PlaceIgnored>, AddonError> {
        let files = entries
            .iter()
            .filter(|entry| entry.kind == InstalledEntryKind::File && counts(&entry.path))
            .map(|entry| &entry.path)
            .collect::<Vec<_>>();
        let id = &addon.installation.id;
        let prepared_at = addon.package.as_ref().map(|package| &package.prepared_at);
        let known = |seen: &&LookedAt| {
            Some(&seen.prepared_at) == prepared_at
                && seen.place == *place
                && seen.files.iter().eq(files.iter().copied())
        };
        let mut looked_at = self.parts.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(seen) = looked_at.get(id).filter(known) {
            return Ok(seen.parts.clone());
        }
        let sizes = tools
            .folders
            .sizes(root, &files)
            .map_err(AddonError::library)?;
        let parts = MarkedFiles::new(files.iter().copied().zip(sizes)).parts(place);
        if let Some(prepared_at) = prepared_at {
            looked_at.insert(
                id.clone(),
                LookedAt {
                    prepared_at: prepared_at.clone(),
                    place: place.clone(),
                    files: files.into_iter().cloned().collect(),
                    parts: parts.clone(),
                },
            );
        }
        Ok(parts)
    }

    /// Has the add-on's files looked at again, as before each copy.
    pub(crate) fn look_again(&self, installation_id: &InstallationId) {
        self.parts
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(installation_id);
    }

    fn ignored(&self, place: &PublishedPlace, reason: &PlaceIgnored) {
        if let Some(published) = &self.published {
            published.ignored(place, reason);
        }
    }

    /// Whether the player copied the add-on in: every file is there with
    /// its content. A file the launcher changed since, such as the list of
    /// plugins of a translated game, says neither.
    pub(crate) fn already_in(&self, found: &Found) -> Result<bool, AddonError> {
        let files = &found.placement.files;
        if !files.iter().all(|file| file.replaces) {
            return Ok(false);
        }
        let changed = found
            .changes
            .iter()
            .map(|change| change.path.as_str().to_lowercase())
            .collect::<HashSet<_>>();
        let compared = files
            .iter()
            .filter(|file| {
                !changed.contains(&file.to.as_str().to_lowercase())
                    && found.now_at(&file.to) == file.to
            })
            .map(|file| (&file.from, &file.to))
            .collect::<Vec<_>>();
        let Some(tools) = self.place_tools.as_ref().filter(|_| !compared.is_empty()) else {
            return Ok(false);
        };
        tools
            .folders
            .same_files(&found.addon_root, &found.game_root, &compared)
            .map_err(AddonError::library)
    }

    /// The work with its package, when its files are in place: added from a
    /// folder, or unpacked from its archive.
    fn in_place(&self, installation: Installation) -> Result<Option<InPlace>, AddonError> {
        let package = self
            .preparations
            .read_prepared_package(&installation.id)
            .map_err(AddonError::library)?;
        let waits = package.is_none() && installation.detection.package_inspection.is_some();
        Ok((!waits).then_some(InPlace {
            installation,
            package,
        }))
    }

    /// The Library's entry of the base whose files are in place, one that
    /// is reviewed and ready before the others.
    pub(crate) fn installed_base_id(
        &self,
        code: &str,
    ) -> Result<Option<InstallationId>, AddonError> {
        Ok(self.installed_base(code)?.map(|base| base.installation.id))
    }

    fn installed_base(&self, code: &str) -> Result<Option<InPlace>, AddonError> {
        let mut held = self
            .installations
            .list()
            .map_err(AddonError::library)?
            .into_iter()
            .filter(|installation| {
                installation
                    .effective_catalog_work_code()
                    .is_some_and(|held| held.eq_ignore_ascii_case(code))
            })
            .collect::<Vec<_>>();
        held.sort_by_key(|installation| !installation.reviewed_and_ready());
        for installation in held {
            if let Some(found) = self.in_place(installation)? {
                return Ok(Some(found));
            }
        }
        Ok(None)
    }
}

/// What was found of a published place in an add-on's files.
pub(super) struct LookedAt {
    prepared_at: String,
    place: PublishedPlace,
    files: Vec<RelativePath>,
    parts: Result<Vec<FoundPart>, PlaceIgnored>,
}

struct InPlace {
    installation: Installation,
    package: Option<PreparedPackageInstallation>,
}

impl InPlace {
    fn folder(&self) -> Option<OwnFolder<'_>> {
        Some(match &self.package {
            Some(package) => OwnFolder {
                root: &package.destination_root,
                inside: "",
            },
            None => OwnFolder {
                root: &self.installation.root_path,
                inside: self.installation.added_folder()?,
            },
        })
    }
}

/// A folder with one work and nothing else: `inside` is its place below the
/// root the Library's paths start from, `""` for the root itself.
struct OwnFolder<'a> {
    root: &'a str,
    inside: &'a str,
}

impl OwnFolder<'_> {
    fn path(&self) -> String {
        if self.inside.is_empty() {
            self.root.to_owned()
        } else {
            PathBuf::from(self.root)
                .join(self.inside)
                .to_string_lossy()
                .into_owned()
        }
    }
}

/// `path` from the folder `inside`; None when it is not in it.
fn in_folder(path: &RelativePath, inside: &str) -> Option<RelativePath> {
    if inside.is_empty() {
        return Some(path.clone());
    }
    RelativePath::parse(path.as_str().strip_prefix(inside)?.strip_prefix('/')?).ok()
}

fn absolute(root: &str, inside: Option<&RelativePath>) -> PathBuf {
    let root = PathBuf::from(root);
    match inside {
        Some(inside) => inside
            .as_str()
            .split('/')
            .fold(root, |path, part| path.join(part)),
        None => root,
    }
}

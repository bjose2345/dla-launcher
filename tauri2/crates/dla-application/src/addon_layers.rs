//! Add-ons copied into their base games by the launcher (ADR 0120): what a
//! card offers, putting one in and taking it out so that the game always
//! ends with all of an add-on's files or none, and what the rest of the
//! launcher must know of them.

mod around;
mod back;
mod switch;

use std::{collections::HashSet, sync::Arc};

use dla_domain::{
    CatalogRomContents,
    addon_layer::{
        AddonLayer, AddonLayerFile, AddonLayerState, LayerFileChange, LayerFit,
        same_in_every_release, written_paths,
    },
    addon_place::is_library,
    fix::{
        AppliedFix, AppliedFixFile, AppliedFixState, FileHash, FixFileChange, PlacedFile,
        fix_version_day,
    },
    installation::{InstallationId, RelativePath},
    package::PreparedPackageInstallation,
    translation::GameFileChangeKind,
};
use serde::Serialize;
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use self::{
    around::LayerAsides,
    back::{OlderInGame, PutBack, Renewed},
    switch::LayerRecovery,
};
use crate::{
    addons::{AddonError, AddonPlace, AddonPlaceReason, AddonService, Found},
    catalog::CatalogReader,
    file_switch::GameFileMoves,
    fixes::{AppliedFixStore, FixMarks, LauncherChangesAroundFix},
    installation::InstallationStore,
    package_preparation::PackagePreparationStore,
    translation_and_cheats::{LauncherChange, NotPutBack, TakenOut},
};

#[derive(Debug, Error)]
pub enum AddonLayerError {
    #[error("the add-on is not in a game: {0}")]
    NotFound(String),
    #[error("the launcher cannot put this add-on in: {0}")]
    NotForThis(String),
    /// Nothing says where its files go in the game as it is now.
    #[error("the add-on has no place in the game: {0}")]
    NoPlace(String),
    #[error("the game has every file of the add-on already")]
    AlreadyIn,
    /// Nothing was changed: the player is asked first.
    #[error("the add-on may be for another version of the game")]
    OtherVersion,
    #[error("another add-on, {0}, has a different file at the same place")]
    Clash(String),
    #[error("a fix wrote some of the same files")]
    FixFirst,
    #[error("another add-on, {0}, wrote some of the same files later")]
    AddonFirst(String),
    #[error("the game or one of its media is in use")]
    InUse,
    #[error("the disk has not enough space")]
    NoSpace,
    #[error("the original files the add-on replaced are missing or changed")]
    OriginalsMissing,
    #[error("a change of the game was cut short and is not finished: {0}")]
    Unfinished(String),
    #[error("{0}")]
    Failed(String),
}

impl AddonLayerError {
    fn failed(error: impl std::fmt::Display) -> Self {
        Self::Failed(error.to_string())
    }

    /// The stable code the screen picks its text by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NoPlace(_) => "no_place",
            Self::AlreadyIn => "already_in",
            Self::OtherVersion => "other_version",
            Self::Clash(_) => "clash",
            Self::FixFirst => "fix_first",
            Self::AddonFirst(_) => "addon_first",
            Self::InUse => "in_use",
            Self::NoSpace => "no_space",
            Self::OriginalsMissing => "originals_missing",
            Self::Unfinished(_) => "unfinished",
            Self::NotFound(_) | Self::NotForThis(_) | Self::Failed(_) => "failed",
        }
    }

    /// The other add-on the text names.
    pub fn other_work(&self) -> Option<&str> {
        match self {
            Self::Clash(work) | Self::AddonFirst(work) => Some(work),
            _ => None,
        }
    }
}

impl From<AddonError> for AddonLayerError {
    fn from(error: AddonError) -> Self {
        Self::failed(error)
    }
}

/// A file that becomes another add-on's when the one that wrote it goes.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PassedFile {
    pub to_operation: String,
    pub path: RelativePath,
    /// Added or replaced, as the add-on that goes had it.
    pub change: FixFileChange,
}

/// The add-ons in games, kept with the user-owned library state.
pub trait AddonLayerStore: Send + Sync {
    /// Every add-on of the game, in the order they went in, with its files.
    fn layers_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String>;

    /// The same without the files.
    fn layer_heads_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String>;

    /// The games the entry's add-on is in, without the files. With `work`,
    /// also those whose entry of that work left the Library.
    fn layer_heads_of(
        &self,
        addon: &InstallationId,
        work: Option<&str>,
    ) -> Result<Vec<AddonLayer>, String>;

    fn list_layer_heads(&self) -> Result<Vec<AddonLayer>, String>;

    fn read_layer(&self, operation_id: &str) -> Result<Option<AddonLayer>, String>;

    /// Writes the intent, the record with every file, in one transaction.
    fn begin_layer(&self, layer: &AddonLayer) -> Result<(), String>;

    fn set_layer_state(&self, operation_id: &str, state: AddonLayerState) -> Result<(), String>;

    /// Records the add-on as in, and forgets that a version before had it.
    fn record_layer_applied(&self, operation_id: &str, applied_at: &str) -> Result<(), String>;

    /// Keeps only that the game had the add-on, and gives each passed file
    /// to its new add-on, in one transaction.
    fn drop_layer(&self, operation_id: &str, passed: &[PassedFile]) -> Result<(), String>;

    /// Removes the record and gives each passed file to its new add-on, in
    /// one transaction.
    fn remove_layer(&self, operation_id: &str, passed: &[PassedFile]) -> Result<(), String>;

    /// Whether the game is starting or running, or one of its media is open.
    fn game_in_play(&self, base: &InstallationId) -> Result<bool, String>;
}

#[derive(Debug, Eq, PartialEq)]
pub enum StageError {
    NoSpace,
    Failed(String),
}

/// The files of an add-on, beside the moves in its game.
pub trait AddonFiles: GameFileMoves {
    /// The free bytes on the volume of the game at `root`; None when the
    /// system does not say.
    fn free_space(&self, root: &str) -> Option<u64>;

    fn size(&self, root: &str, path: &RelativePath) -> Result<u64, String>;

    fn same_content(
        &self,
        root: &str,
        path: &RelativePath,
        other_root: &str,
        other: &RelativePath,
    ) -> Result<bool, String>;

    /// Whether the file is a program or a library, by its content.
    fn machine_code(&self, root: &str, path: &RelativePath) -> Result<bool, String>;

    /// Makes the folder aside with its marker, and copies each file from
    /// `addon_root` to `new/<slot>`, the slot its place in `files`. A file
    /// that replaces an installed one takes that file's permissions, an
    /// added one the default ones. `copied` is told the bytes so far. The
    /// hashes of the files written, in the order asked.
    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        addon_root: &str,
        files: &[PlacedFile],
        copied: &dyn Fn(u64),
    ) -> Result<Vec<FileHash>, StageError>;

    /// Moves an original from one add-on's folder aside to another's; done
    /// already when only the second has it.
    fn pass_original(&self, root: &str, from: (&str, u32), to: (&str, u32)) -> Result<(), String>;
}

/// The backup of a game's saves made before an add-on goes in or out. A
/// game whose saves the launcher does not know is no error.
pub trait SavesBeforeAddon: Send + Sync {
    fn back_up(&self, installation_id: &InstallationId, now: &str) -> Result<(), String>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonGameAction {
    Install,
    Remove,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonGameStage {
    Checking,
    Copying,
    Removing,
    Done,
    Failed,
}

/// Where putting an add-on in or taking it out is.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonGameProgress {
    pub operation_id: String,
    pub base_installation_id: InstallationId,
    pub addon_installation_id: Option<InstallationId>,
    pub action: AddonGameAction,
    pub stage: AddonGameStage,
    pub copied_bytes: u64,
    pub total_bytes: u64,
    /// `AddonLayerError::code` when the stage is `failed`.
    pub code: Option<String>,
    /// The add-on the text of the code names.
    pub other: Option<NamedWork>,
    /// After taking it out: originals put back over files that changed
    /// since, and files it added that changed since and were left.
    pub set_back: u32,
    pub left: u32,
    /// The launcher's translation or cheats that could not be put back, and
    /// are off now.
    pub turned_off: Vec<LauncherChange>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NamedWork {
    pub code: String,
    pub title: String,
    pub title_english: String,
}

/// What an add-on's card shows (ADR 0120).
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AddonGameView {
    pub state: AddonGameState,
    /// The game's entry, when it is installed.
    pub base_installation_id: Option<InstallationId>,
    /// The add-on in the game, for taking it out.
    pub operation_id: Option<String>,
    /// Set for `by_hand`: what the card before this feature shows.
    pub place: Option<AddonPlace>,
    pub adds: usize,
    pub replaces: usize,
    /// For `in_game`: the add-on was updated since, and the game still has
    /// the files of before.
    pub older: bool,
    /// Set by the caller that runs the jobs.
    pub working: Option<AddonGameAction>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AddonGameState {
    /// The launcher does not put this one in; `place` says whether it knows
    /// where the files go.
    ByHand,
    Ready,
    InGame,
    /// The game has every file, and not from the launcher.
    AlreadyIn,
    /// Cut short and not finished: Remove tries again.
    Unfinished,
}

/// An add-on of the Library that is in its game, as the lists mark it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LibraryAddonGame {
    pub installation_id: InstallationId,
    /// The game, as on its card.
    pub base_installation_id: InstallationId,
    pub state: AddonGameState,
    /// As on its card: the game still has the files from before its update.
    pub older: bool,
}

/// An add-on as its game's card shows it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameAddon {
    pub operation_id: String,
    pub work: NamedWork,
    /// None once the Library no longer has the add-on.
    pub addon_installation_id: Option<InstallationId>,
    pub state: GameAddonState,
    /// For `not_in_this_version`: the launcher can put it into this one.
    pub ready: bool,
    /// Set by the caller that runs the jobs: the launcher put it back by
    /// itself, and the player has not seen that yet.
    pub back: bool,
    /// Set by the caller that runs the jobs.
    pub working: Option<AddonGameAction>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GameAddonState {
    InGame,
    /// It was in the version an update or a repair replaced.
    NotInThisVersion,
    Unfinished,
}

/// How putting an add-on in or taking it out ended, and what of the
/// launcher's translation and cheats could not be put back.
#[derive(Debug)]
#[must_use]
pub struct LayerEnd<T> {
    pub result: Result<T, AddonLayerError>,
    pub turned_off: Vec<NotPutBack>,
}

pub struct AddonLayerService {
    addons: Arc<AddonService>,
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    store: Arc<dyn AddonLayerStore>,
    fixes: Arc<dyn AppliedFixStore>,
    files: Arc<dyn AddonFiles>,
    marks: Arc<dyn FixMarks>,
    catalog: Arc<dyn CatalogReader>,
    around: Option<Arc<dyn LauncherChangesAroundFix>>,
    saves: Option<Arc<dyn SavesBeforeAddon>>,
}

/// What the service reads and writes with.
pub struct AddonLayerParts {
    pub addons: Arc<AddonService>,
    pub installations: Arc<dyn InstallationStore>,
    pub preparations: Arc<dyn PackagePreparationStore>,
    pub store: Arc<dyn AddonLayerStore>,
    pub fixes: Arc<dyn AppliedFixStore>,
    pub files: Arc<dyn AddonFiles>,
    pub marks: Arc<dyn FixMarks>,
    pub catalog: Arc<dyn CatalogReader>,
}

/// What the record alone says of an add-on that has one.
fn recorded_state(layer: &AddonLayer) -> AddonGameState {
    if layer.unfinished() {
        AddonGameState::Unfinished
    } else {
        AddonGameState::InGame
    }
}

impl AddonLayerService {
    pub fn new(parts: AddonLayerParts) -> Self {
        Self {
            addons: parts.addons,
            installations: parts.installations,
            preparations: parts.preparations,
            store: parts.store,
            fixes: parts.fixes,
            files: parts.files,
            marks: parts.marks,
            catalog: parts.catalog,
            around: None,
            saves: None,
        }
    }

    /// Without it, a game with translation or cheats on is refused.
    pub fn with_changes_around(mut self, around: Arc<dyn LauncherChangesAroundFix>) -> Self {
        self.around = Some(around);
        self
    }

    pub fn with_saves(mut self, saves: Arc<dyn SavesBeforeAddon>) -> Self {
        self.saves = Some(saves);
        self
    }

    /// What the card of the add-on `installation_id` shows. The record
    /// answers alone when the add-on is in its game; the folders are read
    /// only when it is not.
    pub fn read(&self, installation_id: &InstallationId) -> Result<AddonGameView, AddonLayerError> {
        let mut view = AddonGameView {
            state: AddonGameState::ByHand,
            base_installation_id: None,
            operation_id: None,
            place: None,
            adds: 0,
            replaces: 0,
            older: false,
            working: None,
        };
        let not_placed = |reason| Some(AddonPlace::NotPlaced { reason });
        let work = self
            .installations
            .read(installation_id)
            .map_err(AddonLayerError::failed)?
            .and_then(|addon| addon.effective_catalog_work_code().map(str::to_owned));
        let base = match &work {
            Some(work) => self.addons.base_of(work)?,
            None => None,
        };
        let (Some(work), Some(base)) = (work, base) else {
            view.place = not_placed(AddonPlaceReason::NotAvailable);
            return Ok(view);
        };
        view.base_installation_id = self.addons.installed_base_id(&base)?;
        if let Some(layer) =
            self.layer_of(installation_id, &work, view.base_installation_id.as_ref())?
        {
            view.state = recorded_state(&layer);
            view.older = self.older(&layer, installation_id)?;
            view.base_installation_id = Some(layer.base_installation_id);
            view.operation_id = Some(layer.operation_id);
            return Ok(view);
        }
        let found = match self.addons.found(installation_id, true)? {
            Ok(found) => found,
            Err(_) => {
                view.place = Some(self.addons.place(installation_id)?);
                return Ok(view);
            }
        };
        let already_in = self.addons.already_in(&found)?;
        if already_in && !self.launcher_wrote_one_of(&found)? {
            view.state = AddonGameState::AlreadyIn;
            return Ok(view);
        }
        if self.refusal(&found, false)?.is_some() {
            view.place = Some(self.addons.place(installation_id)?);
            return Ok(view);
        }
        view.replaces = found.placement.replaces();
        view.adds = found.placement.files.len() - view.replaces;
        view.state = AddonGameState::Ready;
        Ok(view)
    }

    /// Every add-on of the Library that a game has from the launcher, as its
    /// own card says it. Only the records are read: files the player copied
    /// himself are known to the card alone, which reads the folders.
    pub fn read_library(&self) -> Result<Vec<LibraryAddonGame>, AddonLayerError> {
        let layers = self
            .store
            .list_layer_heads()
            .map_err(AddonLayerError::failed)?;
        if layers.is_empty() {
            return Ok(Vec::new());
        }
        let mut addons = Vec::new();
        for addon in self.addons.library()? {
            let recorded = layers.iter().any(|layer| {
                layer.addon_installation_id.as_ref() == Some(&addon.installation_id)
                    || layer.addon_work.eq_ignore_ascii_case(&addon.work_code)
            });
            if !recorded {
                continue;
            }
            let base = self.addons.installed_base_id(&addon.base.code)?;
            if let Some(layer) =
                self.layer_of(&addon.installation_id, &addon.work_code, base.as_ref())?
            {
                addons.push(LibraryAddonGame {
                    state: recorded_state(&layer),
                    older: self.older(&layer, &addon.installation_id)?,
                    installation_id: addon.installation_id,
                    base_installation_id: layer.base_installation_id,
                });
            }
        }
        Ok(addons)
    }

    /// The add-ons the game has, or had in the version before, by the order
    /// they went in. Of one the version of now does not have, its folder and
    /// the game's are read.
    pub fn read_game(&self, base: &InstallationId) -> Result<Vec<GameAddon>, AddonLayerError> {
        let layers = self
            .store
            .layer_heads_in(base)
            .map_err(AddonLayerError::failed)?;
        if layers.is_empty() {
            return Ok(Vec::new());
        }
        let prepared = self.prepared(base)?;
        let mut addons = Vec::new();
        for layer in layers {
            let mut ready = false;
            let state = if layer.unfinished() {
                GameAddonState::Unfinished
            } else if prepared
                .as_ref()
                .is_some_and(|prepared| layer.of_package(prepared))
            {
                GameAddonState::InGame
            } else if let Some(addon) = &layer.addon_installation_id {
                // One that cannot be read now is only not offered.
                match self.read(addon) {
                    Ok(view) if view.base_installation_id.as_ref() == Some(base) => {
                        if view.state == AddonGameState::AlreadyIn {
                            continue;
                        }
                        ready = view.state == AddonGameState::Ready;
                    }
                    _ => {}
                }
                GameAddonState::NotInThisVersion
            } else {
                continue;
            };
            addons.push(GameAddon {
                work: self.named(&layer.addon_work),
                operation_id: layer.operation_id,
                addon_installation_id: layer.addon_installation_id,
                state,
                ready,
                back: false,
                working: None,
            });
        }
        Ok(addons)
    }

    /// The games `addon` is in now, to take it out of before its own files
    /// go.
    pub fn games_with(
        &self,
        addon: &InstallationId,
    ) -> Result<Vec<(String, InstallationId)>, AddonLayerError> {
        let mut games = Vec::new();
        for layer in self
            .store
            .layer_heads_of(addon, None)
            .map_err(AddonLayerError::failed)?
        {
            let in_it = layer.unfinished()
                || self
                    .prepared(&layer.base_installation_id)?
                    .is_some_and(|prepared| layer.of_package(&prepared));
            if in_it {
                games.push((layer.operation_id, layer.base_installation_id));
            }
        }
        Ok(games)
    }

    /// The game and the add-on's entry of what `operation_id` put in.
    pub fn parties(
        &self,
        operation_id: &str,
    ) -> Result<(InstallationId, Option<InstallationId>), AddonLayerError> {
        self.store
            .read_layer(operation_id)
            .map_err(AddonLayerError::failed)?
            .map(|layer| (layer.base_installation_id, layer.addon_installation_id))
            .ok_or_else(|| AddonLayerError::NotFound(operation_id.to_owned()))
    }

    /// Why the add-on of `operation_id` counts as one for its game's version.
    pub fn accepted(&self, operation_id: &str) -> Result<LayerFit, AddonLayerError> {
        self.store
            .read_layer(operation_id)
            .map_err(AddonLayerError::Failed)?
            .map(|layer| layer.accepted)
            .ok_or_else(|| AddonLayerError::NotFound(operation_id.to_owned()))
    }

    /// The installed game the add-on would go into.
    pub fn game_for(&self, addon: &InstallationId) -> Result<InstallationId, AddonLayerError> {
        let not_here = || AddonLayerError::NotForThis("its game is not installed".to_owned());
        let base = self
            .installations
            .read(addon)
            .map_err(AddonLayerError::failed)?
            .and_then(|addon| addon.effective_catalog_work_code().map(str::to_owned))
            .map(|work| self.addons.base_of(&work))
            .transpose()?
            .flatten()
            .ok_or_else(not_here)?;
        self.addons.installed_base_id(&base)?.ok_or_else(not_here)
    }

    /// The work's titles; the code alone when the catalog lacks it.
    pub fn named(&self, code: &str) -> NamedWork {
        let work = self
            .addons
            .works(&[code.to_owned()])
            .ok()
            .and_then(|mut works| works.remove(&code.to_lowercase()));
        NamedWork {
            code: code.to_owned(),
            title: work
                .as_ref()
                .map(|work| work.title.clone())
                .unwrap_or_default(),
            title_english: work.map(|work| work.title_english).unwrap_or_default(),
        }
    }

    /// The add-on's layer in a game's present folder, in its installed base
    /// first.
    fn layer_of(
        &self,
        addon: &InstallationId,
        work: &str,
        base: Option<&InstallationId>,
    ) -> Result<Option<AddonLayer>, AddonLayerError> {
        let mut layers = match base {
            Some(base) => self
                .store
                .layer_heads_in(base)
                .map_err(AddonLayerError::failed)?
                .into_iter()
                .filter(|layer| layer.addon_work.eq_ignore_ascii_case(work))
                .collect(),
            None => Vec::new(),
        };
        layers.extend(
            self.store
                .layer_heads_of(addon, Some(work))
                .map_err(AddonLayerError::failed)?,
        );
        for layer in layers {
            if layer.unfinished()
                || self
                    .prepared(&layer.base_installation_id)?
                    .is_some_and(|prepared| layer.of_package(&prepared))
            {
                return Ok(Some(layer));
            }
        }
        Ok(None)
    }

    fn prepared(
        &self,
        base: &InstallationId,
    ) -> Result<Option<PreparedPackageInstallation>, AddonLayerError> {
        self.preparations
            .read_prepared_package(base)
            .map_err(AddonLayerError::failed)
    }

    /// The fix applied to the game's present folder.
    fn fix_in(
        &self,
        prepared: &PreparedPackageInstallation,
    ) -> Result<Option<AppliedFix>, AddonLayerError> {
        Ok(self
            .fixes
            .read_applied_fix(&prepared.installation_id)
            .map_err(AddonLayerError::failed)?
            .filter(|fix| fix.state != AppliedFixState::Applied || fix.of_package(prepared)))
    }

    /// Whether a fix or another add-on wrote a file where one of the
    /// add-on's goes: that it is in is then not the player's doing.
    fn launcher_wrote_one_of(&self, found: &Found) -> Result<bool, AddonLayerError> {
        let Some(prepared) = &found.game_package else {
            return Ok(false);
        };
        let mut written = self
            .store
            .layers_in(&found.game)
            .map_err(AddonLayerError::failed)?
            .iter()
            .filter(|layer| layer.of_package(prepared))
            .flat_map(|layer| written_paths(&layer.moved()))
            .collect::<HashSet<_>>();
        if let Some(fix) = self.fix_in(prepared)? {
            written.extend(written_paths(&fix.files));
        }
        Ok(found
            .placement
            .files
            .iter()
            .any(|file| written.contains(&file.to.as_str().to_lowercase())))
    }

    /// Why the launcher does not put the add-on in although it knows the
    /// place. An add-on changes what the game's engine reads and never the
    /// engine: a library must be the very one the game has. `by_content`
    /// also reads the start of every file, for code that is not named so.
    fn refusal(&self, found: &Found, by_content: bool) -> Result<Option<String>, AddonLayerError> {
        if found.game_package.is_none() {
            return Ok(Some("the launcher did not unpack the game".to_owned()));
        }
        if self.marked(&found.game_root, &found.start) {
            return Ok(Some(format!("{} carries the seller's mark", found.start)));
        }
        for file in &found.placement.files {
            let library = is_library(&file.from)
                || (by_content
                    && self
                        .files
                        .machine_code(&found.addon_root, &file.from)
                        .map_err(AddonLayerError::Failed)?);
            if library && !(file.replaces && self.same(found, file)?) {
                return Ok(Some(format!("{} is a program's library", file.from)));
            }
        }
        Ok(None)
    }

    /// Whether the installed file carries the mark of the seller's
    /// activation layer (ADR 0092), or cannot be read.
    fn marked(&self, root: &str, path: &RelativePath) -> bool {
        self.marks.marked(root, path).unwrap_or(true)
    }

    fn same(&self, found: &Found, file: &PlacedFile) -> Result<bool, AddonLayerError> {
        self.files
            .same_content(
                &found.addon_root,
                &file.from,
                &found.game_root,
                &found.now_at(&file.to),
            )
            .map_err(AddonLayerError::Failed)
    }

    /// Whether the add-on is made for the installed version; None when
    /// nothing tells. A published place that names this version answers
    /// where the files and the catalog do not. `replaced` are the game's own
    /// files the add-on changes.
    fn fit(
        &self,
        found: &Found,
        addon_work: &str,
        replaced: &[&RelativePath],
    ) -> Result<Option<LayerFit>, AddonLayerError> {
        Ok(self
            .proven_fit(found, addon_work, replaced)?
            .or(found.published.map(LayerFit::Published)))
    }

    /// The same as far as the files and the catalog tell.
    fn proven_fit(
        &self,
        found: &Found,
        addon_work: &str,
        replaced: &[&RelativePath],
    ) -> Result<Option<LayerFit>, AddonLayerError> {
        if replaced.is_empty() {
            return Ok(Some(LayerFit::ReplacesNothing));
        }
        let Some(game) = &found.game_package else {
            return Ok(None);
        };
        let Some(base_work) = self
            .installations
            .read(&found.game)
            .map_err(AddonLayerError::failed)?
            .and_then(|game| game.effective_catalog_work_code().map(str::to_owned))
        else {
            return Ok(None);
        };
        // The catalog is a cache an import replaces: what it cannot answer
        // now proves nothing.
        let detail = |work: &str| self.catalog.read(work).ok().flatten();
        let day = |package: Option<&PreparedPackageInstallation>, work: &str| {
            package.and_then(|package| fix_version_day(package, || detail(work)))
        };
        let addon_day = day(found.addon_package.as_ref(), addon_work);
        if addon_day.is_some() && addon_day == day(Some(game), &base_work) {
            return Ok(Some(LayerFit::SameDay));
        }
        let Some(releases) = self.releases(&base_work) else {
            return Ok(None);
        };
        let Some(hashes) = replaced
            .iter()
            .map(|path| self.own_hash(found, path))
            .collect::<Result<Option<Vec<_>>, _>>()?
        else {
            return Ok(None);
        };
        let pairs = replaced.iter().copied().zip(&hashes).collect::<Vec<_>>();
        Ok(same_in_every_release(&pairs, &releases).then_some(LayerFit::SameInEveryVersion))
    }

    /// The game's own content of the file, also where the launcher's
    /// translation or cheats changed it; None for an archive patched in
    /// place, whose content of before is not on the disk.
    fn own_hash(
        &self,
        found: &Found,
        path: &RelativePath,
    ) -> Result<Option<FileHash>, AddonLayerError> {
        for change in found.changes.iter().filter(|change| change.path == *path) {
            match &change.kind {
                GameFileChangeKind::Changed { original, .. } => {
                    return Ok(Some(FileHash {
                        sha256: hex::encode(Sha256::digest(original)),
                        bytes: original.len() as u64,
                    }));
                }
                GameFileChangeKind::Patched { .. } => return Ok(None),
                _ => {}
            }
        }
        self.files
            .hash(
                &found.game_root,
                "",
                &crate::file_switch::FixPlace::Game(found.now_at(path)),
            )
            .map_err(AddonLayerError::Failed)?
            .map(Some)
            .ok_or_else(|| AddonLayerError::Failed(format!("{path} is gone")))
    }

    /// The scans of every release of the work the catalog lists, the parts
    /// of a split set together; None when one was not scanned.
    fn releases(&self, work: &str) -> Option<Vec<Vec<CatalogRomContents>>> {
        let detail = self.catalog.read(work).ok()??;
        let mut releases: Vec<((&str, &str), Vec<CatalogRomContents>)> = Vec::new();
        for (position, rom) in detail.roms.iter().enumerate() {
            let scan = self.catalog.read_rom_contents(work, position).ok()??;
            let release = (rom.update_date.trim(), rom.version.trim());
            match releases.iter_mut().find(|(held, _)| *held == release) {
                Some((_, scans)) => scans.push(scan),
                None => releases.push((release, vec![scan])),
            }
        }
        Some(releases.into_iter().map(|(_, scans)| scans).collect())
    }
}

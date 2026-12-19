//! Fixes from the DLA archive for an installed work (ADR 0094): which fix a
//! work is offered, where the files of its zip go, and applying and undoing
//! it so that the game always ends with all of a fix's files or none.

mod switch;

use std::{
    collections::{BTreeSet, HashMap},
    sync::{Arc, Mutex, PoisonError},
};

use dla_domain::{
    CatalogWorkDetail,
    fix::{
        AppliedFix, AppliedFixFile, AppliedFixState, FileHash, FixFile, FixFileChange, FixLetter,
        FixPlacement, InstalledEntry, InstalledEntryKind, PlacedFile, RepackedRelease,
        fix_version_day, repacked_release, same_files,
    },
    installation::{InstallationId, RelativePath},
    package::PreparedPackageInstallation,
    translation::{GameFileChange, GameFileChangeKind},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

pub use self::switch::{FixRecovery, Undone};
use crate::{
    catalog::CatalogReader,
    installation::{InstallationLibraryError, InstallationStore},
    launch::FixAtStart,
    maintenance::{InstallationFixes, LauncherFileChanges, LibraryMaintenanceError},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
    start_program::{StartFiles, effective_start},
    translation_and_cheats::{
        LauncherChange, NotPutBack, NotTakenOut, TakenOut, TranslationAndCheats,
    },
};

/// The largest file the overlay service serves.
pub const MAX_FIX_ZIP_BYTES: u64 = 64 * 1024 * 1024;

/// The folders the launcher's translation and cheats write in a game. They
/// are out of the game while a fix is placed, and come back after it.
const LAUNCHER_FOLDERS: [&str; 2] = ["dla-translation", "dla-cheats"];

#[derive(Debug, Error)]
pub enum FixError {
    #[error("installation was not found: {0}")]
    NotFound(String),
    #[error("the work has no fix to offer")]
    NotOffered,
    #[error("sign in to DLA first")]
    SignedOut,
    #[error("this account may not download fixes")]
    Refused,
    #[error("the fix is no longer the one listed for this version")]
    NotListed,
    #[error("the fix could not be downloaded: {0}")]
    Unavailable(String),
    #[error("the fix cannot be applied here: {0}")]
    Declined(FixDecline),
    #[error("the game folder could not be read: {0}")]
    Folder(String),
    #[error("the game or one of its media is in use")]
    InUse,
    #[error("translation or cheats are on, so the launcher's own files are in the game")]
    LauncherChanges,
    #[error("{0}")]
    TakeOut(String),
    #[error("a fix was cut short and is not finished: {0}")]
    Unfinished(String),
    #[error("no fix is applied to this installation")]
    NotApplied,
    #[error("the original files the fix replaced are missing or changed")]
    OriginalsMissing,
    #[error("the game changed since it was checked: {0}")]
    Changed(String),
    #[error("the fix's files could not be put in place: {0}")]
    Switch(String),
    #[error("the record of the applied fix could not be read or saved: {0}")]
    Store(String),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Package(#[from] PackagePreparationError),
    #[error(transparent)]
    Maintenance(#[from] LibraryMaintenanceError),
}

impl FixError {
    pub fn store(error: impl std::fmt::Display) -> Self {
        Self::Store(error.to_string())
    }

    /// The stable code the screen picks its text by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound(_) | Self::NotOffered | Self::NotApplied => "not_offered",
            Self::SignedOut | Self::Refused | Self::NotListed | Self::Unavailable(_) => {
                "download_failed"
            }
            Self::Declined(_) => "declined",
            Self::InUse => "in_use",
            Self::LauncherChanges => "translation_or_cheats_on",
            Self::Unfinished(_) => "unfinished",
            Self::OriginalsMissing => "originals_missing",
            Self::Folder(_)
            | Self::TakeOut(_)
            | Self::Changed(_)
            | Self::Switch(_)
            | Self::Store(_)
            | Self::Library(_)
            | Self::Package(_)
            | Self::Maintenance(_) => "failed",
        }
    }
}

/// Why a fix is not applied to an installation. For the log only: the
/// player is told no reason.
#[derive(Clone, Debug, Eq, PartialEq, Error)]
pub enum FixDecline {
    #[error("the start program or a folder on its way is not installed")]
    StartMissing,
    #[error("{0} carries the mark of the seller's activation layer, or cannot be read")]
    Marked(RelativePath),
    #[error("the zip holds {0}")]
    Zip(String),
    #[error("two folders fit the zip equally well, and neither holds the start program")]
    Ambiguous,
    #[error("no file of the zip is installed, and the zip has folders")]
    NoMatch,
    #[error("{0} fits more than one installed name")]
    CaseClash(String),
    #[error("{0} is installed as a folder or a link, not a file")]
    NotAFile(RelativePath),
    #[error("{0} is a file or a link where a folder is needed")]
    InTheWay(RelativePath),
    #[error("{0} is the launcher's own")]
    LaunchersOwn(String),
}

/// What the archive lists for a version day of a work.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PublishedLetter {
    /// The highest letter of the day.
    Letter(FixLetter),
    None,
    SignedOut,
    /// The account may not read the archive's fixes.
    Refused,
}

/// Where fixes come from: the DLA archive, or a folder laid out the same
/// way on this PC while testing.
pub trait PublishedFixes: Send + Sync {
    /// The highest letter listed for the work's version day, from a copy of
    /// the index at most an hour old.
    fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError>;

    /// The letter's zip, checked against its `manifest.json`. The index is
    /// read afresh first: `letter` must still be the highest of the day.
    fn download(&self, work: &str, day: &str, letter: FixLetter) -> Result<Vec<u8>, FixError>;
}

/// A file a fix moves: in the game, from the installation's root, or kept
/// in the fix's folder aside, `old/<slot>` for an original and `new/<slot>`
/// for a file of the fix that is not in the game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FixPlace {
    Game(RelativePath),
    Old(u32),
    New(u32),
}

/// A fix's zip, the installation's folder and the fix's folder aside on
/// disk. Every path is checked to stay inside its folder with no link on
/// the way.
pub trait FixFiles: Send + Sync {
    /// Every file of a fix's zip, each entry checked as the index command
    /// checks it (ADR 0093), names read as ADR 0047 reads them. The error
    /// says what the zip holds that is refused.
    fn read_zip(&self, zip: &[u8]) -> Result<Vec<FixFile>, String>;

    /// Every file, folder and other entry under `root`, links not followed.
    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String>;

    /// The folder aside of the fix `operation_id` for the installation
    /// played from `root`, as a root its kept files can be read from.
    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String>;

    /// Makes the folder aside with its marker, and writes each placed file
    /// of the zip to `new/<slot>`, the slot its place in `files`, checked
    /// and read whole as `read_zip` reads it. A file that replaces an
    /// installed one takes that file's permissions where the system has
    /// them; an added file gets the default ones, and the zip's own are
    /// never used. The hashes of the files written, in the order asked.
    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        zip: &[u8],
        files: &[PlacedFile],
    ) -> Result<Vec<FileHash>, String>;

    /// The file at `place`, none when nothing is there. An error for a
    /// folder, a link or a file that cannot be read.
    fn hash(
        &self,
        root: &str,
        operation_id: &str,
        place: &FixPlace,
    ) -> Result<Option<FileHash>, String>;

    /// Moves a file by rename, never over anything.
    fn move_file(
        &self,
        root: &str,
        operation_id: &str,
        from: &FixPlace,
        to: &FixPlace,
    ) -> Result<(), String>;

    /// Makes a folder in the game where nothing is.
    fn make_folder(&self, root: &str, path: &RelativePath) -> Result<(), String>;

    /// Removes a folder of the game when it is empty. False when it holds
    /// anything or is not there.
    fn remove_empty_folder(&self, root: &str, path: &RelativePath) -> Result<bool, String>;

    /// Whether the folder aside is there with a marker naming this
    /// installation and operation.
    fn aside_present(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<bool, String>;

    /// Deletes the folder aside and everything in it; nothing when it is
    /// not there.
    fn delete_aside(&self, root: &str, operation_id: &str) -> Result<(), String>;

    /// Moves the folder aside from beside `from_root` to beside `to_root`,
    /// by rename.
    fn carry_aside(&self, from_root: &str, to_root: &str, operation_id: &str)
    -> Result<(), String>;

    /// Deletes every folder aside beside the game folders `roots` whose
    /// marker names an operation not in `keep`, and every empty one. One
    /// with an unreadable marker and files in it is kept. How many it
    /// deleted.
    fn remove_orphan_asides(
        &self,
        roots: &[String],
        keep: &BTreeSet<String>,
    ) -> Result<u64, String>;
}

/// The launcher's translation and cheats, taken out of the game's files
/// before Apply or Undo and put back after, so a translation is always made
/// from the files the game has and taking it out never writes a file of
/// before the change over the change.
pub trait LauncherChangesAroundFix: Send + Sync {
    /// `now` is for what goes back in when only one could be taken out.
    fn take_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<TakenOut, NotTakenOut>;

    /// What could not be put back stays off.
    fn put_back(
        &self,
        installation_id: &InstallationId,
        taken: &TakenOut,
        now: &str,
    ) -> Vec<NotPutBack>;
}

impl LauncherChangesAroundFix for TranslationAndCheats {
    fn take_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<TakenOut, NotTakenOut> {
        TranslationAndCheats::take_out(self, installation_id, now)
    }

    fn put_back(
        &self,
        installation_id: &InstallationId,
        taken: &TakenOut,
        now: &str,
    ) -> Vec<NotPutBack> {
        TranslationAndCheats::put_back(self, installation_id, taken, now)
    }
}

/// How an Apply or Undo ended, and what of the launcher's translation and
/// cheats it took out of the game and could not put back.
#[derive(Debug)]
#[must_use]
pub struct FixEnd<T> {
    pub result: Result<T, FixError>,
    pub turned_off: Vec<NotPutBack>,
}

/// The mark of the seller's activation layer (ADR 0092).
pub trait FixMarks: Send + Sync {
    /// Whether the installed file carries the mark. An error when it cannot
    /// be read, which declines a fix as the mark does.
    fn marked(&self, root: &str, path: &RelativePath) -> Result<bool, String>;
}

/// The fixes applied to installations, kept with the user-owned library
/// state, never with the catalog.
pub trait AppliedFixStore: Send + Sync {
    fn read_applied_fix(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<AppliedFix>, FixError>;

    fn list_applied_fixes(&self) -> Result<Vec<AppliedFix>, FixError>;

    /// Writes the intent, the record with every file, in one transaction.
    /// Refused when the installation has a record already.
    fn begin_applied_fix(&self, fix: &AppliedFix) -> Result<(), FixError>;

    fn set_applied_fix_state(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
        state: AppliedFixState,
        applied_at: Option<&str>,
    ) -> Result<(), FixError>;

    /// Records the apply as done. With `drops_players_start`, the start the
    /// player chose for the installation is dropped in the same transaction
    /// (ADR 0095), so a crash keeps both or neither.
    fn record_fix_applied(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
        applied_at: &str,
        drops_players_start: bool,
    ) -> Result<(), FixError>;

    fn remove_applied_fix(
        &self,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<(), FixError>;

    /// Whether the installation's game is starting or running, or one of
    /// its media is open.
    fn installation_in_play(&self, installation_id: &InstallationId) -> Result<bool, FixError>;
}

/// What a fix's `manifest.json` says of its zip. Other keys belong to the
/// tool that made the fix.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixManifest {
    pub name: String,
    pub size: u64,
    /// Lower-case hex.
    pub sha256: String,
}

impl FixManifest {
    pub fn matches(&self, zip: &[u8]) -> bool {
        zip.len() as u64 == self.size && hex::encode(Sha256::digest(zip)) == self.sha256
    }
}

/// Reads a fix's `manifest.json` by the rules the index command checks it
/// with (ADR 0093).
pub fn read_fix_manifest(bytes: &[u8]) -> Result<FixManifest, String> {
    #[derive(Deserialize)]
    struct File {
        archive: Archive,
    }
    #[derive(Deserialize)]
    struct Archive {
        name: String,
        size: u64,
        sha256: String,
    }
    let Archive { name, size, sha256 } = serde_json::from_slice::<File>(bytes)
        .map_err(|error| format!("manifest.json: {error}"))?
        .archive;
    // The overlay reader refuses `%` in a path part.
    let plain =
        name.ends_with(".zip") && !name.starts_with('.') && !name.contains(['/', '\\', '\0', '%']);
    if !plain {
        return Err("manifest.json does not name a plain .zip file".to_owned());
    }
    if size == 0 || size > MAX_FIX_ZIP_BYTES {
        return Err("manifest.json gives a size the launcher does not download".to_owned());
    }
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("manifest.json gives a SHA-256 that is not 64 hex digits".to_owned());
    }
    Ok(FixManifest {
        name,
        size,
        sha256: sha256.to_ascii_lowercase(),
    })
}

/// What the Library shows of fixes for an installation. A signed-out
/// account, or one that may not read fixes, sees exactly what an account
/// with no fix to offer sees.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFixView {
    pub installation_id: InstallationId,
    /// The letter the work is offered; with `applied`, a newer letter.
    pub offer: Option<FixOffer>,
    pub applied: Option<FixOffer>,
    /// A fix was cut short and could not be finished: Play is refused and
    /// Undo is offered.
    pub unfinished: bool,
    /// False when the archive's list could not be read (the service down,
    /// its list broken). Nothing is shown for it; the screen may read again
    /// later.
    pub checked: bool,
    /// The apply or undo of this installation that runs now: `unfinished`
    /// is its own record. Set by the caller that runs the jobs.
    pub working: Option<FixAction>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FixOffer {
    /// The installed version's day, the fix's folder.
    pub day: String,
    pub letter: FixLetter,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixAction {
    Apply,
    Undo,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FixStage {
    Checking,
    Downloading,
    Applying,
    Undoing,
    Done,
    Failed,
}

/// Where an apply or an undo is. The download has no byte progress: the
/// overlays reader holds the body in memory.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameFixProgress {
    pub operation_id: String,
    pub installation_id: InstallationId,
    pub action: FixAction,
    pub stage: FixStage,
    /// `FixError::code` when the stage is `failed`.
    pub code: Option<String>,
    /// After an undo: originals put back over files that changed since the
    /// fix, and files the fix added that changed since and were left.
    pub set_back: u32,
    pub left: u32,
    /// Once done or failed: the launcher's translation or cheats that were
    /// taken out of the game around the change and could not be put back,
    /// and are off now.
    pub turned_off: Vec<LauncherChange>,
}

/// An installation a fix could be for: unpacked from a package that said
/// which release it is, with a start program and a catalog work.
struct Target {
    root: String,
    work: String,
    day: String,
    start: RelativePath,
    /// The package's, kept with the fix applied to it.
    prepared_at: String,
}

pub struct GameFixService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    store: Arc<dyn AppliedFixStore>,
    files: Arc<dyn FixFiles>,
    marks: Arc<dyn FixMarks>,
    published: Option<Arc<dyn PublishedFixes>>,
    catalog: Option<Arc<dyn CatalogReader>>,
    launcher_changes: Option<Arc<dyn LauncherFileChanges>>,
    around: Option<Arc<dyn LauncherChangesAroundFix>>,
    start_files: Option<Arc<dyn StartFiles>>,
    /// Fixes found not to fit an installation, offered no more until the
    /// launcher starts again.
    declined: Mutex<BTreeSet<(InstallationId, String, FixLetter)>>,
}

impl GameFixService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        store: Arc<dyn AppliedFixStore>,
        files: Arc<dyn FixFiles>,
        marks: Arc<dyn FixMarks>,
    ) -> Self {
        Self {
            installations,
            preparations,
            store,
            files,
            marks,
            published: None,
            catalog: None,
            launcher_changes: None,
            around: None,
            start_files: None,
            declined: Mutex::new(BTreeSet::new()),
        }
    }

    pub fn with_published(mut self, published: Arc<dyn PublishedFixes>) -> Self {
        self.published = Some(published);
        self
    }

    /// Without it, only a release whose prepared package states its day is
    /// offered a fix.
    pub fn with_catalog(mut self, catalog: Arc<dyn CatalogReader>) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// Without it, a fix is placed around the program the package names or
    /// the player chose, never a published correction's (ADR 0095).
    pub fn with_start_files(mut self, files: Arc<dyn StartFiles>) -> Self {
        self.start_files = Some(files);
        self
    }

    pub fn with_launcher_changes(mut self, changes: Arc<dyn LauncherFileChanges>) -> Self {
        self.launcher_changes = Some(changes);
        self
    }

    /// Without it, Apply and Undo are refused while translation or cheats
    /// are on.
    pub fn with_changes_around(mut self, around: Arc<dyn LauncherChangesAroundFix>) -> Self {
        self.around = Some(around);
        self
    }

    /// What the installation is offered and has. Only an installation whose
    /// release the launcher is sure of is offered a fix. A list that cannot
    /// be read is no error: the view says it was not checked.
    pub fn read(&self, installation_id: &InstallationId) -> Result<GameFixView, FixError> {
        let mut view = GameFixView {
            installation_id: installation_id.clone(),
            offer: None,
            applied: None,
            unfinished: false,
            checked: true,
            working: None,
        };
        let applied = self.store.read_applied_fix(installation_id)?;
        let (prepared, target) = match self.installed(installation_id)? {
            Some((prepared, target)) => (Some(prepared), target),
            None => (None, None),
        };
        if let Some(applied) = &applied {
            if applied.state != AppliedFixState::Applied {
                view.unfinished = true;
                return Ok(view);
            }
            // Applied to the release an update replaced: nothing to show,
            // and no offer while it stays.
            if !prepared
                .as_ref()
                .is_some_and(|prepared| applied.of_package(prepared))
            {
                return Ok(view);
            }
            view.applied = Some(FixOffer {
                day: applied.day.clone(),
                letter: applied.letter,
            });
        }
        let (Some(target), Some(published)) = (target, &self.published) else {
            return Ok(view);
        };
        let letter = match published.latest(&target.work, &target.day) {
            Ok(PublishedLetter::Letter(letter)) => letter,
            Ok(PublishedLetter::None | PublishedLetter::SignedOut | PublishedLetter::Refused) => {
                return Ok(view);
            }
            Err(_) => {
                view.checked = false;
                return Ok(view);
            }
        };
        let newer = applied
            .as_ref()
            .is_none_or(|applied| applied.day == target.day && applied.letter < letter);
        if !newer
            || self.was_declined(installation_id, &target.day, letter)
            || self.unmarked(&target.root, &target.start).is_err()
        {
            return Ok(view);
        }
        view.offer = Some(FixOffer {
            day: target.day,
            letter,
        });
        Ok(view)
    }

    /// Downloads the letter and checks its zip, writing nothing. The start
    /// program is checked for the mark first, or its original where
    /// `before`, a fix applied now, keeps it. A fix found not to fit is
    /// offered no more until the launcher starts again.
    fn download(
        &self,
        installation_id: &InstallationId,
        target: &Target,
        letter: FixLetter,
        before: Option<&AppliedFix>,
    ) -> Result<Downloaded, FixError> {
        let published = self.published.as_ref().ok_or(FixError::NotOffered)?;
        self.remember_declined(installation_id, target, letter, || {
            self.unmarked_before(target, before, &target.start)?;
            let zip = published.download(&target.work, &target.day, letter)?;
            let files = self
                .files
                .read_zip(&zip)
                .map_err(|reason| FixError::Declined(FixDecline::Zip(reason)))?;
            Ok(Downloaded { zip, files })
        })
    }

    /// Where the zip's files go, as [`Self::place_now`] works it out, a fix
    /// found not to fit remembered as by [`Self::download`].
    fn place_letter(
        &self,
        installation_id: &InstallationId,
        target: &Target,
        letter: FixLetter,
        files: &[FixFile],
        before: Option<&AppliedFix>,
    ) -> Result<FixPlacement, FixError> {
        self.remember_declined(installation_id, target, letter, || {
            self.place_now(installation_id, target, files, before)
        })
    }

    fn remember_declined<T>(
        &self,
        installation_id: &InstallationId,
        target: &Target,
        letter: FixLetter,
        step: impl FnOnce() -> Result<T, FixError>,
    ) -> Result<T, FixError> {
        let result = step();
        if let Err(FixError::Declined(_)) = &result {
            self.declined
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert((installation_id.clone(), target.day.clone(), letter));
        }
        result
    }

    /// Where the zip's files go in the game as it is, or as Undo of
    /// `before` would leave it, every file to replace checked for the mark.
    /// Runs once the launcher's translation and cheats are out of the game.
    fn place_now(
        &self,
        installation_id: &InstallationId,
        target: &Target,
        files: &[FixFile],
        before: Option<&AppliedFix>,
    ) -> Result<FixPlacement, FixError> {
        let mut installed = self
            .files
            .installed(&target.root)
            .map_err(FixError::Folder)?;
        if let Some(before) = before {
            let gone = before
                .files
                .iter()
                .filter(|file| !matches!(file.change, FixFileChange::Replaced { .. }))
                .map(|file| &file.path)
                .collect::<Vec<_>>();
            installed.retain(|entry| !gone.contains(&&entry.path));
        }
        let launchers = match &self.launcher_changes {
            Some(changes) => changes.launcher_file_changes(installation_id)?,
            None => Vec::new(),
        };
        let placement =
            place(&target.start, files, &installed, &launchers).map_err(FixError::Declined)?;
        for file in placement.replaced() {
            self.unmarked_before(target, before, &file.to)?;
        }
        Ok(placement)
    }

    /// The mark check of an installed file, or of its original where a fix
    /// applied now keeps it.
    fn unmarked_before(
        &self,
        target: &Target,
        before: Option<&AppliedFix>,
        path: &RelativePath,
    ) -> Result<(), FixError> {
        let kept = before.and_then(|before| {
            before.files.iter().find_map(|file| match &file.change {
                FixFileChange::Replaced { slot, .. } if file.path == *path => {
                    Some((before.operation_id.as_str(), *slot))
                }
                _ => None,
            })
        });
        match kept {
            Some((operation_id, slot)) => {
                let aside = self
                    .files
                    .aside_root(&target.root, operation_id)
                    .map_err(|_| FixError::Declined(FixDecline::Marked(path.clone())))?;
                let kept = RelativePath::parse(format!("old/{slot}"))
                    .map_err(|_| FixError::Declined(FixDecline::Marked(path.clone())))?;
                match self.marks.marked(&aside, &kept) {
                    Ok(false) => Ok(()),
                    Ok(true) | Err(_) => Err(FixError::Declined(FixDecline::Marked(path.clone()))),
                }
            }
            None => self.unmarked(&target.root, path),
        }
    }

    fn unmarked(&self, root: &str, path: &RelativePath) -> Result<(), FixError> {
        match self.marks.marked(root, path) {
            Ok(false) => Ok(()),
            Ok(true) | Err(_) => Err(FixError::Declined(FixDecline::Marked(path.clone()))),
        }
    }

    fn was_declined(&self, installation_id: &InstallationId, day: &str, letter: FixLetter) -> bool {
        self.declined
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains(&(installation_id.clone(), day.to_owned(), letter))
    }

    /// Takes the launcher's translation and cheats out of the game into
    /// `taken`, for [`Self::ended`] to put back whatever happens next. Any
    /// change of the launcher still recorded after that refuses the fix.
    fn take_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
        taken: &mut Option<TakenOut>,
    ) -> Result<(), FixError> {
        if let Some(around) = &self.around {
            *taken = Some(
                around
                    .take_out(installation_id, now)
                    .map_err(|error| FixError::TakeOut(error.to_string()))?,
            );
        }
        let Some(changes) = &self.launcher_changes else {
            return Ok(());
        };
        if changes.launcher_file_changes(installation_id)?.is_empty() {
            Ok(())
        } else {
            Err(FixError::LauncherChanges)
        }
    }

    /// Puts back what [`Self::take_out`] took, after the fix's result.
    fn ended<T>(
        &self,
        installation_id: &InstallationId,
        result: Result<T, FixError>,
        taken: Option<TakenOut>,
        now: &str,
    ) -> FixEnd<T> {
        let turned_off = match (taken, &self.around) {
            (Some(taken), Some(around)) => around.put_back(installation_id, &taken, now),
            _ => Vec::new(),
        };
        FixEnd { result, turned_off }
    }

    fn refuse_in_play(&self, installation_id: &InstallationId) -> Result<(), FixError> {
        if self.store.installation_in_play(installation_id)? {
            Err(FixError::InUse)
        } else {
            Ok(())
        }
    }

    /// The folder the installation is played from, for a fix applied to it.
    fn root(&self, installation_id: &InstallationId) -> Result<String, FixError> {
        self.preparations
            .read_prepared_package(installation_id)?
            .map(|prepared| prepared.destination_root)
            .ok_or_else(|| FixError::NotFound(installation_id.0.clone()))
    }

    /// The installation's prepared package, and the fix target it makes.
    /// The version day is worked out here only, by [`Self::fix_day`]: the
    /// offer, the download and the day an applied fix is recorded with all
    /// take it from here.
    fn installed(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<(PreparedPackageInstallation, Option<Target>)>, FixError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| FixError::NotFound(installation_id.0.clone()))?;
        let Some(prepared) = self.preparations.read_prepared_package(installation_id)? else {
            return Ok(None);
        };
        // The game's own program, as Play starts it with no fix: a fix is
        // placed around it, and the one Undo leaves must still be there.
        let start = effective_start(
            &installation,
            Some(&prepared),
            &FixAtStart::None,
            self.start_files.as_deref(),
        )
        .ok()
        .map(|start| start.path);
        let target = match (installation.effective_catalog_work_code(), start) {
            (Some(work), Some(start)) => self.fix_day(&prepared, work).map(|day| Target {
                root: prepared.destination_root.clone(),
                work: work.to_owned(),
                day,
                start,
                prepared_at: prepared.prepared_at.clone(),
            }),
            _ => None,
        };
        Ok(Some((prepared, target)))
    }

    /// The version day the installation's fixes are listed under (ADR 0094,
    /// The version day). The release's own day, by [`fix_version_day`],
    /// unless the package states an update day under which the index lists
    /// no fix: then the work's release day, when the index lists a fix under
    /// it and the catalog's file records prove the installed archive holds
    /// the files of the release never updated. The file records are read
    /// only then. An index that cannot be read, or that this account may not
    /// read, leaves the own day: nothing is offered under it either.
    fn fix_day(&self, prepared: &PreparedPackageInstallation, work: &str) -> Option<String> {
        // The detection's day is not sure: a rescan of the folder the work was
        // added from reads whatever archive lies there.
        let own = fix_version_day(prepared, || self.catalog_work(work))?;
        let Some(published) = self
            .published
            .as_ref()
            .filter(|_| prepared.version.is_some())
        else {
            return Some(own);
        };
        if !matches!(published.latest(work, &own), Ok(PublishedLetter::None)) {
            return Some(own);
        }
        let Some(repacked) = self
            .catalog_work(work)
            .and_then(|detail| repacked_release(prepared, &detail))
        else {
            return Some(own);
        };
        if !matches!(
            published.latest(work, &repacked.day),
            Ok(PublishedLetter::Letter(_))
        ) || !self.proven(work, &repacked)
        {
            return Some(own);
        }
        Some(repacked.day)
    }

    /// Whether the catalog's file records prove the repack, by
    /// [`same_files`]. A work, or file records, the catalog lacks or cannot
    /// read now prove nothing.
    fn proven(&self, work: &str, repacked: &RepackedRelease) -> bool {
        let Some(catalog) = &self.catalog else {
            return false;
        };
        let scan = |position: usize| catalog.read_rom_contents(work, position).ok().flatten();
        let Some(archive) = scan(repacked.archive) else {
            return false;
        };
        repacked
            .original
            .iter()
            .map(|position| scan(*position))
            .collect::<Option<Vec<_>>>()
            .is_some_and(|original| same_files(&archive, &original))
    }

    /// The catalog is a cache an import replaces: a work it lacks, or one it
    /// cannot read now, gives no day and no error.
    fn catalog_work(&self, work: &str) -> Option<CatalogWorkDetail> {
        self.catalog.as_ref()?.read(work).ok().flatten()
    }
}

/// A letter downloaded and its zip checked, nothing written yet.
struct Downloaded {
    zip: Vec<u8>,
    files: Vec<FixFile>,
}

/// Takes the folder aside of an applied fix along when Relocate points an
/// installation at the folder the player moved it to. Relocate is refused
/// while a fix is being applied or undone, so only an applied fix is met.
pub struct FixAsides {
    store: Arc<dyn AppliedFixStore>,
    files: Arc<dyn FixFiles>,
}

impl FixAsides {
    pub fn new(store: Arc<dyn AppliedFixStore>, files: Arc<dyn FixFiles>) -> Self {
        Self { store, files }
    }
}

impl InstallationFixes for FixAsides {
    fn relocated(
        &self,
        installation_id: &InstallationId,
        from_root: &str,
        to_root: &str,
    ) -> Result<(), String> {
        let Some(applied) = self
            .store
            .read_applied_fix(installation_id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(());
        };
        let here = |root: &str| {
            self.files
                .aside_present(root, installation_id, &applied.operation_id)
        };
        if here(to_root)? || !here(from_root)? {
            return Ok(());
        }
        self.files
            .carry_aside(from_root, to_root, &applied.operation_id)
    }

    fn written(
        &self,
        prepared: &PreparedPackageInstallation,
    ) -> Result<Vec<AppliedFixFile>, String> {
        Ok(
            match self
                .store
                .read_applied_fix(&prepared.installation_id)
                .map_err(|error| error.to_string())?
            {
                Some(applied)
                    if applied.state == AppliedFixState::Applied
                        && applied.of_package(prepared) =>
                {
                    applied.files
                }
                _ => Vec::new(),
            },
        )
    }

    fn repaired(&self, installation_id: &InstallationId, root: &str) -> Result<(), String> {
        let Some(applied) = self
            .store
            .read_applied_fix(installation_id)
            .map_err(|error| error.to_string())?
        else {
            return Ok(());
        };
        self.store
            .remove_applied_fix(installation_id, &applied.operation_id)
            .map_err(|error| error.to_string())?;
        let _ = self.files.delete_aside(root, &applied.operation_id);
        Ok(())
    }

    fn uninstalled(&self, installation_id: &InstallationId, root: &str) {
        if let Ok(Some(applied)) = self.store.read_applied_fix(installation_id) {
            let _ = self.files.delete_aside(root, &applied.operation_id);
        }
    }
}

/// Where each file of a fix's zip goes (ADR 0094). The candidates for the
/// zip's top are the root and each folder on the way down to the start
/// program's folder. A zip file matches at a candidate when that path names
/// an installed file, each part compared without case and fitting exactly
/// one installed name. The candidate where most files match wins; the start
/// program's folder wins a tie it is in, and a tie without it is declined.
/// A zip that matches nothing goes to the start program's folder when all
/// its files are at its top, and is declined otherwise.
pub fn place(
    start: &RelativePath,
    zip: &[FixFile],
    installed: &[InstalledEntry],
    launchers: &[GameFileChange],
) -> Result<FixPlacement, FixDecline> {
    let tree = Tree::new(installed);
    let bases = bases(start, &tree)?;
    let scores = bases
        .iter()
        .map(|base| {
            zip.iter()
                .filter(|file| {
                    matches!(
                        tree.find(base, file.path.as_str()),
                        Found::Entry(entry) if entry.kind == InstalledEntryKind::File
                    )
                })
                .count()
        })
        .collect::<Vec<_>>();
    let best = scores.iter().copied().max().unwrap_or(0);
    let start_folder = bases.len() - 1;
    let chosen = if best == 0 {
        if zip.iter().any(|file| file.path.as_str().contains('/')) {
            return Err(FixDecline::NoMatch);
        }
        start_folder
    } else {
        let winners = (0..bases.len())
            .filter(|index| scores[*index] == best)
            .collect::<Vec<_>>();
        match winners.as_slice() {
            _ if winners.contains(&start_folder) => start_folder,
            [only] => *only,
            _ => return Err(FixDecline::Ambiguous),
        }
    };
    let base = &bases[chosen];
    let files = zip
        .iter()
        .map(|file| place_file(&tree, base, file, launchers))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(FixPlacement {
        base: (!base.is_empty())
            .then(|| RelativePath::parse(base.clone()))
            .transpose()
            .map_err(|_| FixDecline::StartMissing)?,
        files,
    })
}

/// The installed spelling of the root (`""`) and of each folder on the way
/// to the start program's folder, which must be installed as they are named.
fn bases(start: &RelativePath, tree: &Tree<'_>) -> Result<Vec<String>, FixDecline> {
    let parts = start.as_str().split('/').collect::<Vec<_>>();
    let mut bases = vec![String::new()];
    for (index, part) in parts.iter().enumerate() {
        let path = joined(bases.last().map_or("", String::as_str), part);
        let expected = if index + 1 == parts.len() {
            InstalledEntryKind::File
        } else {
            InstalledEntryKind::Folder
        };
        if tree.exact(&path).map(|entry| entry.kind) != Some(expected) {
            return Err(FixDecline::StartMissing);
        }
        if expected == InstalledEntryKind::Folder {
            bases.push(path);
        }
    }
    Ok(bases)
}

fn place_file(
    tree: &Tree<'_>,
    base: &str,
    file: &FixFile,
    launchers: &[GameFileChange],
) -> Result<PlacedFile, FixDecline> {
    let (to, replaces) = match tree.find(base, file.path.as_str()) {
        Found::Entry(entry) if entry.kind == InstalledEntryKind::File => {
            (entry.path.as_str().to_owned(), true)
        }
        Found::Entry(entry) => return Err(FixDecline::NotAFile(entry.path.clone())),
        Found::Blocked(entry) => return Err(FixDecline::InTheWay(entry.path.clone())),
        Found::Clash(path) => return Err(FixDecline::CaseClash(path)),
        Found::Absent { at, rest } => (joined(&at, &rest), false),
    };
    if launchers.iter().any(|change| launchers_own(change, &to))
        || to.split('/').any(|part| {
            LAUNCHER_FOLDERS
                .iter()
                .any(|folder| part.eq_ignore_ascii_case(folder))
        })
    {
        return Err(FixDecline::LaunchersOwn(to));
    }
    Ok(PlacedFile {
        from: file.path.clone(),
        to: RelativePath::parse(to).map_err(|_| FixDecline::StartMissing)?,
        replaces,
    })
}

/// Whether `path` is a file the launcher added, or lies in a folder it
/// added or at a path whose game file it moved away.
fn launchers_own(change: &GameFileChange, path: &str) -> bool {
    let path = path.to_lowercase();
    let within = |folder: &RelativePath| {
        let folder = folder.as_str().to_lowercase();
        path == folder || path.starts_with(&format!("{folder}/"))
    };
    match &change.kind {
        GameFileChangeKind::Added => within(&change.path),
        GameFileChangeKind::Moved { to } => within(&change.path) || within(to),
        GameFileChangeKind::Unpacked { .. } => path == change.path.as_str().to_lowercase(),
        GameFileChangeKind::Changed { .. } | GameFileChangeKind::Patched { .. } => false,
    }
}

fn joined(folder: &str, rest: &str) -> String {
    if folder.is_empty() {
        rest.to_owned()
    } else {
        format!("{folder}/{rest}")
    }
}

/// The installed entries by folder and lower-case name.
struct Tree<'a> {
    by_path: HashMap<&'a str, &'a InstalledEntry>,
    children: HashMap<&'a str, HashMap<String, Vec<&'a InstalledEntry>>>,
}

enum Found<'a> {
    /// The whole path is installed, as this entry.
    Entry(&'a InstalledEntry),
    /// Installed up to the folder `at` (`""` for the root); `rest` is not.
    Absent { at: String, rest: String },
    /// A part on the way is installed as a file or a link.
    Blocked(&'a InstalledEntry),
    /// A part fits more than one installed name.
    Clash(String),
}

impl<'a> Tree<'a> {
    fn new(installed: &'a [InstalledEntry]) -> Self {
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

    fn exact(&self, path: &str) -> Option<&'a InstalledEntry> {
        self.by_path.get(path).copied()
    }

    /// Follows `path` from the installed folder `base`, part by part.
    fn find(&self, base: &str, path: &str) -> Found<'a> {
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
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use dla_domain::{
        CatalogDescriptions, CatalogRom, CatalogRomContents, CatalogRomEntry, CatalogWork,
        installation::{
            InferenceConfidence, Installation, InstallationDetection, InstallationOverrides,
            InstallationPlatform, InstallationStatus, LaunchActionKind, ManualCatalogIdentity,
        },
        package::{
            ArchiveRetentionPolicy, GameVersion, PackageLaunchCandidate, PackageSourceSet,
            PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
        },
        scanner::ScanEntryId,
    };

    use super::*;
    use crate::catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery,
    };

    const DAY: &str = "2024-05-01";
    /// When the package RJ01 plays from was prepared.
    const PREPARED_AT: &str = "2026-12-10T00:00:00.5Z";
    /// The SHA-256 of the archive the work was unpacked from.
    const ARCHIVE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).unwrap()
    }

    fn zip(paths: &[&str]) -> Vec<FixFile> {
        paths
            .iter()
            .map(|value| FixFile {
                path: path(value),
                bytes: 1,
            })
            .collect()
    }

    /// An installation's entries: each path a file, its folders implied; a
    /// path ending in `/` an empty folder, one ending in `@` a link.
    fn installed(paths: &[&str]) -> Vec<InstalledEntry> {
        let mut entries: Vec<InstalledEntry> = Vec::new();
        let mut add = |value: &str, kind| {
            if !entries.iter().any(|entry| entry.path.as_str() == value) {
                entries.push(InstalledEntry {
                    path: path(value),
                    kind,
                });
            }
        };
        for value in paths {
            let (value, kind) = if let Some(folder) = value.strip_suffix('/') {
                (folder, InstalledEntryKind::Folder)
            } else if let Some(link) = value.strip_suffix('@') {
                (link, InstalledEntryKind::Other)
            } else {
                (*value, InstalledEntryKind::File)
            };
            let parts = value.split('/').collect::<Vec<_>>();
            for end in 1..parts.len() {
                add(&parts[..end].join("/"), InstalledEntryKind::Folder);
            }
            add(value, kind);
        }
        entries
    }

    fn placed(placement: &FixPlacement) -> Vec<(&str, &str, bool)> {
        placement
            .files
            .iter()
            .map(|file| (file.from.as_str(), file.to.as_str(), file.replaces))
            .collect()
    }

    fn base(placement: &FixPlacement) -> Option<&str> {
        placement.base.as_ref().map(RelativePath::as_str)
    }

    fn added(value: &str) -> GameFileChange {
        GameFileChange {
            path: path(value),
            kind: GameFileChangeKind::Added,
        }
    }

    #[test]
    fn the_zip_goes_to_the_folder_where_most_of_its_files_are_installed() {
        let game = installed(&[
            "Game/Game.exe",
            "Game/data/a.pak",
            "Game/readme.txt",
            "notes.txt",
        ]);
        let placement = place(
            &path("Game/Game.exe"),
            &zip(&["Game.exe", "data/a.pak", "data/new.pak"]),
            &game,
            &[],
        )
        .unwrap();
        assert_eq!(base(&placement), Some("Game"));
        assert_eq!(
            placed(&placement),
            [
                ("Game.exe", "Game/Game.exe", true),
                ("data/a.pak", "Game/data/a.pak", true),
                ("data/new.pak", "Game/data/new.pak", false),
            ]
        );

        let wrapped = place(
            &path("Game/Game.exe"),
            &zip(&["Game/Game.exe", "Game/data/a.pak"]),
            &game,
            &[],
        )
        .unwrap();
        assert_eq!(base(&wrapped), None);
        assert_eq!(wrapped.replaced().count(), 2);
    }

    #[test]
    fn the_start_folder_wins_a_tie_and_a_tie_without_it_is_declined() {
        let game = installed(&["readme.txt", "Game/readme.txt", "Game/Game.exe"]);
        let placement = place(&path("Game/Game.exe"), &zip(&["readme.txt"]), &game, &[]).unwrap();
        assert_eq!(base(&placement), Some("Game"));

        let deeper = installed(&["x.dat", "A/x.dat", "A/B/Game.exe"]);
        assert_eq!(
            place(&path("A/B/Game.exe"), &zip(&["x.dat"]), &deeper, &[]),
            Err(FixDecline::Ambiguous)
        );
        let unique = installed(&["x.dat", "A/x.dat", "A/y.dat", "A/B/Game.exe"]);
        let placement = place(
            &path("A/B/Game.exe"),
            &zip(&["x.dat", "y.dat"]),
            &unique,
            &[],
        )
        .unwrap();
        assert_eq!(base(&placement), Some("A"));
    }

    #[test]
    fn a_zip_that_matches_nothing_goes_to_the_start_folder_only_when_flat() {
        let game = installed(&["Game/Game.exe"]);
        let placement = place(&path("Game/Game.exe"), &zip(&["d3dx9_43.dll"]), &game, &[]).unwrap();
        assert_eq!(
            placed(&placement),
            [("d3dx9_43.dll", "Game/d3dx9_43.dll", false)]
        );
        assert_eq!(
            place(
                &path("Game/Game.exe"),
                &zip(&["Other/Game.exe"]),
                &game,
                &[]
            ),
            Err(FixDecline::NoMatch)
        );
    }

    #[test]
    fn names_match_without_case_and_keep_the_installed_spelling() {
        let game = installed(&["GAME.EXE", "Data/Map01.PAK"]);
        let placement = place(
            &path("GAME.EXE"),
            &zip(&["game.exe", "data/map01.pak", "DATA/Fonts/new.ttf"]),
            &game,
            &[],
        )
        .unwrap();
        assert_eq!(
            placed(&placement),
            [
                ("game.exe", "GAME.EXE", true),
                ("data/map01.pak", "Data/Map01.PAK", true),
                ("DATA/Fonts/new.ttf", "Data/Fonts/new.ttf", false),
            ]
        );
    }

    #[test]
    fn a_path_that_fits_two_installed_names_is_declined() {
        let game = installed(&["Game.exe", "Data/a.pak", "data/a.pak"]);
        assert_eq!(
            place(
                &path("Game.exe"),
                &zip(&["Game.exe", "DATA/a.pak"]),
                &game,
                &[]
            ),
            Err(FixDecline::CaseClash("DATA".to_owned()))
        );
    }

    #[test]
    fn a_folder_or_link_in_place_of_a_file_is_declined() {
        let game = installed(&["Game.exe", "movie/", "save@", "data"]);
        assert_eq!(
            place(&path("Game.exe"), &zip(&["Game.exe", "movie"]), &game, &[]),
            Err(FixDecline::NotAFile(path("movie")))
        );
        assert_eq!(
            place(&path("Game.exe"), &zip(&["Game.exe", "save"]), &game, &[]),
            Err(FixDecline::NotAFile(path("save")))
        );
        assert_eq!(
            place(
                &path("Game.exe"),
                &zip(&["Game.exe", "data/x.pak"]),
                &game,
                &[]
            ),
            Err(FixDecline::InTheWay(path("data")))
        );
        assert_eq!(
            place(
                &path("Game.exe"),
                &zip(&["Game.exe", "save/x.rvdata2"]),
                &game,
                &[]
            ),
            Err(FixDecline::InTheWay(path("save")))
        );
    }

    #[test]
    fn files_the_launcher_added_unpacked_or_moved_away_are_declined() {
        let game = installed(&[
            "Game.exe",
            "www/dla-translation/texts.json",
            "www/js/plugins.js",
        ]);
        let start = path("Game.exe");
        assert_eq!(
            place(
                &start,
                &zip(&["Game.exe", "www/DLA-Translation/texts.json"]),
                &game,
                &[added("www/dla-translation")]
            ),
            Err(FixDecline::LaunchersOwn(
                "www/dla-translation/texts.json".to_owned()
            ))
        );
        // The launcher's own folders, also while translation and cheats are
        // taken out for the fix.
        assert_eq!(
            place(
                &start,
                &zip(&["Game.exe", "Dla-Cheats/state.json"]),
                &game,
                &[]
            ),
            Err(FixDecline::LaunchersOwn("Dla-Cheats/state.json".to_owned()))
        );
        let moved = GameFileChange {
            path: path("Data.wolf"),
            kind: GameFileChangeKind::Moved {
                to: path("Data.wolf.original"),
            },
        };
        assert_eq!(
            place(&start, &zip(&["Game.exe", "Data.wolf"]), &game, &[moved]),
            Err(FixDecline::LaunchersOwn("Data.wolf".to_owned()))
        );
        let changed = GameFileChange {
            path: path("www/js/plugins.js"),
            kind: GameFileChangeKind::Changed {
                original: Vec::new(),
                written_sha256: String::new(),
                written_bytes: 0,
            },
        };
        assert!(
            place(
                &start,
                &zip(&["Game.exe", "www/js/plugins.js"]),
                &game,
                &[changed]
            )
            .is_ok()
        );
    }

    #[test]
    fn a_start_program_that_is_not_installed_is_declined() {
        for game in [
            installed(&["Other.exe"]),
            installed(&["Game/"]),
            installed(&["Game@"]),
        ] {
            assert_eq!(
                place(&path("Game/Game.exe"), &zip(&["Game.exe"]), &game, &[]),
                Err(FixDecline::StartMissing)
            );
        }
    }

    #[test]
    fn a_manifest_names_a_plain_zip_its_size_and_its_hash() {
        let digest = "AB".repeat(32);
        let manifest = |name: &str, size: &str, sha256: &str| {
            format!(
                r#"{{"archive": {{"name": "{name}", "size": {size}, "sha256": "{sha256}"}}, "tool": 3}}"#
            )
        };
        let read =
            read_fix_manifest(manifest("RJ1-0badc0de-D.zip", "12", &digest).as_bytes()).unwrap();
        assert_eq!(
            read,
            FixManifest {
                name: "RJ1-0badc0de-D.zip".to_owned(),
                size: 12,
                sha256: "ab".repeat(32),
            }
        );
        let refused = [
            manifest("../RJ1-D.zip", "12", &digest),
            manifest("RJ1-D.rar", "12", &digest),
            manifest(".RJ1-D.zip", "12", &digest),
            manifest("RJ1%41-D.zip", "12", &digest),
            manifest("RJ1\\\\D.zip", "12", &digest),
            manifest("RJ1-D.zip", "0", &digest),
            manifest("RJ1-D.zip", &(MAX_FIX_ZIP_BYTES + 1).to_string(), &digest),
            manifest("RJ1-D.zip", "12.0", &digest),
            manifest("RJ1-D.zip", "\"12\"", &digest),
            manifest("RJ1-D.zip", "true", &digest),
            manifest("RJ1-D.zip", "12", "AB"),
            manifest("RJ1-D.zip", "12", &"G".repeat(64)),
            "{".to_owned(),
            "[]".to_owned(),
            r#"{"archive": {"name": "RJ1-D.zip", "size": 12}}"#.to_owned(),
            format!("\u{feff}{}", manifest("RJ1-D.zip", "12", &digest)),
        ];
        for text in refused {
            assert!(read_fix_manifest(text.as_bytes()).is_err(), "{text}");
        }

        let zip = b"zip bytes".to_vec();
        let listed = FixManifest {
            name: "a.zip".to_owned(),
            size: zip.len() as u64,
            sha256: hex::encode(Sha256::digest(&zip)),
        };
        assert!(listed.matches(&zip));
        assert!(!listed.matches(b"zip bytez"));
        assert!(!listed.matches(b"zip bytes!"));
    }

    struct Installations(Installation);

    impl InstallationStore for Installations {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn create_or_refresh(
            &self,
            _installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }
        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(Some(self.0.clone()).filter(|installation| installation.id == *installation_id))
        }
        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            unreachable!()
        }
        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            _detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            _overrides: &InstallationOverrides,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    struct Prepared(Option<PreparedPackageInstallation>);

    impl PackagePreparationStore for Prepared {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(self.0.clone())
        }
        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    /// The archive's fixes of RJ01, all of them in the folders of `days`.
    struct Published {
        /// `None` when the list cannot be read.
        latest: Option<PublishedLetter>,
        days: Vec<&'static str>,
        download: Result<Vec<u8>, String>,
        downloads: AtomicUsize,
        asked: Mutex<Vec<String>>,
    }

    impl Published {
        fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    impl PublishedFixes for Published {
        fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError> {
            assert_eq!(work, "RJ01");
            self.asked.lock().unwrap().push(day.to_owned());
            let latest = self
                .latest
                .ok_or_else(|| FixError::Unavailable("the service is down".to_owned()))?;
            Ok(if self.days.contains(&day) {
                latest
            } else {
                PublishedLetter::None
            })
        }
        fn download(&self, work: &str, day: &str, letter: FixLetter) -> Result<Vec<u8>, FixError> {
            assert_eq!(work, "RJ01");
            if !self.days.contains(&day) {
                return Err(FixError::NotListed);
            }
            assert_eq!(Some(PublishedLetter::Letter(letter)), self.latest);
            self.downloads.fetch_add(1, Ordering::SeqCst);
            self.download.clone().map_err(FixError::Unavailable)
        }
    }

    struct Files {
        zip: Vec<FixFile>,
        installed: Vec<InstalledEntry>,
    }

    impl FixFiles for Files {
        fn read_zip(&self, zip: &[u8]) -> Result<Vec<FixFile>, String> {
            match zip {
                b"good zip" => Ok(self.zip.clone()),
                _ => Err("a link".to_owned()),
            }
        }
        fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
            assert_eq!(root, "/library/RJ01");
            Ok(self.installed.clone())
        }
        fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String> {
            assert_eq!(root, "/library/RJ01");
            Ok(format!("/library/.dla-fix-{operation_id}"))
        }
        fn stage(
            &self,
            _root: &str,
            _installation_id: &InstallationId,
            _operation_id: &str,
            _zip: &[u8],
            _files: &[PlacedFile],
        ) -> Result<Vec<FileHash>, String> {
            unreachable!("nothing is written in these tests")
        }
        fn hash(
            &self,
            _root: &str,
            _operation_id: &str,
            _place: &FixPlace,
        ) -> Result<Option<FileHash>, String> {
            unreachable!("nothing is written in these tests")
        }
        fn move_file(
            &self,
            _root: &str,
            _operation_id: &str,
            _from: &FixPlace,
            _to: &FixPlace,
        ) -> Result<(), String> {
            unreachable!("nothing is written in these tests")
        }
        fn make_folder(&self, _root: &str, _path: &RelativePath) -> Result<(), String> {
            unreachable!("nothing is written in these tests")
        }
        fn remove_empty_folder(&self, _root: &str, _path: &RelativePath) -> Result<bool, String> {
            unreachable!("nothing is written in these tests")
        }
        fn aside_present(
            &self,
            _root: &str,
            _installation_id: &InstallationId,
            _operation_id: &str,
        ) -> Result<bool, String> {
            unreachable!("nothing is written in these tests")
        }
        fn delete_aside(&self, _root: &str, _operation_id: &str) -> Result<(), String> {
            unreachable!("nothing is written in these tests")
        }
        fn carry_aside(
            &self,
            _from_root: &str,
            _to_root: &str,
            _operation_id: &str,
        ) -> Result<(), String> {
            unreachable!("nothing is written in these tests")
        }
        fn remove_orphan_asides(
            &self,
            _roots: &[String],
            _keep: &BTreeSet<String>,
        ) -> Result<u64, String> {
            unreachable!("nothing is written in these tests")
        }
    }

    /// The record of the fix applied, and whether the game is in play.
    #[derive(Default)]
    struct Store {
        applied: Option<AppliedFix>,
        in_play: AtomicBool,
    }

    impl AppliedFixStore for Store {
        fn read_applied_fix(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<AppliedFix>, FixError> {
            assert_eq!(*installation_id, id());
            Ok(self.applied.clone())
        }
        fn list_applied_fixes(&self) -> Result<Vec<AppliedFix>, FixError> {
            unreachable!()
        }
        fn begin_applied_fix(&self, _fix: &AppliedFix) -> Result<(), FixError> {
            unreachable!("nothing is written in these tests")
        }
        fn set_applied_fix_state(
            &self,
            _installation_id: &InstallationId,
            _operation_id: &str,
            _state: AppliedFixState,
            _applied_at: Option<&str>,
        ) -> Result<(), FixError> {
            unreachable!("nothing is written in these tests")
        }
        fn record_fix_applied(
            &self,
            _installation_id: &InstallationId,
            _operation_id: &str,
            _applied_at: &str,
            _drops_players_start: bool,
        ) -> Result<(), FixError> {
            unreachable!("nothing is written in these tests")
        }
        fn remove_applied_fix(
            &self,
            _installation_id: &InstallationId,
            _operation_id: &str,
        ) -> Result<(), FixError> {
            unreachable!("nothing is written in these tests")
        }
        fn installation_in_play(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<bool, FixError> {
            Ok(self.in_play.load(Ordering::SeqCst))
        }
    }

    impl GameFixService {
        /// Downloads and places a letter, writing nothing.
        fn check(
            &self,
            installation_id: &InstallationId,
            letter: FixLetter,
        ) -> Result<FixPlacement, FixError> {
            let Some((_, Some(target))) = self.installed(installation_id)? else {
                return Err(FixError::NotOffered);
            };
            let before = self.store.read_applied_fix(installation_id)?;
            let downloaded = self.download(installation_id, &target, letter, before.as_ref())?;
            self.place_letter(
                installation_id,
                &target,
                letter,
                &downloaded.files,
                before.as_ref(),
            )
        }
    }

    /// The installed files that carry the mark, and those that cannot be read.
    struct Marks {
        marked: Vec<&'static str>,
        unreadable: Vec<&'static str>,
    }

    impl FixMarks for Marks {
        fn marked(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
            let kept = path.as_str().starts_with("old/");
            assert_eq!(
                root,
                if kept {
                    "/library/.dla-fix-00000000-0000-4000-8000-000000000001"
                } else {
                    "/library/RJ01"
                }
            );
            if self.unreadable.contains(&path.as_str()) {
                return Err("cannot be read".to_owned());
            }
            Ok(self.marked.contains(&path.as_str()))
        }
    }

    fn d() -> FixLetter {
        FixLetter::parse("D").unwrap()
    }

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn installation() -> Installation {
        Installation {
            id: id(),
            scan_root_id: None,
            root_path: "/works/RJ01".to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: InstallationStatus::Ready,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides {
                catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                    work_code: "RJ01".to_owned(),
                }),
                ..InstallationOverrides::default()
            },
            discovered_at: "2026-12-10T00:00:00Z".to_owned(),
            updated_at: "2026-12-10T00:00:00Z".to_owned(),
        }
    }

    fn prepared(day: Option<&str>) -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: id(),
            destination_root: "/library/RJ01".to_owned(),
            content_root: None,
            preferred_action: Some(PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: path("Game/Game.exe"),
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: InferenceConfidence::High,
                reason_codes: Vec::new(),
                expected_sha256: None,
            }),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![SourceArtifact {
                    scan_entry_id: ScanEntryId("entry-1".to_owned()),
                    kind: SourceArtifactKind::Archive,
                    relative_path: path("RJ01.zip"),
                    size_bytes: Some(10),
                    sha256: Some(ARCHIVE.to_owned()),
                }],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 2,
            installed_bytes: 2,
            prepared_at: PREPARED_AT.to_owned(),
            version: day.map(|day| GameVersion {
                day: day.to_owned(),
                version: None,
            }),
            inner_unpack: None,
        }
    }

    fn release(sha256: &str, update_date: &str) -> CatalogRom {
        CatalogRom {
            name: "RJ01.zip".to_owned(),
            size: "10".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha256.to_owned(),
            file_count: None,
            update_date: update_date.to_owned(),
            version: String::new(),
        }
    }

    /// RJ01 as the catalog lists it: out on `release_date`, with `roms`.
    fn listed(release_date: &str, roms: Vec<CatalogRom>) -> CatalogWorkDetail {
        CatalogWorkDetail {
            work: CatalogWork {
                code: "RJ01".to_owned(),
                source_code: "RJ01".to_owned(),
                title: String::new(),
                title_english: String::new(),
                added_date: release_date.to_owned(),
                release_date: release_date.to_owned(),
                updated_date: String::new(),
                age_rating: String::new(),
                release_type: String::new(),
                main_image_urls: Vec::new(),
                thumbnail_urls: Vec::new(),
                circles: Vec::new(),
                categories: Vec::new(),
                tags: Vec::new(),
                synthetic: true,
                latest_update: None,
            },
            sample_image_urls: Vec::new(),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: Vec::new(),
            roms,
            related_works: Vec::new(),
            rating: None,
            descriptions: CatalogDescriptions::default(),
        }
    }

    /// The day of the archive the game was repacked into.
    const REPACKED: &str = "2025-10-31";
    /// The SHA-256 of the archive RJ01 first came out in.
    const ORIGINAL: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    fn scan(entries: Vec<CatalogRomEntry>) -> CatalogRomContents {
        CatalogRomContents {
            status: "complete".to_owned(),
            archive_format: "zip".to_owned(),
            entry_count: Some(entries.len() as u64),
            total_uncompressed_size: None,
            truncated: false,
            entries,
        }
    }

    /// The files of RJ01 below the folder `top`, as the catalog records them.
    fn game_files(top: &str) -> Vec<CatalogRomEntry> {
        [
            ("Game/Game.exe", 100, 'a'),
            ("Game/data/resources.pak", 2000, 'b'),
        ]
        .into_iter()
        .map(|(file, size, hash)| CatalogRomEntry {
            entry_index: 0,
            path: format!("{top}/{file}"),
            extension: String::new(),
            is_directory: false,
            size: Some(size.to_string()),
            crc32: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: hash.to_string().repeat(64),
            hash_status: "complete".to_owned(),
        })
        .collect()
    }

    /// RJ01 out on `DAY` in the archive `ORIGINAL`, then the same game
    /// repacked into the archive it was unpacked from, dated `REPACKED`,
    /// whose files are the original's after `change`.
    fn repacked(setup: &mut Setup, change: impl FnOnce(&mut CatalogRomContents)) {
        setup.prepared = Some(prepared(Some(REPACKED)));
        setup.catalog = Ok(Some(listed(
            DAY,
            vec![release(ORIGINAL, ""), release(ARCHIVE, REPACKED)],
        )));
        let mut archive = scan(game_files("RJ01 2025-10-31"));
        change(&mut archive);
        setup.contents = vec![(0, scan(game_files("RJ01"))), (1, archive)];
    }

    /// The catalog as an import left it: `Ok(None)` when it lacks RJ01,
    /// `Err` when it cannot be read; the file records of its releases by
    /// position.
    struct Catalog {
        work: Result<Option<CatalogWorkDetail>, String>,
        reads: AtomicUsize,
        contents: Vec<(usize, CatalogRomContents)>,
        contents_reads: AtomicUsize,
    }

    impl CatalogReader for Catalog {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unreachable!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unreachable!()
        }
        fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
            assert_eq!(code, "RJ01");
            self.reads.fetch_add(1, Ordering::SeqCst);
            self.work.clone().map_err(CatalogError::Persistence)
        }
        fn read_rom_contents(
            &self,
            code: &str,
            position: usize,
        ) -> Result<Option<CatalogRomContents>, CatalogError> {
            assert_eq!(code, "RJ01");
            self.contents_reads.fetch_add(1, Ordering::SeqCst);
            Ok(self
                .contents
                .iter()
                .find(|(at, _)| *at == position)
                .map(|(_, contents)| contents.clone()))
        }
    }

    struct Setup {
        prepared: Option<PreparedPackageInstallation>,
        catalog: Result<Option<CatalogWorkDetail>, String>,
        contents: Vec<(usize, CatalogRomContents)>,
        latest: Option<PublishedLetter>,
        days: Vec<&'static str>,
        download: Result<Vec<u8>, String>,
        marks: Marks,
        changes: Vec<GameFileChange>,
        applied: Option<AppliedFix>,
        installed: Vec<InstalledEntry>,
        zip: Vec<FixFile>,
        in_play: bool,
    }

    impl Default for Setup {
        fn default() -> Self {
            Self {
                prepared: Some(prepared(Some(DAY))),
                // Out on `DAY` with the archive it was unpacked from as its
                // only release, never updated.
                catalog: Ok(Some(listed(DAY, vec![release(ARCHIVE, "")]))),
                contents: Vec::new(),
                latest: Some(PublishedLetter::Letter(d())),
                days: vec![DAY],
                download: Ok(b"good zip".to_vec()),
                marks: Marks {
                    marked: Vec::new(),
                    unreadable: Vec::new(),
                },
                changes: Vec::new(),
                applied: None,
                installed: installed(&["Game/Game.exe", "Game/data/resources.pak"]),
                zip: zip(&["Game.exe", "data/resources.pak", "data/new.pak"]),
                in_play: false,
            }
        }
    }

    struct Changes(Vec<GameFileChange>);

    impl LauncherFileChanges for Changes {
        fn launcher_file_changes(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<GameFileChange>, LibraryMaintenanceError> {
            Ok(self.0.clone())
        }
    }

    fn service(setup: Setup) -> (GameFixService, Arc<Published>) {
        let (service, published, _) = service_and_catalog(setup);
        (service, published)
    }

    fn service_and_catalog(setup: Setup) -> (GameFixService, Arc<Published>, Arc<Catalog>) {
        let published = Arc::new(Published {
            latest: setup.latest,
            days: setup.days,
            download: setup.download,
            downloads: AtomicUsize::new(0),
            asked: Mutex::new(Vec::new()),
        });
        let catalog = Arc::new(Catalog {
            work: setup.catalog,
            reads: AtomicUsize::new(0),
            contents: setup.contents,
            contents_reads: AtomicUsize::new(0),
        });
        let service = GameFixService::new(
            Arc::new(Installations(installation())),
            Arc::new(Prepared(setup.prepared)),
            Arc::new(Store {
                applied: setup.applied,
                in_play: AtomicBool::new(setup.in_play),
            }),
            Arc::new(Files {
                zip: setup.zip,
                installed: setup.installed,
            }),
            Arc::new(setup.marks),
        )
        .with_published(published.clone())
        .with_catalog(catalog.clone())
        .with_launcher_changes(Arc::new(Changes(setup.changes)));
        (service, published, catalog)
    }

    fn offer(service: &GameFixService) -> Option<(String, char)> {
        service
            .read(&id())
            .unwrap()
            .offer
            .map(|offer| (offer.day, offer.letter.as_char()))
    }

    #[test]
    fn offers_the_highest_letter_of_the_installed_version_day() {
        let (service, published) = service(Setup::default());
        assert_eq!(offer(&service), Some((DAY.to_owned(), 'D')));
        assert_eq!(published.downloads.load(Ordering::SeqCst), 0);

        let (service, _) = service_with(|setup| setup.latest = Some(PublishedLetter::None));
        assert_eq!(offer(&service), None);
    }

    fn service_with(change: impl FnOnce(&mut Setup)) -> (GameFixService, Arc<Published>) {
        let mut setup = Setup::default();
        change(&mut setup);
        service(setup)
    }

    #[test]
    fn a_work_not_unpacked_from_a_package_or_without_a_start_program_gets_no_fix() {
        // A folder added as it is has no prepared package.
        for prepared in [None, Some(prepared(Some("2024-5-01")))] {
            let (service, _, catalog) =
                service_and_catalog(with(|setup| setup.prepared = prepared));
            assert_eq!(offer(&service), None);
            assert!(matches!(
                service.check(&id(), d()),
                Err(FixError::NotOffered)
            ));
            assert_eq!(catalog.reads.load(Ordering::SeqCst), 0);
        }
        let mut without_start = prepared(Some(DAY));
        without_start.preferred_action = None;
        let (service, _) = service_with(|setup| setup.prepared = Some(without_start));
        assert_eq!(offer(&service), None);
    }

    fn with(change: impl FnOnce(&mut Setup)) -> Setup {
        let mut setup = Setup::default();
        change(&mut setup);
        setup
    }

    #[test]
    fn a_release_never_updated_is_offered_the_fix_of_the_day_the_work_came_out() {
        let (service, published, catalog) =
            service_and_catalog(with(|setup| setup.prepared = Some(prepared(None))));
        assert_eq!(offer(&service), Some((DAY.to_owned(), 'D')));
        assert_eq!(published.asked(), [DAY]);
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 1);
        // The download asks for the same day.
        assert!(service.check(&id(), d()).is_ok());
        assert_eq!(published.downloads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn an_updated_release_keeps_its_update_day_and_a_fix_of_the_release_day_is_not_offered() {
        let (service, published, catalog) = service_and_catalog(with(|setup| {
            setup.prepared = Some(prepared(Some("2025-10-31")));
            setup.catalog = Ok(Some(listed(DAY, vec![release(ARCHIVE, "2025-10-31")])));
        }));
        assert_eq!(offer(&service), None);
        assert_eq!(published.asked(), ["2025-10-31", "2025-10-31"]);
        // Read for a release never updated, and the work has none.
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 1);
        assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 0);

        // Unpacked before the package kept the update day: the release is
        // an updated one, so it is not the release of the work's day.
        let (service, published) = service_with(|setup| {
            setup.prepared = Some(prepared(None));
            setup.catalog = Ok(Some(listed(DAY, vec![release(ARCHIVE, "2025-10-31")])));
        });
        assert_eq!(offer(&service), None);
        assert!(published.asked().is_empty());
    }

    #[test]
    fn an_archive_the_catalog_does_not_list_or_a_work_without_a_release_day_gets_no_fix() {
        let other = "ee".repeat(32);
        for catalog in [
            // The catalog lists one release, but it is another archive: the
            // stand-in an install takes for such a work is not sure here.
            Ok(Some(listed(DAY, vec![release(&other, "")]))),
            Ok(Some(listed("", vec![release(ARCHIVE, "")]))),
            Ok(Some(listed("2024-05", vec![release(ARCHIVE, "")]))),
        ] {
            let (service, published) = service_with(|setup| {
                setup.prepared = Some(prepared(None));
                setup.catalog = catalog;
            });
            assert_eq!(offer(&service), None);
            assert!(published.asked().is_empty());
            assert!(matches!(
                service.check(&id(), d()),
                Err(FixError::NotOffered)
            ));
        }
        // The scan took no SHA-256 of the archive.
        let mut unhashed = prepared(None);
        unhashed.source_set.volumes[0].sha256 = None;
        let (service, _, catalog) =
            service_and_catalog(with(|setup| setup.prepared = Some(unhashed)));
        assert_eq!(offer(&service), None);
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_catalog_without_the_work_or_that_cannot_be_read_gives_no_offer_and_no_error() {
        for catalog in [Ok(None), Err("the catalog is being replaced".to_owned())] {
            let (service, published) = service_with(|setup| {
                setup.prepared = Some(prepared(None));
                setup.catalog = catalog;
            });
            let view = service.read(&id()).unwrap();
            assert_eq!(
                (view.offer, view.applied, view.unfinished, view.checked),
                (None, None, false, true)
            );
            assert!(published.asked().is_empty());
            let end = service.apply(&id(), d(), OPERATION, "2026-12-10T00:00:00Z", &|_| {});
            assert!(matches!(end.result, Err(FixError::NotOffered)));
            assert_eq!(published.downloads.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn a_fix_on_a_release_never_updated_stays_shown_whatever_the_catalog_says_now() {
        let applied_on_release_day = || {
            let mut fix = applied_fix("D", AppliedFixState::Applied, Vec::new());
            fix.day = DAY.to_owned();
            fix
        };
        for catalog in [
            Ok(Some(listed(DAY, vec![release(ARCHIVE, "")]))),
            Ok(None),
            Err("unreadable".to_owned()),
            // An import moved the work's release day.
            Ok(Some(listed("2024-05-02", vec![release(ARCHIVE, "")]))),
        ] {
            let (service, _) = service_with(|setup| {
                setup.prepared = Some(prepared(None));
                setup.catalog = catalog;
                setup.applied = Some(applied_on_release_day());
            });
            let view = service.read(&id()).unwrap();
            assert_eq!(
                (
                    view.applied
                        .map(|applied| (applied.day, applied.letter.as_char())),
                    view.offer,
                    view.unfinished
                ),
                (Some((DAY.to_owned(), 'D')), None, false)
            );
            let end = service.apply(&id(), d(), OPERATION, "2026-12-10T00:00:00Z", &|_| {});
            assert!(matches!(end.result, Err(FixError::NotOffered)));
        }
    }

    #[test]
    fn a_repacked_release_proven_by_its_files_is_offered_the_fix_of_the_day_the_work_came_out() {
        let (service, published, catalog) =
            service_and_catalog(with(|setup| repacked(setup, |_| {})));
        assert_eq!(offer(&service), Some((DAY.to_owned(), 'D')));
        // Its own day first, then the release day, then the offer's letter.
        assert_eq!(published.asked(), [REPACKED, DAY, DAY]);
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 1);
        assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 2);
        // The download asks for the release day.
        assert!(service.check(&id(), d()).is_ok());
        assert_eq!(published.downloads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_dated_release_its_files_do_not_prove_the_same_keeps_its_own_day() {
        type Change = fn(&mut CatalogRomContents);
        let changes: [(&str, Change); 4] = [
            ("one file changed", |archive| {
                archive.entries[1].sha256 = "d".repeat(64)
            }),
            ("a scan truncated", |archive| archive.truncated = true),
            ("a file without SHA-256", |archive| {
                archive.entries[0].sha256 = String::new()
            }),
            ("a file more", |archive| {
                let mut more = archive.entries[0].clone();
                more.path = "RJ01 2025-10-31/Game/patch.dll".to_owned();
                archive.entries.push(more);
                archive.entry_count = Some(3);
            }),
        ];
        for (case, change) in changes {
            let (service, published, catalog) =
                service_and_catalog(with(|setup| repacked(setup, change)));
            assert_eq!(offer(&service), None, "{case}");
            assert_eq!(published.asked(), [REPACKED, DAY, REPACKED], "{case}");
            assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 2, "{case}");
            let end = service.apply(&id(), d(), OPERATION, "2026-12-11T00:00:00Z", &|_| {});
            assert!(matches!(end.result, Err(FixError::NotListed)), "{case}");
            assert_eq!(published.downloads.load(Ordering::SeqCst), 0, "{case}");
        }
        // An import that dropped the file records, or the work.
        for (contents, work) in [
            (Vec::new(), true),
            (vec![(1, scan(game_files("RJ01 2025-10-31")))], true),
            (Vec::new(), false),
        ] {
            let (service, _, _) = service_and_catalog(with(|setup| {
                repacked(setup, |_| {});
                setup.contents = contents;
                if !work {
                    setup.catalog = Ok(None);
                }
            }));
            let view = service.read(&id()).unwrap();
            assert_eq!((view.offer, view.checked), (None, true), "{work}");
        }
    }

    #[test]
    fn the_fix_of_the_stated_day_wins_and_file_records_are_read_only_for_a_listed_release_day() {
        // A fix listed under the stated day: nothing else is looked at.
        let (service, published, catalog) = service_and_catalog(with(|setup| {
            repacked(setup, |_| {});
            setup.days = vec![REPACKED, DAY];
        }));
        assert_eq!(offer(&service), Some((REPACKED.to_owned(), 'D')));
        assert_eq!(published.asked(), [REPACKED, REPACKED]);
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 0);
        assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 0);

        // No fix under either day: the catalog's release is read for its
        // day, never its file records.
        let (service, published, catalog) = service_and_catalog(with(|setup| {
            repacked(setup, |_| {});
            setup.days = Vec::new();
        }));
        assert_eq!(offer(&service), None);
        assert_eq!(published.asked(), [REPACKED, DAY, REPACKED]);
        assert_eq!(catalog.reads.load(Ordering::SeqCst), 1);
        assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 0);

        // An account the index is not for, or an index that cannot be read.
        for latest in [
            Some(PublishedLetter::SignedOut),
            Some(PublishedLetter::Refused),
            None,
        ] {
            let (service, _, catalog) = service_and_catalog(with(|setup| {
                repacked(setup, |_| {});
                setup.latest = latest;
                setup.days = vec![REPACKED, DAY];
            }));
            assert_eq!(offer(&service), None);
            assert_eq!(catalog.reads.load(Ordering::SeqCst), 0);
            assert_eq!(catalog.contents_reads.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn a_fix_applied_to_a_repacked_release_stays_its_packages_whatever_the_catalog_says_now() {
        for contents in [true, false] {
            let (service, _) = service_with(|setup| {
                repacked(setup, |_| {});
                if !contents {
                    setup.contents = Vec::new();
                    setup.catalog = Ok(None);
                }
                setup.applied = Some(applied_fix("D", AppliedFixState::Applied, Vec::new()));
            });
            let view = service.read(&id()).unwrap();
            assert_eq!(
                (
                    view.applied
                        .map(|applied| (applied.day, applied.letter.as_char())),
                    view.offer,
                    view.unfinished
                ),
                (Some((DAY.to_owned(), 'D')), None, false),
                "{contents}"
            );
        }
    }

    #[test]
    fn a_signed_out_or_refused_account_sees_what_no_fix_shows_and_a_failed_list_is_no_error() {
        let nothing = |checked| GameFixView {
            installation_id: id(),
            offer: None,
            applied: None,
            unfinished: false,
            checked,
            working: None,
        };
        for latest in [
            PublishedLetter::SignedOut,
            PublishedLetter::Refused,
            PublishedLetter::None,
        ] {
            let (service, _) = service_with(|setup| setup.latest = Some(latest));
            assert_eq!(service.read(&id()).unwrap(), nothing(true));
        }
        let (service, _) = service_with(|setup| setup.latest = None);
        assert_eq!(service.read(&id()).unwrap(), nothing(false));
    }

    const OPERATION: &str = "00000000-0000-4000-8000-000000000001";

    fn applied_fix(letter: &str, state: AppliedFixState, files: Vec<AppliedFixFile>) -> AppliedFix {
        let hash = |sha256: &str| FileHash {
            sha256: sha256.repeat(64),
            bytes: 1,
        };
        AppliedFix {
            installation_id: id(),
            operation_id: OPERATION.to_owned(),
            work: "RJ01".to_owned(),
            day: DAY.to_owned(),
            letter: FixLetter::parse(letter).unwrap(),
            zip_sha256: hash("a").sha256,
            base: Some(path("Game")),
            state,
            started_at: "2026-12-10T00:00:00Z".to_owned(),
            applied_at: Some("2026-12-10T00:00:01Z".to_owned()),
            package_prepared_at: Some(PREPARED_AT.to_owned()),
            files: files
                .into_iter()
                .map(|file| AppliedFixFile {
                    change: match file.change {
                        FixFileChange::Added { slot, .. } => FixFileChange::Added {
                            slot,
                            written: hash("b"),
                        },
                        FixFileChange::Replaced { slot, .. } => FixFileChange::Replaced {
                            slot,
                            written: hash("b"),
                            original: hash("c"),
                        },
                        FixFileChange::Folder => FixFileChange::Folder,
                    },
                    ..file
                })
                .collect(),
        }
    }

    fn changed(path_text: &str, change: FixFileChange) -> AppliedFixFile {
        AppliedFixFile {
            path: path(path_text),
            change,
        }
    }

    fn replaced(slot: u32) -> FixFileChange {
        let none = FileHash {
            sha256: String::new(),
            bytes: 0,
        };
        FixFileChange::Replaced {
            slot,
            written: none.clone(),
            original: none,
        }
    }

    #[test]
    fn the_view_shows_the_fix_applied_a_newer_letter_a_fix_cut_short_and_not_an_older_releases() {
        let view_of = |letter: &str, state: AppliedFixState, day: &str, package: Option<&str>| {
            let (service, _) = service_with(|setup| {
                let mut fix = applied_fix(letter, state, Vec::new());
                fix.day = day.to_owned();
                fix.package_prepared_at = package.map(str::to_owned);
                setup.applied = Some(fix);
            });
            let view = service.read(&id()).unwrap();
            (
                view.offer.map(|offer| offer.letter.as_char()),
                view.applied.map(|applied| applied.letter.as_char()),
                view.unfinished,
            )
        };
        let view = |letter: &str, state: AppliedFixState, day: &str| {
            view_of(letter, state, day, Some(PREPARED_AT))
        };
        assert_eq!(
            view("C", AppliedFixState::Applied, DAY),
            (Some('D'), Some('C'), false)
        );
        assert_eq!(
            view("D", AppliedFixState::Applied, DAY),
            (None, Some('D'), false)
        );
        // Applied to the package an update replaced, whatever its day.
        for day in [DAY, "2023-01-01"] {
            assert_eq!(
                view_of(
                    "C",
                    AppliedFixState::Applied,
                    day,
                    Some("2026-12-09T00:00:00Z")
                ),
                (None, None, false)
            );
        }
        // Applied to this package with another day than the one worked out
        // now: shown, and no letter of the other day offered over it.
        assert_eq!(
            view("C", AppliedFixState::Applied, "2023-01-01"),
            (None, Some('C'), false)
        );
        // Written before records kept their package: by the day.
        assert_eq!(
            view_of("C", AppliedFixState::Applied, DAY, None),
            (Some('D'), Some('C'), false)
        );
        assert_eq!(
            view_of("C", AppliedFixState::Applied, "2023-01-01", None),
            (None, None, false)
        );
        for state in [AppliedFixState::Applying, AppliedFixState::Undoing] {
            assert_eq!(view("C", state, DAY), (None, None, true));
        }
    }

    #[test]
    fn apply_refused_or_not_downloaded_takes_nothing_out_of_the_game() {
        let refused_after = |downloads: usize, change: &dyn Fn(&mut Setup)| {
            let (service, published) = service_with(change);
            let around = Arc::new(Around::default());
            let service = service.with_changes_around(around.clone());
            let end = service.apply(&id(), d(), OPERATION, "2026-12-10T00:00:00Z", &|_| {});
            assert_eq!(published.downloads.load(Ordering::SeqCst), downloads);
            // Nothing is taken out of the game for a fix that is not there.
            assert!(around.calls().is_empty());
            assert!(end.turned_off.is_empty());
            end.result.unwrap_err()
        };
        let refused = |change: &dyn Fn(&mut Setup)| refused_after(0, change);
        assert!(matches!(
            refused(&|setup| setup.in_play = true),
            FixError::InUse
        ));
        assert!(matches!(
            refused(&|setup| {
                setup.applied = Some(applied_fix("C", AppliedFixState::Applying, Vec::new()));
            }),
            FixError::Unfinished(_)
        ));
        for letter in ["D", "E"] {
            assert!(matches!(
                refused(&|setup| {
                    setup.applied = Some(applied_fix(letter, AppliedFixState::Applied, Vec::new()));
                }),
                FixError::NotOffered
            ));
        }
        assert!(matches!(
            refused(&|setup| {
                setup.prepared = Some(prepared(None));
                setup.catalog = Ok(None);
            }),
            FixError::NotOffered
        ));
        assert!(matches!(
            refused_after(1, &|setup| setup.download = Err("offline".to_owned())),
            FixError::Unavailable(_)
        ));
    }

    /// Records what was taken out and put back; nothing is written.
    #[derive(Default)]
    struct Around {
        calls: Mutex<Vec<String>>,
        refuse: bool,
        not_back: Option<LauncherChange>,
    }

    impl Around {
        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl LauncherChangesAroundFix for Around {
        fn take_out(
            &self,
            _installation_id: &InstallationId,
            _now: &str,
        ) -> Result<TakenOut, NotTakenOut> {
            self.calls.lock().unwrap().push("take out".to_owned());
            if self.refuse {
                return Err(NotTakenOut {
                    change: LauncherChange::Translation,
                    error: "the plugin list is locked".to_owned(),
                });
            }
            Ok(TakenOut {
                translation: None,
                cheats: Some(vec!["money".to_owned()]),
            })
        }
        fn put_back(
            &self,
            _installation_id: &InstallationId,
            taken: &TakenOut,
            now: &str,
        ) -> Vec<NotPutBack> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("put back {:?} at {now}", taken.cheats));
            self.not_back
                .map(|change| NotPutBack {
                    change,
                    error: "no sheet".to_owned(),
                })
                .into_iter()
                .collect()
        }
    }

    #[test]
    fn translation_and_cheats_go_out_after_the_download_and_back_whatever_the_fix_meets() {
        let apply = |change: &dyn Fn(&mut Setup), around: Around| {
            let (service, published) = service_with(change);
            let around = Arc::new(around);
            let end = service.with_changes_around(around.clone()).apply(
                &id(),
                d(),
                OPERATION,
                "2026-12-10T00:00:00Z",
                &|_| {},
            );
            assert_eq!(published.downloads.load(Ordering::SeqCst), 1);
            (end, around.calls())
        };
        let put_back = "put back Some([\"money\"]) at 2026-12-10T00:00:00Z".to_owned();

        // Taking out failed: the other is back, and nothing is to put back.
        let (end, calls) = apply(
            &|_| {},
            Around {
                refuse: true,
                ..Around::default()
            },
        );
        assert!(matches!(end.result, Err(FixError::TakeOut(_))));
        assert_eq!(end.result.unwrap_err().code(), "failed");
        assert_eq!(calls, ["take out"]);

        // A change of the launcher still recorded once both are out.
        let (end, calls) = apply(
            &|setup| setup.changes = vec![added("Game/www/js/plugins/DLA.js")],
            Around::default(),
        );
        assert!(matches!(end.result, Err(FixError::LauncherChanges)));
        assert_eq!(calls, ["take out".to_owned(), put_back.clone()]);

        // A fix placed into the launcher's own folder is declined once the
        // folder is out of the game, and what went out goes back in.
        let (end, calls) = apply(
            &|setup| setup.zip = zip(&["Game.exe", "dla-translation/texts.json"]),
            Around {
                not_back: Some(LauncherChange::Cheats),
                ..Around::default()
            },
        );
        assert!(matches!(
            end.result,
            Err(FixError::Declined(FixDecline::LaunchersOwn(ref path)))
                if path == "Game/dla-translation/texts.json"
        ));
        assert_eq!(calls, ["take out".to_owned(), put_back]);
        assert_eq!(
            end.turned_off
                .iter()
                .map(|problem| (problem.change, problem.to_string()))
                .collect::<Vec<_>>(),
            [(
                LauncherChange::Cheats,
                "cheats were not turned on again: no sheet".to_owned()
            )]
        );
    }

    #[test]
    fn a_newer_letter_is_checked_on_the_game_as_undo_would_leave_it() {
        let before = || {
            applied_fix(
                "C",
                AppliedFixState::Applied,
                vec![
                    changed("Game/Game.exe", replaced(0)),
                    changed(
                        "Game/data/new.pak",
                        FixFileChange::Added {
                            slot: 1,
                            written: FileHash {
                                sha256: String::new(),
                                bytes: 0,
                            },
                        },
                    ),
                ],
            )
        };
        let (service, _) = service_with(|setup| {
            setup.applied = Some(before());
            setup.installed = installed(&[
                "Game/Game.exe",
                "Game/data/resources.pak",
                "Game/data/new.pak",
            ]);
        });
        let placement = service.check(&id(), d()).unwrap();
        assert_eq!(
            placed(&placement),
            [
                ("Game.exe", "Game/Game.exe", true),
                ("data/resources.pak", "Game/data/resources.pak", true),
                ("data/new.pak", "Game/data/new.pak", false),
            ]
        );

        // The start program is checked where the fix applied now keeps the
        // original.
        let (service, published) = service_with(|setup| {
            setup.applied = Some(before());
            setup.marks.marked = vec!["old/0"];
        });
        assert!(matches!(
            service.check(&id(), d()),
            Err(FixError::Declined(FixDecline::Marked(marked))) if marked.as_str() == "Game/Game.exe"
        ));
        assert_eq!(published.downloads.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_marked_or_unreadable_start_program_gets_no_offer_and_no_download() {
        for marks in [
            Marks {
                marked: vec!["Game/Game.exe"],
                unreadable: Vec::new(),
            },
            Marks {
                marked: Vec::new(),
                unreadable: vec!["Game/Game.exe"],
            },
        ] {
            let (service, published) = service_with(|setup| setup.marks = marks);
            assert_eq!(offer(&service), None);
            assert_eq!(
                service.check(&id(), d()).unwrap_err().to_string(),
                FixError::Declined(FixDecline::Marked(path("Game/Game.exe"))).to_string()
            );
            assert_eq!(published.downloads.load(Ordering::SeqCst), 0);
        }
    }

    #[test]
    fn checking_places_the_fix_without_writing() {
        let (service, published) = service(Setup::default());
        let placement = service.check(&id(), d()).unwrap();
        assert_eq!(base(&placement), Some("Game"));
        assert_eq!(
            placed(&placement),
            [
                ("Game.exe", "Game/Game.exe", true),
                ("data/resources.pak", "Game/data/resources.pak", true),
                ("data/new.pak", "Game/data/new.pak", false),
            ]
        );
        assert_eq!(published.downloads.load(Ordering::SeqCst), 1);
        assert_eq!(offer(&service), Some((DAY.to_owned(), 'D')));
    }

    #[test]
    fn a_marked_or_unreadable_file_to_replace_declines_the_fix_until_restart() {
        for marks in [
            Marks {
                marked: vec!["Game/data/resources.pak"],
                unreadable: Vec::new(),
            },
            Marks {
                marked: Vec::new(),
                unreadable: vec!["Game/data/resources.pak"],
            },
        ] {
            let (service, _) = service_with(|setup| setup.marks = marks);
            assert!(matches!(
                service.check(&id(), d()),
                Err(FixError::Declined(FixDecline::Marked(marked)))
                    if marked.as_str() == "Game/data/resources.pak"
            ));
            assert_eq!(offer(&service), None);
        }
    }

    #[test]
    fn a_refused_zip_or_a_misfit_declines_and_a_failed_download_does_not() {
        let (service, _) = service_with(|setup| setup.download = Ok(b"odd zip".to_vec()));
        assert!(matches!(
            service.check(&id(), d()),
            Err(FixError::Declined(FixDecline::Zip(_)))
        ));
        assert_eq!(offer(&service), None);

        let (service, _) = service_with(|setup| setup.changes = vec![added("Game/data")]);
        assert!(matches!(
            service.check(&id(), d()),
            Err(FixError::Declined(FixDecline::LaunchersOwn(_)))
        ));
        assert_eq!(offer(&service), None);

        let (service, _) = service_with(|setup| setup.download = Err("cut short".to_owned()));
        assert!(matches!(
            service.check(&id(), d()),
            Err(FixError::Unavailable(_))
        ));
        assert_eq!(offer(&service), Some((DAY.to_owned(), 'D')));
    }
}

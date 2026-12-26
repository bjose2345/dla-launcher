//! Backups of a game's saves: copies the launcher keeps in its own folder,
//! made when the player asks, after a play session that changed the saves,
//! and before the launcher does something to a game that a save could
//! suffer from. Any of them can be put back while the game is closed.

use std::sync::Arc;

use dla_domain::{
    installation::InstallationId,
    package::GameVersion,
    save_backup::{SaveBackup, SaveBackupReason, SavesState, outdated},
};
use serde::Serialize;
use thiserror::Error;

use crate::{
    addon_layers::SavesBeforeAddon,
    cheats::{CheatError, SavesBeforeCheats},
    installation::{InstallationLibraryError, InstallationStore},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
};

#[derive(Debug, Error)]
pub enum SaveBackupError {
    #[error("installation {0} was not found")]
    NotFound(String),
    #[error("the launcher does not know where this game keeps its saves")]
    Unknown,
    #[error("the game has no saves yet")]
    NoSaves,
    #[error("backup {0} was not found")]
    NoBackup(String),
    #[error("the game is running")]
    GameRunning,
    #[error("{0}")]
    Files(String),
    #[error("{0}")]
    Persistence(String),
    #[error(transparent)]
    Installations(#[from] InstallationLibraryError),
    #[error(transparent)]
    Preparations(#[from] PackagePreparationError),
}

impl SaveBackupError {
    pub fn files(error: impl std::fmt::Display) -> Self {
        Self::Files(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait SaveBackupStore: Send + Sync {
    /// Newest first.
    fn list_save_backups(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SaveBackup>, SaveBackupError>;

    fn save_save_backup(&self, backup: &SaveBackup) -> Result<(), SaveBackupError>;

    fn delete_save_backup(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError>;

    /// Whether the launcher backs up this game's saves after playing; on
    /// until the player turns it off.
    fn backs_up_after_playing(
        &self,
        installation_id: &InstallationId,
    ) -> Result<bool, SaveBackupError>;

    fn set_backs_up_after_playing(
        &self,
        installation_id: &InstallationId,
        on: bool,
    ) -> Result<(), SaveBackupError>;
}

/// A game's saves on disk, for the engines whose saves the launcher can
/// find, and the launcher's own folder of backups.
pub trait SaveFiles: Send + Sync {
    /// The game's saves as they are; `None` for a game whose saves the
    /// launcher cannot find. A known game without saves has no files.
    fn state(&self, root: &str) -> Result<Option<SavesState>, SaveBackupError>;

    /// Copies the game's saves into a new backup's folder.
    fn copy(
        &self,
        root: &str,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<SavesState, SaveBackupError>;

    /// Puts a backup's files in place of the game's saves.
    fn restore(
        &self,
        root: &str,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError>;

    fn remove(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavesView {
    pub installation_id: InstallationId,
    /// The launcher knows where this game keeps its saves.
    pub available: bool,
    pub after_playing: bool,
    /// The files of the game's saves as they are now.
    pub files: u64,
    pub bytes: u64,
    /// A backup holds the saves as they are now.
    pub backed_up: bool,
    /// The version of the game installed, when the launcher knows it.
    pub installed: Option<GameVersion>,
    pub backups: Vec<SaveBackup>,
}

pub struct SaveBackupService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    store: Arc<dyn SaveBackupStore>,
    files: Arc<dyn SaveFiles>,
}

impl SaveBackupService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        store: Arc<dyn SaveBackupStore>,
        files: Arc<dyn SaveFiles>,
    ) -> Self {
        Self {
            installations,
            preparations,
            store,
            files,
        }
    }

    pub fn read(&self, installation_id: &InstallationId) -> Result<SavesView, SaveBackupError> {
        let (root, installed) = self.game(installation_id)?;
        let state = self.files.state(&root)?;
        let backups = self.store.list_save_backups(installation_id)?;
        Ok(SavesView {
            installation_id: installation_id.clone(),
            available: state.is_some(),
            after_playing: self.store.backs_up_after_playing(installation_id)?,
            files: state.as_ref().map_or(0, |state| state.files),
            bytes: state.as_ref().map_or(0, |state| state.bytes),
            backed_up: state.as_ref().is_some_and(|state| {
                backups
                    .iter()
                    .any(|backup| backup.fingerprint == state.fingerprint)
            }),
            installed,
            backups,
        })
    }

    /// A backup the player asked for; it stays until they delete it.
    pub fn back_up_now(
        &self,
        installation_id: &InstallationId,
        label: &str,
        now: &str,
    ) -> Result<SavesView, SaveBackupError> {
        self.back_up(installation_id, SaveBackupReason::Manual, label, now)?
            .ok_or(SaveBackupError::NoSaves)?;
        self.read(installation_id)
    }

    /// After a play session: a backup when the saves are other than every
    /// backup's, unless the player turned this off for the game. `None`
    /// also for a game whose saves the launcher cannot find.
    pub fn after_playing(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<Option<SaveBackup>, SaveBackupError> {
        if !self.store.backs_up_after_playing(installation_id)? {
            return Ok(None);
        }
        match self.back_up(installation_id, SaveBackupReason::AfterPlaying, "", now) {
            Err(SaveBackupError::Unknown) => Ok(None),
            made => made,
        }
    }

    /// Before the launcher's cheat script goes into the game.
    pub fn before_cheats(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<Option<SaveBackup>, SaveBackupError> {
        match self.back_up(installation_id, SaveBackupReason::BeforeCheats, "", now) {
            Err(SaveBackupError::Unknown) => Ok(None),
            made => made,
        }
    }

    /// Before an add-on's files go into the game or come out of it.
    pub fn before_addon(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<Option<SaveBackup>, SaveBackupError> {
        match self.back_up(installation_id, SaveBackupReason::BeforeAddon, "", now) {
            Err(SaveBackupError::Unknown) => Ok(None),
            made => made,
        }
    }

    /// Before the game is brought to a newer version: the backup that
    /// holds its saves as they are, made now unless one holds them already,
    /// and kept either way. `None` for a game without saves, or whose saves
    /// the launcher cannot find.
    pub fn before_update(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<Option<SaveBackup>, SaveBackupError> {
        let (root, _) = self.game(installation_id)?;
        let Some(state) = self.files.state(&root)?.filter(|state| state.files > 0) else {
            return Ok(None);
        };
        let holding = self
            .store
            .list_save_backups(installation_id)?
            .into_iter()
            .find(|backup| backup.fingerprint == state.fingerprint);
        match holding {
            Some(mut backup) => {
                if !backup.kept {
                    backup.kept = true;
                    self.store.save_save_backup(&backup)?;
                }
                Ok(Some(backup))
            }
            None => self.back_up(installation_id, SaveBackupReason::BeforeUpdate, "", now),
        }
    }

    /// Whether the launcher can find the game's saves in its folder.
    pub fn finds_saves(&self, installation_id: &InstallationId) -> Result<bool, SaveBackupError> {
        let (root, _) = self.game(installation_id)?;
        Ok(self.files.state(&root)?.is_some())
    }

    /// Writes a backup's saves into the folder the installation is played
    /// from now. After an update that is the new version's folder, which
    /// starts with the saves of the version before.
    pub fn carry_into(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError> {
        let (root, _) = self.game(installation_id)?;
        self.files.restore(&root, installation_id, backup_id)
    }

    /// Puts a backup in place of the game's saves. The saves it replaces
    /// are backed up first, unless a backup already holds them.
    pub fn restore(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
        game_running: bool,
        now: &str,
    ) -> Result<SavesView, SaveBackupError> {
        if game_running {
            return Err(SaveBackupError::GameRunning);
        }
        self.backup(installation_id, backup_id)?;
        self.back_up(installation_id, SaveBackupReason::BeforeRestore, "", now)?;
        let (root, _) = self.game(installation_id)?;
        self.files.restore(&root, installation_id, backup_id)?;
        self.read(installation_id)
    }

    pub fn delete(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<SavesView, SaveBackupError> {
        self.backup(installation_id, backup_id)?;
        self.forget(installation_id, backup_id)?;
        self.read(installation_id)
    }

    /// Names a backup and says whether it stays. One the player made
    /// always stays.
    pub fn keep(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
        kept: bool,
        label: &str,
    ) -> Result<SavesView, SaveBackupError> {
        let mut backup = self.backup(installation_id, backup_id)?;
        backup.kept = kept || backup.reason.kept_automatically().is_none();
        backup.label = label.trim().to_owned();
        self.store.save_save_backup(&backup)?;
        self.tidy(installation_id)?;
        self.read(installation_id)
    }

    pub fn set_after_playing(
        &self,
        installation_id: &InstallationId,
        on: bool,
    ) -> Result<SavesView, SaveBackupError> {
        self.store.set_backs_up_after_playing(installation_id, on)?;
        self.read(installation_id)
    }

    /// `None` when the game has no saves, or when the launcher made the
    /// backup by itself and one already holds these saves.
    fn back_up(
        &self,
        installation_id: &InstallationId,
        reason: SaveBackupReason,
        label: &str,
        now: &str,
    ) -> Result<Option<SaveBackup>, SaveBackupError> {
        let (root, version) = self.game(installation_id)?;
        let state = self.files.state(&root)?.ok_or(SaveBackupError::Unknown)?;
        if state.files == 0 {
            return Ok(None);
        }
        let backups = self.store.list_save_backups(installation_id)?;
        let held = backups
            .iter()
            .any(|backup| backup.fingerprint == state.fingerprint);
        if held && reason != SaveBackupReason::Manual {
            return Ok(None);
        }
        let id = new_id(now, &backups);
        let copied = self.files.copy(&root, installation_id, &id)?;
        let backup = SaveBackup {
            id,
            installation_id: installation_id.clone(),
            made_at: now.to_owned(),
            reason,
            label: label.trim().to_owned(),
            kept: reason.kept_automatically().is_none(),
            files: copied.files,
            bytes: copied.bytes,
            fingerprint: copied.fingerprint,
            version,
        };
        if let Err(error) = self.store.save_save_backup(&backup) {
            // Unrecorded files would stay in the launcher's folder for good.
            let _ = self.files.remove(installation_id, &backup.id);
            return Err(error);
        }
        self.tidy(installation_id)?;
        Ok(Some(backup))
    }

    fn tidy(&self, installation_id: &InstallationId) -> Result<(), SaveBackupError> {
        let backups = self.store.list_save_backups(installation_id)?;
        for backup in outdated(&backups) {
            self.forget(installation_id, &backup.id)?;
        }
        Ok(())
    }

    fn forget(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<(), SaveBackupError> {
        // The record goes first: a folder left behind harms nothing, a
        // record without its folder could not be restored.
        self.store.delete_save_backup(installation_id, backup_id)?;
        self.files.remove(installation_id, backup_id)
    }

    fn backup(
        &self,
        installation_id: &InstallationId,
        backup_id: &str,
    ) -> Result<SaveBackup, SaveBackupError> {
        self.store
            .list_save_backups(installation_id)?
            .into_iter()
            .find(|backup| backup.id == backup_id)
            .ok_or_else(|| SaveBackupError::NoBackup(backup_id.to_owned()))
    }

    /// The folder the installation is played from, and the version of the
    /// game in it.
    fn game(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(String, Option<GameVersion>), SaveBackupError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| SaveBackupError::NotFound(installation_id.0.clone()))?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let version = installation.installed_version(prepared.as_ref());
        let root = match prepared {
            Some(prepared) => prepared.destination_root,
            None => installation.root_path,
        };
        Ok((root, version))
    }
}

impl SavesBeforeAddon for SaveBackupService {
    fn back_up(&self, installation_id: &InstallationId, now: &str) -> Result<(), String> {
        self.before_addon(installation_id, now)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

impl SavesBeforeCheats for SaveBackupService {
    fn back_up(&self, installation_id: &InstallationId, now: &str) -> Result<(), CheatError> {
        self.before_cheats(installation_id, now)
            .map(|_| ())
            .map_err(|error| CheatError::Saves(error.to_string()))
    }
}

/// The time the backup is made, as a folder name; a letter is added when
/// the game already has one from that moment.
fn new_id(now: &str, backups: &[SaveBackup]) -> String {
    let moment = now
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect::<String>()
        .to_ascii_uppercase();
    let taken = |id: &str| backups.iter().any(|backup| backup.id == id);
    if !taken(&moment) {
        return moment;
    }
    ('B'..='Z')
        .map(|letter| format!("{moment}{letter}"))
        .find(|id| !taken(id))
        .unwrap_or_else(|| format!("{moment}X{}", backups.len()))
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dla_domain::{
        installation::{
            Installation, InstallationDetection, InstallationOverrides, InstallationPlatform,
            InstallationStatus,
        },
        package::PreparedPackageInstallation,
    };

    use super::*;

    struct Installations;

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
            Ok((*installation_id == id()).then(|| Installation {
                id: id(),
                scan_root_id: None,
                root_path: "/library/RJ01".to_owned(),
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
                overrides: InstallationOverrides::default(),
                discovered_at: "2026-11-21T00:00:00Z".to_owned(),
                updated_at: "2026-11-21T00:00:00Z".to_owned(),
            }))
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

    struct NotPrepared;

    impl PackagePreparationStore for NotPrepared {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(None)
        }
        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    struct Records {
        backups: Mutex<Vec<SaveBackup>>,
        after_playing: Mutex<bool>,
    }

    impl SaveBackupStore for Records {
        fn list_save_backups(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<SaveBackup>, SaveBackupError> {
            let mut backups = self.backups.lock().unwrap().clone();
            backups.sort_by(|a, b| b.made_at.cmp(&a.made_at).then(b.id.cmp(&a.id)));
            Ok(backups)
        }
        fn save_save_backup(&self, backup: &SaveBackup) -> Result<(), SaveBackupError> {
            let mut backups = self.backups.lock().unwrap();
            backups.retain(|other| other.id != backup.id);
            backups.push(backup.clone());
            Ok(())
        }
        fn delete_save_backup(
            &self,
            _installation_id: &InstallationId,
            backup_id: &str,
        ) -> Result<(), SaveBackupError> {
            self.backups
                .lock()
                .unwrap()
                .retain(|backup| backup.id != backup_id);
            Ok(())
        }
        fn backs_up_after_playing(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<bool, SaveBackupError> {
            Ok(*self.after_playing.lock().unwrap())
        }
        fn set_backs_up_after_playing(
            &self,
            _installation_id: &InstallationId,
            on: bool,
        ) -> Result<(), SaveBackupError> {
            *self.after_playing.lock().unwrap() = on;
            Ok(())
        }
    }

    /// The game's saves are one text; a backup's folder holds the text it
    /// copied.
    struct Files {
        saves: Mutex<Option<String>>,
        folders: Mutex<Vec<(String, String)>>,
    }

    impl Files {
        fn play(&self, saves: &str) {
            *self.saves.lock().unwrap() = Some(saves.to_owned());
        }

        fn folders(&self) -> Vec<String> {
            let mut ids = self
                .folders
                .lock()
                .unwrap()
                .iter()
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();
            ids.sort();
            ids
        }
    }

    fn state(saves: &str) -> SavesState {
        SavesState {
            files: u64::from(!saves.is_empty()),
            bytes: saves.len() as u64,
            fingerprint: format!("print of {saves}"),
        }
    }

    impl SaveFiles for Files {
        fn state(&self, _root: &str) -> Result<Option<SavesState>, SaveBackupError> {
            Ok(self.saves.lock().unwrap().as_deref().map(state))
        }
        fn copy(
            &self,
            root: &str,
            _installation_id: &InstallationId,
            backup_id: &str,
        ) -> Result<SavesState, SaveBackupError> {
            assert_eq!(root, "/library/RJ01");
            let saves = self.saves.lock().unwrap().clone().unwrap();
            self.folders
                .lock()
                .unwrap()
                .push((backup_id.to_owned(), saves.clone()));
            Ok(state(&saves))
        }
        fn restore(
            &self,
            _root: &str,
            _installation_id: &InstallationId,
            backup_id: &str,
        ) -> Result<(), SaveBackupError> {
            let folders = self.folders.lock().unwrap();
            let (_, saves) = folders.iter().find(|(id, _)| id == backup_id).unwrap();
            *self.saves.lock().unwrap() = Some(saves.clone());
            Ok(())
        }
        fn remove(
            &self,
            _installation_id: &InstallationId,
            backup_id: &str,
        ) -> Result<(), SaveBackupError> {
            self.folders
                .lock()
                .unwrap()
                .retain(|(id, _)| id != backup_id);
            Ok(())
        }
    }

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn service(saves: Option<&str>) -> (SaveBackupService, Arc<Files>, Arc<Records>) {
        let files = Arc::new(Files {
            saves: Mutex::new(saves.map(str::to_owned)),
            folders: Mutex::new(Vec::new()),
        });
        let records = Arc::new(Records {
            backups: Mutex::new(Vec::new()),
            after_playing: Mutex::new(true),
        });
        (
            SaveBackupService::new(
                Arc::new(Installations),
                Arc::new(NotPrepared),
                records.clone(),
                files.clone(),
            ),
            files,
            records,
        )
    }

    fn at(minute: u32) -> String {
        format!("2026-11-21T10:{minute:02}:00.000Z")
    }

    #[test]
    fn says_so_for_a_game_whose_saves_it_cannot_find_or_that_has_none() {
        let (unknown, _, _) = service(None);
        let view = unknown.read(&id()).unwrap();
        assert!(!view.available && view.backups.is_empty());
        assert!(matches!(
            unknown.back_up_now(&id(), "", &at(0)),
            Err(SaveBackupError::Unknown)
        ));
        assert_eq!(unknown.after_playing(&id(), &at(0)).unwrap(), None);
        assert_eq!(unknown.before_cheats(&id(), &at(0)).unwrap(), None);

        let (unplayed, files, _) = service(Some(""));
        let view = unplayed.read(&id()).unwrap();
        assert!(view.available && view.files == 0 && !view.backed_up);
        assert!(matches!(
            unplayed.back_up_now(&id(), "", &at(0)),
            Err(SaveBackupError::NoSaves)
        ));
        assert_eq!(unplayed.after_playing(&id(), &at(0)).unwrap(), None);
        assert!(files.folders().is_empty());
    }

    #[test]
    fn a_backup_the_player_makes_stays_and_takes_their_name() {
        let (service, files, _) = service(Some("chapter 1"));

        let view = service
            .back_up_now(&id(), "  Before the boss ", &at(1))
            .unwrap();

        assert!(view.backed_up);
        let backup = &view.backups[0];
        assert_eq!(backup.id, "20261121T100100000Z");
        assert_eq!(backup.label, "Before the boss");
        assert!(backup.kept);
        assert_eq!(
            (backup.reason, backup.files, backup.bytes),
            (SaveBackupReason::Manual, 1, 9)
        );
        assert_eq!(files.folders(), ["20261121T100100000Z"]);

        // The same moment again, and the same saves again: both are made.
        let view = service.back_up_now(&id(), "", &at(1)).unwrap();
        assert_eq!(view.backups.len(), 2);
        assert_eq!(
            files.folders(),
            ["20261121T100100000Z", "20261121T100100000ZB"]
        );
    }

    #[test]
    fn backs_up_after_playing_only_when_the_saves_changed() {
        let (service, files, _) = service(Some("chapter 1"));

        let first = service.after_playing(&id(), &at(1)).unwrap().unwrap();
        assert_eq!(first.reason, SaveBackupReason::AfterPlaying);
        assert!(!first.kept);
        assert_eq!(service.after_playing(&id(), &at(2)).unwrap(), None);

        files.play("chapter 2");
        assert!(!service.read(&id()).unwrap().backed_up);
        assert!(service.after_playing(&id(), &at(3)).unwrap().is_some());

        service.set_after_playing(&id(), false).unwrap();
        files.play("chapter 3");
        assert_eq!(service.after_playing(&id(), &at(4)).unwrap(), None);
        let view = service.read(&id()).unwrap();
        assert!(!view.after_playing);
        assert_eq!(view.backups.len(), 2);
    }

    #[test]
    fn keeps_the_newest_ten_after_playing_and_what_the_player_keeps() {
        let (service, files, _) = service(Some("chapter 0"));
        service.after_playing(&id(), &at(0)).unwrap();
        let first = service.read(&id()).unwrap().backups[0].id.clone();
        let view = service.keep(&id(), &first, true, "The start").unwrap();
        assert!(view.backups[0].kept);
        assert_eq!(view.backups[0].label, "The start");

        for chapter in 1..=12 {
            files.play(&format!("chapter {chapter}"));
            service.after_playing(&id(), &at(chapter)).unwrap();
        }

        let view = service.read(&id()).unwrap();
        assert_eq!(view.backups.len(), 11);
        assert_eq!(files.folders().len(), 11);
        assert_eq!(view.backups[10].id, first);
        assert_eq!(view.backups[9].made_at, at(3));

        // Let go of, it is the oldest of eleven and leaves.
        let view = service.keep(&id(), &first, false, "The start").unwrap();
        assert_eq!(view.backups.len(), 10);
        assert!(!files.folders().contains(&first));
    }

    #[test]
    fn restoring_backs_up_the_saves_it_replaces_and_needs_the_game_closed() {
        let (service, files, _) = service(Some("chapter 1"));
        let early = service.back_up_now(&id(), "Early", &at(1)).unwrap().backups[0]
            .id
            .clone();
        files.play("chapter 2");

        assert!(matches!(
            service.restore(&id(), &early, true, &at(2)),
            Err(SaveBackupError::GameRunning)
        ));
        assert!(matches!(
            service.restore(&id(), "other", false, &at(2)),
            Err(SaveBackupError::NoBackup(backup)) if backup == "other"
        ));
        assert_eq!(files.saves.lock().unwrap().as_deref(), Some("chapter 2"));

        let view = service.restore(&id(), &early, false, &at(3)).unwrap();

        assert_eq!(files.saves.lock().unwrap().as_deref(), Some("chapter 1"));
        assert_eq!(view.backups.len(), 2);
        assert_eq!(view.backups[0].reason, SaveBackupReason::BeforeRestore);
        assert_eq!(view.backups[0].fingerprint, "print of chapter 2");
        assert!(view.backed_up);

        // Back again: chapter 1 is in a backup already, so none is made,
        // and only the newest "before restore" would stay anyway.
        let replaced = view.backups[0].id.clone();
        let view = service.restore(&id(), &replaced, false, &at(4)).unwrap();
        assert_eq!(files.saves.lock().unwrap().as_deref(), Some("chapter 2"));
        assert_eq!(view.backups.len(), 2);
        assert!(view.backed_up);
    }

    #[test]
    fn before_an_update_the_saves_are_in_a_backup_that_stays() {
        let (service, files, _) = service(Some("chapter 1"));
        let played = service.after_playing(&id(), &at(1)).unwrap().unwrap();
        assert!(!played.kept);

        // The saves are in a backup already: that one is kept, none is made.
        let held = service.before_update(&id(), &at(2)).unwrap().unwrap();
        assert_eq!(held.id, played.id);
        assert!(held.kept);
        assert_eq!(files.folders().len(), 1);

        files.play("chapter 2");
        let made = service.before_update(&id(), &at(3)).unwrap().unwrap();
        assert_eq!(made.reason, SaveBackupReason::BeforeUpdate);
        assert!(made.kept);

        // The new version's folder starts empty and gets the saves.
        files.play("");
        assert!(service.finds_saves(&id()).unwrap());
        assert_eq!(service.before_update(&id(), &at(4)).unwrap(), None);
        service.carry_into(&id(), &made.id).unwrap();
        assert_eq!(files.saves.lock().unwrap().as_deref(), Some("chapter 2"));

        let (unknown, _, _) = self::service(None);
        assert!(!unknown.finds_saves(&id()).unwrap());
        assert_eq!(unknown.before_update(&id(), &at(1)).unwrap(), None);
    }

    #[test]
    fn before_cheats_keeps_one_and_deleting_removes_the_files() {
        let (service, files, records) = service(Some("chapter 1"));
        let first = service.before_cheats(&id(), &at(1)).unwrap().unwrap();
        assert_eq!(first.reason, SaveBackupReason::BeforeCheats);
        assert_eq!(service.before_cheats(&id(), &at(2)).unwrap(), None);

        files.play("chapter 2");
        let second = service.before_cheats(&id(), &at(3)).unwrap().unwrap();
        assert_eq!(files.folders(), std::slice::from_ref(&second.id));

        let view = service.delete(&id(), &second.id).unwrap();
        assert!(view.backups.is_empty());
        assert!(files.folders().is_empty());
        assert!(records.backups.lock().unwrap().is_empty());
        assert!(matches!(
            service.delete(&id(), &second.id),
            Err(SaveBackupError::NoBackup(_))
        ));
    }
}

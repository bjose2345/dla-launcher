//! What an update of an installed game carries from the version in use to
//! the newer one, and the folder of the version before, which is kept until
//! the player deletes it. The newer release is unpacked into a folder of its
//! own; before that the launcher takes its own changes out of the folder in
//! use, and afterwards puts them, and the saves, into the new one.

use std::sync::Arc;

use dla_domain::{installation::InstallationId, package::OldVersion};
use thiserror::Error;

use crate::{
    cheats::CheatService,
    game_translation::GameTranslationService,
    maintenance::{LibraryMaintenanceError, LibraryMaintenanceFilesystem},
    save_backups::SaveBackupService,
};

#[derive(Debug, Error)]
pub enum GameUpdateError {
    #[error("the saves could not be backed up: {0}")]
    Saves(String),
    #[error("the translation could not be taken out of the game: {0}")]
    Translation(String),
    #[error("the cheats could not be taken out of the game: {0}")]
    Cheats(String),
    #[error("{0}")]
    Persistence(String),
    #[error(transparent)]
    Folder(#[from] LibraryMaintenanceError),
}

impl GameUpdateError {
    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait OldVersionStore: Send + Sync {
    /// Newest first.
    fn list_old_versions(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<OldVersion>, GameUpdateError>;

    fn save_old_version(&self, version: &OldVersion) -> Result<(), GameUpdateError>;

    fn delete_old_version(
        &self,
        installation_id: &InstallationId,
        folder: &str,
    ) -> Result<(), GameUpdateError>;
}

/// What was taken out of the version in use, to put into the newer one.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Carried {
    /// The backup holding the saves; none for a game without saves or
    /// whose saves the launcher cannot find.
    pub saves: Option<String>,
    /// The launcher can find this game's saves. When it cannot, the folder
    /// of the version before is the only place they are, and is kept.
    pub finds_saves: bool,
    /// Translation was on, and whether it was shown.
    pub translation: Option<bool>,
    /// Cheats were on, with these switched on.
    pub cheats: Option<Vec<String>>,
}

pub struct GameUpdateCarryOver {
    saves: Arc<SaveBackupService>,
    translation: Arc<GameTranslationService>,
    cheats: Arc<CheatService>,
}

impl GameUpdateCarryOver {
    pub fn new(
        saves: Arc<SaveBackupService>,
        translation: Arc<GameTranslationService>,
        cheats: Arc<CheatService>,
    ) -> Self {
        Self {
            saves,
            translation,
            cheats,
        }
    }

    /// Backs up the saves and takes the launcher's changes out of the
    /// folder in use, which is then the game's own again. A step that
    /// fails stops the update before anything of the game has changed
    /// beyond what `put_in` undoes.
    pub fn take_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<Carried, GameUpdateError> {
        let saves_error =
            |error: crate::save_backups::SaveBackupError| GameUpdateError::Saves(error.to_string());
        let mut carried = Carried {
            finds_saves: self
                .saves
                .finds_saves(installation_id)
                .map_err(saves_error)?,
            saves: self
                .saves
                .before_update(installation_id, now)
                .map_err(saves_error)?
                .map(|backup| backup.id),
            ..Carried::default()
        };
        let cheats = self
            .cheats
            .read(installation_id)
            .map_err(|error| GameUpdateError::Cheats(error.to_string()))?;
        if cheats.on {
            carried.cheats = Some(
                cheats
                    .cheats
                    .iter()
                    .filter(|cheat| cheat.on)
                    .map(|cheat| cheat.id.clone())
                    .collect(),
            );
            self.cheats
                .turn_off(installation_id)
                .map_err(|error| GameUpdateError::Cheats(error.to_string()))?;
        }
        let translation = self
            .translation
            .read(installation_id)
            .map_err(|error| GameUpdateError::Translation(error.to_string()))?;
        if translation.on {
            carried.translation = Some(translation.shown);
            if let Err(error) = self.translation.remove(installation_id) {
                // The cheats go back in, so the game is as it was.
                let _ = self.put_in(installation_id, &carried, false, now);
                return Err(GameUpdateError::Translation(error.to_string()));
            }
        }
        Ok(carried)
    }

    /// Puts what was taken out into the folder the installation is played
    /// from now: the new version's after an update, with the saves, or the
    /// old one's again when the update stopped. Each thing that could not
    /// be put in is named; the others still are.
    pub fn put_in(
        &self,
        installation_id: &InstallationId,
        carried: &Carried,
        with_saves: bool,
        now: &str,
    ) -> Vec<String> {
        let mut problems = Vec::new();
        if with_saves
            && let Some(backup) = &carried.saves
            && let Err(error) = self.saves.carry_into(installation_id, backup)
        {
            problems.push(format!("the saves were not copied in: {error}"));
        }
        if let Some(shown) = carried.translation {
            let turned_on = self
                .translation
                .turn_on(installation_id, now.to_owned())
                .and_then(|view| match shown {
                    true => Ok(view),
                    false => self.translation.show(installation_id, false),
                });
            if let Err(error) = turned_on {
                problems.push(format!("translation was not turned on again: {error}"));
            }
        }
        if let Some(on) = &carried.cheats {
            match self.cheats.turn_on(installation_id, now.to_owned()) {
                Ok(_) => {
                    for cheat in on {
                        // A cheat the sheet no longer has is left out.
                        let _ = self.cheats.set(installation_id, cheat, true);
                    }
                }
                Err(error) => problems.push(format!("cheats were not turned on again: {error}")),
            }
        }
        // The two share a game's plugin list or scripts: each record
        // follows what the other wrote last.
        if carried.translation.is_some() && carried.cheats.is_some() {
            let _ = self.translation.refresh_files(installation_id);
            let _ = self.cheats.refresh(installation_id);
        }
        problems
    }
}

/// The folders of versions an update replaced.
pub struct OldVersions {
    store: Arc<dyn OldVersionStore>,
    files: Arc<dyn LibraryMaintenanceFilesystem>,
}

impl OldVersions {
    pub fn new(
        store: Arc<dyn OldVersionStore>,
        files: Arc<dyn LibraryMaintenanceFilesystem>,
    ) -> Self {
        Self { store, files }
    }

    pub fn list(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<OldVersion>, GameUpdateError> {
        self.store.list_old_versions(installation_id)
    }

    pub fn keep(&self, version: &OldVersion) -> Result<(), GameUpdateError> {
        self.store.save_old_version(version)
    }

    /// Deletes the folder of a version before, which the launcher made and
    /// marked as this installation's, and forgets it.
    pub fn delete(
        &self,
        installation_id: &InstallationId,
        folder: &str,
    ) -> Result<Vec<OldVersion>, GameUpdateError> {
        self.remove_folder(installation_id, folder)?;
        self.store.delete_old_version(installation_id, folder)?;
        self.list(installation_id)
    }

    /// Deletes such a folder that was never listed: the player chose not to
    /// keep the version before.
    pub fn remove_folder(
        &self,
        installation_id: &InstallationId,
        folder: &str,
    ) -> Result<(), GameUpdateError> {
        if std::path::Path::new(folder).exists() {
            self.files.uninstall_managed(folder, installation_id)?;
        }
        Ok(())
    }
}

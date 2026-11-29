//! Brings an installed work to a newer release whose archives lie in a
//! folder: a download from the Archive, or an archive the player has.

use std::{path::Path, sync::Arc};

use dla_application::{
    game_update::{GameUpdateCarryOver, OldVersions},
    installation::InstallationStore,
    maintenance::LibraryMaintenanceService,
    package_preparation::{
        PackageDestinationConflictPolicy, PackagePreparationError, PackagePreparationStore,
    },
};
use dla_domain::{
    installation::{Installation, InstallationId},
    package::{ArchiveRetentionPolicy, OldVersion, PackagePreparationProgress},
};

use crate::package_preparation::PackagePreparationController;

/// What bringing an installed work to its newer release needs beside an
/// install: the carry-over of saves and of the launcher's own changes, the
/// record of the folder in use, and the list of versions kept.
pub struct GameUpdates {
    pub carry: Arc<GameUpdateCarryOver>,
    pub old_versions: Arc<OldVersions>,
    pub prepared: Arc<dyn PackagePreparationStore>,
    pub records: Arc<dyn InstallationStore>,
    pub maintenance: Arc<LibraryMaintenanceService>,
}

/// The newer release's archives, and what becomes of them and of the
/// version in use.
pub struct NewRelease<'a> {
    /// The folder the archives are read from.
    pub folder: &'a str,
    /// Whether the archives go once the new version is unpacked and
    /// checked. The player's own archives are kept.
    pub retention: ArchiveRetentionPolicy,
    pub keep_old: bool,
}

/// Why the archives could not be read as a work: the read was stopped, or
/// it failed.
pub enum NotRead<Stopped> {
    Stopped(Stopped),
    Failed(String),
}

pub enum Updated<Stopped> {
    Installed,
    /// The work is where it was, or plays from the new version but needs
    /// the player's eye.
    NeedsReview(String),
    Stopped(Stopped),
    Cancelled,
}

impl GameUpdates {
    /// Brings an installed work to the newer release in a folder. The
    /// release is unpacked into a folder of its own beside the one in use;
    /// until the installation plays from it, every way out leaves the old
    /// version as it was. `read` reads the archives as a work, as adding
    /// them would.
    pub fn update<Stopped>(
        &self,
        preparation: &PackagePreparationController,
        id: &InstallationId,
        release: NewRelease<'_>,
        read: impl FnOnce() -> Result<Installation, NotRead<Stopped>>,
        cancelled: &(dyn Fn() -> bool + Sync),
        observe: &(dyn Fn(&PackagePreparationProgress) + Sync),
    ) -> Result<Updated<Stopped>, String> {
        let now = dla_sqlite::current_timestamp();
        let before = self
            .records
            .read(id)
            .map_err(|error| error.to_string())?
            .ok_or("the work to update is not in the Library")?;
        let old = self
            .prepared
            .read_prepared_package(id)
            .map_err(|error| error.to_string())?
            .ok_or("the work to update is not installed")?;
        let parent = Path::new(&old.destination_root)
            .parent()
            .ok_or("the installed work has no folder beside it")?
            .to_string_lossy()
            .into_owned();
        let carried = self
            .carry
            .take_out(id, &now)
            .map_err(|error| error.to_string())?;
        // The old version gets back what was taken out of it, and its
        // record says again what is in its folder.
        let give_back = || {
            if let Err(error) = self.records.replace_detection(
                id,
                &before.detection,
                before.status,
                &dla_sqlite::current_timestamp(),
            ) {
                log::warn!(target: "dla::update", "event=update_record_not_restored installation_id={} error={error}", id.0);
            }
            for problem in self.carry.put_in(id, &carried, false, &now) {
                log::warn!(target: "dla::update", "event=update_not_undone installation_id={} problem={problem}", id.0);
            }
        };
        // Archives that are not the ones the work was added from are read
        // as a work of their own. What was read about the new release goes
        // to the installed work, which stays the one Library entry.
        match read() {
            Ok(read) if read.id == *id => {}
            Ok(read) => {
                let moved = self
                    .records
                    .replace_detection(
                        id,
                        &read.detection,
                        before.status,
                        &dla_sqlite::current_timestamp(),
                    )
                    .map_err(|error| error.to_string())
                    .and_then(|()| {
                        self.maintenance
                            .remove_from_library(&read.id)
                            .map_err(|error| error.to_string())
                    });
                if let Err(error) = moved {
                    give_back();
                    return Ok(Updated::NeedsReview(error));
                }
            }
            Err(NotRead::Stopped(stopped)) => {
                give_back();
                return Ok(Updated::Stopped(stopped));
            }
            Err(NotRead::Failed(error)) => {
                give_back();
                return Ok(Updated::NeedsReview(error));
            }
        }
        let prepared = match preparation.execute_now(
            id.clone(),
            parent,
            PackageDestinationConflictPolicy::Refuse,
            release.retention,
            Some(release.folder.to_owned()),
            cancelled,
            observe,
        ) {
            Ok(prepared) => prepared,
            Err(PackagePreparationError::Cancelled) => {
                give_back();
                return Ok(Updated::Cancelled);
            }
            Err(error) => {
                give_back();
                return Ok(Updated::NeedsReview(error.to_string()));
            }
        };
        // The installation plays from the new folder from here on.
        for problem in self.carry.put_in(id, &carried, true, &now) {
            log::warn!(target: "dla::update", "event=update_carry_over installation_id={} problem={problem}", id.0);
        }
        // Saves the launcher cannot find are only in the old folder.
        let keep = release.keep_old || !carried.finds_saves;
        let kept = match keep {
            true => Ok(()),
            false => self.old_versions.remove_folder(id, &old.destination_root),
        };
        if keep || kept.is_err() {
            if let Err(error) = &kept {
                log::warn!(target: "dla::update", "event=old_version_not_deleted installation_id={} error={error}", id.0);
            }
            let version = OldVersion {
                installation_id: id.clone(),
                folder: old.destination_root.clone(),
                version: before.installed_version(Some(&old)),
                bytes: old.installed_bytes,
                kept_at: now.clone(),
            };
            if let Err(error) = self.old_versions.keep(&version) {
                log::warn!(target: "dla::update", "event=old_version_not_listed installation_id={} error={error}", id.0);
            }
        }
        log::info!(
            target: "dla::update",
            "event=updated installation_id={} folder={} kept_old={keep}",
            id.0,
            prepared.destination_root
        );
        if prepared.preferred_action.is_none() {
            return Ok(Updated::NeedsReview(
                "the launcher could not tell which program starts the new version".to_owned(),
            ));
        }
        Ok(Updated::Installed)
    }
}

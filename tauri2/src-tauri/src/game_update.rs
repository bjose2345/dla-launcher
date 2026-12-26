//! Brings an installed work to a newer release whose archives lie in a
//! folder: a download from the Archive, or an archive the player has.

use std::{path::Path, sync::Arc};

use dla_application::{
    fixes::GameFixService,
    game_update::{Carried, GameUpdateCarryOver, OldVersions},
    installation::{InstallationLibraryError, InstallationStore},
    maintenance::LibraryMaintenanceService,
    package_preparation::{
        PackageDestinationConflictPolicy, PackagePreparationError, PackagePreparationStore,
    },
};
use dla_domain::{
    installation::{Installation, InstallationDetection, InstallationId, review_status},
    package::{ArchiveRetentionPolicy, OldVersion, PackagePreparationProgress},
};

use crate::{
    addon_games::AddonGameController,
    file_jobs::{FileHold, FileJob, FileJobs},
    package_preparation::PrepareNow,
};

/// What bringing an installed work to its newer release needs beside an
/// install: the carry-over of saves and of the launcher's own changes, the
/// record of the folder in use, the list of versions kept, and the fix and
/// the add-ons of the version before.
pub struct GameUpdates {
    pub carry: Arc<GameUpdateCarryOver>,
    pub old_versions: Arc<OldVersions>,
    pub prepared: Arc<dyn PackagePreparationStore>,
    pub records: Arc<dyn InstallationStore>,
    pub maintenance: Arc<LibraryMaintenanceService>,
    pub fixes: Arc<GameFixService>,
    pub addons: Arc<AddonGameController>,
    pub jobs: Arc<FileJobs>,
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
        preparation: &dyn PrepareNow,
        id: &InstallationId,
        release: NewRelease<'_>,
        read: impl FnOnce() -> Result<Installation, NotRead<Stopped>>,
        cancelled: &(dyn Fn() -> bool + Sync),
        observe: &(dyn Fn(&PackagePreparationProgress) + Sync),
    ) -> Result<Updated<Stopped>, String> {
        let Some(_hold) = self.hold(id, cancelled) else {
            return Ok(Updated::Cancelled);
        };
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
        let addons = self.addons.remember(id);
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
                let moved = take_release_detection(self.records.as_ref(), &before, &read.detection)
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
        // The installation plays from the new folder from here on. A fix
        // applied to the version before stays in its folder.
        if let Err(error) = self.fixes.replaced(id, &old.destination_root) {
            log::warn!(target: "dla::update", "event=update_fix_not_dropped installation_id={} error={error}", id.0);
        }
        // Add-ons stay there too. Those that provably fit go into the new
        // folder before the launcher's translation and cheats go over them;
        // the game's card offers the others.
        self.addons.replaced(id, &old.destination_root);
        self.addons.put_back(id, addons);
        let problems = self.carry.put_in(id, &carried, true, &now);
        for problem in &problems {
            log::warn!(target: "dla::update", "event=update_carry_over installation_id={} problem={problem}", id.0);
        }
        // The work may be an add-on itself, with its old files in a game.
        self.addons.addon_unpacked_again(id);
        let (keep, review) = ending(
            release.keep_old,
            &carried,
            problems,
            prepared.preferred_action.is_some(),
        );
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
        Ok(review.map_or(Updated::Installed, Updated::NeedsReview))
    }
}

impl GameUpdates {
    /// Waits until no fix job and no command holds the installation, then
    /// holds it alone for the update; `None` when the update was stopped
    /// meanwhile.
    fn hold(&self, id: &InstallationId, cancelled: &(dyn Fn() -> bool + Sync)) -> Option<FileHold> {
        self.jobs.hold_when_free(id, FileJob::Update, cancelled)
    }
}

/// Gives the installed work what was read about the new release. The status
/// follows that detection and the work's own overrides, as every read of
/// the record checks.
fn take_release_detection(
    records: &dyn InstallationStore,
    before: &Installation,
    detection: &InstallationDetection,
) -> Result<(), InstallationLibraryError> {
    records.replace_detection(
        &before.id,
        detection,
        review_status(detection, &before.overrides, before.platform),
        &dla_sqlite::current_timestamp(),
    )
}

/// How an update ends once the installation plays from the new version:
/// whether the folder of the version before stays, and what the player is
/// asked to look at. Saves the launcher cannot find, and whatever could not
/// be carried over, are only in that folder, so it stays whatever the player
/// chose.
fn ending(
    keep_old: bool,
    carried: &Carried,
    problems: Vec<String>,
    start_known: bool,
) -> (bool, Option<String>) {
    let keep = keep_old || !carried.finds_saves || !problems.is_empty();
    let mut review = problems;
    if !start_known {
        review.push("the launcher could not tell which program starts the new version".to_owned());
    }
    (keep, (!review.is_empty()).then(|| review.join("; ")))
}

#[cfg(test)]
mod tests {
    use dla_domain::{
        installation::{
            CatalogIdentity, InstallationOverrides, InstallationPlatform, InstallationStatus,
            ManualCatalogIdentity,
        },
        scanner::ScanMatchConfidence,
    };
    use dla_sqlite::SqliteLibraryStore;

    use super::*;

    fn named(work_code: &str) -> Option<CatalogIdentity> {
        Some(CatalogIdentity {
            work_code: work_code.to_owned(),
            confidence: ScanMatchConfidence::Strong,
            reason_codes: vec!["code_in_filename".to_owned()],
        })
    }

    fn detection(catalog_identity: Option<CatalogIdentity>) -> InstallationDetection {
        InstallationDetection {
            source_scan_session_id: None,
            catalog_identity,
            suggested_status: InstallationStatus::Ready,
            content_items: Vec::new(),
            launch_candidates: Vec::new(),
            package_inspection: None,
        }
    }

    #[test]
    fn the_release_read_gives_the_work_the_status_its_detection_and_overrides_give() {
        let folder = tempfile::tempdir().expect("temp folder");
        let store =
            SqliteLibraryStore::open(&folder.path().join("library.sqlite")).expect("library store");
        let cases = [
            (
                "code-only-on-the-old-archives",
                named("RJ09999999"),
                None,
                None,
                InstallationStatus::Ready,
                InstallationStatus::NeedsReview,
            ),
            (
                "code-only-on-the-new-archives",
                None,
                None,
                named("RJ09999999"),
                InstallationStatus::NeedsReview,
                InstallationStatus::Ready,
            ),
            (
                "chosen-as-unknown",
                None,
                Some(ManualCatalogIdentity::Unidentified),
                None,
                InstallationStatus::Ready,
                InstallationStatus::Ready,
            ),
        ];
        for (id, installed, chosen, released, status_before, _) in &cases {
            let overrides = InstallationOverrides {
                catalog_identity: chosen.clone(),
                ..InstallationOverrides::default()
            };
            let detection_before = detection(installed.clone());
            let installation = Installation {
                id: InstallationId((*id).to_owned()),
                scan_root_id: None,
                root_path: format!("/library/{id}"),
                platform: InstallationPlatform::Windows,
                status: review_status(&detection_before, &overrides, InstallationPlatform::Windows),
                detection: detection_before,
                overrides,
                discovered_at: "2026-12-08T00:00:00Z".to_owned(),
                updated_at: "2026-12-08T00:00:00Z".to_owned(),
            };
            assert_eq!(installation.status, *status_before, "{id}");
            store.create(&installation).expect("create the work");
            let before = store
                .read(&installation.id)
                .expect("read the work")
                .expect("the work");

            take_release_detection(&store, &before, &detection(released.clone()))
                .expect("take the release detection");
        }

        let listed = store.list().expect("list the Library");
        assert_eq!(listed.len(), cases.len());
        for (id, .., status_after) in cases {
            let after = store
                .read(&InstallationId(id.to_owned()))
                .expect("read the work after the update")
                .expect("the work");
            assert_eq!(after.status, status_after, "{id}");
            assert!(
                listed
                    .iter()
                    .any(|listed| listed.id == after.id && listed.status == status_after),
                "{id}"
            );
        }
    }

    fn carried(finds_saves: bool) -> Carried {
        Carried {
            finds_saves,
            ..Carried::default()
        }
    }

    #[test]
    fn deletes_the_version_before_only_when_everything_was_carried_over() {
        assert_eq!(
            ending(false, &carried(true), Vec::new(), true),
            (false, None)
        );
        assert_eq!(ending(true, &carried(true), Vec::new(), true), (true, None));
        assert_eq!(
            ending(false, &carried(false), Vec::new(), true),
            (true, None)
        );
    }

    #[test]
    fn keeps_the_version_before_and_asks_for_review_when_carrying_over_failed() {
        let problems = vec![
            "the saves were not copied in: disk full".to_owned(),
            "cheats were not turned on again: no sheet".to_owned(),
        ];
        assert_eq!(
            ending(false, &carried(true), problems, true),
            (
                true,
                Some(
                    "the saves were not copied in: disk full; cheats were not turned on again: no sheet"
                        .to_owned()
                )
            )
        );
    }

    #[test]
    fn names_an_unknown_start_program_after_the_carry_over_problems() {
        let (keep, review) = ending(
            false,
            &carried(true),
            vec!["translation was not turned on again: offline".to_owned()],
            false,
        );
        assert!(keep);
        assert_eq!(
            review.as_deref(),
            Some(
                "translation was not turned on again: offline; the launcher could not tell which program starts the new version"
            )
        );
        assert_eq!(
            ending(false, &carried(true), Vec::new(), false),
            (
                false,
                Some("the launcher could not tell which program starts the new version".to_owned())
            )
        );
    }
}

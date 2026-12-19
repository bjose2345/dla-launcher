//! The download service with the real transfer on real folders, beside a
//! Library that keeps a work's archives in its staging folder: a download
//! whose unpack failed and that the player then installed from the Library,
//! keeping the archives for Repair. The installer stands in for the scan and
//! unpack and writes the Library entry when the real one does: after the
//! archives are read, before anything is unpacked.

use std::{
    collections::{BTreeMap, VecDeque},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use dla_application::{
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    delivery::{
        DeliveryControl, DeliveryError, DeliveryLocator, DeliveryProgressSink, DeliveryService,
        DeliveryStore, InstallFolderStore, InstallProgress, JobReading, LibraryStagedFiles,
        LocalInstallOutcome, LocalInstaller, ReleaseLookup, StagedFilesInUse, job_staging_folder,
        staging_folder,
    },
    installation::{InstallationLibraryError, InstallationStore},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
};
use dla_domain::{
    CatalogRomContents, CatalogWorkDetail,
    delivery::{
        DeliveryArchive, DeliveryJob, DeliveryJobId, DeliveryPhase, DeliveryProblem,
        DeliveryProgress, DeliveryStatus, GameUpdateRequest,
    },
    installation::{
        Installation, InstallationDetection, InstallationId, InstallationOverrides,
        InstallationPlatform, InstallationStatus, RelativePath,
    },
    package::{
        ArchiveRetentionPolicy, PackageSourceSet, PackageSourceSetKind,
        PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    scanner::ScanEntryId,
};
use sha2::{Digest, Sha256};

use crate::{FileTransfer, PART_SUFFIX, service_tests::FakeService};

const WORK: &str = "RJ01234567";
const ARCHIVE: &str = "RJ01234567.zip";
const NOW: &str = "2026-12-17T10:00:00Z";
/// When the installer reads archives, after every job here was queued.
const READ_AT: &str = "2026-12-17T10:05:00Z";

fn release(seed: u8) -> Vec<u8> {
    (0..1000u32)
        .map(|n| (n as u8).wrapping_mul(seed).wrapping_add(seed))
        .collect()
}

fn sha256(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

struct Catalog;

impl CatalogReader for Catalog {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        unreachable!()
    }
    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        unreachable!()
    }
    fn read(&self, _: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        Ok(None)
    }
    fn read_rom_contents(
        &self,
        _: &str,
        _: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        Ok(None)
    }
}

#[derive(Default)]
struct Store(Mutex<BTreeMap<DeliveryJobId, DeliveryJob>>);

impl DeliveryStore for Store {
    fn list_delivery_jobs(&self) -> Result<Vec<DeliveryJob>, DeliveryError> {
        Ok(self.0.lock().unwrap().values().cloned().collect())
    }
    fn save_delivery_job(&self, job: &DeliveryJob) -> Result<(), DeliveryError> {
        self.0.lock().unwrap().insert(job.id.clone(), job.clone());
        Ok(())
    }
    fn remove_delivery_job(&self, id: &DeliveryJobId) -> Result<(), DeliveryError> {
        self.0.lock().unwrap().remove(id);
        Ok(())
    }
}

struct Folders;

impl InstallFolderStore for Folders {
    fn read_install_folder(&self, _: &str) -> Result<Option<String>, DeliveryError> {
        Ok(None)
    }
    fn save_install_folder(&self, _: &str, _: &str, _: &str) -> Result<(), DeliveryError> {
        Ok(())
    }
}

/// Finds each archive on the stand-in by its SHA-256.
#[derive(Default)]
struct Locator(Mutex<BTreeMap<String, String>>);

impl DeliveryLocator for Locator {
    fn locate(
        &self,
        lookup: &ReleaseLookup<'_>,
        _: &dyn DeliveryControl,
    ) -> Result<Vec<String>, DeliveryError> {
        let known = self.0.lock().unwrap();
        Ok(lookup
            .archives
            .iter()
            .map(|archive| known[&archive.sha256].clone())
            .collect())
    }
}

#[derive(Clone, Copy)]
enum Outcome {
    /// The unpack failed: the work stays in the Library as its archives.
    UnpackFailed,
    /// Unpacked; the archives go once the installation is in place.
    Installed,
    /// The unpack stopped: paused, cancelled, or failed.
    Stopped(fn() -> DeliveryError),
    /// Unpacked and in place, the archives gone, and then the launcher
    /// closed before the job could say so.
    InPlaceThenClosed,
}

/// Stands in for the scan and unpack, and checks what it is handed: the
/// job's own archives, alone in their folder.
struct Unpacker {
    library: Arc<Library>,
    outcomes: Mutex<VecDeque<Outcome>>,
    folders: Mutex<Vec<String>>,
    /// Each reading: the entry, and whether it was new to the Library.
    reads: Mutex<Vec<(InstallationId, bool)>>,
    /// Entries finished without a reading, being unpacked already.
    finished: Mutex<Vec<InstallationId>>,
}

impl LocalInstaller for Unpacker {
    fn install(
        &self,
        _: &str,
        staging_folder: &str,
        _: &str,
        archives: &[DeliveryArchive],
        update: Option<&GameUpdateRequest>,
        reading: &dyn JobReading,
        control: &dyn DeliveryControl,
        _: InstallProgress<'_>,
    ) -> Result<LocalInstallOutcome, DeliveryError> {
        control.check()?;
        if let Some(made) = reading.made()
            && self.library.unpacked(&made).is_some()
        {
            self.finished.lock().unwrap().push(made.clone());
            return Ok(LocalInstallOutcome::Installed(made));
        }
        // The scan finds the job's own archives, alone in their folder, or
        // the download is not recognised.
        let mut present = fs::read_dir(staging_folder)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        present.sort();
        let mut own = archives
            .iter()
            .map(|archive| archive.file_name.clone())
            .collect::<Vec<_>>();
        own.sort();
        let whole = present == own
            && archives.iter().all(|archive| {
                fs::read(Path::new(staging_folder).join(&archive.file_name))
                    .is_ok_and(|data| sha256(&data) == archive.sha256)
            });
        if !whole {
            return Err(DeliveryError::problem(
                DeliveryProblem::Install,
                "the downloaded archives were not recognised",
            ));
        }
        self.folders.lock().unwrap().push(staging_folder.to_owned());
        // The entry of a scanned folder is named after the folder.
        let read = InstallationId(format!(
            "installation-{}",
            Path::new(staging_folder)
                .file_name()
                .unwrap()
                .to_string_lossy()
        ));
        let added = self.library.record_reading(&read, staging_folder);
        reading.read(&read, added)?;
        self.reads.lock().unwrap().push((read.clone(), added));
        // An update gives what it read to the installed work and takes the
        // entry out again before it unpacks.
        let target = match update {
            Some(update) => {
                self.library.remove(&read);
                update.installation_id.clone()
            }
            None => read,
        };
        let in_place = || {
            self.library.unpack(unpacked(&target));
            for archive in archives {
                fs::remove_file(Path::new(staging_folder).join(&archive.file_name)).unwrap();
            }
        };
        let outcome = self
            .outcomes
            .lock()
            .unwrap()
            .pop_front()
            .expect("an outcome");
        match outcome {
            Outcome::UnpackFailed => Ok(LocalInstallOutcome::NeedsReview(
                target,
                "the archive could not be unpacked".to_owned(),
            )),
            Outcome::Installed => {
                in_place();
                Ok(LocalInstallOutcome::Installed(target))
            }
            Outcome::Stopped(then) => Err(then()),
            Outcome::InPlaceThenClosed => {
                in_place();
                Err(DeliveryError::Paused)
            }
        }
    }
}

/// Lets every step pass, or stops the job once `after` checks have passed.
struct Control {
    checks: AtomicUsize,
    after: usize,
    then: fn() -> DeliveryError,
}

impl Control {
    fn go() -> Self {
        Self::stop_after(usize::MAX, || DeliveryError::Paused)
    }

    fn stop_after(after: usize, then: fn() -> DeliveryError) -> Self {
        Self {
            checks: AtomicUsize::new(0),
            after,
            then,
        }
    }
}

impl DeliveryControl for Control {
    fn check(&self) -> Result<(), DeliveryError> {
        match self.checks.fetch_add(1, Ordering::SeqCst) >= self.after {
            true => Err((self.then)()),
            false => Ok(()),
        }
    }
}

#[derive(Default)]
struct Sink(Mutex<Vec<DeliveryProgress>>);

impl DeliveryProgressSink for Sink {
    fn publish(&self, progress: &DeliveryProgress) {
        self.0.lock().unwrap().push(progress.clone());
    }
    fn job_saved(&self, _: &DeliveryJob) {}
}

/// The Library's records, which the real rule reads.
#[derive(Default)]
struct Library {
    installations: Mutex<Vec<Installation>>,
    prepared: Mutex<Vec<PreparedPackageInstallation>>,
    unreadable: AtomicBool,
}

impl Library {
    fn holds(&self, installation: Installation) {
        let mut installations = self.installations.lock().unwrap();
        installations.retain(|held| held.id != installation.id);
        installations.push(installation);
    }

    /// Records a reading of `root` as the scan does: a new entry, or the
    /// one there already with what the player did to it. Returns whether it
    /// is new.
    fn record_reading(&self, id: &InstallationId, root: &str) -> bool {
        let added = self.entry(id).is_none();
        if added {
            self.holds(installation(&id.0, root));
        }
        added
    }

    fn entry(&self, id: &InstallationId) -> Option<Installation> {
        self.installations
            .lock()
            .unwrap()
            .iter()
            .find(|installation| &installation.id == id)
            .cloned()
    }

    fn unpack(&self, prepared: PreparedPackageInstallation) {
        let mut packages = self.prepared.lock().unwrap();
        packages.retain(|held| held.installation_id != prepared.installation_id);
        packages.push(prepared);
    }

    fn unpacked(&self, id: &InstallationId) -> Option<PreparedPackageInstallation> {
        self.prepared
            .lock()
            .unwrap()
            .iter()
            .find(|prepared| &prepared.installation_id == id)
            .cloned()
    }

    fn remove(&self, id: &InstallationId) {
        self.installations
            .lock()
            .unwrap()
            .retain(|installation| &installation.id != id);
        self.prepared
            .lock()
            .unwrap()
            .retain(|prepared| &prepared.installation_id != id);
    }

    fn entries(&self) -> Vec<String> {
        let mut ids = self
            .installations
            .lock()
            .unwrap()
            .iter()
            .map(|installation| installation.id.0.clone())
            .collect::<Vec<_>>();
        ids.sort();
        ids
    }
}

impl InstallationStore for Library {
    fn create(&self, _: &Installation) -> Result<(), InstallationLibraryError> {
        unreachable!()
    }
    fn create_or_refresh(
        &self,
        _: &Installation,
    ) -> Result<Installation, InstallationLibraryError> {
        unreachable!()
    }
    fn read(&self, id: &InstallationId) -> Result<Option<Installation>, InstallationLibraryError> {
        Ok(self.entry(id))
    }
    fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
        if self.unreadable.load(Ordering::SeqCst) {
            return Err(InstallationLibraryError::persistence(
                "the database is locked",
            ));
        }
        Ok(self.installations.lock().unwrap().clone())
    }
    fn replace_detection(
        &self,
        _: &InstallationId,
        _: &InstallationDetection,
        _: InstallationStatus,
        _: &str,
    ) -> Result<(), InstallationLibraryError> {
        unreachable!()
    }
    fn replace_overrides(
        &self,
        _: &InstallationId,
        _: &InstallationOverrides,
        _: InstallationStatus,
        _: &str,
    ) -> Result<(), InstallationLibraryError> {
        unreachable!()
    }
}

impl PackagePreparationStore for Library {
    fn read_prepared_package(
        &self,
        id: &InstallationId,
    ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
        Ok(self.unpacked(id))
    }
    fn save_prepared_package(
        &self,
        _: &PreparedPackageInstallation,
    ) -> Result<(), PackagePreparationError> {
        unreachable!()
    }
}

/// The real rule, and the Library's removal as the SQLite store makes it:
/// only an entry never unpacked that the player left as the scan made it.
struct Uses {
    library: Arc<Library>,
    rule: LibraryStagedFiles,
}

impl StagedFilesInUse for Uses {
    fn staged_files_in_use(
        &self,
        except: Option<&InstallationId>,
    ) -> Result<Vec<String>, DeliveryError> {
        self.rule.staged_files_in_use(except)
    }

    fn forget_reading(&self, id: &InstallationId) -> Result<bool, DeliveryError> {
        let Some(entry) = self.library.entry(id) else {
            return Ok(false);
        };
        if self.library.unpacked(id).is_some()
            || entry.overrides != InstallationOverrides::default()
        {
            return Ok(false);
        }
        self.library.remove(id);
        Ok(true)
    }

    fn reading_in(
        &self,
        folder: &str,
        since: &str,
    ) -> Result<Option<InstallationId>, DeliveryError> {
        self.rule.reading_in(folder, since)
    }
}

struct World {
    _root: tempfile::TempDir,
    receiver: FakeService,
    install: String,
    usual: String,
    service: DeliveryService,
    store: Arc<Store>,
    locator: Arc<Locator>,
    unpacker: Arc<Unpacker>,
    library: Arc<Library>,
    sink: Sink,
}

impl World {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let install = root.path().join("games");
        fs::create_dir_all(&install).unwrap();
        let install = install
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        let receiver = FakeService::start();
        let store = Arc::new(Store::default());
        let locator = Arc::new(Locator::default());
        let library = Arc::new(Library::default());
        let unpacker = Arc::new(Unpacker {
            library: library.clone(),
            outcomes: Mutex::new(VecDeque::new()),
            folders: Mutex::new(Vec::new()),
            reads: Mutex::new(Vec::new()),
            finished: Mutex::new(Vec::new()),
        });
        let service = DeliveryService::new(
            Arc::new(Catalog),
            store.clone(),
            Arc::new(Folders),
            locator.clone(),
            Arc::new(FileTransfer::with_range_bytes(receiver.client(), 64)),
            unpacker.clone(),
            Arc::new(Uses {
                library: library.clone(),
                rule: LibraryStagedFiles::new(library.clone(), library.clone()),
            }),
        );
        Self {
            usual: staging_folder(&install, WORK),
            _root: root,
            receiver,
            install,
            service,
            store,
            locator,
            unpacker,
            library,
            sink: Sink::default(),
        }
    }

    /// A release of the work on the stand-in, under the archive's one name.
    fn publish(&self, month: &str, data: &[u8]) {
        let remote = format!("/dlsite/{month}/{ARCHIVE}");
        self.receiver.put(&remote, data);
        self.locator.0.lock().unwrap().insert(sha256(data), remote);
    }

    /// Stores a queued job for the release, as Download or, for an
    /// installed work, the update notice would.
    fn queue(&self, id: &str, data: &[u8], update: Option<&InstallationId>) -> DeliveryJobId {
        let job = DeliveryJob {
            id: DeliveryJobId(id.to_owned()),
            work_code: WORK.to_owned(),
            release_date: "2026-01-09".to_owned(),
            version: String::new(),
            update_date: String::new(),
            archives: vec![DeliveryArchive {
                file_name: ARCHIVE.to_owned(),
                size: data.len() as u64,
                sha256: sha256(data),
                remote_path: None,
                complete: false,
            }],
            install_folder: self.install.clone(),
            status: DeliveryStatus::Queued,
            received_bytes: 0,
            problem: None,
            detail: None,
            installation_id: None,
            update: update.map(|installation| GameUpdateRequest {
                installation_id: installation.clone(),
                keep_old: false,
            }),
            own_folder: false,
            reading: None,
            created_at: NOW.to_owned(),
            updated_at: NOW.to_owned(),
        };
        self.store.save_delivery_job(&job).unwrap();
        job.id
    }

    fn will(&self, outcome: Outcome) {
        self.unpacker.outcomes.lock().unwrap().push_back(outcome);
    }

    fn run(&self, id: &DeliveryJobId, control: &Control) -> DeliveryJob {
        self.service
            .run(id, control, &self.sink, &|| NOW.to_owned())
            .unwrap()
    }

    fn stored(&self, id: &DeliveryJobId) -> Option<DeliveryJob> {
        self.store.0.lock().unwrap().get(id).cloned()
    }

    /// What a closed launcher leaves of a job: its stored status.
    fn crash_with(&self, id: &DeliveryJobId, status: DeliveryStatus) {
        let mut job = self.stored(id).unwrap();
        job.status = status;
        self.store.save_delivery_job(&job).unwrap();
    }

    fn folder_of(&self, id: &DeliveryJobId) -> String {
        job_staging_folder(&self.stored(id).unwrap())
    }

    fn files_in(&self, folder: &str) -> Vec<String> {
        let mut names = fs::read_dir(folder)
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_else(|_| Vec::new());
        names.sort();
        names
    }

    fn staging_folders(&self) -> Vec<String> {
        self.files_in(
            &Path::new(&self.install)
                .join(".dla-downloads")
                .to_string_lossy(),
        )
    }

    fn downloads(&self) -> usize {
        self.receiver.requests("/v1/file")
    }

    /// The first bytes the transfer reported as held while receiving.
    fn first_received(&self) -> Option<u64> {
        self.sink
            .0
            .lock()
            .unwrap()
            .iter()
            .find(|progress| progress.phase == DeliveryPhase::Receiving)
            .map(|progress| progress.received_bytes)
    }

    /// A download whose unpack failed, then installed from the Library with
    /// its archive kept for Repair: the entry, and the archive's path.
    fn kept_in_the_usual_folder(&self, data: &[u8]) -> (InstallationId, PathBuf) {
        let first = self.queue("first", data, None);
        self.will(Outcome::UnpackFailed);
        assert_eq!(
            self.run(&first, &Control::go()).status,
            DeliveryStatus::NeedsReview
        );
        let kept = InstallationId(format!("installation-{WORK}"));
        self.library.unpack(kept_sources(
            &kept,
            &Path::new(&self.install).join("Work").to_string_lossy(),
        ));
        (kept, Path::new(&self.usual).join(ARCHIVE))
    }

    /// Repair and the health check read the archive at the entry's root
    /// under the name its package recorded.
    fn source_of(&self, kept: &InstallationId) -> Vec<u8> {
        let entry = self.library.entry(kept).unwrap();
        let prepared = self.library.unpacked(kept).unwrap();
        assert!(!prepared.sources_deleted);
        fs::read(
            Path::new(&entry.root_path).join(prepared.source_set.volumes[0].relative_path.as_str()),
        )
        .unwrap()
    }

    /// An installed work elsewhere, its archives gone, to update.
    fn installed_elsewhere(&self) -> InstallationId {
        let installed = InstallationId("installed".to_owned());
        self.library.holds(installation(
            &installed.0,
            &Path::new(&self.install).join("Elsewhere").to_string_lossy(),
        ));
        self.library.unpack(unpacked(&installed));
        installed
    }
}

fn relative(value: &str) -> RelativePath {
    RelativePath::parse(value).unwrap()
}

/// A reading as the scan leaves it: never unpacked, and what it holds is
/// the archives at its root.
fn installation(id: &str, root: &str) -> Installation {
    Installation {
        id: InstallationId(id.to_owned()),
        scan_root_id: None,
        root_path: root.to_owned(),
        platform: InstallationPlatform::Windows,
        status: InstallationStatus::NeedsReview,
        detection: InstallationDetection {
            source_scan_session_id: None,
            catalog_identity: None,
            suggested_status: InstallationStatus::NeedsReview,
            content_items: Vec::new(),
            launch_candidates: Vec::new(),
            package_inspection: None,
        },
        overrides: InstallationOverrides::default(),
        discovered_at: READ_AT.to_owned(),
        updated_at: READ_AT.to_owned(),
    }
}

/// Unpacked, with its archives kept for Repair.
fn kept_sources(id: &InstallationId, destination: &str) -> PreparedPackageInstallation {
    PreparedPackageInstallation {
        installation_id: id.clone(),
        destination_root: destination.to_owned(),
        content_root: None,
        preferred_action: None,
        source_set: PackageSourceSet {
            kind: PackageSourceSetKind::SingleArchive,
            volumes: vec![SourceArtifact {
                scan_entry_id: ScanEntryId("entry-archive".to_owned()),
                kind: SourceArtifactKind::Archive,
                relative_path: relative(ARCHIVE),
                size_bytes: Some(1000),
                sha256: None,
            }],
        },
        archive_retention: ArchiveRetentionPolicy::Keep,
        sources_deleted: false,
        source_cleanup_error: None,
        installed_file_count: 1,
        installed_bytes: 1000,
        prepared_at: NOW.to_owned(),
        version: None,
        inner_unpack: None,
    }
}

/// Unpacked by a download, its archives deleted.
fn unpacked(id: &InstallationId) -> PreparedPackageInstallation {
    PreparedPackageInstallation {
        destination_root: "/games/Work".to_owned(),
        archive_retention: ArchiveRetentionPolicy::DeleteAfterVerifiedInstall,
        sources_deleted: true,
        ..kept_sources(id, "")
    }
}

#[derive(Clone, Copy, Debug)]
enum CutShort {
    /// The launcher closed, which pauses the download.
    Closed,
    /// The launcher crashed; the next start queues the download again.
    Crashed,
    /// Something failed; the player tries again.
    Failed,
}

impl CutShort {
    const ALL: [CutShort; 3] = [CutShort::Closed, CutShort::Crashed, CutShort::Failed];

    fn stop(self) -> Outcome {
        match self {
            CutShort::Failed => Outcome::Stopped(|| {
                DeliveryError::problem(DeliveryProblem::Install, "the library is busy")
            }),
            CutShort::Closed | CutShort::Crashed => Outcome::Stopped(|| DeliveryError::Paused),
        }
    }

    /// Brings the job back as the launcher would, ready to run.
    fn come_back(self, world: &World, job: &DeliveryJobId) {
        match self {
            CutShort::Crashed => {
                world.crash_with(job, DeliveryStatus::Installing);
                assert_eq!(world.service.reconcile_after_restart(NOW).unwrap(), 1);
            }
            CutShort::Closed | CutShort::Failed => {
                world.service.resume(job, NOW).unwrap();
            }
        }
    }
}

/// The cases a download can be in: a plain download or an update, in the
/// work's usual folder or, beside an archive the Library keeps there, in a
/// folder of its own.
fn every_case(
    test: impl Fn(&World, &[u8], Option<&InstallationId>, Option<&(InstallationId, PathBuf)>, &str),
) {
    for update in [false, true] {
        for beside_kept in [false, true] {
            let world = World::new();
            let kept_release = release(7);
            let data = release(11);
            world.publish("2026-01", &kept_release);
            world.publish("2026-12", &data);
            let kept = beside_kept.then(|| world.kept_in_the_usual_folder(&kept_release));
            let target = match (update, &kept) {
                (false, _) => None,
                (true, Some((kept, _))) => Some(kept.clone()),
                (true, None) => Some(world.installed_elsewhere()),
            };
            let case = format!("update {update}, beside a kept archive {beside_kept}");
            test(&world, &data, target.as_ref(), kept.as_ref(), &case);
            // Until an update unpacked over it, the work keeps its archive.
            if let Some((kept, path)) = &kept {
                assert!(world.library.entry(kept).is_some(), "{case}");
                if !world.library.unpacked(kept).unwrap().sources_deleted {
                    assert_eq!(fs::read(path).unwrap(), kept_release, "{case}");
                }
            }
        }
    }
}

#[test]
fn an_unpack_cut_short_goes_on_with_the_entry_the_job_read() {
    for cut in CutShort::ALL {
        every_case(|world, data, update, kept, case| {
            let case = format!("{case}, {cut:?}");
            let before = world.library.entries();
            let job = world.queue("job", data, update);
            world.will(cut.stop());
            let stopped = world.run(&job, &Control::go());
            assert_ne!(stopped.status, DeliveryStatus::Installed, "{case}");
            let folder = world.folder_of(&job);
            assert_eq!(stopped.own_folder, kept.is_some(), "{case}");
            let read = stopped.reading.clone().expect("the job keeps its entry");
            assert_eq!(world.files_in(&folder), [ARCHIVE], "{case}");
            let downloads = world.downloads();

            cut.come_back(world, &job);
            world.will(Outcome::Installed);
            let done = world.run(&job, &Control::go());
            assert_eq!(done.status, DeliveryStatus::Installed, "{case}");
            assert_eq!(
                world.downloads(),
                downloads,
                "{case}: nothing downloaded again"
            );
            assert_eq!(world.folder_of(&job), folder, "{case}: the same folder");
            let reads = world.unpacker.reads.lock().unwrap().clone();
            let reads = &reads[reads.len() - 2..];
            assert_eq!(reads[0], (read.clone(), true), "{case}");
            // An update took its entry out before unpacking; a download reads
            // the same entry again.
            assert_eq!(reads[1], (read.clone(), update.is_some()), "{case}");
            let mut expected = before.clone();
            if update.is_none() {
                expected.push(read.0.clone());
                expected.sort();
                assert!(world.library.unpacked(&read).is_some(), "{case}");
            }
            assert_eq!(world.library.entries(), expected, "{case}: one entry");
            assert!(!Path::new(&folder).exists(), "{case}");
            if let Some((kept, _)) = kept
                && update.is_none()
            {
                assert_eq!(world.source_of(kept), release(7), "{case}");
            }
        });
    }
}

#[test]
fn cancelling_an_unpack_cut_short_deletes_its_archives_and_its_entry() {
    for cut in CutShort::ALL {
        for cut_short_cancel in [false, true] {
            every_case(|world, data, update, kept, case| {
                let case = format!("{case}, {cut:?}, cancel cut short {cut_short_cancel}");
                let before = world.library.entries();
                let job = world.queue("job", data, update);
                world.will(cut.stop());
                world.run(&job, &Control::go());
                let folder = world.folder_of(&job);
                if cut_short_cancel {
                    world.crash_with(&job, DeliveryStatus::Cancelled);
                    world.service.reconcile_after_restart(NOW).unwrap();
                } else {
                    if let CutShort::Crashed = cut {
                        cut.come_back(world, &job);
                    }
                    world.service.cancel(&job, NOW).unwrap();
                }
                assert!(world.stored(&job).is_none(), "{case}");
                assert!(!Path::new(&folder).exists(), "{case}");
                assert_eq!(world.library.entries(), before, "{case}: no entry left");
                assert_eq!(
                    world.staging_folders(),
                    kept.map(|_| vec![WORK.to_owned()]).unwrap_or_default(),
                    "{case}"
                );
                if let Some((kept, _)) = kept {
                    assert_eq!(world.source_of(kept), release(7), "{case}");
                }
            });
        }
    }
}

#[test]
fn cancelling_while_it_unpacks_deletes_its_archives_and_its_entry() {
    every_case(|world, data, update, kept, case| {
        let before = world.library.entries();
        let job = world.queue("job", data, update);
        world.will(Outcome::Stopped(|| DeliveryError::Cancelled));
        let folder = job_staging_folder(&DeliveryJob {
            own_folder: kept.is_some(),
            ..world.stored(&job).unwrap()
        });
        assert_eq!(
            world.run(&job, &Control::go()).status,
            DeliveryStatus::Cancelled,
            "{case}"
        );
        assert!(world.stored(&job).is_none(), "{case}");
        assert!(!Path::new(&folder).exists(), "{case}");
        assert_eq!(world.library.entries(), before, "{case}");
    });
}

#[test]
fn a_job_cut_short_once_the_work_was_in_place_only_ends() {
    every_case(|world, data, update, _, case| {
        let job = world.queue("job", data, update);
        world.will(Outcome::InPlaceThenClosed);
        world.run(&job, &Control::go());
        world.crash_with(&job, DeliveryStatus::Installing);
        world.service.reconcile_after_restart(NOW).unwrap();
        let downloads = world.downloads();
        let reads = world.unpacker.reads.lock().unwrap().len();
        let entries = world.library.entries();

        let done = world.run(&job, &Control::go());
        assert_eq!(world.downloads(), downloads, "{case}");
        assert_eq!(world.library.entries(), entries, "{case}");
        match update {
            // The update's entry left before it unpacked, so nothing tells
            // that the update was made: the folder, its archives gone, is
            // read again and the job fails. Nothing is downloaded and the
            // Library stays as the update left it.
            Some(_) => assert_eq!(done.status, DeliveryStatus::Failed, "{case}"),
            None => {
                assert_eq!(done.status, DeliveryStatus::Installed, "{case}");
                assert_eq!(world.unpacker.reads.lock().unwrap().len(), reads, "{case}");
                assert_eq!(
                    *world.unpacker.finished.lock().unwrap(),
                    [done.reading.clone().unwrap()],
                    "{case}"
                );
            }
        }
    });
}

#[test]
fn a_download_and_a_cancel_leave_nothing_behind() {
    let world = World::new();
    let data = release(3);
    world.publish("2026-12", &data);

    let first = world.queue("first", &data, None);
    world.will(Outcome::Installed);
    assert_eq!(
        world.run(&first, &Control::go()).status,
        DeliveryStatus::Installed
    );
    assert_eq!(
        *world.unpacker.folders.lock().unwrap(),
        [world.usual.as_str()]
    );
    assert!(world.staging_folders().is_empty());
    let entries = world.library.entries();

    let second = world.queue("second", &data, None);
    let stopped = world.run(
        &second,
        &Control::stop_after(3, || DeliveryError::Cancelled),
    );
    assert_eq!(stopped.status, DeliveryStatus::Cancelled);
    assert!(world.stored(&second).is_none());
    assert!(world.staging_folders().is_empty());

    let third = world.queue("third", &data, None);
    assert_eq!(
        world
            .run(&third, &Control::stop_after(3, || DeliveryError::Paused))
            .status,
        DeliveryStatus::Paused
    );
    assert_eq!(
        world.files_in(&world.usual),
        [format!("{}{PART_SUFFIX}", sha256(&data))]
    );
    world.service.cancel(&third, NOW).unwrap();
    assert!(world.stored(&third).is_none());
    assert!(world.staging_folders().is_empty());
    assert_eq!(world.library.entries(), entries);
}

#[test]
fn a_paused_download_stored_before_resumes_where_it_stopped() {
    let world = World::new();
    let data = release(5);
    world.publish("2026-12", &data);
    // Stored by a launcher that knew only the usual folder.
    let paused = world.queue("paused", &data, None);
    world.crash_with(&paused, DeliveryStatus::Paused);
    let stored = serde_json::to_value(world.stored(&paused).unwrap()).unwrap();
    assert!(stored.get("ownFolder").is_none());
    assert!(stored.get("reading").is_none());
    fs::create_dir_all(&world.usual).unwrap();
    fs::write(
        Path::new(&world.usual).join(format!("{}{PART_SUFFIX}", sha256(&data))),
        &data[..600],
    )
    .unwrap();
    // Left over from an older download nothing uses.
    fs::write(Path::new(&world.usual).join("RJ01234567_old.zip"), b"old").unwrap();

    world.service.resume(&paused, NOW).unwrap();
    world.will(Outcome::Installed);
    assert_eq!(
        world.run(&paused, &Control::go()).status,
        DeliveryStatus::Installed
    );
    assert_eq!(world.first_received(), Some(600));
    assert_eq!(
        *world.unpacker.folders.lock().unwrap(),
        [world.usual.as_str()]
    );
    assert!(world.staging_folders().is_empty());
}

#[test]
fn the_archive_the_library_keeps_survives_every_later_download_of_the_work() {
    let world = World::new();
    let kept_release = release(7);
    let newer = release(11);
    assert_ne!(sha256(&kept_release), sha256(&newer));
    world.publish("2026-01", &kept_release);
    world.publish("2026-12", &newer);
    let (kept, kept_file) = world.kept_in_the_usual_folder(&kept_release);
    let repair_reads_its_source = || {
        assert_eq!(world.source_of(&kept), kept_release);
        assert_eq!(world.files_in(&world.usual), [ARCHIVE]);
    };
    repair_reads_its_source();

    // The same work downloaded again, then updated; the newer release has
    // the kept archive's file name and size and another SHA-256.
    for (round, update) in [("again", None), ("update", Some(&kept))] {
        let own = |job: &DeliveryJobId| {
            job_staging_folder(&DeliveryJob {
                own_folder: true,
                ..world.stored(job).unwrap()
            })
        };

        // Cancelled while it waits.
        let waiting = world.queue(&format!("{round}-waiting"), &newer, update);
        world.service.cancel(&waiting, NOW).unwrap();
        assert!(world.stored(&waiting).is_none());
        repair_reads_its_source();

        // Cancelled while it runs.
        let running = world.queue(&format!("{round}-running"), &newer, update);
        let stopped = world.run(
            &running,
            &Control::stop_after(3, || DeliveryError::Cancelled),
        );
        assert_eq!(stopped.status, DeliveryStatus::Cancelled);
        assert!(stopped.own_folder);
        assert!(world.stored(&running).is_none());
        assert_eq!(world.staging_folders(), [WORK]);
        repair_reads_its_source();

        // Cancelled, and the launcher closed before the cancel ended.
        let cut = world.queue(&format!("{round}-cut"), &newer, update);
        world.run(&cut, &Control::stop_after(3, || DeliveryError::Paused));
        let cut_folder = own(&cut);
        assert_eq!(
            world.files_in(&cut_folder),
            [format!("{}{PART_SUFFIX}", sha256(&newer))]
        );
        world.crash_with(&cut, DeliveryStatus::Cancelled);
        world.service.reconcile_after_restart(NOW).unwrap();
        assert!(world.stored(&cut).is_none());
        assert_eq!(world.staging_folders(), [WORK]);
        repair_reads_its_source();

        // Closed while it downloads: the next start queues it again, and it
        // continues in its own folder where it stopped.
        let closed = world.queue(&format!("{round}-closed"), &newer, update);
        world.run(&closed, &Control::stop_after(3, || DeliveryError::Paused));
        let held = world.stored(&closed).unwrap();
        assert!(held.own_folder);
        let part =
            fs::metadata(Path::new(&own(&closed)).join(format!("{}{PART_SUFFIX}", sha256(&newer))))
                .unwrap()
                .len();
        world.crash_with(&closed, DeliveryStatus::Downloading);
        assert_eq!(world.service.reconcile_after_restart(NOW).unwrap(), 1);
        world.sink.0.lock().unwrap().clear();
        world.will(Outcome::Installed);
        assert_eq!(
            world.run(&closed, &Control::go()).status,
            DeliveryStatus::Installed
        );
        assert_eq!(world.first_received(), Some(part));
        assert_eq!(
            world.unpacker.folders.lock().unwrap().last(),
            Some(&own(&closed))
        );
        assert_eq!(world.staging_folders(), [WORK]);
        assert_eq!(fs::read(&kept_file).unwrap(), kept_release);
        if update.is_none() {
            repair_reads_its_source();
        }
    }

    // A downloaded update deletes its archives, so the work no longer keeps
    // the old one; the next download of the work clears it.
    assert!(world.library.unpacked(&kept).unwrap().sources_deleted);
    let after = world.queue("after", &newer, None);
    world.will(Outcome::Installed);
    assert_eq!(
        world.run(&after, &Control::go()).status,
        DeliveryStatus::Installed
    );
    assert_eq!(
        world.unpacker.folders.lock().unwrap().last(),
        Some(&world.usual)
    );
    assert!(!kept_file.exists());
    assert!(world.staging_folders().is_empty());
}

#[test]
fn what_the_player_did_with_the_entry_meanwhile_stays() {
    every_case(|world, data, update, _, case| {
        if update.is_some() {
            return;
        }
        // Looked at in the Library while paused: Cancel leaves the entry
        // and its archives.
        let job = world.queue("reviewed", data, None);
        world.will(CutShort::Closed.stop());
        let read = world.run(&job, &Control::go()).reading.unwrap();
        let folder = world.folder_of(&job);
        let mut entry = world.library.entry(&read).unwrap();
        entry.overrides.reviewed_at = Some(NOW.to_owned());
        world.library.holds(entry);
        world.service.cancel(&job, NOW).unwrap();
        assert!(world.stored(&job).is_none(), "{case}");
        assert!(world.library.entry(&read).is_some(), "{case}");
        assert_eq!(world.files_in(&folder), [ARCHIVE], "{case}");
        world.library.remove(&read);
        fs::remove_dir_all(&folder).unwrap();

        // Installed from the Library while paused, its archive kept: the
        // job only ends, and the archive stays for Repair.
        let job = world.queue("installed", data, None);
        world.will(CutShort::Closed.stop());
        let read = world.run(&job, &Control::go()).reading.unwrap();
        let folder = world.folder_of(&job);
        world.library.unpack(kept_sources(&read, "/games/Work"));
        let downloads = world.downloads();
        world.service.resume(&job, NOW).unwrap();
        let done = world.run(&job, &Control::go());
        assert_eq!(
            (done.status, done.installation_id.as_ref()),
            (DeliveryStatus::Installed, Some(&read)),
            "{case}"
        );
        assert_eq!(world.downloads(), downloads, "{case}");
        assert_eq!(
            world.unpacker.finished.lock().unwrap().last(),
            Some(&read),
            "{case}"
        );
        assert_eq!(world.source_of(&read), data, "{case}");
        assert_eq!(world.folder_of(&job), folder, "{case}");
    });
}

#[test]
fn a_job_that_does_not_know_its_entry_takes_the_one_read_after_it_was_queued() {
    // Paused while unpacking, the entry in the Library and not in the job,
    // as a launcher before jobs kept it leaves it, or one that stopped
    // between the reading and saving it.
    let cut_short = |world: &World, data: &[u8]| {
        let job = world.queue("job", data, None);
        world.will(CutShort::Closed.stop());
        let read = world.run(&job, &Control::go()).reading.unwrap();
        let mut stored = world.stored(&job).unwrap();
        stored.reading = None;
        world.store.save_delivery_job(&stored).unwrap();
        (job, read)
    };

    let world = World::new();
    let data = release(13);
    world.publish("2026-12", &data);
    let (job, read) = cut_short(&world, &data);
    let downloads = world.downloads();
    world.service.resume(&job, NOW).unwrap();
    world.will(Outcome::Installed);
    let done = world.run(&job, &Control::go());
    assert_eq!(done.status, DeliveryStatus::Installed);
    assert_eq!(done.reading, Some(read.clone()));
    assert_eq!(world.downloads(), downloads);
    assert_eq!(world.library.entries(), std::slice::from_ref(&read.0));
    assert!(world.staging_folders().is_empty());

    // Cancelled, the cancel cut short too.
    let world = World::new();
    world.publish("2026-12", &data);
    let (job, _) = cut_short(&world, &data);
    world.crash_with(&job, DeliveryStatus::Cancelled);
    world.service.reconcile_after_restart(NOW).unwrap();
    assert!(world.stored(&job).is_none());
    assert!(world.library.entries().is_empty());
    assert!(world.staging_folders().is_empty());

    // Stopped between its reading and saving it, in a folder of its own.
    let world = World::new();
    world.publish("2026-01", &release(7));
    world.publish("2026-12", &data);
    let (kept, kept_file) = world.kept_in_the_usual_folder(&release(7));
    let (job, read) = cut_short(&world, &data);
    assert!(world.stored(&job).unwrap().own_folder);
    let downloads = world.downloads();
    world.service.resume(&job, NOW).unwrap();
    world.will(Outcome::Installed);
    let done = world.run(&job, &Control::go());
    assert_eq!(done.status, DeliveryStatus::Installed);
    assert_eq!(done.reading, Some(read.clone()));
    assert_eq!(world.downloads(), downloads);
    let mut both = vec![kept.0.clone(), read.0];
    both.sort();
    assert_eq!(world.library.entries(), both);
    assert_eq!(fs::read(&kept_file).unwrap(), release(7));

    // An entry the Library had before the job was queued is not the job's:
    // it keeps its archive, and the job downloads into a folder of its own.
    let world = World::new();
    world.publish("2026-12", &data);
    let (job, read) = cut_short(&world, &data);
    let mut earlier = world.library.entry(&read).unwrap();
    earlier.discovered_at = "2026-12-17T09:00:00Z".to_owned();
    world.library.holds(earlier);
    let downloads = world.downloads();
    world.service.resume(&job, NOW).unwrap();
    world.will(Outcome::Installed);
    let done = world.run(&job, &Control::go());
    assert_eq!(done.status, DeliveryStatus::Installed);
    assert!(done.own_folder);
    assert!(world.downloads() > downloads);
    assert_eq!(world.library.entries().len(), 2);
    assert_eq!(world.files_in(&world.usual), [ARCHIVE]);
}

#[test]
fn nothing_is_deleted_while_the_library_cannot_be_read() {
    let world = World::new();
    let data = release(13);
    world.publish("2026-12", &data);
    let paused = world.queue("paused", &data, None);
    world.run(&paused, &Control::stop_after(3, || DeliveryError::Paused));
    let part = Path::new(&world.usual).join(format!("{}{PART_SUFFIX}", sha256(&data)));
    let held = fs::read(&part).unwrap();

    world.library.unreadable.store(true, Ordering::SeqCst);
    assert!(world.service.cancel(&paused, NOW).is_err());
    let kept = world.stored(&paused).unwrap();
    assert_eq!(
        (kept.status, kept.problem),
        (DeliveryStatus::Failed, Some(DeliveryProblem::Unavailable))
    );
    assert_eq!(fs::read(&part).unwrap(), held);

    world.service.resume(&paused, NOW).unwrap();
    let stopped = world.run(&paused, &Control::go());
    assert_eq!(stopped.status, DeliveryStatus::Failed);
    assert_eq!(fs::read(&part).unwrap(), held);

    world.library.unreadable.store(false, Ordering::SeqCst);
    world.service.cancel(&paused, NOW).unwrap();
    assert!(world.staging_folders().is_empty());
}

#[cfg(unix)]
#[test]
fn clearing_spares_what_the_library_uses_and_never_follows_a_link() {
    use dla_application::delivery::DeliveryTransfer;

    let root = tempfile::tempdir().unwrap();
    let root = root.path().canonicalize().unwrap();
    let outside = root.join("Work");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("save.dat"), b"save").unwrap();
    let staging = root.join(".dla-downloads");
    let work = staging.join(WORK);
    fs::create_dir_all(work.join("Data")).unwrap();
    fs::write(work.join("Data").join("used.bin"), b"used").unwrap();
    fs::write(work.join("Data").join("loose.bin"), b"loose").unwrap();
    fs::write(work.join("loose.txt"), b"loose").unwrap();
    std::os::unix::fs::symlink(&outside, work.join("link")).unwrap();
    std::os::unix::fs::symlink(work.join("Data").join("used.bin"), work.join("used-link")).unwrap();
    let receiver = FakeService::start();
    let transfer = FileTransfer::new(receiver.client());
    let folder = work.to_string_lossy().into_owned();
    let used = work
        .join("Data")
        .join("used.bin")
        .to_string_lossy()
        .into_owned();
    let saved = || assert_eq!(fs::read(outside.join("save.dat")).unwrap(), b"save");

    assert!(
        transfer
            .clear(&folder, &[], std::slice::from_ref(&used))
            .unwrap()
    );
    let names = |path: &Path| {
        let mut names = fs::read_dir(path)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        names.sort();
        names
    };
    assert_eq!(names(&work), ["Data"]);
    assert_eq!(names(&work.join("Data")), ["used.bin"]);
    saved();

    // The folder used as a whole keeps everything; so does a link to it.
    fs::write(work.join("part.dla-part"), b"part").unwrap();
    assert!(
        transfer
            .clear(&folder, &[], std::slice::from_ref(&folder))
            .unwrap()
    );
    assert_eq!(names(&work), ["Data", "part.dla-part"]);
    let linked = root.join("linked");
    std::os::unix::fs::symlink(&work, &linked).unwrap();
    assert!(
        transfer
            .clear(&folder, &[], &[linked.to_string_lossy().into_owned()])
            .unwrap()
    );
    assert_eq!(names(&work), ["Data", "part.dla-part"]);

    // Once nothing uses them, the folder and the staging folder go.
    assert!(!transfer.clear(&folder, &[], &[]).unwrap());
    assert!(!staging.exists());

    // A link in a work folder's place goes as a link.
    fs::create_dir_all(&staging).unwrap();
    std::os::unix::fs::symlink(&outside, &work).unwrap();
    assert!(!transfer.clear(&folder, &[], &[]).unwrap());
    assert!(fs::symlink_metadata(&work).is_err());
    saved();
}

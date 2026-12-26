use std::{
    collections::HashMap,
    sync::{Arc, Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use dla_application::{
    cancellation::CancellationToken,
    scan_changes::ScanChangeService,
    scan_execution::{PreparedScan, ScanExecutionService},
    scanner::{
        PrepareScanRequest, ScanCancellation, ScanIssuePage, ScanIssueRequest, ScanProgressSink,
        ScanRootPreference, ScanRootPreferenceService, ScanSessionView, ScannerError,
    },
};
use dla_domain::scanner::{ScanOptions, ScanProgress, ScanSessionId};
use dla_scanner::ScanAccessRegistry;
use tauri::{AppHandle, Emitter};

#[cfg(desktop)]
use dla_application::scan_changes::ScanChangeRequest;
#[cfg(desktop)]
use dla_application::scanner::{ScanResultPage, ScanResultRequest, ScanRootLocation};
#[cfg(desktop)]
use dla_domain::scanner::ScanPurpose;
#[cfg(desktop)]
use dla_scanner::ApprovedScanRoot;
#[cfg(desktop)]
use std::path::Path;

#[cfg(desktop)]
use crate::operation::CANCELLATION_CHECK;

pub const SCAN_PROGRESS_EVENT: &str = "scanner-progress";

/// How long a scan the user starts waits for a look the launcher took by
/// itself to stop.
const AUTOMATIC_SCAN_YIELD: Duration = Duration::from_secs(10);

pub struct TauriScanProgressSink {
    app: AppHandle,
}

impl TauriScanProgressSink {
    pub fn new(app: AppHandle) -> Self {
        Self { app }
    }
}

impl ScanProgressSink for TauriScanProgressSink {
    fn publish(&self, progress: &ScanProgress) -> Result<(), ScannerError> {
        self.app
            .emit(SCAN_PROGRESS_EVENT, progress)
            .map_err(ScannerError::filesystem)
    }
}

struct ActiveScan {
    cancellation: CancellationToken,
    /// Started by the launcher to look for new works; a scan the user starts
    /// takes its place.
    automatic: bool,
}

/// The one scan the launcher runs at a time.
#[derive(Default)]
struct ScanSlot {
    scans: HashMap<ScanSessionId, ActiveScan>,
    /// A look comparing its folder with the last scan of it, before it has
    /// a session; a scan the user starts stops it.
    checking: Option<CancellationToken>,
}

impl ScanSlot {
    fn is_free(&self) -> bool {
        self.scans.is_empty() && self.checking.is_none()
    }
}

pub struct ScanController {
    service: Arc<ScanExecutionService>,
    #[cfg_attr(mobile, allow(dead_code))]
    changes: Arc<ScanChangeService>,
    access: Arc<ScanAccessRegistry>,
    preferences: Arc<ScanRootPreferenceService>,
    slot: Mutex<ScanSlot>,
    slot_freed: Condvar,
}

impl ScanController {
    pub fn new(
        service: Arc<ScanExecutionService>,
        changes: Arc<ScanChangeService>,
        access: Arc<ScanAccessRegistry>,
        preferences: Arc<ScanRootPreferenceService>,
    ) -> Self {
        Self {
            service,
            changes,
            access,
            preferences,
            slot: Mutex::new(ScanSlot::default()),
            slot_freed: Condvar::new(),
        }
    }

    #[cfg(desktop)]
    pub fn approve_root(&self, path: &Path) -> Result<ApprovedScanRoot, ScannerError> {
        self.access.approve(path)
    }

    pub fn read_root_preference(&self) -> Result<ScanRootPreference, ScannerError> {
        self.preferences.read()
    }

    #[cfg(desktop)]
    pub fn configure_root(&self, path: &Path) -> Result<ScanRootPreference, ScannerError> {
        let approved = self.access.approve(path)?;
        self.preferences.configure(ScanRootLocation {
            platform: approved.platform,
            display_path: approved.display_path,
        })
    }

    pub fn reset_root_preference(&self) -> Result<ScanRootPreference, ScannerError> {
        self.preferences.reset()
    }

    #[cfg(desktop)]
    pub fn approve_preferred_root(&self) -> Result<ApprovedScanRoot, ScannerError> {
        let location = self.preferences.prepare()?;
        self.access.approve(Path::new(&location.display_path))
    }

    /// Starts the scan the user asked for. A look the launcher is taking by
    /// itself gives way to it.
    pub fn start(self: &Arc<Self>, access_handle: String) -> Result<ScanSessionView, ScannerError> {
        let slot = self.claim_slot()?;
        let approved = self.access.describe(&access_handle)?;
        let prepared = self.service.prepare(PrepareScanRequest {
            platform: approved.platform,
            path_key: approved.path_key,
            display_path: approved.display_path,
            access_handle,
            options: ScanOptions::default(),
        })?;
        Ok(self.launch(slot, prepared, false))
    }

    /// Looks for new works in the saved or default folder, as the launcher
    /// does by itself. Nothing starts when that folder is not there, when any
    /// scan holds the slot, when the Scanner's latest scan read another
    /// folder, whose list a look must not replace, or when nothing in the
    /// folder changed since its last complete scan; then nothing is written.
    #[cfg(desktop)]
    pub fn start_automatic(self: &Arc<Self>) -> Result<Option<ScanSessionView>, ScannerError> {
        let Some(location) = self.preferences.existing()? else {
            return Ok(None);
        };
        let checking = CancellationToken::default();
        let (approved, scanned_root) = {
            let mut slot = self.lock_slot()?;
            if !slot.is_free() {
                return Ok(None);
            }
            let approved = match self.access.approve(Path::new(&location.display_path)) {
                Ok(approved) => approved,
                Err(ScannerError::RootUnavailable(_)) => return Ok(None),
                Err(error) => return Err(error),
            };
            let latest = self.service.read_latest()?;
            if latest
                .as_ref()
                .is_some_and(|latest| latest.root.path_key != approved.path_key)
            {
                return Ok(None);
            }
            slot.checking = Some(checking.clone());
            (approved, latest.map(|latest| latest.root.id))
        };
        // The slot is let go while the folder is walked, so a scan the user
        // starts stops the check rather than waiting for it.
        let changed = match scanned_root {
            None => Ok(true),
            Some(root_id) => self.changes.changed(
                &ScanChangeRequest {
                    root_id,
                    access_handle: approved.access_handle.clone(),
                    options: ScanOptions::default(),
                },
                &checking,
            ),
        };
        let mut slot = self.lock_slot()?;
        slot.checking = None;
        self.slot_freed.notify_all();
        match changed {
            Ok(true) if !checking.is_cancelled() => {}
            Ok(false) => {
                log::info!(target: "dla::scanner", "event=scan_look_unchanged");
                return Ok(None);
            }
            Ok(true) | Err(ScannerError::Cancelled | ScannerError::RootUnavailable(_)) => {
                return Ok(None);
            }
            Err(error) => return Err(error),
        }
        let prepared = self.service.prepare(PrepareScanRequest {
            platform: approved.platform,
            path_key: approved.path_key,
            display_path: approved.display_path,
            access_handle: approved.access_handle,
            options: ScanOptions::default(),
        })?;
        Ok(Some(self.launch(slot, prepared, true)))
    }

    /// Scans one folder and waits for the result, taking the single scan slot
    /// as soon as no library scan holds it. Install from DLA and "+ Add" scan
    /// this way; these scans never become the Scanner page's latest scan.
    /// The caller's cancellation and `cancel` both stop it. A look the
    /// launcher takes by itself is waited for, not stopped: stopped part way,
    /// it would leave its folder's last list without the files it had read.
    #[cfg(desktop)]
    pub fn scan_folder_now(
        &self,
        path: &Path,
        cancellation: &dyn ScanCancellation,
    ) -> Result<ScanSessionView, ScannerError> {
        let approved = self.access.approve(path)?;
        let registered = CancellationToken::default();
        let prepared = loop {
            if cancellation.is_cancelled() {
                return Err(ScannerError::InvalidRequest(
                    "the scan was cancelled".to_owned(),
                ));
            }
            let mut slot = self.lock_slot()?;
            if slot.is_free() {
                let prepared = self.service.prepare(PrepareScanRequest {
                    platform: approved.platform.clone(),
                    path_key: approved.path_key.clone(),
                    display_path: approved.display_path.clone(),
                    access_handle: approved.access_handle.clone(),
                    options: ScanOptions {
                        purpose: ScanPurpose::Install,
                        ..ScanOptions::default()
                    },
                })?;
                slot.scans.insert(
                    prepared.session.id.clone(),
                    ActiveScan {
                        cancellation: registered.clone(),
                        automatic: false,
                    },
                );
                break prepared;
            }
            drop(self.slot_freed.wait_timeout(slot, CANCELLATION_CHECK));
        };
        let session_id = prepared.session.id.clone();
        let result = self.service.execute(
            prepared,
            &EitherCancellation {
                caller: cancellation,
                registered: &registered,
            },
        );
        if let Ok(mut slot) = self.slot.lock() {
            slot.scans.remove(&session_id);
            self.slot_freed.notify_all();
        }
        result
    }

    pub fn cancel(&self, session_id: &ScanSessionId) -> Result<bool, ScannerError> {
        let slot = self.lock_slot()?;
        let Some(scan) = slot.scans.get(session_id) else {
            return Ok(false);
        };
        scan.cancellation.cancel();
        log::info!(target: "dla::scanner", "event=scan_cancel_requested session_id={}", session_id.0);
        Ok(true)
    }

    pub fn read_latest(&self) -> Result<Option<ScanSessionView>, ScannerError> {
        self.service.read_latest()
    }

    #[cfg(desktop)]
    pub fn browse_results(
        &self,
        request: ScanResultRequest,
    ) -> Result<ScanResultPage, ScannerError> {
        self.service.browse_results(request)
    }

    pub fn browse_issues(&self, request: ScanIssueRequest) -> Result<ScanIssuePage, ScannerError> {
        self.service.browse_issues(request)
    }

    fn lock_slot(&self) -> Result<MutexGuard<'_, ScanSlot>, ScannerError> {
        self.slot
            .lock()
            .map_err(|error| ScannerError::Persistence(error.to_string()))
    }

    /// The scan slot once it is free. A look the launcher took by itself,
    /// or its check, is stopped and its end awaited; a scan the user started
    /// keeps the slot. The commands call this on a blocking worker, never on
    /// the window's thread.
    fn claim_slot(&self) -> Result<MutexGuard<'_, ScanSlot>, ScannerError> {
        let deadline = Instant::now() + AUTOMATIC_SCAN_YIELD;
        loop {
            let slot = self.lock_slot()?;
            if slot.is_free() {
                return Ok(slot);
            }
            if slot.scans.values().any(|scan| !scan.automatic) || Instant::now() >= deadline {
                return Err(ScannerError::InvalidRequest(
                    "another library scan is already running".to_owned(),
                ));
            }
            for scan in slot.scans.values() {
                scan.cancellation.cancel();
            }
            if let Some(checking) = &slot.checking {
                checking.cancel();
            }
            drop(slot);
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn launch(
        self: &Arc<Self>,
        mut slot: MutexGuard<'_, ScanSlot>,
        prepared: PreparedScan,
        automatic: bool,
    ) -> ScanSessionView {
        let view = prepared.view();
        let session_id = prepared.session.id.clone();
        let cancellation = CancellationToken::default();
        slot.scans.insert(
            session_id.clone(),
            ActiveScan {
                cancellation: cancellation.clone(),
                automatic,
            },
        );
        drop(slot);
        log::info!(
            target: "dla::scanner",
            "event=scan_started session_id={} automatic={automatic}",
            session_id.0
        );

        let controller = Arc::clone(self);
        tauri::async_runtime::spawn_blocking(move || {
            controller.run_prepared(session_id, prepared, cancellation)
        });
        view
    }

    fn run_prepared(
        &self,
        session_id: ScanSessionId,
        prepared: PreparedScan,
        cancellation: CancellationToken,
    ) {
        match self.service.execute(prepared, &cancellation) {
            Ok(_) => {
                log::info!(target: "dla::scanner", "event=scan_completed session_id={}", session_id.0)
            }
            Err(error) => {
                log::warn!(target: "dla::scanner", "event=scan_stopped session_id={} error={error}", session_id.0)
            }
        }
        match self.slot.lock() {
            Ok(mut slot) => {
                slot.scans.remove(&session_id);
                self.slot_freed.notify_all();
            }
            Err(error) => log::error!("could not release library scan {session_id:?}: {error}"),
        }
    }
}

#[cfg(desktop)]
struct EitherCancellation<'a> {
    caller: &'a dyn ScanCancellation,
    registered: &'a CancellationToken,
}

#[cfg(desktop)]
impl ScanCancellation for EitherCancellation<'_> {
    fn is_cancelled(&self) -> bool {
        self.caller.is_cancelled() || self.registered.is_cancelled()
    }
}

#[cfg(all(test, desktop))]
mod tests {
    use std::{
        fs,
        path::PathBuf,
        sync::atomic::{AtomicBool, Ordering},
        thread,
    };

    use dla_application::{
        identity::{
            ArchiveHash, CatalogArchiveIdentity, CatalogIdentityError, CatalogIdentityReader,
        },
        scanner::{
            ArchiveHashError, ArchiveHashRequest, ArchiveHasher, FilesystemScanObserver,
            FilesystemScanRequest, FilesystemScanner, ScanRepository, ScanRootLocationProvider,
        },
    };
    use dla_domain::{
        CatalogWork,
        scanner::{DiscoveredEntry, ScanCounters, ScanEntryKind, ScanStatus},
    };
    use dla_scanner::{SystemScanClock, SystemScanIdentifiers};
    use dla_sqlite::SqliteLibraryStore;
    use tempfile::{TempDir, tempdir};

    use super::*;

    /// Holds `files`, by name and size; while `held`, a walk of it runs
    /// until it is stopped.
    struct FakeFolder {
        held: AtomicBool,
        walking: AtomicBool,
        files: Mutex<Vec<(String, u64)>>,
    }

    impl FilesystemScanner for FakeFolder {
        fn scan(
            &self,
            _request: &FilesystemScanRequest,
            observer: &dyn FilesystemScanObserver,
            cancellation: &dyn ScanCancellation,
        ) -> Result<ScanCounters, ScannerError> {
            self.walking.store(true, Ordering::SeqCst);
            let deadline = Instant::now() + Duration::from_secs(20);
            while self.held.load(Ordering::SeqCst) && Instant::now() < deadline {
                if cancellation.is_cancelled() {
                    self.walking.store(false, Ordering::SeqCst);
                    return Err(ScannerError::Cancelled);
                }
                thread::sleep(Duration::from_millis(5));
            }
            self.walking.store(false, Ordering::SeqCst);
            let files = self.files.lock().expect("files").clone();
            for (name, size) in files {
                observer.discovered(DiscoveredEntry {
                    relative_path: name.clone(),
                    path_key: name.to_lowercase(),
                    kind: ScanEntryKind::File,
                    extension: String::new(),
                    size: Some(size.to_string()),
                    modified_at: Some("2026-12-08T09:00:00Z".to_owned()),
                })?;
            }
            Ok(ScanCounters::default())
        }
    }

    struct NoHashes;

    impl ArchiveHasher for NoHashes {
        fn hash(
            &self,
            _request: &ArchiveHashRequest,
            _cancellation: &dyn ScanCancellation,
            _read: &(dyn Fn(u64) + Sync),
        ) -> Result<ArchiveHash, ArchiveHashError> {
            Err(ArchiveHashError::Cancelled)
        }
    }

    struct EmptyCatalog;

    impl CatalogIdentityReader for EmptyCatalog {
        fn read_works_by_codes(
            &self,
            _work_codes: &[String],
        ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
            Ok(Vec::new())
        }

        fn resolve_archive_hash(
            &self,
            _hash: &ArchiveHash,
        ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
            Ok(Vec::new())
        }

        fn find_archive_candidates_by_size(
            &self,
            _size: &str,
            _limit: usize,
        ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
            Ok(Vec::new())
        }
    }

    struct SilentProgress;

    impl ScanProgressSink for SilentProgress {
        fn publish(&self, _progress: &ScanProgress) -> Result<(), ScannerError> {
            Ok(())
        }
    }

    struct DefaultFolder {
        path: PathBuf,
    }

    impl ScanRootLocationProvider for DefaultFolder {
        fn platform(&self) -> String {
            std::env::consts::OS.to_owned()
        }

        fn default_root(&self) -> Option<ScanRootLocation> {
            Some(ScanRootLocation {
                platform: self.platform(),
                display_path: self.path.to_string_lossy().into_owned(),
            })
        }

        fn is_directory(&self, location: &ScanRootLocation) -> bool {
            Path::new(&location.display_path).is_dir()
        }

        fn create_default_root(&self, _location: &ScanRootLocation) -> Result<(), ScannerError> {
            fs::create_dir_all(&self.path).map_err(ScannerError::filesystem)
        }
    }

    struct Fixture {
        _directory: TempDir,
        default_folder: PathBuf,
        other_folder: PathBuf,
        filesystem: Arc<FakeFolder>,
        library: Arc<SqliteLibraryStore>,
        controller: Arc<ScanController>,
    }

    impl Fixture {
        fn new() -> Self {
            let directory = tempdir().expect("temporary directory");
            let base = directory
                .path()
                .canonicalize()
                .expect("canonical directory");
            let default_folder = base.join("My Works");
            let other_folder = base.join("Downloads");
            fs::create_dir_all(&other_folder).expect("other folder");
            let filesystem = Arc::new(FakeFolder {
                held: AtomicBool::new(false),
                walking: AtomicBool::new(false),
                files: Mutex::new(vec![("RJ01000001.zip".to_owned(), 1_024)]),
            });
            let library = Arc::new(
                SqliteLibraryStore::open(&base.join("library.sqlite")).expect("library store"),
            );
            let service = Arc::new(ScanExecutionService::new(
                filesystem.clone(),
                Arc::new(NoHashes),
                Arc::new(EmptyCatalog),
                library.clone(),
                Arc::new(SilentProgress),
                Arc::new(SystemScanClock),
                Arc::new(SystemScanIdentifiers),
            ));
            let preferences = Arc::new(ScanRootPreferenceService::new(
                library.clone(),
                Arc::new(DefaultFolder {
                    path: default_folder.clone(),
                }),
            ));
            let changes = Arc::new(ScanChangeService::new(filesystem.clone(), library.clone()));
            let controller = Arc::new(ScanController::new(
                service,
                changes,
                Arc::new(ScanAccessRegistry::new()),
                preferences,
            ));
            Self {
                _directory: directory,
                default_folder,
                other_folder,
                filesystem,
                library,
                controller,
            }
        }

        fn hold(&self, held: bool) {
            self.filesystem.held.store(held, Ordering::SeqCst);
        }

        fn scan(&self, folder: &Path) -> ScanSessionView {
            let approved = self
                .controller
                .approve_root(folder)
                .expect("approved folder");
            self.controller
                .start(approved.access_handle)
                .expect("started scan")
        }

        fn wait_idle(&self) {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !self.controller.slot.lock().expect("scan slot").is_free() {
                assert!(Instant::now() < deadline, "the scan did not end");
                std::thread::sleep(Duration::from_millis(5));
            }
        }

        fn add_file(&self, name: &str, size: u64) {
            self.filesystem
                .files
                .lock()
                .expect("files")
                .push((name.to_owned(), size));
        }

        fn latest_id(&self) -> ScanSessionId {
            self.controller
                .read_latest()
                .expect("latest")
                .expect("a latest scan")
                .session
                .id
        }

        fn status(&self, scan: &ScanSessionView) -> ScanStatus {
            self.library
                .read_session(&scan.session.id)
                .expect("read session")
                .expect("stored session")
                .status
        }
    }

    #[test]
    fn a_look_passes_over_a_default_folder_that_is_not_there_and_never_creates_it() {
        let fixture = Fixture::new();

        assert!(
            fixture
                .controller
                .start_automatic()
                .expect("look")
                .is_none()
        );
        assert!(!fixture.default_folder.exists());
        assert!(fixture.controller.read_latest().expect("latest").is_none());
    }

    #[test]
    fn a_look_leaves_the_list_of_another_folder_alone() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.default_folder).expect("default folder");
        fixture.scan(&fixture.other_folder);
        fixture.wait_idle();

        assert!(
            fixture
                .controller
                .start_automatic()
                .expect("look")
                .is_none()
        );

        fixture.scan(&fixture.default_folder);
        fixture.wait_idle();
        fixture.add_file("RJ01000002.zip", 2_048);
        let look = fixture
            .controller
            .start_automatic()
            .expect("look")
            .expect("a look of the default folder");
        fixture.wait_idle();
        assert_eq!(fixture.status(&look), ScanStatus::Completed);
    }

    #[test]
    fn a_look_writes_nothing_when_the_folder_did_not_change() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.default_folder).expect("default folder");
        let first = fixture
            .controller
            .start_automatic()
            .expect("look")
            .expect("a first look of a folder never scanned");
        fixture.wait_idle();
        assert_eq!(fixture.status(&first), ScanStatus::Completed);

        assert!(
            fixture
                .controller
                .start_automatic()
                .expect("look")
                .is_none()
        );
        assert_eq!(fixture.latest_id(), first.session.id);

        fixture.add_file("RJ01000002.zip", 2_048);
        let look = fixture
            .controller
            .start_automatic()
            .expect("look")
            .expect("a look of a folder that changed");
        fixture.wait_idle();
        assert_eq!(fixture.latest_id(), look.session.id);
    }

    #[test]
    fn a_scan_the_user_starts_stops_a_looks_check_instead_of_waiting_for_it() {
        let fixture = Arc::new(Fixture::new());
        fs::create_dir_all(&fixture.default_folder).expect("default folder");
        fixture.scan(&fixture.default_folder);
        fixture.wait_idle();
        fixture.add_file("RJ01000002.zip", 2_048);
        fixture.hold(true);

        let looking = Arc::clone(&fixture);
        let look = thread::spawn(move || looking.controller.start_automatic());
        let deadline = Instant::now() + Duration::from_secs(20);
        while !fixture.filesystem.walking.load(Ordering::SeqCst) {
            assert!(Instant::now() < deadline, "the check did not start");
            thread::sleep(Duration::from_millis(5));
        }
        assert!(
            fixture
                .controller
                .slot
                .lock()
                .expect("scan slot")
                .checking
                .is_some()
        );

        let started = Instant::now();
        let scan = fixture.scan(&fixture.default_folder);
        assert!(started.elapsed() < AUTOMATIC_SCAN_YIELD);
        assert!(look.join().expect("look thread").expect("look").is_none());

        fixture.hold(false);
        fixture.wait_idle();
        assert_eq!(fixture.status(&scan), ScanStatus::Completed);
        assert_eq!(fixture.latest_id(), scan.session.id);
    }

    #[test]
    fn a_scan_the_user_starts_takes_the_place_of_a_look_but_never_the_other_way() {
        let fixture = Fixture::new();
        fs::create_dir_all(&fixture.default_folder).expect("default folder");
        fixture.hold(true);
        let look = fixture
            .controller
            .start_automatic()
            .expect("look")
            .expect("a look of the default folder");
        assert!(
            fixture
                .controller
                .start_automatic()
                .expect("second look")
                .is_none()
        );

        let scan = fixture.scan(&fixture.default_folder);
        assert_eq!(fixture.status(&look), ScanStatus::Cancelled);
        assert!(
            fixture
                .controller
                .start_automatic()
                .expect("look")
                .is_none()
        );
        let approved = fixture
            .controller
            .approve_root(&fixture.other_folder)
            .expect("approved folder");
        assert!(fixture.controller.start(approved.access_handle).is_err());

        fixture.hold(false);
        fixture.wait_idle();
        assert_eq!(fixture.status(&scan), ScanStatus::Completed);
    }

    #[test]
    fn an_install_scan_starts_as_soon_as_the_scan_before_it_ends_unless_it_was_cancelled() {
        let fixture = Fixture::new();
        fixture.hold(true);
        let first = fixture.scan(&fixture.other_folder);
        let cancelled = CancellationToken::<()>::default();
        cancelled.cancel();
        assert!(matches!(
            fixture
                .controller
                .scan_folder_now(&fixture.other_folder, &cancelled),
            Err(ScannerError::InvalidRequest(_))
        ));
        let asked_at = Instant::now();
        let late = CancellationToken::<()>::default();
        thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                fixture
                    .controller
                    .scan_folder_now(&fixture.other_folder, &late)
            });
            thread::sleep(Duration::from_millis(20));
            late.cancel();
            assert!(waiting.join().expect("the wait").is_err());
        });
        assert!(asked_at.elapsed() < CANCELLATION_CHECK * 4);
        assert_eq!(fixture.status(&first), ScanStatus::Running);

        thread::scope(|scope| {
            let waiting = scope.spawn(|| {
                let scan = fixture
                    .controller
                    .scan_folder_now(&fixture.other_folder, &CancellationToken::<()>::default())
                    .expect("install scan");
                (scan, Instant::now())
            });
            thread::sleep(Duration::from_millis(50));
            let ends_at = Instant::now();
            fixture.hold(false);
            let (scan, ended_at) = waiting.join().expect("the wait");
            assert_eq!(fixture.status(&scan), ScanStatus::Completed);
            // A wait that is not woken needs `CANCELLATION_CHECK` less the 50 ms.
            assert!(ended_at.duration_since(ends_at) < Duration::from_millis(400));
        });
        assert_eq!(fixture.status(&first), ScanStatus::Completed);
    }
}

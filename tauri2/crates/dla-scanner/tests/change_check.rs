//! The check a look makes before it scans (ADR 0090), against real files and
//! the real library database: it writes nothing, and it sees a file added,
//! removed, grown or given another time.

use std::{
    fs::{self, File, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, SystemTime},
};

use dla_application::{
    scan_changes::{ScanChangeRequest, ScanChangeService},
    scan_execution::ScanExecutionService,
    scanner::{PrepareScanRequest, ScanCancellation, ScanProgressSink, ScannerError},
};
use dla_domain::scanner::{ScanOptions, ScanProgress, ScanRootId, ScanStatus};
use dla_scanner::{
    ApprovedScanRoot, DesktopFilesystem, ScanAccessRegistry, SystemScanClock, SystemScanIdentifiers,
};
use dla_sqlite::{SqliteCatalogStore, SqliteLibraryStore};
use rusqlite::Connection;
use tempfile::{TempDir, tempdir};

struct NeverCancelled;

impl ScanCancellation for NeverCancelled {
    fn is_cancelled(&self) -> bool {
        false
    }
}

struct NoProgress;

impl ScanProgressSink for NoProgress {
    fn publish(&self, _progress: &ScanProgress) -> Result<(), ScannerError> {
        Ok(())
    }
}

struct Fixture {
    directory: TempDir,
    folder: PathBuf,
    approved: ApprovedScanRoot,
    scans: ScanExecutionService,
    changes: ScanChangeService,
}

impl Fixture {
    fn new() -> Self {
        let directory = tempdir().expect("temporary directory");
        let folder = directory.path().join("My Works");
        fs::create_dir_all(folder.join("RJ01000001 Work")).expect("work folder");
        fs::write(folder.join("RJ01000001 Work/Game.exe"), b"program").expect("program");
        fs::write(folder.join("RJ01000002.zip"), vec![0_u8; 512]).expect("archive");
        fs::write(folder.join("readme.txt"), b"notes").expect("readme");
        let fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
        let catalog = Arc::new(
            SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
                .expect("catalog store"),
        );
        let library = Arc::new(
            SqliteLibraryStore::open(&directory.path().join("library.sqlite"))
                .expect("library store"),
        );
        let access = Arc::new(ScanAccessRegistry::new());
        let approved = access.approve(&folder).expect("approved folder");
        let desktop = Arc::new(DesktopFilesystem::new(access));
        let scans = ScanExecutionService::new(
            desktop.clone(),
            desktop.clone(),
            catalog,
            library.clone(),
            Arc::new(NoProgress),
            Arc::new(SystemScanClock),
            Arc::new(SystemScanIdentifiers),
        );
        let changes = ScanChangeService::new(desktop, library);
        Self {
            directory,
            folder,
            approved,
            scans,
            changes,
        }
    }

    fn scan(&self) -> ScanRootId {
        let prepared = self
            .scans
            .prepare(PrepareScanRequest {
                platform: self.approved.platform.clone(),
                path_key: self.approved.path_key.clone(),
                display_path: self.approved.display_path.clone(),
                access_handle: self.approved.access_handle.clone(),
                options: ScanOptions::default(),
            })
            .expect("prepared scan");
        let view = self
            .scans
            .execute(prepared, &NeverCancelled)
            .expect("finished scan");
        assert_eq!(view.session.status, ScanStatus::Completed);
        view.root.id
    }

    fn changed(&self, root_id: &ScanRootId) -> bool {
        self.changes
            .changed(
                &ScanChangeRequest {
                    root_id: root_id.clone(),
                    access_handle: self.approved.access_handle.clone(),
                    options: ScanOptions::default(),
                },
                &NeverCancelled,
            )
            .expect("checked folder")
    }

    /// Every scan row and the database's bytes, to see that nothing is written.
    fn stored(&self) -> (Vec<i64>, u64) {
        let connection =
            Connection::open(self.directory.path().join("library.sqlite")).expect("database");
        let rows = [
            "library_scan_root",
            "library_scan_session",
            "library_scan_entry",
            "library_scan_result",
            "library_scan_candidate",
            "library_scan_evidence",
            "library_scan_issue",
        ]
        .iter()
        .map(|table| {
            connection
                .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                    row.get(0)
                })
                .expect("row count")
        })
        .collect();
        let bytes = ["library.sqlite", "library.sqlite-wal"]
            .iter()
            .filter_map(|name| fs::metadata(self.directory.path().join(name)).ok())
            .map(|metadata| metadata.len())
            .sum();
        (rows, bytes)
    }
}

fn modified(path: &Path) -> SystemTime {
    fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .expect("time of change")
}

fn set_modified(path: &Path, time: SystemTime) {
    OpenOptions::new()
        .write(true)
        .open(path)
        .and_then(|file| file.set_modified(time))
        .expect("set time of change");
}

#[test]
fn a_folder_never_scanned_has_changed() {
    let fixture = Fixture::new();

    assert!(fixture.changed(&ScanRootId("never-scanned".to_owned())));
}

#[test]
fn an_unchanged_folder_has_not_changed_and_nothing_is_written() {
    let fixture = Fixture::new();
    let root_id = fixture.scan();
    let before = fixture.stored();

    for _ in 0..3 {
        assert!(!fixture.changed(&root_id));
    }

    assert_eq!(fixture.stored(), before);
}

#[test]
fn a_file_added_removed_grown_or_given_another_time_is_a_change() {
    let fixture = Fixture::new();
    let root_id = fixture.scan();
    let readme = fixture.folder.join("readme.txt");
    let readme_time = modified(&readme);

    let added = fixture.folder.join("RJ01000001 Work/save.dat");
    fs::write(&added, b"save").expect("added file");
    assert!(fixture.changed(&root_id));
    fs::remove_file(&added).expect("added file removed");
    assert!(!fixture.changed(&root_id));

    let aside = fixture.directory.path().join("readme.txt");
    fs::rename(&readme, &aside).expect("file moved out");
    assert!(fixture.changed(&root_id));
    fs::rename(&aside, &readme).expect("file moved back");
    assert!(!fixture.changed(&root_id));

    File::options()
        .append(true)
        .open(&readme)
        .and_then(|mut file| file.write_all(b" and more"))
        .expect("file grown");
    set_modified(&readme, readme_time);
    assert!(fixture.changed(&root_id));
    fs::write(&readme, b"notes").expect("file put back");
    set_modified(&readme, readme_time);
    assert!(!fixture.changed(&root_id));

    set_modified(&readme, readme_time + Duration::from_secs(1));
    assert!(fixture.changed(&root_id));
    set_modified(&readme, readme_time);
    assert!(!fixture.changed(&root_id));
}

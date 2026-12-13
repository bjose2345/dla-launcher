//! What looking at a folder again costs when nothing in it changed (ADR 0090):
//! the time of the check a look makes first and the rows it writes, which
//! must be none, then the time and rows of a whole rescan, which a look costs
//! once something changed. Run on demand, in release:
//! `cargo test -p dla-scanner --release --test rescan_cost -- --ignored --nocapture`

use std::{fs, path::Path, sync::Arc, time::Instant};

use dla_application::{
    scan_changes::{ScanChangeRequest, ScanChangeService},
    scan_execution::ScanExecutionService,
    scanner::{PrepareScanRequest, ScanCancellation, ScanProgressSink, ScannerError},
};
use dla_domain::scanner::{ScanOptions, ScanProgress};
use dla_scanner::{DesktopFilesystem, ScanAccessRegistry, SystemScanClock, SystemScanIdentifiers};
use dla_sqlite::{SqliteCatalogStore, SqliteLibraryStore};
use rusqlite::Connection;
use tempfile::tempdir;

const FILES_PER_WORK: usize = 20;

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

#[test]
#[ignore = "a measurement, run on demand"]
fn measures_an_unchanged_rescan() {
    for works in [20, 1_000] {
        measure(works);
    }
}

fn measure(work_count: usize) {
    let directory = tempdir().expect("temporary directory");
    let scan_root = directory.path().join("library");
    let mut fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
    let template = fixture.works[0].clone();
    let codes = (1..=work_count)
        .map(|number| format!("RJ{number:08}"))
        .collect::<Vec<_>>();
    fixture.works.extend(codes.iter().map(|code| {
        let mut work = template.clone();
        work.work.code = code.clone();
        work
    }));
    for code in &codes {
        write_work(&scan_root.join(format!("{code} Synthetic work")), code);
    }
    let catalog = Arc::new(
        SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog store"),
    );
    let library_path = directory.path().join("library.sqlite");
    let library = Arc::new(SqliteLibraryStore::open(&library_path).expect("library store"));
    let access = Arc::new(ScanAccessRegistry::new());
    let approved = access.approve(&scan_root).expect("approved scan root");
    let desktop = Arc::new(DesktopFilesystem::new(access));
    let service = ScanExecutionService::new(
        desktop.clone(),
        desktop.clone(),
        catalog,
        library.clone(),
        Arc::new(NoProgress),
        Arc::new(SystemScanClock),
        Arc::new(SystemScanIdentifiers),
    );
    let changes = ScanChangeService::new(desktop, library);
    let stored_rows = || {
        let connection = Connection::open(&library_path).expect("library database");
        [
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
                    row.get::<_, i64>(0)
                })
                .expect("row count")
        })
        .sum::<i64>()
    };
    let stored_bytes = || {
        ["library.sqlite", "library.sqlite-wal"]
            .iter()
            .filter_map(|name| fs::metadata(directory.path().join(name)).ok())
            .map(|metadata| metadata.len())
            .sum::<u64>()
    };
    let mut root_id = None;

    for run in ["first", "check", "check", "check", "rescan"] {
        if run == "check" {
            let (rows, bytes) = (stored_rows(), stored_bytes());
            let started = Instant::now();
            let changed = changes
                .changed(
                    &ScanChangeRequest {
                        root_id: root_id.clone().expect("a scanned root"),
                        access_handle: approved.access_handle.clone(),
                        options: ScanOptions::default(),
                    },
                    &NeverCancelled,
                )
                .expect("checked folder");
            let seconds = started.elapsed().as_secs_f64();
            let rows_written = stored_rows() - rows;
            let bytes_written = stored_bytes() as i64 - bytes as i64;
            println!(
                "check_cost files={} seconds={seconds:.3} changed={changed} \
                 rows_written={rows_written} bytes_written={bytes_written}",
                work_count * FILES_PER_WORK,
            );
            assert!(!changed);
            assert_eq!((rows_written, bytes_written), (0, 0));
            continue;
        }
        let started = Instant::now();
        let prepared = service
            .prepare(PrepareScanRequest {
                platform: approved.platform.clone(),
                path_key: approved.path_key.clone(),
                display_path: approved.display_path.clone(),
                access_handle: approved.access_handle.clone(),
                options: ScanOptions::default(),
            })
            .expect("prepared scan");
        let view = service
            .execute(prepared, &NeverCancelled)
            .expect("completed scan");
        let seconds = started.elapsed().as_secs_f64();
        root_id = Some(view.root.id.clone());
        let connection = Connection::open(&library_path).expect("library database");
        let count = |sql: &str| {
            connection
                .query_row(sql, [&view.session.id.0], |row| row.get::<_, i64>(0))
                .expect("row count")
        };
        let results = count("SELECT COUNT(*) FROM library_scan_result WHERE session_id = ?1");
        let candidates = count(
            "SELECT COUNT(*) FROM library_scan_candidate candidate
             JOIN library_scan_result result ON result.result_id = candidate.result_id
             WHERE result.session_id = ?1",
        );
        let evidence = count(
            "SELECT COUNT(*) FROM library_scan_evidence evidence
             JOIN library_scan_result result ON result.result_id = evidence.result_id
             WHERE result.session_id = ?1",
        );
        let issues = count("SELECT COUNT(*) FROM library_scan_issue WHERE session_id = ?1");
        let entries = connection
            .query_row("SELECT COUNT(*) FROM library_scan_entry", [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("entry count");
        let database_bytes = stored_bytes();
        println!(
            "rescan_cost files={} run={run} seconds={seconds:.3} results={results} \
             candidates={candidates} evidence={evidence} issues={issues} entries={entries} \
             database_bytes={database_bytes}",
            work_count * FILES_PER_WORK,
        );
    }
}

fn write_work(folder: &Path, code: &str) {
    fs::create_dir_all(folder.join("www/data")).expect("data folder");
    fs::create_dir_all(folder.join("www/img")).expect("image folder");
    fs::write(folder.join("Game.exe"), code.as_bytes()).expect("program");
    fs::write(folder.join(format!("{code}.zip")), vec![0_u8; 1_024]).expect("archive");
    fs::write(folder.join("readme.txt"), b"synthetic").expect("readme");
    fs::write(folder.join("www/img/title.png"), b"png").expect("image");
    for index in 0..FILES_PER_WORK - 4 {
        fs::write(folder.join(format!("www/data/Map{index:03}.json")), b"{}").expect("map");
    }
}

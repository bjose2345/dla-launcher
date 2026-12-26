//! What the Library reads of a scan, on real files of it: the answers must
//! not depend on how much of the scan was read.

use std::{
    collections::BTreeSet,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

use dla_application::{
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    delivery::newest_release,
    identity::{ArchiveHash, CatalogArchiveIdentity, CatalogIdentityError, CatalogIdentityReader},
    installation::InstallationStore,
    installation_from_scan::{
        InstallationFromScanService, InstallationScanSelection, InstallationScanSnapshot,
        InstallationScanSource, InstallationScanSourceError, WorkScanSnapshot,
    },
    installation_review::InstallationReviewService,
    package_inspection::{PackageManifestError, PackageManifestReader},
    scan_findings::{
        AddScanFinding, AddScanFindingsRequest, AddedScanFinding, FoundCopy, ScanFindingList,
        ScanFindingRefusal, ScanFindingService, ScanFindingState,
    },
    scanner::{ScanRepository, ScanWriteBatch},
};
use dla_domain::{
    CatalogRom, CatalogRomContents, CatalogWork, CatalogWorkDetail,
    installation::{Installation, RelativePath},
    package::{
        ArchiveFormat, GameVersion, PackageManifest, PackageManifestEntry, PackageSafety,
        PackageSourceSet,
    },
    scanner::{
        ScanCounters, ScanEntry, ScanEntryId, ScanEntryKind, ScanEntryPresence, ScanEvidence,
        ScanEvidenceKind, ScanMatchCandidate, ScanMatchConfidence, ScanMatchOutcome, ScanOptions,
        ScanResult, ScanResultId, ScanRoot, ScanRootId, ScanSession, ScanSessionId, ScanStatus,
    },
};
use dla_sqlite::SqliteLibraryStore;
use tempfile::{TempDir, tempdir};

const NOW: &str = "2026-12-25T10:00:00Z";
const CODES: [&str; 4] = ["MADE-A", "MADE-B", "MADE-C", "MADE-D"];

/// A file of a scan: its path, the work it matched, and how surely.
type FileSpec = (
    &'static str,
    Option<&'static str>,
    Option<ScanMatchConfidence>,
);

const STRONG: Option<ScanMatchConfidence> = Some(ScanMatchConfidence::Strong);
const POSSIBLE: Option<ScanMatchConfidence> = Some(ScanMatchConfidence::Possible);

/// Files whose finding depends on what lies beside them.
const POOL: [FileSpec; 24] = [
    ("a one.zip", Some("MADE-A"), STRONG),
    ("a two.zip", Some("MADE-A"), STRONG),
    ("b.part1.rar", Some("MADE-B"), STRONG),
    ("b.part2.rar", None, None),
    ("b.part3.rar", None, None),
    ("bpart4.rar", None, None),
    ("c.rar", Some("MADE-C"), STRONG),
    ("c.r00", None, None),
    ("loose.exe", None, None),
    ("a song.mp3", Some("MADE-A"), STRONG),
    ("Shelf/A game/Game.exe", Some("MADE-A"), STRONG),
    ("Shelf/A game/data.bin", None, None),
    ("Shelf/B game/Game.exe", Some("MADE-B"), STRONG),
    ("Shelf/a.zip", Some("MADE-A"), STRONG),
    ("Shelf 2/A/Game.exe", Some("MADE-A"), STRONG),
    ("Shelf 2/A/readme.txt", Some("MADE-A"), POSSIBLE),
    ("Shelf.old/B/Game.exe", Some("MADE-B"), STRONG),
    ("Shelf0/C/Game.exe", Some("MADE-C"), STRONG),
    ("Other/D.part1.exe", Some("MADE-D"), STRONG),
    ("Other/D.part2.rar", None, None),
    ("Other/notes.txt", None, None),
    ("Weak/D/Game.exe", Some("MADE-D"), POSSIBLE),
    (".dla-hidden/a.zip", Some("MADE-A"), STRONG),
    ("desktop.ini", None, None),
];

struct Counted {
    store: Arc<SqliteLibraryStore>,
    sessions: AtomicUsize,
}

impl InstallationScanSource for Counted {
    fn load(
        &self,
        session_id: &ScanSessionId,
        result_id: &ScanResultId,
    ) -> Result<Option<InstallationScanSelection>, InstallationScanSourceError> {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        self.store.load(session_id, result_id)
    }

    fn load_session(
        &self,
        session_id: &ScanSessionId,
    ) -> Result<Option<InstallationScanSnapshot>, InstallationScanSourceError> {
        self.sessions.fetch_add(1, Ordering::SeqCst);
        self.store.load_session(session_id)
    }

    fn load_work(
        &self,
        session_id: &ScanSessionId,
        work_code: &str,
    ) -> Result<Option<WorkScanSnapshot>, InstallationScanSourceError> {
        self.store.load_work(session_id, work_code)
    }
}

/// Every made-up work, with two releases told apart by name and size.
struct Catalog;

fn work(code: &str) -> CatalogWork {
    CatalogWork {
        code: code.to_ascii_uppercase(),
        source_code: code.to_ascii_uppercase(),
        title: "Fixture work".to_owned(),
        title_english: String::new(),
        added_date: "2026-08-07".to_owned(),
        release_date: "2026-08-07".to_owned(),
        updated_date: "2026-08-07".to_owned(),
        age_rating: "all_ages".to_owned(),
        release_type: "game".to_owned(),
        main_image_urls: Vec::new(),
        thumbnail_urls: Vec::new(),
        circles: Vec::new(),
        categories: Vec::new(),
        tags: Vec::new(),
        synthetic: true,
        latest_update: None,
    }
}

impl CatalogReader for Catalog {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        unimplemented!()
    }

    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        unimplemented!()
    }

    fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        let rom = |name: &str, day: &str| CatalogRom {
            name: name.to_owned(),
            size: "100".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: "a".repeat(64),
            file_count: None,
            update_date: day.to_owned(),
            version: String::new(),
        };
        Ok(Some(CatalogWorkDetail {
            work: work(code),
            sample_image_urls: Vec::new(),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: Vec::new(),
            roms: vec![rom("a one.zip", "2026-01-10"), rom("a.zip", "2026-02-20")],
            related_works: Vec::new(),
            rating: None,
            descriptions: Default::default(),
        }))
    }

    fn read_rom_contents(
        &self,
        _: &str,
        _: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        Ok(None)
    }
}

impl CatalogIdentityReader for Catalog {
    fn read_works_by_codes(
        &self,
        codes: &[String],
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        Ok(codes.iter().map(|code| work(code)).collect())
    }

    fn resolve_archive_hash(
        &self,
        _: &ArchiveHash,
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        Ok(Vec::new())
    }

    fn find_archive_candidates_by_size(
        &self,
        _: &str,
        _: usize,
    ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
        Ok(Vec::new())
    }
}

/// Archives that hold one file, but for those named `a two.zip`, which
/// cannot be read.
struct OneFile;

impl PackageManifestReader for OneFile {
    fn read_manifest(
        &self,
        _: &str,
        source_set: &PackageSourceSet,
    ) -> Result<PackageManifest, PackageManifestError> {
        if source_set.volumes[0].relative_path.as_str() == "a two.zip" {
            return Err(PackageManifestError::Unavailable(
                "made-up damage".to_owned(),
            ));
        }
        Ok(PackageManifest {
            format: ArchiveFormat::Zip,
            entries: vec![PackageManifestEntry {
                entry_index: 0,
                relative_path: Some(RelativePath::parse("data.dat").expect("path")),
                raw_name: "data.dat".to_owned(),
                is_directory: false,
                is_symlink: false,
                encrypted: false,
                compressed_size: 7,
                uncompressed_size: 7,
                crc32: 0,
            }],
            file_count: 1,
            directory_count: 0,
            total_compressed_bytes: 7,
            total_uncompressed_bytes: 7,
            common_root: None,
            safety: PackageSafety::Safe,
            issues: Vec::new(),
        })
    }
}

struct Fixture {
    _directory: TempDir,
    store: Arc<SqliteLibraryStore>,
    source: Arc<Counted>,
    service: ScanFindingService,
}

impl Fixture {
    fn new(files: &[FileSpec]) -> Self {
        let directory = tempdir().expect("temporary directory");
        let store = Arc::new(
            SqliteLibraryStore::open(&directory.path().join("library.sqlite")).expect("library"),
        );
        record(&store, files);
        let source = Arc::new(Counted {
            store: Arc::clone(&store),
            sessions: AtomicUsize::new(0),
        });
        let service = ScanFindingService::new(
            source.clone(),
            store.clone(),
            store.clone(),
            Arc::new(InstallationFromScanService::with_package_inspection(
                source.clone(),
                store.clone(),
                Arc::new(OneFile),
                Arc::new(Catalog),
            )),
            Arc::new(InstallationReviewService::new(
                Arc::new(Catalog),
                store.clone(),
            )),
        )
        .with_versions(Arc::new(Catalog), store.clone());
        Self {
            _directory: directory,
            store,
            source,
            service,
        }
    }

    fn list(&self) -> ScanFindingList {
        self.service.list(&session_id()).expect("findings")
    }

    fn add(&self, items: Vec<AddScanFinding>) -> Vec<AddedScanFinding> {
        self.service
            .add(
                AddScanFindingsRequest {
                    session_id: session_id(),
                    findings: items,
                },
                NOW,
            )
            .expect("added")
    }
}

fn session_id() -> ScanSessionId {
    ScanSessionId("session-1".to_owned())
}

fn item(key: &str) -> AddScanFinding {
    AddScanFinding {
        key: key.to_owned(),
        work_code: None,
        unknown: false,
    }
}

fn record(store: &SqliteLibraryStore, files: &[FileSpec]) {
    let root = ScanRoot {
        id: ScanRootId("root-1".to_owned()),
        platform: "linux".to_owned(),
        path_key: "/made-up/works".to_owned(),
        display_path: "/made-up/works".to_owned(),
        created_at: NOW.to_owned(),
        updated_at: NOW.to_owned(),
    };
    let mut session = ScanSession {
        id: session_id(),
        root_id: root.id.clone(),
        status: ScanStatus::Running,
        options: ScanOptions::default(),
        counters: ScanCounters::default(),
        started_at: NOW.to_owned(),
        finished_at: None,
        fatal_error_code: None,
        fatal_error_message: None,
    };
    store.save_root(&root).expect("root");
    store.begin_session(&session).expect("session");
    let entry = |path: &str, kind| ScanEntry {
        id: ScanEntryId(format!("entry {path}")),
        root_id: root.id.clone(),
        relative_path: path.to_owned(),
        path_key: path.to_owned(),
        kind,
        extension: path.rsplit_once('.').map_or("", |(_, end)| end).to_owned(),
        size: Some("100".to_owned()),
        modified_at: None,
        presence: ScanEntryPresence::Present,
        first_seen_session_id: Some(session_id()),
        last_seen_session_id: Some(session_id()),
        created_at: NOW.to_owned(),
        updated_at: NOW.to_owned(),
    };
    let folders = files
        .iter()
        .flat_map(|(path, ..)| path.match_indices('/').map(|(end, _)| &path[..end]))
        .collect::<BTreeSet<_>>();
    let entries = folders
        .into_iter()
        .map(|folder| entry(folder, ScanEntryKind::Directory))
        .chain(
            files
                .iter()
                .map(|(path, ..)| entry(path, ScanEntryKind::File)),
        )
        .collect();
    let results = files
        .iter()
        .map(|(path, code, confidence)| {
            let id = ScanResultId(format!("result {path}"));
            ScanResult {
                session_id: session_id(),
                candidate_entry_id: Some(ScanEntryId(format!("entry {path}"))),
                outcome: if code.is_some() {
                    ScanMatchOutcome::Matched
                } else {
                    ScanMatchOutcome::Unmatched
                },
                selected_work_code: code.map(str::to_owned),
                confidence: *confidence,
                candidates: code
                    .iter()
                    .map(|code| ScanMatchCandidate {
                        work_code: (*code).to_owned(),
                        confidence: confidence.expect("a match"),
                        reason_codes: vec!["product_code_directory".to_owned()],
                        rank: 1,
                    })
                    .collect(),
                evidence: vec![ScanEvidence {
                    id: format!("evidence {path}"),
                    result_id: id.clone(),
                    source_entry_id: Some(ScanEntryId(format!("entry {path}"))),
                    kind: ScanEvidenceKind::Filename,
                    normalized_value: (*path).to_owned(),
                    reason_code: "filename".to_owned(),
                    created_at: NOW.to_owned(),
                }],
                created_at: NOW.to_owned(),
                updated_at: NOW.to_owned(),
                id,
            }
        })
        .collect();
    store
        .record_batch(&ScanWriteBatch {
            session_id: session_id(),
            entries,
            results,
            issues: Vec::new(),
        })
        .expect("scan");
    session.status = ScanStatus::Completed;
    session.finished_at = Some(NOW.to_owned());
    store.update_session(&session).expect("completed");
}

/// The copy of a work chosen from every finding of the scan, which reading
/// only a part of it must agree with.
fn copy_from_whole_scan(
    list: &ScanFindingList,
    code: &str,
    exists: &dyn Fn(&str) -> bool,
) -> Option<(FoundCopy, Option<GameVersion>)> {
    let roms = Catalog.read(code).expect("work").expect("work").roms;
    let newest = newest_release(&roms).ok().map(|release| GameVersion {
        day: release.update_date[..10].to_owned(),
        version: None,
    });
    let rank = |release: &Option<GameVersion>| match (release, &newest) {
        (Some(found), Some(newest)) if found.day < newest.day => (2, found.day.clone()),
        (Some(found), _) => (0, found.day.clone()),
        (None, _) => (1, String::new()),
    };
    list.findings
        .iter()
        .filter(|finding| {
            finding.state == ScanFindingState::Ready
                && !finding.ignored
                && finding.in_library.is_none()
                && finding
                    .work_code
                    .as_deref()
                    .is_some_and(|found| found.eq_ignore_ascii_case(code))
                && finding.files().iter().all(|file| exists(file))
        })
        .min_by(|left, right| {
            let ((left, left_day), (right, right_day)) =
                (rank(&left.release), rank(&right.release));
            left.cmp(&right).then_with(|| right_day.cmp(&left_day))
        })
        .map(|finding| {
            let copy = FoundCopy {
                session_id: list.session_id.clone(),
                key: finding.key.clone(),
                kind: finding.kind,
                name: if finding.relative_path.is_empty() {
                    "works".to_owned()
                } else {
                    finding.relative_path.clone()
                },
                file_count: finding.file_count,
                size_bytes: finding.size_bytes,
                volume_count: finding.volume_count,
                release: finding.release.clone(),
            };
            let newer = finding
                .release
                .as_ref()
                .zip(newest.clone())
                .filter(|(found, newest)| found.day < newest.day)
                .map(|(_, newest)| newest);
            (copy, newer)
        })
}

#[test]
fn a_works_copy_is_the_same_from_its_part_of_the_scan_as_from_all_of_it() {
    let mut random = 0x9E37_79B9_7F4A_7C15_u64;
    let mut next = move |below: u64| {
        random ^= random << 13;
        random ^= random >> 7;
        random ^= random << 17;
        (random >> 32) % below
    };
    let (mut copies, mut partial, mut none) = (0, 0, 0);
    for _ in 0..60 {
        let share = 2 + next(4);
        let files = POOL
            .into_iter()
            .filter(|_| next(share) == 0)
            .collect::<Vec<_>>();
        if files.is_empty() {
            continue;
        }
        let fixture = Fixture::new(&files);
        for finding in fixture.list().findings {
            match next(8) {
                0 => fixture
                    .service
                    .set_ignored(&ScanRootId("root-1".to_owned()), &finding.key, true, NOW)
                    .expect("ignored"),
                1 => {
                    fixture.add(vec![item(&finding.key)]);
                }
                2 => {
                    fixture.add(vec![AddScanFinding {
                        work_code: Some(CODES[next(4) as usize].to_owned()),
                        ..item(&finding.key)
                    }]);
                }
                _ => {}
            }
        }
        // The whole root as one entry, from before it held several works.
        if next(3) == 0
            && let Some(mut whole) = fixture.store.list().expect("library").pop()
        {
            whole.id.0 = "installation-root-1".to_owned();
            let _ = fixture.store.create(&whole);
        }
        let missing = files[next(files.len() as u64) as usize].0;
        let list = fixture.list();
        for code in CODES.into_iter().chain(["made-a", "MADE-NONE"]) {
            for exists in
                [&|_: &str| true, &|file: &str| file != missing] as [&dyn Fn(&str) -> bool; 2]
            {
                let here = fixture
                    .service
                    .on_this_pc(code, Some(&session_id()), &|_, file| exists(file))
                    .expect("looked");
                let held = fixture
                    .store
                    .list()
                    .expect("library")
                    .iter()
                    .filter(|entry| is_of(entry, code))
                    .any(|entry| entry.detection.package_inspection.is_none());
                let expected = copy_from_whole_scan(&list, code, exists).filter(|_| !held);
                let (copy, newer) =
                    expected.map_or((None, None), |(copy, newer)| (Some(copy), newer));
                assert_eq!(
                    (here.copy.clone(), here.archive_newer),
                    (copy, newer),
                    "{code} in {files:?}"
                );
                match here.copy {
                    Some(_) => copies += 1,
                    None => none += 1,
                }
            }
            partial += usize::from(
                fixture
                    .store
                    .load_work(&session_id(), code)
                    .expect("scan")
                    .is_some_and(|scan| scan.partial),
            );
        }
    }
    assert!(
        copies > 40 && partial > 40 && none > 40,
        "{copies} {partial} {none}"
    );
}

fn is_of(entry: &Installation, code: &str) -> bool {
    entry
        .effective_catalog_work_code()
        .is_some_and(|work| work.eq_ignore_ascii_case(code))
}

#[test]
fn a_works_part_of_a_scan_is_its_folder_and_nothing_when_no_file_matched_it() {
    let fixture = Fixture::new(&POOL);
    let paths = |code: &str| {
        fixture
            .store
            .load_work(&session_id(), code)
            .expect("scan")
            .map(|scan| {
                assert!(scan.partial);
                scan.snapshot
                    .entries
                    .into_iter()
                    .map(|entry| entry.relative_path)
                    .collect::<Vec<_>>()
            })
    };

    assert_eq!(paths("MADE-NONE"), None);
    assert_eq!(
        paths("made-d").expect("matched"),
        [
            "Other/D.part1.exe",
            "Other/D.part2.rar",
            "Other/notes.txt",
            "Weak/D",
            "Weak/D/Game.exe",
        ]
    );
    let c = paths("MADE-C").expect("matched");
    assert!(c.contains(&"loose.exe".to_owned()) && c.contains(&"Shelf0/C/Game.exe".to_owned()));
    assert!(!c.iter().any(|path| path.starts_with("Shelf/")));
}

#[test]
fn adding_many_findings_reads_the_scan_once_and_ends_as_adding_each_alone() {
    let together = Fixture::new(&POOL);
    let alone = Fixture::new(&POOL);
    let mut items = together
        .list()
        .findings
        .iter()
        .map(|finding| item(&finding.key))
        .collect::<Vec<_>>();
    items.insert(1, item("entry:gone"));
    items.push(AddScanFinding {
        work_code: Some("MADE-NEW".to_owned()),
        ..items[0].clone()
    });

    together.source.sessions.store(0, Ordering::SeqCst);
    let added = together.add(items.clone());
    assert_eq!(together.source.sessions.load(Ordering::SeqCst), 1);

    let one_by_one = items
        .into_iter()
        .flat_map(|item| alone.add(vec![item]))
        .collect::<Vec<_>>();
    assert_eq!(added, one_by_one);
    assert_eq!(
        together.store.list().expect("library"),
        alone.store.list().expect("library")
    );
    let refused = |reason| {
        added
            .iter()
            .filter(|one| matches!(one, AddedScanFinding::Refused { reason: why, .. } if *why == reason))
            .count()
    };
    assert_eq!(refused(ScanFindingRefusal::NotFound), 1);
    assert!(refused(ScanFindingRefusal::Failed) >= 1);
    assert!(refused(ScanFindingRefusal::Mixed) >= 1);
    assert!(
        added
            .iter()
            .any(|one| matches!(one, AddedScanFinding::NeedsInstall { .. }))
    );
    assert!(
        added
            .iter()
            .any(|one| matches!(one, AddedScanFinding::Added { .. }))
    );
}

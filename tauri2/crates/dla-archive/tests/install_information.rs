//! A package installed as its files starts the program its install
//! information file names, end to end through the store, the preparation
//! and the extraction of a synthetic ZIP. The classifier alone would pick a
//! small program that sorts first, and a copy of the named program lies in
//! a folder below. The last tests go the way the Scanner and the Library's
//! "+ Add" take an archive no catalog work matches: a real scan, the
//! finding added as an unknown work or with a catalog work picked by hand,
//! the install, the confirmed review and Play, what forgetting or
//! uninstalling an unpacked archive leaves for its next install, Keep both
//! for a folder already taken, and a hand-built two-volume RAR set.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

use dla_application::{
    installation::{InstallationLibrary, InstallationStore},
    installation_from_scan::InstallationFromScanService,
    installation_review::{InstallationReviewRequest, InstallationReviewService},
    launch::{
        LaunchClock, LaunchError, LaunchExecutionPlan, LaunchExecutionResult, LaunchExecutor,
        LaunchInstallationRequest, LaunchService,
    },
    maintenance::LibraryMaintenanceService,
    package_inspection::PackageManifestReader,
    package_preparation::{
        ExecutePackagePreparationRequest, PackageDestinationConflictPolicy,
        PackageDestinationState, PackagePreparationCancellationToken, PackagePreparationError,
        PackagePreparationProgressSink, PackagePreparationService, PackagePreparationStore,
    },
    scan_execution::ScanExecutionService,
    scan_findings::{
        AddScanFinding, AddScanFindingsRequest, AddedScanFinding, ScanFinding, ScanFindingKind,
        ScanFindingService, ScanFindingState,
    },
    scanner::{PrepareScanRequest, ScanCancellation, ScanProgressSink, ScannerError},
};
use dla_archive::{
    DesktopLibraryMaintenance, DesktopPackageInstaller, DesktopPackageManifestReader,
};
use dla_detection::classify_package;
use dla_domain::{
    installation::{
        Installation, InstallationDetection, InstallationId, InstallationOverrides,
        InstallationPlatform, InstallationStatus, ManualCatalogIdentity, RelativePath,
    },
    launch::LaunchActivityId,
    package::{
        ArchiveRetentionPolicy, PackageInspection, PackageLaunchCandidate,
        PackagePreparationProgress, PackageSourceSet, PackageSourceSetKind,
        PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    scanner::{ScanEntryId, ScanOptions, ScanProgress, ScanRootId, ScanSessionId},
};
use dla_scanner::{DesktopFilesystem, ScanAccessRegistry, SystemScanClock, SystemScanIdentifiers};
use dla_sqlite::{SqliteCatalogStore, SqliteLibraryStore};
use sha2::{Digest, Sha256};
use tempfile::tempdir;
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const INFORMATION: &str = "#インストール情報ファイル ver. 1.00\r\n# 見本の作品\r\n$ExecuteFile = sample.EXE\r\n$RegistryKey = SAMPLEGAME\r\n$RegistryRoot = SAMPLEMAKER\r\n$RegistryInstallDirValue = Install folder\r\n$RegistryInstallTypeValue = Type\r\n$InstallType = 0\r\n&start\r\n\tSample.exe\r\n\tdata\\Sample.exe\r\n&end\r\n";

struct Quiet;

impl PackagePreparationProgressSink for Quiet {
    fn publish(&self, _: &PackagePreparationProgress) -> Result<(), PackagePreparationError> {
        Ok(())
    }
}

impl ScanProgressSink for Quiet {
    fn publish(&self, _: &ScanProgress) -> Result<(), ScannerError> {
        Ok(())
    }
}

impl ScanCancellation for Quiet {
    fn is_cancelled(&self) -> bool {
        false
    }
}

fn shift_jis(text: &str) -> Vec<u8> {
    let (bytes, _, unmappable) = encoding_rs::SHIFT_JIS.encode(text);
    assert!(!unmappable);
    bytes.into_owned()
}

fn write_package(archive: &Path, files: &[(&str, Vec<u8>)]) {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut writer = ZipWriter::new(fs::File::create(archive).expect("archive"));
    for (name, body) in files {
        writer.start_file(*name, options).expect("file entry");
        writer.write_all(body).expect("file body");
    }
    writer.finish().expect("archive");
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0_u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A RAR 4 block: its header CRC, then `body`, then `data`.
fn rar_block(body: &[u8], data: &[u8]) -> Vec<u8> {
    let mut block = (crc32(body) as u16).to_le_bytes().to_vec();
    block.extend_from_slice(body);
    block.extend_from_slice(data);
    block
}

/// A stored file header; `flags` 0x01 continues it from the volume before,
/// 0x02 continues it in the next.
fn rar_file(name: &str, flags: u16, data: &[u8], unpacked_size: u32, crc: u32) -> Vec<u8> {
    let name = name.replace('/', "\\");
    let mut body = vec![0x74];
    body.extend_from_slice(&(flags | 0x8000).to_le_bytes());
    body.extend_from_slice(&(32 + name.len() as u16).to_le_bytes());
    body.extend_from_slice(&(data.len() as u32).to_le_bytes());
    body.extend_from_slice(&unpacked_size.to_le_bytes());
    body.push(2);
    body.extend_from_slice(&crc.to_le_bytes());
    body.extend_from_slice(&0x5D88_0000_u32.to_le_bytes());
    body.extend_from_slice(&[20, 0x30]);
    body.extend_from_slice(&(name.len() as u16).to_le_bytes());
    body.extend_from_slice(&0x20_u32.to_le_bytes());
    body.extend_from_slice(name.as_bytes());
    rar_block(&body, data)
}

/// The two volumes of a stored RAR 4 set named `name.partN.rar`: a program
/// and a note in the first, and a data file split across both.
fn rar_volumes() -> [Vec<u8>; 2] {
    let program = b"MZ the synthetic game".to_vec();
    let note = b"read me\r\n".to_vec();
    let data = (0..250_000_u32)
        .map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect::<Vec<_>>();
    let (first, rest) = data.split_at(100_000);
    let size = data.len() as u32;
    let volume = |first_volume: bool, files: Vec<Vec<u8>>, more: bool| {
        let mut bytes = b"Rar!\x1a\x07\x00".to_vec();
        let flags: u16 = 0x0001 | 0x0010 | if first_volume { 0x0100 } else { 0 };
        let mut main = vec![0x73];
        main.extend_from_slice(&flags.to_le_bytes());
        main.extend_from_slice(&13_u16.to_le_bytes());
        main.extend_from_slice(&[0; 6]);
        bytes.extend(rar_block(&main, &[]));
        bytes.extend(files.concat());
        let mut end = vec![0x7B];
        end.extend_from_slice(&u16::from(more).to_le_bytes());
        end.extend_from_slice(&7_u16.to_le_bytes());
        bytes.extend(rar_block(&end, &[]));
        bytes
    };
    [
        volume(
            true,
            vec![
                rar_file(
                    "Work/Game.exe",
                    0,
                    &program,
                    program.len() as u32,
                    crc32(&program),
                ),
                rar_file("Work/readme.txt", 0, &note, note.len() as u32, crc32(&note)),
                rar_file("Work/data/pack.bin", 0x02, first, size, crc32(first)),
            ],
            true,
        ),
        volume(
            false,
            vec![rar_file(
                "Work/data/pack.bin",
                0x01,
                rest,
                size,
                crc32(&data),
            )],
            false,
        ),
    ]
}

fn write_rar_set(works: &Path, base: &str) {
    for (part, bytes) in rar_volumes().iter().enumerate() {
        fs::write(works.join(format!("{base}.part{}.rar", part + 1)), bytes).expect("volume");
    }
}

/// The launcher reads RAR with the first archive tool it finds, which a
/// machine may lack, or which may not read RAR at all: p7zip without its RAR
/// codec. The bundled 7-Zip reads it, through `DLA_ARCHIVE_TOOL`.
fn rar_reader_present() -> bool {
    let folder = tempdir().expect("temp folder");
    write_rar_set(folder.path(), "probe");
    let first = ["DLA_ARCHIVE_TOOL", "DLA_UNRAR_TOOL"]
        .into_iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
        .chain(["dla-7zip", "7z", "7zz", "unrar"].map(str::to_owned))
        .find_map(|program| {
            Command::new(program)
                .arg("l")
                .arg(folder.path().join("probe.part1.rar"))
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .ok()
        });
    let reads = first.is_some_and(|status| status.success());
    if !reads {
        eprintln!(
            "skipped: the first archive tool here does not read RAR; set DLA_ARCHIVE_TOOL to the bundled dla-7zip"
        );
    }
    reads
}

struct Attempt {
    classified: Option<PackageLaunchCandidate>,
    result: Result<PreparedPackageInstallation, PackagePreparationError>,
    stored: Option<PreparedPackageInstallation>,
    library: PathBuf,
    directory: tempfile::TempDir,
}

/// Installs a package of `files` and gives the classifier's pick, what was
/// prepared, and the library folder.
fn install(
    files: &[(&str, Vec<u8>)],
) -> (
    Option<PackageLaunchCandidate>,
    PreparedPackageInstallation,
    tempfile::TempDir,
) {
    let attempt = attempt(files, |_| {});
    (
        attempt.classified,
        attempt.result.expect("prepared"),
        attempt.directory,
    )
}

/// Tries to install a package of `files` after `catalog` has changed the
/// classifier's inspection as a catalog's hashes would.
fn attempt(files: &[(&str, Vec<u8>)], catalog: impl FnOnce(&mut PackageInspection)) -> Attempt {
    let directory = tempdir().expect("temporary directory");
    let works = directory.path().join("works");
    let library = directory.path().join("library");
    fs::create_dir_all(&works).expect("works");
    fs::create_dir_all(&library).expect("library");
    let archive = works.join("VJ000001.zip");
    write_package(&archive, files);
    let source = SourceArtifact {
        scan_entry_id: ScanEntryId("entry".to_owned()),
        kind: SourceArtifactKind::Archive,
        relative_path: RelativePath::parse("VJ000001.zip").expect("source"),
        size_bytes: Some(fs::metadata(&archive).expect("archive").len()),
        sha256: None,
    };
    let source_set = PackageSourceSet {
        kind: PackageSourceSetKind::SingleArchive,
        volumes: vec![source.clone()],
    };
    let manifest = DesktopPackageManifestReader::new()
        .read_manifest(works.to_str().expect("works"), &source_set)
        .expect("manifest");
    let mut inspection =
        classify_package(source, manifest, None, "2026-12-06T00:00:00Z".to_owned());
    catalog(&mut inspection);
    let classified = inspection.install_plan.preferred_action.clone();
    let store = Arc::new(
        SqliteLibraryStore::open(&directory.path().join("library.sqlite")).expect("library"),
    );
    let id = InstallationId("installation-1".to_owned());
    store
        .create(&Installation {
            id: id.clone(),
            scan_root_id: None,
            root_path: works.to_str().expect("works").to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::NeedsReview,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: InstallationStatus::NeedsReview,
                content_items: vec![],
                launch_candidates: vec![],
                package_inspection: Some(inspection),
            },
            overrides: InstallationOverrides::default(),
            discovered_at: "2026-12-06T00:00:00Z".to_owned(),
            updated_at: "2026-12-06T00:00:00Z".to_owned(),
        })
        .expect("installation");
    let result = PackagePreparationService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        Arc::new(DesktopPackageManifestReader::new()),
        Arc::new(DesktopPackageInstaller::new()),
    )
    .execute(
        ExecutePackagePreparationRequest {
            operation_id: "operation-1".to_owned(),
            installation_id: id.clone(),
            destination_parent: library.to_str().expect("library").to_owned(),
            destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
            archive_retention: ArchiveRetentionPolicy::Keep,
            prepared_at: "2026-12-06T00:01:00Z".to_owned(),
            update_from: None,
        },
        &PackagePreparationCancellationToken::default(),
        &Quiet,
    );
    let stored = store.read_prepared_package(&id).expect("stored package");
    Attempt {
        classified,
        result,
        stored,
        library,
        directory,
    }
}

fn package(information: Option<(&'static str, Vec<u8>)>) -> Vec<(&'static str, Vec<u8>)> {
    let mut files = vec![
        ("Work/Aview.exe", b"MZ viewer".to_vec()),
        ("Work/Sample.exe", b"MZ the synthetic game".to_vec()),
        ("Work/data/Sample.exe", b"MZ the synthetic game".to_vec()),
        ("Work/Setup.exe", b"MZ setup".to_vec()),
        ("Work/readme.txt", b"read me\r\n".to_vec()),
    ];
    files.extend(information);
    files
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// Gives the classifier's candidate at `path` the catalog's `hash`.
fn catalog_hash(inspection: &mut PackageInspection, path: &str, hash: &str) {
    inspection
        .classification
        .launch_candidates
        .iter_mut()
        .find(|candidate| candidate.relative_path.as_str() == path)
        .expect("a candidate at that path")
        .expected_sha256 = Some(hash.to_owned());
}

fn start_of(candidate: Option<&PackageLaunchCandidate>) -> Option<(&str, &[String])> {
    candidate.map(|start| (start.relative_path.as_str(), start.reason_codes.as_slice()))
}

#[test]
fn starts_the_program_the_install_information_names_and_not_the_classifiers_pick() {
    let (classified, prepared, _directory) =
        install(&package(Some(("Work/Install.ifo", shift_jis(INFORMATION)))));

    assert_eq!(
        start_of(classified.as_ref()).map(|(path, _)| path),
        Some("Work/Aview.exe")
    );
    assert_eq!(
        start_of(prepared.preferred_action.as_ref()),
        Some((
            "Work/Sample.exe",
            ["install_information_execute_file".to_owned()].as_slice()
        ))
    );
    assert_eq!(
        prepared.content_root.as_ref().map(RelativePath::as_str),
        Some("Work")
    );
    assert_eq!(prepared.inner_unpack, None);
    let installed = Path::new(&prepared.destination_root).join("Work");
    assert!(installed.join("Sample.exe").is_file());
    assert!(installed.join("Install.ifo").is_file());
}

#[test]
fn keeps_the_classifiers_pick_when_the_install_information_names_no_usable_program() {
    let refused_root =
        INFORMATION.replace("$RegistryRoot = SAMPLEMAKER", "$RegistryRoot = Microsoft");
    let outside = INFORMATION.replace("sample.EXE", r"..\Sample.exe");
    let helper = INFORMATION.replace("sample.EXE", "Setup.exe");
    for (label, information) in [
        (
            "refused registry settings",
            Some(("Work/Install.ifo", shift_jis(&refused_root))),
        ),
        (
            "a program outside its folder",
            Some(("Work/Install.ifo", shift_jis(&outside))),
        ),
        ("a helper", Some(("Work/Install.ifo", shift_jis(&helper)))),
        (
            "not in the content root",
            Some(("Work/data/Install.ifo", shift_jis(INFORMATION))),
        ),
        ("no install information", None),
    ] {
        let (classified, prepared, _directory) = install(&package(information));
        assert_eq!(prepared.preferred_action, classified, "{label}");
        assert_eq!(
            start_of(prepared.preferred_action.as_ref()).map(|(path, _)| path),
            Some("Work/Aview.exe"),
            "{label}"
        );
    }
}

#[test]
fn the_catalog_hash_of_the_named_program_is_kept_and_checked() {
    let game = sha256(b"MZ the synthetic game");
    let attempt = attempt(
        &package(Some(("Work/Install.ifo", shift_jis(INFORMATION)))),
        |inspection| catalog_hash(inspection, "Work/Sample.exe", &game),
    );

    let prepared = attempt.result.expect("prepared");
    let start = prepared.preferred_action.as_ref().expect("start program");
    assert_eq!(start.relative_path.as_str(), "Work/Sample.exe");
    assert_eq!(start.expected_sha256.as_deref(), Some(game.as_str()));
    assert_eq!(attempt.stored, Some(prepared));
}

#[test]
fn a_named_program_that_differs_from_its_catalog_hash_fails_the_install_and_leaves_nothing() {
    let other = sha256(b"MZ another build");
    let attempt = attempt(
        &package(Some(("Work/Install.ifo", shift_jis(INFORMATION)))),
        |inspection| catalog_hash(inspection, "Work/Sample.exe", &other),
    );

    match attempt.result {
        Err(PackagePreparationError::Adapter(message)) => {
            assert_eq!(
                message,
                "the start program's hash does not match the catalog"
            );
        }
        other => panic!("expected the start program hash error, got {other:?}"),
    }
    assert_eq!(attempt.stored, None);
    let left = fs::read_dir(&attempt.library)
        .expect("library")
        .map(|entry| entry.expect("entry").file_name())
        .collect::<Vec<_>>();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_hash_the_catalog_gives_for_another_path_is_not_carried_to_the_named_program() {
    let game = sha256(b"MZ the synthetic game");
    let attempt = attempt(
        &package(Some(("Work/Install.ifo", shift_jis(INFORMATION)))),
        |inspection| {
            inspection
                .classification
                .launch_candidates
                .retain(|candidate| candidate.relative_path.as_str() != "Work/Sample.exe");
            catalog_hash(inspection, "Work/data/Sample.exe", &game);
        },
    );

    let prepared = attempt.result.expect("prepared");
    let start = prepared.preferred_action.as_ref().expect("start program");
    assert_eq!(start.relative_path.as_str(), "Work/Sample.exe");
    assert_eq!(
        start.reason_codes,
        vec!["install_information_execute_file".to_owned()]
    );
    assert_eq!(start.expected_sha256, None);
    assert_eq!(attempt.stored, Some(prepared));
}

/// A scanned folder holding one synthetic archive, the Scanner's finding of
/// it, and the services the Scanner, its install queue, Edit details and
/// Play use on it.
struct Scanned {
    library: PathBuf,
    store: Arc<SqliteLibraryStore>,
    catalog: Arc<SqliteCatalogStore>,
    findings: ScanFindingService,
    session_id: ScanSessionId,
    root_id: ScanRootId,
    finding: ScanFinding,
    _directory: tempfile::TempDir,
}

/// The ZIP no catalog work matches.
fn scanned() -> Scanned {
    let scanned = scan_of(
        |works| {
            write_package(
                &works.join("sample-work.zip"),
                &package(Some(("Work/Install.ifo", shift_jis(INFORMATION)))),
            )
        },
        "sample-work.zip",
    );
    assert_eq!(scanned.finding.kind, ScanFindingKind::Archive);
    assert_eq!(scanned.finding.state, ScanFindingState::Unknown);
    scanned
}

/// A catalog work whose code file names carry, beside the embedded catalog.
const NAMED_WORK: &str = "RJ09999999";

/// Scans a folder `write` fills, and finds the work at `path` in it.
fn scan_of(write: impl FnOnce(&Path), path: &str) -> Scanned {
    let directory = tempdir().expect("temporary directory");
    let works = directory.path().join("works");
    let library = directory.path().join("library");
    fs::create_dir_all(&works).expect("works");
    fs::create_dir_all(&library).expect("library");
    write(&works);
    let mut fixture = dla_catalog::load_test_fixture().expect("catalog fixture");
    let mut named = fixture
        .works
        .iter()
        .find(|work| work.work.synthetic)
        .cloned()
        .expect("a synthetic work");
    named.work.code = NAMED_WORK.to_owned();
    fixture.works.push(named);
    let catalog = Arc::new(
        SqliteCatalogStore::open(&directory.path().join("catalog.sqlite"), &fixture)
            .expect("catalog"),
    );
    let store = Arc::new(
        SqliteLibraryStore::open(&directory.path().join("library.sqlite")).expect("library"),
    );

    let access = Arc::new(ScanAccessRegistry::new());
    let approved = access.approve(&works).expect("approved scan root");
    let desktop = Arc::new(DesktopFilesystem::new(access));
    let scanner = ScanExecutionService::new(
        desktop.clone(),
        desktop,
        catalog.clone(),
        store.clone(),
        Arc::new(Quiet),
        Arc::new(SystemScanClock),
        Arc::new(SystemScanIdentifiers),
    );
    let prepared_scan = scanner
        .prepare(PrepareScanRequest {
            platform: approved.platform.clone(),
            path_key: approved.path_key.clone(),
            display_path: approved.display_path.clone(),
            access_handle: approved.access_handle.clone(),
            options: ScanOptions::default(),
        })
        .expect("prepared scan");
    let scan = scanner
        .execute(prepared_scan, &Quiet)
        .expect("completed scan");

    let findings = ScanFindingService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        Arc::new(InstallationFromScanService::with_package_inspection(
            store.clone(),
            store.clone(),
            Arc::new(DesktopPackageManifestReader::new()),
            catalog.clone(),
        )),
        Arc::new(InstallationReviewService::new(
            catalog.clone(),
            store.clone(),
        )),
    )
    .with_versions(catalog.clone(), store.clone());
    let list = findings.list(&scan.session.id).expect("findings");
    let finding = list
        .findings
        .iter()
        .find(|finding| finding.relative_path == path)
        .cloned()
        .expect("the work's finding");

    Scanned {
        library,
        store,
        catalog,
        findings,
        session_id: scan.session.id,
        root_id: list.root_id.clone(),
        finding,
        _directory: directory,
    }
}

struct NotStarted(Mutex<Option<LaunchExecutionPlan>>);

impl LaunchExecutor for NotStarted {
    fn execute(&self, plan: &LaunchExecutionPlan) -> Result<LaunchExecutionResult, LaunchError> {
        *self.0.lock().expect("plan") = Some(plan.clone());
        Err(LaunchError::adapter("nothing is started in a test"))
    }
}

impl LaunchClock for Quiet {
    fn now(&self) -> String {
        "2026-12-08T00:03:00Z".to_owned()
    }
}

impl Scanned {
    /// Adds the archive as the Scanner's Add does: with a catalog work
    /// picked by hand, or as an unknown work. The install it asks for names
    /// the scan root the finding is in.
    fn add(&self, work_code: Option<&str>) -> (InstallationId, Option<ManualCatalogIdentity>) {
        self.add_finding(work_code, work_code.is_none())
    }

    /// Adds the archive as the work the scan matched.
    fn add_matched(&self) -> (InstallationId, Option<ManualCatalogIdentity>) {
        self.add_finding(None, false)
    }

    fn add_finding(
        &self,
        work_code: Option<&str>,
        unknown: bool,
    ) -> (InstallationId, Option<ManualCatalogIdentity>) {
        let added = self
            .findings
            .add(
                AddScanFindingsRequest {
                    session_id: self.session_id.clone(),
                    findings: vec![AddScanFinding {
                        key: self.finding.key.clone(),
                        work_code: work_code.map(str::to_owned),
                        unknown,
                    }],
                },
                "2026-12-08T00:00:00Z",
            )
            .expect("add");
        let [
            AddedScanFinding::NeedsInstall {
                installation_id,
                identity,
                root_id,
                ..
            },
        ] = added.as_slice()
        else {
            panic!("unexpected outcome: {added:?}");
        };
        assert_eq!(root_id, &self.root_id);
        assert_eq!(
            self.read(installation_id).scan_root_id.as_ref(),
            Some(root_id)
        );
        (installation_id.clone(), identity.clone())
    }

    fn read(&self, id: &InstallationId) -> Installation {
        self.store.read(id).expect("read").expect("installation")
    }

    /// Prepares the archive into the library folder, as the install queue
    /// does before it confirms the review.
    fn unpack(&self, id: &InstallationId) -> PreparedPackageInstallation {
        self.try_unpack(id).expect("prepared")
    }

    fn try_unpack(
        &self,
        id: &InstallationId,
    ) -> Result<PreparedPackageInstallation, PackagePreparationError> {
        self.try_unpack_with(id, PackageDestinationConflictPolicy::Refuse)
    }

    fn try_unpack_with(
        &self,
        id: &InstallationId,
        policy: PackageDestinationConflictPolicy,
    ) -> Result<PreparedPackageInstallation, PackagePreparationError> {
        self.preparation().execute(
            ExecutePackagePreparationRequest {
                operation_id: "operation-1".to_owned(),
                installation_id: id.clone(),
                destination_parent: self.library.to_str().expect("library").to_owned(),
                destination_conflict_policy: policy,
                archive_retention: ArchiveRetentionPolicy::Keep,
                prepared_at: "2026-12-08T00:01:00Z".to_owned(),
                update_from: None,
            },
            &PackagePreparationCancellationToken::default(),
            &Quiet,
        )
    }

    fn preparation(&self) -> PackagePreparationService {
        PackagePreparationService::new(
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            Arc::new(DesktopPackageManifestReader::new()),
            Arc::new(DesktopPackageInstaller::new()),
        )
    }

    fn maintenance(&self) -> LibraryMaintenanceService {
        LibraryMaintenanceService::new(
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            Arc::new(DesktopLibraryMaintenance::new()),
            Arc::new(DesktopPackageManifestReader::new()),
            Arc::new(DesktopPackageInstaller::new()),
        )
    }

    /// What Play hands the program starter, or why Play refuses.
    fn play(
        &self,
        id: &InstallationId,
        activity: &str,
    ) -> Result<LaunchExecutionPlan, LaunchError> {
        let executor = Arc::new(NotStarted(Mutex::new(None)));
        let launched = LaunchService::new(
            self.store.clone(),
            self.store.clone(),
            executor.clone(),
            self.store.clone(),
            Arc::new(Quiet),
        )
        .launch(LaunchInstallationRequest {
            installation_id: id.clone(),
            activity_id: LaunchActivityId(activity.to_owned()),
            attempted_at: "2026-12-08T00:03:00Z".to_owned(),
            program: None,
        });
        let planned = executor.0.lock().expect("plan").take();
        match (launched, planned) {
            (_, Some(plan)) => Ok(plan),
            (Err(error), None) => Err(error),
            (Ok(_), None) => panic!("a launch without a plan"),
        }
    }
}

fn starts_the_named_program(plan: &LaunchExecutionPlan, prepared: &PreparedPackageInstallation) {
    assert_eq!(plan.root_path, prepared.destination_root);
    assert_eq!(plan.relative_target.as_str(), "Work/Sample.exe");
    let program = Path::new(&plan.root_path).join(plan.relative_target.as_str());
    assert!(program.is_file());
    assert!(program.with_file_name("Install.ifo").is_file());
}

#[test]
fn an_archive_added_as_an_unknown_work_ends_ready_and_starts_its_named_program() {
    let scanned = scanned();
    let (id, identity) = scanned.add(None);
    assert_eq!(identity, Some(ManualCatalogIdentity::Unidentified));

    // Until the install confirms the review, the record has no identity.
    let waiting = scanned.read(&id);
    assert_eq!(waiting.status, InstallationStatus::NeedsReview);
    assert_eq!(waiting.overrides.catalog_identity, None);
    assert_eq!(
        waiting.detection.suggested_status,
        InstallationStatus::Ready
    );
    assert_eq!(
        start_of(
            waiting
                .detection
                .package_inspection
                .as_ref()
                .and_then(|inspection| inspection.install_plan.preferred_action.as_ref())
        )
        .map(|(path, _)| path),
        Some("Work/Aview.exe")
    );

    let prepared = scanned.unpack(&id);
    let saved = scanned
        .findings
        .confirm(&scanned.read(&id), identity, "2026-12-08T00:01:30Z")
        .expect("confirmed");

    assert_eq!(
        start_of(prepared.preferred_action.as_ref()),
        Some((
            "Work/Sample.exe",
            ["install_information_execute_file".to_owned()].as_slice()
        ))
    );
    assert_eq!(
        scanned.store.read_prepared_package(&id).expect("stored"),
        Some(prepared.clone())
    );
    assert_eq!(saved.status, InstallationStatus::Ready);
    assert_eq!(
        saved.overrides.catalog_identity,
        Some(ManualCatalogIdentity::Unidentified)
    );
    assert_eq!(saved.overrides.preferred_action, None);
    assert_eq!(scanned.read(&id), saved);
    starts_the_named_program(&scanned.play(&id, "launch-1").expect("plan"), &prepared);
}

#[test]
fn an_archive_with_a_catalog_work_picked_by_hand_ends_ready_and_starts_its_named_program() {
    let scanned = scanned();
    let (id, identity) = scanned.add(Some("dla-synth-0001"));
    let picked = ManualCatalogIdentity::CatalogWork {
        work_code: "DLA-SYNTH-0001".to_owned(),
    };
    assert_eq!(identity, Some(picked.clone()));
    assert_eq!(scanned.read(&id).status, InstallationStatus::NeedsReview);

    // The Library's "+ Add" saves a picked work before unpacking, so its
    // folder is named by that code. Waiting for its install, the work is
    // then ready as a matched archive is.
    let waiting = InstallationLibrary::new(scanned.store.clone())
        .replace_overrides(
            &id,
            InstallationOverrides {
                catalog_identity: Some(picked.clone()),
                ..InstallationOverrides::default()
            },
            "2026-12-08T00:00:30Z".to_owned(),
        )
        .expect("identity before unpacking");
    assert_eq!(waiting.status, InstallationStatus::Ready);
    assert_eq!(waiting.overrides.reviewed_at, None);

    let prepared = scanned.unpack(&id);
    assert_eq!(
        Path::new(&prepared.destination_root)
            .file_name()
            .and_then(|name| name.to_str()),
        Some("DLA-SYNTH-0001")
    );
    let saved = scanned
        .findings
        .confirm(&scanned.read(&id), identity, "2026-12-08T00:01:30Z")
        .expect("confirmed");

    assert_eq!(saved.status, InstallationStatus::Ready);
    assert_eq!(saved.overrides.catalog_identity, Some(picked));
    starts_the_named_program(&scanned.play(&id, "launch-1").expect("plan"), &prepared);
}

#[test]
fn an_archive_left_in_review_before_the_fix_is_ready_once_edit_details_saves_it() {
    let scanned = scanned();
    let (id, _) = scanned.add(None);
    let prepared = scanned.unpack(&id);

    // The record as the launcher left it before 2026-12-08: the scan's
    // suggestion held in review for want of an identity, then the review
    // confirmed as an unknown work.
    let mut held = scanned.read(&id).detection;
    held.suggested_status = InstallationStatus::NeedsReview;
    scanned
        .store
        .replace_detection(
            &id,
            &held,
            InstallationStatus::NeedsReview,
            "2026-12-08T00:01:30Z",
        )
        .expect("held detection");
    scanned
        .store
        .replace_overrides(
            &id,
            &InstallationOverrides {
                catalog_identity: Some(ManualCatalogIdentity::Unidentified),
                reviewed_at: Some("2026-12-08T00:01:30Z".to_owned()),
                ..InstallationOverrides::default()
            },
            InstallationStatus::NeedsReview,
            "2026-12-08T00:01:30Z",
        )
        .expect("confirmed review");
    assert_eq!(scanned.store.list().expect("the Library lists it").len(), 1);
    assert_eq!(scanned.read(&id).status, InstallationStatus::NeedsReview);
    assert!(matches!(
        scanned.play(&id, "launch-1"),
        Err(LaunchError::NeedsReview)
    ));

    // What Edit details sends for an installed archive kept as unknown.
    let saved = InstallationReviewService::new(scanned.catalog.clone(), scanned.store.clone())
        .save(
            InstallationReviewRequest {
                installation_id: id.clone(),
                catalog_identity: Some(ManualCatalogIdentity::Unidentified),
                custom_title: None,
                preferred_action: None,
                content_items: Vec::new(),
            },
            "2026-12-08T00:02:00Z".to_owned(),
        )
        .expect("saved details");

    assert_eq!(saved.status, InstallationStatus::Ready);
    assert_eq!(saved.detection.suggested_status, InstallationStatus::Ready);
    assert_eq!(scanned.read(&id), saved);
    starts_the_named_program(&scanned.play(&id, "launch-2").expect("plan"), &prepared);
}

#[test]
fn forgetting_an_unpacked_archive_leaves_its_folder_and_the_next_install_fails_on_it() {
    let scanned = scanned();
    let (id, _) = scanned.add(None);
    let prepared = scanned.unpack(&id);

    // What the install queue did when a cancel came after the unpack: the
    // record forgotten as for a cancel while unpacking, the files kept.
    scanned
        .maintenance()
        .remove_from_library(&id)
        .expect("forgotten");

    assert_eq!(scanned.store.read(&id).expect("read"), None);
    assert!(Path::new(&prepared.destination_root).is_dir());
    let (again, _) = scanned.add(None);
    assert_eq!(again, id);
    let destination = scanned
        .preparation()
        .inspect_destination(
            &again,
            scanned.library.to_str().expect("library").to_owned(),
        )
        .expect("destination");
    assert_eq!(
        destination.state,
        PackageDestinationState::ManagedSameInstallation
    );
    assert_eq!(destination.keep_both_destination_name, None);
    match scanned.try_unpack(&again) {
        Err(PackagePreparationError::Adapter(message)) => assert_eq!(
            message,
            "the destination is already managed for this installation"
        ),
        other => panic!("expected the managed destination error, got {other:?}"),
    }
}

#[test]
fn undo_after_the_unpack_uninstalls_and_the_next_install_goes_through() {
    let scanned = scanned();
    let (id, identity) = scanned.add(None);
    let prepared = scanned.unpack(&id);
    scanned
        .findings
        .confirm(&scanned.read(&id), identity, "2026-12-08T00:01:30Z")
        .expect("confirmed");

    scanned.maintenance().uninstall(&id).expect("uninstalled");

    assert_eq!(scanned.store.read(&id).expect("read"), None);
    assert!(!Path::new(&prepared.destination_root).exists());
    let (again, _) = scanned.add(None);
    assert_eq!(
        scanned
            .preparation()
            .inspect_destination(
                &again,
                scanned.library.to_str().expect("library").to_owned()
            )
            .expect("destination")
            .state,
        PackageDestinationState::Available
    );
    assert_eq!(
        scanned.unpack(&again).destination_root,
        prepared.destination_root
    );
}

#[test]
fn an_unknown_archive_whose_folder_was_taken_ends_ready_after_keep_both() {
    let scanned = scanned();
    let (id, identity) = scanned.add(None);
    fs::create_dir_all(scanned.library.join("sample-work")).expect("a folder of the user's");
    fs::write(scanned.library.join("sample-work/notes.txt"), b"mine").expect("user file");
    let taken = scanned
        .preparation()
        .inspect_destination(&id, scanned.library.to_str().expect("library").to_owned())
        .expect("destination");
    assert_eq!(taken.state, PackageDestinationState::OccupiedUnknown);
    assert!(scanned.try_unpack(&id).is_err());

    // Keep both queues the work again with the identity the add chose.
    let prepared = scanned
        .try_unpack_with(&id, PackageDestinationConflictPolicy::KeepBoth)
        .expect("kept both");
    let saved = scanned
        .findings
        .confirm(&scanned.read(&id), identity, "2026-12-08T00:01:30Z")
        .expect("confirmed");

    assert_eq!(
        Path::new(&prepared.destination_root)
            .file_name()
            .and_then(|name| name.to_str()),
        taken.keep_both_destination_name.as_deref()
    );
    assert!(scanned.library.join("sample-work/notes.txt").is_file());
    assert_eq!(saved.status, InstallationStatus::Ready);
    assert_eq!(
        saved.overrides.catalog_identity,
        Some(ManualCatalogIdentity::Unidentified)
    );
    starts_the_named_program(&scanned.play(&id, "launch-1").expect("plan"), &prepared);
}

#[test]
fn a_set_of_rar_volumes_ends_ready_and_starts_its_program_matched_or_unknown() {
    if !rar_reader_present() {
        return;
    }
    for (base, matched) in [(NAMED_WORK, true), ("sample-work", false)] {
        let part1 = format!("{base}.part1.rar");
        let scanned = scan_of(|works| write_rar_set(works, base), &part1);
        assert_eq!(scanned.finding.kind, ScanFindingKind::Archive);
        assert_eq!(scanned.finding.volume_count, 2);
        assert_eq!(
            scanned.finding.state,
            if matched {
                ScanFindingState::Ready
            } else {
                ScanFindingState::Unknown
            }
        );
        let (id, identity) = if matched {
            scanned.add_matched()
        } else {
            scanned.add(None)
        };

        let waiting = scanned.read(&id);
        assert!(waiting.detection.launch_candidates.is_empty(), "{base}");
        assert_eq!(
            waiting.detection.suggested_status,
            InstallationStatus::Ready,
            "{base}"
        );
        let prepared = scanned.unpack(&id);
        let saved = scanned
            .findings
            .confirm(&scanned.read(&id), identity, "2026-12-08T00:01:30Z")
            .expect("confirmed");

        assert_eq!(saved.status, InstallationStatus::Ready, "{base}");
        assert_eq!(
            saved
                .detection
                .catalog_identity
                .map(|identity| identity.work_code),
            matched.then(|| NAMED_WORK.to_owned())
        );
        let plan = scanned.play(&id, "launch-1").expect("plan");
        assert_eq!(plan.root_path, prepared.destination_root);
        assert_eq!(plan.relative_target.as_str(), "Work/Game.exe");
        assert_eq!(
            fs::read(Path::new(&plan.root_path).join("Work/data/pack.bin"))
                .expect("joined data")
                .len(),
            250_000
        );
    }
}

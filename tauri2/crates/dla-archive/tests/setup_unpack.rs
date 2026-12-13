//! A package that holds one known installer is unpacked as data in place of
//! that installer, end to end: the store, the preparation, the check and
//! the repair. The installers are built here byte by byte: a small PE32
//! program with an LHA archive behind it, as the LHA self-extractors made
//! them. Nothing is ever run but 7-Zip. A package of one other file at its
//! top installs there as it is.

use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
};

use dla_application::{
    installation::InstallationStore,
    maintenance::{LibraryMaintenanceError, LibraryMaintenanceService},
    package_inspection::PackageManifestReader,
    package_preparation::{
        ExecutePackagePreparationRequest, PackageDestinationConflictPolicy,
        PackagePreparationCancellationToken, PackagePreparationError,
        PackagePreparationProgressSink, PackagePreparationService, PackagePreparationStore,
        UnpackedFileStore,
    },
};
use dla_archive::{
    DesktopLibraryMaintenance, DesktopPackageInstaller, DesktopPackageManifestReader,
};
use dla_detection::classify_package;
use dla_domain::{
    installation::{
        Installation, InstallationDetection, InstallationId, InstallationOverrides,
        InstallationPlatform, InstallationStatus, LaunchActionKind, RelativePath,
    },
    maintenance::InstallationHealthState,
    package::{
        ArchiveRetentionPolicy, InnerUnpackFile, PackageInspection, PackagePreparationProgress,
        PackagePreparationStage, PackageSourceSet, PackageSourceSetKind,
        PreparedPackageInstallation, SelfExtractorFamily, SourceArtifact, SourceArtifactKind,
    },
    scanner::ScanEntryId,
};
use dla_sqlite::SqliteLibraryStore;
use tempfile::{TempDir, tempdir};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const ARCHIVE_OFFSET: usize = 0x400;

fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0_u16, |crc, byte| {
        (0..8).fold(crc ^ u16::from(*byte), |crc, _| {
            if crc & 1 == 1 {
                (crc >> 1) ^ 0xa001
            } else {
                crc >> 1
            }
        })
    })
}

/// One stored (`-lh0-`) entry with a level-0 header.
fn lha_entry(name: &[u8], body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(body.len()).expect("entry size");
    let mut header = b"-lh0-".to_vec();
    header.extend_from_slice(&size.to_le_bytes());
    header.extend_from_slice(&size.to_le_bytes());
    header.extend_from_slice(&0x5a5a_0000_u32.to_le_bytes());
    header.push(0x20);
    header.push(0);
    header.push(u8::try_from(name.len()).expect("name length"));
    header.extend_from_slice(name);
    header.extend_from_slice(&crc16(body).to_le_bytes());
    let checksum = header
        .iter()
        .fold(0_u8, |sum, byte| sum.wrapping_add(*byte));
    let mut entry = vec![u8::try_from(header.len()).expect("header size"), checksum];
    entry.extend_from_slice(&header);
    entry.extend_from_slice(body);
    entry
}

fn lha(entries: &[(&[u8], &[u8])]) -> Vec<u8> {
    let mut archive = entries
        .iter()
        .flat_map(|(name, body)| lha_entry(name, body))
        .collect::<Vec<_>>();
    archive.push(0);
    archive
}

/// A PE32 program of one section that ends at `ARCHIVE_OFFSET`, with the
/// LHA self-extractor's mark in its DOS header when `marked`.
fn pe32_program(marked: bool) -> Vec<u8> {
    let mut program = vec![0_u8; ARCHIVE_OFFSET];
    program[..2].copy_from_slice(b"MZ");
    if marked {
        program[0x24..0x2e].copy_from_slice(b"LHA's SFX ");
    }
    program[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
    let mut header = b"PE\0\0".to_vec();
    for value in [0x14c_u16, 1] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&[0; 12]);
    for value in [0xe0_u16, 0x0102] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&0x10b_u16.to_le_bytes());
    header.extend_from_slice(&[6, 0]);
    for value in [
        0x200_u32, 0, 0, 0x1000, 0x1000, 0x2000, 0x40_0000, 0x1000, 0x200,
    ] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for value in [4_u16, 0, 0, 0, 4, 0] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for value in [0_u32, 0x2000, 0x200, 0] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for value in [2_u16, 0] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    for value in [0x10_0000_u32, 0x1000, 0x10_0000, 0x1000, 0, 16] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&[0; 16 * 8]);
    header.extend_from_slice(b".text\0\0\0");
    for value in [0x10_u32, 0x1000, 0x200, 0x200, 0, 0] {
        header.extend_from_slice(&value.to_le_bytes());
    }
    header.extend_from_slice(&[0; 4]);
    header.extend_from_slice(&0x6000_0020_u32.to_le_bytes());
    program[0x40..0x40 + header.len()].copy_from_slice(&header);
    program[0x200] = 0xc3;
    program
}

fn settings(command: &str) -> Vec<u8> {
    format!(
        "$WindowTitle=Synthetic\r\n$InstallDir=%ProgramFiles%\\Synthetic\r\n$Command={command}\r\n"
    )
    .into_bytes()
}

/// The installer most tests unpack: its message, its settings, the game and
/// a file in a folder.
fn lha_installer(command: &str) -> Vec<u8> {
    let script = settings(command);
    let mut installer = pe32_program(true);
    installer.extend(lha(&[
        (b"!", b"Install it?"),
        (b"$", &script),
        (b"GAME.EXE", b"MZ synthetic game"),
        (b"DATA\\readme.txt", b"read me\r\n"),
    ]));
    installer
}

fn seven_zip_present() -> bool {
    let present = std::env::var("DLA_ARCHIVE_TOOL")
        .ok()
        .into_iter()
        .chain(["dla-7zip", "7zz", "7z"].map(str::to_owned))
        .any(|program| {
            Command::new(program)
                .arg("i")
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok()
        });
    if !present {
        eprintln!("skipped: no 7-Zip on this machine");
    }
    present
}

fn path(value: &str) -> RelativePath {
    RelativePath::parse(value).expect("path")
}

struct Recorded {
    stages: Mutex<Vec<PackagePreparationStage>>,
    cancel_on: Option<(PackagePreparationStage, PackagePreparationCancellationToken)>,
    /// The library whose staging folder is listed when the installer starts
    /// to unpack, and what it held then.
    watch: Option<PathBuf>,
    staged: Mutex<Vec<String>>,
}

impl PackagePreparationProgressSink for Recorded {
    fn publish(
        &self,
        progress: &PackagePreparationProgress,
    ) -> Result<(), PackagePreparationError> {
        let first_unpack = progress.stage == PackagePreparationStage::UnpackingSetup
            && !self
                .stages
                .lock()
                .expect("stages")
                .contains(&progress.stage);
        if let Some(library) = self.watch.as_ref().filter(|_| first_unpack) {
            let staging = fs::read_dir(library)
                .expect("library")
                .map(|entry| entry.expect("entry").path())
                .find(|path| {
                    path.file_name()
                        .is_some_and(|name| name.to_string_lossy().starts_with(".dla-stage-"))
                })
                .expect("staging folder");
            let mut names = fs::read_dir(staging)
                .expect("staging")
                .map(|entry| {
                    entry
                        .expect("entry")
                        .file_name()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect::<Vec<_>>();
            names.sort();
            *self.staged.lock().expect("staged") = names;
        }
        self.stages.lock().expect("stages").push(progress.stage);
        if let Some((stage, token)) = &self.cancel_on
            && *stage == progress.stage
        {
            token.cancel();
        }
        Ok(())
    }
}

/// A work added from a ZIP in `works/`, to be installed into `library/`.
/// Its scan is the package classifier's own, without a catalog.
struct Work {
    _directory: TempDir,
    works: PathBuf,
    library: PathBuf,
    store: Arc<SqliteLibraryStore>,
    id: InstallationId,
    inspection: PackageInspection,
}

impl Work {
    fn new(files: &[(&str, &[u8])], folders: &[&str]) -> Self {
        let directory = tempdir().expect("temporary directory");
        let works = directory.path().join("works");
        let library = directory.path().join("library");
        fs::create_dir_all(&works).expect("works");
        fs::create_dir_all(&library).expect("library");
        let archive = works.join("VJ000001.zip");
        write_package(&archive, files, folders);
        let source = SourceArtifact {
            scan_entry_id: ScanEntryId("entry".to_owned()),
            kind: SourceArtifactKind::Archive,
            relative_path: path("VJ000001.zip"),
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
        let inspection =
            classify_package(source, manifest, None, "2026-12-06T00:00:00Z".to_owned());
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
                    package_inspection: Some(inspection.clone()),
                },
                overrides: InstallationOverrides::default(),
                discovered_at: "2026-12-06T00:00:00Z".to_owned(),
                updated_at: "2026-12-06T00:00:00Z".to_owned(),
            })
            .expect("installation");
        Self {
            _directory: directory,
            works,
            library,
            store,
            id,
            inspection,
        }
    }

    fn prepare(
        &self,
        progress: &Recorded,
        cancellation: &PackagePreparationCancellationToken,
        archive_retention: ArchiveRetentionPolicy,
    ) -> Result<PreparedPackageInstallation, PackagePreparationError> {
        PackagePreparationService::new(
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            Arc::new(DesktopPackageManifestReader::new()),
            Arc::new(DesktopPackageInstaller::new()),
        )
        .execute(
            ExecutePackagePreparationRequest {
                operation_id: "operation-1".to_owned(),
                installation_id: self.id.clone(),
                destination_parent: self.library.to_str().expect("library").to_owned(),
                destination_conflict_policy: PackageDestinationConflictPolicy::Refuse,
                archive_retention,
                prepared_at: "2026-12-06T00:01:00Z".to_owned(),
                update_from: None,
            },
            cancellation,
            progress,
        )
    }

    fn prepare_quietly(&self) -> Result<PreparedPackageInstallation, PackagePreparationError> {
        self.prepare(
            &recorded(None),
            &PackagePreparationCancellationToken::default(),
            ArchiveRetentionPolicy::Keep,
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

    /// The files under the library, the launcher's own marker aside.
    fn installed(&self) -> Vec<String> {
        let mut files = walk(&self.library)
            .into_iter()
            .filter(|file| !file.ends_with("/.dla-installation.json"))
            .collect::<Vec<_>>();
        files.sort();
        files
    }

    fn marker(&self) -> serde_json::Value {
        serde_json::from_slice(
            &fs::read(self.library.join("VJ000001/.dla-installation.json")).expect("marker"),
        )
        .expect("marker")
    }

    fn prepared(&self) -> PreparedPackageInstallation {
        self.store
            .read_prepared_package(&self.id)
            .expect("read")
            .expect("prepared")
    }

    fn unpacked_files(&self) -> Vec<(String, u64)> {
        self.store
            .read_unpacked_files(&self.id)
            .expect("unpacked files")
            .into_iter()
            .map(|file| (file.relative_path.as_str().to_owned(), file.size_bytes))
            .collect()
    }

    fn library_is_empty(&self) -> bool {
        fs::read_dir(&self.library)
            .expect("library")
            .next()
            .is_none()
    }
}

/// Stored, not compressed, so that a package rewritten with bodies of the
/// same lengths keeps its size.
fn write_package(archive: &Path, files: &[(&str, &[u8])], folders: &[&str]) {
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let mut writer = ZipWriter::new(fs::File::create(archive).expect("archive"));
    for folder in folders {
        writer
            .add_directory(*folder, options)
            .expect("folder entry");
    }
    for (name, body) in files {
        writer.start_file(*name, options).expect("file entry");
        writer.write_all(body).expect("file body");
    }
    writer.finish().expect("archive");
}

fn recorded(
    cancel_on: Option<(PackagePreparationStage, PackagePreparationCancellationToken)>,
) -> Recorded {
    Recorded {
        stages: Mutex::new(Vec::new()),
        cancel_on,
        watch: None,
        staged: Mutex::new(Vec::new()),
    }
}

fn walk(root: &Path) -> Vec<String> {
    let mut files = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("folder") {
            let entry = entry.expect("entry");
            if entry.file_type().expect("type").is_dir() {
                folders.push(entry.path());
            } else {
                let relative = entry.path().strip_prefix(root).expect("inside").to_owned();
                files.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    files
}

#[test]
fn an_lha_installer_is_unpacked_in_its_own_place_and_starts_its_named_program() {
    if !seven_zip_present() {
        return;
    }
    let installer = lha_installer("game.exe");
    let work = Work::new(&[("作品/Setup.exe", &installer)], &[]);
    let progress = recorded(None);

    let prepared = work
        .prepare(
            &progress,
            &PackagePreparationCancellationToken::default(),
            ArchiveRetentionPolicy::Keep,
        )
        .expect("prepared");

    assert_eq!(
        work.installed(),
        ["VJ000001/作品/DATA/readme.txt", "VJ000001/作品/GAME.EXE"]
    );
    let action = prepared.preferred_action.as_ref().expect("start program");
    assert_eq!(action.relative_path, path("作品/GAME.EXE"));
    assert_eq!(action.reason_codes, ["setup_command"]);
    assert_eq!(action.supported_platforms, [InstallationPlatform::Windows]);
    assert_eq!(action.expected_sha256, None);
    assert_eq!(prepared.content_root, Some(path("作品")));
    assert_eq!(
        (prepared.installed_file_count, prepared.installed_bytes),
        (2, 26)
    );
    let unpacked = prepared.inner_unpack.as_ref().expect("unpacked installer");
    assert_eq!(unpacked.family, SelfExtractorFamily::LhaSfx);
    assert_eq!(unpacked.setup.relative_path, path("作品/Setup.exe"));
    assert_eq!(unpacked.setup.size_bytes, installer.len() as u64);
    assert_eq!(unpacked.setup.sha256.len(), 64);
    assert_eq!(
        work.unpacked_files(),
        [
            ("作品/DATA/readme.txt".to_owned(), 9),
            ("作品/GAME.EXE".to_owned(), 17)
        ]
    );
    let marker = work.marker();
    assert_eq!(marker["installedFileCount"], 2);
    assert_eq!(marker["installedBytes"], 26);
    let stages = progress.stages.lock().expect("stages").clone();
    let at = |stage| {
        stages
            .iter()
            .position(|seen| *seen == stage)
            .expect("stage")
    };
    assert!(at(PackagePreparationStage::Verifying) < at(PackagePreparationStage::UnpackingSetup));
    assert!(at(PackagePreparationStage::UnpackingSetup) < at(PackagePreparationStage::Activating));
    assert_eq!(work.prepared(), prepared);

    let report = work
        .maintenance()
        .verify(&work.id, "2026-12-06T00:02:00Z".to_owned())
        .expect("verify");
    assert_eq!(
        (
            report.expected_files,
            report.present_files,
            report.missing_files,
            report.modified_files,
            report.unexpected_files
        ),
        (2, 2, 0, 0, 0)
    );
}

#[test]
fn an_installer_at_the_top_of_the_package_is_unpacked_at_the_top() {
    if !seven_zip_present() {
        return;
    }
    // The classifier starts a program at the top unless its name marks a
    // helper, as `setup` does; neither gives the installation a subfolder.
    for (setup, classified) in [("Setup.exe", None), ("Viper.exe", Some("Viper.exe"))] {
        let work = Work::new(&[(setup, &lha_installer("GAME.EXE"))], &[]);
        assert_eq!(work.inspection.install_plan.content_root, None, "{setup}");
        assert_eq!(
            work.inspection
                .install_plan
                .preferred_action
                .as_ref()
                .map(|action| action.relative_path.as_str()),
            classified
        );
        let mut progress = recorded(None);
        progress.watch = Some(work.library.clone());

        let prepared = work
            .prepare(
                &progress,
                &PackagePreparationCancellationToken::default(),
                ArchiveRetentionPolicy::Keep,
            )
            .expect("prepared");

        // The installer unpacked beside the launcher's own staging entries,
        // and its files took the installer's place among them.
        assert_eq!(
            *progress.staged.lock().expect("staged"),
            [".dla-setup-unpack", ".dla-stage.json", setup]
        );
        assert_eq!(
            work.installed(),
            ["VJ000001/DATA/readme.txt", "VJ000001/GAME.EXE"]
        );
        assert_eq!(
            prepared
                .preferred_action
                .as_ref()
                .map(|action| action.relative_path.as_str()),
            Some("GAME.EXE")
        );
        assert_eq!(prepared.content_root, None);
        assert_eq!(
            work.unpacked_files(),
            [
                ("DATA/readme.txt".to_owned(), 9),
                ("GAME.EXE".to_owned(), 17)
            ]
        );
        assert_eq!(work.marker()["installedFileCount"], 2);
    }
}

#[test]
fn a_command_that_names_no_unpacked_file_leaves_the_choice_to_the_classifier() {
    if !seven_zip_present() {
        return;
    }
    let installer = lha_installer("MISSING.EXE");
    let work = Work::new(&[("Work/Setup.exe", &installer)], &[]);

    let prepared = work.prepare_quietly().expect("prepared");

    let action = prepared.preferred_action.expect("start program");
    assert_eq!(action.relative_path, path("Work/GAME.EXE"));
    assert!(!action.reason_codes.contains(&"setup_command".to_owned()));
    assert!(
        action
            .reason_codes
            .contains(&"conventional_game_executable".to_owned())
    );
    assert_eq!(prepared.content_root, Some(path("Work")));
    assert!(prepared.inner_unpack.is_some());
}

#[test]
fn an_installer_of_music_only_starts_as_a_package_of_that_music_would() {
    if !seven_zip_present() {
        return;
    }
    let script = settings("PLAYER.EXE");
    let mut installer = pe32_program(true);
    installer.extend(lha(&[
        (b"!", b"Install it?"),
        (b"$", &script),
        (b"02.WAV", b"RIFF two"),
        (b"01.WAV", b"RIFF one"),
    ]));
    let work = Work::new(&[("Work/Setup.exe", &installer)], &[]);

    let prepared = work.prepare_quietly().expect("prepared");

    assert_eq!(
        work.installed(),
        ["VJ000001/Work/01.WAV", "VJ000001/Work/02.WAV"]
    );
    let action = prepared.preferred_action.expect("start action");
    assert_eq!(action.action, LaunchActionKind::PlayAudio);
    assert_eq!(action.relative_path, path("Work/01.WAV"));
    assert_eq!(prepared.content_root, Some(path("Work")));
}

#[test]
fn a_program_with_another_archive_behind_it_is_installed_as_it_is() {
    if !seven_zip_present() {
        return;
    }
    let mut appended = Vec::new();
    let mut writer = ZipWriter::new(std::io::Cursor::new(&mut appended));
    writer
        .start_file("GAME.EXE", SimpleFileOptions::default())
        .expect("entry");
    writer.write_all(b"MZ").expect("body");
    writer.finish().expect("zip");
    for marked in [false, true] {
        let mut program = pe32_program(marked);
        program.extend_from_slice(&appended);
        let work = Work::new(&[("Work/Setup.exe", &program)], &[]);

        let prepared = work.prepare_quietly().expect("prepared");

        assert_eq!(prepared.inner_unpack, None, "marked: {marked}");
        assert_eq!(
            prepared.preferred_action,
            work.inspection.install_plan.preferred_action
        );
        assert_eq!(work.installed(), ["VJ000001/Work/Setup.exe"]);
        assert_eq!(prepared.installed_file_count, 1);
        assert!(work.unpacked_files().is_empty());
    }
}

#[test]
fn an_installer_with_names_that_are_not_plain_or_safe_is_installed_as_it_is() {
    if !seven_zip_present() {
        return;
    }
    let script = settings("GAME.EXE");
    // ゲーム.txt in Shift-JIS, and a name that climbs out of the folder.
    let shift_jis: &[u8] = &[0x83, 0x51, 0x81, 0x5b, 0x83, 0x80, b'.', b't', b'x', b't'];
    for name in [shift_jis, b"..\\evil.txt".as_slice()] {
        let mut installer = pe32_program(true);
        installer.extend(lha(&[
            (b"!", b"x"),
            (b"$", &script),
            (b"GAME.EXE", b"g"),
            (name, b"e"),
        ]));
        let work = Work::new(&[("Work/Setup.exe", &installer)], &[]);

        let prepared = work.prepare_quietly().expect("prepared");

        assert_eq!(prepared.inner_unpack, None);
        assert_eq!(work.installed(), ["VJ000001/Work/Setup.exe"]);
    }
}

#[test]
fn an_installer_holding_names_the_launcher_keeps_is_installed_as_it_is() {
    if !seven_zip_present() {
        return;
    }
    let script = settings("GAME.EXE");
    for (setup, reserved) in [
        ("Work/Setup.exe", b".dla-stage.json".as_slice()),
        ("Setup.exe", b".dla-installation.json".as_slice()),
        ("Setup.exe", b".dla-setup-unpack\\GAME.EXE".as_slice()),
    ] {
        let mut installer = pe32_program(true);
        installer.extend(lha(&[
            (b"!", b"x"),
            (b"$", &script),
            (b"GAME.EXE", b"g"),
            (reserved, b"{}"),
        ]));
        let work = Work::new(&[(setup, &installer)], &[]);

        let prepared = work.prepare_quietly().expect("prepared");

        assert_eq!(prepared.inner_unpack, None, "{setup}");
        assert_eq!(work.installed(), [format!("VJ000001/{setup}")]);
    }
}

#[test]
fn launcher_paths_inside_the_package_are_refused() {
    if !seven_zip_present() {
        return;
    }
    let work = Work::new(
        &[(".dla-setup-unpack/Setup.exe", &lha_installer("GAME.EXE"))],
        &[],
    );

    let error = work.prepare_quietly().expect_err("reserved package path");

    assert!(error.to_string().contains("reserved"), "{error}");
    assert!(work.library_is_empty());
}

#[test]
fn an_installer_may_hold_a_file_of_its_own_name() {
    if !seven_zip_present() {
        return;
    }
    let script = settings("Game.exe");
    let mut installer = pe32_program(true);
    installer.extend(lha(&[
        (b"!", b"Install it?"),
        (b"$", &script),
        (b"Game.exe", b"MZ synthetic game"),
        (b"DATA\\readme.txt", b"read me\r\n"),
    ]));
    for (setup, folder) in [("Work/Game.exe", "Work/"), ("Game.exe", "")] {
        let work = Work::new(&[(setup, &installer)], &[]);

        let prepared = work.prepare_quietly().expect("prepared");

        assert_eq!(
            work.installed(),
            [
                format!("VJ000001/{folder}DATA/readme.txt"),
                format!("VJ000001/{folder}Game.exe")
            ]
        );
        assert_eq!(
            fs::read(work.library.join(format!("VJ000001/{folder}Game.exe"))).expect("game"),
            b"MZ synthetic game"
        );
        let action = prepared.preferred_action.as_ref().expect("start program");
        assert_eq!(action.relative_path, path(setup));
        assert_eq!(action.reason_codes, ["setup_command"]);
        assert_eq!(
            prepared
                .inner_unpack
                .as_ref()
                .map(|unpacked| &unpacked.setup.relative_path),
            Some(&path(setup))
        );
        if folder.is_empty() {
            continue;
        }

        fs::remove_file(work.library.join("VJ000001/Work/Game.exe")).expect("lose the game");
        let maintenance = work.maintenance();
        let report = maintenance
            .verify(&work.id, "2026-12-06T00:02:00Z".to_owned())
            .expect("verify");
        assert!(report.repairable);
        assert_eq!(report.issues[0].relative_path, Some(path("Work/Game.exe")));
        maintenance
            .repair(
                &work.id,
                "repair-1".to_owned(),
                "2026-12-06T00:03:00Z".to_owned(),
            )
            .expect("repair");
        assert_eq!(
            fs::read(work.library.join("VJ000001/Work/Game.exe")).expect("game"),
            b"MZ synthetic game"
        );
        assert_eq!(
            work.unpacked_files(),
            [
                ("Work/DATA/readme.txt".to_owned(), 9),
                ("Work/Game.exe".to_owned(), 17)
            ]
        );
    }
}

#[test]
fn an_unpacked_file_never_takes_the_place_of_a_folder_the_package_holds() {
    if !seven_zip_present() {
        return;
    }
    let installer = lha_installer("GAME.EXE");
    // Beside the installer, the package holds an empty folder named as a
    // file or a folder the installer unpacks, in another case.
    for (setup, folder) in [("Work/Setup.exe", "Work/game.exe"), ("Setup.exe", "data")] {
        let work = Work::new(&[(setup, &installer)], &[folder]);

        let error = work.prepare_quietly().expect_err("collision");

        assert!(error.to_string().contains("take the place"), "{error}");
        assert!(work.library_is_empty());
        assert!(
            work.store
                .read_prepared_package(&work.id)
                .expect("read")
                .is_none()
        );
    }
}

#[test]
fn a_package_of_one_file_nothing_opens_installs_at_the_top_without_a_start_program() {
    let work = Work::new(&[("data.bin", b"synthetic data")], &[]);
    assert_eq!(work.inspection.install_plan.content_root, None);

    let prepared = work.prepare_quietly().expect("prepared");

    assert_eq!(work.installed(), ["VJ000001/data.bin"]);
    assert_eq!(prepared.preferred_action, None);
    assert_eq!(prepared.content_root, None);
    assert_eq!(prepared.inner_unpack, None);
    assert_eq!(prepared.installed_file_count, 1);
}

#[test]
fn cancelling_while_the_installer_unpacks_leaves_nothing_behind() {
    if !seven_zip_present() {
        return;
    }
    let installer = lha_installer("GAME.EXE");
    let work = Work::new(&[("Work/Setup.exe", &installer)], &[]);
    let cancellation = PackagePreparationCancellationToken::default();
    let progress = recorded(Some((
        PackagePreparationStage::UnpackingSetup,
        cancellation.clone(),
    )));

    let error = work
        .prepare(&progress, &cancellation, ArchiveRetentionPolicy::Keep)
        .expect_err("cancelled");

    assert!(
        matches!(error, PackagePreparationError::Cancelled),
        "{error}"
    );
    assert!(work.library_is_empty());
}

#[test]
fn repair_unpacks_a_lost_file_again_from_the_installer() {
    if !seven_zip_present() {
        return;
    }
    let work = Work::new(&[("Work/Setup.exe", &lha_installer("GAME.EXE"))], &[]);
    let prepared = work.prepare_quietly().expect("prepared");
    let maintenance = work.maintenance();
    fs::remove_file(work.library.join("VJ000001/Work/DATA/readme.txt")).expect("lose a file");

    let report = maintenance
        .verify(&work.id, "2026-12-06T00:02:00Z".to_owned())
        .expect("verify");
    assert_eq!(report.state, InstallationHealthState::Repairable);
    assert!(report.repairable);
    assert_eq!(report.missing_files, 1);
    assert_eq!(
        report.issues[0].relative_path,
        Some(path("Work/DATA/readme.txt"))
    );

    let report = maintenance
        .repair(
            &work.id,
            "repair-1".to_owned(),
            "2026-12-06T00:03:00Z".to_owned(),
        )
        .expect("repair");

    assert_eq!(
        (
            report.expected_files,
            report.present_files,
            report.missing_files
        ),
        (2, 2, 0)
    );
    assert_eq!(
        work.installed(),
        ["VJ000001/Work/DATA/readme.txt", "VJ000001/Work/GAME.EXE"]
    );
    let repaired = work.prepared();
    assert_eq!(repaired.inner_unpack, prepared.inner_unpack);
    assert_eq!(repaired.preferred_action, prepared.preferred_action);
    assert_eq!(
        (repaired.installed_file_count, repaired.installed_bytes),
        (2, 26)
    );
    assert_eq!(
        work.unpacked_files(),
        [
            ("Work/DATA/readme.txt".to_owned(), 9),
            ("Work/GAME.EXE".to_owned(), 17)
        ]
    );
    assert_eq!(work.marker()["operationId"], "repair-1");
    assert_eq!(work.marker()["installedFileCount"], 2);
    assert!(work.works.join("VJ000001.zip").is_file());
}

#[test]
fn repair_that_would_unpack_other_files_fails_and_leaves_the_installation_as_it_was() {
    if !seven_zip_present() {
        return;
    }
    let installer = lha_installer("GAME.EXE");
    let work = Work::new(&[("Work/Setup.exe", &installer)], &[]);
    work.prepare_quietly().expect("prepared");
    let maintenance = work.maintenance();
    fs::remove_file(work.library.join("VJ000001/Work/GAME.EXE")).expect("lose a file");
    let before = (work.installed(), work.marker(), work.prepared());

    // The package's installer changed, its size kept.
    let script = settings("GAME.EXE");
    let mut changed = pe32_program(true);
    changed.extend(lha(&[
        (b"!", b"Install it?"),
        (b"$", &script),
        (b"GAME.EXE", b"MZ synthetic gamf"),
        (b"DATA\\readme.txt", b"read me\r\n"),
    ]));
    assert_eq!(changed.len(), installer.len());
    write_package(
        &work.works.join("VJ000001.zip"),
        &[("Work/Setup.exe", &changed)],
        &[],
    );
    let changed_installer = maintenance.repair(
        &work.id,
        "repair-1".to_owned(),
        "2026-12-06T00:03:00Z".to_owned(),
    );

    // The installer is the same, but the stored files are not what it gives.
    write_package(
        &work.works.join("VJ000001.zip"),
        &[("Work/Setup.exe", &installer)],
        &[],
    );
    let mut stored = work.store.read_unpacked_files(&work.id).expect("files");
    stored.push(InnerUnpackFile {
        relative_path: path("Work/EXTRA.DAT"),
        size_bytes: 1,
    });
    work.store
        .save_installed_package(&before.2, &stored)
        .expect("stored files");
    let other_files = maintenance.repair(
        &work.id,
        "repair-2".to_owned(),
        "2026-12-06T00:04:00Z".to_owned(),
    );

    for result in [changed_installer, other_files] {
        let error = result.expect_err("repair refused");
        assert!(error.to_string().contains("no longer unpacks"), "{error}");
    }
    assert_eq!((work.installed(), work.marker(), work.prepared()), before);
    assert_eq!(work.unpacked_files().len(), 3);
    assert_eq!(
        fs::read_dir(&work.library).expect("library").count(),
        1,
        "nothing but the installation is left in the library"
    );
}

#[test]
fn verify_checks_the_stored_files_once_the_package_is_deleted() {
    if !seven_zip_present() {
        return;
    }
    let work = Work::new(&[("Work/Setup.exe", &lha_installer("GAME.EXE"))], &[]);
    let prepared = work
        .prepare(
            &recorded(None),
            &PackagePreparationCancellationToken::default(),
            ArchiveRetentionPolicy::DeleteAfterVerifiedInstall,
        )
        .expect("prepared");
    assert!(prepared.sources_deleted);
    assert!(!work.works.join("VJ000001.zip").exists());
    let maintenance = work.maintenance();

    let report = maintenance
        .verify(&work.id, "2026-12-06T00:02:00Z".to_owned())
        .expect("verify");
    assert_eq!(
        (
            report.expected_files,
            report.present_files,
            report.missing_files
        ),
        (2, 2, 0)
    );
    assert!(!report.repairable);

    fs::remove_file(work.library.join("VJ000001/Work/GAME.EXE")).expect("lose a file");
    let report = maintenance
        .verify(&work.id, "2026-12-06T00:03:00Z".to_owned())
        .expect("verify");
    assert_eq!(report.state, InstallationHealthState::MissingFiles);
    assert_eq!(report.missing_files, 1);
    assert_eq!(report.issues[0].relative_path, Some(path("Work/GAME.EXE")));
    assert!(!report.repairable);
    assert!(matches!(
        maintenance.repair(
            &work.id,
            "repair-1".to_owned(),
            "2026-12-06T00:04:00Z".to_owned()
        ),
        Err(LibraryMaintenanceError::SourceUnavailable)
    ));
}

//! A fix from the archive applied to and undone from a made-up installation
//! on disk (ADR 0094): the game ends with all of the fix's files or none of
//! them whatever step fails, a crash at any step is finished at the next
//! start, and Play checks the program the fix wrote.

mod migrated_library;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use dla_application::{
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    fixes::{
        AppliedFixStore, FixAsides, FixDecline, FixError, FixFiles, FixMarks, FixPlace, FixStage,
        GameFileMoves, GameFixService, LauncherChangesAroundFix, PublishedFixes, PublishedLetter,
        Undone,
    },
    identity::{ArchiveHash, CatalogArchiveIdentity, CatalogIdentityError, CatalogIdentityReader},
    installation::InstallationStore,
    installation_review::{InstallationReviewRequest, InstallationReviewService},
    launch::{
        LaunchActivityStore, LaunchClock, LaunchError, LaunchExecutionPlan, LaunchExecutionResult,
        LaunchExecutor, LaunchInstallationRequest, LaunchService,
    },
    maintenance::{InstallationFixes, LibraryMaintenanceError, LibraryMaintenanceService},
    package_preparation::PackagePreparationStore,
    translation_and_cheats::{LauncherChange, NotPutBack, NotTakenOut, TakenOut},
};
use dla_archive::{
    DesktopFixFiles, DesktopInstalledFileNames, DesktopLibraryMaintenance, DesktopPackageInstaller,
    DesktopPackageManifestReader,
};
use dla_domain::{
    CatalogDescriptions, CatalogRom, CatalogRomContents, CatalogRomEntry, CatalogWork,
    CatalogWorkDetail,
    fix::{AppliedFix, AppliedFixState, FileHash, FixFile, FixLetter, InstalledEntry, PlacedFile},
    installation::{
        CatalogIdentity, InferenceConfidence, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationPlatform, InstallationStatus, LaunchActionKind,
        LaunchTarget, ManualLaunchSelection, RelativePath, StartChooser,
    },
    launch::{LaunchActivity, LaunchActivityId, LaunchActivityStatus},
    maintenance::InstallationHealthState,
    package::{
        ArchiveFormat, ArchiveRetentionPolicy, GameVersion, InstallPlan, PackageClassification,
        PackageContentKind, PackageInspection, PackageLaunchCandidate, PackageSafety,
        PackageSourceSet, PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact,
        SourceArtifactKind,
    },
    scanner::{ScanEntryId, ScanMatchConfidence},
};
use dla_launch::DesktopFixMarks;
use dla_sqlite::SqliteLibraryStore;
use sha2::{Digest, Sha256};
use tempfile::{TempDir, tempdir};
use zip::{ZipWriter, write::SimpleFileOptions};

const DAY: &str = "2024-05-01";
/// The SHA-256 of the archive the work was unpacked from.
const ARCHIVE_SHA256: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";
/// The SHA-256 of the archive the work first came out in, when the one it
/// was unpacked from is the same game repacked.
const ORIGINAL_SHA256: &str = "1111111111111111111111111111111111111111111111111111111111111111";
/// The day of the archive the game was repacked into.
const REPACKED: &str = "2025-10-31";
const NOW: &str = "2026-12-10T00:00:00Z";
const OPERATION: &str = "00000000-0000-4000-8000-0000000000d0";
const NEWER_OPERATION: &str = "00000000-0000-4000-8000-0000000000e0";
const ORIGINAL: [(&str, &str); 3] = [
    ("Game/Game.exe", "original program"),
    ("Game/data/resources.pak", "original resources"),
    ("Game/readme.txt", "read me"),
];
/// Letter D, packed from the game's own folder: two files replaced, one
/// added in a folder the game lacks.
const LETTER_D: [(&str, &str); 3] = [
    ("Game.exe", "program fixed by D"),
    ("data/resources.pak", "resources fixed by D"),
    ("data/new/added.pak", "added by D"),
];
const LETTER_E: [(&str, &str); 2] = [
    ("Game.exe", "program fixed by E"),
    ("data/other.pak", "added by E"),
];

type Tree = BTreeMap<String, Option<String>>;

fn path(value: &str) -> RelativePath {
    RelativePath::parse(value).expect("path")
}

fn letter(value: &str) -> FixLetter {
    FixLetter::parse(value).expect("letter")
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn zip_of(entries: &[(&str, &str)]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .expect("entry");
        writer.write_all(data.as_bytes()).expect("data");
    }
    writer.finish().expect("zip").into_inner()
}

/// Every folder and file under `root`, files with their text.
fn tree(root: &Path) -> Tree {
    let mut tree = Tree::new();
    for entry in walkdir::WalkDir::new(root).min_depth(1) {
        let entry = entry.expect("entry");
        let name = entry
            .path()
            .strip_prefix(root)
            .expect("inside")
            .to_string_lossy()
            .replace('\\', "/");
        let text = entry
            .file_type()
            .is_file()
            .then(|| fs::read_to_string(entry.path()).expect("text"));
        tree.insert(name, text);
    }
    tree
}

fn original() -> Tree {
    tree_of(&ORIGINAL, &["Game", "Game/data"])
}

fn fixed_by_d() -> Tree {
    tree_of(
        &[
            ("Game/Game.exe", "program fixed by D"),
            ("Game/data/resources.pak", "resources fixed by D"),
            ("Game/data/new/added.pak", "added by D"),
            ("Game/readme.txt", "read me"),
        ],
        &["Game", "Game/data", "Game/data/new"],
    )
}

fn fixed_by_e() -> Tree {
    tree_of(
        &[
            ("Game/Game.exe", "program fixed by E"),
            ("Game/data/resources.pak", "original resources"),
            ("Game/data/other.pak", "added by E"),
            ("Game/readme.txt", "read me"),
        ],
        &["Game", "Game/data"],
    )
}

fn tree_of(files: &[(&str, &str)], folders: &[&str]) -> Tree {
    folders
        .iter()
        .map(|folder| ((*folder).to_owned(), None))
        .chain(
            files
                .iter()
                .map(|(file, text)| ((*file).to_owned(), Some((*text).to_owned()))),
        )
        .collect()
}

/// The archive's fixes for the work, by version day and letter.
#[derive(Default)]
struct Archive(Mutex<BTreeMap<(String, char), Vec<u8>>>);

impl Archive {
    fn publish(&self, letter: char, entries: &[(&str, &str)]) {
        self.publish_for(DAY, letter, entries);
    }

    fn publish_for(&self, day: &str, letter: char, entries: &[(&str, &str)]) {
        self.0
            .lock()
            .expect("archive")
            .insert((day.to_owned(), letter), zip_of(entries));
    }
}

impl PublishedFixes for Archive {
    fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError> {
        assert_eq!(work, "RJ000001");
        Ok(self
            .0
            .lock()
            .expect("archive")
            .keys()
            .rfind(|(published, _)| published == day)
            .map_or(PublishedLetter::None, |(_, letter)| {
                PublishedLetter::Letter(FixLetter::parse(&letter.to_string()).expect("letter"))
            }))
    }

    fn download(&self, _work: &str, day: &str, letter: FixLetter) -> Result<Vec<u8>, FixError> {
        self.0
            .lock()
            .expect("archive")
            .get(&(day.to_owned(), letter.as_char()))
            .cloned()
            .ok_or(FixError::NotListed)
    }
}

/// The catalog as the last import left it: RJ000001 out on its release day
/// with the archive it was unpacked from as its one release, or nothing;
/// and the file records of its releases, by position.
struct Catalog {
    work: Mutex<Option<CatalogWorkDetail>>,
    files: Mutex<Vec<(usize, CatalogRomContents)>>,
}

impl Catalog {
    fn of(work: CatalogWorkDetail) -> Self {
        Self {
            work: Mutex::new(Some(work)),
            files: Mutex::new(Vec::new()),
        }
    }

    fn listed(release_date: &str, update_date: &str) -> CatalogWorkDetail {
        CatalogWorkDetail {
            work: CatalogWork {
                code: "RJ000001".to_owned(),
                source_code: "RJ000001".to_owned(),
                title: String::new(),
                title_english: String::new(),
                added_date: release_date.to_owned(),
                release_date: release_date.to_owned(),
                updated_date: String::new(),
                age_rating: String::new(),
                release_type: String::new(),
                main_image_urls: Vec::new(),
                thumbnail_urls: Vec::new(),
                circles: Vec::new(),
                categories: Vec::new(),
                tags: Vec::new(),
                synthetic: true,
                latest_update: None,
            },
            sample_image_urls: Vec::new(),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: Vec::new(),
            roms: vec![CatalogRom {
                name: "RJ000001.zip".to_owned(),
                size: "41".to_owned(),
                crc: String::new(),
                md5: String::new(),
                sha1: String::new(),
                sha256: ARCHIVE_SHA256.to_ascii_uppercase(),
                file_count: Some(3),
                update_date: update_date.to_owned(),
                version: String::new(),
            }],
            related_works: Vec::new(),
            rating: None,
            descriptions: CatalogDescriptions::default(),
        }
    }

    /// RJ000001 out on `DAY` in the archive `ORIGINAL_SHA256`, then repacked
    /// into the archive it was unpacked from, dated `REPACKED`.
    fn repacked() -> CatalogWorkDetail {
        let mut work = Self::listed(DAY, REPACKED);
        let mut original = work.roms[0].clone();
        original.name = "RJ000001.part1.exe".to_owned();
        original.sha256 = ORIGINAL_SHA256.to_owned();
        original.update_date = String::new();
        let mut second_part = original.clone();
        second_part.name = "RJ000001.part2.rar".to_owned();
        second_part.sha256 = "2".repeat(64);
        work.roms.splice(0..0, [original, second_part]);
        work
    }

    /// The game's own files below `top`, as the catalog records an archive
    /// of them, with `changed` in place of the first file's text.
    fn files_of(top: &str, changed: Option<&str>) -> CatalogRomContents {
        let entries = ORIGINAL
            .iter()
            .enumerate()
            .map(|(index, (file, text))| {
                let text = match (index, changed) {
                    (0, Some(changed)) => changed,
                    _ => text,
                };
                CatalogRomEntry {
                    entry_index: index as u64,
                    path: format!("{top}/{file}"),
                    extension: String::new(),
                    is_directory: false,
                    size: Some(text.len().to_string()),
                    crc32: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: sha256(text.as_bytes()),
                    hash_status: "complete".to_owned(),
                }
            })
            .collect::<Vec<_>>();
        CatalogRomContents {
            status: "complete".to_owned(),
            archive_format: "zip".to_owned(),
            entry_count: Some(entries.len() as u64),
            total_uncompressed_size: None,
            truncated: false,
            entries,
        }
    }

    /// What an import of another catalog leaves.
    fn import(&self, work: Option<CatalogWorkDetail>) {
        *self.work.lock().expect("catalog") = work;
    }

    /// The file records an import leaves.
    fn import_files(&self, files: Vec<(usize, CatalogRomContents)>) {
        *self.files.lock().expect("catalog") = files;
    }
}

impl CatalogReader for Catalog {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        unreachable!()
    }
    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        unreachable!()
    }
    fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        assert_eq!(code, "RJ000001");
        Ok(self.work.lock().expect("catalog").clone())
    }
    fn read_rom_contents(
        &self,
        code: &str,
        position: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        assert_eq!(code, "RJ000001");
        Ok(self
            .files
            .lock()
            .expect("catalog")
            .iter()
            .find(|(at, _)| *at == position)
            .map(|(_, files)| files.clone()))
    }
}

/// Counts the calls that read or change the disk and the record, and fails
/// the call `at`; with `crash`, every call from then on, as a launcher that
/// stopped there would leave things.
struct Faults {
    calls: AtomicUsize,
    at: usize,
    crash: bool,
}

impl Faults {
    fn new(at: usize, crash: bool) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            at,
            crash,
        })
    }

    fn check(&self, what: &str) -> Result<(), String> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == self.at || (self.crash && call > self.at) {
            Err(format!("{what} failed on purpose"))
        } else {
            Ok(())
        }
    }

    fn hit(&self) -> bool {
        self.calls.load(Ordering::SeqCst) > self.at
    }
}

struct FaultyFiles {
    inner: DesktopFixFiles,
    faults: Arc<Faults>,
}

impl FixFiles for FaultyFiles {
    fn read_zip(&self, zip: &[u8]) -> Result<Vec<FixFile>, String> {
        self.inner.read_zip(zip)
    }
    fn stage(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
        zip: &[u8],
        files: &[PlacedFile],
    ) -> Result<Vec<FileHash>, String> {
        self.faults.check("stage")?;
        self.inner
            .stage(root, installation_id, operation_id, zip, files)
    }
}

impl GameFileMoves for FaultyFiles {
    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        self.faults.check("installed")?;
        self.inner.installed(root)
    }
    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String> {
        self.inner.aside_root(root, operation_id)
    }
    fn hash(
        &self,
        root: &str,
        operation_id: &str,
        place: &FixPlace,
    ) -> Result<Option<FileHash>, String> {
        self.faults.check("hash")?;
        self.inner.hash(root, operation_id, place)
    }
    fn move_file(
        &self,
        root: &str,
        operation_id: &str,
        from: &FixPlace,
        to: &FixPlace,
    ) -> Result<(), String> {
        self.faults.check("move")?;
        self.inner.move_file(root, operation_id, from, to)
    }
    fn make_folder(&self, root: &str, path: &RelativePath) -> Result<(), String> {
        self.faults.check("make folder")?;
        self.inner.make_folder(root, path)
    }
    fn remove_empty_folder(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        self.faults.check("remove folder")?;
        self.inner.remove_empty_folder(root, path)
    }
    fn aside_present(
        &self,
        root: &str,
        installation_id: &InstallationId,
        operation_id: &str,
    ) -> Result<bool, String> {
        self.faults.check("aside present")?;
        self.inner
            .aside_present(root, installation_id, operation_id)
    }
    fn delete_aside(&self, root: &str, operation_id: &str) -> Result<(), String> {
        self.faults.check("delete aside")?;
        self.inner.delete_aside(root, operation_id)
    }
    fn carry_aside(
        &self,
        from_root: &str,
        to_root: &str,
        operation_id: &str,
    ) -> Result<(), String> {
        self.faults.check("carry aside")?;
        self.inner.carry_aside(from_root, to_root, operation_id)
    }
    fn remove_orphan_asides(
        &self,
        roots: &[String],
        keep: &BTreeSet<String>,
    ) -> Result<u64, String> {
        self.faults.check("remove orphans")?;
        self.inner.remove_orphan_asides(roots, keep)
    }
}

struct FaultyStore {
    inner: Arc<SqliteLibraryStore>,
    faults: Arc<Faults>,
}

impl FaultyStore {
    fn check(&self, what: &str) -> Result<(), FixError> {
        self.faults.check(what).map_err(FixError::Store)
    }
}

impl AppliedFixStore for FaultyStore {
    fn read_applied_fix(&self, id: &InstallationId) -> Result<Option<AppliedFix>, FixError> {
        self.inner.read_applied_fix(id)
    }
    fn list_applied_fixes(&self) -> Result<Vec<AppliedFix>, FixError> {
        self.inner.list_applied_fixes()
    }
    fn begin_applied_fix(&self, fix: &AppliedFix) -> Result<(), FixError> {
        self.check("begin")?;
        self.inner.begin_applied_fix(fix)
    }
    fn set_applied_fix_state(
        &self,
        id: &InstallationId,
        operation_id: &str,
        state: AppliedFixState,
        applied_at: Option<&str>,
    ) -> Result<(), FixError> {
        self.check("set state")?;
        self.inner
            .set_applied_fix_state(id, operation_id, state, applied_at)
    }
    fn record_fix_applied(
        &self,
        id: &InstallationId,
        operation_id: &str,
        applied_at: &str,
        drops_players_start: bool,
    ) -> Result<(), FixError> {
        self.check("record applied")?;
        self.inner
            .record_fix_applied(id, operation_id, applied_at, drops_players_start)
    }
    fn remove_applied_fix(&self, id: &InstallationId, operation_id: &str) -> Result<(), FixError> {
        self.check("remove record")?;
        self.inner.remove_applied_fix(id, operation_id)
    }
    fn installation_in_play(&self, id: &InstallationId) -> Result<bool, FixError> {
        self.check("in play")?;
        self.inner.installation_in_play(id)
    }
}

/// Starts the game the moment the fix's state is written with `state`, as
/// a Play pressed then would: in the gap between the fix's first check and
/// its first move.
struct RacingStore {
    inner: Arc<SqliteLibraryStore>,
    state: AppliedFixState,
}

impl RacingStore {
    fn start_the_game(&self) {
        self.inner
            .begin_launch_activity(&LaunchActivity {
                id: racing_start(self.state),
                installation_id: id(),
                action: Some(LaunchActionKind::LaunchExecutable),
                target_path: Some("Game/Game.exe".to_owned()),
                adapter: None,
                status: LaunchActivityStatus::Starting,
                process_id: None,
                error: None,
                attempted_at: NOW.to_owned(),
                started_at: None,
                ended_at: None,
                duration_ms: None,
                exit_code: None,
                stop_requested_at: None,
            })
            .expect("start");
    }
}

impl AppliedFixStore for RacingStore {
    fn read_applied_fix(&self, id: &InstallationId) -> Result<Option<AppliedFix>, FixError> {
        self.inner.read_applied_fix(id)
    }
    fn list_applied_fixes(&self) -> Result<Vec<AppliedFix>, FixError> {
        self.inner.list_applied_fixes()
    }
    fn begin_applied_fix(&self, fix: &AppliedFix) -> Result<(), FixError> {
        self.inner.begin_applied_fix(fix)?;
        if self.state == AppliedFixState::Applying {
            self.start_the_game();
        }
        Ok(())
    }
    fn set_applied_fix_state(
        &self,
        id: &InstallationId,
        operation_id: &str,
        state: AppliedFixState,
        applied_at: Option<&str>,
    ) -> Result<(), FixError> {
        self.inner
            .set_applied_fix_state(id, operation_id, state, applied_at)?;
        if state == self.state && state == AppliedFixState::Undoing {
            self.start_the_game();
        }
        Ok(())
    }
    fn record_fix_applied(
        &self,
        id: &InstallationId,
        operation_id: &str,
        applied_at: &str,
        drops_players_start: bool,
    ) -> Result<(), FixError> {
        self.inner
            .record_fix_applied(id, operation_id, applied_at, drops_players_start)
    }
    fn remove_applied_fix(&self, id: &InstallationId, operation_id: &str) -> Result<(), FixError> {
        self.inner.remove_applied_fix(id, operation_id)
    }
    fn installation_in_play(&self, id: &InstallationId) -> Result<bool, FixError> {
        self.inner.installation_in_play(id)
    }
}

fn racing_start(state: AppliedFixState) -> LaunchActivityId {
    LaunchActivityId(format!("racing start while {state:?}"))
}

/// The activation layer's mark reader, with chosen paths read as marked.
struct Marks(Vec<&'static str>);

impl FixMarks for Marks {
    fn marked(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        if self.0.contains(&path.as_str()) {
            return Ok(true);
        }
        DesktopFixMarks::new().marked(root, path)
    }
}

/// Records the plan Play hands the program starter and starts nothing.
#[derive(Default)]
struct NotStarted(Mutex<Vec<LaunchExecutionPlan>>);

impl LaunchExecutor for NotStarted {
    fn execute(&self, plan: &LaunchExecutionPlan) -> Result<LaunchExecutionResult, LaunchError> {
        self.0.lock().expect("plans").push(plan.clone());
        Err(LaunchError::adapter("nothing is started in a test"))
    }
}

struct Clock;

impl LaunchClock for Clock {
    fn now(&self) -> String {
        NOW.to_owned()
    }
}

fn id() -> InstallationId {
    InstallationId("installation-1".to_owned())
}

/// A work installed at `<library>/RJ000001`, its program under `Game/`,
/// and the archive's letter D for its version day.
struct Library {
    _directory: TempDir,
    library: PathBuf,
    root: PathBuf,
    store: Arc<SqliteLibraryStore>,
    archive: Arc<Archive>,
    catalog: Arc<Catalog>,
    launches: AtomicUsize,
}

impl Library {
    /// The same work unpacked from the archive of a release the catalog
    /// lists with no update day, `DAY` being the day the work came out: its
    /// prepared package states no day and keeps the archive's SHA-256.
    fn never_updated() -> Self {
        let library = Self::new();
        let mut prepared = library
            .store
            .read_prepared_package(&id())
            .expect("read")
            .expect("prepared");
        prepared.version = None;
        prepared.source_set.volumes[0].sha256 = Some(ARCHIVE_SHA256.to_owned());
        library
            .store
            .save_prepared_package(&prepared)
            .expect("prepared package");
        library
    }

    /// The same work unpacked from an archive the catalog lists with the
    /// day `REPACKED`, which its prepared package states: the game it first
    /// came out in on `DAY`, a split set, repacked with the very same files.
    /// The archive lists letter D under `DAY` only.
    fn repacked() -> Self {
        let library = Self::new();
        let mut prepared = library
            .store
            .read_prepared_package(&id())
            .expect("read")
            .expect("prepared");
        prepared.version = Some(GameVersion {
            day: REPACKED.to_owned(),
            version: None,
        });
        prepared.source_set.volumes[0].sha256 = Some(ARCHIVE_SHA256.to_owned());
        library
            .store
            .save_prepared_package(&prepared)
            .expect("prepared package");
        library.catalog.import(Some(Catalog::repacked()));
        library.catalog.import_files(vec![
            (0, Catalog::files_of("RJ000001", None)),
            (
                1,
                CatalogRomContents {
                    entry_count: Some(0),
                    entries: Vec::new(),
                    ..Catalog::files_of("RJ000001", None)
                },
            ),
            (2, Catalog::files_of("RJ000001 2025-10-31", None)),
        ]);
        library
    }

    fn new() -> Self {
        let directory = tempdir().expect("temporary directory");
        let library = directory.path().join("library");
        let root = library.join("RJ000001");
        for (file, text) in ORIGINAL {
            let file = root.join(file);
            fs::create_dir_all(file.parent().expect("parent")).expect("folders");
            fs::write(file, text).expect("file");
        }
        let store = Arc::new(migrated_library::open_new(
            &directory.path().join("library.sqlite"),
        ));
        let root_text = root.to_str().expect("root").to_owned();
        store
            .create(&Installation {
                id: id(),
                scan_root_id: None,
                root_path: root_text.clone(),
                platform: InstallationPlatform::Windows,
                status: InstallationStatus::Ready,
                detection: InstallationDetection {
                    source_scan_session_id: None,
                    catalog_identity: Some(CatalogIdentity {
                        work_code: "RJ000001".to_owned(),
                        confidence: ScanMatchConfidence::Exact,
                        reason_codes: vec!["code_in_filename".to_owned()],
                    }),
                    suggested_status: InstallationStatus::Ready,
                    content_items: vec![],
                    launch_candidates: vec![],
                    package_inspection: None,
                },
                overrides: InstallationOverrides {
                    reviewed_at: Some(NOW.to_owned()),
                    ..InstallationOverrides::default()
                },
                discovered_at: NOW.to_owned(),
                updated_at: NOW.to_owned(),
            })
            .expect("installation");
        store
            .save_prepared_package(&PreparedPackageInstallation {
                installation_id: id(),
                destination_root: root_text,
                content_root: Some(path("Game")),
                preferred_action: Some(PackageLaunchCandidate {
                    action: LaunchActionKind::LaunchExecutable,
                    relative_path: path("Game/Game.exe"),
                    supported_platforms: vec![InstallationPlatform::Windows],
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["conventional_game_executable".to_owned()],
                    expected_sha256: Some(sha256(b"original program")),
                }),
                source_set: PackageSourceSet {
                    kind: PackageSourceSetKind::SingleArchive,
                    volumes: vec![SourceArtifact {
                        scan_entry_id: ScanEntryId("entry".to_owned()),
                        kind: SourceArtifactKind::Archive,
                        relative_path: path("RJ000001.zip"),
                        size_bytes: None,
                        sha256: None,
                    }],
                },
                archive_retention: ArchiveRetentionPolicy::Keep,
                sources_deleted: false,
                source_cleanup_error: None,
                installed_file_count: 3,
                installed_bytes: 41,
                prepared_at: NOW.to_owned(),
                version: Some(GameVersion {
                    day: DAY.to_owned(),
                    version: None,
                }),
                inner_unpack: None,
            })
            .expect("prepared package");
        let archive = Arc::new(Archive::default());
        archive.publish('D', &LETTER_D);
        Self {
            _directory: directory,
            library,
            root,
            store,
            archive,
            catalog: Arc::new(Catalog::of(Catalog::listed(DAY, ""))),
            launches: AtomicUsize::new(0),
        }
    }

    fn service_with(
        &self,
        store: Arc<dyn AppliedFixStore>,
        files: Arc<dyn FixFiles>,
        marks: Arc<dyn FixMarks>,
    ) -> GameFixService {
        GameFixService::new(self.store.clone(), self.store.clone(), store, files, marks)
            .with_published(self.archive.clone())
            .with_catalog(self.catalog.clone())
            .with_launcher_changes(self.store.clone())
    }

    fn service(&self) -> GameFixService {
        self.service_with(
            self.store.clone(),
            Arc::new(DesktopFixFiles::new()),
            Arc::new(DesktopFixMarks::new()),
        )
    }

    fn faulty(&self, faults: &Arc<Faults>) -> GameFixService {
        self.service_with(
            Arc::new(FaultyStore {
                inner: self.store.clone(),
                faults: faults.clone(),
            }),
            Arc::new(FaultyFiles {
                inner: DesktopFixFiles::new(),
                faults: faults.clone(),
            }),
            Arc::new(DesktopFixMarks::new()),
        )
    }

    fn apply(
        &self,
        service: &GameFixService,
        value: &str,
        operation: &str,
    ) -> Result<(), FixError> {
        service
            .apply(&id(), letter(value), operation, NOW, &|_| {})
            .result
    }

    fn undo(&self, service: &GameFixService) -> Result<Undone, FixError> {
        service.undo(&id(), NOW, &|_| {}).result
    }

    fn game(&self) -> Tree {
        tree(&self.root)
    }

    fn record(&self) -> Option<(char, AppliedFixState)> {
        self.store
            .read_applied_fix(&id())
            .expect("record")
            .map(|fix| (fix.letter.as_char(), fix.state))
    }

    /// The folders aside beside the game folder, by name.
    fn asides(&self) -> Vec<String> {
        asides_in(&self.library)
    }

    /// Presses Play: the plan the program starter is handed, or why Play
    /// refuses. The program on disk is checked against the plan's hash as
    /// the starter checks it.
    fn play(&self) -> Result<LaunchExecutionPlan, LaunchError> {
        let executor = Arc::new(NotStarted::default());
        let launch = LaunchService::new(
            self.store.clone(),
            self.store.clone(),
            executor.clone(),
            self.store.clone(),
            Arc::new(Clock),
        )
        .with_fixes(self.store.clone());
        let activity = self.launches.fetch_add(1, Ordering::SeqCst);
        let launched = launch.launch(LaunchInstallationRequest {
            installation_id: id(),
            activity_id: LaunchActivityId(format!("launch-{activity}")),
            attempted_at: NOW.to_owned(),
            program: None,
        });
        match executor.0.lock().expect("plans").pop() {
            Some(plan) => Ok(plan),
            None => Err(launched.expect_err("a launch without a plan")),
        }
    }

    fn plays_with(&self, program: &str) {
        let plan = self.play().expect("plan");
        let on_disk = fs::read(Path::new(&plan.root_path).join(plan.relative_target.as_str()))
            .expect("program");
        assert_eq!(on_disk, program.as_bytes());
        assert_eq!(plan.expected_sha256, Some(sha256(program.as_bytes())));
    }
}

fn asides_in(folder: &Path) -> Vec<String> {
    let mut names = fs::read_dir(folder)
        .expect("folder")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .filter(|name| name.starts_with(".dla-fix-"))
        .collect::<Vec<_>>();
    names.sort();
    names
}

#[test]
fn a_fix_applied_starts_with_its_program_and_undo_gives_back_every_original_byte() {
    let library = Library::new();
    let service = library.service();
    let view = service.read(&id()).expect("view");
    assert_eq!(
        (view.offer.map(|offer| offer.letter.as_char()), view.checked),
        (Some('D'), true)
    );
    library.plays_with("original program");

    let stages = Mutex::new(Vec::new());
    service
        .apply(&id(), letter("D"), OPERATION, NOW, &|stage| {
            stages.lock().expect("stages").push(stage);
        })
        .result
        .expect("apply");
    assert_eq!(
        *stages.lock().expect("stages"),
        [
            FixStage::Downloading,
            FixStage::Checking,
            FixStage::Applying
        ]
    );
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(library.record(), Some(('D', AppliedFixState::Applied)));
    let aside = format!(".dla-fix-{OPERATION}");
    assert_eq!(library.asides(), std::slice::from_ref(&aside));
    assert_eq!(
        tree(&library.library.join(&aside)),
        tree_of(
            &[
                ("old/0", "original program"),
                ("old/1", "original resources"),
            ],
            &["new", "old"],
        )
        .into_iter()
        .chain([(
            "aside.json".to_owned(),
            Some(format!(
                r#"{{"installationId":"installation-1","operationId":"{OPERATION}"}}"#
            )),
        )])
        .collect::<Tree>()
    );
    let view = service.read(&id()).expect("view");
    assert_eq!(
        (
            view.applied.map(|applied| applied.letter.as_char()),
            view.offer,
            view.unfinished
        ),
        (Some('D'), None, false)
    );
    library.plays_with("program fixed by D");

    assert_eq!(library.undo(&service).expect("undo"), Undone::default());
    assert_eq!(library.game(), original());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    library.plays_with("original program");
}

/// The zip gives every file modes the launcher must not use: the installed
/// program's would be lost, and the added file would run.
#[cfg(unix)]
#[test]
fn a_replaced_program_keeps_its_permissions_after_apply_and_undo_and_an_added_file_does_not_run() {
    use std::os::unix::fs::PermissionsExt;

    let library = Library::new();
    let mode = |file: &str| {
        fs::metadata(library.root.join(file))
            .expect("file")
            .permissions()
            .mode()
            & 0o7777
    };
    let set = |file: &str, mode: u32| {
        fs::set_permissions(library.root.join(file), fs::Permissions::from_mode(mode))
            .expect("mode");
    };
    set("Game/Game.exe", 0o750);
    set("Game/data/resources.pak", 0o600);
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for ((name, data), zip_mode) in LETTER_D.iter().zip([0o644, 0o755, 0o755]) {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().unix_permissions(zip_mode),
            )
            .expect("entry");
        writer.write_all(data.as_bytes()).expect("data");
    }
    library.archive.0.lock().expect("archive").insert(
        (DAY.to_owned(), 'D'),
        writer.finish().expect("zip").into_inner(),
    );
    let probe = library.library.join("probe");
    fs::write(&probe, "").expect("probe");
    let default = fs::metadata(&probe).expect("probe").permissions().mode() & 0o7777;
    fs::remove_file(probe).expect("probe");
    let service = library.service();

    library.apply(&service, "D", OPERATION).expect("apply");
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(
        [
            mode("Game/Game.exe"),
            mode("Game/data/resources.pak"),
            mode("Game/data/new/added.pak")
        ],
        [0o750, 0o600, default]
    );
    assert_eq!(mode("Game/data/new/added.pak") & 0o111, 0);

    library.undo(&service).expect("undo");
    assert_eq!(library.game(), original());
    assert_eq!(
        [mode("Game/Game.exe"), mode("Game/data/resources.pak")],
        [0o750, 0o600]
    );
}

#[test]
fn a_failure_at_any_step_of_apply_leaves_the_game_as_it_was() {
    let mut steps = 0;
    loop {
        let library = Library::new();
        let faults = Faults::new(steps, false);
        let result = library.apply(&library.faulty(&faults), "D", OPERATION);
        if !faults.hit() {
            result.expect("apply with no failure");
            assert_eq!(library.game(), fixed_by_d());
            break;
        }
        let error = result.expect_err("a failed step fails the apply");
        assert!(
            !matches!(error, FixError::Unfinished(_)),
            "step {steps}: {error}"
        );
        assert_eq!(library.game(), original(), "step {steps}");
        assert_eq!(library.record(), None, "step {steps}");
        assert!(library.asides().is_empty(), "step {steps}");
        library.plays_with("original program");
        steps += 1;
        assert!(steps < 100);
    }
    assert!(steps >= 12, "only {steps} steps");
}

#[test]
fn a_crash_at_any_step_of_apply_is_rolled_back_at_the_next_start_or_by_undo() {
    let mut steps = 0;
    loop {
        let library = Library::new();
        let faults = Faults::new(steps, true);
        let result = library.apply(&library.faulty(&faults), "D", OPERATION);
        if !faults.hit() {
            result.expect("apply with no crash");
            break;
        }
        let cut_short = library.record() == Some(('D', AppliedFixState::Applying));
        if cut_short {
            assert!(matches!(library.play(), Err(LaunchError::FixChanging)));
            assert!(library.service().read(&id()).expect("view").unfinished);
        }
        // Undo, which the player is offered for a fix cut short, finishes it
        // as a start does.
        let by_undo = cut_short && steps % 2 == 1;
        if by_undo {
            assert_eq!(
                library.undo(&library.service()).expect("undo"),
                Undone::default()
            );
        }

        let recovery = library.service().recover().expect("recover");
        assert_eq!(
            recovery.rolled_back,
            u32::from(cut_short && !by_undo),
            "step {steps}"
        );
        assert!(recovery.unfinished.is_empty(), "step {steps}");
        assert_eq!(library.game(), original(), "step {steps}");
        assert_eq!(library.record(), None, "step {steps}");
        assert!(library.asides().is_empty(), "step {steps}");
        library.plays_with("original program");
        steps += 1;
        assert!(steps < 100);
    }
    assert!(steps >= 12, "only {steps} steps");
}

#[test]
fn a_failure_at_any_step_of_undo_keeps_the_fix_or_is_finished_by_undo_again() {
    let mut steps = 0;
    loop {
        let library = Library::new();
        library
            .apply(&library.service(), "D", OPERATION)
            .expect("apply");
        let faults = Faults::new(steps, false);
        let result = library.undo(&library.faulty(&faults));
        if !faults.hit() {
            result.expect("undo with no failure");
            assert_eq!(library.game(), original());
            break;
        }
        match (result, library.record()) {
            (Ok(_), None) => {
                // Only the folder aside's deletion can have failed.
                library.service().recover().expect("recover");
            }
            (Err(_), Some(('D', AppliedFixState::Applied))) => {
                assert_eq!(library.game(), fixed_by_d(), "step {steps}");
                library.plays_with("program fixed by D");
                library.undo(&library.service()).expect("undo again");
            }
            (Err(FixError::Unfinished(_)), Some(('D', AppliedFixState::Undoing))) => {
                assert!(matches!(library.play(), Err(LaunchError::FixChanging)));
                library.undo(&library.service()).expect("undo again");
            }
            (result, record) => panic!("step {steps}: {result:?} with {record:?}"),
        }
        assert_eq!(library.game(), original(), "step {steps}");
        assert_eq!(library.record(), None, "step {steps}");
        assert!(library.asides().is_empty(), "step {steps}");
        library.plays_with("original program");
        steps += 1;
        assert!(steps < 100);
    }
    assert!(steps >= 10, "only {steps} steps");
}

#[test]
fn a_crash_at_any_step_of_undo_is_completed_at_the_next_start() {
    let mut steps = 0;
    loop {
        let library = Library::new();
        library
            .apply(&library.service(), "D", OPERATION)
            .expect("apply");
        let faults = Faults::new(steps, true);
        let result = library.undo(&library.faulty(&faults));
        if !faults.hit() {
            result.expect("undo with no crash");
            break;
        }
        let before = library.record();
        let recovery = library.service().recover().expect("recover");
        assert!(recovery.unfinished.is_empty(), "step {steps}");
        match before {
            Some(('D', AppliedFixState::Applied)) => {
                assert_eq!(recovery.completed, 0);
                assert_eq!(library.game(), fixed_by_d(), "step {steps}");
                assert_eq!(library.asides(), [format!(".dla-fix-{OPERATION}")]);
                library.plays_with("program fixed by D");
            }
            Some(('D', AppliedFixState::Undoing)) | None => {
                assert_eq!(recovery.completed, u32::from(before.is_some()));
                assert_eq!(library.game(), original(), "step {steps}");
                assert_eq!(library.record(), None, "step {steps}");
                assert!(library.asides().is_empty(), "step {steps}");
                library.plays_with("original program");
            }
            other => panic!("step {steps}: {other:?}"),
        }
        steps += 1;
        assert!(steps < 100);
    }
    assert!(steps >= 10, "only {steps} steps");
}

#[test]
fn undo_puts_back_files_the_player_changed_and_keeps_what_the_player_added() {
    let library = Library::new();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    fs::write(
        library.root.join("Game/data/resources.pak"),
        "changed by the player",
    )
    .expect("change");
    fs::write(
        library.root.join("Game/data/new/added.pak"),
        "changed by the player",
    )
    .expect("change");
    fs::write(library.root.join("Game/data/new/save.dat"), "the player's").expect("save");

    assert_eq!(
        library.undo(&service).expect("undo"),
        Undone {
            set_back: 1,
            left: 1
        }
    );
    let mut expected = original();
    expected.insert("Game/data/new".to_owned(), None);
    expected.insert(
        "Game/data/new/added.pak".to_owned(),
        Some("changed by the player".to_owned()),
    );
    expected.insert(
        "Game/data/new/save.dat".to_owned(),
        Some("the player's".to_owned()),
    );
    assert_eq!(library.game(), expected);
    assert!(library.asides().is_empty());
}

#[test]
fn undo_checks_every_kept_original_before_it_moves_a_file() {
    let library = Library::new();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    let aside = library.library.join(format!(".dla-fix-{OPERATION}"));

    fs::write(aside.join("old/1"), "not the original").expect("damage");
    assert!(matches!(
        library.undo(&service),
        Err(FixError::OriginalsMissing)
    ));
    fs::remove_file(aside.join("old/1")).expect("remove");
    assert!(matches!(
        library.undo(&service),
        Err(FixError::OriginalsMissing)
    ));
    fs::write(aside.join("old/1"), "original resources").expect("restore");
    fs::remove_file(aside.join("aside.json")).expect("marker");
    assert!(matches!(
        library.undo(&service),
        Err(FixError::OriginalsMissing)
    ));
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(library.record(), Some(('D', AppliedFixState::Applied)));
}

#[test]
fn a_newer_letter_is_checked_in_full_before_the_letter_applied_is_undone() {
    let library = Library::new();
    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply D");
    library.archive.publish('E', &LETTER_E);

    // E would replace the program, whose original D keeps aside: a mark
    // there declines E before anything moves.
    let marked = library.service_with(
        library.store.clone(),
        Arc::new(DesktopFixFiles::new()),
        Arc::new(Marks(vec!["old/0"])),
    );
    assert!(matches!(
        library.apply(&marked, "E", NEWER_OPERATION),
        Err(FixError::Declined(FixDecline::Marked(path))) if path.as_str() == "Game/Game.exe"
    ));
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(library.asides(), [format!(".dla-fix-{OPERATION}")]);

    let service = library.service();
    let view = service.read(&id()).expect("view");
    assert_eq!(
        (
            view.offer.map(|offer| offer.letter.as_char()),
            view.applied.map(|applied| applied.letter.as_char())
        ),
        (Some('E'), Some('D'))
    );
    let stages = Mutex::new(Vec::new());
    service
        .apply(&id(), letter("E"), NEWER_OPERATION, NOW, &|stage| {
            stages.lock().expect("stages").push(stage);
        })
        .result
        .expect("apply E");
    assert_eq!(
        *stages.lock().expect("stages"),
        [
            FixStage::Downloading,
            FixStage::Checking,
            FixStage::Undoing,
            FixStage::Checking,
            FixStage::Applying
        ]
    );
    assert_eq!(library.game(), fixed_by_e());
    assert_eq!(library.record(), Some(('E', AppliedFixState::Applied)));
    assert_eq!(library.asides(), [format!(".dla-fix-{NEWER_OPERATION}")]);
    library.plays_with("program fixed by E");
    assert!(matches!(
        library.apply(&service, "D", OPERATION),
        Err(FixError::NotOffered)
    ));

    library.undo(&service).expect("undo");
    assert_eq!(library.game(), original());
    assert!(library.asides().is_empty());
}

#[test]
fn a_marked_file_to_replace_declines_the_fix_before_anything_is_written() {
    let library = Library::new();
    let service = library.service_with(
        library.store.clone(),
        Arc::new(DesktopFixFiles::new()),
        Arc::new(Marks(vec!["Game/data/resources.pak"])),
    );
    assert!(matches!(
        library.apply(&service, "D", OPERATION),
        Err(FixError::Declined(FixDecline::Marked(path))) if path.as_str() == "Game/data/resources.pak"
    ));
    assert_eq!(library.game(), original());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(service.read(&id()).expect("view").offer, None);
}

#[test]
fn play_waits_for_a_fix_that_changes_and_a_fix_waits_for_a_game_started_meanwhile() {
    let library = Library::new();
    let racing = |state| {
        library.service_with(
            Arc::new(RacingStore {
                inner: library.store.clone(),
                state,
            }),
            Arc::new(DesktopFixFiles::new()),
            Arc::new(DesktopFixMarks::new()),
        )
    };
    assert!(matches!(
        library.apply(&racing(AppliedFixState::Applying), "D", OPERATION),
        Err(FixError::InUse)
    ));
    assert_eq!(library.game(), original());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    let ended = |library: &Library, state| {
        let mut started = library
            .store
            .read_launch_activity(&racing_start(state))
            .expect("activity")
            .expect("started");
        started.status = LaunchActivityStatus::Failed;
        started.error = Some("ended for the test".to_owned());
        started.ended_at = Some(NOW.to_owned());
        library.store.save_launch_activity(&started).expect("end");
    };
    ended(&library, AppliedFixState::Applying);

    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    assert!(matches!(
        library.undo(&racing(AppliedFixState::Undoing)),
        Err(FixError::InUse)
    ));
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(library.record(), Some(('D', AppliedFixState::Applied)));
    ended(&library, AppliedFixState::Undoing);

    for state in [AppliedFixState::Applying, AppliedFixState::Undoing] {
        library
            .store
            .set_applied_fix_state(&id(), OPERATION, state, None)
            .expect("state");
        assert!(matches!(library.play(), Err(LaunchError::FixChanging)));
    }
}

#[test]
fn verify_repair_uninstall_relocate_and_fix_file_names_wait_while_a_fix_is_applied_or_undone() {
    let library = Library::new();
    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    library
        .store
        .set_applied_fix_state(&id(), OPERATION, AppliedFixState::Undoing, None)
        .expect("state");
    let maintenance = LibraryMaintenanceService::new(
        library.store.clone(),
        library.store.clone(),
        library.store.clone(),
        library.store.clone(),
        Arc::new(DesktopLibraryMaintenance::new()),
        Arc::new(DesktopPackageManifestReader::new()),
        Arc::new(DesktopPackageInstaller::new()),
    )
    .with_file_names(
        Arc::new(DesktopInstalledFileNames::new()),
        library.store.clone(),
    );
    for result in [
        maintenance.verify(&id(), NOW.to_owned()).map(|_| ()),
        maintenance
            .repair(&id(), "repair-1".to_owned(), NOW.to_owned())
            .map(|_| ()),
        maintenance.uninstall(&id()),
        maintenance
            .relocate(
                &id(),
                library.root.to_str().expect("root").to_owned(),
                NOW.to_owned(),
            )
            .map(|_| ()),
        maintenance
            .fix_file_names(&id(), NOW.to_owned())
            .map(|_| ()),
    ] {
        assert!(matches!(
            result,
            Err(LibraryMaintenanceError::InstallationInUse)
        ));
    }
    assert_eq!(library.game(), fixed_by_d());
}

#[test]
fn a_start_removes_folders_aside_no_record_names_and_keeps_the_applied_fixs() {
    let library = Library::new();
    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    let aside = |operation: &str| library.library.join(format!(".dla-fix-{operation}"));
    let orphan = "00000000-0000-4000-8000-000000000001";
    fs::create_dir_all(aside(orphan).join("new")).expect("orphan");
    fs::write(
        aside(orphan).join("aside.json"),
        format!(r#"{{"installationId":"installation-1","operationId":"{orphan}"}}"#),
    )
    .expect("marker");
    fs::write(aside(orphan).join("new/0"), "a file of a fix never applied").expect("file");
    let empty = "00000000-0000-4000-8000-000000000002";
    fs::create_dir(aside(empty)).expect("empty");
    let unreadable = "00000000-0000-4000-8000-000000000003";
    fs::create_dir(aside(unreadable)).expect("unreadable");
    fs::write(aside(unreadable).join("aside.json"), "not json").expect("marker");
    fs::write(aside(unreadable).join("something"), "kept").expect("file");
    fs::create_dir(aside("not-an-operation")).expect("other");

    let recovery = library.service().recover().expect("recover");
    assert_eq!(recovery.orphan_asides, 2);
    assert_eq!(
        library.asides(),
        [
            format!(".dla-fix-{unreadable}"),
            format!(".dla-fix-{OPERATION}"),
            ".dla-fix-not-an-operation".to_owned(),
        ]
    );
    assert_eq!(library.game(), fixed_by_d());
}

#[test]
fn relocate_carries_the_folder_aside_and_undo_works_from_the_new_folder() {
    let library = Library::new();
    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    let moved_library = library.library.with_file_name("moved");
    fs::create_dir(&moved_library).expect("moved library");
    let moved = moved_library.join("RJ000001");
    fs::rename(&library.root, &moved).expect("player moves the game");
    let from = library.root.to_str().expect("root").to_owned();
    let to = moved.to_str().expect("root").to_owned();
    let mut prepared = library
        .store
        .read_prepared_package(&id())
        .expect("read")
        .expect("prepared");
    prepared.destination_root = to.clone();
    library
        .store
        .save_prepared_package(&prepared)
        .expect("relocated");

    let fixes = FixAsides::new(library.store.clone(), Arc::new(DesktopFixFiles::new()));
    fixes.relocated(&id(), &from, &to).expect("carried");
    assert!(library.asides().is_empty());
    assert_eq!(asides_in(&moved_library), [format!(".dla-fix-{OPERATION}")]);
    fixes.relocated(&id(), &from, &to).expect("carried once");

    library.undo(&library.service()).expect("undo");
    assert_eq!(tree(&moved), original());
    assert!(asides_in(&moved_library).is_empty());
}

#[test]
fn a_fix_of_the_release_an_update_replaced_no_longer_applies_and_undo_only_forgets_it() {
    let library = Library::new();
    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    // An update unpacks the new release into its own folder beside the old
    // one and points the installation at it.
    let updated = library.library.join("RJ000001 2024-06-01");
    fs::create_dir_all(updated.join("Game")).expect("folders");
    fs::write(updated.join("Game/Game.exe"), "program of the new release").expect("program");
    let mut prepared = library
        .store
        .read_prepared_package(&id())
        .expect("read")
        .expect("prepared");
    prepared.destination_root = updated.to_str().expect("root").to_owned();
    prepared.prepared_at = "2026-12-11T09:00:00Z".to_owned();
    prepared.version = Some(GameVersion {
        day: "2024-06-01".to_owned(),
        version: None,
    });
    if let Some(action) = prepared.preferred_action.as_mut() {
        action.expected_sha256 = Some(sha256(b"program of the new release"));
    }
    library
        .store
        .save_prepared_package(&prepared)
        .expect("updated");

    library.plays_with("program of the new release");
    let service = library.service();
    let view = service.read(&id()).expect("view");
    assert_eq!(
        (view.applied, view.offer, view.unfinished),
        (None, None, false)
    );

    assert_eq!(library.undo(&service).expect("undo"), Undone::default());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(
        tree(&updated),
        tree_of(
            &[("Game/Game.exe", "program of the new release")],
            &["Game"]
        )
    );
    assert_eq!(library.game(), fixed_by_d());
}

/// The launcher's translation and cheats as the fix service meets them:
/// what the game folder held when they were taken out and put back.
struct Around {
    root: PathBuf,
    seen: Mutex<Vec<(&'static str, Tree)>>,
    not_back: bool,
}

impl Around {
    fn new(library: &Library, not_back: bool) -> Arc<Self> {
        Arc::new(Self {
            root: library.root.clone(),
            seen: Mutex::new(Vec::new()),
            not_back,
        })
    }

    fn seen(&self) -> Vec<(&'static str, Tree)> {
        std::mem::take(&mut *self.seen.lock().expect("seen"))
    }
}

impl LauncherChangesAroundFix for Around {
    fn take_out(
        &self,
        _installation_id: &InstallationId,
        _now: &str,
    ) -> Result<TakenOut, NotTakenOut> {
        self.seen
            .lock()
            .expect("seen")
            .push(("out", tree(&self.root)));
        Ok(TakenOut {
            translation: None,
            cheats: Some(Vec::new()),
        })
    }

    fn put_back(
        &self,
        _installation_id: &InstallationId,
        taken: &TakenOut,
        _now: &str,
    ) -> Vec<NotPutBack> {
        assert_eq!(taken.cheats, Some(Vec::new()));
        self.seen
            .lock()
            .expect("seen")
            .push(("back", tree(&self.root)));
        self.not_back
            .then(|| NotPutBack {
                change: LauncherChange::Cheats,
                error: "the sheet is gone".to_owned(),
            })
            .into_iter()
            .collect()
    }
}

#[test]
fn translation_and_cheats_go_out_before_a_file_moves_and_back_over_the_change() {
    let library = Library::new();
    let around = Around::new(&library, false);
    let service = library.service().with_changes_around(around.clone());
    let end = service.apply(&id(), letter("D"), OPERATION, NOW, &|_| {});
    end.result.expect("apply");
    assert!(end.turned_off.is_empty());
    assert_eq!(around.seen(), [("out", original()), ("back", fixed_by_d())]);

    // What cannot go back in stays off; the fix is removed all the same.
    let around = Around::new(&library, true);
    let service = library.service().with_changes_around(around.clone());
    let end = service.undo(&id(), NOW, &|_| {});
    assert_eq!(end.result.expect("undo"), Undone::default());
    assert_eq!(
        end.turned_off
            .iter()
            .map(|problem| problem.change)
            .collect::<Vec<_>>(),
        [LauncherChange::Cheats]
    );
    assert_eq!(around.seen(), [("out", fixed_by_d()), ("back", original())]);
    assert_eq!(library.record(), None);

    // A file to replace found marked once they are out: the fix is
    // declined and they go back into the game as it was.
    let around = Around::new(&library, false);
    let service = library
        .service_with(
            library.store.clone(),
            Arc::new(DesktopFixFiles::new()),
            Arc::new(Marks(vec!["Game/data/resources.pak"])),
        )
        .with_changes_around(around.clone());
    let end = service.apply(&id(), letter("D"), OPERATION, NOW, &|_| {});
    assert!(matches!(
        end.result,
        Err(FixError::Declined(FixDecline::Marked(_)))
    ));
    assert_eq!(around.seen(), [("out", original()), ("back", original())]);
    assert_eq!(library.game(), original());
    assert!(library.asides().is_empty());
}

/// Unpacks a newer release beside the game and points the installation at
/// it, as an update does just before it drops the fix; the folder before.
fn switch_to_a_new_release(library: &Library) -> (String, PathBuf) {
    let updated = library.library.join("RJ000001 2024-06-01");
    fs::create_dir_all(updated.join("Game")).expect("folders");
    fs::write(updated.join("Game/Game.exe"), "program of the new release").expect("program");
    let mut prepared = library
        .store
        .read_prepared_package(&id())
        .expect("read")
        .expect("prepared");
    let before = prepared.destination_root.clone();
    prepared.destination_root = updated.to_str().expect("root").to_owned();
    prepared.prepared_at = "2026-12-11T09:00:00.25Z".to_owned();
    prepared.version = Some(GameVersion {
        day: "2024-06-01".to_owned(),
        version: None,
    });
    if let Some(action) = prepared.preferred_action.as_mut() {
        action.expected_sha256 = Some(sha256(b"program of the new release"));
    }
    library
        .store
        .save_prepared_package(&prepared)
        .expect("updated");
    (before, updated)
}

#[test]
fn an_update_leaves_the_fix_in_the_folder_before_and_offers_the_new_releases_own() {
    let library = Library::new();
    library
        .archive
        .publish_for("2024-06-01", 'A', &[("Game.exe", "program fixed by A")]);
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    let (before, updated) = switch_to_a_new_release(&library);

    service.replaced(&id(), &before).expect("dropped");
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(library.game(), fixed_by_d());
    library.plays_with("program of the new release");
    let view = service.read(&id()).expect("view");
    assert_eq!(
        (
            view.applied,
            view.offer.map(|offer| (offer.day, offer.letter.as_char())),
        ),
        (None, Some(("2024-06-01".to_owned(), 'A')))
    );
    assert_eq!(
        tree(&updated),
        tree_of(
            &[("Game/Game.exe", "program of the new release")],
            &["Game"]
        )
    );

    // A fix cut short in the folder before is finished there first.
    let library = Library::new();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    library
        .store
        .set_applied_fix_state(&id(), OPERATION, AppliedFixState::Applying, None)
        .expect("cut short");
    let (before, _) = switch_to_a_new_release(&library);
    service.replaced(&id(), &before).expect("dropped");
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(library.game(), original());
}

#[test]
fn repair_and_uninstall_drop_the_fix_and_its_folder_aside_and_play_works_right_after_repair() {
    let library = Library::new();
    let service = library.service();
    let root = library.root.to_str().expect("root").to_owned();
    let fixes = FixAsides::new(library.store.clone(), Arc::new(DesktopFixFiles::new()));
    library.apply(&service, "D", OPERATION).expect("apply");

    // Repair rebuilds the folder from the package.
    fs::remove_dir_all(&library.root).expect("old folder");
    for (file, text) in ORIGINAL {
        let file = library.root.join(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("folders");
        fs::write(file, text).expect("file");
    }
    fixes.repaired(&id(), &root).expect("repaired");
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    library.plays_with("original program");
    assert_eq!(
        service
            .read(&id())
            .expect("view")
            .offer
            .map(|offer| offer.letter.as_char()),
        Some('D')
    );

    library
        .apply(&service, "D", NEWER_OPERATION)
        .expect("apply again");
    fs::remove_dir_all(&library.root).expect("uninstalled");
    fixes.uninstalled(&id(), &root);
    assert!(library.asides().is_empty());
}

#[test]
fn verify_finds_a_fixed_game_whole_and_a_fixed_file_changed_since_modified() {
    let library = Library::new();
    fs::write(
        library.root.join(".dla-installation.json"),
        r#"{"operationId":"install","installationId":"installation-1","installedFileCount":3,"installedBytes":41}"#,
    )
    .expect("marker");
    let maintenance = LibraryMaintenanceService::new(
        library.store.clone(),
        library.store.clone(),
        library.store.clone(),
        library.store.clone(),
        Arc::new(DesktopLibraryMaintenance::new()),
        Arc::new(DesktopPackageManifestReader::new()),
        Arc::new(DesktopPackageInstaller::new()),
    )
    .with_launcher_changes(library.store.clone())
    .with_fixes(Arc::new(FixAsides::new(
        library.store.clone(),
        Arc::new(DesktopFixFiles::new()),
    )));
    let state = || {
        let report = maintenance.verify(&id(), NOW.to_owned()).expect("verify");
        (report.state, report.expected_files, report.present_files)
    };
    assert_eq!(state(), (InstallationHealthState::Healthy, 3, 3));

    library
        .apply(&library.service(), "D", OPERATION)
        .expect("apply");
    assert_eq!(state(), (InstallationHealthState::Healthy, 4, 4));

    fs::write(
        library.root.join("Game/data/resources.pak"),
        "resources fixed by D, then changed",
    )
    .expect("changed");
    assert_eq!(state().0, InstallationHealthState::ModifiedFiles);
}

/// A fix's version day and letter.
type DayLetter = (String, char);

impl Library {
    /// Verify's verdict, with what it expected and found. The installer's
    /// marker is there only while Verify reads the folder.
    fn verify(&self) -> (InstallationHealthState, u64, u64) {
        let marker = self.root.join(".dla-installation.json");
        fs::write(
            &marker,
            r#"{"operationId":"install","installationId":"installation-1","installedFileCount":3,"installedBytes":41}"#,
        )
        .expect("marker");
        let report = LibraryMaintenanceService::new(
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            Arc::new(DesktopLibraryMaintenance::new()),
            Arc::new(DesktopPackageManifestReader::new()),
            Arc::new(DesktopPackageInstaller::new()),
        )
        .with_launcher_changes(self.store.clone())
        .with_fixes(Arc::new(FixAsides::new(
            self.store.clone(),
            Arc::new(DesktopFixFiles::new()),
        )))
        .verify(&id(), NOW.to_owned())
        .expect("verify");
        fs::remove_file(marker).expect("marker");
        (report.state, report.expected_files, report.present_files)
    }

    /// What the Library card shows: the letter applied and the one offered.
    fn shown(&self, service: &GameFixService) -> (Option<DayLetter>, Option<DayLetter>) {
        let view = service.read(&id()).expect("view");
        assert!(!view.unfinished && view.checked);
        let letter = |offer: dla_application::fixes::FixOffer| (offer.day, offer.letter.as_char());
        (view.applied.map(letter), view.offer.map(letter))
    }
}

#[test]
fn a_release_never_updated_is_offered_the_fix_of_its_day_and_keeps_it_over_a_restart_and_imports() {
    let library = Library::never_updated();
    let service = library.service();
    assert_eq!(library.shown(&service), (None, Some((DAY.to_owned(), 'D'))));
    library.plays_with("original program");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 3, 3));

    library.apply(&service, "D", OPERATION).expect("apply");
    assert_eq!(library.game(), fixed_by_d());
    let record = library.store.read_applied_fix(&id()).expect("read");
    assert_eq!(
        record.map(|fix| (fix.day, fix.letter.as_char(), fix.state)),
        Some((DAY.to_owned(), 'D', AppliedFixState::Applied))
    );
    library.plays_with("program fixed by D");

    // A restart: a new service finishes nothing and keeps the folder aside.
    let service = library.service();
    let recovery = service.recover().expect("recover");
    assert_eq!(
        (
            recovery.rolled_back,
            recovery.completed,
            recovery.unfinished.len(),
            recovery.orphan_asides
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(library.asides(), [format!(".dla-fix-{OPERATION}")]);
    assert_eq!(library.shown(&service), (Some((DAY.to_owned(), 'D')), None));
    library.plays_with("program fixed by D");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 4, 4));

    // An import that lacks the work, then one that moved its release day:
    // the fix stays applied, shown and checked, and is offered nothing new.
    for listed in [None, Some(Catalog::listed("2024-05-02", ""))] {
        library.catalog.import(listed);
        let service = library.service();
        service.recover().expect("recover");
        assert_eq!(library.shown(&service), (Some((DAY.to_owned(), 'D')), None));
        library.plays_with("program fixed by D");
        assert_eq!(library.verify(), (InstallationHealthState::Healthy, 4, 4));
        assert!(matches!(
            library.apply(&service, "D", NEWER_OPERATION),
            Err(FixError::NotOffered)
        ));
    }

    // And Undo gives back every original byte.
    assert_eq!(
        library.undo(&library.service()).expect("undo"),
        Undone::default()
    );
    assert_eq!(library.game(), original());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    library.plays_with("original program");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 3, 3));
}

#[test]
fn a_crash_while_a_fix_goes_on_a_release_never_updated_is_rolled_back_at_the_next_start() {
    let mut steps = 0;
    loop {
        let library = Library::never_updated();
        let faults = Faults::new(steps, true);
        let result = library.apply(&library.faulty(&faults), "D", OPERATION);
        if !faults.hit() {
            result.expect("apply with no crash");
            break;
        }
        // The catalog may be gone by the next start: neither the recovery
        // nor the player's Undo needs it.
        library.catalog.import(None);
        if library.record().is_some() && steps % 2 == 1 {
            assert_eq!(
                library.undo(&library.service()).expect("undo"),
                Undone::default()
            );
        }
        let recovery = library.service().recover().expect("recover");
        assert!(recovery.unfinished.is_empty(), "step {steps}");
        assert_eq!(library.game(), original(), "step {steps}");
        assert_eq!(library.record(), None, "step {steps}");
        assert!(library.asides().is_empty(), "step {steps}");
        steps += 1;
        assert!(steps < 100);
    }
    assert!(steps >= 12, "only {steps} steps");
}

#[test]
fn an_updated_release_is_not_offered_the_fix_of_the_works_release_day() {
    let library = Library::new();
    library
        .catalog
        .import(Some(Catalog::listed(DAY, "2024-06-01")));
    let mut prepared = library
        .store
        .read_prepared_package(&id())
        .expect("read")
        .expect("prepared");
    prepared.version = Some(GameVersion {
        day: "2024-06-01".to_owned(),
        version: None,
    });
    prepared.source_set.volumes[0].sha256 = Some(ARCHIVE_SHA256.to_owned());
    library
        .store
        .save_prepared_package(&prepared)
        .expect("prepared package");

    let service = library.service();
    assert_eq!(library.shown(&service), (None, None));
    assert!(matches!(
        library.apply(&service, "D", OPERATION),
        Err(FixError::NotListed)
    ));
    assert_eq!(library.game(), original());
    assert!(library.asides().is_empty());
}

#[test]
fn a_work_added_as_a_folder_gets_no_fix() {
    let library = Library::new();
    let folder = library.library.join("RJ000001 folder");
    fs::create_dir_all(folder.join("Game")).expect("folders");
    fs::write(folder.join("Game/Game.exe"), "original program").expect("program");
    let added = InstallationId("installation-2".to_owned());
    let mut installation = InstallationStore::read(library.store.as_ref(), &id())
        .expect("read")
        .expect("work");
    installation.id = added.clone();
    installation.root_path = folder.to_str().expect("folder").to_owned();
    library
        .store
        .create(&installation)
        .expect("added as a folder");

    let service = library.service();
    let view = service.read(&added).expect("view");
    assert_eq!(
        (view.offer, view.applied, view.unfinished, view.checked),
        (None, None, false, true)
    );
    assert!(matches!(
        service
            .apply(&added, letter("D"), OPERATION, NOW, &|_| {})
            .result,
        Err(FixError::NotOffered)
    ));
    assert_eq!(
        tree(&folder),
        tree_of(&[("Game/Game.exe", "original program")], &["Game"])
    );
}

#[test]
fn a_fix_on_a_release_never_updated_goes_with_an_update_or_a_repair_and_only_another_release_forgets_it()
 {
    // An update that states its new release's day drops the record itself.
    let library = Library::never_updated();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    let (before, _) = switch_to_a_new_release(&library);
    service.replaced(&id(), &before).expect("dropped");
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(library.game(), fixed_by_d());

    // A record an update left behind is another release's only because the
    // package now states another day: shown nowhere, and Undo forgets it
    // without touching either folder.
    let library = Library::never_updated();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    let (_, updated) = switch_to_a_new_release(&library);
    assert_eq!(library.shown(&service), (None, None));
    library.plays_with("program of the new release");
    assert_eq!(library.undo(&service).expect("undo"), Undone::default());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(
        tree(&updated),
        tree_of(
            &[("Game/Game.exe", "program of the new release")],
            &["Game"]
        )
    );

    // Repair rebuilds the folder from the package and drops the fix.
    let library = Library::never_updated();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    fs::remove_dir_all(&library.root).expect("old folder");
    for (file, text) in ORIGINAL {
        let file = library.root.join(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("folders");
        fs::write(file, text).expect("file");
    }
    FixAsides::new(library.store.clone(), Arc::new(DesktopFixFiles::new()))
        .repaired(&id(), library.root.to_str().expect("root"))
        .expect("repaired");
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    library.plays_with("original program");
    assert_eq!(library.shown(&service), (None, Some((DAY.to_owned(), 'D'))));
}

/// The second part of a split set: its files are recorded with the first.
fn empty_part() -> CatalogRomContents {
    CatalogRomContents {
        entry_count: Some(0),
        entries: Vec::new(),
        ..Catalog::files_of("RJ000001", None)
    }
}

impl Library {
    /// The record, as a launcher before migration 0041 wrote it: without
    /// the package it was applied to.
    fn forget_the_records_package(&self) {
        let mut record = self
            .store
            .read_applied_fix(&id())
            .expect("read")
            .expect("record");
        self.store
            .remove_applied_fix(&id(), &record.operation_id)
            .expect("removed");
        record.package_prepared_at = None;
        self.store.begin_applied_fix(&record).expect("old record");
    }
}

#[test]
fn a_repacked_release_proven_by_its_files_gets_the_fix_of_the_release_day_and_keeps_it() {
    let library = Library::repacked();
    let service = library.service();
    assert_eq!(library.shown(&service), (None, Some((DAY.to_owned(), 'D'))));
    library.plays_with("original program");

    library.apply(&service, "D", OPERATION).expect("apply");
    assert_eq!(library.game(), fixed_by_d());
    let prepared = library
        .store
        .read_prepared_package(&id())
        .expect("read")
        .expect("prepared");
    let record = library
        .store
        .read_applied_fix(&id())
        .expect("read")
        .expect("record");
    assert_eq!(
        (
            record.day.as_str(),
            record.package_prepared_at.as_deref(),
            record.state
        ),
        (
            DAY,
            Some(prepared.prepared_at.as_str()),
            AppliedFixState::Applied
        )
    );
    assert_eq!(
        prepared.version.map(|version| version.day),
        Some(REPACKED.to_owned())
    );
    library.plays_with("program fixed by D");

    // A restart.
    let service = library.service();
    let recovery = service.recover().expect("recover");
    assert_eq!(
        (
            recovery.rolled_back,
            recovery.completed,
            recovery.unfinished.len(),
            recovery.orphan_asides
        ),
        (0, 0, 0, 0)
    );
    assert_eq!(library.asides(), [format!(".dla-fix-{OPERATION}")]);
    assert_eq!(library.shown(&service), (Some((DAY.to_owned(), 'D')), None));
    library.plays_with("program fixed by D");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 4, 4));

    // An import without the file records, then one without the work: the
    // fix stays applied, shown, checked and verified, with nothing new
    // offered over it.
    for work in [Some(Catalog::repacked()), None] {
        library.catalog.import(work);
        library.catalog.import_files(Vec::new());
        let service = library.service();
        service.recover().expect("recover");
        assert_eq!(library.shown(&service), (Some((DAY.to_owned(), 'D')), None));
        library.plays_with("program fixed by D");
        assert_eq!(library.verify(), (InstallationHealthState::Healthy, 4, 4));
        assert!(matches!(
            library.apply(&service, "D", NEWER_OPERATION),
            Err(FixError::NotOffered)
        ));
    }

    // Undo gives back every original byte, and with no proof left nothing
    // is offered again.
    assert_eq!(
        library.undo(&library.service()).expect("undo"),
        Undone::default()
    );
    assert_eq!(library.game(), original());
    assert_eq!(library.record(), None);
    assert!(library.asides().is_empty());
    library.plays_with("original program");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 3, 3));
    assert_eq!(library.shown(&library.service()), (None, None));
}

#[test]
fn a_dated_archive_whose_files_are_not_proven_the_same_gets_no_fix_of_the_release_day() {
    let truncated = CatalogRomContents {
        truncated: true,
        ..Catalog::files_of("RJ000001 2025-10-31", None)
    };
    let mut unhashed = Catalog::files_of("RJ000001 2025-10-31", None);
    unhashed.entries[1].sha256 = String::new();
    for (installed, case) in [
        (
            Catalog::files_of("RJ000001 2025-10-31", Some("program of the update")),
            "a really updated game, one file changed",
        ),
        (truncated, "a scan cut short"),
        (unhashed, "a file without SHA-256"),
    ] {
        let library = Library::repacked();
        library.catalog.import_files(vec![
            (0, Catalog::files_of("RJ000001", None)),
            (1, empty_part()),
            (2, installed),
        ]);
        let service = library.service();
        assert_eq!(library.shown(&service), (None, None), "{case}");
        assert!(
            matches!(
                library.apply(&service, "D", OPERATION),
                Err(FixError::NotListed)
            ),
            "{case}"
        );
        assert_eq!(library.game(), original(), "{case}");
        assert_eq!(library.record(), None, "{case}");
        assert!(library.asides().is_empty(), "{case}");
    }
}

#[test]
fn a_fix_listed_under_the_repacked_archives_own_day_wins_over_the_release_days() {
    let library = Library::repacked();
    library
        .archive
        .publish_for(REPACKED, 'B', &[("Game.exe", "program fixed by B")]);
    let service = library.service();
    assert_eq!(
        library.shown(&service),
        (None, Some((REPACKED.to_owned(), 'B')))
    );
    library.apply(&service, "B", OPERATION).expect("apply");
    library.plays_with("program fixed by B");
    let record = library
        .store
        .read_applied_fix(&id())
        .expect("read")
        .expect("record");
    assert_eq!(record.day, REPACKED);
    // Letter D of the release day is never looked for.
    assert!(matches!(
        library.apply(&service, "D", NEWER_OPERATION),
        Err(FixError::NotListed)
    ));
    library.plays_with("program fixed by B");
}

#[test]
fn a_fix_an_update_left_behind_is_only_forgotten_even_when_the_new_release_states_its_day() {
    // A new release that states the fix's own day is the case a day could
    // not tell apart from the release the fix went on.
    for new_day in ["2024-06-01", DAY] {
        let library = Library::repacked();
        let service = library.service();
        library.apply(&service, "D", OPERATION).expect("apply");
        let (_, updated) = switch_to_a_new_release(&library);
        let mut prepared = library
            .store
            .read_prepared_package(&id())
            .expect("read")
            .expect("prepared");
        prepared.version = Some(GameVersion {
            day: new_day.to_owned(),
            version: None,
        });
        library
            .store
            .save_prepared_package(&prepared)
            .expect("updated");

        // Not shown, not checked at Play, not expected by Verify, and
        // nothing offered while it stays.
        assert_eq!(library.shown(&service), (None, None), "{new_day}");
        library.plays_with("program of the new release");
        let fixes = FixAsides::new(library.store.clone(), Arc::new(DesktopFixFiles::new()));
        assert!(fixes.written(&prepared).expect("written").is_empty());
        let mut before = prepared.clone();
        before.prepared_at = NOW.to_owned();
        assert_eq!(fixes.written(&before).expect("written").len(), 4);
        // Undo forgets it without touching either folder.
        assert_eq!(library.undo(&service).expect("undo"), Undone::default());
        assert_eq!(library.record(), None);
        assert!(library.asides().is_empty());
        assert_eq!(library.game(), fixed_by_d());
        assert_eq!(
            tree(&updated),
            tree_of(
                &[("Game/Game.exe", "program of the new release")],
                &["Game"]
            )
        );
    }
}

#[test]
fn a_fix_recorded_before_records_kept_their_package_is_read_by_its_day() {
    // Applied to a release never updated, with the work's release day.
    let library = Library::never_updated();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    library.forget_the_records_package();
    assert_eq!(library.shown(&service), (Some((DAY.to_owned(), 'D')), None));
    library.plays_with("program fixed by D");
    assert_eq!(library.verify(), (InstallationHealthState::Healthy, 4, 4));
    assert_eq!(library.undo(&service).expect("undo"), Undone::default());
    assert_eq!(library.game(), original());
    assert!(library.asides().is_empty());

    // Applied to the release an update then replaced, which states its own
    // day: forgotten without touching either folder.
    let library = Library::new();
    let service = library.service();
    library.apply(&service, "D", OPERATION).expect("apply");
    library.forget_the_records_package();
    let (_, updated) = switch_to_a_new_release(&library);
    assert_eq!(library.shown(&service), (None, None));
    library.plays_with("program of the new release");
    assert_eq!(library.undo(&service).expect("undo"), Undone::default());
    assert_eq!(library.record(), None);
    assert_eq!(library.game(), fixed_by_d());
    assert_eq!(
        tree(&updated),
        tree_of(
            &[("Game/Game.exe", "program of the new release")],
            &["Game"]
        )
    );
}

/// A second program of the game beside its own, as a seller's starter.
const STARTER: (&str, &str) = ("Game/startup.exe", "starter program");

/// The catalog Edit details reads only for a work code typed in, which
/// these tests never type.
struct NoCodesTyped;

impl CatalogIdentityReader for NoCodesTyped {
    fn read_works_by_codes(
        &self,
        _codes: &[String],
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        unreachable!("no work code is typed")
    }
    fn resolve_archive_hash(
        &self,
        _hash: &ArchiveHash,
    ) -> Result<Vec<CatalogWork>, CatalogIdentityError> {
        unreachable!("no archive is matched")
    }
    fn find_archive_candidates_by_size(
        &self,
        _size: &str,
        _limit: usize,
    ) -> Result<Vec<CatalogArchiveIdentity>, CatalogIdentityError> {
        unreachable!("no archive is matched")
    }
}

impl Library {
    /// The work unpacked from an archive whose inspection found the game's
    /// program and [`STARTER`] beside it.
    fn with_a_starter() -> Self {
        let library = Self::new();
        fs::write(library.root.join(STARTER.0), STARTER.1).expect("starter");
        let programs = [("Game/Game.exe", "original program"), STARTER];
        let mut installation = library
            .store
            .read(&id())
            .expect("read")
            .expect("installation");
        installation.detection.package_inspection = Some(PackageInspection {
            source: SourceArtifact {
                scan_entry_id: ScanEntryId("entry".to_owned()),
                kind: SourceArtifactKind::Archive,
                relative_path: path("RJ000001.zip"),
                size_bytes: None,
                sha256: None,
            },
            source_set: None,
            catalog_release: None,
            format: ArchiveFormat::Zip,
            safety: PackageSafety::Safe,
            entry_count: 4,
            file_count: 4,
            directory_count: 0,
            total_compressed_bytes: 56,
            total_uncompressed_bytes: 56,
            common_root: None,
            issues: Vec::new(),
            classification: PackageClassification {
                content_kind: PackageContentKind::WindowsGame,
                engine: None,
                platform: InstallationPlatform::Windows,
                confidence: InferenceConfidence::High,
                reason_codes: vec!["fixture".to_owned()],
                content_root: Some(path("Game")),
                launch_candidates: programs
                    .iter()
                    .map(|(program, bytes)| PackageLaunchCandidate {
                        action: LaunchActionKind::LaunchExecutable,
                        relative_path: path(program),
                        supported_platforms: vec![InstallationPlatform::Windows],
                        confidence: InferenceConfidence::High,
                        reason_codes: vec!["fixture".to_owned()],
                        expected_sha256: Some(sha256(bytes.as_bytes())),
                    })
                    .collect(),
            },
            install_plan: InstallPlan {
                requires_extraction: true,
                content_root: Some(path("Game")),
                preferred_action: None,
                archive_retention: ArchiveRetentionPolicy::Keep,
            },
            inspected_at: NOW.to_owned(),
        });
        library
            .store
            .replace_detection(&id(), &installation.detection, installation.status, NOW)
            .expect("detection");
        library
    }

    /// What the launch service stores once a program tried from the
    /// quick-exit notice has run 15 seconds: the player's choice.
    fn keep_trial(&self, program: &str) {
        let mut installation = self.store.read(&id()).expect("read").expect("installation");
        let mut overrides = installation.overrides.clone();
        overrides.preferred_action = Some(ManualLaunchSelection {
            action: LaunchActionKind::LaunchExecutable,
            target: LaunchTarget::RelativePath(path(program)),
            chosen_by: StartChooser::Player,
        });
        installation
            .replace_overrides(overrides, NOW.to_owned())
            .expect("overrides");
        self.store
            .replace_overrides(
                &id(),
                &installation.overrides,
                installation.status,
                &installation.updated_at,
            )
            .expect("kept");
    }

    /// Picks `program` in Starts with of Edit details, which sends the
    /// whole set of the player's corrections and never who chose.
    fn choose_in_edit_details(&self, program: &str) {
        let overrides = self
            .store
            .read(&id())
            .expect("read")
            .expect("installation")
            .overrides;
        InstallationReviewService::new(Arc::new(NoCodesTyped), self.store.clone())
            .save(
                InstallationReviewRequest {
                    installation_id: id(),
                    catalog_identity: overrides.catalog_identity,
                    custom_title: overrides.custom_title,
                    preferred_action: Some(ManualLaunchSelection {
                        action: LaunchActionKind::LaunchExecutable,
                        target: LaunchTarget::RelativePath(path(program)),
                        chosen_by: StartChooser::Launcher,
                    }),
                    content_items: overrides.content_items,
                },
                NOW.to_owned(),
            )
            .expect("saved");
    }

    /// The program the player chose, if any.
    fn chosen(&self) -> Option<String> {
        self.store
            .read(&id())
            .expect("read")
            .expect("installation")
            .overrides
            .preferred_action
            .filter(|selection| selection.chosen_by == StartChooser::Player)
            .map(|selection| match selection.target {
                LaunchTarget::RelativePath(program) => program.as_str().to_owned(),
                LaunchTarget::InstallationRoot => String::new(),
            })
    }
}

#[test]
fn a_fix_that_brings_its_program_takes_play_from_a_kept_trial_until_the_player_chooses_again() {
    let library = Library::with_a_starter();
    let service = library.service();
    library.keep_trial(STARTER.0);
    library.plays_with(STARTER.1);

    library.apply(&service, "D", OPERATION).expect("apply");
    assert_eq!(library.chosen(), None);
    library.plays_with("program fixed by D");

    // Undo does not bring the choice back.
    library.undo(&service).expect("undo");
    assert_eq!(library.chosen(), None);
    library.plays_with("original program");

    library
        .apply(&service, "D", NEWER_OPERATION)
        .expect("apply again");
    library.plays_with("program fixed by D");
    library.choose_in_edit_details(STARTER.0);
    assert_eq!(library.chosen().as_deref(), Some(STARTER.0));
    library.plays_with(STARTER.1);
    assert_eq!(library.record(), Some(('D', AppliedFixState::Applied)));
}

#[test]
fn a_fix_without_a_program_of_its_own_keeps_the_players_start() {
    let library = Library::with_a_starter();
    library
        .archive
        .publish('D', &[("data/resources.pak", "resources fixed by D")]);
    let service = library.service();
    library.keep_trial(STARTER.0);

    library.apply(&service, "D", OPERATION).expect("apply");
    assert_eq!(library.record(), Some(('D', AppliedFixState::Applied)));
    assert_eq!(library.chosen().as_deref(), Some(STARTER.0));
    library.plays_with(STARTER.1);
}

#[test]
fn an_apply_that_fails_or_is_cut_short_at_any_step_keeps_the_players_start() {
    for crash in [false, true] {
        let mut steps = 0;
        loop {
            let library = Library::with_a_starter();
            library.keep_trial(STARTER.0);
            let faults = Faults::new(steps, crash);
            let result = library.apply(&library.faulty(&faults), "D", OPERATION);
            if !faults.hit() {
                result.expect("apply with no failure");
                assert_eq!(library.chosen(), None);
                break;
            }
            assert!(result.is_err(), "step {steps}, crash {crash}");
            library.service().recover().expect("recover");
            assert_eq!(library.record(), None, "step {steps}, crash {crash}");
            assert_eq!(
                library.chosen().as_deref(),
                Some(STARTER.0),
                "step {steps}, crash {crash}"
            );
            library.plays_with(STARTER.1);
            steps += 1;
            assert!(steps < 100);
        }
        assert!(steps >= 12, "only {steps} steps");
    }
}

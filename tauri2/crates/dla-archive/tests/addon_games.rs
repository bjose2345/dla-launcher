//! Add-ons put into a made-up game on disk and taken out again (ADR 0120):
//! the game ends with all of an add-on's files or none of them whatever step
//! fails, and taking it out gives back every byte.

mod migrated_library;

use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
};

use dla_application::{
    addon_layers::{
        AddonFiles, AddonGameState, AddonLayerError, AddonLayerParts, AddonLayerService,
        AddonLayerStore, GameAddonState, LayerAsides, OlderInGame, PassedFile, Renewed,
        SavesBeforeAddon, StageError,
    },
    addons::{
        AddonPlaceTools, AddonService, MarkedFiles, PackedGames, PublishedPlaces,
        WorkRelationReader,
    },
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    file_switch::{FixPlace, GameFileMoves, Undone},
    fixes::{
        FixAsides, FixError, FixMarks, GameFixService, LauncherChangesAroundFix, PublishedFixes,
        PublishedLetter,
    },
    installation::InstallationStore,
    launch::{
        FixAtStart, LaunchActivityStore, LaunchClock, LaunchError, LaunchExecutionPlan,
        LaunchExecutionResult, LaunchExecutor, LaunchInstallationRequest, LaunchService,
        StartFixes,
    },
    maintenance::{InstallationFixes, LibraryMaintenanceError, LibraryMaintenanceService},
    media::{ChangingFixes, MediaError},
    package_preparation::PackagePreparationStore,
    translation_and_cheats::{LauncherChange, NotPutBack, NotTakenOut, TakenOut},
};
use dla_archive::{
    DesktopAddonFiles, DesktopAddonFolders, DesktopFixFiles, DesktopInstalledFileNames,
    DesktopLibraryMaintenance, DesktopPackageInstaller, DesktopPackageManifestReader,
};
use dla_domain::{
    CatalogDescriptions, CatalogRelation, CatalogRom, CatalogRomContents, CatalogRomEntry,
    CatalogWork, CatalogWorkDetail,
    addon_layer::{AddonLayer, AddonLayerState, LayerFit},
    fix::{FileHash, FixLetter, InstalledEntry, PlacedFile},
    installation::{
        CatalogIdentity, InferenceConfidence, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationPlatform, InstallationStatus, LaunchActionKind,
        RelativePath,
    },
    launch::{LaunchActivity, LaunchActivityId, LaunchActivityStatus},
    maintenance::InstallationHealthState,
    package::{
        ArchiveRetentionPolicy, GameVersion, PackageLaunchCandidate, PackageSourceSet,
        PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    published_place::{PublishedPlace, PutPart},
    scanner::{ScanEntryId, ScanMatchConfidence},
};
use dla_sqlite::SqliteLibraryStore;
use sha2::{Digest, Sha256};
use tempfile::{TempDir, tempdir};

const GAME: &str = "RJ10000001";
/// Add-ons of the game.
const EXTRA: &str = "RJ10000002";
const OTHER: &str = "RJ10000003";
const DAY: &str = "2024-05-01";
const LATER: &str = "2024-06-01";
const NOW: &str = "2026-12-20T00:00:00Z";
const AFTER: &str = "2026-12-21T00:00:00Z";
const FIRST: &str = "00000000-0000-4000-8000-0000000000a1";
const SECOND: &str = "00000000-0000-4000-8000-0000000000a2";
const FIX: &str = "00000000-0000-4000-8000-0000000000f1";

const BASE: [(&str, &str); 6] = [
    ("Game/Game.exe", "program"),
    ("Game/engine.dll", "engine"),
    ("Game/www/js/plugins.js", "plugins"),
    ("Game/www/img/a.png", "picture a"),
    ("Game/www/save/file1.rpgsave", "the player's save"),
    ("Game/readme.txt", "read me"),
];
/// Replaces one file, brings one the game has, adds two, one of them in
/// folders the game lacks.
const EXTRA_FILES: [(&str, &str); 5] = [
    ("Extra/www/js/plugins.js", "plugins with the extra"),
    ("Extra/www/img/a.png", "picture a"),
    ("Extra/www/img/b.png", "picture b"),
    ("Extra/www/img/new/deep/c.png", "picture c"),
    ("Extra/readme.txt", "how to install"),
];

type Tree = BTreeMap<String, Option<String>>;

fn path(value: &str) -> RelativePath {
    RelativePath::parse(value).expect("path")
}

fn id(work: &str) -> InstallationId {
    InstallationId(format!("entry-{work}"))
}

fn sha256(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (file, text) in files {
        let file = root.join(file);
        fs::create_dir_all(file.parent().expect("parent")).expect("folders");
        fs::write(file, text).expect("file");
    }
}

/// Every folder and file under `root`, files with their text.
fn tree(root: &Path) -> Tree {
    walkdir::WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .map(|entry| {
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
            (name, text)
        })
        .collect()
}

/// `before` with these files over it, and the folders they need.
fn with(before: &Tree, files: &[(&str, &str)]) -> Tree {
    let mut tree = before.clone();
    for (file, text) in files {
        for (end, _) in file.match_indices('/') {
            tree.insert(file[..end].to_owned(), None);
        }
        tree.insert((*file).to_owned(), Some((*text).to_owned()));
    }
    tree
}

fn with_extra(before: &Tree) -> Tree {
    with(
        before,
        &[
            ("Game/www/js/plugins.js", "plugins with the extra"),
            ("Game/www/img/b.png", "picture b"),
            ("Game/www/img/new/deep/c.png", "picture c"),
        ],
    )
}

struct Relations;

impl WorkRelationReader for Relations {
    fn read_work_relations(
        &self,
        work_codes: &[String],
    ) -> Result<Vec<CatalogRelation>, CatalogError> {
        Ok([EXTRA, OTHER]
            .into_iter()
            .filter(|addon| work_codes.iter().any(|code| code == addon || code == GAME))
            .map(|addon| CatalogRelation {
                parent_work_code: GAME.to_owned(),
                child_work_code: addon.to_owned(),
                relation_type_code: "dlc".to_owned(),
                relation_type_label: String::new(),
            })
            .collect())
    }
}

/// The releases of the game the catalog lists, each with its files.
#[derive(Default)]
struct Catalog(Mutex<Vec<Vec<(String, String)>>>);

impl Catalog {
    fn list(&self, releases: &[&[(&str, &str)]]) {
        *self.0.lock().unwrap() = releases
            .iter()
            .map(|files| {
                files
                    .iter()
                    .map(|(file, text)| ((*file).to_owned(), (*text).to_owned()))
                    .collect()
            })
            .collect();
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
        let releases = match code {
            GAME => self.0.lock().unwrap().len(),
            _ => 0,
        };
        Ok(Some(CatalogWorkDetail {
            work: CatalogWork {
                code: code.to_owned(),
                source_code: code.to_owned(),
                title: format!("Title of {code}"),
                title_english: String::new(),
                added_date: DAY.to_owned(),
                release_date: DAY.to_owned(),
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
            roms: (0..releases)
                .map(|release| CatalogRom {
                    name: format!("{code}.zip"),
                    size: "1".to_owned(),
                    crc: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: "0".repeat(64),
                    file_count: None,
                    update_date: format!("2024-05-{:02}", release + 1),
                    version: String::new(),
                })
                .collect(),
            related_works: Vec::new(),
            rating: None,
            descriptions: CatalogDescriptions::default(),
        }))
    }
    fn read_rom_contents(
        &self,
        _: &str,
        position: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        Ok(self.0.lock().unwrap().get(position).map(|files| {
            let entries = files
                .iter()
                .map(|(file, text)| CatalogRomEntry {
                    entry_index: 0,
                    path: format!("{GAME}/{file}"),
                    extension: String::new(),
                    is_directory: false,
                    size: Some(text.len().to_string()),
                    crc32: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: sha256(text),
                    hash_status: "complete".to_owned(),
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
        }))
    }
}

#[derive(Default)]
struct Packed(bool);

impl PackedGames for Packed {
    fn packed(&self, _: &str, _: &RelativePath) -> bool {
        self.0
    }
}

struct Marks(Vec<&'static str>);

impl FixMarks for Marks {
    fn marked(&self, _: &str, path: &RelativePath) -> Result<bool, String> {
        Ok(self.0.contains(&path.as_str()))
    }
}

#[derive(Default)]
struct Saves {
    asked: Mutex<Vec<InstallationId>>,
    fails: bool,
}

impl SavesBeforeAddon for Saves {
    fn back_up(&self, id: &InstallationId, _: &str) -> Result<(), String> {
        self.asked.lock().unwrap().push(id.clone());
        match self.fails {
            true => Err("the disk is full".to_owned()),
            false => Ok(()),
        }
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
    inner: DesktopAddonFiles,
    faults: Arc<Faults>,
    free: Option<u64>,
    full: bool,
}

impl GameFileMoves for FaultyFiles {
    fn installed(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        self.faults.check("installed")?;
        self.inner.installed(root)
    }
    fn aside_root(&self, root: &str, operation_id: &str) -> Result<String, String> {
        self.inner.aside_root(root, operation_id)
    }
    fn hash(&self, root: &str, op: &str, place: &FixPlace) -> Result<Option<FileHash>, String> {
        self.faults.check("hash")?;
        self.inner.hash(root, op, place)
    }
    fn move_file(
        &self,
        root: &str,
        op: &str,
        from: &FixPlace,
        to: &FixPlace,
    ) -> Result<(), String> {
        self.faults.check("move")?;
        self.inner.move_file(root, op, from, to)
    }
    fn make_folder(&self, root: &str, path: &RelativePath) -> Result<(), String> {
        self.faults.check("make folder")?;
        self.inner.make_folder(root, path)
    }
    fn remove_empty_folder(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        self.faults.check("remove folder")?;
        self.inner.remove_empty_folder(root, path)
    }
    fn aside_present(&self, root: &str, id: &InstallationId, op: &str) -> Result<bool, String> {
        self.faults.check("aside present")?;
        self.inner.aside_present(root, id, op)
    }
    fn delete_aside(&self, root: &str, op: &str) -> Result<(), String> {
        self.faults.check("delete aside")?;
        self.inner.delete_aside(root, op)
    }
    fn carry_aside(&self, from: &str, to: &str, op: &str) -> Result<(), String> {
        self.inner.carry_aside(from, to, op)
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

impl AddonFiles for FaultyFiles {
    fn free_space(&self, root: &str) -> Option<u64> {
        self.free.or_else(|| self.inner.free_space(root))
    }
    fn size(&self, root: &str, path: &RelativePath) -> Result<u64, String> {
        self.faults.check("size")?;
        self.inner.size(root, path)
    }
    fn same_content(
        &self,
        root: &str,
        path: &RelativePath,
        other_root: &str,
        other: &RelativePath,
    ) -> Result<bool, String> {
        self.faults.check("same content")?;
        self.inner.same_content(root, path, other_root, other)
    }
    fn machine_code(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        self.faults.check("machine code")?;
        self.inner.machine_code(root, path)
    }
    fn stage(
        &self,
        root: &str,
        id: &InstallationId,
        op: &str,
        addon_root: &str,
        files: &[PlacedFile],
        copied: &dyn Fn(u64),
    ) -> Result<Vec<FileHash>, StageError> {
        self.faults.check("stage").map_err(StageError::Failed)?;
        let staged = self.inner.stage(root, id, op, addon_root, files, copied)?;
        // Half of the files are written when the disk is full.
        match self.full {
            true => Err(StageError::NoSpace),
            false => Ok(staged),
        }
    }
    fn pass_original(&self, root: &str, from: (&str, u32), to: (&str, u32)) -> Result<(), String> {
        self.faults.check("pass original")?;
        self.inner.pass_original(root, from, to)
    }
}

struct FaultyStore {
    inner: Arc<SqliteLibraryStore>,
    faults: Arc<Faults>,
    /// Starts the game the moment the record has this state, as a Play
    /// pressed then would.
    starts_at: Option<AddonLayerState>,
}

impl FaultyStore {
    fn start_when(&self, state: AddonLayerState) {
        if self.starts_at == Some(state) {
            self.inner
                .begin_launch_activity(&running(LaunchActivityStatus::Starting))
                .expect("start");
        }
    }
}

fn running(status: LaunchActivityStatus) -> LaunchActivity {
    LaunchActivity {
        id: LaunchActivityId("a start".to_owned()),
        installation_id: id(GAME),
        action: Some(LaunchActionKind::LaunchExecutable),
        target_path: Some("Game/Game.exe".to_owned()),
        adapter: None,
        status,
        process_id: None,
        error: None,
        attempted_at: NOW.to_owned(),
        started_at: None,
        ended_at: None,
        duration_ms: None,
        exit_code: None,
        stop_requested_at: None,
    }
}

impl AddonLayerStore for FaultyStore {
    fn layers_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String> {
        self.faults.check("layers")?;
        self.inner.layers_in(base)
    }
    fn layer_heads_in(&self, base: &InstallationId) -> Result<Vec<AddonLayer>, String> {
        self.inner.layer_heads_in(base)
    }
    fn layer_heads_of(
        &self,
        addon: &InstallationId,
        work: Option<&str>,
    ) -> Result<Vec<AddonLayer>, String> {
        self.inner.layer_heads_of(addon, work)
    }
    fn list_layer_heads(&self) -> Result<Vec<AddonLayer>, String> {
        self.inner.list_layer_heads()
    }
    fn read_layer(&self, op: &str) -> Result<Option<AddonLayer>, String> {
        self.faults.check("read layer")?;
        self.inner.read_layer(op)
    }
    fn begin_layer(&self, layer: &AddonLayer) -> Result<(), String> {
        self.faults.check("begin")?;
        self.inner.begin_layer(layer)?;
        self.start_when(layer.state);
        Ok(())
    }
    fn set_layer_state(&self, op: &str, state: AddonLayerState) -> Result<(), String> {
        self.faults.check("set state")?;
        self.inner.set_layer_state(op, state)?;
        self.start_when(state);
        Ok(())
    }
    fn record_layer_applied(&self, op: &str, at: &str) -> Result<(), String> {
        self.faults.check("record applied")?;
        self.inner.record_layer_applied(op, at)
    }
    fn drop_layer(&self, op: &str, passed: &[PassedFile]) -> Result<(), String> {
        self.faults.check("drop")?;
        self.inner.drop_layer(op, passed)
    }
    fn remove_layer(&self, op: &str, passed: &[PassedFile]) -> Result<(), String> {
        self.faults.check("remove record")?;
        self.inner.remove_layer(op, passed)
    }
    fn game_in_play(&self, base: &InstallationId) -> Result<bool, String> {
        self.faults.check("in play")?;
        self.inner.game_in_play(base)
    }
}

/// The archive's letter A of the game's day.
struct Published(Vec<u8>);

impl PublishedFixes for Published {
    fn latest(&self, _: &str, _: &str) -> Result<PublishedLetter, FixError> {
        Ok(PublishedLetter::Letter(FixLetter::parse("A").unwrap()))
    }
    fn download(&self, _: &str, _: &str, _: FixLetter) -> Result<Vec<u8>, FixError> {
        Ok(self.0.clone())
    }
}

fn zip_of(files: &[(&str, &str)]) -> Vec<u8> {
    use std::io::Write;
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (file, text) in files {
        zip.start_file(*file, zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(text.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

struct Clock;

impl LaunchClock for Clock {
    fn now(&self) -> String {
        NOW.to_owned()
    }
}

struct NotStarted;

impl LaunchExecutor for NotStarted {
    fn execute(&self, _: &LaunchExecutionPlan) -> Result<LaunchExecutionResult, LaunchError> {
        Err(LaunchError::adapter("nothing is started in a test"))
    }
}

/// How the service of a test differs from the launcher's.
struct With {
    faults: Arc<Faults>,
    starts_at: Option<AddonLayerState>,
    free: Option<u64>,
    full: bool,
    marks: Vec<&'static str>,
    packed: bool,
    saves: Arc<Saves>,
}

impl Default for With {
    fn default() -> Self {
        Self {
            faults: Faults::new(usize::MAX, false),
            starts_at: None,
            free: None,
            full: false,
            marks: Vec::new(),
            packed: false,
            saves: Arc::default(),
        }
    }
}

#[derive(Default)]
struct Places(Mutex<Option<PublishedPlace>>);

impl PublishedPlaces for Places {
    fn place(&self, addon: &str) -> Option<PublishedPlace> {
        self.0
            .lock()
            .unwrap()
            .clone()
            .filter(|place| place.addon == addon)
    }
}

struct Library {
    _directory: TempDir,
    folder: PathBuf,
    root: PathBuf,
    store: Arc<SqliteLibraryStore>,
    catalog: Arc<Catalog>,
    places: Arc<Places>,
}

impl Library {
    fn new() -> Self {
        let directory = tempdir().expect("temporary directory");
        let folder = directory.path().join("library");
        let library = Self {
            root: folder.join(GAME),
            store: Arc::new(migrated_library::open_new(
                &directory.path().join("library.sqlite"),
            )),
            folder,
            _directory: directory,
            catalog: Arc::default(),
            places: Arc::default(),
        };
        library.add(GAME, &BASE, DAY);
        let bytes = BASE.iter().map(|(_, text)| text.len()).sum::<usize>();
        fs::write(
            library.root.join(".dla-installation.json"),
            format!(
                r#"{{"operationId":"install","installationId":"{}","installedFileCount":{},"installedBytes":{bytes}}}"#,
                id(GAME).0,
                BASE.len()
            ),
        )
        .expect("marker");
        library
    }

    fn with_extra() -> Self {
        let library = Self::new();
        library.add(EXTRA, &EXTRA_FILES, DAY);
        library
    }

    /// Unpacks a work's `files` into `<library>/<work>`.
    fn add(&self, work: &str, files: &[(&str, &str)], day: &str) {
        let root = self.folder.join(work);
        write(&root, files);
        self.record(work, &root, files, day, NOW);
    }

    fn record(&self, work: &str, root: &Path, files: &[(&str, &str)], day: &str, at: &str) {
        let root = root.to_str().expect("root").to_owned();
        if self.store.read(&id(work)).expect("read").is_none() {
            self.store
                .create(&Installation {
                    id: id(work),
                    scan_root_id: None,
                    root_path: root.clone(),
                    platform: InstallationPlatform::Windows,
                    status: InstallationStatus::Ready,
                    detection: InstallationDetection {
                        source_scan_session_id: None,
                        catalog_identity: Some(CatalogIdentity {
                            work_code: work.to_owned(),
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
        }
        self.store
            .save_prepared_package(&PreparedPackageInstallation {
                installation_id: id(work),
                destination_root: root,
                content_root: None,
                preferred_action: (work == GAME).then(|| PackageLaunchCandidate {
                    action: LaunchActionKind::LaunchExecutable,
                    relative_path: path("Game/Game.exe"),
                    supported_platforms: vec![InstallationPlatform::Windows],
                    confidence: InferenceConfidence::High,
                    reason_codes: vec!["conventional_game_executable".to_owned()],
                    expected_sha256: None,
                }),
                source_set: PackageSourceSet {
                    kind: PackageSourceSetKind::SingleArchive,
                    volumes: vec![SourceArtifact {
                        scan_entry_id: ScanEntryId("entry".to_owned()),
                        kind: SourceArtifactKind::Archive,
                        relative_path: path("work.zip"),
                        size_bytes: None,
                        sha256: None,
                    }],
                },
                archive_retention: ArchiveRetentionPolicy::Keep,
                sources_deleted: false,
                source_cleanup_error: None,
                installed_file_count: files.len() as u64,
                installed_bytes: files.iter().map(|(_, text)| text.len() as u64).sum(),
                prepared_at: at.to_owned(),
                version: Some(GameVersion {
                    day: day.to_owned(),
                    version: None,
                }),
                inner_unpack: None,
            })
            .expect("prepared package");
    }

    fn service_with(&self, with: With) -> AddonLayerService {
        let addons = AddonService::new(
            Arc::new(Relations),
            self.catalog.clone(),
            self.store.clone(),
            self.store.clone(),
        )
        .with_place_tools(AddonPlaceTools {
            folders: Arc::new(DesktopAddonFolders::new()),
            launcher_changes: self.store.clone(),
            packed_games: Arc::new(Packed(with.packed)),
        })
        .with_published_places(self.places.clone());
        AddonLayerService::new(AddonLayerParts {
            addons: Arc::new(addons),
            installations: self.store.clone(),
            preparations: self.store.clone(),
            store: Arc::new(FaultyStore {
                inner: self.store.clone(),
                faults: with.faults.clone(),
                starts_at: with.starts_at,
            }),
            fixes: self.store.clone(),
            files: Arc::new(FaultyFiles {
                inner: DesktopAddonFiles::new(),
                faults: with.faults,
                free: with.free,
                full: with.full,
            }),
            marks: Arc::new(Marks(with.marks)),
            catalog: self.catalog.clone(),
        })
        .with_saves(with.saves)
    }

    fn service(&self) -> AddonLayerService {
        self.service_with(With::default())
    }

    fn install_by(
        &self,
        service: &AddonLayerService,
        work: &str,
        operation: &str,
    ) -> Result<(), AddonLayerError> {
        service
            .install(&id(work), false, operation, NOW, &|_, _, _| {})
            .result
    }

    fn install(&self, work: &str, operation: &str) -> Result<(), AddonLayerError> {
        self.install_by(&self.service(), work, operation)
    }

    fn remove(&self, operation: &str) -> Result<Undone, AddonLayerError> {
        self.service().remove(operation, NOW, &|_, _, _| {}).result
    }

    fn fixes(&self, files: &[(&str, &str)]) -> GameFixService {
        GameFixService::new(
            self.store.clone(),
            self.store.clone(),
            self.store.clone(),
            Arc::new(DesktopFixFiles::new()),
            Arc::new(Marks(Vec::new())),
        )
        .with_published(Arc::new(Published(zip_of(files))))
        .with_launcher_changes(self.store.clone())
        .with_addons(self.store.clone())
    }

    fn fix(&self, files: &[(&str, &str)]) -> Result<(), FixError> {
        self.fixes(files)
            .apply(&id(GAME), FixLetter::parse("A").unwrap(), FIX, NOW, &|_| {})
            .result
    }

    fn undo_fix(&self) {
        let _ = self
            .fixes(&[])
            .undo(&id(GAME), NOW, &|_| {})
            .result
            .unwrap();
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
        .with_launcher_changes(self.store.clone())
        .with_file_names(
            Arc::new(DesktopInstalledFileNames::new()),
            self.store.clone(),
        )
        .with_fixes(Arc::new(LayerAsides::new(
            self.store.clone(),
            Arc::new(DesktopAddonFiles::new()),
        )))
        .with_fixes(Arc::new(FixAsides::new(
            self.store.clone(),
            Arc::new(DesktopFixFiles::new()),
        )))
    }

    fn game(&self) -> Tree {
        tree(&self.root)
    }

    fn state(&self, operation: &str) -> Option<AddonLayerState> {
        self.store
            .read_layer(operation)
            .expect("record")
            .map(|layer| layer.state)
    }

    fn asides(&self) -> usize {
        fs::read_dir(&self.folder)
            .expect("folder")
            .filter(|entry| {
                entry
                    .as_ref()
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".dla-addon-")
            })
            .count()
    }

    /// What the add-on's card says, which the Library's lists say too.
    fn card(&self) -> AddonGameState {
        let service = self.service();
        let card = service.read(&id(EXTRA)).expect("card");
        let listed = service
            .read_library()
            .expect("lists")
            .into_iter()
            .find(|addon| addon.installation_id == id(EXTRA))
            .map(|addon| (addon.state, addon.older, Some(addon.base_installation_id)));
        let recorded = matches!(
            card.state,
            AddonGameState::InGame | AddonGameState::Unfinished
        );
        assert_eq!(
            listed,
            recorded.then_some((card.state, card.older, card.base_installation_id))
        );
        card.state
    }

    fn game_card(&self) -> Vec<(String, GameAddonState, bool)> {
        self.service()
            .read_game(&id(GAME))
            .expect("card")
            .into_iter()
            .map(|addon| {
                (
                    addon.work.code,
                    addon.state,
                    addon.addon_installation_id.is_some(),
                )
            })
            .collect()
    }

    /// Whether the game's card offers to put each add-on it lacks in.
    fn offered(&self) -> Vec<bool> {
        let addons = self.service().read_game(&id(GAME)).expect("card");
        addons.iter().map(|addon| addon.ready).collect()
    }

    /// Plays from the folder of a newer version, as an update leaves it.
    fn update(&self, files: &[(&str, &str)]) -> String {
        let old = self.root.to_str().unwrap().to_owned();
        let new = self.folder.join("newer");
        write(&new, files);
        self.record(GAME, &new, files, LATER, AFTER);
        self.service().replaced(&id(GAME), &old).expect("replaced");
        old
    }
}

#[test]
fn an_add_on_goes_in_and_comes_out_with_every_byte_as_it_was() {
    let library = Library::with_extra();
    let before = library.game();
    let addon = tree(&library.folder.join(EXTRA));
    let view = library.service().read(&id(EXTRA)).unwrap();
    assert_eq!(
        (view.state, view.adds, view.replaces),
        (AddonGameState::Ready, 2, 2)
    );
    assert_eq!(view.base_installation_id, Some(id(GAME)));

    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.game(), with_extra(&before));
    assert_eq!(library.card(), AddonGameState::InGame);
    assert_eq!(
        library.game_card(),
        [(EXTRA.to_owned(), GameAddonState::InGame, true)]
    );
    assert!(matches!(
        library.install(EXTRA, SECOND),
        Err(AddonLayerError::AlreadyIn)
    ));

    assert_eq!(library.remove(FIRST).unwrap(), Undone::default());
    assert_eq!(library.game(), before);
    assert_eq!(tree(&library.folder.join(EXTRA)), addon);
    assert_eq!(library.card(), AddonGameState::Ready);
    assert_eq!((library.asides(), library.state(FIRST)), (0, None));
}

#[test]
fn progress_counts_the_bytes_written() {
    let library = Library::with_extra();
    let seen = Mutex::new((0, 0));
    library
        .service()
        .install(&id(EXTRA), false, FIRST, NOW, &|_, copied, total| {
            *seen.lock().unwrap() = (copied, total);
        })
        .result
        .unwrap();
    let written = "plugins with the extrapicture bpicture c".len() as u64;
    assert_eq!(*seen.lock().unwrap(), (written, written));
}

/// Runs `step` once for each call it makes, with that call failing: alone,
/// then with every call after it, as a kill or a power cut would.
fn at_every_step(
    prepare: impl Fn() -> Library,
    step: impl Fn(&Library, &AddonLayerService) -> bool,
    check: impl Fn(&Library, bool),
) {
    for crash in [false, true] {
        for at in 0.. {
            let library = prepare();
            let faults = Faults::new(at, crash);
            let done = step(
                &library,
                &library.service_with(With {
                    faults: faults.clone(),
                    ..With::default()
                }),
            );
            if !faults.hit() {
                assert!(done && at > 12, "{at} calls were made");
                break;
            }
            let recovery = library.service().recover().expect("recovery");
            assert!(recovery.unfinished.is_empty(), "{recovery:?} after {at}");
            check(&library, done);
        }
    }
}

#[test]
fn an_install_cut_at_any_step_leaves_the_game_unchanged() {
    let before = Library::with_extra().game();
    at_every_step(
        Library::with_extra,
        |library, service| library.install_by(service, EXTRA, FIRST).is_ok(),
        |library, done| {
            if done {
                assert_eq!(library.game(), with_extra(&before));
                assert_eq!(library.asides(), 1);
            } else {
                assert_eq!(library.game(), before);
                assert_eq!((library.asides(), library.state(FIRST)), (0, None));
                library.install(EXTRA, FIRST).expect("a second try");
            }
        },
    );
}

#[test]
fn a_removal_cut_at_any_step_ends_with_all_of_it_or_none() {
    let before = Library::with_extra().game();
    at_every_step(
        || {
            let library = Library::with_extra();
            library.install(EXTRA, FIRST).unwrap();
            library
        },
        |_, service| service.remove(FIRST, NOW, &|_, _, _| {}).result.is_ok(),
        |library, _| {
            if library.state(FIRST).is_some() {
                assert_eq!(library.game(), with_extra(&before));
                library.remove(FIRST).expect("a second try");
            }
            assert_eq!(library.game(), before);
            assert_eq!(library.asides(), 0);
        },
    );
}

#[test]
fn a_file_two_add_ons_share_passes_on_at_any_step() {
    let start = || {
        let library = Library::with_extra();
        library.add(
            OTHER,
            &[
                ("www/js/plugins.js", "plugins with the extra"),
                ("www/img/b.png", "picture b"),
                ("www/img/new/d.png", "picture d"),
            ],
            DAY,
        );
        library
    };
    let before = start().game();
    let only_other = with(
        &before,
        &[
            ("Game/www/js/plugins.js", "plugins with the extra"),
            ("Game/www/img/b.png", "picture b"),
            ("Game/www/img/new/d.png", "picture d"),
        ],
    );
    at_every_step(
        || {
            let library = start();
            library.install(EXTRA, FIRST).unwrap();
            library.install(OTHER, SECOND).unwrap();
            library
        },
        |_, service| service.remove(FIRST, NOW, &|_, _, _| {}).result.is_ok(),
        |library, _| {
            if library.state(FIRST).is_some() {
                library.remove(FIRST).expect("a second try");
            }
            assert_eq!(library.game(), only_other);
            library.remove(SECOND).unwrap();
            assert_eq!(library.game(), before);
            assert_eq!(library.asides(), 0);
        },
    );
    // The other order: the second goes first and takes only what it brought.
    let library = start();
    library.install(EXTRA, FIRST).unwrap();
    library.install(OTHER, SECOND).unwrap();
    library.remove(SECOND).unwrap();
    assert_eq!(library.game(), with_extra(&before));
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn an_add_on_with_another_file_at_the_same_place_is_refused_by_name() {
    let library = Library::with_extra();
    library.add(OTHER, &[("www/js/plugins.js", "other plugins")], DAY);
    library.install(EXTRA, FIRST).unwrap();
    let game = library.game();
    let error = library.install(OTHER, SECOND).unwrap_err();
    assert_eq!((error.code(), error.other_work()), ("clash", Some(EXTRA)));
    assert_eq!((library.game(), library.asides()), (game, 1));
    // Not even the game's own file, once an add-on in it relies on it.
    let library = Library::with_extra();
    library.add(OTHER, &[("www/img/a.png", "another a")], DAY);
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.install(OTHER, SECOND).unwrap_err().code(), "clash");
}

#[test]
fn an_add_on_waits_for_a_newer_one_that_wrote_its_file() {
    let library = Library::with_extra();
    library.add(OTHER, &[("www/img/b.png", "picture b")], DAY);
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    // The player deleted the first one's file, so the second writes it.
    fs::remove_file(library.root.join("Game/www/img/b.png")).unwrap();
    assert_eq!(library.install(OTHER, SECOND).unwrap_err().code(), "clash");
    fs::write(library.root.join("Game/www/img/b.png"), "picture b").unwrap();
    library.install(OTHER, SECOND).unwrap();
    library.remove(SECOND).unwrap();
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn a_fix_before_an_add_on_keeps_its_files() {
    let library = Library::with_extra();
    let before = library.game();
    library
        .fix(&[("www/js/plugins.js", "plugins fixed")])
        .unwrap();
    assert_eq!(
        library.install(EXTRA, FIRST).unwrap_err().code(),
        "fix_first"
    );
    library.undo_fix();
    assert_eq!(library.game(), before);

    // One that shares no file is no matter, in any order of removal, also
    // for a folder both made.
    for fix_first in [true, false] {
        let library = Library::with_extra();
        library
            .fix(&[
                ("Game.exe", "program fixed"),
                ("www/img/new/fixed.png", "added by the fix"),
            ])
            .unwrap();
        library.install(EXTRA, FIRST).unwrap();
        assert_eq!(
            library.game(),
            with(
                &with_extra(&before),
                &[
                    ("Game/Game.exe", "program fixed"),
                    ("Game/www/img/new/fixed.png", "added by the fix"),
                ]
            )
        );
        if fix_first {
            library.undo_fix();
            library.remove(FIRST).unwrap();
        } else {
            library.remove(FIRST).unwrap();
            library.undo_fix();
        }
        assert_eq!(library.game(), before);
    }
}

#[test]
fn a_fix_over_an_add_on_goes_first() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    library
        .fix(&[
            ("www/js/plugins.js", "plugins fixed"),
            ("www/img/new/fixed.png", "added by the fix"),
        ])
        .unwrap();
    assert_eq!(library.remove(FIRST).unwrap_err().code(), "fix_first");
    let report = library
        .maintenance()
        .verify(&id(GAME), NOW.to_owned())
        .unwrap();
    assert_eq!(report.state, InstallationHealthState::Healthy);
    library.undo_fix();
    assert_eq!(library.game(), with_extra(&before));
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn a_fix_waits_for_an_add_on_that_was_cut_short_and_so_does_play() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library
        .store
        .set_layer_state(FIRST, AddonLayerState::Undoing)
        .unwrap();
    assert!(matches!(
        library.fix(&[("Game.exe", "program fixed")]),
        Err(FixError::Unfinished(_))
    ));
    assert_eq!(
        library.store.fix_at_start(&id(GAME)).unwrap(),
        FixAtStart::AddonChanging
    );
    assert!(matches!(
        library.store.fix_changing(&id(GAME)),
        Err(MediaError::AddonChanging)
    ));
    let launched = LaunchService::new(
        library.store.clone(),
        library.store.clone(),
        Arc::new(NotStarted),
        library.store.clone(),
        Arc::new(Clock),
    )
    .with_fixes(library.store.clone())
    .launch(LaunchInstallationRequest {
        installation_id: id(GAME),
        activity_id: LaunchActivityId("launch".to_owned()),
        attempted_at: NOW.to_owned(),
        program: None,
    });
    assert!(matches!(launched, Err(LaunchError::AddonChanging)));
    for work in [GAME, EXTRA] {
        assert!(matches!(
            library.maintenance().uninstall(&id(work)),
            Err(LibraryMaintenanceError::InstallationInUse)
        ));
    }
    assert_eq!(library.card(), AddonGameState::Unfinished);
    library.remove(FIRST).unwrap();
}

#[test]
fn a_game_that_runs_or_starts_meanwhile_is_left_alone() {
    let library = Library::with_extra();
    let before = library.game();
    library
        .store
        .begin_launch_activity(&running(LaunchActivityStatus::Starting))
        .unwrap();
    assert_eq!(library.install(EXTRA, FIRST).unwrap_err().code(), "in_use");

    let library = Library::with_extra();
    let racing = |state| {
        library.service_with(With {
            starts_at: Some(state),
            ..With::default()
        })
    };
    let error = library.install_by(&racing(AddonLayerState::Applying), EXTRA, FIRST);
    assert_eq!(error.unwrap_err().code(), "in_use");
    assert_eq!(library.game(), before);
    assert_eq!((library.asides(), library.state(FIRST)), (0, None));

    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let service = library.service_with(With {
        starts_at: Some(AddonLayerState::Undoing),
        ..With::default()
    });
    let removed = service.remove(FIRST, NOW, &|_, _, _| {}).result;
    assert_eq!(removed.unwrap_err().code(), "in_use");
    assert_eq!(library.state(FIRST), Some(AddonLayerState::Applied));
    assert_eq!(library.game(), with_extra(&before));
}

#[test]
fn too_little_space_is_told_before_and_a_disk_that_fills_leaves_nothing() {
    let library = Library::with_extra();
    let before = library.game();
    for with in [
        With {
            free: Some(10),
            ..With::default()
        },
        With {
            full: true,
            ..With::default()
        },
    ] {
        let service = library.service_with(with);
        let error = library.install_by(&service, EXTRA, FIRST).unwrap_err();
        assert_eq!(error.code(), "no_space");
        assert_eq!((library.game(), library.asides()), (before.clone(), 0));
    }
}

#[test]
fn the_version_is_sure_or_the_player_is_asked() {
    let fit = |library: &Library| library.accepted(FIRST);
    // Out on one day.
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(fit(&library), Some(LayerFit::SameDay));

    // It replaces nothing.
    let library = Library::new();
    library.add(EXTRA, &[("www/img/b.png", "picture b")], LATER);
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(fit(&library), Some(LayerFit::ReplacesNothing));

    // Every version the catalog lists has the very file it replaces.
    let library = Library::new();
    library.add(EXTRA, &EXTRA_FILES, LATER);
    let mut newer = BASE;
    newer[0].1 = "a newer program";
    library.catalog.list(&[&BASE, &newer]);
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(fit(&library), Some(LayerFit::SameInEveryVersion));

    // One version has another, so it cannot tell: nothing happens until
    // the player says so.
    let library = Library::new();
    library.add(EXTRA, &EXTRA_FILES, LATER);
    let before = library.game();
    newer[2].1 = "newer plugins";
    library.catalog.list(&[&BASE, &newer]);
    let error = library.install(EXTRA, FIRST).unwrap_err();
    assert_eq!(error.code(), "other_version");
    assert_eq!((library.game(), library.asides()), (before.clone(), 0));
    assert_eq!(library.card(), AddonGameState::Ready);
    library
        .service()
        .install(&id(EXTRA), true, FIRST, NOW, &|_, _, _| {})
        .result
        .unwrap();
    assert_eq!(fit(&library), Some(LayerFit::Player));
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn saves_are_backed_up_and_never_written() {
    let library = Library::with_extra();
    let saves = Arc::new(Saves::default());
    let service = library.service_with(With {
        saves: saves.clone(),
        ..With::default()
    });
    library.install_by(&service, EXTRA, FIRST).unwrap();
    let _ = service.remove(FIRST, NOW, &|_, _, _| {}).result.unwrap();
    assert_eq!(*saves.asked.lock().unwrap(), [id(GAME), id(GAME)]);

    let before = library.game();
    let service = library.service_with(With {
        saves: Arc::new(Saves {
            fails: true,
            ..Saves::default()
        }),
        ..With::default()
    });
    let error = library.install_by(&service, EXTRA, FIRST).unwrap_err();
    assert_eq!(error.code(), "failed");
    assert_eq!((library.game(), library.asides()), (before, 0));

    let library = Library::new();
    library.add(
        EXTRA,
        &[
            ("www/img/b.png", "picture b"),
            ("www/save/file1.rpgsave", "a save of the maker"),
        ],
        DAY,
    );
    let before = library.game();
    assert_eq!(library.card(), AddonGameState::ByHand);
    assert_eq!(
        library.install(EXTRA, FIRST).unwrap_err().code(),
        "no_place"
    );
    assert_eq!(library.game(), before);
}

#[test]
fn an_add_on_never_changes_the_engine_a_program_or_a_marked_game() {
    let not_put_in = |files: &[(&str, &str)], with: With| {
        let library = Library::new();
        library.add(EXTRA, files, DAY);
        let before = library.game();
        let service = library.service_with(with);
        let state = service.read(&id(EXTRA)).unwrap().state;
        let error = library.install_by(&service, EXTRA, FIRST).unwrap_err();
        assert!(["no_place", "failed"].contains(&error.code()), "{error}");
        assert_eq!((library.game(), library.asides()), (before, 0));
        state
    };
    let picture = ("www/img/b.png", "picture b");
    let by_hand = AddonGameState::ByHand;
    for files in [
        [picture, ("engine.dll", "another engine")],
        [picture, ("www/new.dll", "a library")],
        [picture, ("Setup.exe", "a program")],
    ] {
        assert_eq!(not_put_in(&files, With::default()), by_hand);
    }
    // Code by another name shows only when the files are read.
    not_put_in(
        &[picture, ("www/img/c.png", "\u{7f}ELF not a picture")],
        With::default(),
    );
    let marked = |marks| With {
        marks,
        ..With::default()
    };
    assert_eq!(
        not_put_in(&[picture], marked(vec!["Game/Game.exe"])),
        by_hand
    );
    not_put_in(&EXTRA_FILES, marked(vec!["Game/www/js/plugins.js"]));
    let packed = With {
        packed: true,
        ..With::default()
    };
    assert_eq!(not_put_in(&[picture], packed), by_hand);

    // The very library the game has is no change.
    let library = Library::new();
    library.add(EXTRA, &[picture, ("engine.dll", "engine")], DAY);
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn an_add_on_copied_by_hand_is_known_and_not_put_in_again() {
    let library = Library::with_extra();
    let game = library.root.join("Game");
    write(
        &game,
        &[
            ("www/js/plugins.js", "plugins with the extra"),
            ("www/img/b.png", "picture b"),
            ("www/img/new/deep/c.png", "picture c"),
        ],
    );
    assert_eq!(library.card(), AddonGameState::AlreadyIn);
    let error = library.install(EXTRA, FIRST).unwrap_err();
    assert_eq!(error.code(), "already_in");
    assert_eq!(library.state(FIRST), None);
}

#[test]
fn files_changed_since_are_set_back_or_left_and_lost_originals_stop_the_removal() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    let game = library.root.join("Game");
    fs::write(game.join("www/js/plugins.js"), "changed since").unwrap();
    fs::write(game.join("www/img/b.png"), "changed since").unwrap();
    assert_eq!(
        library.remove(FIRST).unwrap(),
        Undone {
            set_back: 1,
            left: 1
        }
    );
    assert_eq!(
        library.game(),
        with(&before, &[("Game/www/img/b.png", "changed since")])
    );

    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let installed = library.game();
    fs::remove_dir_all(library.folder.join(format!(".dla-addon-{FIRST}"))).unwrap();
    assert_eq!(
        library.remove(FIRST).unwrap_err().code(),
        "originals_missing"
    );
    assert_eq!(library.game(), installed);
}

#[test]
fn an_update_or_a_repair_leaves_the_add_on_out_and_it_can_go_in_again() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let with_addon = library.game();
    let mut newer = BASE;
    newer[0].1 = "a newer program";
    let old = library.update(&newer);
    assert_eq!(tree(Path::new(&old)), with_addon);
    assert_eq!(library.asides(), 0);
    assert_eq!(library.card(), AddonGameState::Ready);
    let missing = [(EXTRA.to_owned(), GameAddonState::NotInThisVersion, true)];
    assert_eq!(library.game_card(), missing);
    library.service().recover().unwrap();
    assert_eq!(library.game_card(), missing);

    let fresh = tree(&library.folder.join("newer"));
    let ended = library
        .service()
        .install(&id(EXTRA), true, SECOND, AFTER, &|_, _, _| {});
    ended.result.unwrap();
    assert_eq!(
        library.game_card(),
        [(EXTRA.to_owned(), GameAddonState::InGame, true)]
    );
    library.remove(SECOND).unwrap();
    assert_eq!(tree(&library.folder.join("newer")), fresh);
    assert!(library.game_card().is_empty());

    // Repair: the folder is rebuilt from the package, and only then told.
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library.rebuild(&BASE);
    LayerAsides::new(library.store.clone(), Arc::new(DesktopAddonFiles::new()))
        .repaired(&id(GAME), library.root.to_str().unwrap())
        .unwrap();
    assert_eq!(library.game_card(), missing);
    assert_eq!(library.asides(), 0);

    // The launcher stopped between the two: the next start tells.
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library.rebuild(&BASE);
    assert_eq!(library.service().recover().unwrap().dropped, 1);
    assert_eq!(library.game_card(), missing);
    assert_eq!(library.asides(), 0);
}

#[test]
fn an_update_finishes_what_was_cut_short_in_the_old_folder() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    library
        .store
        .set_layer_state(FIRST, AddonLayerState::Undoing)
        .unwrap();
    let old = library.update(&BASE);
    assert_eq!(tree(Path::new(&old)), before);
    assert!(library.game_card().is_empty());
}

#[test]
fn verify_expects_the_add_ons_files() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let verify = || {
        let report = library
            .maintenance()
            .verify(&id(GAME), NOW.to_owned())
            .unwrap();
        (report.state, report.expected_files, report.present_files)
    };
    assert_eq!(verify(), (InstallationHealthState::Healthy, 8, 8));
    fs::write(
        library.root.join("Game/www/js/plugins.js"),
        "changed since to something longer",
    )
    .unwrap();
    assert_eq!(verify().0, InstallationHealthState::ModifiedFiles);
    library.remove(FIRST).unwrap();
    assert_eq!(verify(), (InstallationHealthState::Healthy, 6, 6));
}

#[test]
fn a_game_moved_with_its_add_on_can_still_give_it_back() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    let moved = library.folder.join("elsewhere").join(GAME);
    fs::create_dir_all(moved.parent().unwrap()).unwrap();
    fs::rename(&library.root, &moved).unwrap();
    library
        .maintenance()
        .relocate(
            &id(GAME),
            moved.to_str().unwrap().to_owned(),
            NOW.to_owned(),
        )
        .unwrap();
    assert_eq!(library.asides(), 0);
    library.remove(FIRST).unwrap();
    assert_eq!(tree(&moved), before);
}

#[test]
fn uninstalling_the_game_takes_the_record_and_leaves_the_add_on() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library.maintenance().uninstall(&id(GAME)).unwrap();
    assert_eq!((library.asides(), library.state(FIRST)), (0, None));
    assert!(!library.root.exists() && library.folder.join(EXTRA).exists());
    assert_eq!(library.card(), AddonGameState::ByHand);
}

#[test]
fn an_add_on_gone_from_the_library_can_still_be_taken_out() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(
        library.service().games_with(&id(EXTRA)).unwrap(),
        [(FIRST.to_owned(), id(GAME))]
    );
    library
        .maintenance()
        .remove_from_library(&id(EXTRA))
        .unwrap();
    assert_eq!(library.game(), with_extra(&before));
    assert_eq!(
        library.game_card(),
        [(EXTRA.to_owned(), GameAddonState::InGame, false)]
    );
    // Added again, its card knows it is in the game.
    library.add(EXTRA, &EXTRA_FILES, DAY);
    assert_eq!(library.card(), AddonGameState::InGame);
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn file_names_fixed_in_the_game_and_the_add_on_are_followed() {
    // A Japanese name an older install read wrongly, and as it should be.
    let (wrong, right) = ("ëµ.png", "画.png");
    let library = Library::new();
    let game_file = format!("www/img/{wrong}");
    library.add(EXTRA, &[(&game_file, "picture")], DAY);
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    for work in [GAME, EXTRA] {
        library
            .maintenance()
            .fix_file_names(&id(work), NOW.to_owned())
            .unwrap();
    }
    let layer = library.store.read_layer(FIRST).unwrap().unwrap();
    let file = &layer.files[0];
    assert_eq!(file.path.as_str(), format!("Game/www/img/{right}"));
    assert_eq!(
        file.from.as_ref().unwrap().as_str(),
        format!("www/img/{right}")
    );
    assert_eq!(
        library.game(),
        with(&before, &[(&format!("Game/www/img/{right}"), "picture")])
    );
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

/// Changes the plugin list as a translation does, and says what it did.
struct Around {
    list: PathBuf,
    calls: Mutex<Vec<&'static str>>,
    fails_to_go_back: bool,
}

impl LauncherChangesAroundFix for Around {
    fn take_out(&self, _: &InstallationId, _: &str) -> Result<TakenOut, NotTakenOut> {
        self.calls.lock().unwrap().push("out");
        let text = fs::read_to_string(&self.list).unwrap();
        fs::write(&self.list, text.trim_end_matches(" translated")).unwrap();
        Ok(TakenOut {
            cheats: Some(Vec::new()),
            translation: None,
        })
    }

    fn put_back(&self, _: &InstallationId, _: &TakenOut, _: &str) -> Vec<NotPutBack> {
        self.calls.lock().unwrap().push("back");
        if self.fails_to_go_back {
            return vec![NotPutBack {
                change: LauncherChange::Cheats,
                error: "on purpose".to_owned(),
            }];
        }
        let text = fs::read_to_string(&self.list).unwrap();
        fs::write(&self.list, format!("{text} translated")).unwrap();
        Vec::new()
    }
}

#[test]
fn the_launchers_own_changes_go_out_and_back_also_when_it_fails() {
    let library = Library::with_extra();
    let list = library.root.join("Game/www/js/plugins.js");
    let around = Arc::new(Around {
        list: list.clone(),
        calls: Mutex::default(),
        fails_to_go_back: false,
    });
    let service = library.service().with_changes_around(around.clone());
    library.install_by(&service, EXTRA, FIRST).unwrap();
    let read = || fs::read_to_string(&list).unwrap();
    assert_eq!(read(), "plugins with the extra translated");
    let _ = service.remove(FIRST, NOW, &|_, _, _| {}).result.unwrap();
    assert_eq!(read(), "plugins translated");
    let failing = library
        .service_with(With {
            full: true,
            ..With::default()
        })
        .with_changes_around(around.clone());
    assert!(library.install_by(&failing, EXTRA, FIRST).is_err());
    assert_eq!(read(), "plugins translated");
    assert_eq!(
        *around.calls.lock().unwrap(),
        ["out", "back", "out", "back", "out", "back"]
    );

    let service = library.service().with_changes_around(Arc::new(Around {
        list,
        calls: Mutex::default(),
        fails_to_go_back: true,
    }));
    let end = service.install(&id(EXTRA), false, FIRST, NOW, &|_, _, _| {});
    end.result.unwrap();
    assert_eq!(end.turned_off[0].change, LauncherChange::Cheats);
}

/// The version after `BASE`: another program and one more file, everything
/// an add-on meets as it was.
const NEWER: [(&str, &str); 7] = [
    ("Game/Game.exe", "a newer program"),
    ("Game/engine.dll", "engine"),
    ("Game/www/js/plugins.js", "plugins"),
    ("Game/www/img/a.png", "picture a"),
    ("Game/www/img/later.png", "a new picture"),
    ("Game/www/save/file1.rpgsave", "the player's save"),
    ("Game/readme.txt", "read me"),
];
const THIRD: &str = "00000000-0000-4000-8000-0000000000a3";
const FOURTH: &str = "00000000-0000-4000-8000-0000000000a4";
const LAST: &str = "2026-12-22T00:00:00Z";

/// How each of the remembered add-ons ended: its work, and why it is out.
type Ended = Vec<(String, Option<&'static str>)>;

impl Library {
    fn put_back_by(&self, service: &AddonLayerService, remembered: &[AddonLayer]) -> Option<Ended> {
        let ids = Mutex::new(vec![FOURTH, THIRD]);
        let end = service.put_back(&id(GAME), remembered, LAST, &|| {
            ids.lock().unwrap().pop().unwrap().to_owned()
        });
        assert!(end.turned_off.is_empty());
        Some(
            end.result
                .ok()?
                .into_iter()
                .map(|one| (one.work, one.result.err().map(|error| error.code())))
                .collect(),
        )
    }

    /// Updates the game as the update job does, up to the put-back.
    fn updated(&self, files: &[(&str, &str)]) -> Vec<AddonLayer> {
        let remembered = self.service().remember(&id(GAME)).unwrap();
        self.update(files);
        remembered
    }

    fn update_with_add_ons(&self, files: &[(&str, &str)]) -> Ended {
        let remembered = self.updated(files);
        self.put_back_by(&self.service(), &remembered).unwrap()
    }

    /// Unpacks the game again over its folder, as a repair does.
    fn rebuild(&self, files: &[(&str, &str)]) {
        let marker = fs::read(self.root.join(".dla-installation.json")).unwrap();
        fs::remove_dir_all(&self.root).unwrap();
        write(&self.root, files);
        fs::write(self.root.join(".dla-installation.json"), marker).unwrap();
        self.record(GAME, &self.root, files, DAY, AFTER);
    }

    /// Rebuilds the game's folder from `files`, up to the put-back.
    fn repaired(&self, files: &[(&str, &str)]) -> Vec<AddonLayer> {
        let remembered = self.service().remember(&id(GAME)).unwrap();
        self.rebuild(files);
        LayerAsides::new(self.store.clone(), Arc::new(DesktopAddonFiles::new()))
            .repaired(&id(GAME), self.root.to_str().unwrap())
            .unwrap();
        remembered
    }

    fn newer(&self) -> Tree {
        tree(&self.folder.join("newer"))
    }

    /// Unpacks a newer version of the add-on over the one before.
    fn unpack_again(&self, files: &[(&str, &str)]) {
        let root = self.folder.join(EXTRA);
        fs::remove_dir_all(&root).unwrap();
        write(&root, files);
        self.record(EXTRA, &root, files, LATER, AFTER);
    }

    fn renew_by(&self, service: &AddonLayerService) -> Result<Renewed, AddonLayerError> {
        assert_eq!(service.games_with_older(&id(EXTRA)).unwrap(), [first()]);
        let listed = service.read_library().unwrap();
        assert!(listed.iter().any(|addon| addon.older));
        assert_eq!(self.card(), AddonGameState::InGame);
        service.renew(FIRST, LAST, &|| SECOND.to_owned()).result
    }
}

fn back(works: &[&str]) -> Ended {
    works
        .iter()
        .map(|work| ((*work).to_owned(), None))
        .collect()
}

fn missing() -> Vec<(String, GameAddonState, bool)> {
    vec![(EXTRA.to_owned(), GameAddonState::NotInThisVersion, true)]
}

fn in_game() -> Vec<(String, GameAddonState, bool)> {
    vec![(EXTRA.to_owned(), GameAddonState::InGame, true)]
}

#[test]
fn an_update_that_leaves_what_the_add_on_meets_puts_it_back() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.update_with_add_ons(&NEWER), back(&[EXTRA]));
    let fresh = {
        let plain = Library::new();
        plain.update(&NEWER);
        plain.newer()
    };
    assert_eq!(library.newer(), with_extra(&fresh));
    // The row of the version before is gone, now and at the next start.
    assert_eq!(
        (library.game_card(), library.state(FIRST)),
        (in_game(), None)
    );
    library.service().recover().unwrap();
    assert_eq!((library.game_card(), library.asides()), (in_game(), 1));
    library.remove(THIRD).unwrap();
    assert_eq!(library.newer(), fresh);
    assert!(library.game_card().is_empty());
}

#[test]
fn an_update_that_changes_anything_the_add_on_meets_leaves_it_out() {
    let changed = |at: usize, text: &'static str| {
        let mut files = NEWER.to_vec();
        files[at].1 = text;
        files
    };
    let and = |file: (&'static str, &'static str)| {
        let mut files = NEWER.to_vec();
        files.push(file);
        files
    };
    let without = |at: usize| {
        let mut files = NEWER.to_vec();
        files.remove(at);
        files
    };
    let moved = NEWER
        .iter()
        .map(|(file, text)| (file.replace("www/", "data/"), *text))
        .collect::<Vec<_>>();
    let moved = moved
        .iter()
        .map(|(file, text)| (file.as_str(), *text))
        .collect::<Vec<_>>();
    let cases = [
        (
            "a file it replaces",
            changed(2, "newer plugins"),
            "other_version",
        ),
        (
            "a file it had in common",
            changed(3, "newer picture a"),
            "other_version",
        ),
        ("a file it replaces is gone", without(2), "other_version"),
        (
            "a file it had in common is gone",
            without(3),
            "other_version",
        ),
        (
            "a file it adds comes with the game",
            and(("Game/www/img/b.png", "the game's own")),
            "other_version",
        ),
        (
            "the same with the add-on's content",
            and(("Game/www/img/b.png", "picture b")),
            "other_version",
        ),
        ("the folders are others", moved, "no_place"),
    ];
    for (what, files, reason) in cases {
        let library = Library::with_extra();
        // The player's word was for the version before.
        library
            .service()
            .install(&id(EXTRA), true, FIRST, NOW, &|_, _, _| {})
            .result
            .unwrap();
        assert_eq!(
            library.update_with_add_ons(&files),
            [(EXTRA.to_owned(), Some(reason))],
            "{what}"
        );
        assert_eq!(library.newer(), with(&Tree::new(), &files), "{what}");
        assert_eq!(
            (library.game_card(), library.asides()),
            (missing(), 0),
            "{what}"
        );
        let has_place = reason != "no_place";
        assert_eq!(library.offered(), [has_place], "{what}");
        assert_eq!(library.card() == AddonGameState::Ready, has_place, "{what}");
    }
}

#[test]
fn a_game_that_has_every_file_of_a_left_out_add_on_does_not_ask_for_it() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.offered(), [false]);
    library.update(&NEWER);
    assert_eq!(library.offered(), [true]);
    // The player copies the files in.
    let copied = EXTRA_FILES.map(|(file, text)| (file.trim_start_matches("Extra/"), text));
    write(&library.folder.join("newer/Game"), &copied);
    assert_eq!(library.card(), AddonGameState::AlreadyIn);
    assert!(library.game_card().is_empty());
}

#[test]
fn an_add_on_changed_since_does_not_go_back_over_a_file_it_only_had_in_common() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let mut files = EXTRA_FILES;
    files[1].1 = "another picture a";
    library.unpack_again(&files);
    assert_eq!(
        library.update_with_add_ons(&NEWER),
        [(EXTRA.to_owned(), Some("other_version"))]
    );
    assert_eq!(library.newer(), with(&Tree::new(), &NEWER));
}

#[test]
fn an_update_that_brings_the_add_on_itself_offers_nothing() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let mut files = NEWER.to_vec();
    files[2].1 = "plugins with the extra";
    files.push(("Game/www/img/b.png", "picture b"));
    files.push(("Game/www/img/new/deep/c.png", "picture c"));
    assert_eq!(
        library.update_with_add_ons(&files),
        [(EXTRA.to_owned(), Some("already_in"))]
    );
    assert!(library.game_card().is_empty());
    assert_eq!(library.card(), AddonGameState::AlreadyIn);
}

#[test]
fn an_add_on_stays_out_beside_a_fix_or_an_add_on_that_took_its_place() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let remembered = library.updated(&NEWER);
    library
        .fix(&[
            ("Game/www/img/later.png", "the fix's new picture"),
            ("Game/www/img/b.png", "the fix's picture"),
        ])
        .unwrap();
    let fixed = library.newer();
    let ended = library.put_back_by(&library.service(), &remembered);
    assert_eq!(ended.unwrap(), [(EXTRA.to_owned(), Some("other_version"))]);
    assert_eq!((library.newer(), library.game_card()), (fixed, missing()));

    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library.add(OTHER, &[("www/img/b.png", "another picture")], DAY);
    let remembered = library.updated(&NEWER);
    library.install(OTHER, SECOND).unwrap();
    let with_other = library.newer();
    let ended = library.put_back_by(&library.service(), &remembered);
    assert_eq!(ended.unwrap(), [(EXTRA.to_owned(), Some("other_version"))]);
    assert_eq!(library.newer(), with_other);
}

#[test]
fn each_of_several_add_ons_is_judged_alone_and_in_order() {
    let order = |library: &Library| {
        library
            .store
            .layers_in(&id(GAME))
            .unwrap()
            .into_iter()
            .filter(|layer| layer.state == AddonLayerState::Applied)
            .map(|layer| layer.addon_work)
            .collect::<Vec<_>>()
    };
    let mut changed = NEWER;
    changed[2].1 = "newer plugins";
    // One with files of its own, and one that found a file of the first.
    let own: [(&str, &str); 1] = [("www/img/own.png", "its own")];
    let common: [(&str, &str); 2] = [
        ("www/img/b.png", "picture b"),
        ("www/img/own.png", "its own"),
    ];
    for (files, goes_alone) in [(&own[..], true), (&common[..], false)] {
        let start = || {
            let library = Library::with_extra();
            library.add(OTHER, files, DAY);
            library.install(EXTRA, FIRST).unwrap();
            library.install(OTHER, SECOND).unwrap();
            library
        };
        let library = start();
        assert_eq!(library.update_with_add_ons(&NEWER), back(&[EXTRA, OTHER]));
        assert_eq!(order(&library), [EXTRA, OTHER]);
        // Both come out again, in any order.
        library.remove(THIRD).unwrap();
        library.remove(FOURTH).unwrap();
        assert_eq!(library.newer(), with(&Tree::new(), &NEWER));

        let library = start();
        let ended = library.update_with_add_ons(&changed);
        assert_eq!(ended[0], (EXTRA.to_owned(), Some("other_version")));
        assert_eq!(ended[1].1.is_none(), goes_alone);
        let fresh = with(&Tree::new(), &changed);
        if goes_alone {
            assert_eq!(
                library.newer(),
                with(&fresh, &[("Game/www/img/own.png", "its own")])
            );
            assert_eq!(library.game_card().len(), 2);
        } else {
            assert_eq!(library.newer(), fresh);
        }
    }
}

#[test]
fn a_repair_keeps_the_players_word_and_compares_the_files() {
    let library = Library::with_extra();
    library.add(EXTRA, &EXTRA_FILES, LATER);
    assert_eq!(
        library.install(EXTRA, FIRST).unwrap_err().code(),
        "other_version"
    );
    library
        .service()
        .install(&id(EXTRA), true, FIRST, NOW, &|_, _, _| {})
        .result
        .unwrap();
    let with_addon = library.game();
    let remembered = library.repaired(&BASE);
    let ended = library.put_back_by(&library.service(), &remembered);
    assert_eq!(ended.unwrap(), back(&[EXTRA]));
    assert_eq!(
        (library.game(), library.game_card()),
        (with_addon, in_game())
    );
    let layer = library.store.read_layer(THIRD).unwrap().unwrap();
    assert_eq!(layer.accepted, LayerFit::Player);
    let report = library
        .maintenance()
        .verify(&id(GAME), NOW.to_owned())
        .unwrap();
    assert_eq!(report.state, InstallationHealthState::Healthy);

    // The file it replaced was not the package's.
    let library = Library::with_extra();
    let list = library.root.join("Game/www/js/plugins.js");
    fs::write(&list, "changed by hand").unwrap();
    library
        .service()
        .install(&id(EXTRA), true, FIRST, NOW, &|_, _, _| {})
        .result
        .unwrap();
    let remembered = library.repaired(&BASE);
    let ended = library.put_back_by(&library.service(), &remembered);
    assert_eq!(ended.unwrap(), [(EXTRA.to_owned(), Some("other_version"))]);
    assert_eq!(library.game_card(), missing());
    assert_eq!(fs::read_to_string(&list).unwrap(), "plugins");
}

#[test]
fn going_back_cut_at_any_step_leaves_the_new_version_with_or_without_the_add_on() {
    for repair in [false, true] {
        // The layers as the job that was cut had read them.
        let remembered = Mutex::new(Vec::new());
        let folder = |library: &Library| match repair {
            true => library.game(),
            false => library.newer(),
        };
        let fresh = Mutex::new(Tree::new());
        at_every_step(
            || {
                let library = Library::with_extra();
                library.install(EXTRA, FIRST).unwrap();
                *remembered.lock().unwrap() = match repair {
                    true => library.repaired(&BASE),
                    false => library.updated(&NEWER),
                };
                *fresh.lock().unwrap() = folder(&library);
                library
            },
            |library, service| {
                library.put_back_by(service, &remembered.lock().unwrap()) == Some(back(&[EXTRA]))
            },
            |library, done| {
                let fresh = fresh.lock().unwrap().clone();
                if done {
                    assert_eq!(folder(library), with_extra(&fresh));
                    assert_eq!((library.game_card(), library.asides()), (in_game(), 1));
                } else {
                    assert_eq!(folder(library), fresh);
                    assert_eq!((library.game_card(), library.asides()), (missing(), 0));
                    let end =
                        library
                            .service()
                            .install(&id(EXTRA), true, FOURTH, LAST, &|_, _, _| {});
                    end.result.expect("the button");
                    assert_eq!(library.game_card(), in_game());
                }
            },
        );
    }
}

/// The add-on after an update of its own: other content, one file less, one
/// more, unpacked into another folder.
const EXTRA_AGAIN: [(&str, &str); 4] = [
    ("Extra 2/www/js/plugins.js", "plugins with the new extra"),
    ("Extra 2/www/img/b.png", "newer picture b"),
    ("Extra 2/www/img/new/e.png", "picture e"),
    ("Extra 2/readme.txt", "how to install"),
];

fn with_extra_again(before: &Tree) -> Tree {
    with(
        before,
        &[
            ("Game/www/js/plugins.js", "plugins with the new extra"),
            ("Game/www/img/b.png", "newer picture b"),
            ("Game/www/img/new/e.png", "picture e"),
        ],
    )
}

fn first() -> OlderInGame {
    OlderInGame {
        operation_id: FIRST.to_owned(),
        game: id(GAME),
        addon: id(EXTRA),
    }
}

fn older(library: &Library) -> bool {
    library.service().read(&id(EXTRA)).unwrap().older
}

#[test]
fn a_new_version_of_the_add_on_goes_in_for_the_old_one() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    assert!(
        library
            .service()
            .games_with_older(&id(EXTRA))
            .unwrap()
            .is_empty()
    );
    library.unpack_again(&EXTRA_AGAIN);
    assert!(older(&library));
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Back(operation) if operation == SECOND
    ));
    assert_eq!(library.game(), with_extra_again(&before));
    assert_eq!((library.game_card(), library.asides()), (in_game(), 1));
    assert!(!older(&library));
    library.remove(SECOND).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn a_new_version_of_the_add_on_that_cannot_go_in_leaves_the_game_without_it() {
    let cases: [(&[(&str, &str)], &str); 2] = [
        // It replaces a game file the one before did not.
        (
            &[
                ("www/js/plugins.js", "plugins with the extra"),
                ("www/img/a.png", "another picture a"),
            ],
            "other_version",
        ),
        (&[("setup.exe", "a program")], "no_place"),
    ];
    for (files, reason) in cases {
        let library = Library::with_extra();
        let before = library.game();
        library.install(EXTRA, FIRST).unwrap();
        library.unpack_again(files);
        match library.renew_by(&library.service()).unwrap() {
            Renewed::Out(error) => assert_eq!(error.code(), reason),
            other => panic!("{other:?}"),
        }
        assert_eq!(library.game(), before);
        assert_eq!((library.game_card(), library.asides()), (missing(), 0));
    }
    // The catalog proves the further file, as for a first install.
    let library = Library::with_extra();
    library.catalog.list(&[&BASE]);
    library.install(EXTRA, FIRST).unwrap();
    library.unpack_again(cases[0].0);
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Back(_)
    ));
}

#[test]
fn an_add_on_unpacked_again_as_it_was_moves_no_file() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let installed = library.game();
    library.unpack_again(&EXTRA_FILES);
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Unchanged
    ));
    assert_eq!(
        (library.game(), library.state(FIRST)),
        (installed, Some(AddonLayerState::Applied))
    );
    assert!(!older(&library));
}

#[test]
fn a_game_that_cannot_give_the_old_files_back_keeps_all_of_them() {
    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    library
        .fix(&[("Game/www/img/b.png", "the fix's picture")])
        .unwrap();
    let installed = library.game();
    library.unpack_again(&EXTRA_AGAIN);
    let error = library.renew_by(&library.service()).unwrap_err();
    assert_eq!(error.code(), "fix_first");
    assert_eq!(
        (library.game(), library.game_card()),
        (installed, in_game())
    );
    assert!(older(&library));

    let library = Library::with_extra();
    library.install(EXTRA, FIRST).unwrap();
    let installed = library.game();
    library.unpack_again(&EXTRA_AGAIN);
    library
        .store
        .begin_launch_activity(&running(LaunchActivityStatus::Starting))
        .unwrap();
    let error = library.renew_by(&library.service()).unwrap_err();
    assert_eq!((error.code(), library.game()), ("in_use", installed));
}

#[test]
fn what_is_older_is_told_by_the_records_alone() {
    let library = Library::with_extra();
    library.add(OTHER, &[("www/img/own.png", "its own")], DAY);
    library.install(EXTRA, FIRST).unwrap();
    library.install(OTHER, SECOND).unwrap();
    let in_all_ways = || {
        let service = library.service();
        let in_game = service.older_in(&id(GAME)).unwrap();
        assert_eq!(service.all_older().unwrap(), in_game);
        in_game
    };
    assert!(in_all_ways().is_empty());
    library.unpack_again(&EXTRA_AGAIN);
    fs::remove_dir_all(&library.folder).unwrap();
    assert_eq!(in_all_ways(), [first()]);
    assert!(library.service().older_in(&id(EXTRA)).unwrap().is_empty());
}

#[test]
fn two_older_add_ons_of_one_game_are_both_renewed() {
    let library = Library::with_extra();
    let before = library.game();
    library.add(OTHER, &[("www/img/own.png", "its own")], DAY);
    library.install(EXTRA, FIRST).unwrap();
    library.install(OTHER, SECOND).unwrap();
    library.unpack_again(&EXTRA_AGAIN);
    let root = library.folder.join(OTHER);
    let own_again = [("www/img/own.png", "its newer own")];
    write(&root, &own_again);
    library.record(OTHER, &root, &own_again, LATER, AFTER);
    let service = library.service();
    let older = service.older_in(&id(GAME)).unwrap();
    assert_eq!(older.len(), 2);
    for (one, new) in older.iter().zip([THIRD, FOURTH]) {
        let renewed = service.renew(&one.operation_id, LAST, &|| new.to_owned());
        assert!(matches!(renewed.result.unwrap(), Renewed::Back(_)));
    }
    assert!(service.older_in(&id(GAME)).unwrap().is_empty());
    assert_eq!(
        library.game(),
        with(
            &with_extra_again(&before),
            &[("Game/www/img/own.png", "its newer own")]
        )
    );
}

#[test]
fn an_older_add_on_in_two_copies_of_its_game_never_stays_older() {
    let library = Library::with_extra();
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    let second = InstallationId("second".to_owned());
    let root = library.folder.join("second");
    write(&root, &BASE);
    let first_entry = library.store.read(&id(GAME)).unwrap().unwrap();
    library
        .store
        .create(&Installation {
            id: second.clone(),
            root_path: root.to_str().unwrap().to_owned(),
            ..first_entry.clone()
        })
        .unwrap();
    let mut package = library
        .store
        .read_prepared_package(&id(GAME))
        .unwrap()
        .unwrap();
    package.installation_id = second.clone();
    package.destination_root = root.to_str().unwrap().to_owned();
    library.store.save_prepared_package(&package).unwrap();
    // Only the second is known as the add-on's game while it goes in.
    let mut unknown = first_entry.detection.clone();
    unknown.catalog_identity.as_mut().unwrap().work_code = "RJ10000009".to_owned();
    for (detection, installs) in [(&unknown, true), (&first_entry.detection, false)] {
        library
            .store
            .replace_detection(&id(GAME), detection, InstallationStatus::Ready, NOW)
            .unwrap();
        if installs {
            library.install(EXTRA, SECOND).unwrap();
        }
    }

    library.unpack_again(&EXTRA_AGAIN);
    let service = library.service();
    let older = service.games_with_older(&id(EXTRA)).unwrap();
    assert_eq!(older.len(), 2);
    let mut back = 0;
    for (one, new) in older.iter().zip([THIRD, FOURTH]) {
        let renewed = service.renew(&one.operation_id, LAST, &|| new.to_owned());
        let folder = if one.game == second {
            &root
        } else {
            &library.root
        };
        // The new files go only where the button would put them.
        match renewed.result.unwrap() {
            Renewed::Back(_) => {
                back += 1;
                assert_eq!(
                    without_marker(tree(folder)),
                    with_extra_again(&without_marker(before.clone()))
                );
            }
            Renewed::Out(_) => {
                assert_eq!(without_marker(tree(folder)), without_marker(before.clone()));
            }
            Renewed::Unchanged => panic!("the files differ"),
        }
    }
    assert_eq!(back, 1);
    assert!(service.all_older().unwrap().is_empty());
}

fn without_marker(mut game: Tree) -> Tree {
    game.remove(".dla-installation.json");
    game
}

#[test]
fn renewing_cut_at_any_step_never_mixes_two_versions_of_an_add_on() {
    let before = Library::new().game();
    at_every_step(
        || {
            let library = Library::with_extra();
            library.install(EXTRA, FIRST).unwrap();
            library.unpack_again(&EXTRA_AGAIN);
            library
        },
        |library, service| matches!(library.renew_by(service), Ok(Renewed::Back(_))),
        |library, _| {
            let game = library.game();
            if game == before {
                assert_eq!((library.game_card(), library.asides()), (missing(), 0));
            } else {
                let old = game == with_extra(&before);
                assert!(old || game == with_extra_again(&before));
                assert_eq!((library.game_card(), library.asides()), (in_game(), 1));
                assert_eq!(older(library), old);
            }
        },
    );
}

#[test]
fn the_offer_goes_when_the_add_on_does() {
    for uninstall in [false, true] {
        let library = Library::with_extra();
        library.install(EXTRA, FIRST).unwrap();
        library.update(&NEWER);
        assert_eq!(library.game_card(), missing());
        if uninstall {
            fs::write(
                library.folder.join(EXTRA).join(".dla-installation.json"),
                format!(
                    r#"{{"operationId":"install","installationId":"{}","installedFileCount":5,"installedBytes":1}}"#,
                    id(EXTRA).0
                ),
            )
            .unwrap();
            library.maintenance().uninstall(&id(EXTRA)).unwrap();
        } else {
            library
                .maintenance()
                .remove_from_library(&id(EXTRA))
                .unwrap();
        }
        assert!(library.game_card().is_empty());
        library.service().recover().unwrap();
        assert_eq!(library.state(FIRST), None);
    }
}

/// A guide beside the folder that goes in: the rule finds no place.
const GUIDED: [(&str, &str); 4] = [
    ("guide.png", "how to install"),
    ("追加/a.png", "picture a, redrawn"),
    ("追加/新しい絵.png", "a new picture"),
    ("追加/readme.txt", "read me"),
];

fn published(files: &[(&str, &str)], folder: &str, into: &str, days: &[&str]) -> PublishedPlace {
    let files = files
        .iter()
        .map(|(file, text)| (path(file), text.len() as u64))
        .collect::<Vec<_>>();
    let mark = MarkedFiles::new(files.iter().map(|(path, size)| (path, *size))).of_folder(folder);
    PublishedPlace {
        addon: EXTRA.to_owned(),
        base: GAME.to_owned(),
        revision: 1,
        days: days.iter().map(|day| (*day).to_owned()).collect(),
        put: vec![PutPart {
            files: mark.files,
            count: mark.count,
            bytes: mark.bytes,
            into: into.to_owned(),
        }],
    }
}

fn guided_place(days: &[&str]) -> PublishedPlace {
    published(&GUIDED, "追加", "www/IMG", days)
}

fn with_guided(before: &Tree) -> Tree {
    with(
        before,
        &[
            ("Game/www/img/a.png", "picture a, redrawn"),
            ("Game/www/img/新しい絵.png", "a new picture"),
        ],
    )
}

impl Library {
    fn guided(place: Option<PublishedPlace>) -> Self {
        let library = Self::new();
        library.add(EXTRA, &GUIDED, DAY);
        // Proves the picture it replaces.
        library.catalog.list(&[&BASE]);
        library.publish(place);
        library
    }

    /// The add-on came out on another day, and no list of the game is known.
    fn unproven(place: Option<PublishedPlace>) -> Self {
        let library = Self::guided(place);
        library.add(EXTRA, &GUIDED, "2030-03-10");
        library.catalog.list(&[]);
        library
    }

    fn accepted(&self, operation: &str) -> Option<LayerFit> {
        let layer = self.store.read_layer(operation).expect("record");
        layer.map(|layer| layer.accepted)
    }

    fn publish(&self, place: Option<PublishedPlace>) {
        *self.places.0.lock().unwrap() = place;
    }

    fn taken_back(&self) {
        self.publish(Some(PublishedPlace {
            revision: 2,
            days: Vec::new(),
            put: Vec::new(),
            ..guided_place(&[])
        }));
    }
}

#[test]
fn a_published_place_puts_an_add_on_in_and_every_byte_comes_back() {
    let library = Library::guided(None);
    let before = library.game();
    assert_eq!(library.card(), AddonGameState::ByHand);
    assert!(library.install(EXTRA, FIRST).is_err());

    library.publish(Some(guided_place(&[DAY])));
    let view = library.service().read(&id(EXTRA)).unwrap();
    assert_eq!(
        (view.state, view.adds, view.replaces),
        (AddonGameState::Ready, 1, 1)
    );
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.game(), with_guided(&before));
    assert_eq!(
        library
            .maintenance()
            .verify(&id(GAME), NOW.to_owned())
            .unwrap()
            .state,
        InstallationHealthState::Healthy
    );
    library.remove(FIRST).unwrap();
    assert_eq!((library.game(), library.asides()), (before, 0));
}

#[test]
fn a_published_place_may_make_a_folder_which_goes_again() {
    let library = Library::guided(Some(published(&GUIDED, "追加", "www/extra", &[DAY])));
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(
        library.game(),
        with(
            &before,
            &[
                ("Game/www/extra/a.png", "picture a, redrawn"),
                ("Game/www/extra/新しい絵.png", "a new picture"),
            ]
        )
    );
    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
}

#[test]
fn a_published_place_passes_the_checks_of_every_add_on() {
    // Its files changed since the card was shown.
    let library = Library::guided(Some(guided_place(&[DAY])));
    let before = library.game();
    let service = library.service();
    assert_eq!(
        service.read(&id(EXTRA)).unwrap().state,
        AddonGameState::Ready
    );
    write(
        &library.folder.join(EXTRA),
        &[("追加/a.png", "longer than it was before")],
    );
    assert_eq!(
        library
            .install_by(&service, EXTRA, FIRST)
            .unwrap_err()
            .code(),
        "no_place"
    );

    // A library of the engine, a new one too.
    for file in ["追加/engine.dll", "追加/new.dll"] {
        let files = [GUIDED[0], (file, "another engine")];
        let library = Library::new();
        library.add(EXTRA, &files, DAY);
        library.publish(Some(published(&files, "追加", "", &[DAY])));
        assert_eq!(library.card(), AddonGameState::ByHand, "{file}");
        assert_eq!(
            library.install(EXTRA, FIRST).unwrap_err().code(),
            "no_place"
        );
        assert_eq!(library.game(), before);
    }

    // Another add-on's different file at the same place.
    let library = Library::guided(Some(guided_place(&[DAY])));
    library.add(
        OTHER,
        &[
            ("www/img/新しい絵.png", "another new picture"),
            ("www/img/a.png", "picture a"),
        ],
        DAY,
    );
    library.install(OTHER, SECOND).unwrap();
    assert_eq!(library.install(EXTRA, FIRST).unwrap_err().code(), "clash");
}

#[test]
fn a_published_place_for_this_version_answers_what_the_launcher_cannot_tell() {
    let revision_3 = |days: &[&str]| {
        Some(PublishedPlace {
            revision: 3,
            ..guided_place(days)
        })
    };
    let library = Library::unproven(revision_3(&[DAY]));
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.game(), with_guided(&before));
    assert_eq!(library.accepted(FIRST), Some(LayerFit::Published(3)));
    library.remove(FIRST).unwrap();
    assert_eq!((library.game(), library.asides()), (before, 0));

    // What the launcher can tell itself is the reason.
    let library = Library::guided(revision_3(&[DAY]));
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.accepted(FIRST), Some(LayerFit::SameDay));
    let library = Library::unproven(revision_3(&[DAY]));
    library.catalog.list(&[&BASE]);
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.accepted(FIRST), Some(LayerFit::SameInEveryVersion));
    let library = Library::unproven(Some(published(&GUIDED, "追加", "www/extra", &[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.accepted(FIRST), Some(LayerFit::ReplacesNothing));

    // For another version it says nothing: the rule's place, and the question.
    let library = Library::new();
    library.add(EXTRA, &EXTRA_FILES, LATER);
    let place = |days: &[&str]| Some(published(&EXTRA_FILES, "Extra", "", days));
    for other in [None, place(&[LATER])] {
        library.publish(other);
        assert_eq!(library.card(), AddonGameState::Ready);
        assert_eq!(
            library.install(EXTRA, FIRST).unwrap_err().code(),
            "other_version"
        );
    }
    library.publish(place(&[DAY]));
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.accepted(FIRST), Some(LayerFit::Published(1)));
}

#[test]
fn an_update_never_takes_the_word_of_a_published_place_for_other_files() {
    let both = PublishedPlace {
        revision: 2,
        ..guided_place(&[DAY, LATER])
    };
    // What it met is the same: it goes back, for the reason of before.
    let library = Library::unproven(Some(guided_place(&[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    library.publish(Some(both.clone()));
    assert_eq!(library.update_with_add_ons(&NEWER), back(&[EXTRA]));
    assert_eq!(library.accepted(THIRD), Some(LayerFit::Published(1)));

    // The file it replaced is another one now.
    let mut changed = NEWER;
    assert_eq!(changed[3].0, "Game/www/img/a.png");
    changed[3].1 = "picture a, newer";
    let library = Library::unproven(Some(guided_place(&[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    library.publish(Some(both));
    assert_eq!(
        library.update_with_add_ons(&changed),
        [(EXTRA.to_owned(), Some("other_version"))]
    );
    let fresh = library.newer();
    assert_eq!(
        (library.game_card(), library.offered()),
        (missing(), vec![true])
    );
    // The button does, without a question.
    library.install(EXTRA, SECOND).unwrap();
    assert_eq!(library.accepted(SECOND), Some(LayerFit::Published(2)));
    assert_eq!(library.newer(), with_guided(&fresh));
    library.remove(SECOND).unwrap();
    assert_eq!(library.newer(), fresh);
}

#[test]
fn a_repair_keeps_the_word_of_a_published_place() {
    let library = Library::unproven(Some(guided_place(&[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    let installed = library.game();
    let remembered = library.repaired(&BASE);
    let ended = library.put_back_by(&library.service(), &remembered);
    assert_eq!(ended.unwrap(), back(&[EXTRA]));
    assert_eq!(library.game(), installed);
    assert_eq!(library.accepted(THIRD), Some(LayerFit::Published(1)));
}

#[test]
fn new_files_of_an_add_on_go_in_where_a_published_place_names_them() {
    let first = [
        ("guide.png", "how to install"),
        ("追加/js/plugins.js", "plugins with the extra"),
    ];
    // They replace one more file of the game.
    let later = [
        first[0],
        ("追加/js/plugins.js", "plugins with more"),
        ("追加/img/a.png", "picture a, redrawn"),
    ];
    let place = |files: &[(&str, &str)], revision| PublishedPlace {
        revision,
        ..published(files, "追加", "www", &[DAY])
    };
    let installed = || {
        let library = Library::new();
        library.add(EXTRA, &first, LATER);
        library.publish(Some(place(&first, 1)));
        let before = library.game();
        library.install(EXTRA, FIRST).unwrap();
        assert_eq!(library.accepted(FIRST), Some(LayerFit::Published(1)));
        library.unpack_again(&later);
        (library, before)
    };

    let (library, before) = installed();
    library.publish(Some(place(&later, 2)));
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Back(_)
    ));
    assert_eq!(library.accepted(SECOND), Some(LayerFit::Published(2)));
    library.remove(SECOND).unwrap();
    assert_eq!(library.game(), before);

    // The place of before does not know the new files.
    let (library, before) = installed();
    match library.renew_by(&library.service()).unwrap() {
        Renewed::Out(error) => assert_eq!(error.code(), "no_place"),
        other => panic!("{other:?}"),
    }
    assert_eq!(library.game(), before);
}

#[test]
fn the_record_keeps_which_revision_answered() {
    let library = Library::unproven(Some(guided_place(&[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    let installed = library.game();
    for later in [
        PublishedPlace {
            revision: 2,
            ..guided_place(&[LATER])
        },
        PublishedPlace {
            revision: 3,
            days: Vec::new(),
            put: Vec::new(),
            ..guided_place(&[])
        },
    ] {
        library.publish(Some(later));
        library.service().recover().unwrap();
        assert_eq!(library.card(), AddonGameState::InGame);
        assert_eq!(library.accepted(FIRST), Some(LayerFit::Published(1)));
        assert_eq!(library.game(), installed);
    }
}

#[test]
fn an_add_on_in_its_game_stays_when_its_place_is_taken_back() {
    let library = Library::guided(Some(guided_place(&[DAY])));
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    library.taken_back();
    assert_eq!(library.card(), AddonGameState::InGame);
    library.service().recover().unwrap();
    assert_eq!(library.game(), with_guided(&before));

    // Unpacked again as it was, it still stays.
    library.unpack_again(&GUIDED);
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Unchanged
    ));
    assert_eq!(library.game(), with_guided(&before));

    library.remove(FIRST).unwrap();
    assert_eq!(library.game(), before);
    assert_eq!(library.card(), AddonGameState::ByHand);
    assert!(library.install(EXTRA, SECOND).is_err());
}

#[test]
fn an_add_on_whose_place_moved_stays_where_it_is_until_it_changes() {
    let library = Library::guided(Some(guided_place(&[DAY])));
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    library.publish(Some(published(&GUIDED, "追加", "www/extra", &[DAY])));
    library.unpack_again(&GUIDED);
    assert!(matches!(
        library.renew_by(&library.service()).unwrap(),
        Renewed::Unchanged
    ));
    assert_eq!(library.game(), with_guided(&before));
}

#[test]
fn a_new_folder_takes_the_pictures_of_a_part_and_no_document() {
    let files = [
        ("guide.png", "how to install"),
        ("Pictures/one.png", "one"),
        ("Pictures/readme.txt", "read me"),
    ];
    let library = Library::new();
    library.add(EXTRA, &files, DAY);
    library.publish(Some(published(&files, "Pictures", "www/extra", &[DAY])));
    let before = library.game();
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(
        library.game(),
        with(&before, &[("Game/www/extra/one.png", "one")])
    );
}

#[test]
fn an_update_puts_it_back_only_into_a_version_its_place_lists() {
    // The version after is listed already.
    let library = Library::guided(Some(guided_place(&[DAY, LATER])));
    library.install(EXTRA, FIRST).unwrap();
    assert_eq!(library.update_with_add_ons(&NEWER), back(&[EXTRA]));
    let with_it = library.newer();

    let library = Library::guided(Some(guided_place(&[DAY])));
    library.install(EXTRA, FIRST).unwrap();
    let ended = library.update_with_add_ons(&NEWER);
    assert_eq!(ended, [(EXTRA.to_owned(), Some("no_place"))]);
    let fresh = library.newer();
    assert_ne!(fresh, with_it);
    assert_eq!(
        (library.game_card(), library.offered()),
        (missing(), vec![false])
    );
    assert_eq!(library.card(), AddonGameState::ByHand);
    assert_eq!(
        library.install(EXTRA, SECOND).unwrap_err().code(),
        "no_place"
    );

    // It is listed later: nothing moves until the player asks.
    library.publish(Some(PublishedPlace {
        revision: 2,
        ..guided_place(&[DAY, LATER])
    }));
    library.service().recover().unwrap();
    assert_eq!(
        (library.newer(), library.game_card()),
        (fresh.clone(), missing())
    );
    assert_eq!(library.offered(), [true]);
    library.install(EXTRA, SECOND).unwrap();
    assert_eq!((library.newer(), library.game_card()), (with_it, in_game()));
    library.remove(SECOND).unwrap();
    assert_eq!(library.newer(), fresh);
}

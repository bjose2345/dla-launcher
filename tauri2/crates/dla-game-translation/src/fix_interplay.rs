//! Translation and cheats taken out of a game's files around a fix from the
//! archive and put back over the change (ADR 0094), with the launcher's own
//! game folders, fix files and library on disk.

use std::{
    collections::BTreeMap,
    fs,
    io::{Cursor, Write},
    path::PathBuf,
    sync::Arc,
};

use dla_application::{
    cheats::{CheatError, CheatService, CheatSheets, CheatStore, SavesBeforeCheats},
    fixes::{AppliedFixStore, FixError, FixMarks, GameFixService, PublishedFixes, PublishedLetter},
    game_translation::{GameTranslationService, GameTranslationStore},
    installation::InstallationStore,
    package_preparation::PackagePreparationStore,
    translation::TranslationService,
    translation_and_cheats::{LauncherChange, TranslationAndCheats},
};
use dla_archive::DesktopFixFiles;
use dla_domain::{
    cheat::CheatSheet,
    fix::{AppliedFixState, FixLetter},
    installation::{
        CatalogIdentity, InferenceConfidence, Installation, InstallationDetection, InstallationId,
        InstallationOverrides, InstallationPlatform, InstallationStatus, LaunchActionKind,
        RelativePath,
    },
    package::{
        ArchiveRetentionPolicy, GameVersion, PackageLaunchCandidate, PackageSourceSet,
        PackageSourceSetKind, PreparedPackageInstallation, SourceArtifact, SourceArtifactKind,
    },
    scanner::{ScanEntryId, ScanMatchConfidence},
    translation::{GameFileChange, GameFileChangeKind},
};
use dla_sqlite::{SqliteLibraryStore, SqliteTranslationStore};
use sha2::{Digest, Sha256};
use tempfile::{TempDir, tempdir};
use walkdir::WalkDir;
use zip::{ZipWriter, write::SimpleFileOptions};

use crate::{
    DesktopCheatFolder, DesktopGameFolder,
    cheats::tests::vx_ace_archive,
    enigma, rpg_maker,
    tests::{LIST, mv_game, packed_files, packed_game},
    wolf::tests::{fixed_basic_data, game_on_disk},
};

pub(crate) const WORK: &str = "RJ000001";
const DAY: &str = "2024-05-01";
pub(crate) const NOW: &str = "2026-12-10T00:00:00Z";
const OPERATION: &str = "00000000-0000-4000-8000-0000000000f0";

pub(crate) type Snapshot = BTreeMap<String, Vec<u8>>;

pub(crate) fn id() -> InstallationId {
    InstallationId("installation-1".to_owned())
}

fn path(value: &str) -> RelativePath {
    RelativePath::parse(value).unwrap()
}

fn sha256(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The archive's one fix for the work's version day: letter A.
struct Archive(Vec<u8>);

impl PublishedFixes for Archive {
    fn latest(&self, work: &str, day: &str) -> Result<PublishedLetter, FixError> {
        assert_eq!((work, day), (WORK, DAY));
        Ok(PublishedLetter::Letter(FixLetter::parse("A").unwrap()))
    }

    fn download(&self, _work: &str, _day: &str, _letter: FixLetter) -> Result<Vec<u8>, FixError> {
        Ok(self.0.clone())
    }
}

pub(crate) struct Unmarked;

impl FixMarks for Unmarked {
    fn marked(&self, _root: &str, _path: &RelativePath) -> Result<bool, String> {
        Ok(false)
    }
}

/// No sheet: the standard cheats are offered.
struct NoSheets;

impl CheatSheets for NoSheets {
    fn sheet(&self, _work: &str) -> Option<CheatSheet> {
        None
    }
}

struct NoSaves;

impl SavesBeforeCheats for NoSaves {
    fn back_up(&self, _installation_id: &InstallationId, _now: &str) -> Result<(), CheatError> {
        Ok(())
    }
}

/// A work installed at `<library>/RJ000001` with translation, cheats and
/// fixes as the launcher wires them.
pub(crate) struct Bench {
    _directory: TempDir,
    pub(crate) root: PathBuf,
    pub(crate) store: Arc<SqliteLibraryStore>,
    games: Arc<GameTranslationService>,
    cheats: Arc<CheatService>,
    pub(crate) around: Arc<TranslationAndCheats>,
    fixes: GameFixService,
}

impl Bench {
    /// Moves what `game` holds into the work's folder, started from
    /// `start`; `fix` is the zip of the archive's letter A.
    pub(crate) fn new(game: &TempDir, start: &str, fix: &[(&str, &[u8])]) -> Self {
        let directory = tempdir().unwrap();
        let root = directory.path().join("library").join(WORK);
        fs::create_dir_all(&root).unwrap();
        for entry in fs::read_dir(game.path()).unwrap() {
            let entry = entry.unwrap();
            fs::rename(entry.path(), root.join(entry.file_name())).unwrap();
        }
        let store =
            Arc::new(SqliteLibraryStore::open(&directory.path().join("library.sqlite")).unwrap());
        let root_text = root.to_str().unwrap().to_owned();
        store.create(&installation(&root_text)).unwrap();
        store
            .save_prepared_package(&prepared(&root_text, start))
            .unwrap();
        let translations = Arc::new(TranslationService::new(Arc::new(
            SqliteTranslationStore::open(&directory.path().join("translations.sqlite")).unwrap(),
        )));
        let games = Arc::new(GameTranslationService::new(
            store.clone(),
            store.clone(),
            store.clone(),
            Arc::new(DesktopGameFolder::new()),
            translations,
        ));
        let cheats = Arc::new(CheatService::new(
            store.clone(),
            store.clone(),
            store.clone(),
            Arc::new(DesktopCheatFolder::new()),
            Arc::new(NoSheets),
            Arc::new(NoSaves),
        ));
        let around = Arc::new(TranslationAndCheats::new(games.clone(), cheats.clone()));
        let fixes = GameFixService::new(
            store.clone(),
            store.clone(),
            store.clone(),
            Arc::new(DesktopFixFiles::new()),
            Arc::new(Unmarked),
        )
        .with_published(Arc::new(Archive(zip_of(fix))))
        .with_launcher_changes(store.clone())
        .with_changes_around(around.clone());
        Self {
            _directory: directory,
            root,
            store,
            games,
            cheats,
            around,
            fixes,
        }
    }

    /// Turns translation on and, with `cheat`, cheats with one of them on,
    /// as the Translation and Cheats tabs do.
    pub(crate) fn turn_on(&self, cheat: bool) -> Option<String> {
        self.games.turn_on(&id(), NOW.to_owned()).unwrap();
        if !cheat {
            return None;
        }
        let view = self.cheats.turn_on(&id(), NOW.to_owned()).unwrap();
        self.games.refresh_files(&id()).unwrap();
        let first = view.cheats[0].id.clone();
        self.cheats.set(&id(), &first, true).unwrap();
        Some(first)
    }

    pub(crate) fn game(&self) -> Snapshot {
        WalkDir::new(&self.root)
            .into_iter()
            .map(Result::unwrap)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                (
                    crate::portable(&self.root, entry.path()).unwrap(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn file(&self, relative: &str) -> Vec<u8> {
        fs::read(self.root.join(relative)).unwrap()
    }

    /// The game's files with translation and cheats out, which go back in.
    pub(crate) fn without_launcher_changes(&self) -> Snapshot {
        let taken = self.around.take_out(&id(), NOW).unwrap();
        let game = self.game();
        assert!(self.around.put_back(&id(), &taken, NOW).is_empty());
        game
    }

    pub(crate) fn translation_changes(&self) -> Vec<GameFileChange> {
        self.store
            .read_game_translation(&id())
            .unwrap()
            .expect("translation on")
            .changes
    }

    pub(crate) fn cheats_on(&self) -> Vec<String> {
        self.store
            .read_game_cheats(&id())
            .unwrap()
            .filter(|record| record.enabled)
            .map(|record| record.on)
            .unwrap_or_default()
    }

    fn fix_state(&self) -> Option<AppliedFixState> {
        self.store
            .read_applied_fix(&id())
            .unwrap()
            .map(|fix| fix.state)
    }

    /// Applies letter A and checks the game holds the fix's files under
    /// the launcher's changes, then removes it and checks the game's own
    /// files are back under them. Ends with both taken out and the game
    /// byte for byte as it was installed.
    fn applies_and_undoes(&self, cheat: bool, fixed: &[(&str, &[u8])]) {
        let installed = self.game();
        let cheat = self.turn_on(cheat);
        let mut expected = installed.clone();
        for (file, bytes) in fixed {
            expected.insert((*file).to_owned(), bytes.to_vec());
        }

        let end = self.fixes.apply(
            &id(),
            FixLetter::parse("A").unwrap(),
            OPERATION,
            NOW,
            &|_| {},
        );
        end.result.unwrap();
        assert!(end.turned_off.is_empty());
        assert_eq!(self.fix_state(), Some(AppliedFixState::Applied));
        assert_eq!(self.cheats_on(), cheat.iter().cloned().collect::<Vec<_>>());
        assert_eq!(self.without_launcher_changes(), expected);

        let end = self.fixes.undo(&id(), NOW, &|_| {});
        end.result.unwrap();
        assert!(end.turned_off.is_empty());
        assert_eq!(self.fix_state(), None);
        assert_eq!(self.cheats_on(), cheat.iter().cloned().collect::<Vec<_>>());
        assert!(!self.translation_changes().is_empty());

        self.around.take_out(&id(), NOW).unwrap();
        assert_eq!(self.game(), installed);
    }
}

pub(crate) fn installation(root: &str) -> Installation {
    Installation {
        id: id(),
        scan_root_id: None,
        root_path: root.to_owned(),
        platform: InstallationPlatform::Windows,
        status: InstallationStatus::Ready,
        detection: InstallationDetection {
            source_scan_session_id: None,
            catalog_identity: Some(CatalogIdentity {
                work_code: WORK.to_owned(),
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
    }
}

pub(crate) fn prepared(root: &str, start: &str) -> PreparedPackageInstallation {
    PreparedPackageInstallation {
        installation_id: id(),
        destination_root: root.to_owned(),
        content_root: None,
        preferred_action: Some(PackageLaunchCandidate {
            action: LaunchActionKind::LaunchExecutable,
            relative_path: path(start),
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
                relative_path: path("RJ000001.zip"),
                size_bytes: None,
                sha256: None,
            }],
        },
        archive_retention: ArchiveRetentionPolicy::Keep,
        sources_deleted: false,
        source_cleanup_error: None,
        installed_file_count: 0,
        installed_bytes: 0,
        prepared_at: NOW.to_owned(),
        version: Some(GameVersion {
            day: DAY.to_owned(),
            version: None,
        }),
        inner_unpack: None,
    }
}

fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn changed_original(changes: &[GameFileChange], file: &str) -> Option<Vec<u8>> {
    changes.iter().find_map(|change| match &change.kind {
        GameFileChangeKind::Changed { original, .. } if change.path.as_str() == file => {
            Some(original.clone())
        }
        _ => None,
    })
}

#[test]
fn a_fix_replacing_the_plugin_list_translation_and_cheats_changed_lies_under_both() {
    let fixed_list = LIST.replace("\"A\"", "\"Fixed\"");
    let bench = Bench::new(
        &mv_game(),
        "Game/Game.exe",
        &[
            ("www/js/plugins.js", fixed_list.as_bytes()),
            ("www/js/plugins/Fixed.js", b"fixed"),
        ],
    );
    let list = "Game/www/js/plugins.js";
    bench.turn_on(true);
    bench
        .fixes
        .apply(
            &id(),
            FixLetter::parse("A").unwrap(),
            OPERATION,
            NOW,
            &|_| {},
        )
        .result
        .unwrap();
    // The translation keeps the fix's list as the one to put back.
    assert_eq!(
        changed_original(&bench.translation_changes(), list),
        Some(fixed_list.clone().into_bytes())
    );
    let shown = String::from_utf8(bench.file(list)).unwrap();
    assert!(rpg_maker::lists_our_plugins(&shown).unwrap() && shown.contains("\"Fixed\""));
    bench.fixes.undo(&id(), NOW, &|_| {}).result.unwrap();
    assert_eq!(
        changed_original(&bench.translation_changes(), list),
        Some(LIST.as_bytes().to_vec())
    );
    bench.around.take_out(&id(), NOW).unwrap();

    let bench = Bench::new(
        &mv_game(),
        "Game/Game.exe",
        &[
            ("www/js/plugins.js", fixed_list.as_bytes()),
            ("www/js/plugins/Fixed.js", b"fixed"),
        ],
    );
    bench.applies_and_undoes(
        true,
        &[
            ("Game/www/js/plugins.js", fixed_list.as_bytes()),
            ("Game/www/js/plugins/Fixed.js", b"fixed"),
        ],
    );
}

#[test]
fn a_fix_replacing_a_vx_ace_archive_translation_and_cheats_patched_lies_under_both() {
    let (game, _) = crate::cheats::tests::vx_ace_game();
    let archive = vx_ace_archive(&[("Data\\Fixed.rvdata2", b"fixed".as_slice())]);
    let bench = Bench::new(&game, "Game.exe", &[("Game.rgss3a", &archive)]);
    bench.applies_and_undoes(true, &[("Game.rgss3a", &archive)]);
}

#[test]
fn a_fix_replacing_a_wolf_archive_the_translation_moved_aside_is_moved_aside_in_its_place() {
    let archive = fixed_basic_data();
    let bench = Bench::new(
        &game_on_disk(true),
        "Game/Game.exe",
        &[("Data/BasicData.wolf", &archive)],
    );
    bench.turn_on(false);
    assert!(
        bench
            .translation_changes()
            .iter()
            .any(|change| matches!(change.kind, GameFileChangeKind::Moved { .. }))
    );
    bench
        .fixes
        .apply(
            &id(),
            FixLetter::parse("A").unwrap(),
            OPERATION,
            NOW,
            &|_| {},
        )
        .result
        .unwrap();
    assert_eq!(bench.file("Game/Data/BasicData.wolf.dla-original"), archive);
    assert_eq!(bench.file("Game/Data/BasicData/Fix.dat"), b"fixed");
    bench.fixes.undo(&id(), NOW, &|_| {}).result.unwrap();
    assert!(!bench.root.join("Game/Data/BasicData/Fix.dat").exists());
    bench.around.take_out(&id(), NOW).unwrap();

    let bench = Bench::new(
        &game_on_disk(true),
        "Game/Game.exe",
        &[("Data/BasicData.wolf", &archive)],
    );
    bench.applies_and_undoes(false, &[("Game/Data/BasicData.wolf", &archive)]);
}

#[test]
fn a_fix_replacing_the_packed_program_is_unpacked_in_place_of_the_one_before() {
    let updated = LIST.replace("\"A\"", "\"Fixed\"");
    let program = enigma::tests::packed_game(7, &packed_files(&updated, "{\"fixed\":1}"));
    let bench = Bench::new(
        &packed_game(LIST, "{}"),
        "Game/Packed.exe",
        &[("Packed.exe", &program)],
    );
    bench.turn_on(false);
    bench
        .fixes
        .apply(
            &id(),
            FixLetter::parse("A").unwrap(),
            OPERATION,
            NOW,
            &|_| {},
        )
        .result
        .unwrap();
    assert_eq!(bench.file("Game/data/System.json"), b"{\"fixed\":1}");
    assert!(
        bench
            .translation_changes()
            .iter()
            .filter_map(GameFileChange::unpacked_program)
            .all(|unpacked| unpacked.sha256 == sha256(&bench.file("Game/Game.exe")))
    );
    bench.fixes.undo(&id(), NOW, &|_| {}).result.unwrap();
    assert_eq!(bench.file("Game/data/System.json"), b"{}");
    bench.around.take_out(&id(), NOW).unwrap();

    let bench = Bench::new(
        &packed_game(LIST, "{}"),
        "Game/Packed.exe",
        &[("Packed.exe", &program)],
    );
    bench.applies_and_undoes(false, &[("Game/Packed.exe", &program)]);
}

#[test]
fn a_fix_the_translation_and_cheats_cannot_go_back_into_stays_and_both_are_named_off() {
    let bench = Bench::new(
        &mv_game(),
        "Game/Game.exe",
        &[("www/js/plugins.js", b"not a plugin list")],
    );
    let installed = bench.game();
    bench.turn_on(true);

    let end = bench.fixes.apply(
        &id(),
        FixLetter::parse("A").unwrap(),
        OPERATION,
        NOW,
        &|_| {},
    );
    end.result.unwrap();
    let mut fixed = installed.clone();
    fixed.insert(
        "Game/www/js/plugins.js".to_owned(),
        b"not a plugin list".to_vec(),
    );
    // Nothing of either is left in the game.
    assert_eq!(bench.game(), fixed);
    assert_eq!(
        end.turned_off
            .iter()
            .map(|problem| problem.change)
            .collect::<Vec<_>>(),
        [LauncherChange::Translation, LauncherChange::Cheats]
    );
    assert_eq!(bench.fix_state(), Some(AppliedFixState::Applied));
    assert_eq!(bench.file("Game/www/js/plugins.js"), b"not a plugin list");
    assert!(bench.store.read_game_translation(&id()).unwrap().is_none());
    assert!(bench.cheats_on().is_empty());

    // Removing the fix puts nothing back: both were off.
    let end = bench.fixes.undo(&id(), NOW, &|_| {});
    end.result.unwrap();
    assert!(end.turned_off.is_empty());
    assert_eq!(bench.game(), installed);
}

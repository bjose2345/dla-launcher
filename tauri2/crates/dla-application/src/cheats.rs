//! Cheats for one installed game: the launcher backs up the saves, adds its
//! cheat script to the game's folder, and writes which cheats are on to a
//! file the script reads again while the game runs.

use std::{collections::BTreeMap, sync::Arc};

use dla_domain::{
    cheat::{Cheat, CheatSheet, GameCheats, standard_cheats},
    game_engine::{GameEngine, GameEngineDetection},
    installation::{InstallationId, RelativePath},
    package::GameVersion,
    translation::GameFileChange,
};
use serde::Serialize;
use thiserror::Error;

use crate::{
    installation::{InstallationLibraryError, InstallationStore},
    package_preparation::{PackagePreparationError, PackagePreparationStore},
};

#[derive(Debug, Error)]
pub enum CheatError {
    #[error("installation {0} was not found")]
    NotFound(String),
    #[error("the launcher has no cheats for this game")]
    NoCheats,
    #[error("cheat {0} is not one of this game's")]
    UnknownCheat(String),
    #[error("cheats are not turned on for this game")]
    NotOn,
    #[error("the saves could not be backed up: {0}")]
    Saves(String),
    #[error("{0}")]
    Folder(String),
    #[error("the published cheat sheets could not be used: {0}")]
    Sheets(String),
    #[error("{0}")]
    Persistence(String),
    #[error(transparent)]
    Installations(#[from] InstallationLibraryError),
    #[error(transparent)]
    Preparations(#[from] PackagePreparationError),
}

impl CheatError {
    pub fn folder(error: impl std::fmt::Display) -> Self {
        Self::Folder(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }
}

pub trait CheatStore: Send + Sync {
    fn read_game_cheats(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<GameCheats>, CheatError>;

    fn save_game_cheats(&self, cheats: &GameCheats) -> Result<(), CheatError>;
}

/// The backup of a game's saves made before its cheat script goes in.
pub trait SavesBeforeCheats: Send + Sync {
    fn back_up(&self, installation_id: &InstallationId, now: &str) -> Result<(), CheatError>;
}

/// The cheat sheets the launcher has, by work.
pub trait CheatSheets: Send + Sync {
    fn sheet(&self, work: &str) -> Option<CheatSheet>;

    /// When the launcher last looked for newer sheets where they are
    /// published, since it started.
    fn checked_at(&self) -> Option<String> {
        None
    }
}

/// A game's folder on disk, for the engines the launcher has a cheat script
/// for.
pub trait CheatFolder: Send + Sync {
    /// The engine of the game, when its files are laid out so the script
    /// can be added.
    fn detect(&self, root: &str) -> Result<Option<GameEngineDetection>, CheatError>;

    /// A fingerprint of the cheat script for the engine; `None` when there
    /// is none.
    fn plugin(&self, engine: GameEngine) -> Option<String>;

    /// Adds the script, or brings it up to date, and returns everything the
    /// launcher has changed in the folder for it.
    fn install(
        &self,
        root: &str,
        detection: &GameEngineDetection,
    ) -> Result<Vec<GameFileChange>, CheatError>;

    fn remove(
        &self,
        root: &str,
        engine: GameEngine,
        game_folder: Option<&RelativePath>,
    ) -> Result<(), CheatError>;

    /// Writes which cheats are on, for the engine's script to read.
    fn write_state(
        &self,
        root: &str,
        engine: GameEngine,
        game_folder: Option<&RelativePath>,
        cheats: &[(&Cheat, bool)],
    ) -> Result<(), CheatError>;
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheatsView {
    pub installation_id: InstallationId,
    /// The launcher has a cheat script for the game as it is installed.
    pub available: bool,
    pub on: bool,
    /// The versions of the game the cheats were tried on; none without a
    /// sheet.
    pub tested: Vec<GameVersion>,
    /// The version installed, when the launcher knows it.
    pub installed: Option<GameVersion>,
    /// The revision of the work's sheet; 0 when the cheats are the standard
    /// ones, offered without a sheet.
    pub revision: u32,
    pub sheets_checked_at: Option<String>,
    pub cheats: Vec<CheatView>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CheatView {
    pub id: String,
    /// The sheet's own name for the cheat, by language code; empty for a
    /// cheat the screens have words for.
    pub name: BTreeMap<String, String>,
    pub on: bool,
    pub changes_save: bool,
    /// Works on what every game of the engine has, not on something of
    /// this work.
    pub standard: bool,
}

/// The cheats offered for a game: the work's sheet when it is for the
/// engine found, else the standard ones.
struct Offered {
    sheet: Option<CheatSheet>,
    cheats: Vec<Cheat>,
}

impl Offered {
    fn of(sheet: Option<CheatSheet>, engine: GameEngine) -> Self {
        match sheet.filter(|sheet| sheet.engines.contains(&engine)) {
            Some(sheet) => Self {
                cheats: sheet.cheats.clone(),
                sheet: Some(sheet),
            },
            None => Self {
                sheet: None,
                cheats: standard_cheats(),
            },
        }
    }

    fn has(&self, id: &str) -> bool {
        self.cheats.iter().any(|cheat| cheat.id == id)
    }
}

pub struct CheatService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    store: Arc<dyn CheatStore>,
    folder: Arc<dyn CheatFolder>,
    sheets: Arc<dyn CheatSheets>,
    saves: Arc<dyn SavesBeforeCheats>,
}

impl CheatService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        store: Arc<dyn CheatStore>,
        folder: Arc<dyn CheatFolder>,
        sheets: Arc<dyn CheatSheets>,
        saves: Arc<dyn SavesBeforeCheats>,
    ) -> Self {
        Self {
            installations,
            preparations,
            store,
            folder,
            sheets,
            saves,
        }
    }

    pub fn read(&self, installation_id: &InstallationId) -> Result<CheatsView, CheatError> {
        let record = self
            .store
            .read_game_cheats(installation_id)?
            .filter(|record| record.enabled);
        let (sheet, root, installed) = self.game(installation_id)?;
        let engine = match &record {
            // A game already set up is not examined again.
            Some(record) => Some(record.engine),
            None => self.scripted(&root)?.map(|detection| detection.engine),
        };
        let offered = engine.map(|engine| Offered::of(sheet, engine));
        let sheet = offered.as_ref().and_then(|offered| offered.sheet.as_ref());
        Ok(CheatsView {
            installation_id: installation_id.clone(),
            available: offered.is_some(),
            on: record.is_some(),
            tested: sheet.map(|sheet| sheet.tested.clone()).unwrap_or_default(),
            installed,
            revision: sheet.map_or(0, |sheet| sheet.revision),
            sheets_checked_at: self.sheets.checked_at(),
            cheats: offered
                .iter()
                .flat_map(|offered| &offered.cheats)
                .map(|cheat| CheatView {
                    id: cheat.id.clone(),
                    name: cheat.name.clone(),
                    on: record
                        .as_ref()
                        .is_some_and(|record| record.on.contains(&cheat.id)),
                    changes_save: cheat.effect.changes_save(),
                    standard: cheat.effect.is_standard(),
                })
                .collect(),
        })
    }

    /// Backs up the saves, then adds the script with every cheat off.
    pub fn turn_on(
        &self,
        installation_id: &InstallationId,
        turned_on_at: String,
    ) -> Result<CheatsView, CheatError> {
        if self.enabled(installation_id)?.is_none() {
            let (sheet, root, _) = self.game(installation_id)?;
            let detection = self.scripted(&root)?.ok_or(CheatError::NoCheats)?;
            let plugin = self
                .folder
                .plugin(detection.engine)
                .ok_or(CheatError::NoCheats)?;
            let offered = Offered::of(sheet, detection.engine);
            self.saves.back_up(installation_id, &turned_on_at)?;
            let changes = self.folder.install(&root, &detection)?;
            let record = GameCheats {
                installation_id: installation_id.clone(),
                engine: detection.engine,
                game_folder: detection.root,
                enabled: true,
                plugin,
                on: Vec::new(),
                changes,
                turned_on_at,
            };
            if let Err(error) = self.store.save_game_cheats(&record) {
                // An unrecorded script could never be removed again.
                let _ = self
                    .folder
                    .remove(&root, record.engine, record.game_folder.as_ref());
                return Err(error);
            }
            self.write_state(&root, &record, &offered)?;
        }
        self.read(installation_id)
    }

    /// Takes the script out of the game's folder. What a cheat changed in a
    /// save stays in that save; the backup of the saves is kept.
    pub fn turn_off(&self, installation_id: &InstallationId) -> Result<CheatsView, CheatError> {
        if let Some(mut record) = self.enabled(installation_id)? {
            let (_, root, _) = self.game(installation_id)?;
            self.folder
                .remove(&root, record.engine, record.game_folder.as_ref())?;
            record.enabled = false;
            record.on.clear();
            record.changes.clear();
            self.store.save_game_cheats(&record)?;
        }
        self.read(installation_id)
    }

    pub fn set(
        &self,
        installation_id: &InstallationId,
        cheat: &str,
        on: bool,
    ) -> Result<CheatsView, CheatError> {
        let mut record = self.enabled(installation_id)?.ok_or(CheatError::NotOn)?;
        let (sheet, root, _) = self.game(installation_id)?;
        let offered = Offered::of(sheet, record.engine);
        if !offered.has(cheat) {
            return Err(CheatError::UnknownCheat(cheat.to_owned()));
        }
        record.on.retain(|id| id != cheat);
        if on {
            record.on.push(cheat.to_owned());
        }
        self.store.save_game_cheats(&record)?;
        self.write_state(&root, &record, &offered)?;
        self.read(installation_id)
    }

    /// Before the game starts, and after something else changed the game's
    /// folder: brings the script and its file up to date. Does nothing for
    /// a game without cheats on.
    pub fn refresh(&self, installation_id: &InstallationId) -> Result<(), CheatError> {
        let Some(mut record) = self.enabled(installation_id)? else {
            return Ok(());
        };
        let (sheet, root, _) = self.game(installation_id)?;
        let detection = GameEngineDetection {
            engine: record.engine,
            root: record.game_folder.clone(),
        };
        let plugin = self
            .folder
            .plugin(record.engine)
            .ok_or(CheatError::NoCheats)?;
        let changes = self.folder.install(&root, &detection)?;
        let offered = Offered::of(sheet, record.engine);
        // A newer sheet may have dropped a cheat, or a first sheet for the
        // work one of the standard ones.
        let known = record
            .on
            .iter()
            .filter(|id| offered.has(id))
            .cloned()
            .collect::<Vec<_>>();
        if plugin != record.plugin || changes != record.changes || known != record.on {
            record.plugin = plugin;
            record.changes = changes;
            record.on = known;
            self.store.save_game_cheats(&record)?;
        }
        self.write_state(&root, &record, &offered)
    }

    fn enabled(&self, installation_id: &InstallationId) -> Result<Option<GameCheats>, CheatError> {
        Ok(self
            .store
            .read_game_cheats(installation_id)?
            .filter(|record| record.enabled))
    }

    fn write_state(
        &self,
        root: &str,
        record: &GameCheats,
        offered: &Offered,
    ) -> Result<(), CheatError> {
        let cheats = offered
            .cheats
            .iter()
            .map(|cheat| (cheat, record.on.contains(&cheat.id)))
            .collect::<Vec<_>>();
        self.folder
            .write_state(root, record.engine, record.game_folder.as_ref(), &cheats)
    }

    /// The game found in the folder, when the launcher has a cheat script
    /// for its engine.
    fn scripted(&self, root: &str) -> Result<Option<GameEngineDetection>, CheatError> {
        Ok(self
            .folder
            .detect(root)?
            .filter(|detection| self.folder.plugin(detection.engine).is_some()))
    }

    /// The work's cheat sheet, the folder the installation is played from,
    /// and the version installed.
    fn game(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(Option<CheatSheet>, String, Option<GameVersion>), CheatError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| CheatError::NotFound(installation_id.0.clone()))?;
        let prepared = self.preparations.read_prepared_package(installation_id)?;
        let version = installation.installed_version(prepared.as_ref());
        let root = match prepared {
            Some(prepared) => prepared.destination_root,
            None => installation.root_path.clone(),
        };
        let sheet = installation
            .effective_catalog_work_code()
            .and_then(|work| self.sheets.sheet(work));
        Ok((sheet, root, version))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use dla_domain::{
        cheat::CheatEffect,
        installation::{
            Installation, InstallationDetection, InstallationOverrides, InstallationPlatform,
            InstallationStatus, ManualCatalogIdentity,
        },
        package::PreparedPackageInstallation,
        translation::GameFileChangeKind,
    };

    use super::*;

    struct Installations(Installation);

    impl InstallationStore for Installations {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn create_or_refresh(
            &self,
            _installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }
        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok(Some(self.0.clone()).filter(|installation| installation.id == *installation_id))
        }
        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![self.0.clone()])
        }
        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            _detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            _overrides: &InstallationOverrides,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    struct NotPrepared;

    impl PackagePreparationStore for NotPrepared {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(None)
        }
        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct Records(Mutex<Option<GameCheats>>);

    impl CheatStore for Records {
        fn read_game_cheats(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<GameCheats>, CheatError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn save_game_cheats(&self, cheats: &GameCheats) -> Result<(), CheatError> {
            *self.0.lock().unwrap() = Some(cheats.clone());
            Ok(())
        }
    }

    struct Folder {
        engine: Option<GameEngine>,
        calls: Mutex<Vec<String>>,
    }

    impl Folder {
        fn of(engine: Option<GameEngine>) -> Arc<Self> {
            Arc::new(Self {
                engine,
                calls: Mutex::new(Vec::new()),
            })
        }

        fn calls(&self) -> Vec<String> {
            std::mem::take(&mut self.calls.lock().unwrap())
        }
    }

    impl CheatFolder for Folder {
        fn detect(&self, _root: &str) -> Result<Option<GameEngineDetection>, CheatError> {
            Ok(self
                .engine
                .map(|engine| GameEngineDetection { engine, root: None }))
        }
        fn plugin(&self, engine: GameEngine) -> Option<String> {
            (engine == GameEngine::RpgMakerMz).then(|| "script-1".to_owned())
        }
        fn install(
            &self,
            root: &str,
            _detection: &GameEngineDetection,
        ) -> Result<Vec<GameFileChange>, CheatError> {
            self.calls.lock().unwrap().push(format!("install {root}"));
            Ok(vec![GameFileChange {
                path: RelativePath::parse("js/plugins/DLA_Cheats.js").unwrap(),
                kind: GameFileChangeKind::Added,
            }])
        }
        fn remove(
            &self,
            _root: &str,
            _engine: GameEngine,
            _game_folder: Option<&RelativePath>,
        ) -> Result<(), CheatError> {
            self.calls.lock().unwrap().push("remove".to_owned());
            Ok(())
        }
        fn write_state(
            &self,
            _root: &str,
            _engine: GameEngine,
            _game_folder: Option<&RelativePath>,
            cheats: &[(&Cheat, bool)],
        ) -> Result<(), CheatError> {
            let on = cheats
                .iter()
                .filter(|(_, on)| *on)
                .map(|(cheat, _)| cheat.id.as_str())
                .collect::<Vec<_>>();
            self.calls.lock().unwrap().push(format!(
                "state {} on [{}]",
                cheats.len(),
                on.join(" ")
            ));
            Ok(())
        }
    }

    /// Records the backup among the folder's calls; fails when told to.
    struct Saves {
        folder: Arc<Folder>,
        fails: bool,
    }

    impl SavesBeforeCheats for Saves {
        fn back_up(&self, _installation_id: &InstallationId, now: &str) -> Result<(), CheatError> {
            if self.fails {
                return Err(CheatError::Saves("the disk is full".to_owned()));
            }
            let mut calls = self.folder.calls.lock().unwrap();
            calls.push(format!("back up saves {now}"));
            Ok(())
        }
    }

    struct Sheets(Option<CheatSheet>);

    impl CheatSheets for Sheets {
        fn sheet(&self, work: &str) -> Option<CheatSheet> {
            self.0.clone().filter(|sheet| sheet.work == work)
        }
    }

    fn id() -> InstallationId {
        InstallationId("installation-1".to_owned())
    }

    fn sheet() -> CheatSheet {
        CheatSheet {
            format: 1,
            work: "RJ01".to_owned(),
            revision: 1,
            engines: vec![GameEngine::RpgMakerMz],
            tested: vec![GameVersion {
                day: "2026-11-12".to_owned(),
                version: Some("1.11".to_owned()),
            }],
            cheats: vec![
                Cheat {
                    id: "max_money".to_owned(),
                    name: BTreeMap::new(),
                    effect: CheatEffect::MoneyMax,
                },
                Cheat {
                    id: "no_damage".to_owned(),
                    name: BTreeMap::from([("en".to_owned(), "Unhurt".to_owned())]),
                    effect: CheatEffect::NoDamage,
                },
            ],
        }
    }

    fn service(folder: &Arc<Folder>, sheet: Option<CheatSheet>) -> (CheatService, Arc<Records>) {
        let records = Arc::new(Records::default());
        let installation = Installation {
            id: id(),
            scan_root_id: None,
            root_path: "/library/RJ01".to_owned(),
            platform: InstallationPlatform::Windows,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: InstallationStatus::Ready,
                content_items: Vec::new(),
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides {
                catalog_identity: Some(ManualCatalogIdentity::CatalogWork {
                    work_code: "RJ01".to_owned(),
                }),
                ..InstallationOverrides::default()
            },
            discovered_at: "2026-11-21T00:00:00Z".to_owned(),
            updated_at: "2026-11-21T00:00:00Z".to_owned(),
        };
        (
            CheatService::new(
                Arc::new(Installations(installation)),
                Arc::new(NotPrepared),
                records.clone(),
                folder.clone(),
                Arc::new(Sheets(sheet)),
                Arc::new(Saves {
                    folder: folder.clone(),
                    fails: false,
                }),
            ),
            records,
        )
    }

    #[test]
    fn offers_the_works_sheet_for_the_game_found() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let view = service(&folder, Some(sheet())).0.read(&id()).unwrap();
        assert!(view.available);
        assert!(!view.on);
        assert_eq!(view.tested[0].label(), "1.11");
        assert_eq!(view.installed, None);
        assert_eq!((view.revision, view.sheets_checked_at), (1, None));
        assert_eq!(
            view.cheats
                .iter()
                .map(|cheat| (cheat.id.as_str(), cheat.on, cheat.changes_save))
                .collect::<Vec<_>>(),
            [("max_money", false, true), ("no_damage", false, false)]
        );
        assert!(view.cheats.iter().all(|cheat| cheat.standard));
        assert!(view.cheats[0].name.is_empty());
        assert_eq!(view.cheats[1].name["en"], "Unhurt");

        let mut with_gallery = sheet();
        with_gallery.cheats.push(Cheat {
            id: "gallery".to_owned(),
            name: BTreeMap::new(),
            effect: CheatEffect::Variables {
                from: 501,
                to: 564,
                below: 1,
                value: 2,
            },
        });
        let view = service(&folder, Some(with_gallery)).0.read(&id()).unwrap();
        assert_eq!(
            view.cheats
                .iter()
                .map(|cheat| cheat.standard)
                .collect::<Vec<_>>(),
            [true, true, false]
        );
    }

    #[test]
    fn offers_the_standard_cheats_for_a_game_without_a_sheet_for_its_engine() {
        let mut for_another_engine = sheet();
        for_another_engine.engines = vec![GameEngine::RpgMakerVxAce];
        for sheet in [None, Some(for_another_engine)] {
            let folder = Folder::of(Some(GameEngine::RpgMakerMz));
            let (service, records) = service(&folder, sheet);
            let view = service.read(&id()).unwrap();
            assert!(view.available && !view.on);
            assert_eq!((view.revision, view.tested.len()), (0, 0));
            assert_eq!(
                view.cheats
                    .iter()
                    .map(|cheat| (cheat.id.as_str(), cheat.changes_save, cheat.standard))
                    .collect::<Vec<_>>(),
                [
                    ("max_money", true, true),
                    ("max_level", true, true),
                    ("no_damage", false, true),
                    ("no_encounters", false, true),
                ]
            );

            assert!(service.turn_on(&id(), "now".to_owned()).unwrap().on);
            folder.calls();
            let view = service.set(&id(), "max_level", true).unwrap();
            assert_eq!(folder.calls(), ["state 4 on [max_level]"]);
            assert!(view.cheats[1].on);
            assert!(matches!(
                service.set(&id(), "gallery", true),
                Err(CheatError::UnknownCheat(_))
            ));
            assert_eq!(records.0.lock().unwrap().clone().unwrap().on, ["max_level"]);
        }
    }

    #[test]
    fn offers_nothing_for_a_game_the_launcher_has_no_script_for() {
        for engine in [Some(GameEngine::RpgMakerVxAce), None] {
            let folder = Folder::of(engine);
            let (service, _) = service(&folder, Some(sheet()));
            let view = service.read(&id()).unwrap();
            assert!(!view.available);
            assert!(view.cheats.is_empty());
            assert!(matches!(
                service.turn_on(&id(), "now".to_owned()),
                Err(CheatError::NoCheats)
            ));
            assert!(
                !folder
                    .calls()
                    .iter()
                    .any(|call| call.starts_with("install"))
            );
        }
    }

    #[test]
    fn turning_on_backs_up_the_saves_before_the_script_goes_in() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (service, records) = service(&folder, Some(sheet()));

        let view = service
            .turn_on(&id(), "2026-11-21T12:40:00Z".to_owned())
            .unwrap();

        assert_eq!(
            folder.calls(),
            [
                "back up saves 2026-11-21T12:40:00Z",
                "install /library/RJ01",
                "state 2 on []"
            ]
        );
        assert!(view.on);
        let record = records.0.lock().unwrap().clone().unwrap();
        assert!(record.enabled);
        assert_eq!(record.plugin, "script-1");
        assert_eq!(record.changes.len(), 1);

        service.turn_on(&id(), "later".to_owned()).unwrap();
        assert!(folder.calls().is_empty());
    }

    #[test]
    fn a_switch_is_recorded_and_written_for_the_running_game() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (service, records) = service(&folder, Some(sheet()));
        assert!(matches!(
            service.set(&id(), "max_money", true),
            Err(CheatError::NotOn)
        ));
        service.turn_on(&id(), "now".to_owned()).unwrap();
        folder.calls();

        let view = service.set(&id(), "no_damage", true).unwrap();
        assert_eq!(folder.calls(), ["state 2 on [no_damage]"]);
        assert!(view.cheats[1].on);
        service.set(&id(), "max_money", true).unwrap();
        service.set(&id(), "no_damage", false).unwrap();
        assert_eq!(
            folder.calls(),
            ["state 2 on [max_money no_damage]", "state 2 on [max_money]"]
        );
        assert_eq!(records.0.lock().unwrap().clone().unwrap().on, ["max_money"]);
        assert!(matches!(
            service.set(&id(), "fly", true),
            Err(CheatError::UnknownCheat(cheat)) if cheat == "fly"
        ));
    }

    #[test]
    fn turning_off_takes_the_script_out() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (service, records) = service(&folder, Some(sheet()));
        service.turn_on(&id(), "first".to_owned()).unwrap();
        service.set(&id(), "max_money", true).unwrap();
        folder.calls();

        let view = service.turn_off(&id()).unwrap();

        assert_eq!(folder.calls(), ["remove"]);
        assert!(view.available && !view.on);
        assert!(view.cheats.iter().all(|cheat| !cheat.on));
        let record = records.0.lock().unwrap().clone().unwrap();
        assert!(!record.enabled && record.on.is_empty() && record.changes.is_empty());

        // Turning on again backs the saves up again.
        service.turn_on(&id(), "second".to_owned()).unwrap();
        assert_eq!(folder.calls()[0], "back up saves second");
    }

    #[test]
    fn the_script_stays_out_when_the_saves_cannot_be_backed_up() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (mut service, records) = service(&folder, Some(sheet()));
        service.saves = Arc::new(Saves {
            folder: folder.clone(),
            fails: true,
        });

        assert!(matches!(
            service.turn_on(&id(), "now".to_owned()),
            Err(CheatError::Saves(_))
        ));
        assert!(folder.calls().is_empty());
        assert!(records.0.lock().unwrap().is_none());
    }

    #[test]
    fn a_start_brings_the_script_up_to_date_and_drops_cheats_the_sheet_lost() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (first, records) = service(&folder, Some(sheet()));
        first.refresh(&id()).unwrap();
        assert!(folder.calls().is_empty());
        first.turn_on(&id(), "now".to_owned()).unwrap();
        first.set(&id(), "max_money", true).unwrap();
        first.set(&id(), "no_damage", true).unwrap();
        folder.calls();

        first.refresh(&id()).unwrap();
        assert_eq!(
            folder.calls(),
            ["install /library/RJ01", "state 2 on [max_money no_damage]"]
        );

        let mut shorter = sheet();
        shorter.cheats.remove(0);
        let (later, later_records) = service(&folder, Some(shorter));
        *later_records.0.lock().unwrap() = records.0.lock().unwrap().clone();
        later.refresh(&id()).unwrap();
        assert_eq!(
            folder.calls(),
            ["install /library/RJ01", "state 1 on [no_damage]"]
        );
        assert_eq!(
            later_records.0.lock().unwrap().clone().unwrap().on,
            ["no_damage"]
        );
    }

    #[test]
    fn a_game_on_the_standard_cheats_follows_a_sheet_that_comes_later() {
        let folder = Folder::of(Some(GameEngine::RpgMakerMz));
        let (first, records) = service(&folder, None);
        first.turn_on(&id(), "now".to_owned()).unwrap();
        first.set(&id(), "max_level", true).unwrap();
        first.set(&id(), "no_damage", true).unwrap();
        folder.calls();

        let (later, later_records) = service(&folder, Some(sheet()));
        *later_records.0.lock().unwrap() = records.0.lock().unwrap().clone();
        later.refresh(&id()).unwrap();
        assert_eq!(
            folder.calls(),
            ["install /library/RJ01", "state 2 on [no_damage]"]
        );
        let view = later.read(&id()).unwrap();
        assert_eq!((view.on, view.revision), (true, 1));
        assert_eq!(
            later_records.0.lock().unwrap().clone().unwrap().on,
            ["no_damage"]
        );
    }
}

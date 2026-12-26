//! Puts an add-on into a copy of its game with the launcher's own service,
//! checks the game, takes the add-on out again and compares the game's
//! folder byte for byte with what it was (ADR 0120). Once with the game as
//! it is, and once more with translation on when the launcher translates it.
//!
//! ```text
//! addon_trial <empty folder> <add-on folder> <game folder> <start program> [<folder of the next version>]
//! ```
//!
//! With a next version, it puts the add-on into the game, plays from the
//! other folder as after an update or a repair, and says whether the add-on
//! went back by itself.
//!
//! It writes into the game's folders and beside them: give it copies.

#[path = "support/library.rs"]
mod library;

use std::{fs, path::Path, process::ExitCode, sync::Arc, time::Instant};

use dla_application::{
    addon_layers::{AddonLayerError, AddonLayerParts, AddonLayerService, LayerAsides},
    addons::{AddonPlaceTools, AddonService},
    cheats::{CheatError, CheatService, CheatSheets, SavesBeforeCheats},
    game_translation::GameTranslationService,
    maintenance::LibraryMaintenanceService,
    package_preparation::PackagePreparationStore,
    translation::TranslationService,
    translation_and_cheats::TranslationAndCheats,
};
use dla_archive::{
    DesktopAddonFiles, DesktopAddonFolders, DesktopLibraryMaintenance, DesktopPackageInstaller,
    DesktopPackageManifestReader,
};
use dla_domain::{
    cheat::CheatSheet,
    installation::{InstallationId, RelativePath},
    package::PackageLaunchCandidate,
};
use dla_game_translation::{DesktopCheatFolder, DesktopGameFolder};
use dla_sqlite::{SqliteLibraryStore, SqliteTranslationStore};
use sha2::{Digest, Sha256};

use library::{Catalog, NOW, NoMarks, add, differences, id, snapshot};

const USAGE: &str = "addon_trial <empty folder> <add-on folder> <game folder> <start program> [<folder of the next version>]";
const GAME: &str = "RJ10000001";
const ADDON: &str = "RJ10000002";
const LATER: &str = "2026-12-21T00:00:00Z";
const OPERATIONS: [&str; 2] = [
    "00000000-0000-4000-8000-0000000000a1",
    "00000000-0000-4000-8000-0000000000a2",
];

struct Nothing;

impl CheatSheets for Nothing {
    fn sheet(&self, _: &str) -> Option<CheatSheet> {
        None
    }
}

impl SavesBeforeCheats for Nothing {
    fn back_up(&self, _: &InstallationId, _: &str) -> Result<(), CheatError> {
        Ok(())
    }
}

fn trial(
    work: &str,
    addon: &str,
    game: &str,
    start: &str,
    next: Option<&str>,
) -> Result<bool, String> {
    let work = Path::new(work);
    let marker = Path::new(game).join(".dla-installation.json");
    fs::write(
        &marker,
        format!(
            r#"{{"operationId":"trial","installationId":"{}","installedFileCount":0,"installedBytes":0}}"#,
            id(GAME).0
        ),
    )
    .map_err(|error| error.to_string())?;
    let store = Arc::new(
        SqliteLibraryStore::open(&work.join("library.sqlite"))
            .map_err(|error| error.to_string())?,
    );
    add(&store, GAME, game, Some(start), None)?;
    add(&store, ADDON, addon, None, None)?;
    let translations = Arc::new(TranslationService::new(Arc::new(
        SqliteTranslationStore::open(&work.join("translations.sqlite"))
            .map_err(|error| error.to_string())?,
    )));
    let translation = Arc::new(GameTranslationService::new(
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
        Arc::new(Nothing),
        Arc::new(Nothing),
    ));
    let around = Arc::new(TranslationAndCheats::new(translation.clone(), cheats));
    let catalog = Arc::new(Catalog {
        addon: ADDON.to_owned(),
        base: GAME.to_owned(),
    });
    let addons = AddonService::new(
        catalog.clone(),
        catalog.clone(),
        store.clone(),
        store.clone(),
    )
    .with_place_tools(AddonPlaceTools {
        folders: Arc::new(DesktopAddonFolders::new()),
        launcher_changes: store.clone(),
        packed_games: Arc::new(DesktopGameFolder::new()),
    });
    let service = AddonLayerService::new(AddonLayerParts {
        addons: Arc::new(addons),
        installations: store.clone(),
        preparations: store.clone(),
        store: store.clone(),
        fixes: store.clone(),
        files: Arc::new(DesktopAddonFiles::new()),
        marks: Arc::new(NoMarks),
        catalog,
    })
    .with_changes_around(around.clone());
    let maintenance = LibraryMaintenanceService::new(
        store.clone(),
        store.clone(),
        store.clone(),
        store.clone(),
        Arc::new(DesktopLibraryMaintenance::new()),
        Arc::new(DesktopPackageManifestReader::new()),
        Arc::new(DesktopPackageInstaller::new()),
    )
    .with_launcher_changes(store.clone())
    .with_fixes(Arc::new(LayerAsides::new(
        store.clone(),
        Arc::new(DesktopAddonFiles::new()),
    )));
    let verify = || {
        maintenance
            .verify(&id(GAME), NOW.to_owned())
            .map(|report| {
                format!(
                    "{:?} ({} of {} files)",
                    report.state, report.present_files, report.expected_files
                )
            })
            .map_err(|error| error.to_string())
    };

    if let Some(next) = next {
        return after_an_update(&store, &service, &verify, game, next, start);
    }
    let library = Path::new(game).parent().ok_or("the game has no parent")?;
    let before = snapshot(library)?;
    println!("before: {} entries, {}", before.len(), verify()?);
    let mut exact = true;
    for (translated, operation) in [false, true].into_iter().zip(OPERATIONS) {
        if translated {
            if let Err(error) = translation.turn_on(&id(GAME), NOW.to_owned()) {
                println!("translation: not for this game ({error})");
                break;
            }
            println!("translation on: {}", verify()?);
        }
        let view = service
            .read(&id(ADDON))
            .map_err(|error| error.to_string())?;
        println!(
            "card: {:?}, adds {}, replaces {}",
            view.state, view.adds, view.replaces
        );
        let asked = Instant::now();
        let end = service.install(&id(ADDON), true, operation, NOW, &|_, _, _| {});
        end.result.map_err(|error| format!("install: {error}"))?;
        println!(
            "installed in {:?}, turned off {:?}: {} entries differ, {}",
            asked.elapsed(),
            end.turned_off,
            differences(&before, &snapshot(library)?),
            verify()?
        );
        let asked = Instant::now();
        let end = service.remove(operation, NOW, &|_, _, _| {});
        let undone = end.result.map_err(|error| format!("remove: {error}"))?;
        println!(
            "removed in {:?}, {undone:?}, turned off {:?}",
            asked.elapsed(),
            end.turned_off
        );
        if translated {
            around
                .take_out(&id(GAME), NOW)
                .map_err(|error| error.to_string())?;
        }
        let left = snapshot(library)?;
        for (path, value) in &left {
            if before.get(path) != Some(value) {
                println!("  {path}: {:?} is now {value}", before.get(path));
            }
        }
        let after = differences(&before, &left);
        println!("after: {after} entries differ, {}", verify()?);
        exact &= after == 0;
    }
    Ok(exact)
}

/// Puts the add-on into `game`, plays from the folder `next` from then on,
/// as an update leaves it, and says whether the add-on went back by itself.
/// `next` must then be as it was with exactly the add-on's files over it,
/// or as it was.
fn after_an_update(
    store: &SqliteLibraryStore,
    service: &AddonLayerService,
    verify: &dyn Fn() -> Result<String, String>,
    game: &str,
    next: &str,
    start: &str,
) -> Result<bool, String> {
    let text = |error: AddonLayerError| error.to_string();
    let before = snapshot(Path::new(game))?;
    let end = service.install(&id(ADDON), true, OPERATIONS[0], NOW, &|_, _, _| {});
    end.result.map_err(text)?;
    println!("in the version before: {}", verify()?);
    let remembered = service.remember(&id(GAME)).map_err(text)?;
    let layer = remembered.first().ok_or("the add-on is not remembered")?;

    let fresh = snapshot(Path::new(next))?;
    let mut package = store
        .read_prepared_package(&id(GAME))
        .map_err(|error| error.to_string())?
        .ok_or("the game has no package")?;
    let files = fresh.iter().filter(|(path, value)| {
        !value.starts_with("Permissions") && !path.ends_with(".dla-installation.json")
    });
    let sizes = files
        .filter_map(|(_, value)| value.split(' ').next()?.parse::<u64>().ok())
        .collect::<Vec<_>>();
    package.destination_root = next.to_owned();
    package.installed_file_count = sizes.len() as u64;
    package.installed_bytes = sizes.iter().sum();
    package.prepared_at = LATER.to_owned();
    package.preferred_action = Some(PackageLaunchCandidate {
        relative_path: RelativePath::parse(start).map_err(|error| error.to_string())?,
        ..package.preferred_action.ok_or("the game has no start")?
    });
    store
        .save_prepared_package(&package)
        .map_err(|error| error.to_string())?;
    service.replaced(&id(GAME), game).map_err(text)?;
    let asked = Instant::now();
    let end = service.put_back(&id(GAME), &remembered, LATER, &|| OPERATIONS[1].to_owned());
    let ended = end.result.map_err(text)?;
    let took = asked.elapsed();
    let now = snapshot(Path::new(next))?;
    let differ = differences(&fresh, &now);
    println!("after the switch: {}", verify()?);
    let Some(Ok(operation)) = ended.first().map(|one| &one.result) else {
        println!("stays out in {took:?}: {ended:?}; {differ} entries differ from the new version");
        return Ok(differ == 0);
    };
    let mut exact = true;
    for file in &layer.files {
        let path = Path::new(next).join(file.path.as_str());
        if let Some(written) = file.written() {
            let content = fs::read(&path).map_err(|error| error.to_string())?;
            exact &= hex::encode(Sha256::digest(content)) == written.sha256;
        } else {
            exact &= path.is_dir();
        }
    }
    let moved = layer.moved().len();
    exact &= differ == moved;
    println!(
        "back in {took:?}: {differ} entries differ from the new version, {moved} are the add-on's, each with its content: {exact}"
    );
    let end = service.remove(operation, LATER, &|_, _, _| {});
    end.result.map_err(text)?;
    let left = differences(&fresh, &snapshot(Path::new(next))?);
    println!("taken out: {left} entries differ from the new version");
    let old = differences(&before, &snapshot(Path::new(game))?);
    println!(
        "the folder of the version before keeps the add-on: {} entries differ",
        old
    );
    Ok(exact && left == 0)
}

fn main() -> ExitCode {
    let arguments = std::env::args().skip(1).collect::<Vec<_>>();
    let done = match arguments.as_slice() {
        [work, addon, game, start] => trial(work, addon, game, start, None),
        [work, addon, game, start, next] => trial(work, addon, game, start, Some(next)),
        _ => Err(USAGE.to_owned()),
    };
    match done {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

//! The places of add-ons in their base games (ADR 0120, ADR 0121): what the
//! launcher says of installed ones, and the tool for writing the published
//! places it cannot find itself. `shared/addon-places/README.md` tells the
//! writer how.
//!
//! ```text
//! addon_places propose <add-on> <catalog.sqlite> [--start <program>] [--from <part>] [--into <folder>] [--places <shared/addon-places>]
//! addon_places check <entry.json> <add-on folder> <game folder> [--start <program>] [--day <version day>]
//! addon_places pack [--places <shared/addon-places>]
//! addon_places stale <catalog.sqlite> [--places <shared/addon-places>]
//! addon_places library <library.sqlite> <catalog.sqlite>
//! addon_places folders <add-on folder> <game folder> <start program>
//! ```
//!
//! `propose` reads the file lists of the add-on and of its base, says what
//! the add-on looks like and why, prints every file that would go in, and
//! writes a draft into `works/`. After reading the add-on's readme, `--from`
//! and `--into` say the place where the lists do not tell it.
//!
//! `check` copies both folders to a temporary one (`TMPDIR`), puts the
//! add-on in with the launcher's own code, compares, takes it out, compares
//! byte for byte, and notes the passed check beside the entry. It ends with
//! status 1 when the entry did not pass.
//!
//! `pack` writes `places.json`, the one file the launcher is built with and
//! fetches, and refuses an entry without a passed check for each of its
//! days. `stale` lists the entries whose add-on or base has a release they
//! do not name, with status 1 when there is one.
//!
//! `library` asks the launcher's own service about every add-on of a
//! library; it knows no published start correction or place. `folders` asks
//! the rule about two folders, with the program Play starts from the game's
//! (`Game.exe`), and knows no file the launcher changed.
//!
//! Opening a database brings it up to date, so give copies.

#[path = "support/library.rs"]
mod library;
#[path = "support/places.rs"]
mod places;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::Arc,
    time::Instant,
};

use dla_application::addons::{AddonFolders, AddonPlace, AddonPlaceTools, AddonService};
use dla_archive::DesktopAddonFolders;
use dla_domain::{addon_place::place_addon, installation::RelativePath};
use dla_game_translation::DesktopGameFolder;
use dla_sqlite::{SqliteCatalogStore, SqliteLibraryStore};

const USAGE: &str = "addon_places propose <add-on> <catalog.sqlite> [--start <program>] [--from <part>] [--into <folder>] [--places <shared/addon-places>]
addon_places check <entry.json> <add-on folder> <game folder> [--start <program>] [--day <version day>]
addon_places pack [--places <shared/addon-places>]
addon_places stale <catalog.sqlite> [--places <shared/addon-places>]
addon_places library <library.sqlite> <catalog.sqlite>
addon_places folders <add-on folder> <game folder> <start program>";

fn catalog(path: &str) -> Result<SqliteCatalogStore, String> {
    SqliteCatalogStore::open_existing(Path::new(path)).map_err(|error| error.to_string())
}

/// Takes `--name <value>` out of `arguments`.
fn option(arguments: &mut Vec<String>, name: &str) -> Result<Option<String>, String> {
    let Some(at) = arguments.iter().position(|argument| argument == name) else {
        return Ok(None);
    };
    if at + 1 == arguments.len() {
        return Err(format!("{name} needs a value"));
    }
    arguments.remove(at);
    Ok(Some(arguments.remove(at)))
}

fn of_library(library: &str, catalog: &str) -> Result<(), String> {
    let library =
        Arc::new(SqliteLibraryStore::open(Path::new(library)).map_err(|error| format!("{error}"))?);
    let catalog = Arc::new(self::catalog(catalog)?);
    let service = AddonService::new(catalog.clone(), catalog, library.clone(), library.clone())
        .with_place_tools(AddonPlaceTools {
            folders: Arc::new(DesktopAddonFolders::new()),
            launcher_changes: library,
            packed_games: Arc::new(DesktopGameFolder::new()),
        });
    for addon in service.library().map_err(|error| error.to_string())? {
        let asked = Instant::now();
        let place = match service.place(&addon.installation_id) {
            Ok(AddonPlace::NotPlaced { reason }) => format!("not placed: {reason:?}"),
            Ok(place) => format!("{place:?}"),
            Err(error) => format!("error: {error}"),
        };
        println!(
            "{} -> {} [{}] {:?}  {place}",
            addon.work_code,
            addon.base.code,
            addon.base.relation_type,
            asked.elapsed()
        );
    }
    Ok(())
}

fn folders(addon: &str, game: &str, start: &str) -> Result<(), String> {
    let start = RelativePath::parse(start).map_err(|error| error.to_string())?;
    let folders = DesktopAddonFolders::new();
    let asked = Instant::now();
    let (from, to) = (folders.entries(addon)?, folders.entries(game)?);
    match place_addon(&start, &from, &to, &[]) {
        Ok(place) => println!(
            "{:?}  {} files, {} replaced, copy {:?} from {:?} into {:?}, spelled alike: {}",
            asked.elapsed(),
            place.files.len(),
            place.replaces(),
            place
                .items
                .iter()
                .map(|item| item.name.as_str())
                .collect::<Vec<_>>(),
            place.copy_from,
            place.copy_into,
            place.spelled_alike
        ),
        Err(refusal) => println!("{:?}  not placed: {refusal:?}", asked.elapsed()),
    }
    Ok(())
}

fn run(mut arguments: Vec<String>) -> Result<bool, String> {
    let mut asked = |name| option(&mut arguments, name);
    let (start, from, into) = (asked("--start")?, asked("--from")?, asked("--into")?);
    let (day, folder) = (asked("--day")?, asked("--places")?);
    let folder = folder.map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/addon-places"),
        PathBuf::from,
    );
    let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    let told = |(sound, lines): (bool, String)| {
        print!("{lines}");
        sound
    };
    match arguments.as_slice() {
        ["propose", addon, catalog] => {
            let said = places::Told {
                start: start.as_deref(),
                from: from.as_deref(),
                into: into.as_deref(),
            };
            let lines = places::propose(&self::catalog(catalog)?, addon, &said, &folder)?;
            Ok(told((true, lines)))
        }
        ["check", entry, addon, game] => places::check(
            Path::new(entry),
            Path::new(addon),
            Path::new(game),
            start.as_deref(),
            day.as_deref(),
        )
        .map(told),
        ["pack"] => places::pack(&folder).map(|lines| told((true, lines))),
        ["stale", catalog] => places::stale(&self::catalog(catalog)?, &folder).map(told),
        ["library", path, catalog] => of_library(path, catalog).map(|()| true),
        ["folders", addon, game, start] => folders(addon, game, start).map(|()| true),
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1).collect()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

//! Cheat sheets: for writing a work's sheet and publishing the sheets.
//!
//! ```text
//! cheat_sheet scan [--all] <game folder> [<work> [<day>]]
//! cheat_sheet check <sheet.json> <game folder>
//! cheat_sheet pack <shared/cheats>
//! cheat_sheet published [<address>]
//! ```
//!
//! `scan` reads an RPG Maker MV or MZ game's data and prints what a cheat
//! could be about: the party and its levels, the maps with random battles,
//! the plugins, and how events, scripts and plugin settings use the game's
//! variables and switches. Ids in a row that are named alike come as one
//! group; of the others, only those a name or a use points to (`--all`
//! lists every one). It ends with a first sheet for `<work>`, holding the
//! cheats every game of the engine takes. `<day>` is the day this version
//! of the game came out (`2026-11-12`, as the catalog has it): a sheet
//! names the versions it was tried on by that day.
//!
//! `check` reads a work's sheet against the game: what its variables are
//! called there, and what the sheet cannot do in that game. It ends with
//! status 1 when it found such a problem.
//!
//! `pack` writes `<shared/cheats>/sheets.json`, the one file the launcher
//! is built with and fetches, from the work files in `<shared/cheats>/works`.
//! Raise a sheet's `revision` with each change: of the sheet it was built
//! with and a fetched one, the launcher uses the later revision.
//!
//! `published` fetches the sheets from where launchers fetch them (or from
//! `<address>`) and lists each work's revision and cheats, to see that a
//! push arrived.

use std::{fs, path::Path, process::ExitCode};

use dla_application::cheat_sheets::{CheatSheetSource, read_exact};
use dla_domain::cheat::CheatSheet;
use dla_game_translation::{
    PUBLISHED_CHEAT_SHEETS, PublishedCheatSheets, cheat_scan, pack_cheat_sheets,
};

const USAGE: &str = "cheat_sheet scan [--all] <game folder> [<work> [<day>]]\ncheat_sheet check <sheet.json> <game folder>\ncheat_sheet pack <shared/cheats>\ncheat_sheet published [<address>]";

fn run(arguments: &[String]) -> Result<bool, String> {
    let arguments = arguments.iter().map(String::as_str).collect::<Vec<_>>();
    match arguments.as_slice() {
        ["scan", rest @ ..] => {
            let all = rest.first() == Some(&"--all");
            let (folder, work, day) = match &rest[usize::from(all)..] {
                [folder] => (*folder, "RJ000000", None),
                [folder, work] => (*folder, *work, None),
                [folder, work, day] => (*folder, *work, Some(*day)),
                _ => return Err(USAGE.to_owned()),
            };
            let scan = cheat_scan::scan(folder)?;
            print!("{}", cheat_scan::report(&scan, all));
            let sheet = serde_json::to_string_pretty(&cheat_scan::draft(&scan, work, day))
                .map_err(|error| error.to_string())?;
            println!("\nA first sheet:\n{sheet}");
            if day.is_none() {
                println!("It names no tested version: give the day this version came out.");
            }
            Ok(true)
        }
        ["check", sheet, folder] => {
            let text = fs::read_to_string(sheet).map_err(|error| format!("{sheet}: {error}"))?;
            let sheet = serde_json::from_str::<CheatSheet>(&text)
                .map_err(|error| format!("{sheet}: {error}"))?;
            let lines = cheat_scan::check(&sheet, &cheat_scan::scan(folder)?);
            for line in &lines {
                println!("{line}");
            }
            let sound = !lines.iter().any(|line| line.starts_with("PROBLEM"));
            if sound {
                println!("The sheet fits the game.");
            }
            Ok(sound)
        }
        ["pack", folder] => {
            let folder = Path::new(folder);
            let published = pack_cheat_sheets(&folder.join("works"))?;
            let file = folder.join("sheets.json");
            fs::write(&file, &published).map_err(|error| format!("{}: {error}", file.display()))?;
            println!(
                "{}: {} sheets",
                file.display(),
                published.lines().count().saturating_sub(2)
            );
            Ok(true)
        }
        ["published", rest @ ..] if rest.len() <= 1 => {
            let address = rest.first().copied().unwrap_or(PUBLISHED_CHEAT_SHEETS);
            let published = PublishedCheatSheets::at(address)
                .fetch()
                .map_err(|error| format!("{address}: {error}"))?;
            for sheet in read_exact(&published)? {
                let cheats = sheet
                    .cheats
                    .iter()
                    .map(|cheat| cheat.id.as_str())
                    .collect::<Vec<_>>();
                println!(
                    "{} revision {}: {}",
                    sheet.work,
                    sheet.revision,
                    cheats.join(" ")
                );
            }
            Ok(true)
        }
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

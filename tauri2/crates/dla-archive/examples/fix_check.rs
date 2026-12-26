//! Whether the launcher would apply a fix to an installed game, and where
//! each of its files would go (ADR 0094). It reads and writes nothing else.
//!
//! ```text
//! fix_check <letter folder> <game folder> <start program>
//! ```
//!
//! `<letter folder>` holds a fix's `manifest.json` and the zip it names, as
//! uploaded to `<WORK>/fixes/<day>/<LETTER>/`. `<game folder>` is the folder
//! the game is played from, and `<start program>` the program Play starts,
//! from that folder (`Game.exe`). The tool checks the manifest and the zip
//! as the launcher does after downloading them, looks for the seller's
//! activation layer on the start program and on every file the fix would
//! replace, and works out where the zip's files go. It does not know the
//! files the launcher's translation or cheats added to the game: run it on
//! a game with both off.
//!
//! It ends with status 0 when the launcher would apply the fix, 1 when it
//! would not, and 2 when something could not be read.

use std::{fs, path::Path, process::ExitCode};

use dla_application::fixes::{
    FixDecline, FixFiles, FixMarks, GameFileMoves, place, read_fix_manifest,
};
use dla_archive::DesktopFixFiles;
use dla_domain::installation::RelativePath;
use dla_launch::DesktopFixMarks;

const USAGE: &str = "fix_check <letter folder> <game folder> <start program>";
const MAX_MANIFEST_BYTES: u64 = 2 * 1024 * 1024;

fn run(arguments: &[String]) -> Result<Result<(), FixDecline>, String> {
    let [letter, game, start] = arguments else {
        return Err(USAGE.to_owned());
    };
    let letter = Path::new(letter);
    let manifest_file = letter.join("manifest.json");
    let size = fs::metadata(&manifest_file)
        .map_err(|error| format!("{}: {error}", manifest_file.display()))?
        .len();
    if size > MAX_MANIFEST_BYTES {
        return Err("manifest.json is larger than the launcher reads".to_owned());
    }
    let manifest = fs::read(&manifest_file)
        .map_err(|error| format!("{}: {error}", manifest_file.display()))
        .and_then(|bytes| read_fix_manifest(&bytes))?;
    let zip_file = letter.join(&manifest.name);
    let zip = fs::read(&zip_file).map_err(|error| format!("{}: {error}", zip_file.display()))?;
    if !manifest.matches(&zip) {
        return Err(format!("{} does not match manifest.json", manifest.name));
    }
    println!(
        "Zip: {}, {} bytes, size and SHA-256 match manifest.json",
        manifest.name,
        zip.len()
    );

    let start = RelativePath::parse(start.replace('\\', "/"))
        .map_err(|error| format!("{start}: {error}"))?;
    let files = DesktopFixFiles::new();
    let marks = DesktopFixMarks::new();
    let unmarked = |path: &RelativePath| match marks.marked(game, path) {
        Ok(false) => Ok(()),
        Ok(true) | Err(_) => Err(FixDecline::Marked(path.clone())),
    };
    if let Err(decline) = unmarked(&start) {
        return Ok(Err(decline));
    }
    let zip_files = match files.read_zip(&zip) {
        Ok(zip_files) => zip_files,
        Err(reason) => return Ok(Err(FixDecline::Zip(reason))),
    };
    let installed = files
        .installed(game)
        .map_err(|error| format!("{game}: {error}"))?;
    let placement = match place(&start, &zip_files, &installed, &[]) {
        Ok(placement) => placement,
        Err(decline) => return Ok(Err(decline)),
    };
    for file in placement.replaced() {
        if let Err(decline) = unmarked(&file.to) {
            return Ok(Err(decline));
        }
    }
    println!(
        "The zip's top goes to: {}",
        placement
            .base
            .as_ref()
            .map_or("the game folder", RelativePath::as_str)
    );
    for file in &placement.files {
        let action = if file.replaces { "replace" } else { "add" };
        println!("  {action:<7} {}  <-  {}", file.to, file.from);
    }
    Ok(Ok(()))
}

fn main() -> ExitCode {
    match run(&std::env::args().skip(1).collect::<Vec<_>>()) {
        Ok(Ok(())) => {
            println!("Result: the launcher would apply this fix. Nothing was changed.");
            ExitCode::SUCCESS
        }
        Ok(Err(decline)) => {
            println!("Result: the launcher would not apply this fix: {decline}");
            ExitCode::FAILURE
        }
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(2)
        }
    }
}

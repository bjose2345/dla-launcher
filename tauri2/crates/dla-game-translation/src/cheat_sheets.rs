//! The cheat sheets as files: the published file the launcher is built
//! with, the launcher's copy of the one it last fetched, the place the
//! sheets are published, and the work files the published file is made of.

use std::path::{Path, PathBuf};

use dla_application::{
    cheat_sheets::{CheatSheetCache, CheatSheetSource, publish},
    cheats::CheatError,
};
use dla_domain::cheat::CheatSheet;

use crate::published::{KeptFile, PublishedFile, work_files};

/// The published file as it was when the launcher was built.
pub const BUILT_IN_CHEAT_SHEETS: &str = include_str!("../../../../shared/cheats/sheets.json");

/// The published file in the launcher's public repository.
pub const PUBLISHED_CHEAT_SHEETS: &str =
    "https://raw.githubusercontent.com/bjose2345/dla-launcher/main/shared/cheats/sheets.json";

pub struct CheatSheetFile(KeptFile);

impl CheatSheetFile {
    pub fn new(path: PathBuf) -> Self {
        Self(KeptFile::new(path))
    }
}

impl CheatSheetCache for CheatSheetFile {
    fn read(&self) -> Result<Option<String>, CheatError> {
        self.0.read().map_err(CheatError::persistence)
    }

    fn write(&self, published: &str) -> Result<(), CheatError> {
        self.0.write(published).map_err(CheatError::persistence)
    }
}

pub struct PublishedCheatSheets(PublishedFile);

impl PublishedCheatSheets {
    pub fn at(url: &str) -> Self {
        Self(PublishedFile::at(url))
    }
}

impl CheatSheetSource for PublishedCheatSheets {
    fn fetch(&self) -> Result<String, CheatError> {
        self.0.fetch().map_err(CheatError::Sheets)
    }
}

/// The published file for the work files in `works`, each named by its
/// work (`<work code>.json`).
pub fn pack_cheat_sheets(works: &Path) -> Result<String, String> {
    let sheets = work_files::<CheatSheet>(works, "the sheet")?;
    publish(
        &sheets
            .into_iter()
            .map(|(_, sheet)| sheet)
            .collect::<Vec<_>>(),
    )
}

#[cfg(test)]
mod tests {
    use std::fs;

    use dla_application::{
        cheat_sheets::{CheatSheetShelf, read_exact},
        cheats::CheatSheets,
    };
    use dla_domain::game_engine::GameEngine;
    use tempfile::tempdir;

    use super::*;
    use crate::published::tests::site;

    fn works() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/cheats/works")
    }

    #[test]
    fn the_file_the_launcher_is_built_with_is_made_of_the_work_files() {
        assert_eq!(
            pack_cheat_sheets(&works()).unwrap(),
            // A checkout on Windows may give the file CRLF line ends.
            BUILT_IN_CHEAT_SHEETS.replace("\r\n", "\n"),
            "run the cheat_sheet tool's pack to write shared/cheats/sheets.json again"
        );

        let sheets = read_exact(BUILT_IN_CHEAT_SHEETS).unwrap();
        let sheet = sheets
            .iter()
            .find(|sheet| sheet.work == "RJ01641149")
            .unwrap();
        assert_eq!(sheet.engines, [GameEngine::RpgMakerMz]);
        assert_eq!(
            sheet
                .cheats
                .iter()
                .map(|cheat| cheat.id.as_str())
                .collect::<Vec<_>>(),
            [
                "max_money",
                "max_level",
                "no_damage",
                "no_encounters",
                "gallery"
            ]
        );
    }

    #[test]
    fn a_work_file_under_another_works_name_is_refused() {
        let folder = tempdir().unwrap();
        fs::copy(
            works().join("RJ01641149.json"),
            folder.path().join("RJ01641149.json"),
        )
        .unwrap();
        fs::write(folder.path().join("notes.txt"), "not a sheet").unwrap();
        assert!(pack_cheat_sheets(folder.path()).is_ok());

        fs::copy(
            works().join("RJ01641149.json"),
            folder.path().join("RJ000001.json"),
        )
        .unwrap();
        assert!(
            pack_cheat_sheets(folder.path())
                .unwrap_err()
                .contains("the sheet is for RJ01641149")
        );
    }

    #[test]
    fn fetches_the_published_sheets_and_keeps_them_for_the_next_start() {
        // A later revision of one work's sheet, with a cheat fewer.
        let later = BUILT_IN_CHEAT_SHEETS
            .lines()
            .map(|line| match line.contains(r#""work":"RJ01641149""#) {
                true => line.replace(r#""revision":1"#, r#""revision":2"#).replace(
                    r#"{"id":"no_encounters","effect":{"type":"no_encounters"}},"#,
                    "",
                ),
                false => line.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        assert_ne!(later, BUILT_IN_CHEAT_SHEETS);
        let folder = tempdir().unwrap();
        let kept = folder.path().join("cheats/sheets.json");
        let url = site(vec![
            ("404 Not Found", "404: Not Found".to_owned()),
            ("200 OK", later.clone()),
        ]);
        let shelf = |url: &str| {
            CheatSheetShelf::new(
                BUILT_IN_CHEAT_SHEETS,
                std::sync::Arc::new(CheatSheetFile::new(kept.clone())),
                std::sync::Arc::new(PublishedCheatSheets::at(url)),
            )
            .unwrap()
        };
        let first = shelf(&url);
        let cheats = |shelf: &CheatSheetShelf| shelf.sheet("RJ01641149").unwrap().cheats.len();

        assert!(matches!(first.update("now"), Err(CheatError::Sheets(_))));
        assert_eq!(cheats(&first), 5);
        assert!(!kept.exists());

        assert_eq!(first.update("now").unwrap().changed, ["RJ01641149"]);
        assert_eq!(cheats(&first), 4);
        assert_eq!(fs::read_to_string(&kept).unwrap(), later);

        // Nothing answers at this address any more.
        let offline = shelf(&url);
        assert!(offline.update("now").is_err());
        assert_eq!(cheats(&offline), 4);
    }
}

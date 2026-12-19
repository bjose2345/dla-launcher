//! The cheat sheets as files: the published file the launcher is built
//! with, the launcher's copy of the one it last fetched, the place the
//! sheets are published, and the work files the published file is made of.

use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    time::Duration,
};

use dla_application::{
    cheat_sheets::{CheatSheetCache, CheatSheetSource, publish},
    cheats::CheatError,
};
use dla_domain::cheat::CheatSheet;

use crate::replace;

/// The published file as it was when the launcher was built.
pub const BUILT_IN_CHEAT_SHEETS: &str = include_str!("../../../../shared/cheats/sheets.json");

/// The published file in the launcher's public repository.
pub const PUBLISHED_CHEAT_SHEETS: &str =
    "https://raw.githubusercontent.com/bjose2345/dla-launcher/main/shared/cheats/sheets.json";

const FETCH_TIMEOUT: Duration = Duration::from_secs(30);
// A sheet is a few hundred bytes; this holds several thousand.
const MOST_BYTES: u64 = 4 << 20;

pub struct CheatSheetFile(PathBuf);

impl CheatSheetFile {
    pub fn new(path: PathBuf) -> Self {
        Self(path)
    }
}

impl CheatSheetCache for CheatSheetFile {
    fn read(&self) -> Result<Option<String>, CheatError> {
        match fs::read_to_string(&self.0) {
            Ok(published) => Ok(Some(published)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(CheatError::persistence(error)),
        }
    }

    fn write(&self, published: &str) -> Result<(), CheatError> {
        if fs::read(&self.0).is_ok_and(|kept| kept == published.as_bytes()) {
            return Ok(());
        }
        if let Some(folder) = self.0.parent() {
            fs::create_dir_all(folder).map_err(CheatError::persistence)?;
        }
        replace(&self.0, published.as_bytes()).map_err(CheatError::persistence)
    }
}

pub struct PublishedCheatSheets {
    url: String,
    agent: ureq::Agent,
}

impl PublishedCheatSheets {
    pub fn at(url: &str) -> Self {
        Self {
            url: url.to_owned(),
            agent: ureq::Agent::config_builder()
                .timeout_global(Some(FETCH_TIMEOUT))
                .build()
                .into(),
        }
    }
}

impl CheatSheetSource for PublishedCheatSheets {
    fn fetch(&self) -> Result<String, CheatError> {
        let mut response = self
            .agent
            .get(&self.url)
            .call()
            .map_err(|error| CheatError::Sheets(error.to_string()))?;
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(MOST_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| CheatError::Sheets(error.to_string()))?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err(CheatError::Sheets(
                "the file is larger than expected".to_owned(),
            ));
        }
        String::from_utf8(bytes).map_err(|error| CheatError::Sheets(error.to_string()))
    }
}

/// The published file for the work files in `works`, each named by its
/// work (`<work code>.json`).
pub fn pack_cheat_sheets(works: &Path) -> Result<String, String> {
    let mut sheets = Vec::new();
    let entries = fs::read_dir(works).map_err(|error| format!("{}: {error}", works.display()))?;
    for entry in entries {
        let path = entry.map_err(|error| error.to_string())?.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let named = |problem: &dyn std::fmt::Display| format!("{}: {problem}", path.display());
        let text = fs::read_to_string(&path).map_err(|error| named(&error))?;
        let sheet = serde_json::from_str::<CheatSheet>(&text).map_err(|error| named(&error))?;
        if path.file_stem().and_then(|stem| stem.to_str()) != Some(sheet.work.as_str()) {
            return Err(named(&format!("the sheet is for {}", sheet.work)));
        }
        sheets.push(sheet);
    }
    publish(&sheets)
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    use dla_application::{
        cheat_sheets::{CheatSheetShelf, read_exact},
        cheats::CheatSheets,
    };
    use dla_domain::game_engine::GameEngine;
    use tempfile::tempdir;

    use super::*;

    fn works() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/cheats/works")
    }

    #[test]
    fn the_file_the_launcher_is_built_with_is_made_of_the_work_files() {
        assert_eq!(
            pack_cheat_sheets(&works()).unwrap(),
            BUILT_IN_CHEAT_SHEETS,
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

    /// Answers each request with the next of `answers`: a status line and a
    /// body.
    fn site(answers: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        thread::spawn(move || {
            for (status, body) in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut line = String::new();
                while reader.read_line(&mut line).unwrap() > 2 {
                    line.clear();
                }
                write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        format!("http://{address}/shared/cheats/sheets.json")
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

//! The cheat sheets the launcher has: the ones it was built with, and the
//! newer ones it fetched since from where the sheets are published. They
//! are published as one file with every work's sheet, so asking for it
//! names no work a user owns.

use std::sync::{Arc, RwLock};

use dla_domain::{
    cheat::{CHEAT_SHEET_FORMAT, Cheat, CheatSheet},
    game_engine::GameEngine,
};
use serde_json::Value;

use crate::{
    cheats::{CheatError, CheatSheets},
    published::{self, Newest, PublishedEntry},
};

/// Where the sheets are published.
pub trait CheatSheetSource: Send + Sync {
    /// The published file as it is now.
    fn fetch(&self) -> Result<String, CheatError>;
}

/// The launcher's copy of the published file it last fetched.
pub trait CheatSheetCache: Send + Sync {
    fn read(&self) -> Result<Option<String>, CheatError>;

    fn write(&self, published: &str) -> Result<(), CheatError>;
}

impl PublishedEntry for CheatSheet {
    const FORMAT: u32 = CHEAT_SHEET_FORMAT;
    const LIST: &'static str = "sheets";
    const TWO: &'static str = "sheets";

    fn work(&self) -> &str {
        &self.work
    }

    fn revision(&self) -> u32 {
        self.revision
    }

    fn check(&self) -> Result<(), String> {
        self.validate().map_err(|problem| problem.to_string())
    }

    /// A cheat or an engine this launcher does not know is left out, and a
    /// sheet with nothing left is skipped.
    fn usable(mut value: Value) -> Option<Self> {
        keep::<Cheat>(&mut value, "cheats");
        keep::<GameEngine>(&mut value, "engines");
        let sheet = serde_json::from_value::<Self>(value).ok()?;
        (!sheet.engines.is_empty() && sheet.check().is_ok()).then_some(sheet)
    }
}

/// The published file for `sheets`: one line a work, in the order of the
/// work codes, so a change to one sheet changes one line.
pub fn publish(sheets: &[CheatSheet]) -> Result<String, String> {
    published::publish(sheets)
}

/// Every sheet of a published file, each exactly as the launcher reads
/// sheets. For the file the launcher is built with and for the tool that
/// writes it.
pub fn read_exact(published: &str) -> Result<Vec<CheatSheet>, String> {
    published::read_exact(published)
}

fn keep<T: serde::de::DeserializeOwned>(sheet: &mut Value, list: &str) {
    if let Some(items) = sheet.get_mut(list).and_then(Value::as_array_mut) {
        items.retain(|item| serde_json::from_value::<T>(item.clone()).is_ok());
    }
}

/// What a look at the published sheets brought.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SheetsUpdate {
    /// The sheets of the published file this launcher can use.
    pub sheets: usize,
    /// The works whose cheats are now other than before the look.
    pub changed: Vec<String>,
}

pub struct CheatSheetShelf {
    sheets: Newest<CheatSheet>,
    checked_at: RwLock<Option<String>>,
    cache: Arc<dyn CheatSheetCache>,
    source: Arc<dyn CheatSheetSource>,
}

impl CheatSheetShelf {
    /// `built_in` is the published file the launcher was built with.
    pub fn new(
        built_in: &str,
        cache: Arc<dyn CheatSheetCache>,
        source: Arc<dyn CheatSheetSource>,
    ) -> Result<Self, String> {
        Ok(Self {
            sheets: Newest::new(built_in, cache.read().ok().flatten())?,
            checked_at: RwLock::new(None),
            cache,
            source,
        })
    }

    /// Fetches the published sheets and keeps them for the next start.
    pub fn update(&self, now: &str) -> Result<SheetsUpdate, CheatError> {
        let published = self.source.fetch()?;
        let look = self
            .sheets
            .take(&published, CheatError::Sheets, |published| {
                self.cache.write(published)
            })?;
        *self.checked_at.write().expect("cheat sheets lock") = Some(now.to_owned());
        Ok(SheetsUpdate {
            sheets: look.entries,
            changed: look.changed,
        })
    }
}

impl CheatSheets for CheatSheetShelf {
    fn sheet(&self, work: &str) -> Option<CheatSheet> {
        self.sheets.entry(work)
    }

    fn checked_at(&self) -> Option<String> {
        self.checked_at.read().expect("cheat sheets lock").clone()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Kept(Mutex<Option<String>>);

    impl CheatSheetCache for Kept {
        fn read(&self) -> Result<Option<String>, CheatError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, published: &str) -> Result<(), CheatError> {
            *self.0.lock().unwrap() = Some(published.to_owned());
            Ok(())
        }
    }

    struct Site(Mutex<Result<String, String>>);

    impl Site {
        fn with(published: &str) -> Arc<Self> {
            Arc::new(Self(Mutex::new(Ok(published.to_owned()))))
        }
    }

    impl CheatSheetSource for Site {
        fn fetch(&self) -> Result<String, CheatError> {
            self.0.lock().unwrap().clone().map_err(CheatError::Sheets)
        }
    }

    fn sheet(work: &str, revision: u32, cheats: &str) -> String {
        format!(
            r#"{{"format":1,"work":"{work}","revision":{revision},"engines":["rpg_maker_mz"],"tested":[{{"day":"2026-11-12","version":"1.0"}}],"cheats":[{cheats}]}}"#
        )
    }

    fn file(sheets: &[String]) -> String {
        format!(r#"{{"format":1,"sheets":[{}]}}"#, sheets.join(","))
    }

    const MONEY: &str = r#"{"id":"max_money","effect":{"type":"money_max"}}"#;
    const LEVEL: &str = r#"{"id":"max_level","effect":{"type":"level_max"}}"#;

    fn ids(shelf: &CheatSheetShelf, work: &str) -> Vec<String> {
        shelf
            .sheet(work)
            .map(|sheet| sheet.cheats.into_iter().map(|cheat| cheat.id).collect())
            .unwrap_or_default()
    }

    #[test]
    fn writes_the_published_file_it_reads() {
        let sheets =
            read_exact(&file(&[sheet("RJ02", 3, LEVEL), sheet("RJ01", 1, MONEY)])).unwrap();

        let published = publish(&sheets).unwrap();

        assert_eq!(
            published
                .lines()
                .map(|line| &line[..20.min(line.len())])
                .collect::<Vec<_>>(),
            [
                r#"{"format":1,"sheets""#,
                r#"{"format":1,"work":""#,
                r#"{"format":1,"work":""#,
                "]}"
            ]
        );
        let read = read_exact(&published).unwrap();
        assert_eq!(
            read.iter()
                .map(|sheet| sheet.work.as_str())
                .collect::<Vec<_>>(),
            ["RJ01", "RJ02"]
        );
        assert_eq!(read[1], sheets[0]);
        assert!(publish(&[sheets[0].clone(), sheets[0].clone()]).is_err());
    }

    #[test]
    fn the_built_in_file_must_be_exact() {
        let cache = || Arc::new(Kept::default());
        let unknown = sheet("RJ01", 1, r#"{"id":"fly","effect":{"type":"fly"}}"#);
        for built_in in [
            file(&[unknown]),
            file(&[sheet("RJ01", 1, MONEY), sheet("RJ01", 2, MONEY)]),
            file(&[sheet("RJ01", 0, MONEY)]),
            r#"{"format":2,"sheets":[]}"#.to_owned(),
        ] {
            assert!(CheatSheetShelf::new(&built_in, cache(), Site::with("")).is_err());
        }
    }

    #[test]
    fn a_fetched_sheet_replaces_the_built_in_one_only_with_a_later_revision() {
        let built_in = file(&[sheet("RJ01", 2, MONEY), sheet("RJ02", 1, MONEY)]);
        let cache = Arc::new(Kept::default());
        let site = Site::with(&file(&[
            sheet("RJ01", 2, LEVEL),
            sheet("RJ02", 2, LEVEL),
            sheet("RJ03", 1, LEVEL),
        ]));
        let shelf = CheatSheetShelf::new(&built_in, cache.clone(), site.clone()).unwrap();
        assert_eq!(ids(&shelf, "RJ02"), ["max_money"]);
        assert!(shelf.sheet("RJ03").is_none());

        let update = shelf.update("now").unwrap();

        assert_eq!(update.sheets, 3);
        assert_eq!(update.changed, ["RJ02", "RJ03"]);
        assert_eq!(shelf.checked_at().as_deref(), Some("now"));
        assert_eq!(ids(&shelf, "RJ01"), ["max_money"]);
        assert_eq!(ids(&shelf, "RJ02"), ["max_level"]);
        assert_eq!(ids(&shelf, "RJ03"), ["max_level"]);
        assert_eq!(shelf.update("now").unwrap().changed, Vec::<String>::new());

        // The next start has them without the network.
        *site.0.lock().unwrap() = Err("offline".to_owned());
        let later = CheatSheetShelf::new(&built_in, cache, site.clone()).unwrap();
        assert!(later.update("now").is_err());
        assert_eq!(later.checked_at(), None);
        assert_eq!(ids(&later, "RJ02"), ["max_level"]);
        assert_eq!(ids(&later, "RJ03"), ["max_level"]);

        // A sheet taken back is gone at the next look.
        *site.0.lock().unwrap() = Ok(file(&[sheet("RJ02", 2, LEVEL)]));
        assert_eq!(later.update("now").unwrap().changed, ["RJ03"]);
        assert!(later.sheet("RJ03").is_none());
    }

    #[test]
    fn a_newer_launchers_file_gives_what_this_one_knows() {
        let cache = Arc::new(Kept::default());
        let site = Site::with(&file(&[
            sheet(
                "RJ01",
                1,
                &format!(r#"{MONEY},{{"id":"fly","effect":{{"type":"fly","height":3}}}}"#),
            ),
            sheet("RJ02", 1, r#"{"id":"fly","effect":{"type":"fly"}}"#),
            sheet("RJ03", 1, MONEY)
                .replace(r#"["rpg_maker_mz"]"#, r#"["rpg_maker_mz","later_engine"]"#),
            sheet("RJ04", 1, MONEY).replace(r#"["rpg_maker_mz"]"#, r#"["later_engine"]"#),
            sheet("RJ05", 1, MONEY).replace(r#""format":1,"work""#, r#""format":2,"work""#),
            sheet("RJ06", 1, MONEY),
            sheet("RJ06", 3, LEVEL),
            sheet("RJ06", 2, MONEY),
        ]));
        let shelf = CheatSheetShelf::new(&file(&[]), cache, site.clone()).unwrap();

        let update = shelf.update("now").unwrap();

        assert_eq!(update.changed, ["RJ01", "RJ03", "RJ06"]);
        assert_eq!(ids(&shelf, "RJ01"), ["max_money"]);
        assert_eq!(
            shelf.sheet("RJ03").unwrap().engines,
            [GameEngine::RpgMakerMz]
        );
        assert_eq!(ids(&shelf, "RJ06"), ["max_level"]);
    }

    #[test]
    fn a_file_that_is_not_the_published_sheets_changes_nothing() {
        let cache = Arc::new(Kept::default());
        let site = Site::with(&file(&[sheet("RJ01", 1, MONEY)]));
        let shelf = CheatSheetShelf::new(&file(&[]), cache.clone(), site.clone()).unwrap();
        shelf.update("now").unwrap();
        let kept = cache.0.lock().unwrap().clone();

        for published in ["<html>Not found</html>", r#"{"format":9,"sheets":[]}"#] {
            *site.0.lock().unwrap() = Ok(published.to_owned());
            assert!(matches!(shelf.update("now"), Err(CheatError::Sheets(_))));
            assert_eq!(ids(&shelf, "RJ01"), ["max_money"]);
            assert_eq!(*cache.0.lock().unwrap(), kept);
        }

        *cache.0.lock().unwrap() = Some("half a fi".to_owned());
        let later = CheatSheetShelf::new(&file(&[]), cache, site).unwrap();
        assert!(later.sheet("RJ01").is_none());
    }
}

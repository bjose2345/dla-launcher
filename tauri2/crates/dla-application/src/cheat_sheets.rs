//! The cheat sheets the launcher has: the ones it was built with, and the
//! newer ones it fetched since from where the sheets are published. They
//! are published as one file with every work's sheet, so asking for it
//! names no work a user owns.

use std::{
    collections::HashMap,
    sync::{Arc, RwLock},
};

use dla_domain::{
    cheat::{CHEAT_SHEET_FORMAT, Cheat, CheatSheet},
    game_engine::GameEngine,
};
use serde::Deserialize;
use serde_json::Value;

use crate::cheats::{CheatError, CheatSheets};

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

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Published {
    format: u32,
    sheets: Vec<Value>,
}

/// The published file for `sheets`: one line a work, in the order of the
/// work codes, so a change to one sheet changes one line.
pub fn publish(sheets: &[CheatSheet]) -> Result<String, String> {
    let mut by_work = sheets.iter().collect::<Vec<_>>();
    by_work.sort_by(|a, b| a.work.cmp(&b.work));
    let mut lines = Vec::new();
    for pair in by_work.windows(2) {
        if pair[0].work == pair[1].work {
            return Err(format!("{} has two sheets", pair[0].work));
        }
    }
    for sheet in by_work {
        sheet
            .validate()
            .map_err(|problem| format!("{}: {problem}", sheet.work))?;
        lines.push(serde_json::to_string(sheet).map_err(|error| error.to_string())?);
    }
    Ok(format!(
        "{{\"format\":{CHEAT_SHEET_FORMAT},\"sheets\":[\n{}\n]}}\n",
        lines.join(",\n")
    ))
}

/// Every sheet of a published file, each exactly as the launcher reads
/// sheets. For the file the launcher is built with and for the tool that
/// writes it.
pub fn read_exact(published: &str) -> Result<Vec<CheatSheet>, String> {
    let mut works = HashMap::new();
    let mut sheets = Vec::new();
    for value in parts(published)? {
        let sheet =
            serde_json::from_value::<CheatSheet>(value).map_err(|error| error.to_string())?;
        sheet
            .validate()
            .map_err(|problem| format!("{}: {problem}", sheet.work))?;
        if works.insert(sheet.work.clone(), ()).is_some() {
            return Err(format!("{} has two sheets", sheet.work));
        }
        sheets.push(sheet);
    }
    Ok(sheets)
}

/// The sheets of a fetched file this launcher can use. A newer launcher's
/// file may hold what this one does not know: such a cheat or engine is
/// left out, and a sheet with nothing left is skipped.
fn read_usable(published: &str) -> Result<HashMap<String, CheatSheet>, String> {
    let mut sheets = HashMap::<String, CheatSheet>::new();
    for mut value in parts(published)? {
        keep::<Cheat>(&mut value, "cheats");
        keep::<GameEngine>(&mut value, "engines");
        let Ok(sheet) = serde_json::from_value::<CheatSheet>(value) else {
            continue;
        };
        let newest = sheets
            .get(&sheet.work)
            .is_none_or(|other| other.revision < sheet.revision);
        if newest && !sheet.engines.is_empty() && sheet.validate().is_ok() {
            sheets.insert(sheet.work.clone(), sheet);
        }
    }
    Ok(sheets)
}

fn parts(published: &str) -> Result<Vec<Value>, String> {
    let published =
        serde_json::from_str::<Published>(published).map_err(|error| error.to_string())?;
    if published.format != CHEAT_SHEET_FORMAT {
        return Err(format!("format {} is not known", published.format));
    }
    Ok(published.sheets)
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
    built_in: HashMap<String, CheatSheet>,
    fetched: RwLock<HashMap<String, CheatSheet>>,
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
        let built_in = read_exact(built_in)?
            .into_iter()
            .map(|sheet| (sheet.work.clone(), sheet))
            .collect();
        // A copy that cannot be read is as good as none: the next look at
        // the published sheets replaces it.
        let fetched = cache
            .read()
            .ok()
            .flatten()
            .and_then(|published| read_usable(&published).ok())
            .unwrap_or_default();
        Ok(Self {
            built_in,
            fetched: RwLock::new(fetched),
            checked_at: RwLock::new(None),
            cache,
            source,
        })
    }

    /// Fetches the published sheets and keeps them for the next start.
    pub fn update(&self, now: &str) -> Result<SheetsUpdate, CheatError> {
        let published = self.source.fetch()?;
        let sheets = read_usable(&published).map_err(CheatError::Sheets)?;
        let mut changed = {
            let fetched = self.fetched.read().expect("cheat sheets lock");
            sheets
                .keys()
                .chain(fetched.keys())
                .filter(|work| {
                    self.newest(work, sheets.get(*work)) != self.newest(work, fetched.get(*work))
                })
                .cloned()
                .collect::<Vec<_>>()
        };
        changed.sort();
        changed.dedup();
        self.cache.write(&published)?;
        let update = SheetsUpdate {
            sheets: sheets.len(),
            changed,
        };
        *self.fetched.write().expect("cheat sheets lock") = sheets;
        *self.checked_at.write().expect("cheat sheets lock") = Some(now.to_owned());
        Ok(update)
    }

    /// Of the sheet built in and a fetched one, the later revision; the
    /// built-in one when they are the same.
    fn newest<'a>(&'a self, work: &str, fetched: Option<&'a CheatSheet>) -> Option<&'a CheatSheet> {
        match (self.built_in.get(work), fetched) {
            (Some(built_in), Some(fetched)) if fetched.revision > built_in.revision => {
                Some(fetched)
            }
            (Some(built_in), _) => Some(built_in),
            (None, fetched) => fetched,
        }
    }
}

impl CheatSheets for CheatSheetShelf {
    fn sheet(&self, work: &str) -> Option<CheatSheet> {
        let fetched = self.fetched.read().expect("cheat sheets lock");
        self.newest(work, fetched.get(work)).cloned()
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

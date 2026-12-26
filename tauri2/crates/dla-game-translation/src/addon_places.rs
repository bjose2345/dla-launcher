//! The published places of add-ons as files (ADR 0121): the file the
//! launcher is built with, the launcher's copy of the one it last fetched,
//! the place they are published, and the work files with their checks that
//! the published file is made of.

use std::{
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use dla_application::{
    addon_places::{AddonPlaceCache, AddonPlaceSource, AddonPlacesError},
    published::{PublishedEntry, publish},
};
use dla_domain::published_place::PublishedPlace;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::published::{KeptFile, PublishedFile, work_file, work_files};

/// The published file as it was when the launcher was built.
pub const BUILT_IN_ADDON_PLACES: &str = include_str!("../../../../shared/addon-places/places.json");

/// The published file in the launcher's public repository.
pub const PUBLISHED_ADDON_PLACES: &str =
    "https://raw.githubusercontent.com/bjose2345/dla-launcher/main/shared/addon-places/places.json";

pub struct AddonPlaceFile(KeptFile);

impl AddonPlaceFile {
    pub fn new(path: PathBuf) -> Self {
        Self(KeptFile::new(path))
    }
}

impl AddonPlaceCache for AddonPlaceFile {
    fn read(&self) -> Result<Option<String>, AddonPlacesError> {
        self.0.read().map_err(AddonPlacesError::Persistence)
    }

    fn write(&self, published: &str) -> Result<(), AddonPlacesError> {
        self.0
            .write(published)
            .map_err(AddonPlacesError::Persistence)
    }
}

pub struct PublishedAddonPlaces(PublishedFile);

impl PublishedAddonPlaces {
    pub fn at(url: &str) -> Self {
        Self(PublishedFile::at(url))
    }
}

impl AddonPlaceSource for PublishedAddonPlaces {
    fn fetch(&self) -> Result<String, AddonPlacesError> {
        self.0.fetch().map_err(AddonPlacesError::Published)
    }
}

/// The published file for the entries in `<folder>/works`, each named by
/// its add-on (`<work code>.json`). An entry that puts something in needs a
/// passed check of each day it lists.
pub fn pack_addon_places(folder: &Path) -> Result<String, String> {
    let works = folder.join("works");
    let entries = match works.exists() {
        true => work_files::<PublishedPlace>(&works, "the place")?,
        // None is written yet.
        false => Vec::new(),
    };
    for (path, place) in &entries {
        // Before its check is looked at, which knows only sound entries.
        place
            .check()
            .map_err(|problem| format!("{}: {problem}", path.display()))?;
        let passed = passed_days(path, place)?;
        let unchecked = place
            .days
            .iter()
            .filter(|day| !place.put.is_empty() && !passed.contains(day))
            .map(String::as_str)
            .collect::<Vec<_>>();
        if !unchecked.is_empty() {
            return Err(format!(
                "{}: no passed check for {}",
                path.display(),
                unchecked.join(", ")
            ));
        }
    }
    publish(
        &entries
            .into_iter()
            .map(|(_, place)| place)
            .collect::<Vec<_>>(),
    )
}

/// The entry in one work file.
pub fn read_addon_place(path: &Path) -> Result<PublishedPlace, String> {
    let place = work_file::<PublishedPlace>(path, "the place")?;
    place
        .check()
        .map_err(|problem| format!("{}: {problem}", path.display()))?;
    Ok(place)
}

/// Notes beside the entry at `path` that `place` passed the check in the
/// version of `day`. The checks of the same place in other versions stay.
pub fn note_passed_check(path: &Path, place: &PublishedPlace, day: &str) -> Result<(), String> {
    let mut days = passed_days(path, place)?;
    days.push(day.to_owned());
    days.sort();
    days.dedup();
    let check = json!({ "place": what_goes_where(place), "days": days });
    let path = check_file(path);
    fs::write(&path, format!("{check}\n")).map_err(|error| format!("{}: {error}", path.display()))
}

/// The version days in which this very place passed the check.
fn passed_days(entry: &Path, place: &PublishedPlace) -> Result<Vec<String>, String> {
    let path = check_file(entry);
    let named = |problem: &dyn std::fmt::Display| format!("{}: {problem}", path.display());
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(named(&error)),
    };
    let check = serde_json::from_str::<Value>(&text).map_err(|error| named(&error))?;
    if check["place"] != what_goes_where(place) {
        return Ok(Vec::new());
    }
    check["days"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|day| {
            day.as_str()
                .map(str::to_owned)
                .ok_or_else(|| named(&"a day is no text"))
        })
        .collect()
}

fn check_file(entry: &Path) -> PathBuf {
    entry.with_extension("check.json")
}

/// Stands for what a check proves: the works and the parts with their
/// folders. A new day or revision leaves it the same.
fn what_goes_where(place: &PublishedPlace) -> String {
    let what = json!([place.addon, place.base, place.put]);
    hex::encode(Sha256::digest(what.to_string()))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use dla_application::{addon_places::AddonPlaceShelf, published::read_exact};
    use dla_domain::published_place::PutPart;
    use tempfile::{TempDir, tempdir};

    use super::*;
    use crate::published::tests::site;

    fn place() -> PublishedPlace {
        PublishedPlace {
            addon: "RJ10000002".to_owned(),
            base: "RJ10000001".to_owned(),
            revision: 1,
            days: vec!["2030-01-10".to_owned()],
            put: vec![PutPart {
                files: "0a".repeat(32),
                count: 2,
                bytes: 3,
                into: "Data".to_owned(),
            }],
        }
    }

    fn written(folder: &TempDir, place: &PublishedPlace) -> PathBuf {
        let works = folder.path().join("works");
        fs::create_dir_all(&works).unwrap();
        let path = works.join("RJ10000002.json");
        fs::write(&path, serde_json::to_string_pretty(place).unwrap()).unwrap();
        path
    }

    #[test]
    fn the_file_the_launcher_is_built_with_is_made_of_the_work_files() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../shared/addon-places");
        assert_eq!(
            pack_addon_places(&folder).unwrap(),
            // A checkout on Windows may give the file CRLF line ends.
            BUILT_IN_ADDON_PLACES.replace("\r\n", "\n"),
            "run the addon_places tool's pack to write shared/addon-places/places.json again"
        );
        assert!(read_exact::<PublishedPlace>(BUILT_IN_ADDON_PLACES).is_ok());
    }

    #[test]
    fn an_entry_is_packed_once_each_of_its_days_passed_the_check() {
        let folder = tempdir().unwrap();
        let mut place = place();
        let path = written(&folder, &place);
        let refused = || pack_addon_places(folder.path()).unwrap_err();
        assert!(refused().ends_with("no passed check for 2030-01-10"));
        note_passed_check(&path, &place, "2030-01-10").unwrap();
        let packed = pack_addon_places(folder.path()).unwrap();
        assert_eq!(
            read_exact::<PublishedPlace>(&packed).unwrap(),
            std::slice::from_ref(&place)
        );

        place.days.push("2030-02-10".to_owned());
        place.revision = 2;
        written(&folder, &place);
        assert!(refused().ends_with("no passed check for 2030-02-10"));
        note_passed_check(&path, &place, "2030-02-10").unwrap();
        assert!(pack_addon_places(folder.path()).is_ok());

        // Another folder is another place.
        place.put[0].into = "Maps".to_owned();
        written(&folder, &place);
        assert!(refused().ends_with("no passed check for 2030-01-10, 2030-02-10"));

        // Nothing goes in, so nothing was to be checked.
        place.put.clear();
        written(&folder, &place);
        assert!(pack_addon_places(folder.path()).is_ok());
    }

    #[test]
    fn an_entry_that_breaks_a_rule_is_not_packed() {
        let part = |change: &dyn Fn(&mut PutPart)| {
            let mut place = place();
            change(&mut place.put[0]);
            place
        };
        let broken = [
            part(&|part| part.into = "../Other".to_owned()),
            part(&|part| part.into = "/Data".to_owned()),
            part(&|part| part.into = "C:/Data".to_owned()),
            part(&|part| part.into = "www/save".to_owned()),
            part(&|part| part.into = "dla-translation".to_owned()),
            part(&|part| part.files = "0A".repeat(32)),
            part(&|part| part.count = 0),
            PublishedPlace {
                days: Vec::new(),
                ..place()
            },
            PublishedPlace {
                revision: 0,
                ..place()
            },
            PublishedPlace {
                base: "RJ10000002".to_owned(),
                ..place()
            },
        ];
        for place in broken {
            let folder = tempdir().unwrap();
            let path = written(&folder, &place);
            note_passed_check(&path, &place, "2030-01-10").unwrap();
            assert!(pack_addon_places(folder.path()).is_err(), "{place:?}");
            assert!(read_addon_place(&path).is_err());
        }

        let folder = tempdir().unwrap();
        let other = PublishedPlace {
            addon: "RJ10000009".to_owned(),
            ..place()
        };
        written(&folder, &other);
        assert!(
            pack_addon_places(folder.path())
                .unwrap_err()
                .contains("the place is for RJ10000009")
        );
        let more = fs::read_to_string(written(&folder, &place()))
            .unwrap()
            .replacen('{', r#"{"note":"x","#, 1);
        fs::write(folder.path().join("works/RJ10000002.json"), more).unwrap();
        assert!(pack_addon_places(folder.path()).is_err());
    }

    #[test]
    fn fetches_the_published_places_and_keeps_them_for_the_next_start() {
        let kept = tempdir().unwrap();
        let file = kept.path().join("addon-places/places.json");
        let published = publish(&[place()]).unwrap();
        let url = site(vec![
            ("404 Not Found", "404: Not Found".to_owned()),
            ("200 OK", published.clone()),
        ]);
        let shelf = || {
            AddonPlaceShelf::new(
                BUILT_IN_ADDON_PLACES,
                Arc::new(AddonPlaceFile::new(file.clone())),
                Arc::new(PublishedAddonPlaces::at(&url)),
            )
            .unwrap()
        };
        let first = shelf();
        assert!(first.update().is_err());
        assert_eq!(first.place("RJ10000002"), None);
        assert_eq!(first.update().unwrap().changed, ["RJ10000002"]);
        assert_eq!(fs::read_to_string(&file).unwrap(), published);

        // Nothing answers at this address any more.
        let offline = shelf();
        assert!(offline.update().is_err());
        assert_eq!(offline.place("RJ10000002"), Some(place()));
    }
}

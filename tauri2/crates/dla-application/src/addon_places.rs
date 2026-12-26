//! The published places of add-ons the launcher has (ADR 0121): the ones it
//! was built with, and the newer ones it fetched since. They are published
//! as one file for every add-on, so asking for it names no work a user owns.

use std::sync::Arc;

use dla_domain::published_place::{PUBLISHED_PLACE_FORMAT, PublishedPlace};
use thiserror::Error;

use crate::published::{Newest, PublishedEntry};

#[derive(Debug, Error)]
pub enum AddonPlacesError {
    #[error("the published places of add-ons could not be used: {0}")]
    Published(String),
    #[error("{0}")]
    Persistence(String),
}

/// Where the places are published.
pub trait AddonPlaceSource: Send + Sync {
    /// The published file as it is now.
    fn fetch(&self) -> Result<String, AddonPlacesError>;
}

/// The launcher's copy of the published file it last fetched.
pub trait AddonPlaceCache: Send + Sync {
    fn read(&self) -> Result<Option<String>, AddonPlacesError>;

    fn write(&self, published: &str) -> Result<(), AddonPlacesError>;
}

impl PublishedEntry for PublishedPlace {
    const FORMAT: u32 = PUBLISHED_PLACE_FORMAT;
    const LIST: &'static str = "places";
    const TWO: &'static str = "places";

    fn work(&self) -> &str {
        &self.addon
    }

    fn revision(&self) -> u32 {
        self.revision
    }

    fn check(&self) -> Result<(), String> {
        self.validate().map_err(|problem| problem.to_string())
    }
}

/// What a look at the published places brought.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonPlacesUpdate {
    /// The places of the published file this launcher can use.
    pub places: usize,
    /// The add-ons whose place is now other than before the look.
    pub changed: Vec<String>,
}

pub struct AddonPlaceShelf {
    places: Newest<PublishedPlace>,
    cache: Arc<dyn AddonPlaceCache>,
    source: Arc<dyn AddonPlaceSource>,
}

impl AddonPlaceShelf {
    /// `built_in` is the published file the launcher was built with.
    pub fn new(
        built_in: &str,
        cache: Arc<dyn AddonPlaceCache>,
        source: Arc<dyn AddonPlaceSource>,
    ) -> Result<Self, String> {
        Ok(Self {
            places: Newest::new(built_in, cache.read().ok().flatten())?,
            cache,
            source,
        })
    }

    /// Fetches the published places and keeps them for the next start.
    pub fn update(&self) -> Result<AddonPlacesUpdate, AddonPlacesError> {
        let published = self.source.fetch()?;
        let look = self
            .places
            .take(&published, AddonPlacesError::Published, |published| {
                self.cache.write(published)
            })?;
        Ok(AddonPlacesUpdate {
            places: look.entries,
            changed: look.changed,
        })
    }

    pub fn place(&self, addon: &str) -> Option<PublishedPlace> {
        self.places.entry(addon)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct Kept(Mutex<Option<String>>);

    impl AddonPlaceCache for Kept {
        fn read(&self) -> Result<Option<String>, AddonPlacesError> {
            Ok(self.0.lock().unwrap().clone())
        }
        fn write(&self, published: &str) -> Result<(), AddonPlacesError> {
            *self.0.lock().unwrap() = Some(published.to_owned());
            Ok(())
        }
    }

    struct Site(Mutex<Result<String, String>>);

    impl Site {
        fn answers(&self, answer: Result<&str, &str>) {
            *self.0.lock().unwrap() = answer.map(str::to_owned).map_err(str::to_owned);
        }
    }

    impl AddonPlaceSource for Site {
        fn fetch(&self) -> Result<String, AddonPlacesError> {
            self.0
                .lock()
                .unwrap()
                .clone()
                .map_err(AddonPlacesError::Published)
        }
    }

    const ONE: &str = "RJ10000002";
    const TWO: &str = "RJ10000003";
    const THREE: &str = "RJ10000004";
    const EMPTY: &str = "{\"format\":1,\"places\":[]}\n";

    fn entry(addon: &str, revision: u32, into: &str) -> String {
        format!(
            r#"{{"addon":"{addon}","base":"RJ10000001","revision":{revision},"days":["2030-01-10"],"put":[{{"files":"{}","count":1,"bytes":1,"into":"{into}"}}]}}"#,
            "0a".repeat(32)
        )
    }

    fn file(entries: &[String]) -> String {
        format!(r#"{{"format":1,"places":[{}]}}"#, entries.join(","))
    }

    fn shelf(built_in: &str, cache: &Arc<Kept>, site: &Arc<Site>) -> AddonPlaceShelf {
        AddonPlaceShelf::new(built_in, cache.clone(), site.clone()).unwrap()
    }

    fn into(shelf: &AddonPlaceShelf, addon: &str) -> Option<String> {
        shelf.place(addon).map(|place| place.put[0].into.clone())
    }

    fn started(built_in: &str, published: &str) -> (AddonPlaceShelf, Arc<Kept>, Arc<Site>) {
        let cache = Arc::new(Kept::default());
        let site = Arc::new(Site(Mutex::new(Ok(published.to_owned()))));
        (shelf(built_in, &cache, &site), cache, site)
    }

    #[test]
    fn the_later_revision_of_an_add_on_counts_also_against_the_built_in_one() {
        let (shelf, _, _) = started(
            &file(&[entry(ONE, 2, "old"), entry(TWO, 1, "old")]),
            &file(&[
                entry(ONE, 2, "new"),
                entry(TWO, 2, "new"),
                entry(THREE, 5, "five"),
                entry(THREE, 4, "four"),
            ]),
        );
        let update = shelf.update().unwrap();
        assert_eq!((update.places, update.changed.len()), (3, 2));
        assert_eq!(update.changed, [TWO, THREE]);
        assert_eq!(into(&shelf, ONE).as_deref(), Some("old"));
        assert_eq!(into(&shelf, TWO).as_deref(), Some("new"));
        assert_eq!(into(&shelf, THREE).as_deref(), Some("five"));
    }

    #[test]
    fn one_bad_entry_is_left_out_and_the_others_stay() {
        let (shelf, _, _) = started(
            EMPTY,
            &file(&[
                entry(ONE, 1, ".."),
                entry(TWO, 1, "Data"),
                entry(THREE, 1, "").replace(r#""into""#, r#""when":{},"into""#),
                "7".to_owned(),
            ]),
        );
        assert_eq!(shelf.update().unwrap().changed, [TWO]);
        assert_eq!(into(&shelf, ONE), None);
        assert_eq!(into(&shelf, THREE), None);
    }

    #[test]
    fn a_failed_look_or_a_broken_file_keeps_what_the_launcher_has() {
        let (first, cache, site) = started(EMPTY, &file(&[entry(ONE, 1, "Data")]));
        first.update().unwrap();
        let kept = cache.read().unwrap();
        for answer in [
            Err("no connection"),
            Ok("<html>"),
            Ok("[]"),
            Ok(r#"{"format":2,"places":[]}"#),
            Ok(r#"{"format":1}"#),
        ] {
            site.answers(answer);
            assert!(first.update().is_err(), "{answer:?}");
            assert_eq!(into(&first, ONE).as_deref(), Some("Data"));
            assert_eq!(cache.read().unwrap(), kept);
        }
        // The next start, still without an answer.
        assert_eq!(
            into(&shelf(EMPTY, &cache, &site), ONE).as_deref(),
            Some("Data")
        );
        cache.write("half a fi").unwrap();
        assert_eq!(into(&shelf(EMPTY, &cache, &site), ONE), None);

        site.answers(Ok(EMPTY));
        assert_eq!(first.update().unwrap().changed, [ONE]);
        assert_eq!(into(&first, ONE), None);
    }
}

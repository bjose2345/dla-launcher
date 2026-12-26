//! The small published files the launcher is built with and fetches again:
//! start programs, cheat sheets and places of add-ons.

use std::{
    collections::HashSet,
    sync::{Arc, Mutex, PoisonError},
};

use dla_application::{
    addon_places::AddonPlaceShelf,
    addons::{PlaceIgnored, PublishedPlaces},
};
use dla_domain::published_place::PublishedPlace;

#[cfg(desktop)]
const AFTER_START: std::time::Duration = std::time::Duration::from_secs(10);
#[cfg(desktop)]
const EVERY: std::time::Duration = std::time::Duration::from_secs(6 * 60 * 60);

/// Has `look` fetch a published file shortly after the start and then a few
/// times a day. Without a network the launcher keeps what it has.
#[cfg(desktop)]
pub fn watch(name: &'static str, look: impl Fn() + Send + 'static) {
    let watch = std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            std::thread::sleep(AFTER_START);
            loop {
                look();
                std::thread::sleep(EVERY);
            }
        });
    if let Err(error) = watch {
        log::warn!(target: "dla::launcher", "event=published_file_watch_failed name={name} error={error}");
    }
}

#[cfg(desktop)]
pub fn watch_addon_places(places: Arc<AddonPlaceShelf>) {
    watch("dla-addon-places", move || match places.update() {
        Ok(update) => log::info!(
            target: "dla::addons",
            "event=addon_places_fetched places={} changed={}",
            update.places,
            update.changed.join(",")
        ),
        Err(error) => {
            log::info!(target: "dla::addons", "event=addon_places_not_fetched error={error}");
        }
    });
}

/// The published places, with one log line for each that is not used here.
pub struct LoggedAddonPlaces {
    shelf: Arc<AddonPlaceShelf>,
    told: Mutex<HashSet<(String, u32, String)>>,
}

impl LoggedAddonPlaces {
    pub fn new(shelf: Arc<AddonPlaceShelf>) -> Self {
        Self {
            shelf,
            told: Mutex::default(),
        }
    }
}

impl PublishedPlaces for LoggedAddonPlaces {
    fn place(&self, addon: &str) -> Option<PublishedPlace> {
        self.shelf.place(addon)
    }

    fn ignored(&self, place: &PublishedPlace, reason: &PlaceIgnored) {
        let reason = reason.to_string();
        let new = self
            .told
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert((place.addon.clone(), place.revision, reason.clone()));
        if new {
            log::info!(
                target: "dla::addons",
                "event=addon_place_ignored work_code={} revision={} reason={reason}",
                place.addon,
                place.revision
            );
        }
    }
}

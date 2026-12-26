//! When an add-on that was unpacked again while its game was in use is tried
//! once more (ADR 0120): after the game closed, after whatever held its files
//! let go of them, and once at the start.

use std::{
    collections::{HashMap, hash_map::Entry},
    sync::{Mutex, MutexGuard, PoisonError},
    thread,
    time::Duration,
};

use dla_domain::installation::InstallationId;

const LOOK_EVERY: Duration = Duration::from_secs(5);

/// The games whose add-ons may be older than the ones in the Library.
pub trait OlderAddonGames {
    /// The games with an older add-on among all of them, or among the one of
    /// this id and those that have the add-on of this id. By the records
    /// alone.
    fn with_older(&self, id: Option<&InstallationId>) -> Vec<InstallationId>;

    /// Whether the game is starting or running, as this launcher knows.
    fn in_play(&self, game: &InstallationId) -> bool;

    /// Whether a program of the game runs all the same: one it handed over
    /// to, or one an earlier launcher started.
    fn runs_on(&self, game: &InstallationId) -> bool;

    /// Tries each older add-on of the game once.
    fn renew(&self, game: &InstallationId);
}

/// The games being tried, each with whether something asked for it again
/// meanwhile.
#[derive(Default)]
pub struct AddonRenewals {
    tried: Mutex<HashMap<InstallationId, bool>>,
}

impl AddonRenewals {
    /// Tries the games of `id`, or all, one after another. It returns when
    /// all are done, which for a game that runs on is after it ended.
    pub fn run(&self, games: &dyn OlderAddonGames, id: Option<&InstallationId>) {
        self.run_looking(games, id, LOOK_EVERY);
    }

    fn run_looking(
        &self,
        games: &dyn OlderAddonGames,
        id: Option<&InstallationId>,
        look_every: Duration,
    ) {
        let mut left = games
            .with_older(id)
            .into_iter()
            .filter(|game| match self.lock().entry(game.clone()) {
                Entry::Occupied(mut again) => {
                    again.insert(true);
                    false
                }
                Entry::Vacant(tried) => {
                    tried.insert(false);
                    true
                }
            })
            .collect::<Vec<_>>();
        // One that runs on for hours keeps no other game waiting.
        loop {
            left.retain(|game| !self.done(games, game));
            if left.is_empty() {
                return;
            }
            thread::sleep(look_every);
        }
    }

    /// False while the game must be looked at again later.
    fn done(&self, games: &dyn OlderAddonGames, game: &InstallationId) -> bool {
        loop {
            // A game in play is left alone: its end asks again.
            if games.with_older(Some(game)).contains(game) && !games.in_play(game) {
                if games.runs_on(game) {
                    return false;
                }
                games.renew(game);
            }
            let mut tried = self.lock();
            if tried.insert(game.clone(), false) != Some(true) {
                tried.remove(game);
                return true;
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<InstallationId, bool>> {
        self.tried.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Copy, Eq, PartialEq)]
    enum Outcome {
        /// The new files are in, or the add-on is out: nothing is older.
        Settled,
        /// Something held the files, or a fix goes first.
        StaysOlder,
    }

    struct Games<'a> {
        older: Mutex<Vec<&'static str>>,
        in_play: Mutex<Vec<&'static str>>,
        /// How many more looks find a program of the game.
        runs_for: Mutex<usize>,
        outcome: Outcome,
        renewed: Mutex<Vec<String>>,
        during: Box<dyn Fn(&InstallationId) + Send + Sync + 'a>,
    }

    impl<'a> Games<'a> {
        fn new(older: &[&'static str]) -> Self {
            Self {
                older: Mutex::new(older.to_vec()),
                in_play: Mutex::default(),
                runs_for: Mutex::default(),
                outcome: Outcome::Settled,
                renewed: Mutex::default(),
                during: Box::new(|_| ()),
            }
        }

        fn run(&self, renewals: &AddonRenewals, id: Option<&str>) {
            let id = id.map(|id| InstallationId(id.to_owned()));
            renewals.run_looking(self, id.as_ref(), Duration::from_millis(1));
        }

        fn renewed(&self) -> Vec<String> {
            self.renewed.lock().unwrap().clone()
        }
    }

    impl OlderAddonGames for Games<'_> {
        /// The add-on "addon" is in every game.
        fn with_older(&self, id: Option<&InstallationId>) -> Vec<InstallationId> {
            self.older
                .lock()
                .unwrap()
                .iter()
                .filter(|game| id.is_none_or(|id| id.0 == **game || id.0 == "addon"))
                .map(|game| InstallationId((*game).to_owned()))
                .collect()
        }

        fn in_play(&self, game: &InstallationId) -> bool {
            self.in_play.lock().unwrap().contains(&game.0.as_str())
        }

        fn runs_on(&self, _: &InstallationId) -> bool {
            let mut left = self.runs_for.lock().unwrap();
            let runs = *left > 0;
            *left = left.saturating_sub(1);
            runs
        }

        fn renew(&self, game: &InstallationId) {
            self.renewed.lock().unwrap().push(game.0.clone());
            (self.during)(game);
            if self.outcome == Outcome::Settled {
                self.older.lock().unwrap().retain(|one| *one != game.0);
            }
        }
    }

    #[test]
    fn a_closed_game_is_tried_alone_and_the_start_or_the_add_on_tries_each() {
        let renewals = AddonRenewals::default();
        let games = Games::new(&["one", "two"]);
        games.run(&renewals, Some("two"));
        assert_eq!(games.renewed(), ["two"]);
        games.run(&renewals, Some("two"));
        assert_eq!(games.renewed(), ["two"]);

        for id in [None, Some("addon")] {
            let games = Games::new(&["one", "two"]);
            games.run(&renewals, id);
            assert_eq!(games.renewed(), ["one", "two"]);
        }
        assert!(renewals.lock().is_empty());
    }

    #[test]
    fn a_game_started_again_waits_for_its_next_end() {
        let renewals = AddonRenewals::default();
        let games = Games::new(&["one"]);
        games.in_play.lock().unwrap().push("one");
        games.run(&renewals, Some("one"));
        assert!(games.renewed().is_empty());
        games.in_play.lock().unwrap().clear();
        games.run(&renewals, Some("one"));
        assert_eq!(games.renewed(), ["one"]);
    }

    #[test]
    fn a_game_that_runs_on_is_waited_for() {
        let renewals = AddonRenewals::default();
        let games = Games::new(&["one"]);
        *games.runs_for.lock().unwrap() = 3;
        games.run(&renewals, None);
        assert_eq!(*games.runs_for.lock().unwrap(), 0);
        assert_eq!(games.renewed(), ["one"]);

        // The other game does not wait for it.
        let games = Games::new(&["one", "two"]);
        *games.runs_for.lock().unwrap() = 1;
        games.run(&renewals, None);
        assert_eq!(games.renewed(), ["two", "one"]);
    }

    #[test]
    fn what_cannot_be_done_is_tried_once_for_each_time_it_is_asked() {
        let renewals = AddonRenewals::default();
        let asked = Mutex::new(true);
        let other = Games::new(&["one"]);
        let mut games = Games::new(&["one"]);
        games.outcome = Outcome::StaysOlder;
        games.run(&renewals, Some("one"));
        assert_eq!(games.renewed().len(), 1);

        // Asked for during the try, by a hold that ended then.
        *asked.lock().unwrap() = false;
        games.during = Box::new(|_| {
            if !std::mem::replace(&mut *asked.lock().unwrap(), true) {
                other.run(&renewals, Some("one"));
            }
        });
        games.run(&renewals, Some("one"));
        assert_eq!(games.renewed().len(), 3);
        assert!(other.renewed().is_empty());
        assert!(renewals.lock().is_empty());
    }
}

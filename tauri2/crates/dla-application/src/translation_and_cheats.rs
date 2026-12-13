//! The launcher's own changes to a game's files, its translation and its
//! cheats, taken out before something else changes those files and put back
//! after: around an update (ADR 0077) and around a fix (ADR 0094).

use std::{fmt, sync::Arc};

use dla_domain::installation::InstallationId;
use serde::Serialize;
use thiserror::Error;

use crate::{
    cheats::CheatService,
    game_translation::{GameTranslationService, TranslationChoices},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherChange {
    Translation,
    Cheats,
}

/// What was taken out, to put back.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TakenOut {
    /// Translation was on, with what the player chose for it.
    pub translation: Option<TranslationChoices>,
    /// Cheats were on, with these switched on.
    pub cheats: Option<Vec<String>>,
}

/// One of the two could not be taken out. The game is as it was.
#[derive(Debug, Error)]
#[error("the {} could not be taken out of the game: {error}", name(*.change))]
pub struct NotTakenOut {
    pub change: LauncherChange,
    pub error: String,
}

/// One of the two could not be put back, and is off.
#[derive(Debug)]
pub struct NotPutBack {
    pub change: LauncherChange,
    pub error: String,
}

impl fmt::Display for NotPutBack {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.change {
            LauncherChange::Translation => {
                write!(
                    formatter,
                    "translation was not turned on again: {}",
                    self.error
                )
            }
            LauncherChange::Cheats => {
                write!(formatter, "cheats were not turned on again: {}", self.error)
            }
        }
    }
}

fn not_taken_out(change: LauncherChange, error: impl fmt::Display) -> NotTakenOut {
    NotTakenOut {
        change,
        error: error.to_string(),
    }
}

fn name(change: LauncherChange) -> &'static str {
    match change {
        LauncherChange::Translation => "translation",
        LauncherChange::Cheats => "cheats",
    }
}

pub struct TranslationAndCheats {
    translation: Arc<GameTranslationService>,
    cheats: Arc<CheatService>,
}

impl TranslationAndCheats {
    pub fn new(translation: Arc<GameTranslationService>, cheats: Arc<CheatService>) -> Self {
        Self {
            translation,
            cheats,
        }
    }

    /// Takes both out of the game's folder, which then holds the game's own
    /// files again. When one cannot be, the other goes back in.
    pub fn take_out(
        &self,
        installation_id: &InstallationId,
        now: &str,
    ) -> Result<TakenOut, NotTakenOut> {
        let cheats = self
            .cheats
            .read(installation_id)
            .map_err(|error| not_taken_out(LauncherChange::Cheats, error))?;
        let mut taken = TakenOut::default();
        if cheats.on {
            taken.cheats = Some(
                cheats
                    .cheats
                    .iter()
                    .filter(|cheat| cheat.on)
                    .map(|cheat| cheat.id.clone())
                    .collect(),
            );
            self.cheats
                .turn_off(installation_id)
                .map_err(|error| not_taken_out(LauncherChange::Cheats, error))?;
        }
        match self.translation.take_out(installation_id) {
            Ok(translation) => taken.translation = translation,
            Err(error) => {
                // The cheats go back in, so the game is as it was.
                let _ = self.put_back(installation_id, &taken, now);
                return Err(not_taken_out(LauncherChange::Translation, error));
            }
        }
        Ok(taken)
    }

    /// Puts what was taken out into the folder the installation is played
    /// from now. Each one that could not be put back is named; the other
    /// still is.
    pub fn put_back(
        &self,
        installation_id: &InstallationId,
        taken: &TakenOut,
        now: &str,
    ) -> Vec<NotPutBack> {
        let mut problems = Vec::new();
        if let Some(choices) = &taken.translation
            && let Err(error) = self.translation.turn_on_again(installation_id, choices)
        {
            problems.push(NotPutBack {
                change: LauncherChange::Translation,
                error: error.to_string(),
            });
        }
        if let Some(on) = &taken.cheats {
            match self.cheats.turn_on(installation_id, now.to_owned()) {
                Ok(_) => {
                    for cheat in on {
                        // A cheat the sheet no longer has is left out.
                        let _ = self.cheats.set(installation_id, cheat, true);
                    }
                }
                Err(error) => problems.push(NotPutBack {
                    change: LauncherChange::Cheats,
                    error: error.to_string(),
                }),
            }
        }
        // The two share a game's plugin list or scripts: each record
        // follows what the other wrote last.
        if taken.translation.is_some() && taken.cheats.is_some() {
            let _ = self.translation.refresh_files(installation_id);
            let _ = self.cheats.refresh(installation_id);
        }
        problems
    }
}

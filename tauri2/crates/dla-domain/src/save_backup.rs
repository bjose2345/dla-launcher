use serde::{Deserialize, Serialize};

use crate::{installation::InstallationId, package::GameVersion};

/// Why the launcher copied a game's saves. A backup the player made stays
/// until they delete it; of the ones the launcher made by itself, only the
/// newest of each reason stay, as many as `kept_automatically` says.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SaveBackupReason {
    Manual,
    AfterPlaying,
    BeforeCheats,
    BeforeRestore,
    /// Made before the game is brought to a newer version; it stays, as a
    /// way back to the saves of the version before.
    BeforeUpdate,
    /// Made before an add-on goes into the game or comes out of it.
    BeforeAddon,
}

impl SaveBackupReason {
    pub const ALL: [Self; 6] = [
        Self::Manual,
        Self::AfterPlaying,
        Self::BeforeCheats,
        Self::BeforeRestore,
        Self::BeforeUpdate,
        Self::BeforeAddon,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::AfterPlaying => "after_playing",
            Self::BeforeCheats => "before_cheats",
            Self::BeforeRestore => "before_restore",
            Self::BeforeUpdate => "before_update",
            Self::BeforeAddon => "before_addon",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|reason| reason.name() == name)
    }

    /// How many backups of this reason stay without the player keeping
    /// them; `None` for the player's own, which all stay.
    pub fn kept_automatically(self) -> Option<usize> {
        match self {
            Self::Manual | Self::BeforeUpdate => None,
            Self::AfterPlaying => Some(10),
            Self::BeforeAddon => Some(5),
            Self::BeforeCheats | Self::BeforeRestore => Some(1),
        }
    }
}

/// One copy of a game's saves in the launcher's own folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveBackup {
    /// Names the backup's folder: digits and capital letters only.
    pub id: String,
    pub installation_id: InstallationId,
    pub made_at: String,
    pub reason: SaveBackupReason,
    /// The player's name for it; empty until they give one.
    pub label: String,
    /// Stays until the player deletes it.
    pub kept: bool,
    pub files: u64,
    pub bytes: u64,
    /// Of the saves copied, to tell whether the game's saves are other
    /// than this backup.
    pub fingerprint: String,
    /// The version of the game the saves were made with, when the launcher
    /// knew it. A backup outlives the version: an update removes none.
    pub version: Option<GameVersion>,
}

/// A game's saves as they are in its folder.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SavesState {
    pub files: u64,
    pub bytes: u64,
    pub fingerprint: String,
}

/// The backups to remove to make room, given every backup of one game,
/// newest first.
pub fn outdated(backups: &[SaveBackup]) -> Vec<&SaveBackup> {
    let mut outdated = Vec::new();
    for reason in SaveBackupReason::ALL {
        let Some(staying) = reason.kept_automatically() else {
            continue;
        };
        outdated.extend(
            backups
                .iter()
                .filter(|backup| backup.reason == reason && !backup.kept)
                .skip(staying),
        );
    }
    outdated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backup(id: u32, reason: SaveBackupReason, kept: bool) -> SaveBackup {
        SaveBackup {
            id: id.to_string(),
            installation_id: InstallationId("installation-1".to_owned()),
            made_at: String::new(),
            reason,
            label: String::new(),
            kept,
            files: 1,
            bytes: 1,
            fingerprint: String::new(),
            version: None,
        }
    }

    #[test]
    fn only_the_newest_automatic_backups_of_each_reason_stay() {
        let mut backups = (0..14)
            .map(|id| backup(id, SaveBackupReason::AfterPlaying, id == 12))
            .collect::<Vec<_>>();
        backups.push(backup(20, SaveBackupReason::BeforeCheats, false));
        backups.push(backup(21, SaveBackupReason::BeforeCheats, false));
        backups.push(backup(22, SaveBackupReason::BeforeRestore, false));
        backups.push(backup(23, SaveBackupReason::Manual, true));
        backups.push(backup(24, SaveBackupReason::Manual, true));

        let ids = outdated(&backups)
            .into_iter()
            .map(|backup| backup.id.as_str())
            .collect::<Vec<_>>();

        assert_eq!(ids, ["10", "11", "13", "21"]);
    }

    #[test]
    fn a_reason_is_stored_by_its_name() {
        for reason in SaveBackupReason::ALL {
            assert_eq!(SaveBackupReason::from_name(reason.name()), Some(reason));
            assert_eq!(
                serde_json::to_value(reason).unwrap(),
                serde_json::Value::from(reason.name())
            );
        }
        assert_eq!(SaveBackupReason::from_name("other"), None);
    }
}

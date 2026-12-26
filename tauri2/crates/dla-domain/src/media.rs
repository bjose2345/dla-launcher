use serde::{Deserialize, Serialize};

use crate::installation::{InstallationId, LaunchActionKind, MediaType, RelativePath};

#[derive(Clone, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct MediaSessionId(pub String);

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSessionKind {
    Work,
    PersonalizedVoice,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaRepeatMode {
    Off,
    All,
    One,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaSessionStatus {
    Active,
    Paused,
    Completed,
    Closed,
    Interrupted,
    Failed,
}

impl MediaSessionStatus {
    pub fn is_open(self) -> bool {
        matches!(self, Self::Active | Self::Paused)
    }
}

/// What of a work's audio plays (ADR 0116): the launcher's own pick, or what
/// the player chose instead.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", content = "of", rename_all = "camelCase")]
pub enum AudioSource {
    #[default]
    Automatic,
    /// One version of the recordings in a folder.
    Version(AudioVersion),
    /// The work's top folder, which has no path of its own.
    TopFolder,
    Folder(RelativePath),
    /// The player's own list of the work's tracks.
    List,
    /// Tracks picked to be heard once: never remembered as the choice.
    Picked(Vec<RelativePath>),
}

/// A track of the player's own list of a work.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioListEntry {
    pub path: RelativePath,
    /// The file is not there now; it stays in the list and does not play.
    pub missing: bool,
}

/// One of the versions a folder of a work has its recordings in.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioVersion {
    /// The folder whose own files these are, or, where it has none, those in
    /// the folders below; none for the work's top folder.
    pub folder: Option<RelativePath>,
    /// The file extension, in lower case.
    pub format: String,
    /// The version that leaves the sound effects out.
    pub plain: bool,
    /// The words of its quality; empty where its name says none.
    pub quality: String,
    pub trial: bool,
}

/// Where the player left what he had chosen of a work's audio.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioPlace {
    pub relative_path: RelativePath,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSessionItem {
    pub ordinal: u32,
    pub installation_id: InstallationId,
    pub work_code: Option<String>,
    pub relative_path: RelativePath,
    pub media_type: MediaType,
    pub size_bytes: Option<u64>,
    pub disc_number: Option<u32>,
    pub track_number: Option<u32>,
    pub bonus: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaProgress {
    pub item_ordinal: u32,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSession {
    pub id: MediaSessionId,
    pub kind: MediaSessionKind,
    pub installation_id: InstallationId,
    pub action: LaunchActionKind,
    pub status: MediaSessionStatus,
    pub repeat_mode: MediaRepeatMode,
    pub shuffle: bool,
    pub items: Vec<MediaSessionItem>,
    pub progress: MediaProgress,
    pub opened_at: String,
    pub updated_at: String,
    pub ended_at: Option<String>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaQueueState {
    pub kind: MediaSessionKind,
    pub installation_id: Option<InstallationId>,
    pub current_installation_id: InstallationId,
    pub current_relative_path: RelativePath,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub repeat_mode: MediaRepeatMode,
    pub shuffle: bool,
    pub updated_at: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaResume {
    pub installation_id: InstallationId,
    pub action: LaunchActionKind,
    pub relative_path: RelativePath,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub updated_at: String,
}

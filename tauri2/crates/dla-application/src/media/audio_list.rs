//! The player's own list of a work's tracks, and how long tracks are (ADR
//! 0117).

use std::collections::{HashMap, HashSet};

use dla_detection::classify_media_type;
use dla_domain::{
    installation::{Installation, InstallationId, LaunchActionKind, MediaType, RelativePath},
    media::{AudioListEntry, AudioSource, MediaSession, MediaSessionId},
};
use serde::Serialize;

use super::{MediaError, MediaSelection, MediaService, checked_ordinal};

/// The tracks whose length is read at once: a screen of rows.
const MAX_LENGTHS: usize = 100;

/// What a work's open session plays.
pub(super) struct PlayingAudio {
    pub(super) session: MediaSessionId,
    pub(super) source: AudioSource,
    /// Above every ordinal the session has used: one that is free again
    /// would name another file to whoever kept it.
    pub(super) next_ordinal: u32,
}

/// A player's list as it is now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedAudioList {
    pub list: Vec<AudioListEntry>,
    /// The open session, where it plays the list and so changed with it.
    pub session: Option<MediaSession>,
}

impl MediaService {
    pub fn audio_list(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<AudioListEntry>, MediaError> {
        let (installation, selection) = self.audio_work(installation_id)?;
        self.list_entries(
            &installation,
            &selection,
            self.sessions.read_audio_list(installation_id)?,
        )
    }

    /// Replaces the player's list. The session that plays it goes on without
    /// a break: `playing`, the track it is at, stays in it even when it left
    /// the list.
    pub fn save_audio_list(
        &self,
        installation_id: &InstallationId,
        mut paths: Vec<RelativePath>,
        playing: Option<&RelativePath>,
    ) -> Result<SavedAudioList, MediaError> {
        let (installation, mut selection) = self.audio_work(installation_id)?;
        let known = self
            .sessions
            .read_audio_list(installation_id)?
            .into_iter()
            .chain(self.audio_sizes(&installation, &selection)?.into_keys())
            .collect::<HashSet<_>>();
        let mut listed = HashSet::new();
        paths.retain(|path| listed.insert(path.clone()));
        if !listed.is_subset(&known) {
            return Err(MediaError::InvalidRequest("a track of the list"));
        }
        self.sessions.save_audio_list(installation_id, &paths)?;
        let list = self.list_entries(&installation, &selection, paths)?;
        selection.source = AudioSource::List;
        let session = self.change_playing_list(&installation, &selection, playing)?;
        Ok(SavedAudioList { list, session })
    }

    /// How long tracks of a work are, in the order asked; none for a file
    /// that cannot be read.
    pub fn audio_lengths(
        &self,
        installation_id: &InstallationId,
        paths: &[RelativePath],
    ) -> Result<Vec<Option<u64>>, MediaError> {
        if paths.len() > MAX_LENGTHS {
            return Err(MediaError::InvalidRequest("number of tracks"));
        }
        let durations = self
            .durations
            .as_ref()
            .ok_or(MediaError::UnsupportedAction)?;
        let (_, selection) = self.audio_work(installation_id)?;
        Ok(paths
            .iter()
            .map(|path| {
                (classify_media_type(path) == MediaType::Audio)
                    .then(|| durations.duration_ms(&selection.root_path, path))
                    .flatten()
            })
            .collect())
    }

    pub(super) fn audio_work(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(Installation, MediaSelection), MediaError> {
        let installation = self.playable_installation(installation_id)?;
        let selection = self.resolve_selection(&installation)?;
        if selection.action != LaunchActionKind::PlayAudio {
            return Err(MediaError::UnsupportedAction);
        }
        Ok((installation, selection))
    }

    /// A work added as a folder is listed as it was scanned, so its files
    /// are looked for too.
    pub(super) fn is_on_disk(&self, selection: &MediaSelection, path: &RelativePath) -> bool {
        self.work_folders
            .as_ref()
            .is_none_or(|disk| disk.has_file(&selection.root_path, path))
    }

    fn list_entries(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
        paths: Vec<RelativePath>,
    ) -> Result<Vec<AudioListEntry>, MediaError> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        let sizes = self.audio_sizes(installation, selection)?;
        Ok(paths
            .into_iter()
            .map(|path| AudioListEntry {
                missing: !sizes.contains_key(&path) || !self.is_on_disk(selection, &path),
                path,
            })
            .collect())
    }

    fn change_playing_list(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
        playing: Option<&RelativePath>,
    ) -> Result<Option<MediaSession>, MediaError> {
        let Some(mut session) = self.sessions.read_open_media_session(&installation.id)? else {
            return Ok(None);
        };
        let mut open = self.lock_playing()?;
        let Some(open) = open
            .get_mut(&installation.id)
            .filter(|open| open.session == session.id && open.source == AudioSource::List)
        else {
            return Ok(None);
        };
        let mut items = match self.resolve_items(installation, selection) {
            Ok(list) => list.items,
            Err(MediaError::EmptyInventory) => Vec::new(),
            Err(error) => return Err(error),
        };
        let ordinals = session
            .items
            .iter()
            .map(|item| (&item.relative_path, item.ordinal))
            .collect::<HashMap<_, _>>();
        for item in &mut items {
            item.ordinal = match ordinals.get(&item.relative_path) {
                Some(ordinal) => *ordinal,
                None => {
                    open.next_ordinal += 1;
                    open.next_ordinal - 1
                }
            };
        }
        let current = session
            .items
            .iter()
            .enumerate()
            .find(|(_, item)| match playing {
                Some(playing) => item.relative_path == *playing,
                None => item.ordinal == session.progress.item_ordinal,
            });
        if let Some((at, current)) = current
            && !items.iter().any(|item| item.ordinal == current.ordinal)
        {
            items.insert(at.min(items.len()), current.clone());
        }
        session.items = items;
        self.sessions.replace_media_session_items(&session)?;
        if let Some(resolved) = self.lock_resolved()?.get_mut(&session.id) {
            resolved.session.items.clone_from(&session.items);
        }
        Ok(Some(session))
    }

    /// What the open session of a work plays from now on.
    pub(super) fn note_playing(
        &self,
        session: &MediaSession,
        source: &AudioSource,
    ) -> Result<(), MediaError> {
        self.lock_playing()?.insert(
            session.installation_id.clone(),
            PlayingAudio {
                session: session.id.clone(),
                source: source.clone(),
                next_ordinal: checked_ordinal(session.items.len())?,
            },
        );
        Ok(())
    }

    pub(super) fn lock_playing(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<InstallationId, PlayingAudio>>, MediaError> {
        self.playing
            .lock()
            .map_err(|_| MediaError::persistence("the playing audio lock is poisoned"))
    }
}

use std::{
    cmp::Ordering,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use dla_detection::{
    AudioTrack, WorkAudio, classify_package_media_files, folded_name, natural_cmp,
};
use dla_domain::{
    installation::{
        ContentItem, Installation, InstallationId, InstallationStatus, LaunchActionKind,
        LaunchTarget, MediaType, RelativePath,
    },
    library::WorkPreferenceKind,
    media::{
        AudioPlace, AudioSource, MediaProgress, MediaQueueState, MediaRepeatMode, MediaResume,
        MediaSession, MediaSessionId, MediaSessionItem, MediaSessionKind, MediaSessionStatus,
    },
    package::PreparedPackageInstallation,
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    installation::{InstallationLibraryError, InstallationStore},
    library_shelves::{LibraryActivityReader, LibraryShelvesError},
    made_subtitles::{
        MadeSubtitleStore, SessionTrack, VoiceTrack, VoiceTracks, VoiceWorkTracks, Wanted,
    },
    package_preparation::{PackagePreparationError, PackagePreparationStore},
    personalization::{WorkPreferenceError, WorkPreferenceStore},
    subtitle_corrections::{
        self, CorrectionsAnswer, SubtitleCorrection, SubtitleCorrectionStore, SubtitleLineChange,
    },
    subtitle_packs::{
        AudioDurations, AudioSubtitlePack, AudioSubtitlePackFetch, PackSubtitles,
        SubtitlePackError, SubtitlePacks,
    },
};

const PERSONALIZED_VOICE_MINIMUM_WORKS: usize = 2;
// The archive classifier's reasons for opening a PDF, and the mark a stored
// PDF action gets once it has been weighed against the work's images.
const CLASSIFIED_PDF_REASONS: [&str; 2] = ["single_pdf", "pdf_document"];
const IMAGES_RULE_CHECKED: &str = "images_rule_checked";
const PERSONALIZED_VOICE_QUEUE_LIMIT: usize = 200;
// Sessions whose assets stay resolved in memory; `close` drops a session, this
// bounds the ones a crashed page never closed.
const RESOLVED_SESSION_LIMIT: usize = 8;

mod audio_files;
mod audio_list;

use audio_list::PlayingAudio;
pub use audio_list::SavedAudioList;

pub use audio_files::{
    AudioFile, AudioFileKind, AudioFileSet, AudioFiles, AudioFolder, FolderFiles, WorkFolderReader,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenMediaSessionRequest {
    pub installation_id: InstallationId,
    pub session_id: MediaSessionId,
    pub opened_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateMediaProgressRequest {
    pub session_id: MediaSessionId,
    pub item_ordinal: u32,
    pub position_ms: u64,
    pub duration_ms: Option<u64>,
    pub completed: bool,
    pub status: MediaSessionStatus,
    pub updated_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UpdateMediaQueueSettingsRequest {
    pub session_id: MediaSessionId,
    pub repeat_mode: MediaRepeatMode,
    pub shuffle: bool,
    pub updated_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenPersonalizedVoiceQueueRequest {
    pub session_id: MediaSessionId,
    pub opened_at: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaInventoryItem {
    pub relative_path: RelativePath,
    pub media_type: MediaType,
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MediaAssetDescriptor {
    pub root_path: String,
    pub item: MediaSessionItem,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioWaveform {
    pub peaks: Vec<f32>,
    pub duration_ms: u64,
}

const LOSSLESS: [&str; 6] = ["wav", "flac", "aif", "aiff", "ape", "tta"];

/// The subtitles of one audio track (ADR 0110), each track's cues as plain
/// text in time order. Paths never leave the backend.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioSubtitles {
    pub tracks: Vec<SubtitleTrack>,
    /// The work's subtitle pack is kept but has none of this track: the
    /// pack is for another version (ADR 0111).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub other_version: bool,
    /// Its subtitles were made on this PC, also when nobody speaks in it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub made: bool,
    /// The model that heard it, when it was made here and the model is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_with: Option<String>,
    /// The lines the player corrected in the whole work (ADR 0118).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub corrected_lines: u32,
    /// The player keeps his corrections over new subtitles, which are all
    /// in now: what fits no line is still to be settled.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub corrections_unsettled: bool,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleTrack {
    pub id: String,
    pub origin: SubtitleOrigin,
    /// A language code such as `ja` or `en`, when the file's name or its
    /// text tells it.
    pub language: Option<String>,
    pub label: String,
    pub cues: Vec<SubtitleCue>,
}

/// Where a track's subtitles come from: a file beside the track, the work's
/// subtitle pack from the Archive (ADR 0111), or made on this PC with the
/// player's speech server (ADR 0112).
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleOrigin {
    File,
    Pack,
    Made,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
    /// The text in Latin letters, on a Japanese track only, when any of it
    /// could be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub romaji: Option<String>,
    /// The player corrected the text (ADR 0118).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub edited: bool,
    /// The line has no text in the track's language yet and stands in
    /// Japanese.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untranslated: bool,
}

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("media request is missing {0}")]
    InvalidRequest(&'static str),
    #[error("installation was not found: {0}")]
    InstallationNotFound(String),
    #[error("media session was not found: {0}")]
    SessionNotFound(String),
    #[error("installation must be ready before its media can be opened")]
    NeedsReview,
    #[error("installation must be explicitly reviewed before its media can be opened")]
    NotReviewed,
    #[error("installation has no explicit media action")]
    MissingAction,
    #[error("the selected action is not a media player or reader action")]
    UnsupportedAction,
    #[error("the selected media target was ignored during installation review")]
    IgnoredTarget,
    #[error("no supported media files were found for the selected action")]
    EmptyInventory,
    #[error("a personalized voice queue requires listening activity from at least {0} works")]
    InsufficientVoiceActivity(usize),
    #[error("media item was not found in this session: {0}")]
    ItemNotFound(u32),
    #[error("media session is already closed")]
    SessionClosed,
    #[error("invalid media progress state")]
    InvalidProgressState,
    #[error("media inventory failed: {0}")]
    Inventory(String),
    #[error("audio waveform failed: {0}")]
    Waveform(String),
    #[error("audio subtitles failed: {0}")]
    Subtitles(String),
    #[error("media persistence failed: {0}")]
    Persistence(String),
    #[error("a fix is being applied to or removed from this game")]
    FixChanging,
    #[error("an add-on is being put into or taken out of this game")]
    AddonChanging,
    #[error(transparent)]
    Preference(#[from] WorkPreferenceError),
    #[error(transparent)]
    Activity(#[from] LibraryShelvesError),
    #[error(transparent)]
    Library(#[from] InstallationLibraryError),
    #[error(transparent)]
    Package(#[from] PackagePreparationError),
}

impl MediaError {
    pub fn inventory(error: impl std::fmt::Display) -> Self {
        Self::Inventory(error.to_string())
    }

    pub fn persistence(error: impl std::fmt::Display) -> Self {
        Self::Persistence(error.to_string())
    }

    pub fn waveform(error: impl std::fmt::Display) -> Self {
        Self::Waveform(error.to_string())
    }

    pub fn subtitles(error: impl std::fmt::Display) -> Self {
        Self::Subtitles(error.to_string())
    }
}

pub trait MediaInventoryReader: Send + Sync {
    fn read_inventory(&self, root_path: &str) -> Result<Vec<MediaInventoryItem>, MediaError>;
}

pub trait AudioWaveformReader: Send + Sync {
    fn read_waveform(
        &self,
        root_path: &str,
        relative_path: &RelativePath,
        bucket_count: u32,
    ) -> Result<AudioWaveform, MediaError>;
}

/// Reads the subtitle tracks found for one audio track of a work. A file that
/// cannot be read is left out; an error means the track itself could not be
/// looked at.
pub trait AudioSubtitleReader: Send + Sync {
    fn read_subtitles(
        &self,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> Result<Vec<SubtitleTrack>, MediaError>;
    /// The cues of one WebVTT file of a subtitle pack, by the same rules and
    /// limit; none when it cannot be read.
    fn read_pack_file(&self, path: &str, language: &str) -> Option<Vec<SubtitleCue>>;
}

/// Japanese text in Latin letters as it is spoken, for a learner to read
/// along (ADR 0110). None when nothing of the text could be read.
pub trait Romanizer: Send + Sync {
    fn romaji(&self, text: &str) -> Option<String>;
}

pub trait MediaSessionStore: Send + Sync {
    fn create_media_session(&self, session: &MediaSession) -> Result<(), MediaError>;
    fn save_media_session(&self, session: &MediaSession) -> Result<(), MediaError>;
    fn read_media_session(
        &self,
        session_id: &MediaSessionId,
    ) -> Result<Option<MediaSession>, MediaError>;
    fn read_open_media_session(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MediaSession>, MediaError>;
    fn read_open_personalized_media_session(&self) -> Result<Option<MediaSession>, MediaError>;
    fn read_media_queue_state(
        &self,
        kind: MediaSessionKind,
        installation_id: Option<&InstallationId>,
    ) -> Result<Option<MediaQueueState>, MediaError>;
    fn read_media_resume(
        &self,
        installation_id: &InstallationId,
        action: LaunchActionKind,
    ) -> Result<Option<MediaResume>, MediaError>;
    /// What the player chose to play of a work, automatic when nothing was.
    fn read_audio_source(
        &self,
        installation_id: &InstallationId,
    ) -> Result<AudioSource, MediaError>;
    fn save_audio_source(
        &self,
        installation_id: &InstallationId,
        source: &AudioSource,
        chosen_at: &str,
    ) -> Result<(), MediaError>;
    /// Where the player left `source` of a work when he chose another.
    fn read_audio_place(
        &self,
        installation_id: &InstallationId,
        source: &AudioSource,
    ) -> Result<Option<AudioPlace>, MediaError>;
    /// The player's own list of a work's tracks, in his order.
    fn read_audio_list(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<RelativePath>, MediaError>;
    fn save_audio_list(
        &self,
        installation_id: &InstallationId,
        paths: &[RelativePath],
    ) -> Result<(), MediaError>;
    /// Writes what the session plays, in the order of its items.
    fn replace_media_session_items(&self, session: &MediaSession) -> Result<(), MediaError>;
    /// Ends the work's open session, if there is one, keeps the place in
    /// what played, creates the session that plays the new choice and
    /// remembers it: all or nothing.
    fn switch_audio_source(&self, change: &AudioSourceChange) -> Result<(), MediaError>;
    fn interrupt_open_media_sessions(
        &self,
        interrupted_at: &str,
        reason: &str,
    ) -> Result<u64, MediaError>;
}

/// A player's change of what of a work's audio plays.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioSourceChange {
    pub ended: Option<MediaSession>,
    /// What played until now, and where the player was in it.
    pub left: Option<(AudioSource, AudioPlace)>,
    pub opened: MediaSession,
    /// The choice to remember; none for tracks played once.
    pub source: Option<AudioSource>,
}

/// Whether a fix is being applied to or removed from an installation (ADR
/// 0094). Its media do not open meanwhile, as its program does not start. An
/// add-on on its way (ADR 0120) answers with the error of its own.
pub trait ChangingFixes: Send + Sync {
    fn fix_changing(&self, installation_id: &InstallationId) -> Result<bool, MediaError>;
}

pub struct MediaService {
    installations: Arc<dyn InstallationStore>,
    preparations: Arc<dyn PackagePreparationStore>,
    sessions: Arc<dyn MediaSessionStore>,
    inventory: Arc<dyn MediaInventoryReader>,
    waveforms: Arc<dyn AudioWaveformReader>,
    subtitles: Option<Arc<dyn AudioSubtitleReader>>,
    subtitle_packs: Option<Arc<SubtitlePacks>>,
    made_subtitles: Option<Arc<dyn MadeSubtitleStore>>,
    corrections: Option<Arc<dyn SubtitleCorrectionStore>>,
    // Corrections are read, changed and saved whole.
    correcting: Mutex<()>,
    romanizer: Option<Arc<dyn Romanizer>>,
    work_folders: Option<Arc<dyn WorkFolderReader>>,
    durations: Option<Arc<dyn AudioDurations>>,
    fixes: Option<Arc<dyn ChangingFixes>>,
    // A session ends with the program, and so does what is known of it here.
    playing: Mutex<HashMap<InstallationId, PlayingAudio>>,
    // The media protocol asks for an asset on every range request, thumbnail
    // and page, and playback saves its position every second; an open session
    // is read once and kept here, with the roots its items resolve to.
    resolved: Mutex<HashMap<MediaSessionId, ResolvedSession>>,
}

struct ResolvedSession {
    session: MediaSession,
    roots: HashMap<InstallationId, String>,
}

impl MediaService {
    pub fn new(
        installations: Arc<dyn InstallationStore>,
        preparations: Arc<dyn PackagePreparationStore>,
        sessions: Arc<dyn MediaSessionStore>,
        inventory: Arc<dyn MediaInventoryReader>,
        waveforms: Arc<dyn AudioWaveformReader>,
    ) -> Self {
        Self {
            installations,
            preparations,
            sessions,
            inventory,
            waveforms,
            subtitles: None,
            subtitle_packs: None,
            made_subtitles: None,
            corrections: None,
            correcting: Mutex::new(()),
            romanizer: None,
            work_folders: None,
            durations: None,
            fixes: None,
            playing: Mutex::new(HashMap::new()),
            resolved: Mutex::new(HashMap::new()),
        }
    }

    pub fn with_fixes(mut self, fixes: Arc<dyn ChangingFixes>) -> Self {
        self.fixes = Some(fixes);
        self
    }

    pub fn with_subtitles(mut self, subtitles: Arc<dyn AudioSubtitleReader>) -> Self {
        self.subtitles = Some(subtitles);
        self
    }

    pub fn with_subtitle_packs(mut self, packs: Arc<SubtitlePacks>) -> Self {
        self.subtitle_packs = Some(packs);
        self
    }

    pub fn with_made_subtitles(mut self, made: Arc<dyn MadeSubtitleStore>) -> Self {
        self.made_subtitles = Some(made);
        self
    }

    pub fn with_subtitle_corrections(
        mut self,
        corrections: Arc<dyn SubtitleCorrectionStore>,
    ) -> Self {
        self.corrections = Some(corrections);
        self
    }

    pub fn with_romanizer(mut self, romanizer: Arc<dyn Romanizer>) -> Self {
        self.romanizer = Some(romanizer);
        self
    }

    pub fn with_work_folders(mut self, folders: Arc<dyn WorkFolderReader>) -> Self {
        self.work_folders = Some(folders);
        self
    }

    pub fn with_durations(mut self, durations: Arc<dyn AudioDurations>) -> Self {
        self.durations = Some(durations);
        self
    }

    pub fn reconcile_after_restart(&self, interrupted_at: &str) -> Result<u64, MediaError> {
        self.lock_resolved()?.clear();
        self.sessions.interrupt_open_media_sessions(
            interrupted_at,
            "the launcher restarted before the media session was closed",
        )
    }

    pub fn read_prepared_package(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<PreparedPackageInstallation>, MediaError> {
        let Some(prepared) = self.preparations.read_prepared_package(installation_id)? else {
            return Ok(None);
        };
        Ok(Some(self.recover_prepared_action(prepared)?))
    }

    fn recover_prepared_action(
        &self,
        mut prepared: PreparedPackageInstallation,
    ) -> Result<PreparedPackageInstallation, MediaError> {
        if prepared.preferred_action.is_none() {
            let inventory = self.inventory.read_inventory(&prepared.destination_root)?;
            let files = inventory
                .into_iter()
                .map(|item| (item.relative_path, item.size_bytes.unwrap_or(0)))
                .collect::<Vec<_>>();
            if let Some(classification) = classify_package_media_files(&files)
                && let Some(action) = classification.launch_candidates.first()
            {
                prepared.content_root = classification.content_root;
                prepared.preferred_action = Some(action.clone());
            }
        } else if awaits_images_check(&prepared) {
            self.recheck_pdf_action(&mut prepared);
        }
        Ok(prepared)
    }

    /// Weighs a PDF picked before images could win against the installed
    /// images once, so a CG set that opened its manual opens its images
    /// without a reinstall. Archive actions only come from the classifier,
    /// so no choice of the user's is replaced.
    fn recheck_pdf_action(&self, prepared: &mut PreparedPackageInstallation) {
        let inventory = match self.inventory.read_inventory(&prepared.destination_root) {
            Ok(inventory) => inventory,
            Err(error) => {
                eprintln!(
                    "could not recheck the start action of {}: {error}",
                    prepared.installation_id.0
                );
                return;
            }
        };
        let files = inventory
            .into_iter()
            .map(|item| (item.relative_path, item.size_bytes.unwrap_or(0)))
            .collect::<Vec<_>>();
        let mut checked = prepared.clone();
        if let Some(classification) = classify_package_media_files(&files)
            && let Some(action) = classification
                .launch_candidates
                .first()
                .filter(|action| action.action == LaunchActionKind::ReadImages)
        {
            checked.content_root = classification.content_root;
            checked.preferred_action = Some(action.clone());
        }
        if let Some(action) = checked.preferred_action.as_mut() {
            action.reason_codes.push(IMAGES_RULE_CHECKED.to_owned());
        }
        match self.preparations.save_prepared_package(&checked) {
            Ok(()) => *prepared = checked,
            Err(error) => eprintln!(
                "could not save the rechecked start action of {}: {error}",
                prepared.installation_id.0
            ),
        }
    }

    pub fn read_prepared_packages(
        &self,
        installation_ids: &[InstallationId],
    ) -> Result<Vec<PreparedPackageInstallation>, MediaError> {
        let mut seen = HashSet::new();
        let mut normalized = Vec::with_capacity(installation_ids.len());
        for installation_id in installation_ids {
            let installation_id = installation_id.0.trim();
            if installation_id.is_empty() || !seen.insert(installation_id.to_owned()) {
                continue;
            }
            normalized.push(InstallationId(installation_id.to_owned()));
        }
        let mut prepared = self
            .preparations
            .read_prepared_packages(&normalized)?
            .into_iter()
            .map(|package| (package.installation_id.clone(), package))
            .collect::<HashMap<_, _>>();
        normalized
            .into_iter()
            .filter_map(|installation_id| prepared.remove(&installation_id))
            .map(|package| self.recover_prepared_action(package))
            .collect()
    }

    pub fn open(&self, request: OpenMediaSessionRequest) -> Result<MediaSession, MediaError> {
        validate_open_request(&request)?;
        if let Some(session) = self
            .sessions
            .read_open_media_session(&request.installation_id)?
        {
            return Ok(session);
        }
        self.refuse_changing_fix(&request.installation_id)?;
        let installation = self.playable_installation(&request.installation_id)?;
        let (selection, list) = self.resolve_current(&installation)?;
        let place = if selection.action == LaunchActionKind::PlayAudio {
            self.audio_place_kept(&installation.id, &selection.source, &list)?
        } else {
            None
        };
        let session = self.new_work_session(request, selection.action, list, place)?;
        self.sessions.create_media_session(&session)?;
        self.note_playing(&session, &selection.source)?;
        self.close_if_a_fix_began(session)
    }

    /// Plays `source` of a work from now on, and remembers it, unless it is
    /// tracks picked to be heard once. The work's
    /// open session ends and a new one starts, unless it plays the same
    /// tracks already; nothing changes when there is nothing to play. The
    /// recording that plays goes on in the version chosen; otherwise the
    /// player comes back to where he left `source`.
    pub fn open_audio_source(
        &self,
        request: OpenMediaSessionRequest,
        source: AudioSource,
    ) -> Result<MediaSession, MediaError> {
        validate_open_request(&request)?;
        self.refuse_changing_fix(&request.installation_id)?;
        let (installation, mut selection) = self.audio_work(&request.installation_id)?;
        let source = self.settled_source(&installation, &selection, source)?;
        let remembered = (!matches!(source, AudioSource::Picked(_))).then(|| source.clone());
        selection.source = source.clone();
        let list = self.resolve_items(&installation, &selection)?;
        if !list
            .items
            .iter()
            .any(|item| self.is_on_disk(&selection, &item.relative_path))
        {
            return Err(MediaError::EmptyInventory);
        }
        let open = self
            .sessions
            .read_open_media_session(&request.installation_id)?;
        if let Some(open) = &open
            && open
                .items
                .iter()
                .map(|item| &item.relative_path)
                .eq(list.items.iter().map(|item| &item.relative_path))
        {
            if let Some(source) = remembered {
                self.sessions.save_audio_source(
                    &request.installation_id,
                    &source,
                    &request.opened_at,
                )?;
                self.note_playing(open, &source)?;
            }
            return Ok(open.clone());
        }
        let left = self.audio_place_left(&installation, open.as_ref())?;
        let place = self
            .sessions
            .read_audio_place(&request.installation_id, &source)?;
        let session = self.new_work_session(request, selection.action, list, place)?;
        let ended = open.map(|open| MediaSession {
            status: MediaSessionStatus::Closed,
            updated_at: session.opened_at.clone(),
            ended_at: Some(session.opened_at.clone()),
            ..open
        });
        let change = AudioSourceChange {
            ended,
            left,
            opened: session.clone(),
            source: remembered,
        };
        self.sessions.switch_audio_source(&change)?;
        self.note_playing(&session, &source)?;
        if let Some(ended) = &change.ended {
            self.lock_resolved()?.remove(&ended.id);
        }
        self.close_if_a_fix_began(session)
    }

    /// What of a work's audio plays, or would when it is opened: the
    /// player's choice, or Automatic where the work has none of it now.
    pub fn playing_audio(
        &self,
        installation_id: &InstallationId,
    ) -> Result<AudioSource, MediaError> {
        let (installation, mut selection) = self.audio_work(installation_id)?;
        if let Some(open) = self.sessions.read_open_media_session(installation_id)?
            && let Some(playing) = self
                .lock_playing()?
                .get(installation_id)
                .filter(|playing| playing.session == open.id)
        {
            return Ok(playing.source.clone());
        }
        let chosen = self.sessions.read_audio_source(installation_id)?;
        selection.source = self.settled_source(&installation, &selection, chosen)?;
        match self.resolve_items(&installation, &selection) {
            Ok(_) => Ok(selection.source),
            Err(MediaError::EmptyInventory) => Ok(AudioSource::Automatic),
            Err(error) => Err(error),
        }
    }

    fn settled_source(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
        source: AudioSource,
    ) -> Result<AudioSource, MediaError> {
        let paths = self
            .audio_sizes(installation, selection)?
            .into_keys()
            .collect::<Vec<_>>();
        let root = audio_files::work_folder(installation, selection).unwrap_or_default();
        Ok(WorkAudio::read(&paths).settled(source, root))
    }

    /// Where the player left `source`, for a work that last played
    /// something else, such as tracks picked to be heard once.
    fn audio_place_kept(
        &self,
        installation_id: &InstallationId,
        source: &AudioSource,
        list: &MediaList,
    ) -> Result<Option<AudioPlace>, MediaError> {
        let last = self
            .sessions
            .read_media_queue_state(MediaSessionKind::Work, Some(installation_id))?
            .map(|state| state.current_relative_path);
        if last.is_none_or(|last| {
            list.items
                .iter()
                .any(|item| item.relative_path == *list.kept(&last))
        }) {
            return Ok(None);
        }
        self.sessions.read_audio_place(installation_id, source)
    }

    fn audio_sizes(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
    ) -> Result<BTreeMap<RelativePath, Option<u64>>, MediaError> {
        Ok(self
            .read_files(installation, selection)?
            .into_iter()
            .filter(|item| item.media_type == MediaType::Audio)
            .map(|item| (item.relative_path, item.size_bytes))
            .collect())
    }

    /// Where the player is in what plays now, to come back to.
    fn audio_place_left(
        &self,
        installation: &Installation,
        open: Option<&MediaSession>,
    ) -> Result<Option<(AudioSource, AudioPlace)>, MediaError> {
        let place = if let Some(open) = open {
            open.items
                .iter()
                .find(|item| item.ordinal == open.progress.item_ordinal)
                .map(|item| AudioPlace {
                    relative_path: item.relative_path.clone(),
                    position_ms: open.progress.position_ms,
                    duration_ms: open.progress.duration_ms,
                    completed: open.progress.completed,
                    updated_at: open.progress.updated_at.clone(),
                })
        } else {
            self.sessions
                .read_media_resume(&installation.id, LaunchActionKind::PlayAudio)?
                .map(|resume| AudioPlace {
                    relative_path: resume.relative_path,
                    position_ms: resume.position_ms,
                    duration_ms: resume.duration_ms,
                    completed: resume.completed,
                    updated_at: resume.updated_at,
                })
        };
        let Some(place) = place else {
            return Ok(None);
        };
        Ok(match self.playing_audio(&installation.id)? {
            AudioSource::Picked(_) => None,
            source => Some((source, place)),
        })
    }

    fn playable_installation(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Installation, MediaError> {
        let installation = self
            .installations
            .read(installation_id)?
            .ok_or_else(|| MediaError::InstallationNotFound(installation_id.0.clone()))?;
        validate_installation(&installation)?;
        Ok(installation)
    }

    fn new_work_session(
        &self,
        request: OpenMediaSessionRequest,
        action: LaunchActionKind,
        list: MediaList,
        left_at: Option<AudioPlace>,
    ) -> Result<MediaSession, MediaError> {
        let queue_state = self
            .sessions
            .read_media_queue_state(MediaSessionKind::Work, Some(&request.installation_id))?;
        let queue_place = queue_state
            .as_ref()
            .filter(|state| state.current_installation_id == request.installation_id)
            .map(|state| list.kept(&state.current_relative_path).clone());
        let resume = self
            .sessions
            .read_media_resume(&request.installation_id, action)?
            .map(|resume| MediaResume {
                relative_path: list.kept(&resume.relative_path).clone(),
                ..resume
            });
        let left_at = left_at.map(|place| AudioPlace {
            relative_path: list.kept(&place.relative_path).clone(),
            ..place
        });
        let items = list.items;
        let progress = initial_progress(
            &items,
            queue_state.as_ref(),
            queue_place.as_ref(),
            resume,
            left_at,
            &request.opened_at,
        );
        Ok(MediaSession {
            id: request.session_id,
            kind: MediaSessionKind::Work,
            installation_id: request.installation_id,
            action,
            status: MediaSessionStatus::Active,
            repeat_mode: queue_state
                .as_ref()
                .map_or(MediaRepeatMode::Off, |state| state.repeat_mode),
            shuffle: queue_state.as_ref().is_some_and(|state| state.shuffle),
            items,
            progress,
            opened_at: request.opened_at.clone(),
            updated_at: request.opened_at,
            ended_at: None,
            error: None,
        })
    }

    /// A fix that began meanwhile saw no open session: it checks for one
    /// after writing its intent, so one of the two sees the other.
    fn close_if_a_fix_began(&self, session: MediaSession) -> Result<MediaSession, MediaError> {
        if let Err(error) = self.refuse_changing_fix(&session.installation_id) {
            let mut closed = session;
            closed.status = MediaSessionStatus::Closed;
            closed.ended_at = Some(closed.opened_at.clone());
            self.sessions.save_media_session(&closed)?;
            return Err(error);
        }
        Ok(session)
    }

    fn refuse_changing_fix(&self, installation_id: &InstallationId) -> Result<(), MediaError> {
        match &self.fixes {
            Some(fixes) if fixes.fix_changing(installation_id)? => Err(MediaError::FixChanging),
            _ => Ok(()),
        }
    }

    pub fn list_items(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<MediaSessionItem>, MediaError> {
        self.list_items_in_root(installation_id)
            .map(|(_, items)| items)
    }

    /// The work's media items and the folder their paths are relative to:
    /// the installed copy when there is one, the work's own folder otherwise.
    pub fn list_items_in_root(
        &self,
        installation_id: &InstallationId,
    ) -> Result<(String, Vec<MediaSessionItem>), MediaError> {
        let installation = self.playable_installation(installation_id)?;
        let (selection, list) = self.resolve_current(&installation)?;
        Ok((selection.root_path, list.items))
    }

    /// The waveform of one track of an open audio session.
    pub fn read_audio_waveform(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
        bucket_count: u32,
    ) -> Result<AudioWaveform, MediaError> {
        if !(16..=2_048).contains(&bucket_count) {
            return Err(MediaError::InvalidRequest("waveform bucket count"));
        }
        let (asset, _) = self.open_audio_track(session_id, ordinal)?;
        self.waveforms
            .read_waveform(&asset.root_path, &asset.item.relative_path, bucket_count)
    }

    /// The subtitles of one track of an open audio session, with the
    /// player's corrections laid over them.
    pub fn read_audio_subtitles(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<AudioSubtitles, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let read = self.uncorrected_subtitles(
            &installation,
            &asset.root_path,
            &asset.item.relative_path,
            asset.item.work_code.as_deref(),
        )?;
        let corrections = self.subtitle_corrections(&installation.id)?;
        self.corrected(
            read,
            &installation.id,
            &asset.item.relative_path,
            &corrections,
        )
    }

    /// Changes texts of one line of a track, or brings their originals back,
    /// and answers the track's subtitles as they show now.
    pub fn correct_audio_subtitles(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
        changes: &[SubtitleLineChange],
    ) -> Result<AudioSubtitles, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let Some(store) = &self.corrections else {
            return Err(MediaError::UnsupportedAction);
        };
        let path = &asset.item.relative_path;
        let read = self.uncorrected_subtitles(
            &installation,
            &asset.root_path,
            path,
            asset.item.work_code.as_deref(),
        )?;
        let _correcting = self.lock_corrections();
        let (own, mut corrections): (Vec<_>, Vec<_>) = store
            .read_subtitle_corrections(&installation.id)?
            .into_iter()
            .partition(|correction| correction.relative_path == *path);
        corrections.extend(subtitle_corrections::change(
            &read.tracks,
            path,
            own,
            changes,
        )?);
        store.save_subtitle_corrections(&installation.id, &corrections)?;
        self.corrected(read, &installation.id, path, &corrections)
    }

    /// What the player answered when new subtitles come over his
    /// corrections, once they are asked for: they go, or they wait to be
    /// settled on the new lines.
    pub fn answer_corrections(
        &self,
        installation_id: &InstallationId,
        answer: Option<CorrectionsAnswer>,
    ) -> Result<(), MediaError> {
        let (Some(store), Some(answer)) = (&self.corrections, answer) else {
            return Ok(());
        };
        let _correcting = self.lock_corrections();
        let corrections = match answer {
            CorrectionsAnswer::Replace => Vec::new(),
            CorrectionsAnswer::Keep => store
                .read_subtitle_corrections(installation_id)?
                .into_iter()
                .map(|correction| SubtitleCorrection {
                    unsettled: true,
                    ..correction
                })
                .collect(),
        };
        store.save_subtitle_corrections(installation_id, &corrections)
    }

    /// Puts the corrections the player keeps on the lines of the new
    /// subtitles of the work and removes those that fit none, once every
    /// new line is in. Answers how many lines lost theirs. A track without
    /// subtitles, such as after a cancel, keeps its corrections.
    pub fn settle_corrections(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<u32, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let Some(store) = &self.corrections else {
            return Ok(0);
        };
        let _correcting = self.lock_corrections();
        let corrections = store.read_subtitle_corrections(&installation.id)?;
        if !self.unsettled(&installation.id, &corrections) {
            return Ok(0);
        }
        let mut tracks: BTreeMap<_, Vec<_>> = BTreeMap::new();
        for correction in corrections {
            tracks
                .entry(correction.relative_path.clone())
                .or_default()
                .push(correction);
        }
        let mut kept = Vec::new();
        let mut lost = Vec::new();
        for (path, corrections) in tracks {
            let read = self.uncorrected_subtitles(
                &installation,
                &asset.root_path,
                &path,
                asset.item.work_code.as_deref(),
            );
            match read {
                Ok(read) if !read.tracks.is_empty() => {
                    let settled = subtitle_corrections::settle(&read.tracks, corrections);
                    kept.extend(settled.0);
                    lost.extend(settled.1);
                }
                _ => kept.extend(
                    corrections
                        .into_iter()
                        .map(|correction| SubtitleCorrection {
                            unsettled: false,
                            ..correction
                        }),
                ),
            }
        }
        store.save_subtitle_corrections(&installation.id, &kept)?;
        Ok(subtitle_corrections::corrected_lines(&lost))
    }

    fn subtitle_corrections(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleCorrection>, MediaError> {
        self.corrections.as_ref().map_or_else(
            || Ok(Vec::new()),
            |store| store.read_subtitle_corrections(installation_id),
        )
    }

    /// Whether corrections wait to be settled and the work's new subtitles
    /// are all in: a work being made, paused or failed is not made yet.
    fn unsettled(
        &self,
        installation_id: &InstallationId,
        corrections: &[SubtitleCorrection],
    ) -> bool {
        corrections.iter().any(|correction| correction.unsettled)
            && self.made_subtitles.as_ref().is_none_or(|made| {
                made.record(installation_id)
                    .is_ok_and(|record| record.is_none_or(|record| record.wanted == Wanted::Done))
            })
    }

    fn lock_corrections(&self) -> MutexGuard<'_, ()> {
        self.correcting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// The track's subtitles as the player sees them: his corrections of
    /// the work laid over what was read, then the romaji of every Japanese
    /// line, corrected or not.
    fn corrected(
        &self,
        mut subtitles: AudioSubtitles,
        installation_id: &InstallationId,
        relative_path: &RelativePath,
        corrections: &[SubtitleCorrection],
    ) -> Result<AudioSubtitles, MediaError> {
        let own = corrections
            .iter()
            .filter(|correction| correction.relative_path == *relative_path)
            .cloned()
            .collect::<Vec<_>>();
        subtitle_corrections::apply(&mut subtitles.tracks, &own);
        if let Some(romanizer) = &self.romanizer {
            for track in &mut subtitles.tracks {
                let japanese = track.language.as_deref() == Some("ja");
                for cue in &mut track.cues {
                    if japanese || cue.untranslated {
                        cue.romaji = romanizer.romaji(&cue.text);
                    }
                }
            }
        }
        subtitles.corrected_lines = subtitle_corrections::corrected_lines(corrections);
        subtitles.corrections_unsettled = self.unsettled(installation_id, corrections);
        Ok(subtitles)
    }

    /// The subtitles of a track as their sources have them: read beside the
    /// track, then from the work's subtitle pack for the languages the files
    /// beside it lack, then from the subtitles made on this PC for the
    /// languages still missing.
    fn uncorrected_subtitles(
        &self,
        installation: &Installation,
        root_path: &str,
        relative_path: &RelativePath,
        work_code: Option<&str>,
    ) -> Result<AudioSubtitles, MediaError> {
        let Some(reader) = &self.subtitles else {
            return Ok(AudioSubtitles::default());
        };
        let mut tracks = reader.read_subtitles(root_path, relative_path)?;
        let mut other_version = false;
        if let (Some(packs), Some(work)) = (&self.subtitle_packs, work_code) {
            let prepared = self.preparations.read_prepared_package(&installation.id)?;
            match packs.subtitles(work, prepared.as_ref(), root_path, relative_path) {
                PackSubtitles::None => {}
                PackSubtitles::OtherVersion => other_version = true,
                PackSubtitles::Files(files) => {
                    let beside = tracks
                        .iter()
                        .filter_map(|track| track.language.clone())
                        .collect::<HashSet<_>>();
                    for (language, path) in files {
                        if beside.contains(&language) {
                            continue;
                        }
                        let Some(cues) = reader.read_pack_file(&path, &language) else {
                            continue;
                        };
                        tracks.push(SubtitleTrack {
                            id: format!("pack-{language}"),
                            origin: SubtitleOrigin::Pack,
                            label: language.clone(),
                            language: Some(language),
                            cues,
                        });
                    }
                }
            }
        }
        let mut made_here = false;
        let mut made_with = None;
        if let Some(made) = &self.made_subtitles {
            let present = tracks
                .iter()
                .filter_map(|track| track.language.clone())
                .collect::<HashSet<_>>();
            let track = made.subtitles(&installation.id, root_path, relative_path);
            made_with = track.heard_with;
            for (language, cues) in track.languages {
                made_here = true;
                if cues.is_empty() || present.contains(&language) {
                    continue;
                }
                tracks.push(SubtitleTrack {
                    id: format!("made-{language}"),
                    origin: SubtitleOrigin::Made,
                    label: language.clone(),
                    language: Some(language),
                    cues,
                });
            }
        }
        Ok(AudioSubtitles {
            tracks,
            other_version,
            made: made_here,
            made_with,
            ..AudioSubtitles::default()
        })
    }

    /// What the Text tab offers for the subtitle pack of the work of one
    /// track of an open audio session (ADR 0111).
    pub fn audio_subtitle_pack(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<AudioSubtitlePack, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let (Some(packs), Some(work)) = (&self.subtitle_packs, asset.item.work_code.as_deref())
        else {
            return Ok(AudioSubtitlePack::None);
        };
        let prepared = self.preparations.read_prepared_package(&installation.id)?;
        Ok(packs.offer(work, prepared.as_ref()))
    }

    /// Fetches the subtitle pack of the work of one track of an open audio
    /// session. A pack that cannot be fetched is told apart only as far as
    /// the listener can act on it.
    pub fn fetch_audio_subtitle_pack(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
        corrections: Option<CorrectionsAnswer>,
    ) -> Result<AudioSubtitlePackFetch, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let (Some(packs), Some(work)) = (&self.subtitle_packs, asset.item.work_code.as_deref())
        else {
            return Ok(AudioSubtitlePackFetch::Unavailable);
        };
        let prepared = self.preparations.read_prepared_package(&installation.id)?;
        Ok(match packs.fetch(work, prepared.as_ref()) {
            Ok(()) => {
                self.answer_corrections(&installation.id, corrections)?;
                AudioSubtitlePackFetch::Fetched
            }
            Err(SubtitlePackError::SignedOut) => AudioSubtitlePackFetch::SignedOut,
            Err(SubtitlePackError::Refused) => AudioSubtitlePackFetch::Refused,
            Err(SubtitlePackError::Unavailable(_) | SubtitlePackError::Cache(_)) => {
                AudioSubtitlePackFetch::Unavailable
            }
        })
    }

    fn open_audio_track(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<(MediaAssetDescriptor, Installation), MediaError> {
        let asset = self.resolve_asset(session_id, ordinal)?;
        if asset.item.media_type != MediaType::Audio {
            return Err(MediaError::UnsupportedAction);
        }
        let installation = self
            .installations
            .read(&asset.item.installation_id)?
            .ok_or_else(|| {
                MediaError::InstallationNotFound(asset.item.installation_id.0.clone())
            })?;
        validate_installation(&installation)?;
        Ok((asset, installation))
    }

    pub fn update_queue_settings(
        &self,
        request: UpdateMediaQueueSettingsRequest,
    ) -> Result<MediaSession, MediaError> {
        if request.updated_at.trim().is_empty() {
            return Err(MediaError::InvalidRequest("updated timestamp"));
        }
        let mut session = self.open_session(&request.session_id)?;
        if !session.status.is_open() {
            return Err(MediaError::SessionClosed);
        }
        session.repeat_mode = request.repeat_mode;
        session.shuffle = request.shuffle;
        session.updated_at = request.updated_at;
        self.sessions.save_media_session(&session)?;
        self.remember(session.clone())?;
        Ok(session)
    }

    pub fn read(&self, session_id: &MediaSessionId) -> Result<MediaSession, MediaError> {
        self.sessions
            .read_media_session(session_id)?
            .ok_or_else(|| MediaError::SessionNotFound(session_id.0.clone()))
    }

    pub fn update_progress(
        &self,
        request: UpdateMediaProgressRequest,
    ) -> Result<MediaSession, MediaError> {
        if request.updated_at.trim().is_empty() {
            return Err(MediaError::InvalidRequest("updated timestamp"));
        }
        if !matches!(
            request.status,
            MediaSessionStatus::Active | MediaSessionStatus::Paused | MediaSessionStatus::Completed
        ) {
            return Err(MediaError::InvalidProgressState);
        }
        if request.completed != (request.status == MediaSessionStatus::Completed) {
            return Err(MediaError::InvalidProgressState);
        }
        let mut session = self.open_session(&request.session_id)?;
        // A reader finishes a work at its last page but stays open on it;
        // turning back keeps the session completed and its place saved.
        let stays_completed = session.status == MediaSessionStatus::Completed
            && request.status == MediaSessionStatus::Completed;
        if !session.status.is_open() && !stays_completed {
            return Err(MediaError::SessionClosed);
        }
        if !session
            .items
            .iter()
            .any(|item| item.ordinal == request.item_ordinal)
        {
            return Err(MediaError::ItemNotFound(request.item_ordinal));
        }
        let position_ms = request.duration_ms.map_or(request.position_ms, |duration| {
            request.position_ms.min(duration)
        });
        session.progress = MediaProgress {
            item_ordinal: request.item_ordinal,
            position_ms,
            duration_ms: request.duration_ms,
            completed: request.completed,
            updated_at: request.updated_at.clone(),
        };
        session.status = request.status;
        session.updated_at = request.updated_at.clone();
        if request.status == MediaSessionStatus::Completed {
            session.ended_at = Some(request.updated_at);
        }
        self.sessions.save_media_session(&session)?;
        self.remember(session.clone())?;
        Ok(session)
    }

    pub fn close(
        &self,
        session_id: &MediaSessionId,
        closed_at: String,
    ) -> Result<MediaSession, MediaError> {
        if closed_at.trim().is_empty() {
            return Err(MediaError::InvalidRequest("closed timestamp"));
        }
        self.lock_resolved()?.remove(session_id);
        let mut session = self.read(session_id)?;
        if session.status.is_open() {
            session.status = MediaSessionStatus::Closed;
            session.updated_at = closed_at.clone();
            session.ended_at = Some(closed_at);
            self.sessions.save_media_session(&session)?;
        }
        Ok(session)
    }

    pub fn resolve_asset(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<MediaAssetDescriptor, MediaError> {
        let (item, root_path) = match self.resolved_item(session_id, ordinal)? {
            Some(resolved) => resolved,
            None => {
                let session = self.open_session(session_id)?;
                if matches!(
                    session.status,
                    MediaSessionStatus::Closed
                        | MediaSessionStatus::Interrupted
                        | MediaSessionStatus::Failed
                ) {
                    return Err(MediaError::SessionClosed);
                }
                let item = session
                    .items
                    .into_iter()
                    .find(|item| item.ordinal == ordinal)
                    .ok_or(MediaError::ItemNotFound(ordinal))?;
                (item, None)
            }
        };
        let root_path = match root_path {
            Some(root_path) => root_path,
            None => {
                let installation =
                    self.installations
                        .read(&item.installation_id)?
                        .ok_or_else(|| {
                            MediaError::InstallationNotFound(item.installation_id.0.clone())
                        })?;
                let root_path = self
                    .preparations
                    .read_prepared_package(&installation.id)?
                    .map_or(installation.root_path, |prepared| prepared.destination_root);
                if let Some(resolved) = self.lock_resolved()?.get_mut(session_id) {
                    resolved
                        .roots
                        .insert(item.installation_id.clone(), root_path.clone());
                }
                root_path
            }
        };
        Ok(MediaAssetDescriptor { root_path, item })
    }

    fn resolved_item(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<Option<(MediaSessionItem, Option<String>)>, MediaError> {
        let resolved = self.lock_resolved()?;
        let Some(entry) = resolved.get(session_id) else {
            return Ok(None);
        };
        let item = entry
            .session
            .items
            .iter()
            .find(|item| item.ordinal == ordinal)
            .ok_or(MediaError::ItemNotFound(ordinal))?;
        let root_path = entry.roots.get(&item.installation_id).cloned();
        Ok(Some((item.clone(), root_path)))
    }

    /// The session as last written, from memory once it has been read while
    /// open; closed sessions are read from the store every time.
    fn open_session(&self, session_id: &MediaSessionId) -> Result<MediaSession, MediaError> {
        if let Some(entry) = self.lock_resolved()?.get(session_id) {
            return Ok(entry.session.clone());
        }
        let session = self.read(session_id)?;
        if !matches!(
            session.status,
            MediaSessionStatus::Closed
                | MediaSessionStatus::Interrupted
                | MediaSessionStatus::Failed
        ) {
            self.remember(session.clone())?;
        }
        Ok(session)
    }

    // Progress writes overlap only with each other; the later state stays.
    fn remember(&self, session: MediaSession) -> Result<(), MediaError> {
        let mut resolved = self.lock_resolved()?;
        match resolved.get_mut(&session.id) {
            Some(entry) => {
                // What it plays may have changed since `session` was read.
                if session.updated_at >= entry.session.updated_at {
                    let items = std::mem::take(&mut entry.session.items);
                    entry.session = MediaSession { items, ..session };
                }
            }
            None => {
                if resolved.len() >= RESOLVED_SESSION_LIMIT {
                    resolved.clear();
                }
                resolved.insert(
                    session.id.clone(),
                    ResolvedSession {
                        session,
                        roots: HashMap::new(),
                    },
                );
            }
        }
        Ok(())
    }

    fn lock_resolved(
        &self,
    ) -> Result<std::sync::MutexGuard<'_, HashMap<MediaSessionId, ResolvedSession>>, MediaError>
    {
        self.resolved
            .lock()
            .map_err(|_| MediaError::persistence("the resolved media sessions lock is poisoned"))
    }

    fn resolve_selection(&self, installation: &Installation) -> Result<MediaSelection, MediaError> {
        if let Some(prepared) = self.read_prepared_package(&installation.id)? {
            let action = prepared.preferred_action.ok_or(MediaError::MissingAction)?;
            // An installed image set reads every folder it unpacked, not only
            // the folder of the image it opens at.
            let target = if action.action == LaunchActionKind::ReadImages {
                LaunchTarget::InstallationRoot
            } else {
                LaunchTarget::RelativePath(action.relative_path)
            };
            return Ok(MediaSelection {
                root_path: prepared.destination_root,
                action: action.action,
                target,
                source: AudioSource::Automatic,
                prepared: true,
            });
        }
        let selected = installation
            .overrides
            .preferred_action
            .clone()
            .ok_or(MediaError::MissingAction)?;
        Ok(MediaSelection {
            root_path: installation.root_path.clone(),
            action: selected.action,
            target: selected.target,
            source: AudioSource::Automatic,
            prepared: false,
        })
    }

    /// What the work plays or shows now, with the player's choice of audio.
    /// A chosen folder that has no track any more plays the launcher's pick;
    /// the choice stays, for a folder that comes back.
    fn resolve_current(
        &self,
        installation: &Installation,
    ) -> Result<(MediaSelection, MediaList), MediaError> {
        let mut selection = self.resolve_selection(installation)?;
        if selection.action == LaunchActionKind::PlayAudio {
            selection.source = self.sessions.read_audio_source(&installation.id)?;
        }
        let list = match self.resolve_items(installation, &selection) {
            Err(MediaError::EmptyInventory) if selection.source != AudioSource::Automatic => {
                selection.source = AudioSource::Automatic;
                self.resolve_items(installation, &selection)?
            }
            resolved => resolved?,
        };
        Ok((selection, list))
    }

    fn read_files(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
    ) -> Result<Vec<MediaInventoryItem>, MediaError> {
        if selection.prepared {
            self.inventory.read_inventory(&selection.root_path)
        } else {
            Ok(direct_inventory(installation))
        }
    }

    fn resolve_items(
        &self,
        installation: &Installation,
        selection: &MediaSelection,
    ) -> Result<MediaList, MediaError> {
        let media_type = media_type_for_action(selection.action)?;
        let mut matching = self
            .read_files(installation, selection)?
            .into_iter()
            .filter(|item| item.media_type == media_type)
            .filter(|item| selection.includes(&item.relative_path))
            .collect::<Vec<_>>();
        if matching.is_empty() {
            if selection.source == AudioSource::Automatic
                && ignored_target(installation, &selection.target)
            {
                return Err(MediaError::IgnoredTarget);
            }
            return Err(MediaError::EmptyInventory);
        }
        let manual_order = manual_order(installation);
        if selection.action == LaunchActionKind::PlayAudio {
            let picked = match &selection.source {
                AudioSource::List => Some(self.sessions.read_audio_list(&installation.id)?),
                AudioSource::Picked(paths) => Some(paths.clone()),
                _ => None,
            };
            let in_order = picked.is_some();
            let source = picked.map_or_else(
                || selection.source.clone(),
                |mut paths| {
                    paths.retain(|path| self.is_on_disk(selection, path));
                    AudioSource::Picked(paths)
                },
            );
            let listed = listed_audio(matching, &source);
            if listed.is_empty() {
                return Err(MediaError::EmptyInventory);
            }
            let copies = listed
                .iter()
                .flat_map(|ListedAudio { track, .. }| {
                    track
                        .copies
                        .iter()
                        .map(|copy| (copy.clone(), track.relative_path.clone()))
                })
                .collect();
            return Ok(MediaList {
                items: audio_tracks(installation, listed, &manual_order, in_order)?,
                copies,
            });
        }
        matching.sort_by(|left, right| compare_media_items(left, right, &manual_order));
        let items = matching
            .into_iter()
            .enumerate()
            .map(|(ordinal, item)| {
                Ok(MediaSessionItem {
                    ordinal: checked_ordinal(ordinal)?,
                    installation_id: installation.id.clone(),
                    work_code: installation
                        .effective_catalog_work_code()
                        .map(str::to_owned),
                    relative_path: item.relative_path,
                    media_type: item.media_type,
                    size_bytes: item.size_bytes,
                    disc_number: None,
                    track_number: None,
                    bonus: false,
                })
            })
            .collect::<Result<_, MediaError>>()?;
        Ok(MediaList {
            items,
            copies: HashMap::new(),
        })
    }

    fn voice_queue_items(&self, installation: &Installation) -> Result<MediaList, MediaError> {
        validate_installation(installation)?;
        if self.resolve_selection(installation)?.action != LaunchActionKind::PlayAudio {
            return Err(MediaError::UnsupportedAction);
        }
        self.resolve_current(installation).map(|(_, list)| list)
    }
}

pub struct PersonalizedVoiceQueueService {
    media: Arc<MediaService>,
    installations: Arc<dyn InstallationStore>,
    sessions: Arc<dyn MediaSessionStore>,
    preferences: Arc<dyn WorkPreferenceStore>,
    activity: Arc<dyn LibraryActivityReader>,
}

impl PersonalizedVoiceQueueService {
    pub fn new(
        media: Arc<MediaService>,
        installations: Arc<dyn InstallationStore>,
        sessions: Arc<dyn MediaSessionStore>,
        preferences: Arc<dyn WorkPreferenceStore>,
        activity: Arc<dyn LibraryActivityReader>,
    ) -> Self {
        Self {
            media,
            installations,
            sessions,
            preferences,
            activity,
        }
    }

    pub fn open(
        &self,
        request: OpenPersonalizedVoiceQueueRequest,
    ) -> Result<MediaSession, MediaError> {
        if request.session_id.0.trim().is_empty() {
            return Err(MediaError::InvalidRequest("session ID"));
        }
        if request.opened_at.trim().is_empty() {
            return Err(MediaError::InvalidRequest("opened timestamp"));
        }
        if let Some(session) = self.sessions.read_open_personalized_media_session()? {
            return Ok(session);
        }

        let preferences = self
            .preferences
            .list_work_preferences()?
            .into_iter()
            .map(|preference| {
                (
                    canonical_work_code(&preference.work_code),
                    preference.preference,
                )
            })
            .collect::<HashMap<_, _>>();
        let mut recent = self.activity.read_library_activity()?.recent;
        recent.sort_by(|left, right| {
            right
                .occurred_at
                .cmp(&left.occurred_at)
                .then_with(|| left.installation_id.cmp(&right.installation_id))
        });
        let listening_rank = recent
            .into_iter()
            .filter(|activity| activity.action == Some(LaunchActionKind::PlayAudio))
            .enumerate()
            .map(|(rank, activity)| (activity.installation_id, rank))
            .collect::<HashMap<_, _>>();

        let queue_state = self
            .sessions
            .read_media_queue_state(MediaSessionKind::PersonalizedVoice, None)?;
        let mut queue_place = None;
        let mut candidates = Vec::new();
        for installation in self.installations.list()? {
            let work_code = installation
                .effective_catalog_work_code()
                .map(str::to_owned);
            let preference = work_code
                .as_deref()
                .and_then(|code| preferences.get(&canonical_work_code(code)))
                .copied();
            if preference == Some(WorkPreferenceKind::NotInterested) {
                continue;
            }
            let listened_rank = listening_rank.get(&installation.id).copied();
            let favorite = preference == Some(WorkPreferenceKind::Favorite);
            if listened_rank.is_none() && !favorite {
                continue;
            }
            let list = match self.media.voice_queue_items(&installation) {
                Ok(list) => list,
                Err(
                    MediaError::NeedsReview
                    | MediaError::NotReviewed
                    | MediaError::MissingAction
                    | MediaError::UnsupportedAction
                    | MediaError::IgnoredTarget
                    | MediaError::EmptyInventory,
                ) => continue,
                Err(error) => return Err(error),
            };
            if let Some(state) = queue_state
                .as_ref()
                .filter(|state| state.current_installation_id == installation.id)
            {
                queue_place = Some(list.kept(&state.current_relative_path).clone());
            }
            candidates.push(VoiceQueueCandidate {
                installation_id: installation.id,
                work_code,
                listened_rank,
                favorite,
                items: list.items.into(),
            });
        }

        let listened_works = candidates
            .iter()
            .filter(|candidate| candidate.listened_rank.is_some())
            .map(VoiceQueueCandidate::identity_key)
            .collect::<HashSet<_>>()
            .len();
        if listened_works < PERSONALIZED_VOICE_MINIMUM_WORKS {
            return Err(MediaError::InsufficientVoiceActivity(
                PERSONALIZED_VOICE_MINIMUM_WORKS,
            ));
        }
        candidates.sort_by(|left, right| {
            right
                .favorite
                .cmp(&left.favorite)
                .then_with(|| compare_optional_numbers(left.listened_rank, right.listened_rank))
                .then_with(|| left.identity_key().cmp(&right.identity_key()))
        });
        let items = interleave_voice_queue(candidates)?;
        if items.is_empty() {
            return Err(MediaError::EmptyInventory);
        }
        let progress = initial_progress(
            &items,
            queue_state.as_ref(),
            queue_place.as_ref(),
            None,
            None,
            &request.opened_at,
        );
        let session = MediaSession {
            id: request.session_id,
            kind: MediaSessionKind::PersonalizedVoice,
            installation_id: items[0].installation_id.clone(),
            action: LaunchActionKind::PlayAudio,
            status: MediaSessionStatus::Active,
            repeat_mode: queue_state
                .as_ref()
                .map_or(MediaRepeatMode::Off, |state| state.repeat_mode),
            shuffle: queue_state.as_ref().is_some_and(|state| state.shuffle),
            items,
            progress,
            opened_at: request.opened_at.clone(),
            updated_at: request.opened_at,
            ended_at: None,
            error: None,
        };
        self.sessions.create_media_session(&session)?;
        Ok(session)
    }
}

struct VoiceQueueCandidate {
    installation_id: InstallationId,
    work_code: Option<String>,
    listened_rank: Option<usize>,
    favorite: bool,
    items: VecDeque<MediaSessionItem>,
}

impl VoiceQueueCandidate {
    fn identity_key(&self) -> String {
        self.work_code
            .as_deref()
            .map(canonical_work_code)
            .unwrap_or_else(|| self.installation_id.0.clone())
    }
}

fn interleave_voice_queue(
    mut candidates: Vec<VoiceQueueCandidate>,
) -> Result<Vec<MediaSessionItem>, MediaError> {
    let mut items = Vec::new();
    while items.len() < PERSONALIZED_VOICE_QUEUE_LIMIT {
        let mut added = false;
        for candidate in &mut candidates {
            if let Some(mut item) = candidate.items.pop_front() {
                item.ordinal = checked_ordinal(items.len())?;
                items.push(item);
                added = true;
                if items.len() == PERSONALIZED_VOICE_QUEUE_LIMIT {
                    break;
                }
            }
        }
        if !added {
            break;
        }
    }
    Ok(items)
}

fn canonical_work_code(value: &str) -> String {
    value.trim().to_ascii_uppercase()
}

struct MediaSelection {
    root_path: String,
    action: LaunchActionKind,
    target: LaunchTarget,
    /// Of audio, what plays: the target only says that the work is audio.
    source: AudioSource,
    prepared: bool,
}

impl MediaSelection {
    fn includes(&self, candidate: &RelativePath) -> bool {
        self.action == LaunchActionKind::PlayAudio
            || target_includes(self.action, &self.target, candidate)
    }
}

/// What a work plays or shows, in order.
struct MediaList {
    items: Vec<MediaSessionItem>,
    /// The audio files left out of the list as other versions of a track,
    /// and the track that plays instead.
    copies: HashMap<RelativePath, RelativePath>,
}

impl MediaList {
    fn kept<'a>(&'a self, path: &'a RelativePath) -> &'a RelativePath {
        self.copies.get(path).unwrap_or(path)
    }
}

struct ListedAudio {
    item: MediaInventoryItem,
    track: AudioTrack,
}

fn listed_audio(audio: Vec<MediaInventoryItem>, source: &AudioSource) -> Vec<ListedAudio> {
    let paths = audio
        .iter()
        .map(|item| item.relative_path.clone())
        .collect::<Vec<_>>();
    let mut files = audio
        .into_iter()
        .map(|item| (item.relative_path.clone(), item))
        .collect::<HashMap<_, _>>();
    WorkAudio::read(&paths)
        .tracks(source)
        .into_iter()
        .filter_map(|track| {
            Some(ListedAudio {
                item: files.remove(&track.relative_path)?,
                track,
            })
        })
        .collect()
}

/// How many tracks a set has and how large they are.
struct SetSize {
    tracks: u32,
    size_bytes: Option<u64>,
    largest_track_bytes: Option<u64>,
    lossless: bool,
}

impl SetSize {
    fn of(
        tracks: &[RelativePath],
        sizes: &BTreeMap<RelativePath, Option<u64>>,
    ) -> Result<Self, MediaError> {
        let of = tracks
            .iter()
            .map(|path| sizes.get(path).copied().flatten())
            .collect::<Option<Vec<_>>>();
        Ok(Self {
            tracks: checked_ordinal(tracks.len())?,
            size_bytes: of.as_ref().map(|sizes| sizes.iter().sum()),
            largest_track_bytes: of.and_then(|sizes| sizes.into_iter().max()),
            lossless: tracks.iter().any(is_lossless),
        })
    }
}

fn is_lossless(path: &RelativePath) -> bool {
    path.as_str()
        .rsplit_once('.')
        .is_some_and(|(_, format)| LOSSLESS.contains(&format.to_ascii_lowercase().as_str()))
}

fn validate_open_request(request: &OpenMediaSessionRequest) -> Result<(), MediaError> {
    if request.installation_id.0.trim().is_empty() {
        return Err(MediaError::InvalidRequest("installation ID"));
    }
    if request.session_id.0.trim().is_empty() {
        return Err(MediaError::InvalidRequest("session ID"));
    }
    if request.opened_at.trim().is_empty() {
        return Err(MediaError::InvalidRequest("opened timestamp"));
    }
    Ok(())
}

impl VoiceTracks for MediaService {
    fn voice_tracks(
        &self,
        installation_id: &InstallationId,
        asked: &[RelativePath],
    ) -> Result<VoiceWorkTracks, MediaError> {
        let installation = self.playable_installation(installation_id)?;
        let selection = self.resolve_selection(&installation)?;
        if selection.action != LaunchActionKind::PlayAudio {
            return Err(MediaError::UnsupportedAction);
        }
        let audio = self
            .read_files(&installation, &selection)?
            .into_iter()
            .filter(|item| item.media_type == MediaType::Audio)
            .map(|item| {
                (
                    folded_name(file_stem(item.relative_path.as_str())),
                    item.relative_path,
                )
            })
            .collect::<Vec<_>>();
        let paths = audio
            .iter()
            .map(|(_, path)| path.clone())
            .collect::<Vec<_>>();
        let versions = WorkAudio::read(&paths);
        let mut listed = asked
            .iter()
            .filter(|path| audio.iter().any(|(_, present)| present == *path))
            .cloned()
            .collect::<Vec<_>>();
        if listed.is_empty() {
            listed = self
                .resolve_items(&installation, &selection)?
                .items
                .into_iter()
                .map(|item| item.relative_path)
                .collect();
        }
        Ok(VoiceWorkTracks {
            root_path: selection.root_path,
            work_code: installation
                .effective_catalog_work_code()
                .map(str::to_owned),
            tracks: listed
                .into_iter()
                .map(|relative_path| {
                    let stem = folded_name(file_stem(relative_path.as_str()));
                    let mut candidates = audio
                        .iter()
                        .filter(|(other, path)| *other == stem && *path != relative_path)
                        .map(|(_, path)| path.clone())
                        .collect::<Vec<_>>();
                    for version in versions.versions_of(&relative_path) {
                        if !candidates.contains(&version) {
                            candidates.push(version);
                        }
                    }
                    candidates.insert(0, relative_path.clone());
                    VoiceTrack {
                        relative_path,
                        candidates,
                    }
                })
                .collect(),
        })
    }

    fn session_track(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<SessionTrack, MediaError> {
        let (asset, installation) = self.open_audio_track(session_id, ordinal)?;
        let session = self.open_session(session_id)?;
        // The mixed voice queue plays a few tracks of each work: the work's
        // list is the one its own player opens.
        let list = match session.kind {
            MediaSessionKind::Work => session.items,
            MediaSessionKind::PersonalizedVoice => self.resolve_current(&installation)?.1.items,
        };
        Ok(SessionTrack {
            list: list.into_iter().map(|item| item.relative_path).collect(),
            installation_id: installation.id,
            root_path: asset.root_path,
            relative_path: asset.item.relative_path,
            work_code: asset.item.work_code,
        })
    }
}

fn file_stem(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(name, |(stem, _)| stem)
}

fn validate_installation(installation: &Installation) -> Result<(), MediaError> {
    if installation.status != InstallationStatus::Ready {
        return Err(MediaError::NeedsReview);
    }
    if installation.overrides.reviewed_at.is_none() {
        return Err(MediaError::NotReviewed);
    }
    Ok(())
}

fn awaits_images_check(prepared: &PreparedPackageInstallation) -> bool {
    prepared.preferred_action.as_ref().is_some_and(|action| {
        action.action == LaunchActionKind::OpenDocument
            && action
                .reason_codes
                .iter()
                .any(|reason| CLASSIFIED_PDF_REASONS.contains(&reason.as_str()))
            && !action
                .reason_codes
                .iter()
                .any(|reason| reason == IMAGES_RULE_CHECKED)
    })
}

fn media_type_for_action(action: LaunchActionKind) -> Result<MediaType, MediaError> {
    match action {
        LaunchActionKind::PlayAudio => Ok(MediaType::Audio),
        LaunchActionKind::ReadImages => Ok(MediaType::Image),
        LaunchActionKind::OpenDocument => Ok(MediaType::Pdf),
        LaunchActionKind::PlayVideo => Ok(MediaType::Video),
        _ => Err(MediaError::UnsupportedAction),
    }
}

pub(crate) fn direct_inventory(installation: &Installation) -> Vec<MediaInventoryItem> {
    installation
        .detection
        .content_items
        .iter()
        .filter_map(|item| effective_direct_item(installation, item))
        .collect()
}

fn effective_direct_item(
    installation: &Installation,
    item: &ContentItem,
) -> Option<MediaInventoryItem> {
    let override_value = installation
        .overrides
        .content_items
        .iter()
        .find(|candidate| candidate.relative_path == item.relative_path);
    if override_value.is_some_and(|value| value.ignored) {
        return None;
    }
    Some(MediaInventoryItem {
        relative_path: item.relative_path.clone(),
        media_type: override_value
            .and_then(|value| value.media_type)
            .unwrap_or(item.media_type),
        size_bytes: item.size_bytes,
    })
}

fn target_includes(
    action: LaunchActionKind,
    target: &LaunchTarget,
    candidate: &RelativePath,
) -> bool {
    let LaunchTarget::RelativePath(target) = target else {
        return true;
    };
    if action == LaunchActionKind::ReadImages {
        return parent_path(target.as_str()) == parent_path(candidate.as_str());
    }
    target == candidate
}

fn parent_path(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

fn ignored_target(installation: &Installation, target: &LaunchTarget) -> bool {
    let LaunchTarget::RelativePath(target) = target else {
        return false;
    };
    installation
        .overrides
        .content_items
        .iter()
        .any(|item| item.relative_path == *target && item.ignored)
}

fn initial_progress(
    items: &[MediaSessionItem],
    queue_state: Option<&MediaQueueState>,
    queue_place: Option<&RelativePath>,
    resume: Option<MediaResume>,
    left_at: Option<AudioPlace>,
    opened_at: &str,
) -> MediaProgress {
    let restored_queue = queue_state
        .filter(|state| !state.completed)
        .and_then(|state| {
            items
                .iter()
                .find(|item| {
                    item.installation_id == state.current_installation_id
                        && Some(&item.relative_path) == queue_place
                })
                .map(|item| (item.ordinal, state.position_ms, state.duration_ms))
        });
    let restored_resume = resume
        .filter(|resume| !resume.completed)
        .and_then(|resume| {
            items
                .iter()
                .find(|item| item.relative_path == resume.relative_path)
                .map(|item| (item.ordinal, resume.position_ms, resume.duration_ms))
        });
    let restored_place = left_at.filter(|place| !place.completed).and_then(|place| {
        items
            .iter()
            .find(|item| item.relative_path == place.relative_path)
            .map(|item| (item.ordinal, place.position_ms, place.duration_ms))
    });
    let (item_ordinal, position_ms, duration_ms) = restored_queue
        .or(restored_resume)
        .or(restored_place)
        .unwrap_or((0, 0, None));
    MediaProgress {
        item_ordinal,
        position_ms,
        duration_ms,
        completed: false,
        updated_at: opened_at.to_owned(),
    }
}

/// `in_order`: the player gave the order himself.
fn audio_tracks(
    installation: &Installation,
    listed: Vec<ListedAudio>,
    manual_order: &BTreeMap<RelativePath, u32>,
    in_order: bool,
) -> Result<Vec<MediaSessionItem>, MediaError> {
    // A track the player numbered keeps its number when another version of
    // it plays.
    let manual = |track: &AudioTrack| {
        std::iter::once(&track.relative_path)
            .chain(&track.copies)
            .find_map(|path| manual_order.get(path).copied())
    };
    let mut tracks = listed
        .into_iter()
        .map(|ListedAudio { item, track }| {
            let numbers = track_numbers(track.relative_path.as_str());
            (manual(&track), track, numbers, item.size_bytes)
        })
        .collect::<Vec<_>>();
    if !in_order {
        tracks.sort_by(
            |(left_order, left, left_numbers, _), (right_order, right, right_numbers, _)| {
                compare_optional_numbers(*left_order, *right_order)
                    .then_with(|| left.bonus.cmp(&right.bonus))
                    .then_with(|| left.part.cmp(&right.part))
                    .then_with(|| compare_optional_numbers(left_numbers.disc, right_numbers.disc))
                    .then_with(|| compare_optional_numbers(left_numbers.track, right_numbers.track))
                    .then_with(|| natural_cmp(&left.name, &right.name))
                    .then_with(|| left.relative_path.cmp(&right.relative_path))
            },
        );
    }
    tracks
        .into_iter()
        .enumerate()
        .map(|(ordinal, (_, track, numbers, size_bytes))| {
            Ok(MediaSessionItem {
                ordinal: checked_ordinal(ordinal)?,
                installation_id: installation.id.clone(),
                work_code: installation
                    .effective_catalog_work_code()
                    .map(str::to_owned),
                disc_number: numbers
                    .disc
                    .or_else(|| disc_number(track.relative_path.as_str())),
                relative_path: track.relative_path,
                media_type: MediaType::Audio,
                size_bytes,
                track_number: numbers.track,
                bonus: track.bonus,
            })
        })
        .collect()
}

fn compare_media_items(
    left: &MediaInventoryItem,
    right: &MediaInventoryItem,
    manual_order: &BTreeMap<RelativePath, u32>,
) -> Ordering {
    compare_manual_order(&left.relative_path, &right.relative_path, manual_order)
        .then_with(|| natural_cmp(left.relative_path.as_str(), right.relative_path.as_str()))
}

/// The numbers the player gave the work's files.
fn manual_order(installation: &Installation) -> BTreeMap<RelativePath, u32> {
    installation
        .overrides
        .content_items
        .iter()
        .filter_map(|item| item.order.map(|order| (item.relative_path.clone(), order)))
        .collect()
}

fn compare_manual_order(
    left: &RelativePath,
    right: &RelativePath,
    manual_order: &BTreeMap<RelativePath, u32>,
) -> Ordering {
    match (manual_order.get(left), manual_order.get(right)) {
        (Some(left), Some(right)) => left.cmp(right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

fn compare_optional_numbers<T: Ord>(left: Option<T>, right: Option<T>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => left.cmp(&right),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// The numbers in a track's file name. A folder's numbers order the parts
/// of a work instead, so those of a version ("CD 16bit") move no track.
#[derive(Clone, Copy)]
struct TrackNumbers {
    disc: Option<u32>,
    track: Option<u32>,
}

fn track_numbers(path: &str) -> TrackNumbers {
    let name = file_stem(path).to_lowercase();
    TrackNumbers {
        disc: disc_number(&name),
        track: number_after_any(&name, &["track", "trk", "tr"])
            .or_else(|| first_ascii_number(&name)),
    }
}

fn disc_number(name: &str) -> Option<u32> {
    number_after_any(&name.to_lowercase(), &["disc", "disk", "cd", "ディスク"])
}

fn number_after_any(value: &str, signals: &[&str]) -> Option<u32> {
    signals.iter().find_map(|signal| {
        let start = value.find(signal)? + signal.len();
        first_ascii_number(&value[start..])
    })
}

fn first_ascii_number(value: &str) -> Option<u32> {
    let start = value.find(|character: char| character.is_ascii_digit())?;
    let digits = value[start..]
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    digits.parse().ok()
}

fn checked_ordinal(value: usize) -> Result<u32, MediaError> {
    u32::try_from(value).map_err(|_| MediaError::InvalidRequest("media queue is too large"))
}

#[cfg(test)]
mod tests {
    use std::{
        path::Path,
        sync::{
            Mutex,
            atomic::{AtomicUsize, Ordering as AtomicOrdering},
        },
    };

    use dla_domain::installation::{
        ContentItemOverride, InferenceConfidence, InstallationDetection, InstallationOverrides,
        InstallationPlatform, ManualCatalogIdentity, ManualLaunchSelection,
    };
    use dla_domain::package::{
        ArchiveRetentionPolicy, PackageLaunchCandidate, PackageSourceSet, PackageSourceSetKind,
        PreparedPackageInstallation,
    };

    use dla_domain::library::{LibraryActivityKind, LibraryRecentActivity, WorkPreference};
    use dla_domain::media::AudioVersion;

    use super::*;
    use crate::library_shelves::LibraryActivitySnapshot;
    use crate::made_subtitles::TrackSubtitles;
    use crate::subtitle_packs::{
        AudioDurations, FetchedSubtitlePack, KeptSubtitlePack, ListedSubtitlePack,
        PublishedSubtitlePacks, SubtitlePackCache, SubtitlePackManifest,
    };

    struct MemoryInstallationStore {
        installation: Installation,
    }

    impl InstallationStore for MemoryInstallationStore {
        fn create(&self, _installation: &Installation) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn create_or_refresh(
            &self,
            _installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            unreachable!()
        }

        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            Ok((self.installation.id == *installation_id).then(|| self.installation.clone()))
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![self.installation.clone()])
        }

        fn replace_detection(
            &self,
            _installation_id: &InstallationId,
            _detection: &InstallationDetection,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }

        fn replace_overrides(
            &self,
            _installation_id: &InstallationId,
            _overrides: &InstallationOverrides,
            _status: InstallationStatus,
            _updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct MemoryPreparationStore;

    impl PackagePreparationStore for MemoryPreparationStore {
        fn read_prepared_package(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok(None)
        }

        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    struct FixedPreparationStore {
        prepared: PreparedPackageInstallation,
    }

    impl PackagePreparationStore for FixedPreparationStore {
        fn read_prepared_package(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            Ok((self.prepared.installation_id == *installation_id).then(|| self.prepared.clone()))
        }

        fn save_prepared_package(
            &self,
            _prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            unreachable!()
        }
    }

    struct MemorySessionStore {
        session: Mutex<Option<MediaSession>>,
        resume: Option<MediaResume>,
        reads: AtomicUsize,
        source: Mutex<AudioSource>,
        queue: Mutex<Option<MediaQueueState>>,
        /// The sessions a change of source ended.
        ended: Mutex<Vec<MediaSession>>,
        places: Mutex<Vec<(AudioSource, AudioPlace)>>,
        list: Mutex<Vec<RelativePath>>,
    }

    impl MediaSessionStore for MemorySessionStore {
        fn create_media_session(&self, session: &MediaSession) -> Result<(), MediaError> {
            *self.session.lock().expect("media session") = Some(session.clone());
            Ok(())
        }

        fn save_media_session(&self, session: &MediaSession) -> Result<(), MediaError> {
            *self.session.lock().expect("media session") = Some(session.clone());
            Ok(())
        }

        fn read_media_session(
            &self,
            session_id: &MediaSessionId,
        ) -> Result<Option<MediaSession>, MediaError> {
            self.reads.fetch_add(1, AtomicOrdering::SeqCst);
            Ok(self
                .session
                .lock()
                .expect("media session")
                .as_ref()
                .filter(|session| session.id == *session_id)
                .cloned())
        }

        fn read_open_media_session(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<MediaSession>, MediaError> {
            Ok(self
                .session
                .lock()
                .expect("media session")
                .as_ref()
                .filter(|session| {
                    session.installation_id == *installation_id && session.status.is_open()
                })
                .cloned())
        }

        fn read_open_personalized_media_session(&self) -> Result<Option<MediaSession>, MediaError> {
            Ok(self
                .session
                .lock()
                .expect("media session")
                .as_ref()
                .filter(|session| {
                    session.kind == MediaSessionKind::PersonalizedVoice && session.status.is_open()
                })
                .cloned())
        }

        fn read_media_queue_state(
            &self,
            _kind: MediaSessionKind,
            _installation_id: Option<&InstallationId>,
        ) -> Result<Option<MediaQueueState>, MediaError> {
            Ok(self.queue.lock().expect("queue").clone())
        }

        fn read_media_resume(
            &self,
            installation_id: &InstallationId,
            action: LaunchActionKind,
        ) -> Result<Option<MediaResume>, MediaError> {
            Ok(self
                .resume
                .as_ref()
                .filter(|resume| {
                    resume.installation_id == *installation_id && resume.action == action
                })
                .cloned())
        }

        fn read_audio_source(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<AudioSource, MediaError> {
            Ok(self.source.lock().expect("audio source").clone())
        }

        fn save_audio_source(
            &self,
            _installation_id: &InstallationId,
            source: &AudioSource,
            _chosen_at: &str,
        ) -> Result<(), MediaError> {
            *self.source.lock().expect("audio source") = source.clone();
            Ok(())
        }

        fn read_audio_place(
            &self,
            _installation_id: &InstallationId,
            source: &AudioSource,
        ) -> Result<Option<AudioPlace>, MediaError> {
            Ok(self
                .places
                .lock()
                .expect("places")
                .iter()
                .rev()
                .find(|(of, _)| of == source)
                .map(|(_, place)| place.clone()))
        }

        fn read_audio_list(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<RelativePath>, MediaError> {
            Ok(self.list.lock().expect("list").clone())
        }

        fn save_audio_list(
            &self,
            _installation_id: &InstallationId,
            paths: &[RelativePath],
        ) -> Result<(), MediaError> {
            *self.list.lock().expect("list") = paths.to_vec();
            Ok(())
        }

        fn replace_media_session_items(&self, session: &MediaSession) -> Result<(), MediaError> {
            if let Some(open) = &mut *self.session.lock().expect("media session") {
                open.items.clone_from(&session.items);
            }
            Ok(())
        }

        fn switch_audio_source(&self, change: &AudioSourceChange) -> Result<(), MediaError> {
            self.ended
                .lock()
                .expect("ended sessions")
                .extend(change.ended.clone());
            self.places
                .lock()
                .expect("places")
                .extend(change.left.clone());
            let opened = &change.opened;
            // As a stored session does, for the next one to open at.
            let (path, _) = place_of(opened);
            *self.queue.lock().expect("queue") = Some(MediaQueueState {
                position_ms: opened.progress.position_ms,
                ..place(&path)
            });
            if let Some(source) = &change.source {
                self.save_audio_source(&opened.installation_id, source, &opened.opened_at)?;
            }
            self.create_media_session(opened)
        }

        fn interrupt_open_media_sessions(
            &self,
            _interrupted_at: &str,
            _reason: &str,
        ) -> Result<u64, MediaError> {
            Ok(0)
        }
    }

    #[derive(Default)]
    struct UnusedInventory;

    impl MediaInventoryReader for UnusedInventory {
        fn read_inventory(&self, _root_path: &str) -> Result<Vec<MediaInventoryItem>, MediaError> {
            unreachable!()
        }
    }

    #[derive(Default)]
    struct UnusedWaveforms;

    impl AudioWaveformReader for UnusedWaveforms {
        fn read_waveform(
            &self,
            _root_path: &str,
            _relative_path: &RelativePath,
            _bucket_count: u32,
        ) -> Result<AudioWaveform, MediaError> {
            unreachable!()
        }
    }

    struct FixedInventory {
        items: Vec<MediaInventoryItem>,
    }

    impl MediaInventoryReader for FixedInventory {
        fn read_inventory(&self, _root_path: &str) -> Result<Vec<MediaInventoryItem>, MediaError> {
            Ok(self.items.clone())
        }
    }

    fn content(path: &str, media_type: MediaType) -> ContentItem {
        ContentItem {
            relative_path: RelativePath::parse(path).expect("fixture path"),
            path_key: path.to_owned(),
            media_type,
            size_bytes: Some(1_024),
            modified_at: None,
            confidence: InferenceConfidence::High,
            reason_codes: vec!["file_extension".to_owned()],
        }
    }

    fn installation_fixture() -> Installation {
        let first = RelativePath::parse("disc/01.flac").expect("first track");
        let second = RelativePath::parse("disc/02.flac").expect("second track");
        Installation {
            id: InstallationId("installation-audio".to_owned()),
            scan_root_id: None,
            root_path: "/synthetic/audio".to_owned(),
            platform: InstallationPlatform::Linux,
            status: InstallationStatus::Ready,
            detection: InstallationDetection {
                source_scan_session_id: None,
                catalog_identity: None,
                suggested_status: InstallationStatus::Ready,
                content_items: vec![
                    content(first.as_str(), MediaType::Audio),
                    content(second.as_str(), MediaType::Audio),
                    content("disc/cover.webp", MediaType::Image),
                ],
                launch_candidates: Vec::new(),
                package_inspection: None,
            },
            overrides: InstallationOverrides {
                catalog_identity: Some(ManualCatalogIdentity::Unidentified),
                custom_title: None,
                preferred_action: Some(ManualLaunchSelection {
                    action: LaunchActionKind::PlayAudio,
                    target: LaunchTarget::RelativePath(first.clone()),
                    chosen_by: Default::default(),
                }),
                content_items: vec![
                    ContentItemOverride {
                        relative_path: second,
                        media_type: None,
                        ignored: false,
                        order: Some(0),
                    },
                    ContentItemOverride {
                        relative_path: first,
                        media_type: None,
                        ignored: false,
                        order: Some(1),
                    },
                ],
                reviewed_at: Some("2026-08-09T10:00:00Z".to_owned()),
            },
            discovered_at: "2026-08-09T09:00:00Z".to_owned(),
            updated_at: "2026-08-09T10:00:00Z".to_owned(),
        }
    }

    fn service_with_resume(resume: Option<MediaResume>) -> MediaService {
        let installation = installation_fixture();
        MediaService::new(
            Arc::new(MemoryInstallationStore { installation }),
            Arc::new(MemoryPreparationStore),
            Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume,
            }),
            Arc::new(UnusedInventory),
            Arc::new(UnusedWaveforms),
        )
    }

    /// A fix that starts on its own: after `after` checks, every check
    /// finds it applying or undoing, as one begun between two of them.
    struct FixStartsAfter {
        checks: AtomicUsize,
        after: usize,
    }

    impl ChangingFixes for FixStartsAfter {
        fn fix_changing(&self, _installation_id: &InstallationId) -> Result<bool, MediaError> {
            Ok(self.checks.fetch_add(1, AtomicOrdering::SeqCst) >= self.after)
        }
    }

    #[test]
    fn a_work_is_not_opened_while_a_fix_changes_it_and_a_session_opened_meanwhile_is_closed() {
        let installation = installation_fixture();
        for after in [0, 1] {
            let sessions = Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: None,
            });
            let service = MediaService::new(
                Arc::new(MemoryInstallationStore {
                    installation: installation.clone(),
                }),
                Arc::new(MemoryPreparationStore),
                Arc::clone(&sessions) as Arc<dyn MediaSessionStore>,
                Arc::new(UnusedInventory),
                Arc::new(UnusedWaveforms),
            )
            .with_fixes(Arc::new(FixStartsAfter {
                checks: AtomicUsize::new(0),
                after,
            }));

            let opened = service.open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: MediaSessionId("media-audio".to_owned()),
                opened_at: "2026-12-10T00:00:00Z".to_owned(),
            });

            assert!(matches!(opened, Err(MediaError::FixChanging)));
            let saved = sessions.session.lock().expect("media session").clone();
            match after {
                0 => assert!(saved.is_none()),
                _ => {
                    let saved = saved.expect("session created in the gap");
                    assert_eq!(saved.status, MediaSessionStatus::Closed);
                    assert_eq!(saved.ended_at.as_deref(), Some("2026-12-10T00:00:00Z"));
                }
            }
        }
    }

    #[test]
    fn resolves_assets_from_one_session_read_until_the_session_closes() {
        let installation = installation_fixture();
        let sessions = Arc::new(MemorySessionStore {
            reads: AtomicUsize::new(0),
            source: Mutex::default(),
            queue: Mutex::default(),
            ended: Mutex::default(),
            places: Mutex::default(),
            list: Mutex::default(),
            session: Mutex::new(None),
            resume: None,
        });
        let service = MediaService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation.clone(),
            }),
            Arc::new(MemoryPreparationStore),
            Arc::clone(&sessions) as Arc<dyn MediaSessionStore>,
            Arc::new(UnusedInventory),
            Arc::new(UnusedWaveforms),
        );
        let session_id = MediaSessionId("media-audio".to_owned());
        service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: session_id.clone(),
                opened_at: "2026-08-09T12:00:00Z".to_owned(),
            })
            .expect("open media session");
        let reads_after_open = sessions.reads.load(AtomicOrdering::SeqCst);

        let first = service.resolve_asset(&session_id, 0).expect("first asset");
        let second = service.resolve_asset(&session_id, 1).expect("second asset");
        service
            .resolve_asset(&session_id, 0)
            .expect("first asset again");

        assert_eq!(first.root_path, installation.root_path);
        assert_eq!(first.item.relative_path.as_str(), "disc/02.flac");
        assert_eq!(second.item.relative_path.as_str(), "disc/01.flac");
        assert_eq!(
            sessions.reads.load(AtomicOrdering::SeqCst),
            reads_after_open + 1
        );
        assert!(matches!(
            service.resolve_asset(&session_id, 7),
            Err(MediaError::ItemNotFound(7))
        ));

        service
            .close(&session_id, "2026-08-09T13:00:00Z".to_owned())
            .expect("close media session");
        assert!(matches!(
            service.resolve_asset(&session_id, 0),
            Err(MediaError::SessionClosed)
        ));
    }

    /// Answers with a waveform as long as the path it was asked for, so a
    /// test sees which file was read.
    struct PathWaveforms(Mutex<Vec<String>>);

    impl AudioWaveformReader for PathWaveforms {
        fn read_waveform(
            &self,
            root_path: &str,
            relative_path: &RelativePath,
            _bucket_count: u32,
        ) -> Result<AudioWaveform, MediaError> {
            self.0
                .lock()
                .expect("read waveforms")
                .push(format!("{root_path}/{relative_path}"));
            Ok(AudioWaveform {
                peaks: Vec::new(),
                duration_ms: 1,
            })
        }
    }

    /// A work with the same two tracks in `mp3` and `wav`, one track in the
    /// top folder and pictures in `art`. The launcher picks the MP3 files.
    fn work_of_two_versions() -> Installation {
        let mut installation = installation_fixture();
        installation.detection.content_items = [
            "mp3/01.mp3",
            "mp3/02.mp3",
            "wav/01.wav",
            "wav/02.wav",
            "talk.mp3",
        ]
        .map(|path| content(path, MediaType::Audio))
        .into_iter()
        .chain([content("art/cover.webp", MediaType::Image)])
        .collect();
        installation.overrides.content_items.clear();
        if let Some(action) = &mut installation.overrides.preferred_action {
            action.target =
                LaunchTarget::RelativePath(RelativePath::parse("mp3/01.mp3").expect("track"));
        }
        installation
    }

    struct Versions {
        service: MediaService,
        sessions: Arc<MemorySessionStore>,
        waveforms: Arc<PathWaveforms>,
    }

    fn versions(installation: Installation) -> Versions {
        let sessions = Arc::new(MemorySessionStore {
            reads: AtomicUsize::new(0),
            source: Mutex::default(),
            queue: Mutex::default(),
            ended: Mutex::default(),
            places: Mutex::default(),
            list: Mutex::default(),
            session: Mutex::new(None),
            resume: None,
        });
        let waveforms = Arc::new(PathWaveforms(Mutex::default()));
        Versions {
            service: MediaService::new(
                Arc::new(MemoryInstallationStore { installation }),
                Arc::new(MemoryPreparationStore),
                Arc::clone(&sessions) as Arc<dyn MediaSessionStore>,
                Arc::new(UnusedInventory),
                Arc::clone(&waveforms) as Arc<dyn AudioWaveformReader>,
            ),
            sessions,
            waveforms,
        }
    }

    fn opening(session_id: &str) -> OpenMediaSessionRequest {
        OpenMediaSessionRequest {
            installation_id: InstallationId("installation-audio".to_owned()),
            session_id: MediaSessionId(session_id.to_owned()),
            opened_at: "2026-12-21T12:00:00Z".to_owned(),
        }
    }

    fn folder(path: &str) -> AudioSource {
        AudioSource::Folder(RelativePath::parse(path).expect("folder"))
    }

    fn paths(session: &MediaSession) -> Vec<&str> {
        session
            .items
            .iter()
            .map(|item| item.relative_path.as_str())
            .collect()
    }

    #[test]
    fn a_chosen_folder_replaces_the_open_session_and_is_remembered_until_automatic() {
        let Versions {
            service, sessions, ..
        } = versions(work_of_two_versions());
        let first = service.open(opening("first")).expect("automatic session");
        assert_eq!(paths(&first), ["mp3/01.mp3", "mp3/02.mp3", "talk.mp3"]);

        let second = service
            .open_audio_source(opening("second"), folder("wav"))
            .expect("chosen folder");
        assert_eq!(paths(&second), ["wav/01.wav", "wav/02.wav"]);
        let ended = sessions.ended.lock().expect("ended").clone();
        assert_eq!(ended.len(), 1);
        assert_eq!(ended[0].id, first.id);
        assert_eq!(ended[0].status, MediaSessionStatus::Closed);
        assert_eq!(ended[0].ended_at.as_deref(), Some("2026-12-21T12:00:00Z"));
        assert!(service.resolve_asset(&first.id, 0).is_err());

        service
            .close(&second.id, "2026-12-21T13:00:00Z".to_owned())
            .expect("close");
        let again = service.open(opening("third")).expect("open again");
        assert_eq!(paths(&again), ["wav/01.wav", "wav/02.wav"]);
        assert_eq!(
            service
                .list_items(&again.installation_id)
                .expect("the work's list"),
            again.items
        );

        let top = service
            .open_audio_source(opening("fourth"), AudioSource::TopFolder)
            .expect("top folder");
        assert_eq!(paths(&top), ["talk.mp3"]);
        let back = service
            .open_audio_source(opening("fifth"), AudioSource::Automatic)
            .expect("automatic again");
        assert_eq!(paths(&back), ["mp3/01.mp3", "mp3/02.mp3", "talk.mp3"]);
        assert_eq!(
            *sessions.source.lock().expect("source"),
            AudioSource::Automatic
        );
    }

    #[test]
    fn choosing_the_folder_that_plays_keeps_its_session() {
        let mut work = work_of_two_versions();
        work.detection
            .content_items
            .retain(|item| item.relative_path.as_str() != "talk.mp3");
        let Versions {
            service, sessions, ..
        } = versions(work);
        let open = service.open(opening("first")).expect("automatic session");

        let same = service
            .open_audio_source(opening("second"), folder("mp3"))
            .expect("the folder that plays");

        assert_eq!(same.id, open.id);
        assert!(sessions.ended.lock().expect("ended").is_empty());
        // It holds just what Automatic plays.
        assert_eq!(
            *sessions.source.lock().expect("source"),
            AudioSource::Automatic
        );
    }

    #[test]
    fn a_folder_with_nothing_to_play_or_a_fix_leaves_the_open_session_and_the_choice() {
        let Versions {
            service, sessions, ..
        } = versions(work_of_two_versions());
        let open = service.open(opening("first")).expect("automatic session");

        for source in [folder("art"), folder("gone"), folder("mp")] {
            assert!(matches!(
                service.open_audio_source(opening("second"), source),
                Err(MediaError::EmptyInventory)
            ));
        }
        let service = service.with_fixes(Arc::new(FixStartsAfter {
            checks: AtomicUsize::new(0),
            after: 0,
        }));
        assert!(matches!(
            service.open_audio_source(opening("second"), folder("wav")),
            Err(MediaError::FixChanging)
        ));

        assert_eq!(
            sessions
                .read_open_media_session(&open.installation_id)
                .expect("open session"),
            Some(open)
        );
        assert_eq!(
            *sessions.source.lock().expect("source"),
            AudioSource::Automatic
        );
    }

    #[test]
    fn a_chosen_folder_that_is_gone_plays_the_launchers_pick_and_stays_chosen() {
        let Versions {
            service, sessions, ..
        } = versions(work_of_two_versions());
        *sessions.source.lock().expect("source") = folder("flac");

        let session = service.open(opening("first")).expect("automatic session");

        assert_eq!(paths(&session), ["mp3/01.mp3", "mp3/02.mp3", "talk.mp3"]);
        assert_eq!(*sessions.source.lock().expect("source"), folder("flac"));
    }

    #[test]
    fn a_waveform_is_of_the_sessions_own_track() {
        let Versions {
            service, waveforms, ..
        } = versions(work_of_two_versions());
        let session = service
            .open_audio_source(opening("first"), folder("wav"))
            .expect("chosen folder");

        service
            .read_audio_waveform(&session.id, 1, 256)
            .expect("waveform");

        assert_eq!(
            *waveforms.0.lock().expect("waveforms"),
            ["/synthetic/audio/wav/02.wav"]
        );
        assert!(matches!(
            service.read_audio_waveform(&session.id, 2, 256),
            Err(MediaError::ItemNotFound(2))
        ));
    }

    #[test]
    fn making_subtitles_follows_what_the_session_plays_and_what_was_asked_for() {
        let Versions { service, .. } = versions(work_of_two_versions());
        let session = service
            .open_audio_source(opening("first"), folder("wav"))
            .expect("chosen folder");
        let names = |tracks: &VoiceWorkTracks| {
            tracks
                .tracks
                .iter()
                .map(|track| track.relative_path.as_str().to_owned())
                .collect::<Vec<_>>()
        };

        let track = service
            .session_track(&session.id, 1)
            .expect("session track");
        assert_eq!(track.relative_path.as_str(), "wav/02.wav");
        assert_eq!(
            track
                .list
                .iter()
                .map(RelativePath::as_str)
                .collect::<Vec<_>>(),
            ["wav/01.wav", "wav/02.wav"]
        );

        let id = &session.installation_id;
        let picked = service.voice_tracks(id, &[]).expect("tracks");
        assert_eq!(names(&picked), ["mp3/01.mp3", "mp3/02.mp3", "talk.mp3"]);
        assert_eq!(
            picked.tracks[0]
                .candidates
                .iter()
                .map(RelativePath::as_str)
                .collect::<Vec<_>>(),
            ["mp3/01.mp3", "wav/01.wav"]
        );
        let asked = ["talk.mp3", "gone/03.mp3", "mp3/02.mp3"]
            .map(|path| RelativePath::parse(path).expect("path"));
        assert_eq!(
            names(&service.voice_tracks(id, &asked).expect("tracks")),
            ["talk.mp3", "mp3/02.mp3"]
        );
        assert_eq!(
            names(&service.voice_tracks(id, &asked[1..2]).expect("tracks")),
            ["mp3/01.mp3", "mp3/02.mp3", "talk.mp3"]
        );
    }

    const TWO_FORMATS_IN_PARTS: [&str; 8] = [
        "wav/part1/01 dawn.wav",
        "wav/part1/02 rain.wav",
        "mp3/part1/01 dawn.mp3",
        "mp3/part1/02 rain.mp3",
        "mp3/part2/01 night.mp3",
        "wav/part2/01 night.wav",
        "bonus/talk.mp3",
        "体験版/other.mp3",
    ];
    const PICKED: [&str; 4] = [
        "mp3/part1/01 dawn.mp3",
        "mp3/part1/02 rain.mp3",
        "mp3/part2/01 night.mp3",
        "bonus/talk.mp3",
    ];

    fn work_of(paths: &[&str]) -> Installation {
        let mut installation = installation_fixture();
        installation.detection.content_items = paths
            .iter()
            .map(|path| content(path, MediaType::Audio))
            .collect();
        installation.overrides.content_items.clear();
        if let Some(action) = &mut installation.overrides.preferred_action {
            action.target = LaunchTarget::InstallationRoot;
        }
        installation
    }

    fn place(path: &str) -> MediaQueueState {
        MediaQueueState {
            kind: MediaSessionKind::Work,
            installation_id: Some(InstallationId("installation-audio".to_owned())),
            current_installation_id: InstallationId("installation-audio".to_owned()),
            current_relative_path: RelativePath::parse(path).expect("path"),
            position_ms: 42_000,
            duration_ms: Some(300_000),
            completed: false,
            repeat_mode: MediaRepeatMode::Off,
            shuffle: false,
            updated_at: "2026-12-20T12:00:00Z".to_owned(),
        }
    }

    fn saved_as(path: &str) -> MediaResume {
        MediaResume {
            installation_id: InstallationId("installation-audio".to_owned()),
            action: LaunchActionKind::PlayAudio,
            relative_path: RelativePath::parse(path).expect("path"),
            position_ms: 42_000,
            duration_ms: Some(300_000),
            completed: false,
            updated_at: "2026-12-20T12:00:00Z".to_owned(),
        }
    }

    #[test]
    fn a_folder_and_an_archive_get_the_same_list() {
        let folder_added = versions(work_of(&TWO_FORMATS_IN_PARTS)).service;
        let session = folder_added.open(opening("folder")).expect("open");
        assert_eq!(paths(&session), PICKED);
        assert_eq!(
            session
                .items
                .iter()
                .map(|item| item.bonus)
                .collect::<Vec<_>>(),
            [false, false, false, true]
        );

        // The entry an older launcher stored names the folder it played.
        let mut prepared = manual_pdf_package(&[]);
        let action = prepared.preferred_action.as_mut().expect("action");
        action.action = LaunchActionKind::PlayAudio;
        action.relative_path = RelativePath::parse("wav/part1/01 dawn.wav").expect("path");
        let archive = recheck_service(
            Arc::new(SavingPreparationStore::new(prepared)),
            Arc::new(CountingInventory {
                items: TWO_FORMATS_IN_PARTS
                    .map(|path| sized_item(path, MediaType::Audio, 1_024))
                    .to_vec(),
                reads: AtomicUsize::new(0),
            }),
        );
        let id = installation_fixture().id;
        let (_, listed) = archive.list_items_in_root(&id).expect("list");
        assert_eq!(
            listed
                .iter()
                .map(|item| item.relative_path.as_str())
                .collect::<Vec<_>>(),
            PICKED
        );
        assert_eq!(archive.list_items(&id).expect("list"), listed);
        assert_eq!(
            archive
                .voice_tracks(&id, &[])
                .expect("tracks")
                .tracks
                .iter()
                .map(|track| track.relative_path.as_str())
                .collect::<Vec<_>>(),
            PICKED
        );
    }

    #[test]
    fn a_saved_place_moves_to_the_version_that_plays() {
        for (saved, ordinal, position_ms) in [
            ("wav/part2/01 night.wav", 2, 42_000),
            ("mp3/part1/02 rain.mp3", 1, 42_000),
            ("体験版/other.mp3", 0, 0),
            ("gone/03.mp3", 0, 0),
        ] {
            let by_queue = versions(work_of(&TWO_FORMATS_IN_PARTS));
            *by_queue.sessions.queue.lock().expect("queue") = Some(place(saved));
            let mut by_resume = versions(work_of(&TWO_FORMATS_IN_PARTS));
            by_resume.service.sessions = Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: Some(saved_as(saved)),
            });
            for service in [by_queue.service, by_resume.service] {
                let session = service.open(opening("session")).expect("open");
                assert_eq!(
                    (session.progress.item_ordinal, session.progress.position_ms),
                    (ordinal, position_ms),
                    "{saved}"
                );
            }
        }
    }

    fn wav() -> AudioSource {
        AudioSource::Version(AudioVersion {
            folder: None,
            format: "wav".to_owned(),
            plain: false,
            quality: String::new(),
            trial: false,
        })
    }

    /// A listener who chooses while something plays.
    struct Listener(Versions, u32);

    impl Listener {
        fn choose(&mut self, source: AudioSource) -> (String, u64) {
            self.1 += 1;
            let session = self
                .0
                .service
                .open_audio_source(opening(&format!("session-{}", self.1)), source)
                .expect("choice");
            place_of(&session)
        }

        /// Plays a file of what is chosen up to a second.
        fn hear(&self, path: &str, second: u64) {
            let mut session = self
                .0
                .sessions
                .session
                .lock()
                .expect("session")
                .clone()
                .expect("open session");
            session.progress = MediaProgress {
                item_ordinal: session
                    .items
                    .iter()
                    .find(|item| item.relative_path.as_str() == path)
                    .expect("track of the session")
                    .ordinal,
                position_ms: second * 1_000,
                duration_ms: Some(300_000),
                completed: second == 300,
                updated_at: "2026-12-22T12:00:00Z".to_owned(),
            };
            if session.progress.completed {
                session.status = MediaSessionStatus::Completed;
            }
            *self.0.sessions.queue.lock().expect("queue") = Some(MediaQueueState {
                position_ms: session.progress.position_ms,
                completed: session.progress.completed,
                ..place(path)
            });
            *self.0.sessions.session.lock().expect("session") = Some(session);
        }
    }

    fn place_of(session: &MediaSession) -> (String, u64) {
        (
            session
                .items
                .iter()
                .find(|item| item.ordinal == session.progress.item_ordinal)
                .expect("the track it is at")
                .relative_path
                .as_str()
                .to_owned(),
            session.progress.position_ms / 1_000,
        )
    }

    fn at(path: &str, second: u64) -> (String, u64) {
        (path.to_owned(), second)
    }

    #[test]
    fn the_same_recording_goes_on_and_any_other_choice_has_a_place_of_its_own() {
        let mut listener = Listener(versions(work_of(&TWO_FORMATS_IN_PARTS)), 0);
        listener.0.service.open(opening("first")).expect("open");
        listener.hear("mp3/part2/01 night.mp3", 90);

        assert_eq!(listener.choose(wav()), at("wav/part2/01 night.wav", 90));
        listener.hear("wav/part1/02 rain.wav", 30);
        assert_eq!(listener.choose(folder("体験版")), at("体験版/other.mp3", 0));
        listener.hear("体験版/other.mp3", 12);
        assert_eq!(listener.choose(folder("bonus")), at("bonus/talk.mp3", 0));
        listener.hear("bonus/talk.mp3", 45);
        assert_eq!(listener.choose(wav()), at("wav/part1/02 rain.wav", 30));
        assert_eq!(
            listener.choose(folder("体験版")),
            at("体験版/other.mp3", 12)
        );
        assert_eq!(listener.choose(folder("bonus")), at("bonus/talk.mp3", 45));
        assert_eq!(
            listener.choose(AudioSource::Automatic),
            at("bonus/talk.mp3", 45)
        );
        listener.hear("mp3/part1/01 dawn.mp3", 5);
        assert_eq!(
            listener.choose(folder("wav/part2")),
            at("wav/part2/01 night.wav", 0)
        );
        assert_eq!(
            listener.choose(AudioSource::Automatic),
            at("mp3/part2/01 night.mp3", 0)
        );
    }

    #[test]
    fn a_choice_heard_to_its_end_starts_over() {
        let mut listener = Listener(versions(work_of(&TWO_FORMATS_IN_PARTS)), 0);
        listener.0.service.open(opening("first")).expect("open");
        listener.choose(folder("体験版"));
        listener.hear("体験版/other.mp3", 300);
        assert_eq!(listener.choose(wav()), at("wav/part1/01 dawn.wav", 0));
    }

    #[test]
    fn what_plays_is_the_choice_or_the_launchers_pick() {
        let work = work_of(&TWO_FORMATS_IN_PARTS);
        let id = work.id.clone();
        let Versions {
            service, sessions, ..
        } = versions(work);
        let playing = |source: AudioSource| {
            *sessions.source.lock().expect("source") = source;
            service.playing_audio(&id).expect("what plays")
        };
        assert_eq!(playing(AudioSource::Automatic), AudioSource::Automatic);
        assert_eq!(playing(folder("wav/part2")), folder("wav/part2"));
        assert_eq!(playing(wav()), folder("wav"));
        assert_eq!(playing(folder("gone")), AudioSource::Automatic);
        assert_eq!(playing(AudioSource::List), AudioSource::Automatic);
    }

    fn relative(paths: &[&str]) -> Vec<RelativePath> {
        paths
            .iter()
            .map(|path| RelativePath::parse(*path).expect("path"))
            .collect()
    }

    #[test]
    fn picked_tracks_play_once_and_change_no_choice_and_no_place() {
        let mut listener = Listener(versions(work_of(&TWO_FORMATS_IN_PARTS)), 0);
        let id = listener
            .0
            .service
            .open(opening("first"))
            .expect("open")
            .installation_id;
        listener.choose(folder("wav"));
        listener.hear("wav/part1/02 rain.wav", 30);

        let picked = AudioSource::Picked(relative(&["bonus/talk.mp3", "体験版/other.mp3"]));
        assert_eq!(listener.choose(picked.clone()), at("bonus/talk.mp3", 0));
        let service = &listener.0.service;
        assert_eq!(service.playing_audio(&id).expect("plays"), picked);
        assert_eq!(
            *listener.0.sessions.source.lock().expect("source"),
            folder("wav")
        );
        listener.hear("体験版/other.mp3", 12);
        assert_eq!(
            listener.0.sessions.places.lock().expect("places").last(),
            Some(&(
                folder("wav"),
                AudioPlace {
                    relative_path: relative(&["wav/part1/02 rain.wav"])[0].clone(),
                    position_ms: 30_000,
                    duration_ms: Some(300_000),
                    completed: false,
                    updated_at: "2026-12-22T12:00:00Z".to_owned(),
                }
            ))
        );

        // Closed and opened again, the work is where its choice was left.
        let open = listener.0.sessions.session.lock().expect("session").clone();
        let service = &listener.0.service;
        service
            .close(&open.expect("open").id, "later".to_owned())
            .expect("close");
        let again = service.open(opening("again")).expect("open again");
        assert_eq!(place_of(&again), at("wav/part1/02 rain.wav", 30));
        assert_eq!(service.playing_audio(&id).expect("plays"), folder("wav"));

        listener.choose(picked);
        listener.hear("体験版/other.mp3", 40);
        assert_eq!(
            listener.choose(folder("wav")),
            at("wav/part1/02 rain.wav", 30)
        );
        assert_eq!(listener.0.sessions.places.lock().expect("places").len(), 3);
    }

    /// A work, its list and what is on disk of it.
    fn with_list(list: &[&str], gone: &[&str]) -> Versions {
        let mut versions = versions(work_of(&TWO_FORMATS_IN_PARTS));
        *versions.sessions.list.lock().expect("list") = relative(list);
        versions.service = versions.service.with_work_folders(Arc::new(Disk {
            files: TWO_FORMATS_IN_PARTS
                .iter()
                .filter(|path| !gone.contains(path))
                .map(|path| ((*path).to_owned(), 1))
                .collect(),
            limit: usize::MAX,
            asked: Mutex::default(),
        }));
        versions
    }

    #[test]
    fn a_players_list_plays_in_his_order_and_is_remembered() {
        let list = [
            "wav/part2/01 night.wav",
            "gone.mp3",
            "bonus/talk.mp3",
            "mp3/part1/01 dawn.mp3",
        ];
        let mut listener = Listener(with_list(&list, &["bonus/talk.mp3"]), 0);
        let id = listener
            .0
            .service
            .open(opening("first"))
            .expect("open")
            .installation_id;

        listener.hear("mp3/part1/01 dawn.mp3", 8);
        assert_eq!(
            listener.choose(AudioSource::List),
            at("mp3/part1/01 dawn.mp3", 8)
        );
        let open = listener.0.sessions.session.lock().expect("session").clone();
        assert_eq!(paths(&open.expect("open")), [list[0], list[3]]);
        assert_eq!(
            *listener.0.sessions.source.lock().expect("source"),
            AudioSource::List
        );
        assert_eq!(
            listener
                .0
                .service
                .audio_list(&id)
                .expect("list")
                .into_iter()
                .map(|entry| (entry.path.as_str().to_owned(), entry.missing))
                .collect::<Vec<_>>(),
            [
                (list[0], false),
                (list[1], true),
                (list[2], true),
                (list[3], false)
            ]
            .map(|(path, missing)| (path.to_owned(), missing))
        );

        listener.hear("wav/part2/01 night.wav", 70);
        listener.choose(folder("体験版"));
        assert_eq!(
            listener.choose(AudioSource::List),
            at("wav/part2/01 night.wav", 70)
        );
    }

    #[test]
    fn a_list_that_plays_changes_without_a_break() {
        let mut listener = Listener(
            with_list(&["mp3/part1/01 dawn.mp3", "bonus/talk.mp3"], &[]),
            0,
        );
        let id = listener
            .0
            .service
            .open(opening("first"))
            .expect("open")
            .installation_id;
        listener.choose(AudioSource::List);
        let save = |paths: &[&str], playing: &str| {
            listener
                .0
                .service
                .save_audio_list(&id, relative(paths), Some(&relative(&[playing])[0]))
                .expect("saved")
        };
        let tracks = |saved: SavedAudioList| {
            saved
                .session
                .expect("the session of the list")
                .items
                .iter()
                .map(|item| (item.relative_path.as_str().to_owned(), item.ordinal))
                .collect::<Vec<_>>()
        };
        let expected = |tracks: &[(&str, u32)]| {
            tracks
                .iter()
                .map(|(path, ordinal)| ((*path).to_owned(), *ordinal))
                .collect::<Vec<_>>()
        };

        assert_eq!(
            tracks(save(
                &[
                    "wav/part2/01 night.wav",
                    "bonus/talk.mp3",
                    "mp3/part1/01 dawn.mp3"
                ],
                "bonus/talk.mp3"
            )),
            expected(&[
                ("wav/part2/01 night.wav", 2),
                ("bonus/talk.mp3", 1),
                ("mp3/part1/01 dawn.mp3", 0),
            ])
        );
        // The track that plays stays until it is over.
        let saved = save(&["mp3/part1/01 dawn.mp3"], "bonus/talk.mp3");
        assert_eq!(saved.list.len(), 1);
        assert_eq!(
            tracks(saved),
            expected(&[("mp3/part1/01 dawn.mp3", 0), ("bonus/talk.mp3", 1)])
        );
        // A number once used names no other file.
        assert_eq!(
            tracks(save(
                &["mp3/part1/02 rain.mp3", "mp3/part1/01 dawn.mp3"],
                "mp3/part1/01 dawn.mp3"
            )),
            expected(&[("mp3/part1/02 rain.mp3", 3), ("mp3/part1/01 dawn.mp3", 0)])
        );
        assert_eq!(
            tracks(save(&[], "mp3/part1/01 dawn.mp3")),
            expected(&[("mp3/part1/01 dawn.mp3", 0)])
        );
    }

    #[test]
    fn a_late_place_does_not_bring_back_the_old_order_of_a_list() {
        let mut listener = Listener(
            with_list(&["mp3/part1/01 dawn.mp3", "bonus/talk.mp3"], &[]),
            0,
        );
        listener.choose(AudioSource::List);
        let service = &listener.0.service;
        let session = MediaSessionId("session-1".to_owned());
        let old = service.open_session(&session).expect("session");
        service
            .save_audio_list(
                &old.installation_id,
                relative(&["bonus/talk.mp3", "mp3/part1/01 dawn.mp3"]),
                None,
            )
            .expect("saved");
        service.remember(old).expect("late");
        assert_eq!(
            paths(&service.open_session(&session).expect("session")),
            ["bonus/talk.mp3", "mp3/part1/01 dawn.mp3"]
        );
    }

    #[test]
    fn a_list_takes_only_tracks_of_the_work_and_each_once() {
        let Versions {
            service, sessions, ..
        } = with_list(&["gone.mp3"], &[]);
        let id = InstallationId("installation-audio".to_owned());
        let saved = service
            .save_audio_list(
                &id,
                relative(&["bonus/talk.mp3", "gone.mp3", "bonus/talk.mp3"]),
                None,
            )
            .expect("saved");
        assert_eq!(saved.session, None);
        assert_eq!(
            *sessions.list.lock().expect("list"),
            relative(&["bonus/talk.mp3", "gone.mp3"])
        );
        for other in ["art/cover.webp", "another.mp3"] {
            assert!(matches!(
                service.save_audio_list(&id, relative(&[other]), None),
                Err(MediaError::InvalidRequest(_))
            ));
        }
    }

    #[test]
    fn lengths_are_read_of_audio_only_and_a_screen_at_a_time() {
        struct Minute;
        impl AudioDurations for Minute {
            fn duration_ms(&self, _: &str, path: &RelativePath) -> Option<u64> {
                (path.as_str() != "gone.mp3").then_some(60_000)
            }
        }
        let service = versions(work_of(&TWO_FORMATS_IN_PARTS))
            .service
            .with_durations(Arc::new(Minute));
        let id = InstallationId("installation-audio".to_owned());
        assert_eq!(
            service
                .audio_lengths(&id, &relative(&["a.mp3", "gone.mp3", "a.txt"]))
                .expect("lengths"),
            [Some(60_000), None, None]
        );
        assert!(
            service
                .audio_lengths(&id, &vec![relative(&["a.mp3"])[0].clone(); 101])
                .is_err()
        );
    }

    /// Files on disk, with paths from the root.
    struct Disk {
        files: Vec<(String, u64)>,
        limit: usize,
        asked: Mutex<Vec<String>>,
    }

    impl WorkFolderReader for Disk {
        fn read_folder(
            &self,
            _: &str,
            within: &str,
            limit: usize,
        ) -> Result<FolderFiles, MediaError> {
            self.asked.lock().expect("asked").push(within.to_owned());
            let limit = limit.min(self.limit);
            Ok(FolderFiles {
                files: self
                    .files
                    .iter()
                    .filter(|(path, _)| {
                        within.is_empty() || path.starts_with(&format!("{within}/"))
                    })
                    .take(limit)
                    .map(|(path, size)| (RelativePath::parse(path).expect("path"), *size))
                    .collect(),
                complete: self.files.len() <= limit,
            })
        }

        fn has_file(&self, _: &str, path: &RelativePath) -> bool {
            self.files.iter().any(|(file, _)| file == path.as_str())
        }
    }

    #[test]
    fn a_choice_whose_files_are_gone_from_disk_leaves_the_open_session() {
        let Versions {
            service, sessions, ..
        } = versions(work_of_two_versions());
        let service = service.with_work_folders(Arc::new(Disk {
            files: vec![("wav/02.wav".to_owned(), 1)],
            limit: usize::MAX,
            asked: Mutex::default(),
        }));
        let open = service.open(opening("first")).expect("automatic session");

        assert!(matches!(
            service.open_audio_source(opening("second"), AudioSource::TopFolder),
            Err(MediaError::EmptyInventory)
        ));
        assert_eq!(
            sessions
                .read_open_media_session(&open.installation_id)
                .expect("open session"),
            Some(open)
        );
        // One file is still there.
        service
            .open_audio_source(opening("third"), folder("wav"))
            .expect("chosen folder");
    }

    fn listed(work: Installation, files: &[&str], limit: usize) -> (AudioFiles, Vec<String>) {
        let id = work.id.clone();
        let disk = Arc::new(Disk {
            files: files.iter().map(|path| ((*path).to_owned(), 10)).collect(),
            limit,
            asked: Mutex::default(),
        });
        let service = versions(work)
            .service
            .with_work_folders(Arc::clone(&disk) as Arc<dyn WorkFolderReader>);
        let files = service.audio_files(&id).expect("files");
        let asked = disk.asked.lock().expect("asked").clone();
        (files, asked)
    }

    fn shown(files: &AudioFiles) -> Vec<(&str, AudioFileKind)> {
        files
            .files
            .iter()
            .map(|file| (file.path.as_str(), file.kind))
            .collect()
    }

    #[test]
    fn the_folders_of_a_work_are_listed_as_they_are_on_disk() {
        let mut work = work_of(&[
            "作品/mp3/01.mp3",
            "作品/mp3/2.mp3",
            "作品/mp3/10.mp3",
            "作品/wav/01.wav",
            "作品/wav/left out.wav",
        ]);
        work.overrides.content_items = [
            ("作品/wav/left out.wav", true, None),
            ("作品/mp3/10.mp3", false, Some(1)),
        ]
        .map(|(path, ignored, order)| ContentItemOverride {
            relative_path: RelativePath::parse(path).expect("path"),
            media_type: None,
            ignored,
            order,
        })
        .to_vec();
        for item in &mut work.detection.content_items {
            item.size_bytes = Some(10);
        }
        let (files, asked) = listed(
            work,
            &[
                "another work/01.mp3",
                "作品/mp3/10.mp3",
                "作品/mp3/2.mp3",
                "作品/mp3/01.mp3",
                "作品/wav/01.wav",
                "作品/wav/left out.wav",
                "作品/wav/new.wav",
                "作品/art/cover.JPG",
                "作品/art/deep/story.TXT",
                "作品/tool.exe",
            ],
            usize::MAX,
        );

        assert_eq!(asked, ["作品"]);
        assert_eq!(files.root, "作品");
        assert!(files.complete);
        assert_eq!(
            shown(&files),
            [
                ("作品/tool.exe", AudioFileKind::Other),
                ("作品/art/cover.JPG", AudioFileKind::Picture),
                ("作品/art/deep/story.TXT", AudioFileKind::Text),
                // The player numbered it.
                ("作品/mp3/10.mp3", AudioFileKind::Audio),
                ("作品/mp3/01.mp3", AudioFileKind::Audio),
                ("作品/mp3/2.mp3", AudioFileKind::Audio),
                ("作品/wav/01.wav", AudioFileKind::Audio),
                // Not known to the library yet, so nothing plays it.
                ("作品/wav/new.wav", AudioFileKind::Other),
            ]
        );
        let folders = files
            .folders
            .iter()
            .map(|folder| {
                (
                    folder.path.as_str(),
                    folder.tracks,
                    folder.size_bytes,
                    (folder.audio, folder.files, folder.total_bytes),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            folders,
            [
                ("作品", 3, Some(30), (4, 8, 80)),
                ("作品/art", 0, Some(0), (0, 2, 20)),
                ("作品/art/deep", 0, Some(0), (0, 1, 10)),
                ("作品/mp3", 3, Some(30), (3, 3, 30)),
                ("作品/wav", 1, Some(10), (1, 2, 20)),
            ]
        );
    }

    #[test]
    fn a_single_file_among_other_works_lists_only_itself() {
        let (files, asked) = listed(work_of(&["01.mp3"]), &["01.mp3", "other.mp3"], 100);

        assert!(asked.is_empty());
        assert_eq!(shown(&files), [("01.mp3", AudioFileKind::Audio)]);
        assert!(files.complete);
        assert_eq!(files.folders.len(), 1);
    }

    #[test]
    fn a_listing_that_stopped_still_has_all_audio() {
        let (files, _) = listed(
            work_of(&["w/a/01.mp3", "w/z/02.mp3"]),
            &["w/a/01.mp3", "w/a/2.jpg", "w/b/3.jpg", "w/z/02.mp3"],
            2,
        );

        assert!(!files.complete);
        assert_eq!(
            shown(&files),
            [
                ("w/a/01.mp3", AudioFileKind::Audio),
                ("w/a/2.jpg", AudioFileKind::Picture),
                ("w/z/02.mp3", AudioFileKind::Audio),
            ]
        );
    }

    #[test]
    fn a_folder_of_many_pictures_lists_the_first_and_counts_the_rest() {
        let mut names = vec!["w/01.mp3".to_owned(), "w/02.mp3".to_owned()];
        names.extend((0..250).map(|number| format!("w/art/{number}.jpg")));
        let names = names.iter().map(String::as_str).collect::<Vec<_>>();
        let (files, _) = listed(work_of(&["w/01.mp3", "w/02.mp3"]), &names, usize::MAX);

        let art = &files.folders[1];
        assert_eq!(
            (art.path.as_str(), art.files, art.unlisted),
            ("w/art", 250, 50)
        );
        assert_eq!(files.files.len(), 202);
        assert!(files.complete);
    }

    #[test]
    fn two_formats_in_one_folder_are_listed_as_a_set_each() {
        let names = ["w/audio/01.mp3", "w/audio/01.wav", "w/audio/02.mp3"];
        let (files, _) = listed(work_of(&names), &names, usize::MAX);

        assert_eq!(files.root, "w/audio");
        assert_eq!(files.folders[0].tracks, 2);
        assert_eq!(files.folders[0].plays, files.sets[0].tracks);
        assert_eq!(
            files
                .sets
                .iter()
                .map(|set| (set.folder.as_str(), set.own, set.tracks.len(), set.lossless))
                .collect::<Vec<_>>(),
            [("w/audio", true, 2, false), ("w/audio", true, 1, true)]
        );
        assert_eq!(files.automatic, Some(files.sets[0].source.clone()));
    }

    #[test]
    fn a_folder_of_the_listing_plays_what_it_says() {
        let work = work_of(&TWO_FORMATS_IN_PARTS);
        let (files, _) = listed(work.clone(), &TWO_FORMATS_IN_PARTS, usize::MAX);
        let Versions { service, .. } = versions(work);

        assert_eq!(files.automatic, Some(AudioSource::Automatic));
        for set in &files.sets {
            let session = service
                .open_audio_source(opening("set"), set.source.clone())
                .expect("the set plays");
            assert_eq!(session.items.len(), set.tracks.len(), "{:?}", set.source);
        }
        for entry in files.folders.iter().filter(|entry| !entry.path.is_empty()) {
            let session = service
                .open_audio_source(opening(&entry.path), folder(&entry.path))
                .expect("the folder plays");
            assert_eq!(session.items.len() as u32, entry.tracks, "{}", entry.path);
            let played = session
                .items
                .iter()
                .map(|item| item.relative_path.clone())
                .collect::<Vec<_>>();
            if entry.plays.is_empty() {
                assert!(
                    played
                        .iter()
                        .all(|path| parent_path(path.as_str()) == entry.path)
                );
            } else {
                assert_eq!(played, entry.plays, "{}", entry.path);
            }
        }
    }

    #[test]
    fn a_session_an_update_interrupted_opens_with_the_new_list_at_its_place() {
        let Versions {
            service, sessions, ..
        } = versions(work_of(&TWO_FORMATS_IN_PARTS));
        let mut old = service
            .open_audio_source(opening("old"), folder("wav/part2"))
            .expect("the old list");
        old.status = MediaSessionStatus::Interrupted;
        *sessions.session.lock().expect("session") = Some(old);
        *sessions.source.lock().expect("source") = AudioSource::Automatic;
        *sessions.queue.lock().expect("queue") = Some(place("wav/part2/01 night.wav"));

        let session = service.open(opening("new")).expect("open");

        assert_eq!(session.id.0, "new");
        assert_eq!(paths(&session), PICKED);
        assert_eq!(session.progress.item_ordinal, 2);
        assert_eq!(session.progress.position_ms, 42_000);
    }

    #[test]
    fn a_players_order_and_hidden_files_hold_for_the_version_that_plays() {
        let mut work = work_of(&["wav/01.wav", "wav/02.wav", "mp3/01.mp3", "mp3/02.mp3"]);
        let change = |path: &str, ignored, order| ContentItemOverride {
            relative_path: RelativePath::parse(path).expect("path"),
            media_type: None,
            ignored,
            order,
        };
        work.overrides.content_items = vec![
            change("wav/02.wav", false, Some(0)),
            change("mp3/01.mp3", true, None),
        ];

        let session = versions(work)
            .service
            .open(opening("session"))
            .expect("open");

        assert_eq!(paths(&session), ["mp3/02.mp3", "wav/01.wav"]);
    }

    struct TwoWorks(MemoryInstallationStore, Installation);

    impl InstallationStore for TwoWorks {
        fn create(&self, installation: &Installation) -> Result<(), InstallationLibraryError> {
            self.0.create(installation)
        }

        fn create_or_refresh(
            &self,
            installation: &Installation,
        ) -> Result<Installation, InstallationLibraryError> {
            self.0.create_or_refresh(installation)
        }

        fn read(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<Installation>, InstallationLibraryError> {
            self.0.read(installation_id)
        }

        fn list(&self) -> Result<Vec<Installation>, InstallationLibraryError> {
            Ok(vec![self.0.installation.clone(), self.1.clone()])
        }

        fn replace_detection(
            &self,
            installation_id: &InstallationId,
            detection: &InstallationDetection,
            status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            self.0
                .replace_detection(installation_id, detection, status, updated_at)
        }

        fn replace_overrides(
            &self,
            installation_id: &InstallationId,
            overrides: &InstallationOverrides,
            status: InstallationStatus,
            updated_at: &str,
        ) -> Result<(), InstallationLibraryError> {
            self.0
                .replace_overrides(installation_id, overrides, status, updated_at)
        }
    }

    struct BothHeard;

    impl WorkPreferenceStore for BothHeard {
        fn read_work_preference(
            &self,
            _work_code: &str,
        ) -> Result<Option<WorkPreference>, WorkPreferenceError> {
            Ok(None)
        }

        fn list_work_preferences(&self) -> Result<Vec<WorkPreference>, WorkPreferenceError> {
            Ok(Vec::new())
        }

        fn replace_work_preference(
            &self,
            _work_code: &str,
            _preference: Option<WorkPreferenceKind>,
            _updated_at: &str,
        ) -> Result<Option<WorkPreference>, WorkPreferenceError> {
            unreachable!()
        }
    }

    impl LibraryActivityReader for BothHeard {
        fn read_library_activity(&self) -> Result<LibraryActivitySnapshot, LibraryShelvesError> {
            let heard = |id: &str, occurred_at: &str| LibraryRecentActivity {
                installation_id: InstallationId(id.to_owned()),
                action: Some(LaunchActionKind::PlayAudio),
                kind: LibraryActivityKind::MediaSession,
                occurred_at: occurred_at.to_owned(),
                active: false,
            };
            Ok(LibraryActivitySnapshot {
                recent: vec![
                    heard("installation-audio", "2026-12-20T12:00:00Z"),
                    heard("installation-second", "2026-12-19T12:00:00Z"),
                ],
                ..LibraryActivitySnapshot::default()
            })
        }
    }

    #[test]
    fn the_mixed_voice_queue_takes_each_works_list_and_keeps_its_place() {
        let first = work_of(&TWO_FORMATS_IN_PARTS);
        let mut second = work_of(&["flac/01.flac", "mp3/01.mp3"]);
        second.id = InstallationId("installation-second".to_owned());
        second.overrides.catalog_identity = Some(ManualCatalogIdentity::CatalogWork {
            work_code: "RJ00000104".to_owned(),
        });
        let Versions {
            service, sessions, ..
        } = versions(first.clone());
        *sessions.queue.lock().expect("queue") = Some(MediaQueueState {
            kind: MediaSessionKind::PersonalizedVoice,
            installation_id: None,
            ..place("wav/part1/02 rain.wav")
        });
        let queue = PersonalizedVoiceQueueService::new(
            Arc::new(service),
            Arc::new(TwoWorks(
                MemoryInstallationStore {
                    installation: first,
                },
                second,
            )),
            sessions,
            Arc::new(BothHeard),
            Arc::new(BothHeard),
        );

        let session = queue
            .open(OpenPersonalizedVoiceQueueRequest {
                session_id: MediaSessionId("mixed".to_owned()),
                opened_at: "2026-12-21T12:00:00Z".to_owned(),
            })
            .expect("mixed queue");

        assert_eq!(
            paths(&session),
            [PICKED[0], "mp3/01.mp3", PICKED[1], PICKED[2], PICKED[3]]
        );
        assert_eq!(session.progress.item_ordinal, 2);
        assert_eq!(session.progress.position_ms, 42_000);
    }

    struct RecordingSubtitles {
        asked: Mutex<Vec<(String, String)>>,
    }

    impl AudioSubtitleReader for RecordingSubtitles {
        fn read_subtitles(
            &self,
            root_path: &str,
            relative_path: &RelativePath,
        ) -> Result<Vec<SubtitleTrack>, MediaError> {
            self.asked
                .lock()
                .expect("asked")
                .push((root_path.to_owned(), relative_path.as_str().to_owned()));
            let cue = |text: &str| SubtitleCue {
                start_ms: 1_000,
                end_ms: 2_000,
                text: text.to_owned(),
                romaji: None,
                edited: false,
                untranslated: false,
            };
            Ok(vec![
                SubtitleTrack {
                    id: "file-0".to_owned(),
                    origin: SubtitleOrigin::File,
                    language: Some("ja".to_owned()),
                    label: "ja".to_owned(),
                    cues: vec![cue("見本"), cue("♪")],
                },
                SubtitleTrack {
                    id: "file-1".to_owned(),
                    origin: SubtitleOrigin::File,
                    language: Some("en".to_owned()),
                    label: "en".to_owned(),
                    cues: vec![cue("Made up")],
                },
            ])
        }

        fn read_pack_file(&self, _path: &str, _language: &str) -> Option<Vec<SubtitleCue>> {
            unreachable!()
        }
    }

    struct BracketRomanizer;

    impl Romanizer for BracketRomanizer {
        fn romaji(&self, text: &str) -> Option<String> {
            (text != "♪").then(|| format!("[{text}]"))
        }
    }

    fn subtitle_service(
        installation: Installation,
        reader: Arc<dyn AudioSubtitleReader>,
    ) -> MediaService {
        MediaService::new(
            Arc::new(MemoryInstallationStore { installation }),
            Arc::new(MemoryPreparationStore),
            Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: None,
            }),
            Arc::new(UnusedInventory),
            Arc::new(UnusedWaveforms),
        )
        .with_subtitles(reader)
        .with_romanizer(Arc::new(BracketRomanizer))
    }

    fn cue(text: &str) -> SubtitleCue {
        SubtitleCue {
            start_ms: 1_000,
            end_ms: 2_000,
            text: text.to_owned(),
            romaji: None,
            edited: false,
            untranslated: false,
        }
    }

    /// A Japanese file beside each track; a pack file read gives its language.
    #[derive(Default)]
    struct JapaneseBeside {
        pack_reads: Mutex<Vec<String>>,
    }

    impl AudioSubtitleReader for JapaneseBeside {
        fn read_subtitles(
            &self,
            _root_path: &str,
            _relative_path: &RelativePath,
        ) -> Result<Vec<SubtitleTrack>, MediaError> {
            Ok(vec![SubtitleTrack {
                id: "file-0".to_owned(),
                origin: SubtitleOrigin::File,
                language: Some("ja".to_owned()),
                label: "ja".to_owned(),
                cues: vec![cue("見本")],
            }])
        }

        fn read_pack_file(&self, path: &str, language: &str) -> Option<Vec<SubtitleCue>> {
            self.pack_reads
                .lock()
                .expect("pack reads")
                .push(path.to_owned());
            Some(vec![cue(&format!("pack {language}"))])
        }
    }

    struct NothingListed;

    impl PublishedSubtitlePacks for NothingListed {
        fn listed(&self, _work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError> {
            Ok(Vec::new())
        }

        fn download(
            &self,
            _work: &str,
            _day: &str,
        ) -> Result<FetchedSubtitlePack, SubtitlePackError> {
            unreachable!()
        }
    }

    /// The pack kept for RJ01: track `01` in Japanese and English.
    struct KeptPack;

    impl SubtitlePackCache for KeptPack {
        fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError> {
            assert_eq!(work, "RJ01");
            let file = |language: &str| {
                serde_json::json!({"name": format!("subs/01.{language}.vtt"), "bytes": 40,
                    "sha256": "e".repeat(64)})
            };
            let manifest = serde_json::json!({
                "kind": "subtitles", "format": 1, "work": "RJ01", "version": "2024-05-01",
                "languages": ["ja", "en"], "made": "2026-12-20T12:00:00Z", "reviewed": true,
                "file": {"name": "subs.zip", "bytes": 300, "sha256": "f".repeat(64)},
                "tracks": [{"stem": "01", "duration_ms": 60_000, "cues": 1,
                    "files": {"ja": file("ja"), "en": file("en")}, "audio": []}]
            });
            Ok(Some(KeptSubtitlePack {
                manifest: SubtitlePackManifest::read(
                    manifest.to_string().as_bytes(),
                    "RJ01",
                    "2024-05-01",
                )
                .expect("manifest"),
                folder: "/cache/RJ01/2024-05-01".to_owned(),
            }))
        }

        fn keep(&self, _pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError> {
            unreachable!()
        }
    }

    struct TrackLengths;

    impl AudioDurations for TrackLengths {
        fn duration_ms(&self, _root_path: &str, relative_path: &RelativePath) -> Option<u64> {
            (relative_path.as_str() == "disc/01.flac").then_some(60_250)
        }
    }

    /// Japanese and English made for every track.
    struct MadeBoth;

    impl MadeSubtitleStore for MadeBoth {
        fn track_key(&self, _root_path: &str, _relative_path: &RelativePath) -> Option<String> {
            unreachable!()
        }

        fn record(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<
            Option<crate::made_subtitles::MadeRecord>,
            crate::made_subtitles::MadeSubtitlesError,
        > {
            unreachable!()
        }

        fn records(
            &self,
        ) -> Result<Vec<crate::made_subtitles::MadeRecord>, crate::made_subtitles::MadeSubtitlesError>
        {
            unreachable!()
        }

        fn save_record(
            &self,
            _record: &crate::made_subtitles::MadeRecord,
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }

        fn save_japanese(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
            _cues: &[crate::subtitle_rules::TimedText],
            _shown: &[crate::subtitle_rules::TimedText],
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }

        fn japanese(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
        ) -> Result<
            Option<Vec<crate::subtitle_rules::TimedText>>,
            crate::made_subtitles::MadeSubtitlesError,
        > {
            unreachable!()
        }

        fn save_english(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
            _shown: &[crate::subtitle_rules::TimedText],
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }

        fn subtitles(
            &self,
            _installation_id: &InstallationId,
            _root_path: &str,
            _relative_path: &RelativePath,
        ) -> TrackSubtitles {
            TrackSubtitles {
                languages: vec![
                    ("ja".to_owned(), vec![cue("made ja")]),
                    ("en".to_owned(), vec![cue("made en")]),
                ],
                heard_with: Some("whisper".to_owned()),
            }
        }

        fn remove(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }
    }

    #[test]
    fn reads_the_files_beside_a_track_first_then_the_packs_other_languages() {
        let mut installation = installation_fixture();
        installation.overrides.catalog_identity = Some(ManualCatalogIdentity::CatalogWork {
            work_code: "RJ01".to_owned(),
        });
        let reader = Arc::new(JapaneseBeside::default());
        let service = subtitle_service(installation.clone(), reader.clone())
            .with_subtitle_packs(Arc::new(SubtitlePacks::new(
                Arc::new(NothingListed),
                Arc::new(KeptPack),
                Arc::new(TrackLengths),
            )))
            .with_made_subtitles(Arc::new(MadeBoth));
        let session_id = MediaSessionId("media-audio".to_owned());
        service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: session_id.clone(),
                opened_at: "2026-12-20T12:00:00Z".to_owned(),
            })
            .expect("open media session");

        let subtitles = service
            .read_audio_subtitles(&session_id, 1)
            .expect("subtitles");
        let summary = subtitles
            .tracks
            .iter()
            .map(|track| {
                (
                    track.id.as_str(),
                    track.origin,
                    track.cues[0].text.as_str(),
                    track.cues[0].romaji.as_deref(),
                )
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                ("file-0", SubtitleOrigin::File, "見本", Some("[見本]")),
                ("pack-en", SubtitleOrigin::Pack, "pack en", None),
            ]
        );
        assert_eq!(
            *reader.pack_reads.lock().expect("pack reads"),
            [Path::new("/cache/RJ01/2024-05-01")
                .join("subs/01.en.vtt")
                .to_string_lossy()]
        );
        let json = serde_json::to_value(&subtitles).expect("subtitles as JSON");
        assert_eq!(json["tracks"][1]["origin"], "pack");
        assert!(json.get("otherVersion").is_none());

        let other = service
            .read_audio_subtitles(&session_id, 0)
            .expect("subtitles");
        assert_eq!(
            other
                .tracks
                .iter()
                .map(|track| (track.id.as_str(), track.origin, track.cues[0].text.as_str()))
                .collect::<Vec<_>>(),
            [
                ("file-0", SubtitleOrigin::File, "見本"),
                ("made-en", SubtitleOrigin::Made, "made en"),
            ]
        );
        assert!(other.other_version);
        let json = serde_json::to_value(&other).expect("subtitles as JSON");
        assert_eq!(json["otherVersion"], true);
        assert_eq!(json["tracks"][1]["origin"], "made");
        assert_eq!(
            service.audio_subtitle_pack(&session_id, 1).expect("offer"),
            AudioSubtitlePack::Ready
        );
    }

    #[derive(Default)]
    struct MemoryCorrections(Mutex<Vec<SubtitleCorrection>>);

    impl SubtitleCorrectionStore for MemoryCorrections {
        fn read_subtitle_corrections(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<Vec<SubtitleCorrection>, MediaError> {
            Ok(self.0.lock().expect("corrections").clone())
        }

        fn save_subtitle_corrections(
            &self,
            _installation_id: &InstallationId,
            corrections: &[SubtitleCorrection],
        ) -> Result<(), MediaError> {
            *self.0.lock().expect("corrections") = corrections.to_vec();
            Ok(())
        }
    }

    /// Nothing beside the tracks; the pack's lines are the made ones' equals
    /// in time, with other words and without the last line.
    struct PackOverMade;

    impl AudioSubtitleReader for PackOverMade {
        fn read_subtitles(
            &self,
            _root_path: &str,
            _relative_path: &RelativePath,
        ) -> Result<Vec<SubtitleTrack>, MediaError> {
            Ok(Vec::new())
        }

        fn read_pack_file(&self, _path: &str, language: &str) -> Option<Vec<SubtitleCue>> {
            Some(vec![line(1_100, &format!("pack {language}"))])
        }
    }

    fn line(start_ms: u64, text: &str) -> SubtitleCue {
        SubtitleCue {
            start_ms,
            end_ms: start_ms + 1_000,
            ..cue(text)
        }
    }

    /// The pack is offered, and kept once it is downloaded.
    #[derive(Default)]
    struct PackToGet(Mutex<bool>);

    impl PublishedSubtitlePacks for PackToGet {
        fn listed(&self, _work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError> {
            Ok(vec![ListedSubtitlePack {
                day: "2024-05-01".to_owned(),
                made: "2026-12-20T12:00:00Z".to_owned(),
            }])
        }

        fn download(
            &self,
            work: &str,
            _day: &str,
        ) -> Result<FetchedSubtitlePack, SubtitlePackError> {
            Ok(FetchedSubtitlePack {
                manifest: KeptPack.kept(work)?.expect("pack").manifest,
                zip: Vec::new(),
            })
        }
    }

    impl SubtitlePackCache for PackToGet {
        fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError> {
            if *self.0.lock().expect("kept") {
                KeptPack.kept(work)
            } else {
                Ok(None)
            }
        }

        fn keep(&self, _pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError> {
            *self.0.lock().expect("kept") = true;
            Ok(())
        }
    }

    struct Remade {
        record: Mutex<Option<crate::made_subtitles::MadeRecord>>,
        japanese: Mutex<Vec<SubtitleCue>>,
    }

    impl MadeSubtitleStore for Remade {
        fn track_key(&self, _root_path: &str, _relative_path: &RelativePath) -> Option<String> {
            unreachable!()
        }

        fn record(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<
            Option<crate::made_subtitles::MadeRecord>,
            crate::made_subtitles::MadeSubtitlesError,
        > {
            Ok(self.record.lock().expect("record").clone())
        }

        fn records(
            &self,
        ) -> Result<Vec<crate::made_subtitles::MadeRecord>, crate::made_subtitles::MadeSubtitlesError>
        {
            unreachable!()
        }

        fn save_record(
            &self,
            record: &crate::made_subtitles::MadeRecord,
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            *self.record.lock().expect("record") = Some(record.clone());
            Ok(())
        }

        fn save_japanese(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
            _cues: &[crate::subtitle_rules::TimedText],
            _shown: &[crate::subtitle_rules::TimedText],
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }

        fn japanese(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
        ) -> Result<
            Option<Vec<crate::subtitle_rules::TimedText>>,
            crate::made_subtitles::MadeSubtitlesError,
        > {
            unreachable!()
        }

        fn save_english(
            &self,
            _installation_id: &InstallationId,
            _key: &str,
            _shown: &[crate::subtitle_rules::TimedText],
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }

        fn subtitles(
            &self,
            _installation_id: &InstallationId,
            _root_path: &str,
            _relative_path: &RelativePath,
        ) -> TrackSubtitles {
            let japanese = self.japanese.lock().expect("japanese").clone();
            TrackSubtitles {
                languages: if japanese.is_empty() {
                    Vec::new()
                } else {
                    vec![("ja".to_owned(), japanese)]
                },
                heard_with: Some("whisper".to_owned()),
            }
        }

        fn remove(
            &self,
            _installation_id: &InstallationId,
        ) -> Result<(), crate::made_subtitles::MadeSubtitlesError> {
            unreachable!()
        }
    }

    struct CorrectedWork {
        service: MediaService,
        made: Arc<Remade>,
        id: InstallationId,
        session: MediaSessionId,
    }

    impl CorrectedWork {
        /// Two lines made, both corrected on track 01.
        fn new() -> Self {
            let mut installation = installation_fixture();
            installation.overrides.catalog_identity = Some(ManualCatalogIdentity::CatalogWork {
                work_code: "RJ01".to_owned(),
            });
            let made = Arc::new(Remade {
                record: Mutex::new(None),
                japanese: Mutex::new(vec![line(1_000, "一"), line(5_000, "二")]),
            });
            let pack = Arc::new(PackToGet::default());
            let service = subtitle_service(installation.clone(), Arc::new(PackOverMade))
                .with_subtitle_packs(Arc::new(SubtitlePacks::new(
                    pack.clone(),
                    pack,
                    Arc::new(TrackLengths),
                )))
                .with_made_subtitles(made.clone())
                .with_subtitle_corrections(Arc::new(MemoryCorrections::default()));
            let work = Self {
                service,
                made,
                id: installation.id.clone(),
                session: MediaSessionId("media-audio".to_owned()),
            };
            work.wants(Wanted::Done);
            work.service
                .open(OpenMediaSessionRequest {
                    installation_id: installation.id,
                    session_id: work.session.clone(),
                    opened_at: "2026-12-20T12:00:00Z".to_owned(),
                })
                .expect("open media session");
            for (start_ms, was, text) in [(1_000, "一", "壱"), (5_000, "二", "弐")] {
                work.service
                    .correct_audio_subtitles(
                        &work.session,
                        1,
                        &[SubtitleLineChange {
                            language: "ja".to_owned(),
                            start_ms,
                            was: Some(was.to_owned()),
                            text: Some(text.to_owned()),
                        }],
                    )
                    .expect("correct");
            }
            work
        }

        fn wants(&self, wanted: Wanted) {
            *self.made.record.lock().expect("record") = Some(crate::made_subtitles::MadeRecord {
                format: 1,
                installation_id: self.id.clone(),
                wanted,
                first_track: None,
                asked_at: "2026-12-20T12:00:00Z".to_owned(),
                total: 1,
                asked: Vec::new(),
                tracks: BTreeMap::new(),
                translate_again: Vec::new(),
                after_english: None,
            });
        }

        fn read(&self) -> AudioSubtitles {
            self.service
                .read_audio_subtitles(&self.session, 1)
                .expect("subtitles")
        }

        fn japanese(&self) -> Vec<(String, bool)> {
            let read = self.read();
            read.tracks[0]
                .cues
                .iter()
                .map(|cue| (cue.text.clone(), cue.edited))
                .collect()
        }

        fn settle(&self) -> u32 {
            self.service
                .settle_corrections(&self.session, 1)
                .expect("settle")
        }
    }

    fn seen(lines: &[(&str, bool)]) -> Vec<(String, bool)> {
        lines
            .iter()
            .map(|(text, edited)| ((*text).to_owned(), *edited))
            .collect()
    }

    #[test]
    fn corrected_lines_show_with_their_own_romaji_and_are_counted_for_the_work() {
        let work = CorrectedWork::new();
        let read = work.read();
        assert_eq!(work.japanese(), seen(&[("壱", true), ("弐", true)]));
        assert_eq!(read.tracks[0].cues[0].romaji.as_deref(), Some("[壱]"));
        assert_eq!(
            (read.corrected_lines, read.corrections_unsettled),
            (2, false)
        );
        assert_eq!(read.made_with.as_deref(), Some("whisper"));
        let other = work
            .service
            .read_audio_subtitles(&work.session, 0)
            .expect("the other track");
        assert_eq!(other.tracks[0].cues[0].text, "一");
        assert_eq!(other.corrected_lines, 2);
        let json = serde_json::to_value(&other).expect("JSON");
        assert!(json["tracks"][0]["cues"][0].get("edited").is_none());
    }

    #[test]
    fn corrections_the_player_keeps_go_onto_the_pack_and_the_lost_ones_are_counted() {
        let work = CorrectedWork::new();
        let fetched = work
            .service
            .fetch_audio_subtitle_pack(&work.session, 1, Some(CorrectionsAnswer::Keep))
            .expect("fetch");
        assert_eq!(fetched, AudioSubtitlePackFetch::Fetched);
        assert_eq!(work.japanese(), seen(&[("壱", true)]));
        assert!(work.read().corrections_unsettled);

        assert_eq!(work.settle(), 1);
        assert_eq!(work.settle(), 0);
        let read = work.read();
        assert_eq!(
            (read.corrected_lines, read.corrections_unsettled),
            (1, false)
        );
        assert_eq!(work.japanese(), seen(&[("壱", true)]));
    }

    #[test]
    fn a_pack_fetched_without_a_word_or_not_fetched_drops_no_correction() {
        let work = CorrectedWork::new();
        work.service
            .fetch_audio_subtitle_pack(&work.session, 1, None)
            .expect("fetch");
        assert_eq!(work.japanese(), seen(&[("壱", true)]));
        assert_eq!(work.settle(), 0);
        assert_eq!(work.read().corrected_lines, 2);
    }

    #[test]
    fn corrections_the_player_replaces_go() {
        let work = CorrectedWork::new();
        work.service
            .fetch_audio_subtitle_pack(&work.session, 1, Some(CorrectionsAnswer::Replace))
            .expect("fetch");
        assert_eq!(work.japanese(), seen(&[("pack ja", false)]));
        assert_eq!(work.read().corrected_lines, 0);

        let remade = CorrectedWork::new();
        remade.wants(Wanted::Making);
        remade
            .service
            .answer_corrections(&remade.id, Some(CorrectionsAnswer::Replace))
            .expect("replace");
        assert_eq!(remade.japanese(), seen(&[("一", false), ("二", false)]));
    }

    #[test]
    fn corrections_kept_over_a_remake_settle_once_all_of_it_is_made() {
        let work = CorrectedWork::new();
        work.wants(Wanted::Making);
        work.service
            .answer_corrections(&work.id, Some(CorrectionsAnswer::Keep))
            .expect("keep");
        assert!(!work.read().corrections_unsettled);
        assert_eq!(work.settle(), 0);
        assert_eq!(work.japanese(), seen(&[("壱", true), ("弐", true)]));

        *work.made.japanese.lock().expect("japanese") =
            vec![line(1_050, "ひとつ"), line(3_000, "二")];
        assert_eq!(work.japanese(), seen(&[("壱", true), ("二", false)]));
        assert_eq!(work.read().corrected_lines, 2);
        work.wants(Wanted::Done);
        assert!(work.read().corrections_unsettled);
        assert_eq!(work.settle(), 1);
        assert_eq!(work.japanese(), seen(&[("壱", true), ("二", false)]));
        assert_eq!(work.read().corrected_lines, 1);
    }

    #[test]
    fn a_remake_cancelled_keeps_the_corrections_it_has_no_lines_for() {
        let work = CorrectedWork::new();
        work.service
            .answer_corrections(&work.id, Some(CorrectionsAnswer::Keep))
            .expect("keep");
        *work.made.record.lock().expect("record") = None;
        let lines = std::mem::take(&mut *work.made.japanese.lock().expect("japanese"));
        assert_eq!(work.settle(), 0);
        assert_eq!(work.read().corrected_lines, 2);
        assert!(!work.read().corrections_unsettled);
        *work.made.japanese.lock().expect("japanese") = lines;
        assert_eq!(work.japanese(), seen(&[("壱", true), ("弐", true)]));
    }

    #[test]
    fn reads_subtitles_only_for_a_track_of_an_open_audio_session() {
        let installation = installation_fixture();
        let reader = Arc::new(RecordingSubtitles {
            asked: Mutex::new(Vec::new()),
        });
        let service = subtitle_service(installation.clone(), reader.clone());
        let session_id = MediaSessionId("media-audio".to_owned());
        service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: session_id.clone(),
                opened_at: "2026-12-20T12:00:00Z".to_owned(),
            })
            .expect("open media session");

        let subtitles = service
            .read_audio_subtitles(&session_id, 1)
            .expect("subtitles");

        let romaji = |track: usize| {
            subtitles.tracks[track]
                .cues
                .iter()
                .map(|cue| cue.romaji.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(subtitles.tracks[1].cues[0].text, "Made up");
        assert_eq!(romaji(0), [Some("[見本]".to_owned()), None]);
        assert_eq!(romaji(1), [None]);
        assert_eq!(
            serde_json::to_value(&subtitles.tracks[1].cues[0]).expect("cue as JSON"),
            serde_json::json!({ "startMs": 1_000, "endMs": 2_000, "text": "Made up" })
        );
        assert_eq!(
            *reader.asked.lock().expect("asked"),
            vec![(installation.root_path.clone(), "disc/01.flac".to_owned())]
        );
        assert!(matches!(
            service.read_audio_subtitles(&session_id, 7),
            Err(MediaError::ItemNotFound(7))
        ));
        assert!(matches!(
            service.read_audio_subtitles(&MediaSessionId("media-unknown".to_owned()), 0),
            Err(MediaError::SessionNotFound(_))
        ));
        service
            .close(&session_id, "2026-12-20T13:00:00Z".to_owned())
            .expect("close media session");
        assert!(matches!(
            service.read_audio_subtitles(&session_id, 0),
            Err(MediaError::SessionClosed)
        ));
        assert_eq!(reader.asked.lock().expect("asked").len(), 1);
    }

    #[test]
    fn refuses_subtitles_for_a_video_session() {
        let mut installation = installation_fixture();
        let video = RelativePath::parse("disc/01.mp4").expect("video");
        installation.detection.content_items = vec![content(video.as_str(), MediaType::Video)];
        installation.overrides.content_items = Vec::new();
        installation.overrides.preferred_action = Some(ManualLaunchSelection {
            action: LaunchActionKind::PlayVideo,
            target: LaunchTarget::RelativePath(video),
            chosen_by: Default::default(),
        });
        let reader = Arc::new(RecordingSubtitles {
            asked: Mutex::new(Vec::new()),
        });
        let service = subtitle_service(installation.clone(), reader.clone());
        let session_id = MediaSessionId("media-video".to_owned());
        service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: session_id.clone(),
                opened_at: "2026-12-20T12:00:00Z".to_owned(),
            })
            .expect("open media session");

        assert!(matches!(
            service.read_audio_subtitles(&session_id, 0),
            Err(MediaError::UnsupportedAction)
        ));
        assert!(reader.asked.lock().expect("asked").is_empty());
    }

    #[test]
    fn saves_progress_from_the_session_kept_in_memory() {
        let installation = installation_fixture();
        let sessions = Arc::new(MemorySessionStore {
            reads: AtomicUsize::new(0),
            source: Mutex::default(),
            queue: Mutex::default(),
            ended: Mutex::default(),
            places: Mutex::default(),
            list: Mutex::default(),
            session: Mutex::new(None),
            resume: None,
        });
        let service = MediaService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation.clone(),
            }),
            Arc::new(MemoryPreparationStore),
            Arc::clone(&sessions) as Arc<dyn MediaSessionStore>,
            Arc::new(UnusedInventory),
            Arc::new(UnusedWaveforms),
        );
        let session_id = MediaSessionId("media-audio".to_owned());
        service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id.clone(),
                session_id: session_id.clone(),
                opened_at: "2026-08-09T12:00:00Z".to_owned(),
            })
            .expect("open media session");
        let reads_after_open = sessions.reads.load(AtomicOrdering::SeqCst);
        let progress = |second: u64| UpdateMediaProgressRequest {
            session_id: session_id.clone(),
            item_ordinal: 1,
            position_ms: second * 1_000,
            duration_ms: Some(180_000),
            completed: false,
            status: MediaSessionStatus::Active,
            updated_at: format!("2026-08-09T12:00:{second:02}Z"),
        };

        service
            .update_progress(progress(1))
            .expect("first progress");
        service
            .update_progress(progress(2))
            .expect("second progress");
        let updated = service
            .update_progress(progress(3))
            .expect("third progress");
        service.resolve_asset(&session_id, 1).expect("asset");

        assert_eq!(updated.progress.position_ms, 3_000);
        assert_eq!(updated.progress.item_ordinal, 1);
        assert_eq!(
            sessions.reads.load(AtomicOrdering::SeqCst),
            reads_after_open + 1
        );
        let stored = sessions
            .session
            .lock()
            .expect("session")
            .clone()
            .expect("stored");
        assert_eq!(stored.progress.position_ms, 3_000);
        assert_eq!(stored.updated_at, "2026-08-09T12:00:03Z");
    }

    #[test]
    fn opens_reviewed_media_in_manual_order_and_restores_matching_resume() {
        let installation = installation_fixture();
        let service = service_with_resume(Some(MediaResume {
            installation_id: installation.id.clone(),
            action: LaunchActionKind::PlayAudio,
            relative_path: RelativePath::parse("disc/01.flac").expect("resume path"),
            position_ms: 42_000,
            duration_ms: Some(180_000),
            completed: false,
            updated_at: "2026-08-09T11:00:00Z".to_owned(),
        }));

        let session = service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id,
                session_id: MediaSessionId("media-audio".to_owned()),
                opened_at: "2026-08-09T12:00:00Z".to_owned(),
            })
            .expect("open media session");

        assert_eq!(session.items.len(), 2);
        assert_eq!(session.items[0].relative_path.as_str(), "disc/02.flac");
        assert_eq!(session.items[1].relative_path.as_str(), "disc/01.flac");
        assert_eq!(session.progress.item_ordinal, 1);
        assert_eq!(session.progress.position_ms, 42_000);
        assert_eq!(session.progress.duration_ms, Some(180_000));
    }

    #[test]
    fn recovers_a_playable_album_from_an_older_prepared_package_without_an_action() {
        let installation = installation_fixture();
        let installation_id = installation.id.clone();
        let prepared = PreparedPackageInstallation {
            installation_id: installation_id.clone(),
            destination_root: "/synthetic/prepared/RJ00000110".to_owned(),
            content_root: None,
            preferred_action: None,
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: Vec::new(),
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 5,
            installed_bytes: 245,
            prepared_at: "2026-08-13T00:00:00Z".to_owned(),
            version: None,
            inner_unpack: None,
        };
        let inventory_item = |path: &str, media_type| MediaInventoryItem {
            relative_path: RelativePath::parse(path).expect("inventory path"),
            media_type,
            size_bytes: Some(1),
        };
        let service = MediaService::new(
            Arc::new(MemoryInstallationStore { installation }),
            Arc::new(FixedPreparationStore { prepared }),
            Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: None,
            }),
            Arc::new(FixedInventory {
                items: vec![
                    inventory_item("mp3/sa02_01.mp3", MediaType::Audio),
                    inventory_item("mp3/sa02_02.mp3", MediaType::Audio),
                    inventory_item("wav/sa02_01.wav", MediaType::Audio),
                    inventory_item("wav/sa02_02.wav", MediaType::Audio),
                    inventory_item("omake/cover.jpg", MediaType::Image),
                ],
            }),
            Arc::new(UnusedWaveforms),
        );

        let projected = service
            .read_prepared_package(&installation_id)
            .expect("read prepared package")
            .expect("prepared package");
        let action = projected.preferred_action.expect("recovered action");
        assert_eq!(action.action, LaunchActionKind::PlayAudio);
        assert_eq!(action.relative_path.as_str(), "mp3/sa02_01.mp3");
        assert_eq!(
            projected.content_root.as_ref().map(RelativePath::as_str),
            Some("mp3")
        );

        let session = service
            .open(OpenMediaSessionRequest {
                installation_id,
                session_id: MediaSessionId("media-prepared-audio".to_owned()),
                opened_at: "2026-08-13T01:00:00Z".to_owned(),
            })
            .expect("open recovered media session");
        assert_eq!(
            session
                .items
                .iter()
                .map(|item| item.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec!["mp3/sa02_01.mp3", "mp3/sa02_02.mp3"]
        );
    }

    #[test]
    fn an_installed_image_set_reads_every_folder_it_unpacked() {
        let installation = installation_fixture();
        let installation_id = installation.id.clone();
        let prepared = PreparedPackageInstallation {
            installation_id: installation_id.clone(),
            destination_root: "/synthetic/prepared/RJ00000105".to_owned(),
            content_root: Some(RelativePath::parse("Work/main").expect("content root")),
            preferred_action: Some(PackageLaunchCandidate {
                action: LaunchActionKind::ReadImages,
                relative_path: RelativePath::parse("Work/main/cg_01.png").expect("first image"),
                supported_platforms: vec![InstallationPlatform::Linux],
                confidence: InferenceConfidence::High,
                reason_codes: vec!["dominant_image_set".to_owned()],
                expected_sha256: None,
            }),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: Vec::new(),
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 5,
            installed_bytes: 5,
            prepared_at: "2026-10-28T00:00:00Z".to_owned(),
            version: None,
            inner_unpack: None,
        };
        let inventory_item = |path: &str, media_type| MediaInventoryItem {
            relative_path: RelativePath::parse(path).expect("inventory path"),
            media_type,
            size_bytes: Some(1),
        };
        let service = MediaService::new(
            Arc::new(MemoryInstallationStore { installation }),
            Arc::new(FixedPreparationStore { prepared }),
            Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: None,
            }),
            Arc::new(FixedInventory {
                items: vec![
                    inventory_item("Work/main/cg_01.png", MediaType::Image),
                    inventory_item("Work/main/cg_02.png", MediaType::Image),
                    inventory_item("Work/no-text/cg_01.png", MediaType::Image),
                    inventory_item("Work/bonus/omake.jpg", MediaType::Image),
                    inventory_item("Work/manual.pdf", MediaType::Pdf),
                ],
            }),
            Arc::new(UnusedWaveforms),
        );

        let session = service
            .open(OpenMediaSessionRequest {
                installation_id,
                session_id: MediaSessionId("media-prepared-images".to_owned()),
                opened_at: "2026-10-28T01:00:00Z".to_owned(),
            })
            .expect("open image session");

        assert_eq!(
            session
                .items
                .iter()
                .map(|item| item.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "Work/bonus/omake.jpg",
                "Work/main/cg_01.png",
                "Work/main/cg_02.png",
                "Work/no-text/cg_01.png",
            ]
        );
    }

    struct SavingPreparationStore {
        prepared: Mutex<PreparedPackageInstallation>,
        saves: AtomicUsize,
    }

    impl SavingPreparationStore {
        fn new(prepared: PreparedPackageInstallation) -> Self {
            Self {
                prepared: Mutex::new(prepared),
                saves: AtomicUsize::new(0),
            }
        }

        fn stored(&self) -> PreparedPackageInstallation {
            self.prepared.lock().expect("prepared").clone()
        }
    }

    impl PackagePreparationStore for SavingPreparationStore {
        fn read_prepared_package(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<PreparedPackageInstallation>, PackagePreparationError> {
            let prepared = self.stored();
            Ok((prepared.installation_id == *installation_id).then_some(prepared))
        }

        fn save_prepared_package(
            &self,
            prepared: &PreparedPackageInstallation,
        ) -> Result<(), PackagePreparationError> {
            self.saves.fetch_add(1, AtomicOrdering::SeqCst);
            *self.prepared.lock().expect("prepared") = prepared.clone();
            Ok(())
        }
    }

    struct CountingInventory {
        items: Vec<MediaInventoryItem>,
        reads: AtomicUsize,
    }

    impl MediaInventoryReader for CountingInventory {
        fn read_inventory(&self, _root_path: &str) -> Result<Vec<MediaInventoryItem>, MediaError> {
            self.reads.fetch_add(1, AtomicOrdering::SeqCst);
            Ok(self.items.clone())
        }
    }

    fn manual_pdf_package(reason_codes: &[&str]) -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: installation_fixture().id,
            destination_root: "/synthetic/prepared/RJ00000105".to_owned(),
            content_root: Some(RelativePath::parse("Work").expect("content root")),
            preferred_action: Some(PackageLaunchCandidate {
                action: LaunchActionKind::OpenDocument,
                relative_path: RelativePath::parse("Work/manual.pdf").expect("manual"),
                supported_platforms: vec![InstallationPlatform::Linux],
                confidence: InferenceConfidence::High,
                reason_codes: reason_codes
                    .iter()
                    .map(|reason| (*reason).to_owned())
                    .collect(),
                expected_sha256: None,
            }),
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: Vec::new(),
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 13,
            installed_bytes: 1,
            prepared_at: "2026-10-01T00:00:00Z".to_owned(),
            version: None,
            inner_unpack: None,
        }
    }

    fn sized_item(path: &str, media_type: MediaType, size_bytes: u64) -> MediaInventoryItem {
        MediaInventoryItem {
            relative_path: RelativePath::parse(path).expect("inventory path"),
            media_type,
            size_bytes: Some(size_bytes),
        }
    }

    fn recheck_service(
        preparations: Arc<SavingPreparationStore>,
        inventory: Arc<CountingInventory>,
    ) -> MediaService {
        MediaService::new(
            Arc::new(MemoryInstallationStore {
                installation: installation_fixture(),
            }),
            preparations,
            Arc::new(MemorySessionStore {
                reads: AtomicUsize::new(0),
                source: Mutex::default(),
                queue: Mutex::default(),
                ended: Mutex::default(),
                places: Mutex::default(),
                list: Mutex::default(),
                session: Mutex::new(None),
                resume: None,
            }),
            inventory,
            Arc::new(UnusedWaveforms),
        )
    }

    #[test]
    fn a_cg_set_that_opened_its_manual_switches_to_its_images_once() {
        let mut items = (1..=12)
            .map(|index| {
                sized_item(
                    &format!("Work/main/cg_{index:02}.png"),
                    MediaType::Image,
                    2_000_000,
                )
            })
            .collect::<Vec<_>>();
        items.push(sized_item("Work/manual.pdf", MediaType::Pdf, 900_000));
        let preparations = Arc::new(SavingPreparationStore::new(manual_pdf_package(&[
            "single_pdf",
        ])));
        let inventory = Arc::new(CountingInventory {
            items,
            reads: AtomicUsize::new(0),
        });
        let service = recheck_service(preparations.clone(), inventory.clone());
        let installation_id = installation_fixture().id;

        let projected = service
            .read_prepared_package(&installation_id)
            .expect("read prepared package")
            .expect("prepared package");

        let action = projected.preferred_action.expect("rechecked action");
        assert_eq!(action.action, LaunchActionKind::ReadImages);
        assert_eq!(action.relative_path.as_str(), "Work/main/cg_01.png");
        assert!(
            action
                .reason_codes
                .iter()
                .any(|reason| reason == "images_rule_checked")
        );
        assert_eq!(preparations.stored().preferred_action, Some(action));
        assert_eq!(preparations.saves.load(AtomicOrdering::SeqCst), 1);

        service
            .read_prepared_packages(&[installation_id])
            .expect("read again");
        assert_eq!(inventory.reads.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(preparations.saves.load(AtomicOrdering::SeqCst), 1);
    }

    #[test]
    fn a_comic_that_ships_its_pages_twice_stays_a_pdf_and_is_not_rechecked_again() {
        let mut items = (1..=26)
            .map(|index| sized_item(&format!("Work/{index:02}.png"), MediaType::Image, 3_347_372))
            .collect::<Vec<_>>();
        items.push(sized_item("Work/manual.pdf", MediaType::Pdf, 73_636_176));
        let preparations = Arc::new(SavingPreparationStore::new(manual_pdf_package(&[
            "single_pdf",
        ])));
        let inventory = Arc::new(CountingInventory {
            items,
            reads: AtomicUsize::new(0),
        });
        let service = recheck_service(preparations.clone(), inventory.clone());
        let installation_id = installation_fixture().id;

        let projected = service
            .read_prepared_package(&installation_id)
            .expect("read prepared package")
            .expect("prepared package");
        service
            .read_prepared_package(&installation_id)
            .expect("read again");

        let action = projected.preferred_action.expect("kept action");
        assert_eq!(action.action, LaunchActionKind::OpenDocument);
        assert_eq!(
            action.reason_codes,
            vec!["single_pdf", "images_rule_checked"]
        );
        assert_eq!(inventory.reads.load(AtomicOrdering::SeqCst), 1);
        assert_eq!(preparations.saves.load(AtomicOrdering::SeqCst), 1);
    }

    #[test]
    fn a_pdf_already_weighed_against_its_images_is_not_read_again() {
        let preparations = Arc::new(SavingPreparationStore::new(manual_pdf_package(&[
            "single_pdf",
            "images_rule_checked",
        ])));
        let inventory = Arc::new(CountingInventory {
            items: Vec::new(),
            reads: AtomicUsize::new(0),
        });
        let service = recheck_service(preparations.clone(), inventory.clone());

        let projected = service
            .read_prepared_package(&installation_fixture().id)
            .expect("read prepared package")
            .expect("prepared package");

        assert_eq!(
            projected.preferred_action.map(|action| action.action),
            Some(LaunchActionKind::OpenDocument)
        );
        assert_eq!(inventory.reads.load(AtomicOrdering::SeqCst), 0);
        assert_eq!(preparations.saves.load(AtomicOrdering::SeqCst), 0);
    }

    #[test]
    fn orders_disc_tracks_naturally_and_places_bonus_content_last() {
        let installation = installation_fixture();
        let items = vec![
            MediaInventoryItem {
                relative_path: RelativePath::parse("bonus/01.flac").expect("bonus"),
                media_type: MediaType::Audio,
                size_bytes: None,
            },
            MediaInventoryItem {
                relative_path: RelativePath::parse("disc2/track10.flac").expect("track 10"),
                media_type: MediaType::Audio,
                size_bytes: None,
            },
            MediaInventoryItem {
                relative_path: RelativePath::parse("disc2/track2.flac").expect("track 2"),
                media_type: MediaType::Audio,
                size_bytes: None,
            },
            MediaInventoryItem {
                relative_path: RelativePath::parse("disc1/track03.flac").expect("disc 1"),
                media_type: MediaType::Audio,
                size_bytes: None,
            },
        ];

        let tracks = audio_tracks(
            &installation,
            listed_audio(items, &AudioSource::Automatic),
            &BTreeMap::new(),
            false,
        )
        .expect("ordered tracks");

        assert_eq!(
            tracks
                .iter()
                .map(|track| track.relative_path.as_str())
                .collect::<Vec<_>>(),
            vec![
                "disc1/track03.flac",
                "disc2/track2.flac",
                "disc2/track10.flac",
                "bonus/01.flac"
            ]
        );
        assert!(tracks.last().is_some_and(|track| track.bonus));
    }

    #[test]
    fn personalized_voice_queue_interleaves_works_without_losing_track_order() {
        let candidate = |installation: &str, work: &str, paths: &[&str]| VoiceQueueCandidate {
            installation_id: InstallationId(installation.to_owned()),
            work_code: Some(work.to_owned()),
            listened_rank: Some(0),
            favorite: false,
            items: paths
                .iter()
                .enumerate()
                .map(|(ordinal, path)| MediaSessionItem {
                    ordinal: u32::try_from(ordinal).expect("ordinal"),
                    installation_id: InstallationId(installation.to_owned()),
                    work_code: Some(work.to_owned()),
                    relative_path: RelativePath::parse(*path).expect("track path"),
                    media_type: MediaType::Audio,
                    size_bytes: None,
                    disc_number: Some(1),
                    track_number: Some(u32::try_from(ordinal + 1).expect("track")),
                    bonus: false,
                })
                .collect(),
        };

        let queue = interleave_voice_queue(vec![
            candidate("installation-a", "RJA", &["01.flac", "02.flac"]),
            candidate("installation-b", "RJB", &["01.mp3", "02.mp3"]),
        ])
        .expect("voice queue");

        assert_eq!(
            queue
                .iter()
                .map(|item| item.installation_id.0.as_str())
                .collect::<Vec<_>>(),
            vec![
                "installation-a",
                "installation-b",
                "installation-a",
                "installation-b"
            ]
        );
        assert_eq!(
            queue.iter().map(|item| item.ordinal).collect::<Vec<_>>(),
            vec![0, 1, 2, 3]
        );
    }

    #[test]
    fn rejects_progress_when_completed_flag_and_session_status_disagree() {
        let installation = installation_fixture();
        let service = service_with_resume(None);
        let session = service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id,
                session_id: MediaSessionId("media-progress".to_owned()),
                opened_at: "2026-08-09T12:00:00Z".to_owned(),
            })
            .expect("open media session");

        let error = service
            .update_progress(UpdateMediaProgressRequest {
                session_id: session.id,
                item_ordinal: 0,
                position_ms: 120_000,
                duration_ms: Some(120_000),
                completed: false,
                status: MediaSessionStatus::Completed,
                updated_at: "2026-08-09T12:02:00Z".to_owned(),
            })
            .expect_err("inconsistent progress must fail");

        assert!(matches!(error, MediaError::InvalidProgressState));
    }

    #[test]
    fn a_finished_reading_keeps_saving_its_place_while_it_stays_completed() {
        let installation = installation_fixture();
        let service = service_with_resume(None);
        let session = service
            .open(OpenMediaSessionRequest {
                installation_id: installation.id,
                session_id: MediaSessionId("media-finished".to_owned()),
                opened_at: "2026-08-09T12:00:00Z".to_owned(),
            })
            .expect("open media session");
        let progress = |position_ms, status| UpdateMediaProgressRequest {
            session_id: session.id.clone(),
            item_ordinal: 0,
            position_ms,
            duration_ms: Some(26),
            completed: status == MediaSessionStatus::Completed,
            status,
            updated_at: "2026-08-09T12:02:00Z".to_owned(),
        };

        let finished = service
            .update_progress(progress(26, MediaSessionStatus::Completed))
            .expect("finish at the last page");
        assert_eq!(finished.status, MediaSessionStatus::Completed);

        let turned_back = service
            .update_progress(progress(3, MediaSessionStatus::Completed))
            .expect("turning back after finishing");
        assert_eq!(turned_back.progress.position_ms, 3);
        assert!(turned_back.progress.completed);

        let reopened = service.update_progress(progress(4, MediaSessionStatus::Active));
        assert!(matches!(reopened, Err(MediaError::SessionClosed)));
    }
}

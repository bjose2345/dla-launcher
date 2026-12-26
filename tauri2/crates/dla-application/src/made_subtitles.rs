//! Subtitles made on the player's PC (ADR 0112): the player's speech server
//! hears each track of a voice work, the subtitle rules clean what it
//! heard, and the player's translator, when one is set, adds the English.
//! One work at a time and one track at a time, starting with the track that
//! plays; paused, cancelled and resumed per track, and after a restart it
//! goes on as game translation does.

use std::{
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, RwLock},
    time::{Duration, Instant},
};

use dla_domain::{
    installation::{InstallationId, RelativePath},
    media::MediaSessionId,
    translation::{TextKind, TextMarkup},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::{
    media::{MediaError, SubtitleCue},
    subtitle_rules::{
        self, CleanCounts, SpeechActivity, TimedText, shift_runs, shifted_cues, wrap_english,
    },
    subtitle_words::{self, SubtitleWord, SubtitleWordStore},
    translation::{
        DIALOGUE_BATCH, Glossary, SourceText, TranslationError, TranslationService, Urgency,
        has_japanese,
    },
};

/// What the player's translator is told about subtitles when the work has
/// no note of its own: the published packs' note without a word list.
pub const SUBTITLE_NOTE: &str = "These lines are not from a game. They are the subtitles of a \
Japanese voice work: one person speaks to the listener the whole time, in short pieces of one \
monologue. Add no name or form of address that the line itself does not have, such as \
\"my lord\", \"master\" or \"sir\".";
const MARKUP: TextMarkup = TextMarkup::RpgMaker;
const BUSY_CHECK: Duration = Duration::from_secs(10);
const LONGEST_BUSY: Duration = Duration::from_secs(30 * 60);
const RECORD_FORMAT: u32 = 1;

/// The player's speech server.
pub trait SpeechToText: Send + Sync {
    /// The server and its model, as a made track's record keeps them.
    fn name(&self) -> String;

    /// Whether the server says it is working on another request; `false`
    /// when it does not say.
    fn busy(&self) -> bool {
        false
    }

    /// What the server hears in the audio file, as timed text. `hint` names
    /// words it may hear (ADR 0119); a server that refuses the request
    /// because of it is asked again without.
    fn transcribe(&self, audio: &Path, hint: Option<&str>) -> Result<Heard, SpeechError>;
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Heard {
    pub cues: Vec<TimedText>,
    /// The server answered only once the hint was left out.
    pub hint_refused: bool,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum SpeechError {
    #[error("the speech server could not be reached: {0}")]
    Unreachable(String),
    #[error("the speech server refused the request: {0}")]
    Refused(String),
    #[error("the speech server's answer could not be read: {0}")]
    UnreadableReply(String),
    #[error("the audio file could not be read: {0}")]
    Audio(String),
}

/// Where words start in a Japanese line, so a cue breaks between words.
pub trait WordStarts: Send + Sync {
    /// Character offsets past the first character.
    fn word_starts(&self, line: &str) -> Vec<usize>;
}

/// The files of one track's recording that the job works from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrackFiles {
    /// The smallest copy, sent to the speech server.
    pub upload: PathBuf,
    /// The copy of the best quality, in which speech is measured.
    pub measure: PathBuf,
    /// The candidates as long as the track, besides the track itself.
    pub copies: Vec<RelativePath>,
}

/// The audio files of a track, read on the player's PC.
pub trait TrackAudio: Send + Sync {
    /// Of a track and the files that may be copies of its recording, the
    /// copies as long as it: the smallest to send and the best to measure.
    fn files(
        &self,
        root_path: &str,
        track: &RelativePath,
        candidates: &[RelativePath],
    ) -> Option<TrackFiles>;

    /// Where the file speaks, by the published packs' measure; none when it
    /// cannot be decoded.
    fn activity(&self, audio: &Path) -> Option<SpeechActivity>;
}

/// A voice work's tracks as the job reads them.
pub trait VoiceTracks: Send + Sync {
    /// The `asked` tracks still in the installation, in their order, each
    /// with the audio files that may be copies of its recording. The
    /// launcher's own pick when none was asked for or none is left.
    fn voice_tracks(
        &self,
        installation_id: &InstallationId,
        asked: &[RelativePath],
    ) -> Result<VoiceWorkTracks, MediaError>;

    /// The track of an open audio session.
    fn session_track(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
    ) -> Result<SessionTrack, MediaError>;
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoiceWorkTracks {
    pub root_path: String,
    pub work_code: Option<String>,
    pub tracks: Vec<VoiceTrack>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct VoiceTrack {
    pub relative_path: RelativePath,
    /// The track and the other files of the same name in other formats or
    /// folders.
    pub candidates: Vec<RelativePath>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTrack {
    pub installation_id: InstallationId,
    pub root_path: String,
    pub relative_path: RelativePath,
    pub work_code: Option<String>,
    /// The tracks the player hears of this work, in play order.
    pub list: Vec<RelativePath>,
}

/// A track's made subtitles by language, and the model that heard it when
/// one was named: never the server's address.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct TrackSubtitles {
    pub languages: Vec<(String, Vec<SubtitleCue>)>,
    pub heard_with: Option<String>,
}

/// The model in a speech server's name, which is the server's address while
/// no model is set.
pub fn speech_model(name: &str) -> Option<String> {
    (!name.trim().is_empty() && !name.contains("://")).then(|| name.trim().to_owned())
}

/// Where made subtitles are kept, apart from the library and the catalog.
pub trait MadeSubtitleStore: Send + Sync {
    /// A track's key: its path, size and time of change, so a changed file
    /// is made again and the same files never are.
    fn track_key(&self, root_path: &str, relative_path: &RelativePath) -> Option<String>;
    fn record(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MadeRecord>, MadeSubtitlesError>;
    fn records(&self) -> Result<Vec<MadeRecord>, MadeSubtitlesError>;
    fn save_record(&self, record: &MadeRecord) -> Result<(), MadeSubtitlesError>;
    /// Keeps a track's Japanese: each cue on one line, and as shown.
    fn save_japanese(
        &self,
        installation_id: &InstallationId,
        key: &str,
        cues: &[TimedText],
        shown: &[TimedText],
    ) -> Result<(), MadeSubtitlesError>;
    /// A track's Japanese cues, each on one line.
    fn japanese(
        &self,
        installation_id: &InstallationId,
        key: &str,
    ) -> Result<Option<Vec<TimedText>>, MadeSubtitlesError>;
    fn save_english(
        &self,
        installation_id: &InstallationId,
        key: &str,
        shown: &[TimedText],
    ) -> Result<(), MadeSubtitlesError>;
    /// The made subtitles of a track; none without a record.
    fn subtitles(
        &self,
        installation_id: &InstallationId,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> TrackSubtitles;
    fn remove(&self, installation_id: &InstallationId) -> Result<(), MadeSubtitlesError>;
}

/// What was asked and made for one installation: `made.json`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MadeRecord {
    pub format: u32,
    pub installation_id: InstallationId,
    pub wanted: Wanted,
    /// The key of the track to make first: the one playing when asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first_track: Option<String>,
    pub asked_at: String,
    /// The tracks of the work when last listed.
    #[serde(default)]
    pub total: u32,
    /// The tracks asked for; none for the launcher's own pick (ADR 0116).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub asked: Vec<RelativePath>,
    #[serde(default)]
    pub tracks: BTreeMap<String, MadeTrack>,
    /// The keys of made tracks whose English is to be made again; the English
    /// they have shows until then.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub translate_again: Vec<String>,
    /// While only English is made again (ADR 0119): what the work goes back
    /// to after it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after_english: Option<Wanted>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Wanted {
    Making,
    Paused,
    Done,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MadeTrack {
    #[serde(default)]
    pub japanese: bool,
    #[serde(default)]
    pub english: bool,
    #[serde(default)]
    pub cues: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heard_with: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translated_with: Option<String>,
    /// The other files of the track's recording (other formats or folders),
    /// whose playing shows these subtitles too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub copies: Vec<String>,
}

#[derive(Debug, Error)]
pub enum MadeSubtitlesError {
    #[error(transparent)]
    Media(#[from] MediaError),
    #[error(transparent)]
    Translation(#[from] TranslationError),
    #[error(transparent)]
    Speech(#[from] SpeechError),
    #[error("no speech server is set")]
    NoSpeechServer,
    #[error("the made subtitles could not be kept: {0}")]
    Files(String),
}

impl MadeSubtitlesError {
    pub fn files(error: impl std::fmt::Display) -> Self {
        Self::Files(error.to_string())
    }

    pub fn problem(&self) -> MakingProblem {
        match self {
            Self::Speech(SpeechError::UnreadableReply(_)) => MakingProblem::SpeechReply,
            Self::Speech(SpeechError::Audio(_)) => MakingProblem::Files,
            Self::Speech(_) => MakingProblem::SpeechUnreachable,
            Self::NoSpeechServer => MakingProblem::NoSpeechServer,
            Self::Translation(TranslationError::Translator(_) | TranslationError::NoTranslator) => {
                MakingProblem::Translator
            }
            Self::Files(_) | Self::Media(_) => MakingProblem::Files,
            Self::Translation(_) => MakingProblem::Other,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MakingState {
    Making,
    /// In line behind another work, or the speech server is busy.
    Waiting,
    Paused,
    Ready,
    Failed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MakingStep {
    Listening,
    Translating,
}

/// Why making stopped, for the Text tab to say in the player's language.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MakingProblem {
    NoSpeechServer,
    SpeechUnreachable,
    SpeechReply,
    Translator,
    Files,
    Other,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MadeSubtitlesView {
    pub installation_id: InstallationId,
    pub speech_ready: bool,
    /// The model the speech server is asked for, when the setting names one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speech_model: Option<String>,
    pub translator_ready: bool,
    /// None until the player asks for subtitles of the work.
    pub state: Option<MakingState>,
    /// Paused while a track is still with the speech server or the
    /// translator: making stops once that request is answered.
    pub pausing: bool,
    /// Waiting for the speech server: it is busy with another request, or
    /// still answering one that was cancelled.
    pub speech_busy: bool,
    pub step: Option<MakingStep>,
    /// Only the English is made again, from the Japanese made before.
    pub translating_again: bool,
    /// The track being made, by its place in the work's list, and the
    /// work's tracks.
    pub track: u32,
    pub tracks: u32,
    /// Tracks with everything made that can be made now.
    pub done: u32,
    /// Some made tracks have no English: no translator was set.
    pub japanese_only: bool,
    pub problem: Option<MakingProblem>,
    pub error: Option<String>,
}

/// Why making stopped before the work was made.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopReason {
    Paused,
    Cancelled,
    Closing,
}

/// What the job did, for the launcher's log: numbers only, never the
/// work's text or a path.
#[derive(Clone, Debug, PartialEq)]
pub enum MakingEvent {
    /// A track came back from the speech server; `cues` is what was kept,
    /// none when the answer was not kept (cancelled, or Make again).
    Heard {
        installation_id: InstallationId,
        track: u32,
        seconds: f64,
        answered: u32,
        cues: Option<u32>,
    },
    Translated {
        installation_id: InstallationId,
        track: u32,
        seconds: f64,
        lines: u32,
    },
    Finished {
        installation_id: InstallationId,
        tracks: u32,
        japanese_only: bool,
    },
    Stopped {
        installation_id: InstallationId,
        reason: StopReason,
    },
    Failed {
        installation_id: InstallationId,
        problem: MakingProblem,
        error: String,
    },
}

/// The launcher around the job.
pub trait MakingHost: Send + Sync {
    fn changed(&self, view: &MadeSubtitlesView);
    fn note(&self, event: &MakingEvent);
}

#[derive(Clone, Debug, Default)]
struct Live {
    state: Option<MakingState>,
    busy: bool,
    step: Option<MakingStep>,
    track: u32,
    problem: Option<MakingProblem>,
    error: Option<String>,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<InstallationId>,
    current: Option<InstallationId>,
    // The current work stops at its next step. Resume and Make take the stop
    // back while the request in progress is still out.
    stop_current: bool,
    // The current work was cancelled while its request is out: the works
    // behind it wait for the speech server to answer that one first.
    cancelled_current: bool,
    // Making the current work's English again was cancelled while a request
    // was out: a second Cancel is meant for that too, not for its subtitles.
    english_cancelled: bool,
    // A track of the current work is with the speech server.
    hearing: bool,
    // Make again came while a track was with the speech server: that answer
    // is older than the request and the track is heard again.
    stale_hearing: bool,
    shut_down: bool,
    live: HashMap<InstallationId, Live>,
}

impl Queue {
    fn going_on(&self, installation_id: &InstallationId) -> bool {
        !self.shut_down && !self.stop_current && self.current.as_ref() == Some(installation_id)
    }
}

/// A track of the work as the job lists it.
struct ListedTrack {
    /// Its place in the work's list, counted from one.
    number: u32,
    key: String,
    track: VoiceTrack,
}

struct ListedWork {
    /// The work's key in the player's translation cache.
    work: String,
    root_path: String,
    tracks: Vec<ListedTrack>,
}

pub struct MadeSubtitlesService {
    tracks: Arc<dyn VoiceTracks>,
    translations: Arc<TranslationService>,
    store: Arc<dyn MadeSubtitleStore>,
    audio: Arc<dyn TrackAudio>,
    words: Option<Arc<dyn WordStarts>>,
    word_lists: Option<Arc<dyn SubtitleWordStore>>,
    speech: RwLock<Option<Arc<dyn SpeechToText>>>,
    queue: Mutex<Queue>,
    wake: Condvar,
}

impl MadeSubtitlesService {
    pub fn new(
        tracks: Arc<dyn VoiceTracks>,
        translations: Arc<TranslationService>,
        store: Arc<dyn MadeSubtitleStore>,
        audio: Arc<dyn TrackAudio>,
    ) -> Self {
        Self {
            tracks,
            translations,
            store,
            audio,
            words: None,
            word_lists: None,
            speech: RwLock::new(None),
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
        }
    }

    pub fn with_word_starts(mut self, words: Arc<dyn WordStarts>) -> Self {
        self.words = Some(words);
        self
    }

    pub fn with_word_lists(mut self, word_lists: Arc<dyn SubtitleWordStore>) -> Self {
        self.word_lists = Some(word_lists);
        self
    }

    /// The player's word list of the work (ADR 0119).
    pub fn words(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleWord>, MadeSubtitlesError> {
        match &self.word_lists {
            Some(lists) => Ok(lists.read_subtitle_words(installation_id)?),
            None => Ok(Vec::new()),
        }
    }

    /// Keeps the work's word list and answers it as kept. Subtitles made
    /// before stay until they are translated or made again.
    pub fn save_words(
        &self,
        installation_id: &InstallationId,
        words: &[SubtitleWord],
    ) -> Result<Vec<SubtitleWord>, MadeSubtitlesError> {
        let words = subtitle_words::tidy(words);
        if let Some(lists) = &self.word_lists {
            lists.save_subtitle_words(installation_id, &words)?;
        }
        Ok(words)
    }

    pub fn set_speech(&self, speech: Option<Arc<dyn SpeechToText>>) {
        *self.speech.write().unwrap_or_else(PoisonError::into_inner) = speech;
        self.wake.notify_all();
    }

    pub fn has_speech(&self) -> bool {
        self.speech().is_some()
    }

    /// Where the work's made subtitles stand.
    pub fn read(
        &self,
        installation_id: &InstallationId,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        let record = self.store.record(installation_id)?;
        let translator = self.translations.has_translator();
        let (live, queued, current, stopping, behind_cancelled) = {
            let queue = self.lock_queue();
            let queued = queue.waiting.contains(installation_id);
            (
                queue.live.get(installation_id).cloned().unwrap_or_default(),
                queued,
                queue.current.as_ref() == Some(installation_id),
                queue.stop_current,
                queued && queue.cancelled_current,
            )
        };
        let mut view = MadeSubtitlesView {
            installation_id: installation_id.clone(),
            speech_ready: self.has_speech(),
            speech_model: self
                .speech()
                .and_then(|speech| speech_model(&speech.name())),
            translator_ready: translator,
            state: None,
            pausing: false,
            speech_busy: false,
            step: None,
            translating_again: false,
            track: 0,
            tracks: 0,
            done: 0,
            japanese_only: false,
            problem: None,
            error: None,
        };
        let Some(record) = record else {
            return Ok(view);
        };
        view.tracks = record.total;
        view.translating_again = record.after_english.is_some();
        view.done = record
            .tracks
            .iter()
            .filter(|(key, track)| {
                track.japanese
                    && (track.english || !translator)
                    && !record.translate_again.contains(key)
            })
            .count() as u32;
        view.japanese_only = record
            .tracks
            .values()
            .any(|track| track.japanese && !track.english);
        view.state = Some(match record.wanted {
            Wanted::Paused if current => MakingState::Making,
            Wanted::Paused => MakingState::Paused,
            _ if current => live.state.unwrap_or(MakingState::Making),
            _ if queued => MakingState::Waiting,
            _ if live.state == Some(MakingState::Failed) => MakingState::Failed,
            Wanted::Done => MakingState::Ready,
            Wanted::Making => MakingState::Waiting,
        });
        view.pausing = current && (record.wanted == Wanted::Paused || stopping);
        view.speech_busy = (current && live.busy) || behind_cancelled;
        if current {
            view.step = live.step;
            view.track = live.track;
        }
        if view.state == Some(MakingState::Failed) {
            view.problem = live.problem;
            view.error = live.error;
        }
        Ok(view)
    }

    /// Makes the subtitles of the tracks an open audio session plays of the
    /// work of one of them, that track first, and goes on with those asked
    /// for before. `again` makes every track the session plays again, for a
    /// changed translator or a poor result; each track's old subtitles show
    /// until its new ones replace them.
    pub fn make(
        &self,
        session_id: &MediaSessionId,
        ordinal: u32,
        again: bool,
        now: &str,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        let track = self.tracks.session_track(session_id, ordinal)?;
        let installation_id = track.installation_id.clone();
        let picked = self.tracks.voice_tracks(&installation_id, &[])?.tracks;
        let automatic = picked
            .iter()
            .map(|track| track.relative_path.clone())
            .collect::<Vec<_>>();
        let mut known = picked;
        if let Some(record) = self.store.record(&installation_id)?
            && !record.asked.is_empty()
        {
            known.extend(
                self.tracks
                    .voice_tracks(&installation_id, &record.asked)?
                    .tracks,
            );
        }
        let first = self.known_as(&track.root_path, &track.relative_path, &known);
        let mut playing = Vec::new();
        for path in &track.list {
            let path = self.known_as(&track.root_path, path, &known);
            if !playing.contains(&path) {
                playing.push(path);
            }
        }
        if !playing.contains(&first) {
            playing.insert(0, first.clone());
        }
        let first = self.store.track_key(&track.root_path, &first);
        {
            let mut queue = self.lock_queue();
            let current = queue.current.as_ref() == Some(&installation_id);
            let record = self.store.record(&installation_id)?;
            let earlier = match &record {
                None => Vec::new(),
                Some(record) if record.asked.is_empty() => automatic.clone(),
                Some(record) => record.asked.clone(),
            }
            .into_iter()
            .filter(|path| !playing.contains(path))
            .collect::<Vec<_>>();
            let mut record = record.unwrap_or(MadeRecord {
                format: RECORD_FORMAT,
                installation_id: installation_id.clone(),
                wanted: Wanted::Making,
                first_track: None,
                asked_at: now.to_owned(),
                total: 0,
                asked: Vec::new(),
                tracks: BTreeMap::new(),
                translate_again: Vec::new(),
                after_english: None,
            });
            record.after_english = None;
            if again {
                let aside = earlier
                    .iter()
                    .filter_map(|path| self.store.track_key(&track.root_path, path))
                    .collect::<HashSet<_>>();
                let work = work_of(&installation_id, track.work_code.as_deref());
                let mut heard = Vec::new();
                for (key, made) in &mut record.tracks {
                    if aside.contains(key) {
                        continue;
                    }
                    if let Some(cues) = self.store.japanese(&installation_id, key)? {
                        heard.extend(cues.into_iter().map(|cue| cue.text));
                    }
                    made.japanese = false;
                    made.english = false;
                }
                self.translations.mark_stale(&work, &heard)?;
                record.asked_at = now.to_owned();
                queue.stale_hearing |= current && queue.hearing;
            }
            record.wanted = Wanted::Making;
            record.first_track = first;
            let asked = [playing, earlier].concat();
            record.total = asked.len() as u32;
            record.asked = if asked.len() == automatic.len()
                && asked.iter().all(|path| automatic.contains(path))
            {
                Vec::new()
            } else {
                asked
            };
            self.store.save_record(&record)?;
            if current {
                queue.stop_current = false;
                queue.cancelled_current = false;
                queue.english_cancelled = false;
            } else {
                queue.live.remove(&installation_id);
                if !queue.waiting.contains(&installation_id) {
                    queue.waiting.push_back(installation_id.clone());
                }
            }
            self.wake.notify_all();
        }
        self.read(&installation_id)
    }

    /// Makes the English of the work's made tracks again, with the word list
    /// as it is now, from the Japanese made before: nothing is heard and no
    /// Japanese or time changes. The work then goes back to where it stood.
    /// Without a translator, or while the work is being made, nothing starts.
    pub fn translate_again(
        &self,
        installation_id: &InstallationId,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        if let Some(record) = self.store.record(installation_id)?
            && self.translations.has_translator()
        {
            let voice = self.tracks.voice_tracks(installation_id, &record.asked)?;
            let listed = voice
                .tracks
                .iter()
                .filter_map(|track| self.store.track_key(&voice.root_path, &track.relative_path))
                .collect::<Vec<_>>();
            let work = work_of(installation_id, voice.work_code.as_deref());
            let mut queue = self.lock_queue();
            let making = queue.current.as_ref() == Some(installation_id)
                || queue.waiting.contains(installation_id);
            if let Some(mut record) = self.store.record(installation_id)?
                && !making
            {
                let made = listed
                    .into_iter()
                    .filter(|key| record.tracks.get(key).is_some_and(|made| made.japanese))
                    .collect::<Vec<_>>();
                if !made.is_empty() {
                    let mut heard = Vec::new();
                    for key in &made {
                        if let Some(cues) = self.store.japanese(installation_id, key)? {
                            heard.extend(cues.into_iter().map(|cue| cue.text));
                        }
                    }
                    self.translations.mark_stale(&work, &heard)?;
                    record.translate_again = made;
                    record.after_english = Some(match record.after_english {
                        Some(after) => after,
                        None if record.wanted == Wanted::Done => Wanted::Done,
                        None => Wanted::Paused,
                    });
                    record.wanted = Wanted::Making;
                    self.store.save_record(&record)?;
                    queue.live.remove(installation_id);
                    queue.waiting.push_back(installation_id.clone());
                    self.wake.notify_all();
                }
            }
        }
        self.read(installation_id)
    }

    /// Stops once the track in progress is answered, until the player
    /// resumes.
    pub fn pause(
        &self,
        installation_id: &InstallationId,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        {
            let mut queue = self.lock_queue();
            let current = queue.current.as_ref() == Some(installation_id);
            let queued = queue.waiting.contains(installation_id);
            if let Some(mut record) = self.store.record(installation_id)?
                && (record.wanted == Wanted::Making
                    || (record.wanted == Wanted::Done && (current || queued)))
            {
                record.wanted = Wanted::Paused;
                self.store.save_record(&record)?;
            }
            queue.waiting.retain(|waiting| waiting != installation_id);
            if current {
                queue.stop_current = true;
            }
            self.wake.notify_all();
        }
        self.read(installation_id)
    }

    /// Goes on after a pause, also before the paused track is answered, or
    /// tries again after a failure.
    pub fn resume(
        &self,
        installation_id: &InstallationId,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        {
            let mut queue = self.lock_queue();
            if let Some(mut record) = self.store.record(installation_id)? {
                if record.wanted == Wanted::Paused {
                    record.wanted = Wanted::Making;
                    self.store.save_record(&record)?;
                }
                if queue.current.as_ref() == Some(installation_id) {
                    queue.stop_current = false;
                    queue.english_cancelled = false;
                } else {
                    queue.live.remove(installation_id);
                    if !queue.waiting.contains(installation_id) {
                        queue.waiting.push_back(installation_id.clone());
                    }
                }
                self.wake.notify_all();
            }
        }
        self.read(installation_id)
    }

    /// Stops and forgets the work's made subtitles, as if never asked for;
    /// while only their English is made again, stops that and keeps them.
    /// A track still with the speech server is not kept, unless the player
    /// asks again before it is answered.
    pub fn cancel(
        &self,
        installation_id: &InstallationId,
    ) -> Result<MadeSubtitlesView, MadeSubtitlesError> {
        {
            let mut queue = self.lock_queue();
            let current = queue.current.as_ref() == Some(installation_id);
            let record = self.store.record(installation_id)?;
            queue.waiting.retain(|waiting| waiting != installation_id);
            if current {
                queue.stop_current = true;
            } else {
                queue.live.remove(installation_id);
            }
            match record {
                Some(mut record) if record.after_english.is_some() => {
                    record.wanted = record.after_english.take().unwrap_or(Wanted::Done);
                    record.translate_again.clear();
                    self.store.save_record(&record)?;
                    queue.english_cancelled = current;
                }
                _ if current && queue.english_cancelled => {}
                _ => {
                    queue.cancelled_current |= current;
                    self.store.remove(installation_id)?;
                }
            }
            self.wake.notify_all();
        }
        self.read(installation_id)
    }

    /// Queues every work asked for and not paused, and, once a translator is
    /// set, the works whose subtitles have no English yet.
    pub fn request_all(&self) -> Result<(), MadeSubtitlesError> {
        let translator = self.translations.has_translator();
        let mut queue = self.lock_queue();
        for record in self.store.records()? {
            let wanted = match record.wanted {
                Wanted::Making => true,
                Wanted::Done => {
                    translator
                        && record
                            .tracks
                            .values()
                            .any(|track| track.japanese && !track.english)
                }
                Wanted::Paused => false,
            };
            let id = record.installation_id;
            if wanted && !queue.waiting.contains(&id) && queue.current.as_ref() != Some(&id) {
                queue.live.remove(&id);
                queue.waiting.push_back(id);
            }
        }
        self.wake.notify_all();
        Ok(())
    }

    /// Ends [`Self::run`] after the request in progress.
    pub fn shut_down(&self) {
        let mut queue = self.lock_queue();
        queue.shut_down = true;
        queue.stop_current = true;
        self.wake.notify_all();
    }

    /// The worker: makes the queued works one at a time until
    /// [`Self::shut_down`].
    pub fn run(&self, host: &dyn MakingHost) {
        loop {
            let installation_id = {
                let mut queue = self.lock_queue();
                loop {
                    if queue.shut_down {
                        return;
                    }
                    if let Some(next) = queue.waiting.pop_front() {
                        break next;
                    }
                    queue = self
                        .wake
                        .wait(queue)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            };
            self.make_now(&installation_id, host);
        }
    }

    /// Makes what is left of one work's subtitles.
    pub fn make_now(&self, installation_id: &InstallationId, host: &dyn MakingHost) {
        {
            let mut queue = self.lock_queue();
            queue.waiting.retain(|waiting| waiting != installation_id);
            queue.current = Some(installation_id.clone());
            queue.stop_current = false;
            queue.cancelled_current = false;
            queue.english_cancelled = false;
            queue.hearing = false;
            queue.stale_hearing = false;
            queue.live.insert(
                installation_id.clone(),
                Live {
                    state: Some(MakingState::Making),
                    ..Live::default()
                },
            );
        }
        let result = self.make_work(installation_id, host);
        let event = {
            let mut queue = self.lock_queue();
            let english_cancelled = std::mem::take(&mut queue.english_cancelled);
            queue.current = None;
            queue.stop_current = false;
            queue.cancelled_current = false;
            queue.hearing = false;
            queue.stale_hearing = false;
            match result {
                Err(error) => {
                    let live = queue.live.entry(installation_id.clone()).or_default();
                    live.state = Some(MakingState::Failed);
                    live.busy = false;
                    live.step = None;
                    live.problem = Some(error.problem());
                    live.error = Some(error.to_string());
                    Some(MakingEvent::Failed {
                        installation_id: installation_id.clone(),
                        problem: error.problem(),
                        error: error.to_string(),
                    })
                }
                Ok(()) => {
                    queue.live.remove(installation_id);
                    let stopped = |reason| {
                        Some(MakingEvent::Stopped {
                            installation_id: installation_id.clone(),
                            reason,
                        })
                    };
                    match self.store.record(installation_id) {
                        Ok(None) => stopped(StopReason::Cancelled),
                        Ok(Some(record)) => match record.wanted {
                            Wanted::Paused => stopped(StopReason::Paused),
                            Wanted::Done if english_cancelled => stopped(StopReason::Cancelled),
                            Wanted::Done => Some(MakingEvent::Finished {
                                installation_id: installation_id.clone(),
                                tracks: record.total,
                                japanese_only: record
                                    .tracks
                                    .values()
                                    .any(|track| track.japanese && !track.english),
                            }),
                            Wanted::Making if queue.shut_down => stopped(StopReason::Closing),
                            // Taken back after it had stopped, before this
                            // run ended: it goes on.
                            Wanted::Making => {
                                if !queue.waiting.contains(installation_id) {
                                    queue.waiting.push_front(installation_id.clone());
                                }
                                None
                            }
                        },
                        Err(_) => None,
                    }
                }
            }
        };
        if let Some(event) = event {
            host.note(&event);
        }
        self.publish(installation_id, host);
    }

    fn make_work(
        &self,
        installation_id: &InstallationId,
        host: &dyn MakingHost,
    ) -> Result<(), MadeSubtitlesError> {
        let Some(record) = self.store.record(installation_id)? else {
            return Ok(());
        };
        if record.wanted == Wanted::Paused {
            return Ok(());
        }
        let mut hint_taken = true;
        let mut asked = record.asked;
        let mut listed = self.list_tracks(installation_id, &asked, host)?;
        loop {
            let Some(record) = self.store.record(installation_id)? else {
                return Ok(());
            };
            if record.wanted == Wanted::Paused || !self.keep_going(installation_id) {
                return Ok(());
            }
            if record.asked != asked {
                asked = record.asked;
                listed = self.list_tracks(installation_id, &asked, host)?;
                continue;
            }
            let translator = self.translations.translator_name();
            let Some(next) = next_track(&listed.tracks, &record, translator.is_some()) else {
                // More may be asked for since the record was read.
                let mut done = false;
                self.keep(installation_id, |now| {
                    if *now == record {
                        now.wanted = now.after_english.take().unwrap_or(Wanted::Done);
                        now.translate_again.clear();
                        done = true;
                    }
                })?;
                if done {
                    return Ok(());
                }
                continue;
            };
            let japanese = record
                .tracks
                .get(&next.key)
                .is_some_and(|made| made.japanese);
            let going_on = match (japanese, translator) {
                (false, _) => self.hear(
                    installation_id,
                    host,
                    &listed.root_path,
                    next,
                    &mut hint_taken,
                )?,
                (true, Some(model)) => {
                    self.translate(installation_id, host, &listed.work, next, &model)?
                }
                (true, None) => false,
            };
            if !going_on {
                return Ok(());
            }
        }
    }

    /// The tracks to make, and their number for the player.
    fn list_tracks(
        &self,
        installation_id: &InstallationId,
        asked: &[RelativePath],
        host: &dyn MakingHost,
    ) -> Result<ListedWork, MadeSubtitlesError> {
        let voice = self.tracks.voice_tracks(installation_id, asked)?;
        let tracks = voice
            .tracks
            .into_iter()
            .filter_map(|track| {
                let key = self
                    .store
                    .track_key(&voice.root_path, &track.relative_path)?;
                Some((key, track))
            })
            .enumerate()
            .map(|(at, (key, track))| ListedTrack {
                number: at as u32 + 1,
                key,
                track,
            })
            .collect::<Vec<_>>();
        self.keep(installation_id, |record| {
            record.total = tracks.len() as u32;
        })?;
        self.publish(installation_id, host);
        Ok(ListedWork {
            work: work_of(installation_id, voice.work_code.as_deref()),
            root_path: voice.root_path,
            tracks,
        })
    }

    /// The track a file is made as: a listed copy of the same recording, or
    /// the file itself. Files of the same name are copies only when they are
    /// as long: each part of a work may have a track 01.
    fn known_as(&self, root_path: &str, path: &RelativePath, known: &[VoiceTrack]) -> RelativePath {
        if known.iter().any(|track| track.relative_path == *path) {
            return path.clone();
        }
        known
            .iter()
            .filter(|track| track.candidates.contains(path))
            .find(|track| {
                self.audio
                    .files(
                        root_path,
                        &track.relative_path,
                        &[track.relative_path.clone(), path.clone()],
                    )
                    .is_some_and(|files| files.copies.contains(path))
            })
            .map_or_else(|| path.clone(), |track| track.relative_path.clone())
    }

    /// Hears a track and keeps its Japanese unless the work was cancelled or
    /// made again meanwhile; false once making is to stop. The word list goes
    /// along as a hint until the server refuses one.
    fn hear(
        &self,
        installation_id: &InstallationId,
        host: &dyn MakingHost,
        root_path: &str,
        track: &ListedTrack,
        hint_taken: &mut bool,
    ) -> Result<bool, MadeSubtitlesError> {
        if !self.step(installation_id, host, track.number, MakingStep::Listening) {
            return Ok(false);
        }
        let Some(speech) = self.free_speech_server(installation_id, host)? else {
            return Ok(false);
        };
        let files = self
            .audio
            .files(
                root_path,
                &track.track.relative_path,
                &track.track.candidates,
            )
            .ok_or_else(|| MadeSubtitlesError::files("the track's audio file is missing"))?;
        let hint = if *hint_taken {
            subtitle_words::hint(&self.words(installation_id)?)
        } else {
            None
        };
        let began = Instant::now();
        self.lock_queue().hearing = true;
        let heard = speech.transcribe(&files.upload, hint.as_deref());
        let stale = self.heard_now(installation_id);
        let heard = heard?;
        *hint_taken &= !heard.hint_refused;
        let heard = heard.cues;
        let seconds = began.elapsed().as_secs_f64();
        let answered = heard.len() as u32;
        if stale {
            host.note(&MakingEvent::Heard {
                installation_id: installation_id.clone(),
                track: track.number,
                seconds,
                answered,
                cues: None,
            });
            return Ok(true);
        }
        let activity = self.audio.activity(&files.measure);
        let mut counts = CleanCounts::default();
        let cues = subtitle_rules::clean_cues(&heard, activity.as_ref(), &mut counts);
        let shown = self.shown_japanese(&cues, &mut counts);
        let heard_with = speech.name();
        let copies = files
            .copies
            .iter()
            .map(|copy| copy.as_str().to_owned())
            .collect::<Vec<_>>();
        let kept = self.keep_track(
            installation_id,
            &track.key,
            |_| true,
            |store| store.save_japanese(installation_id, &track.key, &cues, &shown),
            |made| {
                made.japanese = true;
                made.english = false;
                made.translated_with = None;
                made.cues = cues.len() as u32;
                made.heard_with = Some(heard_with);
                made.copies = copies;
            },
        )?;
        host.note(&MakingEvent::Heard {
            installation_id: installation_id.clone(),
            track: track.number,
            seconds,
            answered,
            cues: kept.then_some(cues.len() as u32),
        });
        if kept {
            self.publish(installation_id, host);
        }
        Ok(true)
    }

    /// Adds a heard track's English; false once making is to stop.
    fn translate(
        &self,
        installation_id: &InstallationId,
        host: &dyn MakingHost,
        work: &str,
        track: &ListedTrack,
        model: &str,
    ) -> Result<bool, MadeSubtitlesError> {
        if !self.step(installation_id, host, track.number, MakingStep::Translating) {
            return Ok(false);
        }
        let cues = self
            .store
            .japanese(installation_id, &track.key)?
            .ok_or_else(|| MadeSubtitlesError::files("the track's Japanese is missing"))?;
        let guide = Glossary {
            note: Some(SUBTITLE_NOTE.to_owned()),
            terms: self
                .words(installation_id)?
                .into_iter()
                .map(|word| (word.japanese, word.english))
                .collect(),
        };
        let began = Instant::now();
        let go_on = || self.keep_going(installation_id);
        let english = match self.translate_track(work, &cues, &guide, &go_on) {
            Ok(Some(english)) => english,
            Ok(None) => return Ok(false),
            // The player took the translator away meanwhile: the track stays
            // Japanese until one is set.
            Err(MadeSubtitlesError::Translation(TranslationError::NoTranslator)) => {
                return Ok(true);
            }
            Err(error) => return Err(error),
        };
        let shown = cues
            .iter()
            .zip(english)
            .map(|(cue, english)| TimedText {
                start: cue.start,
                end: cue.end,
                text: wrap_english(english.as_deref().unwrap_or(&cue.text)).join("\n"),
            })
            .collect::<Vec<_>>();
        // Not kept when the track's Japanese went meanwhile (Cancel then
        // Make, or Make again): the track is heard again first.
        let kept = self.keep_track(
            installation_id,
            &track.key,
            |made| made.japanese,
            |store| store.save_english(installation_id, &track.key, &shown),
            |made| {
                made.english = true;
                made.translated_with = Some(model.to_owned());
            },
        )?;
        if kept {
            host.note(&MakingEvent::Translated {
                installation_id: installation_id.clone(),
                track: track.number,
                seconds: began.elapsed().as_secs_f64(),
                lines: cues.len() as u32,
            });
            self.publish(installation_id, host);
        }
        Ok(true)
    }

    /// The translate and guard stages: batches of ten new lines
    /// told the guide, then each line sent alone; where a run of
    /// lines carries a neighbour's English, the lone English replaces it.
    /// None once the player paused or cancelled.
    fn translate_track(
        &self,
        work: &str,
        cues: &[TimedText],
        guide: &Glossary,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Option<Vec<Option<String>>>, MadeSubtitlesError> {
        let sources = cues.iter().map(|cue| cue.text.clone()).collect::<Vec<_>>();
        let known_before = self.translations.known(work, &sources)?;
        let mut seen = HashSet::new();
        let new = sources
            .iter()
            .enumerate()
            .filter(|(at, text)| known_before[*at].is_none() && seen.insert(text.as_str()))
            .map(|(_, text)| SourceText {
                text: text.clone(),
                kind: TextKind::Dialogue,
            })
            .collect::<Vec<_>>();
        for batch in new.chunks(DIALOGUE_BATCH) {
            if !go_on() {
                return Ok(None);
            }
            self.translations
                .translate_guided(work, batch, MARKUP, Urgency::Background, guide)?;
        }
        let mut english = self.translations.known(work, &sources)?;

        let mut seen = HashSet::new();
        let mut alone: HashMap<&str, String> = HashMap::new();
        let mut sent = Vec::new();
        for (at, cue) in cues.iter().enumerate() {
            let first_time = seen.insert(cue.text.as_str());
            if !first_time || !has_japanese(&cue.text) || known_before[at].is_some() {
                continue;
            }
            let Some(batch) = &english[at] else {
                continue;
            };
            if !go_on() {
                return Ok(None);
            }
            let lone = self
                .translations
                .translate_alone(work, &cue.text, MARKUP, Urgency::Background, guide)?
                .unwrap_or_default();
            sent.push((at, batch.clone(), lone.clone()));
            alone.insert(cue.text.as_str(), lone);
        }
        for at in shifted_cues(&shift_runs(&sent)) {
            if let Some(cue) = cues.get(at)
                && let Some(lone) = alone.get(cue.text.as_str()).filter(|lone| !lone.is_empty())
            {
                english[at] = Some(lone.clone());
            }
        }
        Ok(Some(english))
    }

    fn shown_japanese(&self, cues: &[TimedText], counts: &mut CleanCounts) -> Vec<TimedText> {
        let texts = cues.iter().map(|cue| cue.text.clone()).collect::<Vec<_>>();
        let starts = |line: &str| {
            self.words
                .as_ref()
                .map(|words| words.word_starts(line))
                .unwrap_or_default()
        };
        let shown = match &self.words {
            Some(_) => subtitle_rules::break_lines(&texts, &starts, counts),
            None => texts,
        };
        cues.iter()
            .zip(shown)
            .map(|(cue, text)| TimedText {
                start: cue.start,
                end: cue.end,
                text,
            })
            .collect()
    }

    /// Changes the record unless the work was cancelled meanwhile; false
    /// when it was.
    fn keep(
        &self,
        installation_id: &InstallationId,
        change: impl FnOnce(&mut MadeRecord),
    ) -> Result<bool, MadeSubtitlesError> {
        let _queue = self.lock_queue();
        let Some(mut record) = self.store.record(installation_id)? else {
            return Ok(false);
        };
        change(&mut record);
        self.store.save_record(&record)?;
        Ok(true)
    }

    /// Writes a track's files and its record together, unless the work was
    /// cancelled meanwhile or the track no longer `fits`. A work asked for
    /// again after a cancel keeps it: the same files heard by the same
    /// server.
    fn keep_track(
        &self,
        installation_id: &InstallationId,
        key: &str,
        fits: impl FnOnce(&MadeTrack) -> bool,
        write: impl FnOnce(&dyn MadeSubtitleStore) -> Result<(), MadeSubtitlesError>,
        change: impl FnOnce(&mut MadeTrack),
    ) -> Result<bool, MadeSubtitlesError> {
        let _queue = self.lock_queue();
        let Some(mut record) = self.store.record(installation_id)? else {
            return Ok(false);
        };
        if !fits(&record.tracks.get(key).cloned().unwrap_or_default()) {
            return Ok(false);
        }
        write(self.store.as_ref())?;
        let track = record.tracks.entry(key.to_owned()).or_default();
        change(track);
        if track.english {
            record.translate_again.retain(|again| again != key);
        }
        self.store.save_record(&record)?;
        Ok(true)
    }

    fn step(
        &self,
        installation_id: &InstallationId,
        host: &dyn MakingHost,
        track: u32,
        step: MakingStep,
    ) -> bool {
        if !self.keep_going(installation_id) {
            return false;
        }
        self.set_live(installation_id, |live| {
            live.state = Some(MakingState::Making);
            live.busy = false;
            live.step = Some(step);
            live.track = track;
        });
        self.publish(installation_id, host);
        true
    }

    fn keep_going(&self, installation_id: &InstallationId) -> bool {
        self.lock_queue().going_on(installation_id)
    }

    /// Notes that the track out is answered; true when Make again came
    /// meanwhile.
    fn heard_now(&self, installation_id: &InstallationId) -> bool {
        let mut queue = self.lock_queue();
        queue.hearing = false;
        queue.current.as_ref() == Some(installation_id) && std::mem::take(&mut queue.stale_hearing)
    }

    /// The speech server once it is not busy with another request; none
    /// once the player paused or cancelled. The server is read again each
    /// time, so a server set meanwhile is the one asked.
    fn free_speech_server(
        &self,
        installation_id: &InstallationId,
        host: &dyn MakingHost,
    ) -> Result<Option<Arc<dyn SpeechToText>>, MadeSubtitlesError> {
        let began = Instant::now();
        let mut waiting = false;
        loop {
            let speech = self.speech().ok_or(MadeSubtitlesError::NoSpeechServer)?;
            if !speech.busy() {
                if waiting {
                    self.set_live(installation_id, |live| {
                        live.state = Some(MakingState::Making);
                        live.busy = false;
                    });
                    self.publish(installation_id, host);
                }
                return Ok(Some(speech));
            }
            if began.elapsed() > LONGEST_BUSY {
                return Err(SpeechError::Unreachable(
                    "the speech server stayed busy with other requests".to_owned(),
                )
                .into());
            }
            if !waiting {
                waiting = true;
                self.set_live(installation_id, |live| {
                    live.state = Some(MakingState::Waiting);
                    live.busy = true;
                });
                self.publish(installation_id, host);
            }
            let queue = self.lock_queue();
            if !queue.going_on(installation_id) {
                return Ok(None);
            }
            let (queue, _) = self
                .wake
                .wait_timeout(queue, BUSY_CHECK)
                .unwrap_or_else(PoisonError::into_inner);
            if !queue.going_on(installation_id) {
                return Ok(None);
            }
        }
    }

    fn set_live(&self, installation_id: &InstallationId, change: impl FnOnce(&mut Live)) {
        change(
            self.lock_queue()
                .live
                .entry(installation_id.clone())
                .or_default(),
        );
    }

    fn publish(&self, installation_id: &InstallationId, host: &dyn MakingHost) {
        if let Ok(view) = self.read(installation_id) {
            host.changed(&view);
        }
    }

    fn speech(&self) -> Option<Arc<dyn SpeechToText>> {
        self.speech
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    fn lock_queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The track to make next: the one asked for first while it is not made,
/// then the first not made in the work's order. While only English is made
/// again, only the tracks waiting for that.
fn next_track<'t>(
    tracks: &'t [ListedTrack],
    record: &MadeRecord,
    translator: bool,
) -> Option<&'t ListedTrack> {
    let made = |track: &ListedTrack| {
        let again = translator && record.translate_again.contains(&track.key);
        let made = record.tracks.get(&track.key);
        if record.after_english.is_some() && !made.is_some_and(|made| made.japanese) {
            return true;
        }
        !again
            && made.is_some_and(|made| {
                made.japanese && (made.english || !translator || record.after_english.is_some())
            })
    };
    record
        .first_track
        .as_ref()
        .and_then(|first| tracks.iter().find(|track| &track.key == first))
        .filter(|track| !made(track))
        .or_else(|| tracks.iter().find(|track| !made(track)))
}

/// The work's key in the player's translation cache, as game translation
/// keys it.
fn work_of(installation_id: &InstallationId, work_code: Option<&str>) -> String {
    work_code.map_or_else(
        || format!("installation:{}", installation_id.0),
        str::to_owned,
    )
}

#[cfg(test)]
mod tests {
    use std::sync::{OnceLock, Weak};

    use super::*;
    use crate::translation::{NameToSpell, Translator, TranslatorBatch, TranslatorError};

    const NOW: &str = "2026-12-20T10:00:00Z";

    fn id() -> InstallationId {
        InstallationId("voice-work".to_owned())
    }

    fn other_id() -> InstallationId {
        InstallationId("other-voice-work".to_owned())
    }

    fn path(name: &str) -> RelativePath {
        RelativePath::parse(name).expect("relative path")
    }

    /// The work's listed tracks with the other copies of each recording, and
    /// the files its audio session plays, by ordinal.
    struct Tracks {
        listed: Vec<(&'static str, Vec<&'static str>)>,
        played: Vec<&'static str>,
        /// What the session "folder" plays: a folder the player chose.
        folder: Vec<&'static str>,
    }

    impl Tracks {
        fn plain(names: &[&'static str]) -> Self {
            Self {
                listed: names.iter().map(|name| (*name, Vec::new())).collect(),
                played: names.to_vec(),
                folder: Vec::new(),
            }
        }
    }

    impl VoiceTracks for Tracks {
        fn voice_tracks(
            &self,
            _installation_id: &InstallationId,
            asked: &[RelativePath],
        ) -> Result<VoiceWorkTracks, MediaError> {
            if !asked.is_empty() {
                return Ok(VoiceWorkTracks {
                    root_path: "/works/voice".to_owned(),
                    work_code: Some("RJ00000101".to_owned()),
                    tracks: asked
                        .iter()
                        .map(|name| VoiceTrack {
                            relative_path: name.clone(),
                            candidates: vec![name.clone()],
                        })
                        .collect(),
                });
            }
            Ok(VoiceWorkTracks {
                root_path: "/works/voice".to_owned(),
                work_code: Some("RJ00000101".to_owned()),
                tracks: self
                    .listed
                    .iter()
                    .map(|(name, copies)| VoiceTrack {
                        relative_path: path(name),
                        candidates: std::iter::once(name)
                            .chain(copies)
                            .map(|copy| path(copy))
                            .collect(),
                    })
                    .collect(),
            })
        }

        fn session_track(
            &self,
            session_id: &MediaSessionId,
            ordinal: u32,
        ) -> Result<SessionTrack, MediaError> {
            let played = if session_id.0 == "folder" {
                &self.folder
            } else {
                &self.played
            };
            Ok(SessionTrack {
                installation_id: if session_id.0 == "other" {
                    other_id()
                } else {
                    id()
                },
                root_path: "/works/voice".to_owned(),
                relative_path: path(played[ordinal as usize]),
                work_code: Some("RJ00000101".to_owned()),
                list: played.iter().map(|name| path(name)).collect(),
            })
        }
    }

    #[derive(Default)]
    struct Kept {
        records: Mutex<HashMap<InstallationId, MadeRecord>>,
        japanese: Mutex<HashMap<String, Vec<TimedText>>>,
        shown: Mutex<HashMap<String, Vec<TimedText>>>,
        english: Mutex<HashMap<String, Vec<TimedText>>>,
    }

    impl MadeSubtitleStore for Kept {
        fn track_key(&self, _root_path: &str, relative_path: &RelativePath) -> Option<String> {
            Some(relative_path.as_str().to_owned())
        }

        fn record(
            &self,
            installation_id: &InstallationId,
        ) -> Result<Option<MadeRecord>, MadeSubtitlesError> {
            Ok(self.records.lock().unwrap().get(installation_id).cloned())
        }

        fn records(&self) -> Result<Vec<MadeRecord>, MadeSubtitlesError> {
            Ok(self.records.lock().unwrap().values().cloned().collect())
        }

        fn save_record(&self, record: &MadeRecord) -> Result<(), MadeSubtitlesError> {
            self.records
                .lock()
                .unwrap()
                .insert(record.installation_id.clone(), record.clone());
            Ok(())
        }

        fn save_japanese(
            &self,
            _installation_id: &InstallationId,
            key: &str,
            cues: &[TimedText],
            shown: &[TimedText],
        ) -> Result<(), MadeSubtitlesError> {
            self.japanese
                .lock()
                .unwrap()
                .insert(key.to_owned(), cues.to_vec());
            self.shown
                .lock()
                .unwrap()
                .insert(key.to_owned(), shown.to_vec());
            Ok(())
        }

        fn japanese(
            &self,
            _installation_id: &InstallationId,
            key: &str,
        ) -> Result<Option<Vec<TimedText>>, MadeSubtitlesError> {
            Ok(self.japanese.lock().unwrap().get(key).cloned())
        }

        fn save_english(
            &self,
            _installation_id: &InstallationId,
            key: &str,
            shown: &[TimedText],
        ) -> Result<(), MadeSubtitlesError> {
            self.english
                .lock()
                .unwrap()
                .insert(key.to_owned(), shown.to_vec());
            Ok(())
        }

        fn subtitles(
            &self,
            _installation_id: &InstallationId,
            _root_path: &str,
            _relative_path: &RelativePath,
        ) -> TrackSubtitles {
            TrackSubtitles::default()
        }

        fn remove(&self, installation_id: &InstallationId) -> Result<(), MadeSubtitlesError> {
            self.records.lock().unwrap().remove(installation_id);
            self.japanese.lock().unwrap().clear();
            self.shown.lock().unwrap().clear();
            self.english.lock().unwrap().clear();
            Ok(())
        }
    }

    /// A file in a folder named `longer` is another recording of its name.
    struct Files;

    impl TrackAudio for Files {
        fn files(
            &self,
            root_path: &str,
            track: &RelativePath,
            candidates: &[RelativePath],
        ) -> Option<TrackFiles> {
            assert!(candidates.contains(track));
            let file = Path::new(root_path).join(track.as_str());
            Some(TrackFiles {
                upload: file.clone(),
                measure: file,
                copies: candidates
                    .iter()
                    .filter(|copy| *copy != track && !copy.as_str().starts_with("longer/"))
                    .cloned()
                    .collect(),
            })
        }

        fn activity(&self, _audio: &Path) -> Option<SpeechActivity> {
            None
        }
    }

    type Hook = Box<dyn Fn(&Path) + Send + Sync>;

    #[derive(Default)]
    struct Speech {
        heard: Mutex<Vec<String>>,
        hints: Mutex<Vec<Option<String>>>,
        refuses_hints: bool,
        lines: HashMap<&'static str, Vec<&'static str>>,
        failure: Mutex<Option<SpeechError>>,
        busy: Mutex<bool>,
        busy_asked: std::sync::atomic::AtomicUsize,
        hook: OnceLock<Hook>,
    }

    impl SpeechToText for Speech {
        fn name(&self) -> String {
            "speech-model".to_owned()
        }

        fn busy(&self) -> bool {
            self.busy_asked
                .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            *self.busy.lock().unwrap()
        }

        fn transcribe(&self, audio: &Path, hint: Option<&str>) -> Result<Heard, SpeechError> {
            let name = audio.file_name().unwrap().to_string_lossy().into_owned();
            self.heard.lock().unwrap().push(name.clone());
            if let Some(hook) = self.hook.get() {
                hook(audio);
            }
            if let Some(failure) = self.failure.lock().unwrap().clone() {
                return Err(failure);
            }
            self.hints.lock().unwrap().push(hint.map(str::to_owned));
            let cues = self
                .lines
                .get(name.as_str())
                .map_or_else(Vec::new, |lines| {
                    lines
                        .iter()
                        .enumerate()
                        .map(|(at, text)| TimedText {
                            start: at as f64 * 3.0,
                            end: at as f64 * 3.0 + 2.0,
                            text: (*text).to_owned(),
                        })
                        .collect()
                });
            Ok(Heard {
                cues,
                hint_refused: hint.is_some() && self.refuses_hints,
            })
        }
    }

    /// English for each Japanese line; a batch of several lines gets each
    /// line's neighbour's English when `shifted`.
    struct Dictionary {
        english: HashMap<&'static str, &'static str>,
        shifted: bool,
        reachable: Mutex<bool>,
        batches: Mutex<Vec<usize>>,
        terms: Mutex<Vec<Vec<(String, String)>>>,
        on_batch: OnceLock<Box<dyn Fn() + Send + Sync>>,
    }

    impl Translator for Dictionary {
        fn name(&self) -> String {
            "translator-model".to_owned()
        }

        fn translate(
            &self,
            batch: &TranslatorBatch<'_>,
        ) -> Result<Vec<Option<String>>, TranslatorError> {
            if !*self.reachable.lock().unwrap() {
                return Err(TranslatorError::Unreachable(
                    "connection refused".to_owned(),
                ));
            }
            assert_eq!(batch.note, Some(SUBTITLE_NOTE));
            if let Some(on_batch) = self.on_batch.get() {
                on_batch();
            }
            self.batches.lock().unwrap().push(batch.lines.len());
            self.terms.lock().unwrap().push(batch.terms.to_vec());
            let shift = usize::from(self.shifted && batch.lines.len() > 1);
            Ok((0..batch.lines.len())
                .map(|at| {
                    let line = &batch.lines[(at + shift).min(batch.lines.len() - 1)];
                    self.english.get(line.as_str()).map(|english| {
                        batch.terms.iter().fold(
                            (*english).to_owned(),
                            |english, (japanese, word)| {
                                english.replace(&format!("<{japanese}>"), word)
                            },
                        )
                    })
                })
                .collect())
        }

        fn spell_names(
            &self,
            _names: &[NameToSpell],
        ) -> Result<HashMap<String, String>, TranslatorError> {
            Ok(HashMap::new())
        }
    }

    #[derive(Default)]
    struct Host {
        views: Mutex<Vec<MadeSubtitlesView>>,
        events: Mutex<Vec<MakingEvent>>,
    }

    impl MakingHost for Host {
        fn changed(&self, view: &MadeSubtitlesView) {
            self.views.lock().unwrap().push(view.clone());
        }

        fn note(&self, event: &MakingEvent) {
            self.events.lock().unwrap().push(event.clone());
        }
    }

    #[derive(Default)]
    struct Words(Mutex<Vec<SubtitleWord>>);

    impl SubtitleWordStore for Words {
        fn read_subtitle_words(&self, _: &InstallationId) -> Result<Vec<SubtitleWord>, MediaError> {
            Ok(self.0.lock().unwrap().clone())
        }

        fn save_subtitle_words(
            &self,
            _: &InstallationId,
            words: &[SubtitleWord],
        ) -> Result<(), MediaError> {
            *self.0.lock().unwrap() = words.to_vec();
            Ok(())
        }
    }

    struct Setup {
        service: Arc<MadeSubtitlesService>,
        kept: Arc<Kept>,
        speech: Arc<Speech>,
        translations: Arc<TranslationService>,
        tracks: Arc<Tracks>,
    }

    impl Setup {
        /// The same store, tracks and AIs after the launcher started again.
        fn restarted(&self) -> Arc<MadeSubtitlesService> {
            let service = Arc::new(MadeSubtitlesService::new(
                self.tracks.clone(),
                Arc::clone(&self.translations),
                self.kept.clone(),
                Arc::new(Files),
            ));
            service.set_speech(Some(self.speech.clone()));
            service
        }
    }

    fn setup(lines: &[(&'static str, Vec<&'static str>)], translator: Option<Dictionary>) -> Setup {
        let names = lines.iter().map(|(name, _)| *name).collect::<Vec<_>>();
        setup_with(Tracks::plain(&names), lines, translator)
    }

    fn setup_with(
        tracks: Tracks,
        lines: &[(&'static str, Vec<&'static str>)],
        translator: Option<Dictionary>,
    ) -> Setup {
        let kept = Arc::new(Kept::default());
        let translations = Arc::new(TranslationService::new(Arc::new(
            crate::translation::tests::MemoryStore::default(),
        )));
        if let Some(translator) = translator {
            translations.set_translator(Some(Arc::new(translator)));
        }
        let speech = Arc::new(Speech {
            lines: lines.iter().cloned().collect(),
            ..Speech::default()
        });
        let tracks = Arc::new(tracks);
        let service = Arc::new(
            MadeSubtitlesService::new(
                tracks.clone(),
                Arc::clone(&translations),
                kept.clone(),
                Arc::new(Files),
            )
            .with_word_lists(Arc::new(Words::default())),
        );
        service.set_speech(Some(speech.clone()));
        Setup {
            service,
            kept,
            speech,
            translations,
            tracks,
        }
    }

    fn three_tracks() -> Vec<(&'static str, Vec<&'static str>)> {
        vec![
            ("01.mp3", vec!["おかえりなさい"]),
            ("02.mp3", vec!["お茶をどうぞ"]),
            ("03.mp3", vec!["おやすみなさい"]),
        ]
    }

    /// Runs `act` once, while the named file is with the speech server.
    fn while_hearing(
        setup: &Setup,
        file: &'static str,
        act: impl Fn(&MadeSubtitlesService) + Send + Sync + 'static,
    ) {
        let service: Weak<MadeSubtitlesService> = Arc::downgrade(&setup.service);
        let done = std::sync::atomic::AtomicBool::new(false);
        let _ = setup.speech.hook.set(Box::new(move |audio| {
            if audio.ends_with(file)
                && !done.swap(true, std::sync::atomic::Ordering::SeqCst)
                && let Some(service) = service.upgrade()
            {
                act(&service);
            }
        }));
    }

    fn heard(setup: &Setup) -> Vec<String> {
        setup.speech.heard.lock().unwrap().clone()
    }

    fn dictionary(pairs: &[(&'static str, &'static str)], shifted: bool) -> Dictionary {
        Dictionary {
            english: pairs.iter().copied().collect(),
            shifted,
            reachable: Mutex::new(true),
            batches: Mutex::new(Vec::new()),
            terms: Mutex::new(Vec::new()),
            on_batch: OnceLock::new(),
        }
    }

    fn session() -> MediaSessionId {
        MediaSessionId("session".to_owned())
    }

    fn english(kept: &Kept, key: &str) -> Vec<String> {
        kept.english.lock().unwrap()[key]
            .iter()
            .map(|cue| cue.text.clone())
            .collect()
    }

    #[test]
    fn makes_the_playing_track_first_then_the_rest_in_order() {
        let setup = setup(
            &[
                ("01.mp3", vec!["おかえりなさい"]),
                ("02.mp3", vec!["お茶をどうぞ"]),
                ("03.mp3", vec!["おやすみなさい"]),
            ],
            Some(dictionary(
                &[
                    ("おかえりなさい", "Welcome home."),
                    ("お茶をどうぞ", "Have some tea."),
                    ("おやすみなさい", "Good night."),
                ],
                false,
            )),
        );
        let view = setup.service.make(&session(), 1, false, NOW).unwrap();
        assert_eq!(
            (
                view.state,
                view.tracks,
                view.speech_ready,
                view.translator_ready
            ),
            (Some(MakingState::Waiting), 3, true, true)
        );
        let host = Host::default();
        setup.service.make_now(&id(), &host);

        assert_eq!(
            *setup.speech.heard.lock().unwrap(),
            ["02.mp3", "01.mp3", "03.mp3"]
        );
        assert_eq!(english(&setup.kept, "02.mp3"), ["Have some tea."]);
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert_eq!(record.wanted, Wanted::Done);
        assert!(
            record
                .tracks
                .values()
                .all(|track| track.japanese && track.english)
        );
        assert_eq!(
            record.tracks["01.mp3"].heard_with.as_deref(),
            Some("speech-model")
        );
        assert_eq!(
            record.tracks["01.mp3"].translated_with.as_deref(),
            Some("translator-model")
        );

        let views = host.views.lock().unwrap();
        let mut steps = views
            .iter()
            .filter_map(|view| view.step.map(|step| (view.track, step)))
            .collect::<Vec<_>>();
        steps.dedup();
        assert_eq!(
            steps,
            [
                (2, MakingStep::Listening),
                (2, MakingStep::Translating),
                (1, MakingStep::Listening),
                (1, MakingStep::Translating),
                (3, MakingStep::Listening),
                (3, MakingStep::Translating),
            ]
        );
        let last = views.last().unwrap();
        assert_eq!(
            (last.state, last.done, last.tracks),
            (Some(MakingState::Ready), 3, 3)
        );
        assert!(!last.japanese_only);
    }

    #[test]
    fn makes_japanese_only_without_a_translator_and_adds_english_once_one_is_set() {
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.done, view.japanese_only),
            (Some(MakingState::Ready), 1, true)
        );
        assert!(setup.kept.english.lock().unwrap().is_empty());

        let unreachable = dictionary(&[], false);
        *unreachable.reachable.lock().unwrap() = false;
        setup
            .translations
            .set_translator(Some(Arc::new(unreachable)));
        setup.service.request_all().unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.problem),
            (Some(MakingState::Failed), Some(MakingProblem::Translator))
        );

        setup.translations.set_translator(Some(Arc::new(dictionary(
            &[("おかえりなさい", "Welcome home.")],
            false,
        ))));
        setup.service.resume(&id()).unwrap();
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Waiting)
        );
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(*setup.speech.heard.lock().unwrap(), ["01.mp3"]);
        assert_eq!(english(&setup.kept, "01.mp3"), ["Welcome home."]);
        assert!(!setup.service.read(&id()).unwrap().japanese_only);
    }

    #[test]
    fn never_hears_the_same_files_twice_unless_asked_to_make_them_again() {
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(setup.speech.heard.lock().unwrap().len(), 1);

        setup.service.make(&session(), 0, true, NOW).unwrap();
        assert!(!setup.kept.record(&id()).unwrap().unwrap().tracks["01.mp3"].japanese);
        assert_eq!(setup.kept.japanese.lock().unwrap().len(), 1);
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(setup.speech.heard.lock().unwrap().len(), 2);
    }

    #[test]
    fn pause_says_pausing_until_the_track_in_progress_is_heard_then_paused() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(None));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "01.mp3", move |service| {
            *shown.lock().unwrap() = Some(service.pause(&id()).unwrap());
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        let view = seen.lock().unwrap().take().unwrap();
        assert_eq!(
            (view.state, view.pausing),
            (Some(MakingState::Making), true)
        );
        assert_eq!(heard(&setup), ["01.mp3"]);
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.pausing, view.done),
            (Some(MakingState::Paused), false, 1)
        );

        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup).len(), 1);
        setup.service.resume(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3", "03.mp3"]);
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    #[test]
    fn resume_before_the_paused_track_is_heard_goes_on_without_stopping() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(None));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "01.mp3", move |service| {
            service.pause(&id()).unwrap();
            *shown.lock().unwrap() = Some(service.resume(&id()).unwrap());
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        let view = seen.lock().unwrap().take().unwrap();
        assert_eq!(
            (view.state, view.pausing, view.step, view.track),
            (
                Some(MakingState::Making),
                false,
                Some(MakingStep::Listening),
                1
            )
        );
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3", "03.mp3"]);
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    #[test]
    fn make_while_a_track_is_heard_neither_pauses_nor_starts_over() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(None));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "01.mp3", move |service| {
            *shown.lock().unwrap() = Some(service.make(&session(), 2, false, NOW).unwrap());
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        let view = seen.lock().unwrap().take().unwrap();
        assert_eq!(
            (view.state, view.pausing, view.step, view.track),
            (
                Some(MakingState::Making),
                false,
                Some(MakingStep::Listening),
                1
            )
        );
        assert_eq!(heard(&setup), ["01.mp3", "03.mp3", "02.mp3"]);
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    #[test]
    fn cancel_then_make_while_a_track_is_heard_keeps_it_and_says_which_track_is_made() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "03.mp3", move |service| {
            let mut shown = shown.lock().unwrap();
            shown.push(service.cancel(&id()).unwrap());
            shown.push(service.make(&session(), 0, false, NOW).unwrap());
        });
        setup.service.make(&session(), 2, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        let views = seen.lock().unwrap();
        assert_eq!(
            (views[0].state, views[0].pausing, views[0].speech_busy),
            (None, false, false)
        );
        assert_eq!(
            (
                views[1].state,
                views[1].pausing,
                views[1].step,
                views[1].track
            ),
            (
                Some(MakingState::Making),
                false,
                Some(MakingStep::Listening),
                3
            )
        );
        assert_eq!(heard(&setup), ["03.mp3", "01.mp3", "02.mp3"]);
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert_eq!(record.first_track.as_deref(), Some("01.mp3"));
        assert!(record.tracks.values().all(|track| track.japanese));
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    #[test]
    fn makes_a_track_that_plays_from_outside_the_works_own_list() {
        let setup = setup_with(
            Tracks {
                played: vec!["extra/talk.mp3"],
                ..Tracks::plain(&["main/01.mp3", "main/02.mp3"])
            },
            &[("talk.mp3", vec!["おかえりなさい"])],
            None,
        );
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        assert_eq!(heard(&setup), ["talk.mp3"]);
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.done, view.tracks),
            (Some(MakingState::Ready), 1, 1)
        );
    }

    #[test]
    fn makes_first_the_track_that_plays_also_from_another_copy_of_its_recording() {
        let setup = setup_with(
            Tracks {
                listed: vec![("01.mp3", vec!["01.wav"]), ("02.mp3", vec!["02.wav"])],
                played: vec!["01.wav", "02.wav"],
                folder: Vec::new(),
            },
            &[
                ("01.mp3", vec!["おかえりなさい"]),
                ("02.mp3", vec!["おやすみなさい"]),
            ],
            None,
        );
        setup.service.make(&session(), 1, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["02.mp3", "01.mp3"]);
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert!(record.asked.is_empty());
        assert_eq!(record.tracks["01.mp3"].copies, ["01.wav"]);
    }

    fn folder_session() -> MediaSessionId {
        MediaSessionId("folder".to_owned())
    }

    /// A work of two tracks beside the folder the player chose.
    fn chosen(folder: Vec<&'static str>) -> Setup {
        setup_with(
            Tracks {
                listed: vec![
                    ("01.mp3", vec!["longer/01.mp3"]),
                    ("02.mp3", vec!["longer/02.mp3"]),
                ],
                played: vec!["01.mp3", "02.mp3"],
                folder,
            },
            &[],
            None,
        )
    }

    #[test]
    fn a_file_of_the_same_name_but_another_length_is_a_track_of_its_own() {
        let setup = chosen(vec!["longer/01.mp3"]);
        setup
            .service
            .make(&folder_session(), 0, false, NOW)
            .unwrap();
        setup.service.make_now(&id(), &Host::default());
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert_eq!(record.tracks.keys().collect::<Vec<_>>(), ["longer/01.mp3"]);

        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert_eq!(record.tracks.len(), 3);
        assert!(record.tracks["01.mp3"].copies.is_empty());
    }

    #[test]
    fn asking_for_a_chosen_folder_goes_on_with_what_was_asked_for_before() {
        let setup = chosen(vec!["talk.mp3"]);
        while_hearing(&setup, "01.mp3", |service| {
            service.pause(&id()).unwrap();
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["01.mp3"]);

        let view = setup
            .service
            .make(&folder_session(), 0, false, NOW)
            .unwrap();
        assert_eq!((view.done, view.tracks), (1, 3));
        let restarted = setup.restarted();
        restarted.request_all().unwrap();
        restarted.make_now(&id(), &Host::default());

        assert_eq!(heard(&setup), ["01.mp3", "talk.mp3", "02.mp3"]);
        let view = restarted.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.done, view.tracks),
            (Some(MakingState::Ready), 3, 3)
        );
    }

    #[test]
    fn a_chosen_folder_asked_for_while_the_works_tracks_are_made_is_made_too() {
        let setup = chosen(vec!["talk.mp3"]);
        while_hearing(&setup, "02.mp3", |service| {
            service.make(&folder_session(), 0, false, NOW).unwrap();
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3", "talk.mp3"]);
    }

    #[test]
    fn make_again_makes_only_the_tracks_the_session_plays_again() {
        let setup = chosen(vec!["talk.mp3"]);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup
            .service
            .make(&folder_session(), 0, false, NOW)
            .unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["talk.mp3", "01.mp3", "02.mp3"]);

        setup.service.make(&folder_session(), 0, true, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup)[3..], ["talk.mp3"]);
    }

    #[test]
    fn a_record_from_before_folders_could_be_chosen_is_read_as_the_launchers_pick() {
        let record = serde_json::from_str::<MadeRecord>(
            r#"{"format":1,"installationId":"voice-work","wanted":"making",
                "askedAt":"2026-12-20T10:00:00Z","total":2,"tracks":{}}"#,
        )
        .unwrap();
        assert!(record.asked.is_empty());
        assert!(!serde_json::to_string(&record).unwrap().contains("asked\""));
    }

    #[test]
    fn pause_while_the_speech_server_is_busy_stops_at_once() {
        let setup = setup(&three_tracks(), None);
        *setup.speech.busy.lock().unwrap() = true;
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let service = Arc::clone(&setup.service);
        let worker = std::thread::spawn(move || service.make_now(&id(), &Host::default()));
        let began = Instant::now();
        while setup
            .speech
            .busy_asked
            .load(std::sync::atomic::Ordering::SeqCst)
            == 0
        {
            assert!(began.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(100));
        let paused = Instant::now();
        setup.service.pause(&id()).unwrap();
        worker.join().unwrap();
        assert!(paused.elapsed() < Duration::from_secs(2));
        assert!(heard(&setup).is_empty());
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Paused)
        );
    }

    #[test]
    fn make_again_while_a_track_is_heard_hears_it_again() {
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        setup.service.make(&session(), 0, true, NOW).unwrap();
        let service: Weak<MadeSubtitlesService> = Arc::downgrade(&setup.service);
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let _ = setup.speech.hook.set(Box::new(move |_| {
            if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
                && let Some(service) = service.upgrade()
            {
                service.make(&session(), 0, true, NOW).unwrap();
            }
        }));
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup).len(), 3);
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    #[test]
    fn a_second_work_waits_in_line_while_the_first_is_made() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "01.mp3", move |service| {
            let mut shown = shown.lock().unwrap();
            shown.push(
                service
                    .make(&MediaSessionId("other".to_owned()), 0, false, NOW)
                    .unwrap(),
            );
            shown.push(service.read(&id()).unwrap());
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        let views = seen.lock().unwrap();
        assert_eq!(
            (
                views[0].installation_id.clone(),
                views[0].state,
                views[0].pausing
            ),
            (other_id(), Some(MakingState::Waiting), false)
        );
        assert_eq!(
            (views[1].state, views[1].pausing),
            (Some(MakingState::Making), false)
        );
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3", "03.mp3"]);
        assert_eq!(
            setup.service.read(&other_id()).unwrap().state,
            Some(MakingState::Waiting)
        );
    }

    #[test]
    fn goes_on_after_a_restart_with_the_track_that_was_being_heard() {
        let setup = setup(&three_tracks(), None);
        setup.service.make(&session(), 1, false, NOW).unwrap();

        let restarted = setup.restarted();
        assert_eq!(
            restarted.read(&id()).unwrap().state,
            Some(MakingState::Waiting)
        );
        restarted.request_all().unwrap();
        restarted.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["02.mp3", "01.mp3", "03.mp3"]);
    }

    #[test]
    fn cancel_keeps_nothing_of_the_request_in_progress() {
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        let service: Weak<MadeSubtitlesService> = Arc::downgrade(&setup.service);
        let _ = setup.speech.hook.set(Box::new(move |_| {
            if let Some(service) = service.upgrade() {
                assert_eq!(service.cancel(&id()).unwrap().state, None);
            }
        }));
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let host = Host::default();
        setup.service.make_now(&id(), &host);
        assert!(setup.kept.record(&id()).unwrap().is_none());
        assert!(setup.kept.japanese.lock().unwrap().is_empty());
        assert_eq!(host.views.lock().unwrap().last().unwrap().state, None);
    }

    #[test]
    fn tells_why_making_failed_and_tries_again() {
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        *setup.speech.failure.lock().unwrap() =
            Some(SpeechError::Unreachable("connection refused".to_owned()));
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.problem),
            (
                Some(MakingState::Failed),
                Some(MakingProblem::SpeechUnreachable)
            )
        );

        *setup.speech.failure.lock().unwrap() =
            Some(SpeechError::UnreadableReply("no times".to_owned()));
        setup.service.resume(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(
            setup.service.read(&id()).unwrap().problem,
            Some(MakingProblem::SpeechReply)
        );

        *setup.speech.failure.lock().unwrap() = None;
        setup.service.set_speech(None);
        setup.service.resume(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(
            setup.service.read(&id()).unwrap().problem,
            Some(MakingProblem::NoSpeechServer)
        );
    }

    #[test]
    fn keeps_the_japanese_when_the_translator_cannot_be_reached() {
        let translator = dictionary(&[("おかえりなさい", "Welcome home.")], false);
        *translator.reachable.lock().unwrap() = false;
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], Some(translator));
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.problem, view.japanese_only),
            (
                Some(MakingState::Failed),
                Some(MakingProblem::Translator),
                true
            )
        );
        assert_eq!(
            setup.kept.shown.lock().unwrap()["01.mp3"][0].text,
            "おかえりなさい"
        );
    }

    #[test]
    fn gives_a_shifted_run_the_english_made_one_line_at_a_time() {
        let pairs = [
            ("おかえりなさい", "Welcome home, you must be tired."),
            ("コートを預かりますね", "Let me take your coat for you."),
            ("ソファで休んでください", "Sit down on the sofa and rest."),
            ("温かいお茶を淹れます", "I will make some warm tea now."),
            ("熱いうちにどうぞ", "Here, drink it while it is hot."),
            ("おやすみなさい", "Good night, sleep well tonight."),
        ];
        let setup = setup(
            &[(
                "01.mp3",
                pairs.iter().map(|(japanese, _)| *japanese).collect(),
            )],
            Some(dictionary(&pairs, true)),
        );
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let made = english(&setup.kept, "01.mp3");
        let expected = pairs
            .iter()
            .map(|(_, english)| wrap_english(english).join("\n"))
            .collect::<Vec<_>>();
        assert_eq!(made, expected);
    }

    #[test]
    fn says_it_waits_for_a_busy_speech_server_and_asks_a_server_set_meanwhile() {
        let setup = setup(&three_tracks(), None);
        *setup.speech.busy.lock().unwrap() = true;
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let service = Arc::clone(&setup.service);
        let host = Arc::new(Host::default());
        let worker_host = Arc::clone(&host);
        let worker = std::thread::spawn(move || service.make_now(&id(), worker_host.as_ref()));
        let began = Instant::now();
        while !setup.service.read(&id()).unwrap().speech_busy {
            assert!(began.elapsed() < Duration::from_secs(5));
            std::thread::sleep(Duration::from_millis(5));
        }
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.step, view.track, view.pausing),
            (
                Some(MakingState::Waiting),
                Some(MakingStep::Listening),
                1,
                false
            )
        );

        let free = Arc::new(Speech {
            lines: three_tracks().into_iter().collect(),
            ..Speech::default()
        });
        let switched = Instant::now();
        setup.service.set_speech(Some(free.clone()));
        worker.join().unwrap();
        assert!(switched.elapsed() < Duration::from_secs(2));
        assert!(heard(&setup).is_empty());
        assert_eq!(free.heard.lock().unwrap().len(), 3);
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.speech_busy),
            (Some(MakingState::Ready), false)
        );
    }

    #[test]
    fn a_work_behind_a_cancelled_request_says_it_waits_for_the_speech_server() {
        let setup = setup(&three_tracks(), None);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let shown = Arc::clone(&seen);
        while_hearing(&setup, "01.mp3", move |service| {
            let mut shown = shown.lock().unwrap();
            service.cancel(&id()).unwrap();
            shown.push(
                service
                    .make(&MediaSessionId("other".to_owned()), 0, false, NOW)
                    .unwrap(),
            );
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let host = Host::default();
        setup.service.make_now(&id(), &host);

        let views = seen.lock().unwrap();
        assert_eq!(
            (views[0].state, views[0].speech_busy),
            (Some(MakingState::Waiting), true)
        );
        assert_eq!(heard(&setup), ["01.mp3"]);
        assert!(setup.kept.record(&id()).unwrap().is_none());
        assert!(!setup.service.read(&other_id()).unwrap().speech_busy);
        let events = host.events.lock().unwrap();
        assert!(matches!(
            events[0],
            MakingEvent::Heard {
                track: 1,
                answered: 1,
                cues: None,
                ..
            }
        ));
        assert_eq!(
            events[1],
            MakingEvent::Stopped {
                installation_id: id(),
                reason: StopReason::Cancelled
            }
        );
    }

    #[test]
    fn finishes_in_japanese_when_the_translator_is_taken_away_while_translating() {
        let translator = dictionary(&[("おかえりなさい", "Welcome home.")], false);
        let setup = setup(&[("01.mp3", vec!["おかえりなさい"])], None);
        let translations = Arc::downgrade(&setup.translations);
        let _ = translator.on_batch.set(Box::new(move || {
            if let Some(translations) = translations.upgrade() {
                translations.set_translator(None);
            }
        }));
        setup
            .translations
            .set_translator(Some(Arc::new(translator)));
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.japanese_only, view.problem),
            (Some(MakingState::Ready), true, None)
        );
    }

    #[test]
    fn notes_each_track_heard_and_translated_and_why_making_stopped() {
        let setup = setup(
            &[
                ("01.mp3", vec!["おかえりなさい", "お茶をどうぞ"]),
                ("02.mp3", vec!["おやすみなさい"]),
            ],
            Some(dictionary(
                &[
                    ("おかえりなさい", "Welcome home."),
                    ("お茶をどうぞ", "Have some tea."),
                    ("おやすみなさい", "Good night."),
                ],
                false,
            )),
        );
        setup.service.make(&session(), 1, false, NOW).unwrap();
        let host = Host::default();
        setup.service.make_now(&id(), &host);
        let events = host.events.lock().unwrap();
        let summary = events
            .iter()
            .map(|event| match event {
                MakingEvent::Heard {
                    track,
                    answered,
                    cues,
                    seconds,
                    ..
                } => {
                    assert!(*seconds >= 0.0);
                    format!("heard {track} {answered} {cues:?}")
                }
                MakingEvent::Translated { track, lines, .. } => {
                    format!("translated {track} {lines}")
                }
                MakingEvent::Finished {
                    tracks,
                    japanese_only,
                    ..
                } => format!("finished {tracks} {japanese_only}"),
                other => format!("{other:?}"),
            })
            .collect::<Vec<_>>();
        assert_eq!(
            summary,
            [
                "heard 2 1 Some(1)",
                "translated 2 1",
                "heard 1 2 Some(2)",
                "translated 1 2",
                "finished 2 false",
            ]
        );
        drop(events);

        let setup = setup_paused_and_failed();
        assert_eq!(
            setup,
            [
                MakingEvent::Stopped {
                    installation_id: id(),
                    reason: StopReason::Paused
                },
                MakingEvent::Failed {
                    installation_id: id(),
                    problem: MakingProblem::SpeechUnreachable,
                    error: "the speech server could not be reached: connection refused".to_owned()
                },
            ]
        );
    }

    fn setup_paused_and_failed() -> Vec<MakingEvent> {
        let setup = setup(&three_tracks(), None);
        while_hearing(&setup, "01.mp3", |service| {
            service.pause(&id()).unwrap();
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let host = Host::default();
        setup.service.make_now(&id(), &host);
        *setup.speech.failure.lock().unwrap() =
            Some(SpeechError::Unreachable("connection refused".to_owned()));
        setup.service.resume(&id()).unwrap();
        setup.service.make_now(&id(), &host);
        host.events
            .lock()
            .unwrap()
            .iter()
            .filter(|event| !matches!(event, MakingEvent::Heard { .. }))
            .cloned()
            .collect()
    }

    /// Asks Make again once, when the job says it translates.
    struct AgainWhileTranslating {
        service: Weak<MadeSubtitlesService>,
        asked: std::sync::atomic::AtomicBool,
    }

    impl MakingHost for AgainWhileTranslating {
        fn changed(&self, view: &MadeSubtitlesView) {
            if view.step == Some(MakingStep::Translating)
                && !self.asked.swap(true, std::sync::atomic::Ordering::SeqCst)
                && let Some(service) = self.service.upgrade()
            {
                service.make(&session(), 0, true, NOW).unwrap();
            }
        }

        fn note(&self, _event: &MakingEvent) {}
    }

    #[test]
    fn make_again_while_translating_hears_the_track_once_more_and_keeps_that() {
        let setup = setup(
            &[("01.mp3", vec!["おかえりなさい"])],
            Some(dictionary(&[("おかえりなさい", "Welcome home.")], false)),
        );
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let host = AgainWhileTranslating {
            service: Arc::downgrade(&setup.service),
            asked: std::sync::atomic::AtomicBool::new(false),
        };
        setup.service.make_now(&id(), &host);
        assert_eq!(heard(&setup), ["01.mp3", "01.mp3"]);
        let record = setup.kept.record(&id()).unwrap().unwrap();
        assert!(record.tracks["01.mp3"].japanese && record.tracks["01.mp3"].english);
        assert_eq!(english(&setup.kept, "01.mp3"), ["Welcome home."]);
        assert_eq!(
            setup.service.read(&id()).unwrap().state,
            Some(MakingState::Ready)
        );
    }

    fn word(japanese: &str, english: &str) -> SubtitleWord {
        SubtitleWord {
            japanese: japanese.to_owned(),
            english: english.to_owned(),
        }
    }

    /// Two tracks, the first naming 鈴, whose English the word list decides.
    fn named() -> (Setup, Arc<Dictionary>) {
        let setup = setup(
            &[
                ("01.mp3", vec!["鈴がお茶を淹れます"]),
                ("02.mp3", vec!["おやすみなさい"]),
            ],
            None,
        );
        let translator = Arc::new(dictionary(
            &[
                ("鈴がお茶を淹れます", "<鈴> makes tea."),
                ("おやすみなさい", "Good night."),
            ],
            false,
        ));
        setup
            .translations
            .set_translator(Some(translator.clone() as Arc<dyn Translator>));
        (setup, translator)
    }

    fn record(setup: &Setup) -> MadeRecord {
        setup.kept.record(&id()).unwrap().unwrap()
    }

    #[test]
    fn the_first_making_uses_the_word_list_for_both_steps() {
        let (setup, translator) = named();
        let kept = setup
            .service
            .save_words(&id(), &[word(" 鈴 ", "Bell"), word("鈴", "Suzu")])
            .unwrap();
        assert_eq!(kept, [word("鈴", "Suzu")]);
        assert_eq!(setup.service.words(&id()).unwrap(), kept);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());

        assert_eq!(
            *setup.speech.hints.lock().unwrap(),
            [Some("鈴".to_owned()), Some("鈴".to_owned())]
        );
        assert_eq!(english(&setup.kept, "01.mp3"), ["Suzu makes tea."]);
        let terms = translator.terms.lock().unwrap();
        assert!(terms.contains(&vec![("鈴".to_owned(), "Suzu".to_owned())]));
        // The other track's lines do not use the word.
        assert!(terms.contains(&Vec::new()));
    }

    #[test]
    fn a_refused_hint_is_left_out_for_the_rest_of_the_job() {
        let mut setup = setup(&three_tracks(), None);
        let speech = Arc::new(Speech {
            refuses_hints: true,
            lines: three_tracks().into_iter().collect(),
            ..Speech::default()
        });
        setup.service.set_speech(Some(speech.clone()));
        setup.speech = speech;
        setup
            .service
            .save_words(&id(), &[word("鈴", "Suzu")])
            .unwrap();
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let hint = Some("鈴".to_owned());
        assert_eq!(
            *setup.speech.hints.lock().unwrap(),
            [hint.clone(), None, None]
        );
        assert_eq!(record(&setup).wanted, Wanted::Done);

        setup.service.make(&session(), 0, true, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(setup.speech.hints.lock().unwrap()[3], hint);
    }

    #[test]
    fn translate_again_changes_only_the_english() {
        let (setup, _) = named();
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(english(&setup.kept, "01.mp3"), ["<鈴> makes tea."]);
        let japanese = setup.kept.japanese.lock().unwrap().clone();
        let times = |setup: &Setup| {
            setup.kept.english.lock().unwrap()["01.mp3"]
                .iter()
                .map(|cue| (cue.start, cue.end))
                .collect::<Vec<_>>()
        };
        let before = times(&setup);

        setup
            .service
            .save_words(&id(), &[word("鈴", "Suzu")])
            .unwrap();
        let view = setup.service.translate_again(&id()).unwrap();
        assert_eq!(
            (view.state, view.translating_again, view.done, view.tracks),
            (Some(MakingState::Waiting), true, 0, 2)
        );
        let host = Host::default();
        setup.service.make_now(&id(), &host);

        assert_eq!(english(&setup.kept, "01.mp3"), ["Suzu makes tea."]);
        assert_eq!(*setup.kept.japanese.lock().unwrap(), japanese);
        assert_eq!(times(&setup), before);
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3"]);
        assert!(host.views.lock().unwrap().iter().any(|view| {
            view.translating_again
                && view.state == Some(MakingState::Making)
                && view.step == Some(MakingStep::Translating)
                && view.track == 2
        }));
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.translating_again, view.done),
            (Some(MakingState::Ready), false, 2)
        );
        assert!(record(&setup).translate_again.is_empty());
    }

    #[test]
    fn translate_again_never_listens_to_what_is_not_heard_yet() {
        let (setup, _) = named();
        while_hearing(&setup, "01.mp3", |service| {
            service.pause(&id()).unwrap();
        });
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(record(&setup).wanted, Wanted::Paused);

        setup.service.translate_again(&id()).unwrap();
        // It goes on after a restart as any making does.
        let restarted = setup.restarted();
        restarted.request_all().unwrap();
        restarted.make_now(&id(), &Host::default());
        assert_eq!(heard(&setup), ["01.mp3"]);
        assert!(record(&setup).tracks["01.mp3"].english);
        let view = restarted.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.translating_again, view.done, view.tracks),
            (Some(MakingState::Paused), false, 1, 2)
        );
    }

    #[test]
    fn cancelling_translate_again_keeps_the_subtitles() {
        let (setup, translator) = named();
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        setup
            .service
            .save_words(&id(), &[word("鈴", "Suzu")])
            .unwrap();
        setup.service.translate_again(&id()).unwrap();
        let service = Arc::downgrade(&setup.service);
        let _ = translator.on_batch.set(Box::new(move || {
            if let Some(service) = service.upgrade() {
                let view = service.cancel(&id()).unwrap();
                assert!(view.pausing);
                service.cancel(&id()).unwrap();
            }
        }));
        let host = Host::default();
        setup.service.make_now(&id(), &host);
        assert_eq!(english(&setup.kept, "01.mp3"), ["<鈴> makes tea."]);
        let view = setup.service.read(&id()).unwrap();
        assert_eq!((view.state, view.done), (Some(MakingState::Ready), 2));
        assert!(matches!(
            host.events.lock().unwrap().last(),
            Some(MakingEvent::Stopped {
                reason: StopReason::Cancelled,
                ..
            })
        ));

        // In line, before it began, too.
        setup.service.translate_again(&id()).unwrap();
        let view = setup.service.cancel(&id()).unwrap();
        assert_eq!((view.state, view.done), (Some(MakingState::Ready), 2));
    }

    #[test]
    fn translate_again_pauses_fails_and_goes_on_without_losing_its_place() {
        let (setup, translator) = named();
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        setup
            .service
            .save_words(&id(), &[word("鈴", "Suzu")])
            .unwrap();
        *translator.reachable.lock().unwrap() = false;
        setup.service.translate_again(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.problem),
            (Some(MakingState::Failed), Some(MakingProblem::Translator))
        );
        assert_eq!(english(&setup.kept, "01.mp3"), ["<鈴> makes tea."]);

        *translator.reachable.lock().unwrap() = true;
        setup.service.resume(&id()).unwrap();
        setup.service.pause(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.read(&id()).unwrap();
        assert_eq!(
            (view.state, view.translating_again),
            (Some(MakingState::Paused), true)
        );
        setup.service.resume(&id()).unwrap();
        setup.service.make_now(&id(), &Host::default());
        assert_eq!(english(&setup.kept, "01.mp3"), ["Suzu makes tea."]);
        assert_eq!(record(&setup).wanted, Wanted::Done);
        assert_eq!(heard(&setup), ["01.mp3", "02.mp3"]);
    }

    #[test]
    fn translate_again_needs_a_translator_and_a_work_at_rest() {
        let setup = setup(&three_tracks(), None);
        assert_eq!(setup.service.translate_again(&id()).unwrap().state, None);
        setup.service.make(&session(), 0, false, NOW).unwrap();
        setup.service.make_now(&id(), &Host::default());
        let view = setup.service.translate_again(&id()).unwrap();
        assert_eq!(view.state, Some(MakingState::Ready));

        let (setup, _) = named();
        setup.service.make(&session(), 0, false, NOW).unwrap();
        let view = setup.service.translate_again(&id()).unwrap();
        assert!(!view.translating_again);
    }
}

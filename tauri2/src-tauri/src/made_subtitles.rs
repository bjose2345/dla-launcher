//! Subtitles made with the player's own speech server and translator
//! (ADR 0112): the worker, its events and the audio page's commands.

use std::{sync::Arc, thread, time::Duration};

use dla_application::made_subtitles::{
    MadeSubtitlesError, MadeSubtitlesService, MadeSubtitlesView, MakingEvent, MakingHost,
    MakingProblem, StopReason,
};
use dla_application::subtitle_corrections::CorrectionsAnswer;
use dla_application::subtitle_words::SubtitleWord;
use dla_domain::{installation::InstallationId, media::MediaSessionId};
use tauri::{AppHandle, Emitter};

use crate::commands::{AppState, blocking};

pub const MADE_SUBTITLES_CHANGED_EVENT: &str = "made-subtitles-changed";
// Works asked for before a restart go on once the launcher has settled.
const GO_ON_AFTER_START: Duration = Duration::from_secs(20);

pub fn start_worker(service: Arc<MadeSubtitlesService>, app: AppHandle) {
    let host = TauriMakingHost { app };
    if let Err(error) = thread::Builder::new()
        .name("dla-made-subtitles".to_owned())
        .spawn(move || {
            thread::sleep(GO_ON_AFTER_START);
            if let Err(error) = service.request_all() {
                log::warn!(target: "dla::subtitles", "event=made_check_failed error={error}");
            }
            service.run(&host);
        })
    {
        log::warn!(target: "dla::subtitles", "event=made_worker_failed error={error}");
    }
}

struct TauriMakingHost {
    app: AppHandle,
}

impl MakingHost for TauriMakingHost {
    fn changed(&self, view: &MadeSubtitlesView) {
        if let Err(error) = self.app.emit(MADE_SUBTITLES_CHANGED_EVENT, view) {
            log::warn!(target: "dla::subtitles", "event=emit_failed error={error}");
        }
    }

    fn note(&self, event: &MakingEvent) {
        match event {
            MakingEvent::Heard {
                installation_id,
                track,
                seconds,
                answered,
                cues: Some(cues),
            } => log::info!(
                target: "dla::subtitles",
                "event=subtitle_track_heard installation_id={} track={track} seconds={seconds:.1} answered={answered} cues={cues}",
                installation_id.0
            ),
            MakingEvent::Heard {
                installation_id,
                track,
                seconds,
                answered,
                cues: None,
            } => log::info!(
                target: "dla::subtitles",
                "event=subtitle_track_heard installation_id={} track={track} seconds={seconds:.1} answered={answered} kept=false",
                installation_id.0
            ),
            MakingEvent::Translated {
                installation_id,
                track,
                seconds,
                lines,
            } => log::info!(
                target: "dla::subtitles",
                "event=subtitle_track_translated installation_id={} track={track} seconds={seconds:.1} lines={lines}",
                installation_id.0
            ),
            MakingEvent::Finished {
                installation_id,
                tracks,
                japanese_only,
            } => log::info!(
                target: "dla::subtitles",
                "event=subtitles_made installation_id={} tracks={tracks} japanese_only={japanese_only}",
                installation_id.0
            ),
            MakingEvent::Stopped {
                installation_id,
                reason,
            } => log::info!(
                target: "dla::subtitles",
                "event=subtitles_stopped installation_id={} reason={}",
                installation_id.0,
                match reason {
                    StopReason::Paused => "paused",
                    StopReason::Cancelled => "cancelled",
                    StopReason::Closing => "closing",
                }
            ),
            MakingEvent::Failed {
                installation_id,
                problem,
                error,
            } => log::warn!(
                target: "dla::subtitles",
                "event=subtitles_not_made installation_id={} problem={} error={error}",
                installation_id.0,
                problem_name(*problem)
            ),
        }
    }
}

fn problem_name(problem: MakingProblem) -> &'static str {
    match problem {
        MakingProblem::NoSpeechServer => "no_speech_server",
        MakingProblem::SpeechUnreachable => "speech_unreachable",
        MakingProblem::SpeechReply => "speech_reply",
        MakingProblem::Translator => "translator",
        MakingProblem::Files => "files",
        MakingProblem::Other => "other",
    }
}

#[tauri::command]
pub async fn read_made_subtitles(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    blocking(move || service.read(&InstallationId(installation_id))).await
}

/// Makes the subtitles of the work of an open audio session's track, that
/// track first. The work counts as being made before the player's answer on
/// his corrections is kept, so nothing settles them on the old lines.
#[tauri::command]
pub async fn make_audio_subtitles(
    state: tauri::State<'_, AppState>,
    session_id: String,
    ordinal: u32,
    again: bool,
    corrections: Option<CorrectionsAnswer>,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    let media = Arc::clone(&state.media);
    let view = blocking(move || {
        let view = service.make(
            &MediaSessionId(session_id),
            ordinal,
            again,
            &dla_sqlite::current_timestamp(),
        )?;
        media.answer_corrections(&view.installation_id, corrections)?;
        Ok::<_, MadeSubtitlesError>(view)
    })
    .await?;
    log::info!(
        target: "dla::subtitles",
        "event=subtitles_asked installation_id={} tracks={} again={again}",
        view.installation_id.0,
        view.tracks
    );
    Ok(view)
}

#[tauri::command]
pub async fn pause_made_subtitles(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    let view = blocking(move || service.pause(&InstallationId(installation_id))).await?;
    log::info!(target: "dla::subtitles", "event=subtitles_paused installation_id={}", view.installation_id.0);
    Ok(view)
}

#[tauri::command]
pub async fn resume_made_subtitles(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    let view = blocking(move || service.resume(&InstallationId(installation_id))).await?;
    log::info!(target: "dla::subtitles", "event=subtitles_resumed installation_id={}", view.installation_id.0);
    Ok(view)
}

#[tauri::command]
pub async fn cancel_made_subtitles(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    let view = blocking(move || service.cancel(&InstallationId(installation_id))).await?;
    log::info!(target: "dla::subtitles", "event=subtitles_cancelled installation_id={}", view.installation_id.0);
    Ok(view)
}

/// Makes only the English of the work's made subtitles again, with the
/// player's word list as it is now (ADR 0119).
#[tauri::command]
pub async fn translate_made_subtitles_again(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<MadeSubtitlesView, String> {
    let service = Arc::clone(&state.made_subtitles);
    let view = blocking(move || service.translate_again(&InstallationId(installation_id))).await?;
    log::info!(target: "dla::subtitles", "event=subtitles_translate_again installation_id={}", view.installation_id.0);
    Ok(view)
}

#[tauri::command]
pub async fn read_subtitle_words(
    state: tauri::State<'_, AppState>,
    installation_id: String,
) -> Result<Vec<SubtitleWord>, String> {
    let service = Arc::clone(&state.made_subtitles);
    blocking(move || service.words(&InstallationId(installation_id))).await
}

/// Keeps the work's word list, tidied, and answers it as kept.
#[tauri::command]
pub async fn save_subtitle_words(
    state: tauri::State<'_, AppState>,
    installation_id: String,
    words: Vec<SubtitleWord>,
) -> Result<Vec<SubtitleWord>, String> {
    let service = Arc::clone(&state.made_subtitles);
    blocking(move || service.save_words(&InstallationId(installation_id), &words)).await
}

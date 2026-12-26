//! Subtitles made on this PC (ADR 0112), kept in the launcher's data folder
//! apart from the library and the catalog: `subtitles/made/<installation>/`
//! holds `made.json`, and per track `<key>.ja.vtt` and `<key>.en.vtt` as
//! shown and `<key>.cues.json` with each Japanese cue on one line.

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use dla_application::{
    made_subtitles::{
        MadeRecord, MadeSubtitleStore, MadeSubtitlesError, TrackSubtitles, speech_model,
    },
    media::SubtitleCue,
    paths::resolve_within,
    subtitle_rules::{TimedText, web_vtt},
};
use dla_domain::installation::{InstallationId, RelativePath};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::{audio_subtitles::read_cues, subtitles::SubtitleFormat};

const RECORD: &str = "made.json";
const LANGUAGES: [&str; 2] = ["ja", "en"];
const KEY_LENGTH: usize = 32;

pub struct MadeSubtitleFolder {
    root: PathBuf,
}

#[derive(Deserialize, Serialize)]
struct Cue {
    start: f64,
    end: f64,
    text: String,
}

impl MadeSubtitleFolder {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn folder(&self, installation_id: &InstallationId) -> PathBuf {
        let id = installation_id.0.as_str();
        let plain = !id.is_empty()
            && id.len() <= 64
            && id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
        if plain {
            self.root.join(id)
        } else {
            self.root.join(hex::encode(
                &Sha256::digest(id.as_bytes())[..KEY_LENGTH / 2],
            ))
        }
    }

    fn file(
        &self,
        installation_id: &InstallationId,
        key: &str,
        ending: &str,
    ) -> Result<PathBuf, MadeSubtitlesError> {
        if key.len() != KEY_LENGTH || !key.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(MadeSubtitlesError::files(
                "a track key is not one the launcher made",
            ));
        }
        Ok(self.folder(installation_id).join(format!("{key}.{ending}")))
    }

    fn read_record(path: &Path) -> Result<Option<MadeRecord>, MadeSubtitlesError> {
        match fs::read(path) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(MadeSubtitlesError::files),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(MadeSubtitlesError::files(error)),
        }
    }
}

impl MadeSubtitleStore for MadeSubtitleFolder {
    fn track_key(&self, root_path: &str, relative_path: &RelativePath) -> Option<String> {
        let root = Path::new(root_path).canonicalize().ok()?;
        let metadata = resolve_within(&root, Path::new(relative_path.as_str()))
            .ok()?
            .metadata()
            .ok()
            .filter(fs::Metadata::is_file)?;
        let modified = metadata
            .modified()
            .ok()
            .and_then(|modified| modified.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_nanos());
        let mut digest = Sha256::new();
        digest.update(relative_path.as_str().as_bytes());
        digest.update([0]);
        digest.update(metadata.len().to_le_bytes());
        digest.update(modified.to_le_bytes());
        Some(hex::encode(&digest.finalize()[..KEY_LENGTH / 2]))
    }

    fn record(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Option<MadeRecord>, MadeSubtitlesError> {
        Self::read_record(&self.folder(installation_id).join(RECORD))
    }

    fn records(&self) -> Result<Vec<MadeRecord>, MadeSubtitlesError> {
        let entries = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(MadeSubtitlesError::files(error)),
        };
        let mut records = Vec::new();
        for entry in entries.flatten() {
            match Self::read_record(&entry.path().join(RECORD)) {
                Ok(Some(record)) => records.push(record),
                Ok(None) => {}
                Err(error) => log::warn!(
                    target: "dla::subtitles",
                    "event=made_record_unreadable error={error}"
                ),
            }
        }
        Ok(records)
    }

    fn save_record(&self, record: &MadeRecord) -> Result<(), MadeSubtitlesError> {
        let bytes = serde_json::to_vec_pretty(record).map_err(MadeSubtitlesError::files)?;
        write_whole(&self.folder(&record.installation_id).join(RECORD), &bytes)
    }

    fn save_japanese(
        &self,
        installation_id: &InstallationId,
        key: &str,
        cues: &[TimedText],
        shown: &[TimedText],
    ) -> Result<(), MadeSubtitlesError> {
        let lines = cues
            .iter()
            .map(|cue| Cue {
                start: cue.start,
                end: cue.end,
                text: cue.text.clone(),
            })
            .collect::<Vec<_>>();
        let bytes = serde_json::to_vec(&lines).map_err(MadeSubtitlesError::files)?;
        write_whole(&self.file(installation_id, key, "cues.json")?, &bytes)?;
        write_whole(
            &self.file(installation_id, key, "ja.vtt")?,
            web_vtt(shown).as_bytes(),
        )
    }

    fn japanese(
        &self,
        installation_id: &InstallationId,
        key: &str,
    ) -> Result<Option<Vec<TimedText>>, MadeSubtitlesError> {
        let bytes = match fs::read(self.file(installation_id, key, "cues.json")?) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(MadeSubtitlesError::files(error)),
        };
        let cues = serde_json::from_slice::<Vec<Cue>>(&bytes).map_err(MadeSubtitlesError::files)?;
        Ok(Some(
            cues.into_iter()
                .map(|cue| TimedText {
                    start: cue.start,
                    end: cue.end,
                    text: cue.text,
                })
                .collect(),
        ))
    }

    fn save_english(
        &self,
        installation_id: &InstallationId,
        key: &str,
        shown: &[TimedText],
    ) -> Result<(), MadeSubtitlesError> {
        write_whole(
            &self.file(installation_id, key, "en.vtt")?,
            web_vtt(shown).as_bytes(),
        )
    }

    fn subtitles(
        &self,
        installation_id: &InstallationId,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> TrackSubtitles {
        let Ok(Some(record)) = self.record(installation_id) else {
            return TrackSubtitles::default();
        };
        let made = |key: &str| TrackSubtitles {
            languages: self.made_files(installation_id, key),
            heard_with: record
                .tracks
                .get(key)
                .and_then(|made| made.heard_with.as_deref())
                .and_then(speech_model),
        };
        if let Some(key) = self.track_key(root_path, relative_path) {
            let own = made(&key);
            if !own.languages.is_empty() {
                return own;
            }
        }
        record
            .tracks
            .iter()
            .find(|(_, made)| {
                made.copies
                    .iter()
                    .any(|copy| copy == relative_path.as_str())
            })
            .map(|(key, _)| made(key))
            .unwrap_or_default()
    }

    fn remove(&self, installation_id: &InstallationId) -> Result<(), MadeSubtitlesError> {
        match fs::remove_dir_all(self.folder(installation_id)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(MadeSubtitlesError::files(error)),
        }
    }
}

impl MadeSubtitleFolder {
    fn made_files(
        &self,
        installation_id: &InstallationId,
        key: &str,
    ) -> Vec<(String, Vec<SubtitleCue>)> {
        LANGUAGES
            .iter()
            .filter_map(|language| {
                let path = self
                    .file(installation_id, key, &format!("{language}.vtt"))
                    .ok()?;
                if !path.is_file() {
                    return None;
                }
                let cues = read_cues(&path, SubtitleFormat::WebVtt, Some(language))?;
                Some(((*language).to_owned(), cues))
            })
            .collect()
    }
}

fn write_whole(path: &Path, bytes: &[u8]) -> Result<(), MadeSubtitlesError> {
    let folder = path
        .parent()
        .ok_or_else(|| MadeSubtitlesError::files("a made subtitles file has no folder"))?;
    fs::create_dir_all(folder).map_err(MadeSubtitlesError::files)?;
    let partial = path.with_extension("partial");
    let mut file = fs::File::create(&partial).map_err(MadeSubtitlesError::files)?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .map_err(MadeSubtitlesError::files)?;
    fs::rename(&partial, path).map_err(MadeSubtitlesError::files)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use dla_application::made_subtitles::{MadeTrack, Wanted};

    use super::*;

    fn cue(start: f64, end: f64, text: &str) -> TimedText {
        TimedText {
            start,
            end,
            text: text.to_owned(),
        }
    }

    #[test]
    fn keeps_a_works_made_subtitles_and_reads_them_back_by_track() {
        let folder = tempfile::tempdir().expect("folder");
        let work = folder.path().join("work");
        fs::create_dir_all(work.join("mp3")).expect("work");
        fs::write(work.join("mp3/01.mp3"), b"ID3 track").expect("track");
        let store = MadeSubtitleFolder::new(folder.path().join("data/subtitles/made"));
        let id = InstallationId("installation-1".to_owned());
        let root = work.to_string_lossy().into_owned();
        let track = RelativePath::parse("mp3/01.mp3").expect("path");
        let key = store.track_key(&root, &track).expect("key");
        assert_eq!(key.len(), KEY_LENGTH);
        assert!(
            store
                .track_key(&root, &RelativePath::parse("mp3/02.mp3").unwrap())
                .is_none()
        );

        store
            .save_japanese(
                &id,
                &key,
                &[cue(1.0, 2.5, "こんにちは")],
                &[cue(1.0, 2.5, "こんにちは")],
            )
            .expect("japanese");
        assert!(store.subtitles(&id, &root, &track).languages.is_empty());
        let record = MadeRecord {
            format: 1,
            installation_id: id.clone(),
            wanted: Wanted::Making,
            first_track: Some(key.clone()),
            asked_at: "2026-12-20T10:00:00Z".to_owned(),
            total: 1,
            asked: Vec::new(),
            tracks: BTreeMap::from([(
                key.clone(),
                MadeTrack {
                    japanese: true,
                    heard_with: Some("whisper-large".to_owned()),
                    ..MadeTrack::default()
                },
            )]),
            translate_again: vec![key.clone()],
            after_english: Some(Wanted::Done),
        };
        store.save_record(&record).expect("record");
        store
            .save_english(&id, &key, &[cue(1.0, 2.5, "Hello.")])
            .expect("english");

        assert_eq!(store.record(&id).expect("record"), Some(record.clone()));
        assert_eq!(store.records().expect("records"), [record]);
        assert_eq!(
            store.japanese(&id, &key).expect("japanese"),
            Some(vec![cue(1.0, 2.5, "こんにちは")])
        );
        let subtitles = store.subtitles(&id, &root, &track);
        assert_eq!(subtitles.heard_with.as_deref(), Some("whisper-large"));
        assert_eq!(
            subtitles
                .languages
                .iter()
                .map(|(language, cues)| (
                    language.as_str(),
                    cues[0].text.as_str(),
                    cues[0].start_ms
                ))
                .collect::<Vec<_>>(),
            [("ja", "こんにちは", 1_000), ("en", "Hello.", 1_000)]
        );
        assert!(store.japanese(&id, "../../escape").is_err());

        fs::create_dir_all(work.join("wav")).expect("wav folder");
        fs::write(work.join("wav/01.wav"), b"RIFF track").expect("copy");
        let copy = RelativePath::parse("wav/01.wav").expect("path");
        assert!(store.subtitles(&id, &root, &copy).languages.is_empty());
        let mut with_copy = store.record(&id).expect("record").expect("made");
        with_copy
            .tracks
            .get_mut(&key)
            .expect("track")
            .copies
            .push("wav/01.wav".to_owned());
        with_copy.tracks.get_mut(&key).expect("track").heard_with =
            Some("http://10.0.0.2:8000".to_owned());
        store.save_record(&with_copy).expect("record");
        assert_eq!(
            store
                .subtitles(&id, &root, &copy)
                .languages
                .iter()
                .map(|(language, cues)| (language.as_str(), cues[0].text.as_str()))
                .collect::<Vec<_>>(),
            [("ja", "こんにちは"), ("en", "Hello.")]
        );
        assert_eq!(store.subtitles(&id, &root, &copy).heard_with, None);

        fs::write(work.join("mp3/01.mp3"), b"ID3 track, changed").expect("changed");
        assert!(store.subtitles(&id, &root, &track).languages.is_empty());

        store.remove(&id).expect("remove");
        assert_eq!(store.record(&id).expect("record"), None);
        assert!(store.records().expect("records").is_empty());
    }
}

use std::{
    collections::HashSet,
    fs,
    path::{Path, PathBuf},
};

use dla_application::{
    media::{AudioSubtitleReader, MediaError, SubtitleCue, SubtitleOrigin, SubtitleTrack},
    paths::resolve_within,
};
use dla_domain::installation::{MediaType, RelativePath};

use crate::subtitles::{
    MAX_SUBTITLE_BYTES, SidecarSubtitle, SubtitleFormat, find_sidecars, parse_cues,
    primary_language, read_web_vtt, stems_are_paired, subtitle_label,
};

/// Subtitle files beside an audio track (ADR 0110): in the track's folder by
/// the video rule, and, since voice works often keep the same tracks in
/// folders side by side (`mp3/`, `wav/`), in the folders beside it when named
/// after the track's whole stem. Never above the work's own folder.
pub struct DesktopAudioSubtitleReader;

impl AudioSubtitleReader for DesktopAudioSubtitleReader {
    fn read_subtitles(
        &self,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> Result<Vec<SubtitleTrack>, MediaError> {
        let root = Path::new(root_path)
            .canonicalize()
            .map_err(MediaError::subtitles)?;
        let track = resolve_within(&root, Path::new(relative_path.as_str()))
            .map_err(MediaError::subtitles)?;
        Ok(audio_subtitle_tracks(&root, &track))
    }

    fn read_pack_file(&self, path: &str, language: &str) -> Option<Vec<SubtitleCue>> {
        read_cues(Path::new(path), SubtitleFormat::WebVtt, Some(language))
    }
}

fn audio_subtitle_tracks(root: &Path, track: &Path) -> Vec<SubtitleTrack> {
    let mut languages = HashSet::new();
    let mut tracks = Vec::new();
    for (path, sidecar) in audio_sidecars(root, track) {
        let named = primary_language(&sidecar.label);
        if named
            .as_ref()
            .is_some_and(|language| languages.contains(language))
        {
            continue;
        }
        let Some(cues) = read_cues(&path, sidecar.format, named.as_deref()) else {
            continue;
        };
        let language = named.or_else(|| looks_japanese(&cues).then(|| "ja".to_owned()));
        let key = language
            .clone()
            .unwrap_or_else(|| format!("label:{}", sidecar.label.to_lowercase()));
        if !languages.insert(key) {
            continue;
        }
        tracks.push(SubtitleTrack {
            id: format!("file-{}", tracks.len()),
            origin: SubtitleOrigin::File,
            language,
            label: sidecar.label,
            cues,
        });
    }
    tracks
}

/// The track's own folder first, then the folders beside it in name order.
fn audio_sidecars(root: &Path, track: &Path) -> Vec<(PathBuf, SidecarSubtitle)> {
    let Some(folder) = track.parent() else {
        return Vec::new();
    };
    let mut found = find_sidecars(track, MediaType::Audio)
        .into_iter()
        .map(|sidecar| (folder.join(&sidecar.relative_path), sidecar))
        .collect::<Vec<_>>();
    let Some(stem) = track.file_stem().and_then(|value| value.to_str()) else {
        return found;
    };
    if folder != root
        && let Some(parent) = folder.parent()
        && parent.starts_with(root)
    {
        for sibling in sorted_entries(parent) {
            if sibling != folder && sibling.is_dir() && !sibling.is_symlink() {
                found.extend(paired_in(&sibling, stem));
            }
        }
    }
    found
        .into_iter()
        .filter_map(|(path, sidecar)| {
            let relative = path.strip_prefix(root).ok()?;
            let contained = resolve_within(root, relative).ok()?;
            Some((contained, sidecar))
        })
        .collect()
}

fn paired_in(folder: &Path, stem: &str) -> Vec<(PathBuf, SidecarSubtitle)> {
    sorted_entries(folder)
        .into_iter()
        .filter(|path| path.is_file() && !path.is_symlink())
        .filter_map(|path| {
            let extension = path.extension()?.to_str()?.to_ascii_lowercase();
            let format = SubtitleFormat::from_extension(&extension)?;
            let subtitle_stem = path.file_stem()?.to_str()?;
            if !stems_are_paired(stem, subtitle_stem) {
                return None;
            }
            let sidecar = SidecarSubtitle {
                index: 0,
                relative_path: path.file_name()?.to_str()?.to_owned(),
                language: None,
                label: subtitle_label(stem, subtitle_stem, format),
                format,
            };
            Some((path, sidecar))
        })
        .collect()
}

fn sorted_entries(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(folder) else {
        return Vec::new();
    };
    let mut paths = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    paths.sort();
    paths
}

pub(crate) fn read_cues(
    path: &Path,
    format: SubtitleFormat,
    language: Option<&str>,
) -> Option<Vec<SubtitleCue>> {
    let length = path.metadata().ok()?.len();
    if length > MAX_SUBTITLE_BYTES {
        log::warn!(
            "audio subtitle file is larger than {MAX_SUBTITLE_BYTES} bytes and was left out: {}",
            path.display()
        );
        return None;
    }
    let japanese_first = language.is_none_or(|language| language == "ja");
    match read_web_vtt(path, format, japanese_first) {
        Ok(web_vtt) => Some(parse_cues(&web_vtt)).filter(|cues| !cues.is_empty()),
        Err(error) => {
            log::warn!(
                "audio subtitle file could not be read: {}: {error}",
                path.display()
            );
            None
        }
    }
}

/// A file named without a language is Japanese when at least a third of its
/// cues hold kana.
fn looks_japanese(cues: &[SubtitleCue]) -> bool {
    let with_kana = cues
        .iter()
        .filter(|cue| {
            cue.text
                .chars()
                .any(|character| ('\u{3041}'..='\u{30ff}').contains(&character))
        })
        .count();
    with_kana > 0 && with_kana * 3 >= cues.len()
}

#[cfg(test)]
mod tests {
    use encoding_rs::SHIFT_JIS;
    use tempfile::tempdir;

    use super::*;

    fn write(root: &Path, relative: &str, contents: &[u8]) {
        let path = root.join(relative);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, contents).expect("file");
    }

    fn vtt(text: &str) -> Vec<u8> {
        format!("WEBVTT\n\n00:00:01.000 --> 00:00:02.500\n{text}\n").into_bytes()
    }

    fn read(root: &Path, relative: &str) -> Vec<SubtitleTrack> {
        DesktopAudioSubtitleReader
            .read_subtitles(
                root.to_str().expect("root"),
                &RelativePath::parse(relative).expect("relative path"),
            )
            .expect("subtitles")
    }

    fn summary(tracks: &[SubtitleTrack]) -> Vec<(String, Option<String>, String)> {
        tracks
            .iter()
            .map(|track| {
                (
                    track.label.clone(),
                    track.language.clone(),
                    track
                        .cues
                        .first()
                        .map(|cue| cue.text.clone())
                        .unwrap_or_default(),
                )
            })
            .collect()
    }

    #[test]
    fn a_track_finds_subtitles_beside_it_and_in_the_folders_beside_its_folder() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        for track in ["mp3/01 first.mp3", "mp3/02 second.mp3", "wav/01 first.wav"] {
            write(root, track, b"audio");
        }
        write(
            root,
            "mp3/01 first.en-US.srt",
            b"1\n00:00:01,000 --> 00:00:02,000\nBeside\n",
        );
        write(root, "wav/01 first.en.vtt", &vtt("From the other folder"));
        write(root, "subs/01 first.ja.vtt", &vtt("日本語の行"));
        write(root, "subs/010 first.ja.vtt", &vtt("Another track"));
        write(root, "subs/02 second.ja.vtt", &vtt("Second track"));

        assert_eq!(
            summary(&read(root, "mp3/01 first.mp3")),
            vec![
                (
                    "en-US".to_owned(),
                    Some("en".to_owned()),
                    "Beside".to_owned()
                ),
                (
                    "ja".to_owned(),
                    Some("ja".to_owned()),
                    "日本語の行".to_owned()
                ),
            ]
        );
        assert_eq!(
            summary(&read(root, "wav/01 first.wav")),
            vec![
                (
                    "en".to_owned(),
                    Some("en".to_owned()),
                    "From the other folder".to_owned()
                ),
                (
                    "ja".to_owned(),
                    Some("ja".to_owned()),
                    "日本語の行".to_owned()
                ),
            ]
        );
        let tracks = read(root, "mp3/01 first.mp3");
        assert_eq!(
            tracks
                .iter()
                .map(|track| track.id.as_str())
                .collect::<Vec<_>>(),
            ["file-0", "file-1"]
        );
        assert!(
            tracks
                .iter()
                .all(|track| track.origin == SubtitleOrigin::File)
        );
    }

    #[test]
    fn the_only_track_of_a_folder_takes_subtitles_named_by_language_alone() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        write(root, "single/01.mp3", b"audio");
        write(root, "single/cover.jpg", b"image");
        write(
            root,
            "single/ENG.srt",
            b"1\n00:00:01,000 --> 00:00:02,000\nOnly one\n",
        );
        write(root, "pair/01.mp3", b"audio");
        write(root, "pair/02.mp3", b"audio");
        write(
            root,
            "pair/ENG.srt",
            b"1\n00:00:01,000 --> 00:00:02,000\nWhose?\n",
        );

        assert_eq!(
            summary(&read(root, "single/01.mp3")),
            vec![(
                "ENG".to_owned(),
                Some("en".to_owned()),
                "Only one".to_owned()
            )]
        );
        assert!(read(root, "pair/01.mp3").is_empty());
    }

    #[test]
    fn a_track_at_the_top_of_the_work_never_looks_above_it() {
        let directory = tempdir().expect("temporary directory");
        let work = directory.path().join("work");
        write(&work, "01.mp3", b"audio");
        write(&work, "02.mp3", b"audio");
        write(
            directory.path(),
            "elsewhere/01.ja.vtt",
            &vtt("外のファイル"),
        );

        assert!(read(&work, "01.mp3").is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_work_is_not_read() {
        let directory = tempdir().expect("temporary directory");
        let work = directory.path().join("work");
        write(&work, "mp3/01.mp3", b"audio");
        write(&work, "mp3/02.mp3", b"audio");
        write(directory.path(), "outside/01.ja.vtt", &vtt("外のファイル"));
        std::os::unix::fs::symlink(
            directory.path().join("outside/01.ja.vtt"),
            work.join("mp3/01.ja.vtt"),
        )
        .expect("link");
        std::os::unix::fs::symlink(directory.path().join("outside"), work.join("linked"))
            .expect("link");

        assert!(read(&work, "mp3/01.mp3").is_empty());
    }

    #[test]
    fn shift_jis_files_are_read_and_an_unnamed_japanese_file_is_known_by_its_text() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        let (named, _, _) =
            SHIFT_JIS.encode("1\r\n00:00:01,000 --> 00:00:02,000\r\nおはようございます\r\n");
        let (unnamed, _, _) =
            SHIFT_JIS.encode("1\r\n00:00:03,000 --> 00:00:04,000\r\nこんばんは\r\n");
        write(root, "voice/01.mp3", b"audio");
        write(root, "voice/02.mp3", b"audio");
        write(root, "voice/01.ja.srt", &named);
        write(root, "voice/02.srt", &unnamed);

        assert_eq!(
            summary(&read(root, "voice/01.mp3")),
            vec![(
                "ja".to_owned(),
                Some("ja".to_owned()),
                "おはようございます".to_owned()
            )]
        );
        assert_eq!(
            summary(&read(root, "voice/02.mp3")),
            vec![(
                "SRT".to_owned(),
                Some("ja".to_owned()),
                "こんばんは".to_owned()
            )]
        );
    }

    #[test]
    fn ass_files_become_plain_cues() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        write(root, "voice/01.mp3", b"audio");
        write(root, "voice/02.mp3", b"audio");
        write(
            root,
            "voice/01.en.ass",
            b"[Script Info]\nTitle: Test\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:01.50,0:00:03.00,Default,,0,0,0,,{\\i1}Made up{\\i0}\\Nsecond line\n",
        );

        let tracks = read(root, "voice/01.mp3");

        assert_eq!(
            tracks[0].cues,
            vec![SubtitleCue {
                start_ms: 1_500,
                end_ms: 3_000,
                text: "Made up\nsecond line".to_owned(),
                romaji: None,
                edited: false,
                untranslated: false,
            }]
        );
    }

    #[test]
    fn a_file_over_the_size_limit_is_left_out() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        write(root, "voice/01.mp3", b"audio");
        write(root, "voice/02.mp3", b"audio");
        let mut large = vtt("Too large");
        large.resize(MAX_SUBTITLE_BYTES as usize + 1, b'\n');
        write(root, "voice/01.ja.vtt", &large);
        write(root, "voice/01.en.vtt", &vtt("Small enough"));

        assert_eq!(
            summary(&read(root, "voice/01.mp3")),
            vec![(
                "en".to_owned(),
                Some("en".to_owned()),
                "Small enough".to_owned()
            )]
        );
    }

    #[test]
    fn a_pack_file_is_read_by_the_same_rules_and_limit() {
        let directory = tempdir().expect("temporary directory");
        let root = directory.path();
        write(root, "subs/01.en.vtt", &vtt("From the pack"));
        let mut large = vtt("Too large");
        large.resize(MAX_SUBTITLE_BYTES as usize + 1, b'\n');
        write(root, "subs/01.ja.vtt", &large);
        let read = |name: &str, language: &str| {
            DesktopAudioSubtitleReader
                .read_pack_file(root.join(name).to_str().expect("utf-8 path"), language)
        };

        let cues = read("subs/01.en.vtt", "en").expect("cues");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "From the pack");
        assert_eq!(read("subs/01.ja.vtt", "ja"), None);
        assert_eq!(read("subs/02.ja.vtt", "ja"), None);
    }
}

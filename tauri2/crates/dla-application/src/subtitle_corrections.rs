//! The player's corrections of subtitle lines (ADR 0118): his own state,
//! kept apart from the subtitles and laid over whatever source is read.

use std::collections::HashSet;

use dla_domain::installation::{InstallationId, RelativePath};
use serde::{Deserialize, Serialize};

use crate::media::{MediaError, SubtitleCue, SubtitleTrack};

const JAPANESE: &str = "ja";
const ENGLISH: &str = "en";
/// How far a line of new subtitles may start, or end, from the one a
/// correction was made on. The lines the launcher and the Archive make last
/// at least 0.8 seconds, so no more than one starts nearer than this.
pub const SAME_TIME_MS: u64 = 400;
const LONGEST_TEXT: usize = 1_000;

/// One text of a line the player changed, or an English text he added to a
/// line that had none.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SubtitleCorrection {
    pub relative_path: RelativePath,
    pub language: String,
    pub start_ms: u64,
    pub end_ms: u64,
    /// The text it was made on; for an added text, the line's Japanese.
    pub original: String,
    pub added: bool,
    pub text: String,
    /// Kept over new subtitles that are not all in yet.
    pub unsettled: bool,
}

impl SubtitleCorrection {
    /// The language of the line it was made on.
    fn lies_on(&self) -> &str {
        if self.added { JAPANESE } else { &self.language }
    }
}

pub trait SubtitleCorrectionStore: Send + Sync {
    fn read_subtitle_corrections(
        &self,
        installation_id: &InstallationId,
    ) -> Result<Vec<SubtitleCorrection>, MediaError>;
    /// Keeps exactly these for the work: all or nothing.
    fn save_subtitle_corrections(
        &self,
        installation_id: &InstallationId,
        corrections: &[SubtitleCorrection],
    ) -> Result<(), MediaError>;
}

/// What the player answers when new subtitles come over his corrections.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum CorrectionsAnswer {
    Keep,
    Replace,
}

/// A change of one text of a line, by the line as the player sees it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleLineChange {
    pub language: String,
    pub start_ms: u64,
    /// The text he saw; none where the line had no English.
    pub was: Option<String>,
    /// None brings the original back.
    pub text: Option<String>,
}

/// The lines corrected, whatever the languages changed in each.
pub fn corrected_lines<'a>(corrections: impl IntoIterator<Item = &'a SubtitleCorrection>) -> u32 {
    corrections
        .into_iter()
        .map(|correction| (correction.relative_path.as_str(), correction.start_ms))
        .collect::<HashSet<_>>()
        .len() as u32
}

/// Lays a track's corrections over its subtitles as they were read, and
/// marks the lines of English subtitles that stand in Japanese.
pub fn apply(tracks: &mut Vec<SubtitleTrack>, corrections: &[SubtitleCorrection]) {
    let standing = lines_in_japanese(tracks);
    let places = places(tracks, corrections);
    let mut added = Vec::new();
    for (correction, place) in corrections.iter().zip(places) {
        let Some(at) = place else { continue };
        if correction.added {
            added.push((correction, at));
        } else if let Some(track) = track_mut(tracks, &correction.language) {
            correct(&mut track.cues[at], &correction.text);
        }
    }
    if added.is_empty() && standing.is_empty() {
        return;
    }
    let Some((origin, lines)) =
        track(tracks, JAPANESE).map(|track| (track.origin, track.cues.clone()))
    else {
        return;
    };
    if let Some(english) = track_mut(tracks, ENGLISH) {
        for (at, line) in standing {
            let cue = &mut english.cues[at];
            if !cue.edited {
                cue.text.clone_from(&lines[line].text);
                cue.untranslated = true;
            }
        }
    }
    let Some(english) = track_mut(tracks, ENGLISH) else {
        // The lines still without English stand in Japanese, as they do in
        // English subtitles the launcher makes.
        let mut cues = lines
            .into_iter()
            .map(|line| SubtitleCue {
                edited: false,
                untranslated: true,
                ..line
            })
            .collect::<Vec<_>>();
        for (correction, at) in added {
            correct(&mut cues[at], &correction.text);
        }
        tracks.push(SubtitleTrack {
            id: "added-en".to_owned(),
            origin,
            language: Some(ENGLISH.to_owned()),
            label: ENGLISH.to_owned(),
            cues,
        });
        return;
    };
    for (correction, at) in added {
        let line = &lines[at];
        let there = english
            .cues
            .iter_mut()
            .filter(|cue| cue.start_ms.abs_diff(line.start_ms) <= SAME_TIME_MS)
            .min_by_key(|cue| cue.start_ms.abs_diff(line.start_ms));
        if let Some(cue) = there {
            (cue.start_ms, cue.end_ms) = (line.start_ms, line.end_ms);
            correct(cue, &correction.text);
            continue;
        }
        let mut cue = SubtitleCue {
            romaji: None,
            ..line.clone()
        };
        correct(&mut cue, &correction.text);
        let place = english
            .cues
            .partition_point(|other| other.start_ms <= cue.start_ms);
        english.cues.insert(place, cue);
    }
}

/// The lines of the English subtitles that say what the Japanese ones say,
/// each with its Japanese line: subtitles made here keep a line the
/// translator left out that way.
fn lines_in_japanese(tracks: &[SubtitleTrack]) -> Vec<(usize, usize)> {
    let (Some(japanese), Some(english)) = (track(tracks, JAPANESE), track(tracks, ENGLISH)) else {
        return Vec::new();
    };
    english
        .cues
        .iter()
        .enumerate()
        .filter(|(_, cue)| cue.text.chars().any(is_japanese))
        .filter_map(|(at, cue)| {
            let first = japanese
                .cues
                .partition_point(|line| line.start_ms < cue.start_ms);
            let line = japanese.cues[first..]
                .iter()
                .take_while(|line| line.start_ms == cue.start_ms)
                .position(|line| same_words(&line.text, &cue.text, JAPANESE))?;
            Some((at, first + line))
        })
        .collect()
}

fn is_japanese(c: char) -> bool {
    matches!(c, '\u{3041}'..='\u{30ff}' | '\u{3400}'..='\u{9fff}')
}

fn correct(cue: &mut SubtitleCue, text: &str) {
    cue.text = text.to_owned();
    cue.edited = true;
    cue.untranslated = false;
}

/// The corrections of a track after the player's changes. `read` is what
/// the track's subtitles say without corrections.
pub fn change(
    read: &[SubtitleTrack],
    relative_path: &RelativePath,
    mut corrections: Vec<SubtitleCorrection>,
    changes: &[SubtitleLineChange],
) -> Result<Vec<SubtitleCorrection>, MediaError> {
    let unsettled = corrections.iter().any(|correction| correction.unsettled);
    for change in changes {
        let earlier =
            places(read, &corrections)
                .into_iter()
                .enumerate()
                .find_map(|(index, place)| {
                    let made = &corrections[index];
                    let line = track(read, made.lies_on())?.cues.get(place?)?;
                    (made.language == change.language
                        && line.start_ms == change.start_ms
                        && change.was.as_deref() == Some(made.text.as_str()))
                    .then_some((index, made.added, line))
                });
        let line = match earlier {
            Some((index, added, line)) => {
                corrections.remove(index);
                Some((added, line))
            }
            None => uncorrected_line(read, change),
        };
        let Some(text) = change.text.as_deref().map(plain_text) else {
            continue;
        };
        let (added, line) = line.ok_or(MediaError::InvalidRequest("subtitle line"))?;
        if text.is_empty() && added {
            continue;
        }
        if text.is_empty() || text.chars().count() > LONGEST_TEXT {
            return Err(MediaError::InvalidRequest("subtitle text"));
        }
        corrections.retain(|other| {
            other.language != change.language
                || other.start_ms != line.start_ms
                || other.original != line.text
        });
        if added || !same_words(&text, &line.text, &change.language) {
            corrections.push(SubtitleCorrection {
                relative_path: relative_path.clone(),
                language: change.language.clone(),
                start_ms: line.start_ms,
                end_ms: line.end_ms,
                original: line.text.clone(),
                added,
                text,
                unsettled,
            });
        }
    }
    Ok(corrections)
}

/// The line that starts when the change says, and whether its text is to be
/// added: of several, the one with the text the player saw.
fn uncorrected_line<'a>(
    read: &'a [SubtitleTrack],
    change: &SubtitleLineChange,
) -> Option<(bool, &'a SubtitleCue)> {
    let lines = |language: &str| {
        track(read, language)
            .into_iter()
            .flat_map(|track| &track.cues)
            .filter(|cue| cue.start_ms == change.start_ms)
    };
    match change.was.as_deref() {
        Some(seen) => lines(&change.language)
            .find(|cue| cue.text == seen)
            .or_else(|| lines(&change.language).next())
            .map(|cue| (false, cue)),
        None if change.language == ENGLISH => lines(JAPANESE).next().map(|cue| (true, cue)),
        None => None,
    }
}

/// A track's corrections once its new subtitles are in: each stays on the
/// line it fits, and those that fit none are the second list. One that says
/// what its new line says has nothing left to correct.
pub fn settle(
    read: &[SubtitleTrack],
    corrections: Vec<SubtitleCorrection>,
) -> (Vec<SubtitleCorrection>, Vec<SubtitleCorrection>) {
    let places = places(read, &corrections);
    let mut kept = Vec::new();
    let mut lost = Vec::new();
    for (mut correction, place) in corrections.into_iter().zip(places) {
        let Some(line) = place.and_then(|at| track(read, correction.lies_on())?.cues.get(at))
        else {
            lost.push(correction);
            continue;
        };
        if !correction.added && same_words(&line.text, &correction.text, &correction.language) {
            continue;
        }
        correction.start_ms = line.start_ms;
        correction.end_ms = line.end_ms;
        correction.original.clone_from(&line.text);
        correction.unsettled = false;
        kept.push(correction);
    }
    (kept, lost)
}

/// The line each correction stays on, by its place in the track; none when
/// its line is gone. It stays on the line that starts at the same time and
/// has the same words or also ends at the same time. A line takes one
/// correction in a language, the best fitting one.
fn places(tracks: &[SubtitleTrack], corrections: &[SubtitleCorrection]) -> Vec<Option<usize>> {
    let mut fits = Vec::new();
    for (index, correction) in corrections.iter().enumerate() {
        let under = correction.lies_on();
        let Some(track) = track(tracks, under) else {
            continue;
        };
        let from = correction.start_ms.saturating_sub(SAME_TIME_MS);
        let first = track.cues.partition_point(|cue| cue.start_ms < from);
        for (at, cue) in track.cues.iter().enumerate().skip(first) {
            if cue.start_ms > correction.start_ms + SAME_TIME_MS {
                break;
            }
            let same = same_words(&cue.text, &correction.original, under);
            if same || cue.end_ms.abs_diff(correction.end_ms) <= SAME_TIME_MS {
                let apart = cue.start_ms.abs_diff(correction.start_ms);
                fits.push((!same, apart, index, at));
            }
        }
    }
    fits.sort_unstable();
    let mut places = vec![None; corrections.len()];
    let mut taken = HashSet::new();
    for (_, _, index, at) in fits {
        let correction = &corrections[index];
        if places[index].is_none()
            && taken.insert((correction.language.as_str(), correction.added, at))
        {
            places[index] = Some(at);
        }
    }
    places
}

fn track<'a>(tracks: &'a [SubtitleTrack], language: &str) -> Option<&'a SubtitleTrack> {
    tracks
        .iter()
        .find(|track| track.language.as_deref() == Some(language))
}

fn track_mut<'a>(tracks: &'a mut [SubtitleTrack], language: &str) -> Option<&'a mut SubtitleTrack> {
    tracks
        .iter_mut()
        .find(|track| track.language.as_deref() == Some(language))
}

/// Whether two texts of a line differ only in where they break: sources
/// break the same line in different places.
fn same_words(left: &str, right: &str, language: &str) -> bool {
    left == right || one_line(left, language) == one_line(right, language)
}

fn one_line(text: &str, language: &str) -> String {
    let between = if language == JAPANESE { "" } else { " " };
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(between)
}

/// The text as the player typed it, without empty lines and controls.
fn plain_text(text: &str) -> String {
    text.lines()
        .map(|line| {
            let line = line
                .chars()
                .map(|c| if c.is_control() { ' ' } else { c })
                .collect::<String>();
            line.trim().to_owned()
        })
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::SubtitleOrigin;

    fn cue(start_ms: u64, end_ms: u64, text: &str) -> SubtitleCue {
        SubtitleCue {
            start_ms,
            end_ms,
            text: text.to_owned(),
            romaji: None,
            edited: false,
            untranslated: false,
        }
    }

    fn subtitles(language: &str, cues: Vec<SubtitleCue>) -> SubtitleTrack {
        SubtitleTrack {
            id: format!("made-{language}"),
            origin: SubtitleOrigin::Made,
            language: Some(language.to_owned()),
            label: language.to_owned(),
            cues,
        }
    }

    fn both() -> Vec<SubtitleTrack> {
        vec![
            subtitles(
                "ja",
                vec![
                    cue(0, 1_500, "一行目"),
                    cue(2_000, 4_000, "二行\n目です"),
                    cue(4_000, 5_000, "三行目"),
                ],
            ),
            subtitles(
                "en",
                vec![
                    cue(0, 1_500, "Line one"),
                    cue(2_000, 4_000, "This is\nline two"),
                    cue(4_000, 5_000, "Line three"),
                ],
            ),
        ]
    }

    fn path() -> RelativePath {
        RelativePath::parse("mp3/01.mp3").expect("path")
    }

    fn to(
        language: &str,
        start_ms: u64,
        was: Option<&str>,
        text: Option<&str>,
    ) -> SubtitleLineChange {
        SubtitleLineChange {
            language: language.to_owned(),
            start_ms,
            was: was.map(str::to_owned),
            text: text.map(str::to_owned),
        }
    }

    fn changed(
        read: &[SubtitleTrack],
        corrections: Vec<SubtitleCorrection>,
        changes: &[SubtitleLineChange],
    ) -> Vec<SubtitleCorrection> {
        change(read, &path(), corrections, changes).expect("change")
    }

    fn shown(read: &[SubtitleTrack], corrections: &[SubtitleCorrection]) -> Vec<SubtitleTrack> {
        let mut tracks = read.to_vec();
        apply(&mut tracks, corrections);
        tracks
    }

    fn texts(track: &SubtitleTrack) -> Vec<(&str, bool)> {
        track
            .cues
            .iter()
            .map(|cue| (cue.text.as_str(), cue.edited))
            .collect()
    }

    #[test]
    fn corrects_a_line_corrects_it_again_and_brings_the_original_back() {
        let read = both();
        let made = changed(
            &read,
            Vec::new(),
            &[
                to("ja", 2_000, Some("二行\n目です"), Some("  二行目だ \u{7}")),
                to(
                    "en",
                    2_000,
                    Some("This is\nline two"),
                    Some("Line two it is"),
                ),
            ],
        );
        assert_eq!(corrected_lines(&made), 1);
        assert_eq!(made[0].original, "二行\n目です");
        let now = shown(&read, &made);
        assert_eq!(
            texts(&now[0]),
            [("一行目", false), ("二行目だ", true), ("三行目", false)]
        );
        assert_eq!(
            texts(&now[1]),
            [
                ("Line one", false),
                ("Line two it is", true),
                ("Line three", false)
            ]
        );

        let again = changed(
            &read,
            made,
            &[to("en", 2_000, Some("Line two it is"), Some("Second line"))],
        );
        assert_eq!(again.len(), 2);
        assert_eq!(again[1].original, "This is\nline two");

        let undone = changed(
            &read,
            again,
            &[
                to("ja", 2_000, Some("二行目だ"), None),
                to("en", 2_000, Some("Second line"), None),
            ],
        );
        assert!(undone.is_empty());
    }

    #[test]
    fn a_text_that_says_the_same_as_the_original_is_no_correction() {
        let read = both();
        let same = to(
            "en",
            2_000,
            Some("This is\nline two"),
            Some("This is line two"),
        );
        assert!(changed(&read, Vec::new(), std::slice::from_ref(&same)).is_empty());
        let made = changed(
            &read,
            Vec::new(),
            &[to("en", 2_000, Some("This is\nline two"), Some("Other"))],
        );
        let back = to("en", 2_000, Some("Other"), Some("This is line two"));
        assert!(changed(&read, made, &[back]).is_empty());
    }

    #[test]
    fn refuses_a_line_that_is_not_there_an_emptied_text_and_other_languages() {
        let read = both();
        for bad in [
            to("ja", 2_001, Some("二行\n目です"), Some("x")),
            to("ja", 2_000, None, Some("x")),
            to("ja", 2_000, Some("二行\n目です"), Some("  ")),
            to("fr", 0, Some("Une"), Some("x")),
            to(
                "ja",
                0,
                Some("一行目"),
                Some(&"あ".repeat(LONGEST_TEXT + 1)),
            ),
        ] {
            assert!(change(&read, &path(), Vec::new(), &[bad]).is_err());
        }
    }

    #[test]
    fn english_translated_again_keeps_the_players_and_undo_brings_the_new_one() {
        let read = both();
        let made = changed(
            &read,
            Vec::new(),
            &[to("en", 0, Some("Line one"), Some("My line"))],
        );
        let mut again = both();
        for cue in &mut again[1].cues {
            cue.text = format!("New {}", cue.start_ms);
        }
        let now = shown(&again, &made);
        assert_eq!(texts(&now[0]), texts(&read[0]));
        assert_eq!(
            texts(&now[1]),
            [("My line", true), ("New 2000", false), ("New 4000", false)]
        );
        let undone = changed(&again, made, &[to("en", 0, Some("My line"), None)]);
        assert_eq!(texts(&shown(&again, &undone)[1])[0], ("New 0", false));
    }

    #[test]
    fn a_line_without_english_takes_one_and_the_others_stand_in_japanese() {
        let read = vec![both().remove(0)];
        let made = changed(
            &read,
            Vec::new(),
            &[to("en", 4_000, None, Some("Line three"))],
        );
        assert!(made[0].added);
        assert_eq!(made[0].original, "三行目");
        let now = shown(&read, &made);
        assert_eq!(now[1].language.as_deref(), Some("en"));
        assert_eq!(now[1].origin, SubtitleOrigin::Made);
        assert_eq!(
            texts(&now[1]),
            [
                ("一行目", false),
                ("二行\n目です", false),
                ("Line three", true)
            ]
        );
        assert_eq!(
            now[1]
                .cues
                .iter()
                .map(|cue| cue.untranslated)
                .collect::<Vec<_>>(),
            [true, true, false]
        );

        let emptied = to("en", 4_000, Some("Line three"), Some(""));
        assert!(changed(&read, made.clone(), &[emptied]).is_empty());

        // English that has a gap there, then English that has the line.
        let mut gap = both();
        gap[1].cues.pop();
        assert_eq!(
            texts(&shown(&gap, &made)[1]),
            [
                ("Line one", false),
                ("This is\nline two", false),
                ("Line three", true)
            ]
        );
        let mut there = both();
        there[1].cues[2] = cue(4_200, 5_000, "Third");
        let laid = shown(&there, &made);
        assert_eq!(texts(&laid[1])[2], ("Line three", true));
        assert_eq!(laid[1].cues[2].start_ms, 4_000);
        let undone = to("en", 4_000, Some("Line three"), None);
        assert!(changed(&there, made, &[undone]).is_empty());
    }

    #[test]
    fn english_that_stands_in_japanese_is_marked_and_takes_its_own_text() {
        let mut read = both();
        read[1].cues[1].text = "二行目です".to_owned();
        read[0].cues[2].text = "OK".to_owned();
        read[1].cues[2].text = "OK".to_owned();
        let plain = shown(&read, &[]);
        assert_eq!(
            plain[1]
                .cues
                .iter()
                .map(|cue| cue.untranslated)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        let japanese = to("ja", 2_000, Some("二行\n目です"), Some("二行目だ"));
        let made = changed(&read, Vec::new(), &[japanese]);
        assert_eq!(texts(&shown(&read, &made)[1])[1], ("二行目だ", false));
        let made = changed(&read, made, &[to("en", 2_000, None, Some("Line two"))]);
        let now = shown(&read, &made);
        assert_eq!(texts(&now[1])[1], ("Line two", true));
        assert_eq!(now[1].cues.len(), 3);
        assert!(!now[1].cues[1].untranslated);
    }

    fn moved(start_ms: u64, end_ms: u64, text: &str) -> Vec<SubtitleTrack> {
        vec![subtitles("ja", vec![cue(start_ms, end_ms, text)])]
    }

    fn one() -> SubtitleCorrection {
        SubtitleCorrection {
            relative_path: path(),
            language: "ja".to_owned(),
            start_ms: 10_000,
            end_ms: 12_000,
            original: "聞き違い".to_owned(),
            added: false,
            text: "正しい".to_owned(),
            unsettled: true,
        }
    }

    #[test]
    fn stays_on_the_line_of_the_same_time_with_the_same_words_or_the_same_end() {
        let kept = |start, end, text: &str| {
            let (kept, lost) = settle(&moved(start, end, text), vec![one()]);
            assert_eq!(kept.len() + lost.len(), 1);
            kept.len() == 1
        };
        assert!(kept(10_000, 12_000, "聞き違い"));
        assert!(kept(10_000, 12_000, "別の言葉"));
        assert!(kept(9_600, 12_400, "別の言葉"));
        assert!(kept(10_400, 15_000, "聞き\n違い"));
        assert!(!kept(9_599, 12_000, "聞き違い"));
        assert!(!kept(10_401, 12_000, "聞き違い"));
        assert!(!kept(10_000, 12_401, "別の言葉"));
        assert!(!kept(10_000, 11_599, "別の言葉"));
    }

    #[test]
    fn a_kept_correction_moves_to_its_new_line_and_one_already_said_goes() {
        let (kept, lost) = settle(&moved(10_300, 12_200, "別の言葉"), vec![one()]);
        assert!(lost.is_empty());
        assert_eq!(
            (kept[0].start_ms, kept[0].end_ms, kept[0].original.as_str()),
            (10_300, 12_200, "別の言葉")
        );
        assert_eq!(kept[0].text, "正しい");
        assert!(!kept[0].unsettled);

        let said = settle(&moved(10_300, 12_200, "正しい"), vec![one()]);
        assert_eq!(said, (Vec::new(), Vec::new()));
    }

    #[test]
    fn a_line_takes_the_correction_that_fits_it_best() {
        let read = vec![subtitles(
            "ja",
            vec![
                cue(10_000, 12_000, "聞き違い"),
                cue(10_300, 12_000, "重なる声"),
            ],
        )];
        let near = SubtitleCorrection {
            start_ms: 10_100,
            original: "重なる声".to_owned(),
            text: "重なる音".to_owned(),
            ..one()
        };
        assert_eq!(
            texts(&shown(&read, &[near.clone(), one()])[0]),
            [("正しい", true), ("重なる音", true)]
        );
        let (kept, lost) = settle(
            &moved(10_000, 12_000, "聞き違い"),
            vec![near.clone(), one()],
        );
        assert_eq!((kept.len(), lost), (1, vec![near]));
    }

    #[test]
    fn a_line_starting_where_another_does_keeps_its_own_correction() {
        let read = vec![subtitles(
            "ja",
            vec![cue(1_000, 2_000, "左の声"), cue(1_000, 2_000, "右の声")],
        )];
        let made = changed(
            &read,
            Vec::new(),
            &[to("ja", 1_000, Some("右の声"), Some("右"))],
        );
        let made = changed(&read, made, &[to("ja", 1_000, Some("左の声"), Some("左"))]);
        assert_eq!(texts(&shown(&read, &made)[0]), [("左", true), ("右", true)]);
        let made = changed(&read, made, &[to("ja", 1_000, Some("右"), None)]);
        assert_eq!(
            texts(&shown(&read, &made)[0]),
            [("左", true), ("右の声", false)]
        );
    }
}

//! The lines the launcher and the mini player exchange (ADR 0114): one JSON object per line,
//! tagged by `type`, field names in camelCase. Unknown fields are ignored; a line that is too
//! long, not UTF-8, not JSON, or of an unknown type is skipped. Bad numbers are not: seconds
//! below zero or not finite count as 0, and peaks are held between 0 and 1.

use std::io::{self, BufRead, Write};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const PROTOCOL: u32 = 2;
pub const MAX_LINE_BYTES: usize = 16 * 1024;
pub const MAX_TEXT_CHARS: usize = 300;
pub const MAX_PEAKS: usize = 256;

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum Incoming {
    Hello(Hello),
    Track(Track),
    Playback(Playback),
    Line(SubtitleLine),
    Waveform(Waveform),
    Captions(Captions),
    Place(Point),
    Quit,
    #[serde(other)]
    Unknown,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hello {
    pub protocol: u32,
    pub labels: Labels,
    pub place: Option<Point>,
    pub accent: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Labels {
    pub title: String,
    pub previous: String,
    pub play: String,
    pub pause: String,
    pub next: String,
    pub restore: String,
    pub close: String,
    pub seek: String,
}

impl Default for Labels {
    fn default() -> Self {
        Self {
            title: "Mini player".into(),
            previous: "Previous track".into(),
            play: "Play".into(),
            pause: "Pause".into(),
            next: "Next track".into(),
            restore: "Show the launcher".into(),
            close: "Close the mini player".into(),
            seek: "Seek".into(),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Track {
    pub work_title: String,
    pub track_title: String,
    pub track_number: Option<u32>,
    pub track_count: Option<u32>,
    pub cover: Option<PathBuf>,
    pub duration: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Playback {
    pub playing: bool,
    pub position: f64,
    pub duration: Option<f64>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleLine {
    pub japanese: Option<String>,
    pub romaji: Option<String>,
    pub english: Option<String>,
}

/// `peaks` empty or missing clears the waveform.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Waveform {
    pub peaks: Vec<f64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Captions {
    pub on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Point {
    pub x: i32,
    pub y: i32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Command {
    PlayPause,
    Previous,
    Next,
    Restore,
    Close,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum Outgoing {
    Ready {
        program: &'static str,
        version: &'static str,
        protocol: u32,
        japanese_font: bool,
    },
    Unsupported {
        protocol: u32,
    },
    Command {
        name: Command,
    },
    Seek {
        position: f64,
    },
    Moved {
        x: i32,
        y: i32,
    },
}

#[derive(Debug, PartialEq, Eq)]
pub enum Skip {
    TooLong,
    NotUtf8,
    Invalid { column: usize },
    UnknownType,
}

#[derive(Debug, PartialEq)]
pub enum Read {
    Line(String),
    Skipped(Skip),
    End,
}

/// Reads one line of at most `MAX_LINE_BYTES` without holding more than that in memory: the
/// rest of a longer line is read past and the line is reported as skipped.
pub fn read_line(input: &mut impl BufRead, buffer: &mut Vec<u8>) -> io::Result<Read> {
    buffer.clear();
    let mut too_long = false;
    let mut seen = false;
    loop {
        let available = match input.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            if !seen {
                return Ok(Read::End);
            }
            break;
        }
        seen = true;
        let newline = available.iter().position(|byte| *byte == b'\n');
        let chunk = &available[..newline.unwrap_or(available.len())];
        if !too_long {
            if buffer.len() + chunk.len() > MAX_LINE_BYTES {
                too_long = true;
                buffer.clear();
            } else {
                buffer.extend_from_slice(chunk);
            }
        }
        let used = newline.map_or(available.len(), |index| index + 1);
        input.consume(used);
        if newline.is_some() {
            break;
        }
    }
    if too_long {
        return Ok(Read::Skipped(Skip::TooLong));
    }
    if buffer.last() == Some(&b'\r') {
        buffer.pop();
    }
    match std::str::from_utf8(buffer) {
        Ok(text) => Ok(Read::Line(text.to_owned())),
        Err(_) => Ok(Read::Skipped(Skip::NotUtf8)),
    }
}

/// `Ok(None)` for a blank line.
pub fn parse(line: &str) -> Result<Option<Incoming>, Skip> {
    if line.trim().is_empty() {
        return Ok(None);
    }
    match serde_json::from_str::<Incoming>(line) {
        Ok(Incoming::Unknown) => Err(Skip::UnknownType),
        Ok(message) => Ok(Some(message.cleaned())),
        Err(error) => Err(Skip::Invalid {
            column: error.column(),
        }),
    }
}

impl Incoming {
    fn cleaned(self) -> Self {
        match self {
            Self::Hello(mut hello) => {
                hello.labels = hello.labels.cleaned();
                Self::Hello(hello)
            }
            Self::Track(track) => Self::Track(Track {
                work_title: clean_text(&track.work_title),
                track_title: clean_text(&track.track_title),
                duration: track.duration.map(clean_seconds),
                ..track
            }),
            Self::Playback(playback) => Self::Playback(Playback {
                playing: playback.playing,
                position: clean_seconds(playback.position),
                duration: playback.duration.map(clean_seconds),
            }),
            Self::Line(line) => Self::Line(SubtitleLine {
                japanese: clean_row(line.japanese),
                romaji: clean_row(line.romaji),
                english: clean_row(line.english),
            }),
            Self::Waveform(waveform) => Self::Waveform(Waveform {
                peaks: clean_peaks(waveform.peaks),
            }),
            other => other,
        }
    }
}

impl Labels {
    fn cleaned(self) -> Self {
        let defaults = Self::default();
        let pick = |given: String, default: String| {
            let given = clean_text(&given);
            if given.is_empty() { default } else { given }
        };
        Self {
            title: pick(self.title, defaults.title),
            previous: pick(self.previous, defaults.previous),
            play: pick(self.play, defaults.play),
            pause: pick(self.pause, defaults.pause),
            next: pick(self.next, defaults.next),
            restore: pick(self.restore, defaults.restore),
            close: pick(self.close, defaults.close),
            seek: pick(self.seek, defaults.seek),
        }
    }
}

fn clean_row(row: Option<String>) -> Option<String> {
    row.map(|text| clean_text(&text))
        .filter(|text| !text.is_empty())
}

/// Each peak held between 0 and 1 (below zero or not finite is 0); more than `MAX_PEAKS` are
/// reduced to that many by the highest peak of each group.
fn clean_peaks(peaks: Vec<f64>) -> Vec<f64> {
    let held: Vec<f64> = peaks
        .into_iter()
        .map(|peak| {
            if peak.is_finite() && peak > 0.0 {
                peak.min(1.0)
            } else {
                0.0
            }
        })
        .collect();
    reduce_peaks(&held, MAX_PEAKS)
}

/// At most `count` peaks, each the highest of its group, so that no loud moment is lost.
pub fn reduce_peaks(peaks: &[f64], count: usize) -> Vec<f64> {
    if peaks.len() <= count {
        return peaks.to_vec();
    }
    (0..count)
        .map(|group| {
            let start = group * peaks.len() / count;
            let end = ((group + 1) * peaks.len() / count).max(start + 1);
            peaks[start..end].iter().copied().fold(0.0, f64::max)
        })
        .collect()
}

fn clean_seconds(seconds: f64) -> f64 {
    if seconds.is_finite() && seconds > 0.0 {
        seconds
    } else {
        0.0
    }
}

/// Plain text for one row: control characters become spaces, runs of spaces collapse,
/// invisible direction and joiner marks are dropped (they could reorder what a row shows), and
/// the text is cut at `MAX_TEXT_CHARS`.
pub fn clean_text(text: &str) -> String {
    let mut cleaned = String::with_capacity(text.len().min(MAX_TEXT_CHARS * 4));
    let mut count = 0;
    let mut after_space = true;
    for character in text.chars() {
        if is_invisible_mark(character) {
            continue;
        }
        let character = if character.is_control() {
            ' '
        } else {
            character
        };
        if character == ' ' {
            if after_space {
                continue;
            }
            after_space = true;
        } else {
            after_space = false;
        }
        if count == MAX_TEXT_CHARS {
            break;
        }
        cleaned.push(character);
        count += 1;
    }
    let kept = cleaned.trim_end().len();
    cleaned.truncate(kept);
    cleaned
}

fn is_invisible_mark(character: char) -> bool {
    matches!(
        character,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{FEFF}'
    )
}

pub fn encode(message: &Outgoing) -> String {
    serde_json::to_string(message).expect("outgoing messages hold only strings and numbers")
}

/// Writes one line to the launcher. A closed stdout is not an error here: the launcher has gone
/// and stdin ends next, which ends the program.
pub fn send(message: &Outgoing) {
    let line = encode(message);
    let mut stdout = io::stdout().lock();
    let _ = writeln!(stdout, "{line}");
    let _ = stdout.flush();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn lines(input: &[u8]) -> Vec<Read> {
        let mut reader = Cursor::new(input.to_vec());
        let mut buffer = Vec::new();
        let mut out = Vec::new();
        loop {
            let read = read_line(&mut reader, &mut buffer).unwrap();
            let end = read == Read::End;
            out.push(read);
            if end {
                return out;
            }
        }
    }

    #[test]
    fn reads_lines_and_ends() {
        assert_eq!(
            lines(b"one\r\ntwo\nthree"),
            vec![
                Read::Line("one".into()),
                Read::Line("two".into()),
                Read::Line("three".into()),
                Read::End
            ]
        );
    }

    #[test]
    fn skips_a_line_over_the_cap_and_keeps_reading() {
        let mut input = vec![b'x'; MAX_LINE_BYTES + 1];
        input.extend_from_slice(b"\nnext\n");
        assert_eq!(
            lines(&input),
            vec![
                Read::Skipped(Skip::TooLong),
                Read::Line("next".into()),
                Read::End
            ]
        );
        let mut exact = vec![b'y'; MAX_LINE_BYTES];
        exact.push(b'\n');
        assert!(matches!(&lines(&exact)[0], Read::Line(line) if line.len() == MAX_LINE_BYTES));
    }

    #[test]
    fn skips_a_line_that_is_not_utf8() {
        assert_eq!(
            lines(b"\xff\xfe\nok\n"),
            vec![
                Read::Skipped(Skip::NotUtf8),
                Read::Line("ok".into()),
                Read::End
            ]
        );
    }

    #[test]
    fn parses_every_message() {
        let hello = parse(r##"{"type":"hello","protocol":2,"labels":{"play":"Wiedergabe"},"place":{"x":-20,"y":40},"accent":"#30c060"}"##)
            .unwrap()
            .unwrap();
        let Incoming::Hello(hello) = hello else {
            panic!("not a hello: {hello:?}");
        };
        assert_eq!(hello.protocol, 2);
        assert_eq!(hello.labels.play, "Wiedergabe");
        assert_eq!(hello.labels.pause, "Pause");
        assert_eq!(hello.place, Some(Point { x: -20, y: 40 }));
        assert_eq!(hello.accent.as_deref(), Some("#30c060"));

        assert_eq!(
            parse(
                r#"{"type":"track","workTitle":"Sample work","trackTitle":"Rain","trackNumber":3,"trackCount":12,"cover":"/covers/a.png","duration":180.5}"#
            ),
            Ok(Some(Incoming::Track(Track {
                work_title: "Sample work".into(),
                track_title: "Rain".into(),
                track_number: Some(3),
                track_count: Some(12),
                cover: Some(PathBuf::from("/covers/a.png")),
                duration: Some(180.5),
            })))
        );
        assert_eq!(
            parse(r#"{"type":"playback","playing":true,"position":12.5}"#),
            Ok(Some(Incoming::Playback(Playback {
                playing: true,
                position: 12.5,
                duration: None
            })))
        );
        assert_eq!(
            parse(r#"{"type":"line","japanese":"雨の音","english":"  "}"#),
            Ok(Some(Incoming::Line(SubtitleLine {
                japanese: Some("雨の音".into()),
                romaji: None,
                english: None
            })))
        );
        assert_eq!(
            parse(r#"{"type":"place","x":10,"y":20}"#),
            Ok(Some(Incoming::Place(Point { x: 10, y: 20 })))
        );
        assert_eq!(parse(r#"{"type":"quit"}"#), Ok(Some(Incoming::Quit)));
        assert_eq!(
            parse(r#"{"type":"waveform","peaks":[0,0.5,1]}"#),
            Ok(Some(Incoming::Waveform(Waveform {
                peaks: vec![0.0, 0.5, 1.0]
            })))
        );
        assert_eq!(
            parse(r#"{"type":"captions","on":true}"#),
            Ok(Some(Incoming::Captions(Captions { on: true })))
        );
    }

    #[test]
    fn a_bare_waveform_or_captions_message_clears_or_turns_off() {
        assert_eq!(
            parse(r#"{"type":"waveform"}"#),
            Ok(Some(Incoming::Waveform(Waveform::default())))
        );
        assert_eq!(
            parse(r#"{"type":"waveform","peaks":[]}"#),
            Ok(Some(Incoming::Waveform(Waveform::default())))
        );
        assert_eq!(
            parse(r#"{"type":"captions"}"#),
            Ok(Some(Incoming::Captions(Captions { on: false })))
        );
        assert!(matches!(
            parse(r#"{"type":"captions","on":"yes"}"#),
            Err(Skip::Invalid { .. })
        ));
    }

    #[test]
    fn peaks_are_held_between_zero_and_one() {
        let Ok(Some(Incoming::Waveform(waveform))) =
            parse(r#"{"type":"waveform","peaks":[-0.5,0.25,1.5,1e300,-1e300,0]}"#)
        else {
            panic!("not a waveform");
        };
        assert_eq!(waveform.peaks, vec![0.0, 0.25, 1.0, 1.0, 0.0, 0.0]);
        for broken in [
            r#"{"type":"waveform","peaks":[0.5,null]}"#,
            r#"{"type":"waveform","peaks":["0.5"]}"#,
            r#"{"type":"waveform","peaks":0.5}"#,
            r#"{"type":"waveform","peaks":[1e999]}"#,
        ] {
            assert!(
                matches!(parse(broken), Err(Skip::Invalid { .. })),
                "{broken}"
            );
        }
    }

    #[test]
    fn more_peaks_than_the_cap_keep_the_highest_of_each_group() {
        let many: Vec<String> = (0..1000)
            .map(|index| {
                if index == 999 {
                    "1".into()
                } else {
                    "0.1".into()
                }
            })
            .collect();
        let line = format!(r#"{{"type":"waveform","peaks":[{}]}}"#, many.join(","));
        let Ok(Some(Incoming::Waveform(waveform))) = parse(&line) else {
            panic!("not a waveform");
        };
        assert_eq!(waveform.peaks.len(), MAX_PEAKS);
        assert_eq!(waveform.peaks[MAX_PEAKS - 1], 1.0);
        assert!(
            waveform.peaks[..MAX_PEAKS - 1]
                .iter()
                .all(|peak| *peak == 0.1)
        );
        assert_eq!(reduce_peaks(&[0.2, 0.9, 0.1], 5), vec![0.2, 0.9, 0.1]);
        assert_eq!(reduce_peaks(&[0.2, 0.9, 0.1, 0.4], 2), vec![0.9, 0.4]);
        assert_eq!(reduce_peaks(&[0.3, 0.1, 0.8], 2), vec![0.3, 0.8]);
    }

    #[test]
    fn ignores_unknown_fields() {
        assert_eq!(
            parse(r#"{"type":"quit","reason":"later"}"#),
            Ok(Some(Incoming::Quit))
        );
        assert_eq!(
            parse(
                r#"{"type":"playback","playing":false,"position":1,"rate":1.5,"extra":{"a":[1]}}"#
            ),
            Ok(Some(Incoming::Playback(Playback {
                playing: false,
                position: 1.0,
                duration: None
            })))
        );
    }

    #[test]
    fn skips_unknown_types_and_broken_lines() {
        assert_eq!(
            parse(r#"{"type":"volume","level":3}"#),
            Err(Skip::UnknownType)
        );
        assert!(matches!(parse("{not json"), Err(Skip::Invalid { .. })));
        assert!(matches!(
            parse(r#"{"protocol":1}"#),
            Err(Skip::Invalid { .. })
        ));
        assert!(matches!(
            parse(r#"{"type":"place","x":1.5,"y":2}"#),
            Err(Skip::Invalid { .. })
        ));
        assert!(matches!(
            parse(r#"{"type":"place"}"#),
            Err(Skip::Invalid { .. })
        ));
        assert_eq!(parse("   "), Ok(None));
    }

    #[test]
    fn cleans_text_into_one_plain_row() {
        assert_eq!(clean_text("  a\tb\n\nc  "), "a b c");
        assert_eq!(clean_text("left\u{202E}right\u{200B}"), "leftright");
        assert_eq!(clean_text("<b>bold</b> &amp;"), "<b>bold</b> &amp;");
        assert_eq!(clean_text("今日は　雨"), "今日は　雨");
        let long: String = "あ".repeat(MAX_TEXT_CHARS + 50);
        assert_eq!(clean_text(&long).chars().count(), MAX_TEXT_CHARS);
    }

    #[test]
    fn cleans_numbers_and_empty_labels() {
        let Ok(Some(Incoming::Playback(playback))) =
            parse(r#"{"type":"playback","playing":true,"position":-4,"duration":0}"#)
        else {
            panic!("not a playback");
        };
        assert_eq!(playback.position, 0.0);
        assert_eq!(playback.duration, Some(0.0));
        let Ok(Some(Incoming::Hello(hello))) =
            parse(r#"{"type":"hello","protocol":2,"labels":{"next":" \n "}}"#)
        else {
            panic!("not a hello");
        };
        assert_eq!(hello.labels.next, "Next track");
    }

    #[test]
    fn encodes_outgoing_lines() {
        assert_eq!(
            encode(&Outgoing::Command {
                name: Command::PlayPause
            }),
            r#"{"type":"command","name":"playPause"}"#
        );
        assert_eq!(
            encode(&Outgoing::Moved { x: -5, y: 700 }),
            r#"{"type":"moved","x":-5,"y":700}"#
        );
        assert_eq!(
            encode(&Outgoing::Seek { position: 90.25 }),
            r#"{"type":"seek","position":90.25}"#
        );
        assert_eq!(
            encode(&Outgoing::Ready {
                program: "dla-miniplayer",
                version: "0.1.0",
                protocol: PROTOCOL,
                japanese_font: true,
            }),
            r#"{"type":"ready","program":"dla-miniplayer","version":"0.1.0","protocol":2,"japaneseFont":true}"#
        );
        assert_eq!(
            encode(&Outgoing::Unsupported { protocol: PROTOCOL }),
            r#"{"type":"unsupported","protocol":2}"#
        );
    }
}

use crate::layout::fit_text;
use crate::protocol::{Incoming, Labels, SubtitleLine, Track};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub labels: Labels,
    pub track: Track,
    pub playing: bool,
    pub position: f64,
    pub duration: f64,
    pub line: SubtitleLine,
    pub peaks: Vec<f64>,
    pub captions: bool,
}

/// The two lines beside the cover: what plays, then where it comes from, the work and the track
/// number, either of them empty when it is not known or already the title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Heading {
    pub title: String,
    pub work: String,
    pub number: String,
}

impl Heading {
    /// The second line: "work · 3 / 5", the work cut with "…" until `fits` takes the line, so
    /// that a long name never hides the number.
    pub fn source(&self, fits: impl Fn(&str) -> bool) -> String {
        let line = |work: &str| {
            if work.is_empty() || self.number.is_empty() {
                format!("{work}{}", self.number)
            } else {
                format!("{work} · {}", self.number)
            }
        };
        line(&fit_text(&self.work, 1, |work| {
            if fits(&line(work)) { 1 } else { 2 }
        }))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Script {
    Japanese,
    Romaji,
    English,
}

impl Player {
    /// A new track clears the line, the position and the waveform; captions stay as last told,
    /// so that the deck does not close and open again between tracks.
    pub fn apply(&mut self, message: Incoming) {
        match message {
            Incoming::Hello(hello) => self.labels = hello.labels,
            Incoming::Track(track) => {
                self.duration = track.duration.unwrap_or(0.0);
                self.position = 0.0;
                self.line = SubtitleLine::default();
                self.peaks.clear();
                self.track = track;
            }
            Incoming::Playback(playback) => {
                self.playing = playback.playing;
                self.position = playback.position;
                if let Some(duration) = playback.duration {
                    self.duration = duration;
                }
            }
            Incoming::Line(line) => self.line = line,
            Incoming::Waveform(waveform) => self.peaks = waveform.peaks,
            Incoming::Captions(captions) => self.captions = captions.on,
            Incoming::Place(_) | Incoming::Quit | Incoming::Unknown => {}
        }
    }

    pub fn progress(&self) -> f32 {
        if self.duration > 0.0 {
            (self.position / self.duration).clamp(0.0, 1.0) as f32
        } else {
            0.0
        }
    }

    /// The position a press at `fraction` of the waveform asks for, or `None` while the length
    /// is unknown.
    pub fn seek_to(&mut self, fraction: f32) -> Option<f64> {
        if self.duration <= 0.0 || !fraction.is_finite() {
            return None;
        }
        let position = self.duration * f64::from(fraction.clamp(0.0, 1.0));
        self.position = position;
        Some(position)
    }

    pub fn elapsed(&self) -> String {
        clock(self.position)
    }

    pub fn total(&self) -> String {
        if self.duration > 0.0 {
            clock(self.duration)
        } else {
            String::new()
        }
    }

    /// The track's title over "work · 3 / 5". Text in Japanese script is left out when no
    /// Japanese font is installed, so the bar never shows boxes: the work, the track number or
    /// the bar's own name then takes the title's place.
    pub fn heading(&self, japanese_font: bool) -> Heading {
        let readable = |text: &str| {
            (!text.is_empty() && (japanese_font || !has_japanese_script(text)))
                .then(|| text.to_owned())
        };
        let number = self.track_number();
        let work = readable(&self.track.work_title);
        match (readable(&self.track.track_title), work) {
            (Some(title), work) => Heading {
                title,
                work: work.unwrap_or_default(),
                number: number.unwrap_or_default(),
            },
            (None, Some(work)) => Heading {
                title: work,
                work: String::new(),
                number: number.unwrap_or_default(),
            },
            (None, None) => Heading {
                title: number.unwrap_or_else(|| self.labels.title.clone()),
                ..Heading::default()
            },
        }
    }

    /// The subtitle line's rows for the deck, in its order, without the ones the installed fonts
    /// cannot draw.
    pub fn deck(&self, japanese_font: bool) -> Vec<(Script, String)> {
        [
            (Script::Japanese, &self.line.japanese),
            (Script::Romaji, &self.line.romaji),
            (Script::English, &self.line.english),
        ]
        .into_iter()
        .filter_map(|(script, text)| {
            text.as_deref()
                .filter(|text| japanese_font || !has_japanese_script(text))
                .map(|text| (script, text.to_owned()))
        })
        .collect()
    }

    fn track_number(&self) -> Option<String> {
        match (self.track.track_number, self.track.track_count) {
            (Some(number), Some(count)) => Some(format!("{number} / {count}")),
            (Some(number), None) => Some(number.to_string()),
            _ => None,
        }
    }
}

pub fn clock(seconds: f64) -> String {
    let total = if seconds.is_finite() && seconds > 0.0 {
        seconds.floor() as u64
    } else {
        0
    };
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

/// Kana, kanji, CJK punctuation and full-width forms: what a Latin font draws as boxes.
pub fn has_japanese_script(text: &str) -> bool {
    text.chars().any(|character| {
        matches!(
            character,
            '\u{3000}'..='\u{30FF}'
                | '\u{31F0}'..='\u{31FF}'
                | '\u{3400}'..='\u{4DBF}'
                | '\u{4E00}'..='\u{9FFF}'
                | '\u{F900}'..='\u{FAFF}'
                | '\u{FF00}'..='\u{FFEF}'
                | '\u{20000}'..='\u{3FFFF}'
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{Captions, Hello, Playback, Waveform};

    fn player() -> Player {
        let mut player = Player::default();
        player.apply(Incoming::Track(Track {
            work_title: "Sample work 雨".into(),
            track_title: "Rain at night".into(),
            track_number: Some(3),
            track_count: Some(12),
            cover: None,
            duration: Some(200.0),
        }));
        player
    }

    #[test]
    fn the_heading_is_the_track_over_the_work_and_number() {
        let player = player();
        assert_eq!(
            player.heading(true),
            Heading {
                title: "Rain at night".into(),
                work: "Sample work 雨".into(),
                number: "3 / 12".into(),
            }
        );
        assert_eq!(
            player.heading(false),
            Heading {
                title: "Rain at night".into(),
                work: String::new(),
                number: "3 / 12".into(),
            }
        );
    }

    #[test]
    fn a_long_work_name_is_cut_and_the_number_stays() {
        let mut heading = player().heading(true);
        let forty = |line: &str| line.chars().count() <= 40;
        assert_eq!(heading.source(forty), "Sample work 雨 · 3 / 12");
        heading.work = "A made-up work with a name far longer than its line".into();
        let line = heading.source(forty);
        assert_eq!(line, "A made-up work with a name far… · 3 / 12");
        assert_eq!(line.chars().count(), 40);
        heading.work = "雨の夜の長い長い作り物の作品名".repeat(4);
        let line = heading.source(forty);
        assert!(line.ends_with("… · 3 / 12"), "{line}");
        assert_eq!(line.chars().count(), 40);
        assert_eq!(heading.source(|_| false), "… · 3 / 12");
        heading.number.clear();
        assert!(heading.source(forty).ends_with('…'));
        heading.work.clear();
        assert_eq!(heading.source(forty), "");
        heading.number = "3 / 12".into();
        assert_eq!(heading.source(forty), "3 / 12");
    }

    #[test]
    fn a_title_the_fonts_cannot_draw_gives_way() {
        let mut player = player();
        player.track.track_title = "雨の夜".into();
        player.track.work_title = "Sample work".into();
        assert_eq!(
            player.heading(false),
            Heading {
                title: "Sample work".into(),
                work: String::new(),
                number: "3 / 12".into(),
            }
        );
        player.track.work_title = "雨".into();
        assert_eq!(
            player.heading(false),
            Heading {
                title: "3 / 12".into(),
                ..Heading::default()
            }
        );
        player.track.track_number = None;
        assert_eq!(player.heading(false).title, "Mini player");
    }

    #[test]
    fn the_deck_keeps_the_rows_the_fonts_can_draw() {
        let mut player = player();
        player.apply(Incoming::Line(SubtitleLine {
            japanese: Some("雨の音が聞こえる？".into()),
            romaji: Some("Ame no oto ga kikoeru?".into()),
            english: Some("Can you hear the rain?".into()),
        }));
        assert_eq!(
            player.deck(true),
            vec![
                (Script::Japanese, "雨の音が聞こえる？".into()),
                (Script::Romaji, "Ame no oto ga kikoeru?".into()),
                (Script::English, "Can you hear the rain?".into()),
            ]
        );
        assert_eq!(
            player.deck(false),
            vec![
                (Script::Romaji, "Ame no oto ga kikoeru?".into()),
                (Script::English, "Can you hear the rain?".into()),
            ]
        );
    }

    #[test]
    fn times_show_the_length_only_when_known() {
        let mut player = player();
        player.apply(Incoming::Playback(Playback {
            playing: true,
            position: 83.9,
            duration: None,
        }));
        assert_eq!(
            (player.elapsed(), player.total()),
            ("1:23".into(), "3:20".into())
        );
        player.duration = 0.0;
        assert_eq!(player.total(), "");
    }

    #[test]
    fn waveform_and_captions_follow_their_messages() {
        let mut player = player();
        assert!(!player.captions);
        player.apply(Incoming::Waveform(Waveform {
            peaks: vec![0.1, 0.9],
        }));
        player.apply(Incoming::Captions(Captions { on: true }));
        assert_eq!(player.peaks, vec![0.1, 0.9]);
        assert!(player.captions);
        player.apply(Incoming::Track(Track::default()));
        assert!(player.peaks.is_empty());
        assert!(player.captions);
        player.apply(Incoming::Waveform(Waveform { peaks: vec![0.5] }));
        player.apply(Incoming::Waveform(Waveform::default()));
        assert!(player.peaks.is_empty());
        player.apply(Incoming::Captions(Captions { on: false }));
        assert!(!player.captions);
    }

    #[test]
    fn a_new_track_clears_the_line_and_the_position() {
        let mut player = player();
        player.apply(Incoming::Playback(Playback {
            playing: true,
            position: 50.0,
            duration: Some(210.0),
        }));
        player.apply(Incoming::Line(SubtitleLine {
            english: Some("Hello".into()),
            ..SubtitleLine::default()
        }));
        player.apply(Incoming::Track(Track {
            track_title: "Next".into(),
            ..Track::default()
        }));
        assert_eq!(player.position, 0.0);
        assert_eq!(player.duration, 0.0);
        assert_eq!(player.line, SubtitleLine::default());
        assert!(player.playing);
    }

    #[test]
    fn progress_and_seek_follow_the_length() {
        let mut player = player();
        player.apply(Incoming::Playback(Playback {
            playing: true,
            position: 50.0,
            duration: None,
        }));
        assert_eq!(player.progress(), 0.25);
        assert_eq!(player.seek_to(0.5), Some(100.0));
        assert_eq!(player.progress(), 0.5);
        assert_eq!(player.seek_to(1.7), Some(200.0));
        assert_eq!(player.seek_to(f32::NAN), None);
        player.duration = 0.0;
        assert_eq!(player.progress(), 0.0);
        assert_eq!(player.seek_to(0.5), None);
    }

    #[test]
    fn hello_replaces_the_labels() {
        let mut player = Player::default();
        let labels = Labels {
            play: "再生".into(),
            ..Labels::default()
        };
        player.apply(Incoming::Hello(Hello {
            protocol: 2,
            labels: labels.clone(),
            place: None,
            accent: None,
        }));
        assert_eq!(player.labels, labels);
    }

    #[test]
    fn clock_reads_minutes_and_hours() {
        assert_eq!(clock(0.0), "0:00");
        assert_eq!(clock(59.99), "0:59");
        assert_eq!(clock(61.0), "1:01");
        assert_eq!(clock(3725.0), "1:02:05");
        assert_eq!(clock(f64::INFINITY), "0:00");
        assert_eq!(clock(-3.0), "0:00");
    }

    #[test]
    fn japanese_script_is_found() {
        assert!(has_japanese_script("ひらがな"));
        assert!(has_japanese_script("カタカナ"));
        assert!(has_japanese_script("漢字"));
        assert!(has_japanese_script("ＡＢＣ"));
        assert!(has_japanese_script("Rain、"));
        assert!(!has_japanese_script("Kyō wa yukkuri yasunde ne."));
        assert!(!has_japanese_script("Ünïcödé — “quotes” …"));
    }
}

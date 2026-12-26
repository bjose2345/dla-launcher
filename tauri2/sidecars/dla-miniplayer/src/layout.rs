//! Look B's measures in logical pixels, and the rules that place things in them: the deck's
//! height for a line, the bars that fit the waveform row, text cut to its lines, the title's
//! scroll.

use std::time::Duration;

use crate::protocol::reduce_peaks;
use crate::state::Script;

pub const WIDTH: f32 = 470.;
pub const RADIUS: f32 = 12.;
pub const PAD_X: f32 = 10.;
pub const PAD_TOP: f32 = 8.;
pub const PAD_BOTTOM: f32 = 8.;

pub const COVER: f32 = 48.;
pub const COVER_RADIUS: f32 = 8.;
pub const COVER_GAP: f32 = 10.;
pub const TITLE_GAP: f32 = 10.;
pub const TITLE_SIZE: f32 = 14.;
pub const TITLE_LINE: f32 = 18.;
pub const SOURCE_SIZE: f32 = 12.;
pub const SOURCE_LINE: f32 = 16.;

pub const BUTTON: f32 = 28.;
pub const PLAY_BUTTON: f32 = 30.;
pub const SMALL_BUTTON: f32 = 24.;
pub const ICON: f32 = 14.;
pub const SMALL_ICON: f32 = 12.;
pub const BUTTON_GAP: f32 = 2.;
pub const GROUP_GAP: f32 = 8.;
pub const BUTTONS: f32 =
    BUTTON + BUTTON_GAP + PLAY_BUTTON + BUTTON_GAP + BUTTON + GROUP_GAP + SMALL_BUTTON * 2.;
pub const TITLE_WIDTH: f32 = WIDTH - 2. * PAD_X - COVER - COVER_GAP - TITLE_GAP - BUTTONS;

pub const ROW_GAP: f32 = 6.;
pub const WAVE_ROW: f32 = 24.;
pub const TIME_WIDTH: f32 = 40.;
pub const TIME_GAP: f32 = 8.;
pub const TIME_SIZE: f32 = 11.;
pub const BARS_LEFT: f32 = PAD_X + TIME_WIDTH + TIME_GAP;
pub const BARS_WIDTH: f32 = WIDTH - 2. * BARS_LEFT;
pub const BAR_GAP: f32 = 2.;
pub const THINNEST_BAR: f32 = 1.;
pub const MAX_BARS: usize = ((BARS_WIDTH + BAR_GAP) / (THINNEST_BAR + BAR_GAP)) as usize;
pub const TALLEST_BAR: f32 = 22.;
pub const LOWEST_BAR: f32 = 2.;
pub const PROGRESS_LINE: f32 = 3.;

pub const SHORT_HEIGHT: f32 = PAD_TOP + COVER + ROW_GAP + WAVE_ROW + PAD_BOTTOM;

pub const DECK_MARGIN: f32 = 6.;
pub const DECK_RULE: f32 = 1.;
pub const DECK_PAD_X: f32 = 12.;
pub const DECK_WIDTH: f32 = WIDTH - 2. * DECK_PAD_X;
pub const DECK_ROW_GAP: f32 = 2.;
pub const DECK_LINES: usize = 2;
/// Above the deck's text: a margin, the rule and a margin.
pub const DECK_TOP: f32 = DECK_MARGIN + DECK_RULE + DECK_MARGIN;
/// The tallest the bar gets: every script at its two lines.
pub const TALL_HEIGHT: f32 = SHORT_HEIGHT
    + DECK_TOP
    + deck_text(&[
        (Script::Japanese, DECK_LINES),
        (Script::Romaji, DECK_LINES),
        (Script::English, DECK_LINES),
    ]);

/// Size and line height of each script in the deck.
pub const fn type_of(script: Script) -> (f32, f32) {
    match script {
        Script::Japanese => (15., 19.),
        Script::Romaji => (12.5, 15.),
        Script::English => (13., 16.),
    }
}

/// The rows of a line in the deck: each script at the lines it takes, one or two (beyond two a
/// script ends in "…"), with a gap between scripts.
pub const fn deck_text(rows: &[(Script, usize)]) -> f32 {
    let mut height = 0.;
    let mut index = 0;
    while index < rows.len() {
        let (script, lines) = rows[index];
        let lines = if lines < 1 {
            1
        } else if lines > DECK_LINES {
            DECK_LINES
        } else {
            lines
        };
        if index > 0 {
            height += DECK_ROW_GAP;
        }
        height += type_of(script).1 * lines as f32;
        index += 1;
    }
    height
}

/// How much taller than the short bar the deck makes it for a line's rows; nothing for a line
/// without rows.
pub const fn deck_extra(rows: &[(Script, usize)]) -> f32 {
    if rows.is_empty() {
        0.
    } else {
        DECK_TOP + deck_text(rows)
    }
}

pub fn wave_fraction(x: f32) -> f32 {
    ((x - BARS_LEFT) / BARS_WIDTH).clamp(0., 1.)
}

/// The peaks as bars no thinner than `THINNEST_BAR`.
pub fn bars(peaks: &[f64]) -> Vec<f32> {
    reduce_peaks(peaks, MAX_BARS)
        .into_iter()
        .map(|peak| peak as f32)
        .collect()
}

pub fn bar_count(peaks: usize) -> usize {
    peaks.min(MAX_BARS)
}

/// How many of `count` bars are drawn as played: those whose middle the position has passed.
pub fn played_bars(progress: f32, count: usize) -> usize {
    (0..count)
        .take_while(|index| (*index as f32 + 0.5) / count as f32 <= progress)
        .count()
}

/// What a position changes on screen at `scale`: the played bars, or without a waveform the
/// played line's length in device pixels. A position that leaves it alike needs no frame.
pub fn played_step(progress: f32, count: usize, scale: f32) -> usize {
    if count == 0 {
        (progress.clamp(0., 1.) * BARS_WIDTH * scale).round() as usize
    } else {
        played_bars(progress, count)
    }
}

pub fn bar_width(count: usize) -> f32 {
    let count = count.max(1) as f32;
    (BARS_WIDTH - BAR_GAP * (count - 1.)) / count
}

/// The longest start of `text` that, with "…" after it, takes at most `max_lines` lines;
/// `text` itself when it fits.
pub fn fit_text(text: &str, max_lines: usize, mut lines_of: impl FnMut(&str) -> usize) -> String {
    if lines_of(text) <= max_lines {
        return text.to_owned();
    }
    let ends: Vec<usize> = text
        .char_indices()
        .map(|(index, _)| index)
        .skip(1)
        .collect();
    let cut = |end: usize| format!("{}…", text[..end].trim_end());
    let (mut low, mut high, mut best) = (0, ends.len(), None);
    while low < high {
        let middle = (low + high) / 2;
        if lines_of(&cut(ends[middle])) <= max_lines {
            best = Some(middle);
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    best.map_or_else(|| "…".to_owned(), |index| cut(ends[index]))
}

pub const MARQUEE_REST: Duration = Duration::from_secs(2);
pub const MARQUEE_SPEED: f32 = 30.;
/// One step of a moving title: 3 pixels with a GPU, 7.5 pixels when the frames are drawn on the
/// CPU, where each costs far more (ADR 0114, "Consequences").
pub const MARQUEE_FRAME: Duration = Duration::from_millis(100);
pub const MARQUEE_SOFTWARE_FRAME: Duration = Duration::from_millis(250);

/// A title wider than its box goes back and forth: it rests at its start, moves to its end at
/// `MARQUEE_SPEED` in steps of one `frame`, rests there, moves back the same way, and so on.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Marquee {
    pub overflow: f32,
    pub frame: Duration,
}

impl Marquee {
    fn travel(&self) -> Duration {
        Duration::from_secs_f32(self.overflow.max(0.) / MARQUEE_SPEED)
    }

    /// The offset at `elapsed` since the title appeared, and how long until it next changes. The
    /// offset only changes on whole steps, so a frame drawn for another reason shows no step of
    /// its own.
    pub fn at(&self, elapsed: Duration) -> (f32, Duration) {
        let travel = self.travel();
        let pass = MARQUEE_REST + travel;
        let cycle = pass * 2;
        let phase = Duration::from_secs_f64(elapsed.as_secs_f64() % cycle.as_secs_f64());
        let (back, phase) = match phase.checked_sub(pass) {
            Some(phase) => (true, phase),
            None => (false, phase),
        };
        let (moved, next) = match phase.checked_sub(MARQUEE_REST) {
            None => (0., MARQUEE_REST - phase),
            Some(moving) => {
                let (moved, next) = self.step(moving);
                (moved, next.min(travel.saturating_sub(moving)))
            }
        };
        let offset = if back { self.overflow - moved } else { moved };
        (offset, next)
    }

    /// How far a pass has gone after `moving`, and how long until its next step.
    fn step(&self, moving: Duration) -> (f32, Duration) {
        let moving = moving.as_secs_f64();
        let frame = self.frame.as_secs_f64().max(0.001);
        let steps = (moving / frame).floor();
        let moved = ((steps * frame) as f32 * MARQUEE_SPEED).min(self.overflow);
        let next = ((steps + 1.) * frame - moving).max(0.001);
        (moved, Duration::from_secs_f64(next))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rows_fill_the_width_exactly() {
        assert_eq!(WIDTH, 470.);
        assert_eq!(BUTTONS, 146.);
        assert_eq!(TITLE_WIDTH, 236.);
        assert_eq!(
            2. * PAD_X + COVER + COVER_GAP + TITLE_WIDTH + TITLE_GAP + BUTTONS,
            WIDTH
        );
        assert_eq!(BARS_LEFT, 58.);
        assert_eq!(BARS_WIDTH, 354.);
        assert_eq!(
            2. * PAD_X + 2. * TIME_WIDTH + 2. * TIME_GAP + BARS_WIDTH,
            WIDTH
        );
        assert_eq!(DECK_WIDTH, 446.);
    }

    #[test]
    fn the_deck_takes_the_rows_a_line_uses() {
        use Script::{English, Japanese, Romaji};
        assert_eq!(SHORT_HEIGHT, 94.);
        assert_eq!(DECK_TOP, 13.);
        let bar = |rows: &[(Script, usize)]| SHORT_HEIGHT + deck_extra(rows);
        assert_eq!(bar(&[]), 94.);
        assert_eq!(bar(&[(English, 1)]), 94. + 13. + 16.);
        assert_eq!(bar(&[(English, 2)]), 94. + 13. + 32.);
        assert_eq!(bar(&[(Japanese, 1)]), 94. + 13. + 19.);
        assert_eq!(
            bar(&[(Japanese, 1), (English, 1)]),
            94. + 13. + 19. + 2. + 16.
        );
        assert_eq!(bar(&[(Romaji, 1), (English, 1)]), 140.);
        assert_eq!(bar(&[(Japanese, 1), (Romaji, 1), (English, 1)]), 161.);
        assert_eq!(
            bar(&[(Japanese, 2), (Romaji, 1), (English, 2)]),
            94. + 13. + 38. + 15. + 32. + 4.
        );
        assert_eq!(bar(&[(Japanese, 2), (Romaji, 2), (English, 2)]), 211.);
        assert_eq!(TALL_HEIGHT, 211.);
        assert_eq!(bar(&[(English, 0)]), bar(&[(English, 1)]));
        assert_eq!(bar(&[(English, 7)]), bar(&[(English, 2)]));
    }

    #[test]
    fn bars_never_get_thinner_than_a_pixel() {
        assert_eq!(MAX_BARS, 118);
        assert!(bar_width(MAX_BARS) >= THINNEST_BAR);
        assert!((bar_width(96) - (354. - 190.) / 96.).abs() < 1e-4);
        assert_eq!(bar_width(1), BARS_WIDTH);
        assert_eq!(bars(&[0.5; 96]).len(), 96);
        let many = bars(&[0.25; 256]);
        assert_eq!(many.len(), MAX_BARS);
        assert!(many.iter().all(|bar| *bar == 0.25));
        for peaks in [0, 1, 96, 118, 119, 256] {
            assert_eq!(bars(&vec![0.5; peaks]).len(), bar_count(peaks));
        }
    }

    #[test]
    fn a_position_needs_a_frame_only_when_the_played_part_changes() {
        assert_eq!(played_bars(0., 96), 0);
        assert_eq!(played_bars(0.5 / 96., 96), 1);
        assert_eq!(played_bars(0.5, 96), 48);
        assert_eq!(played_bars(1., 96), 96);
        assert_eq!(played_bars(0.7, 0), 0);
        let step = |seconds: f64| played_step((seconds / 1650.) as f32, 96, 2.);
        assert_eq!(step(600.), step(600.25));
        assert_ne!(step(600.), step(620.));
        let line = |seconds: f64| played_step((seconds / 180.) as f32, 0, 2.);
        assert_eq!(line(0.), 0);
        assert_eq!(line(180.), 708);
        assert_ne!(line(42.), line(42.25));
    }

    #[test]
    fn a_press_on_the_waveform_maps_to_its_fraction() {
        assert_eq!(wave_fraction(BARS_LEFT), 0.);
        assert_eq!(wave_fraction(BARS_LEFT + BARS_WIDTH / 2.), 0.5);
        assert_eq!(wave_fraction(BARS_LEFT + BARS_WIDTH), 1.);
        assert_eq!(wave_fraction(-40.), 0.);
        assert_eq!(wave_fraction(WIDTH + 40.), 1.);
    }

    fn ten_a_line(text: &str) -> usize {
        text.chars().count().div_ceil(10).max(1)
    }

    #[test]
    fn text_is_cut_to_its_lines_with_an_ellipsis() {
        assert_eq!(fit_text("short", 2, ten_a_line), "short");
        assert_eq!(
            fit_text("exactly twenty chars", 2, ten_a_line),
            "exactly twenty chars"
        );
        let cut = fit_text("this line is far too long for two lines", 2, ten_a_line);
        assert!(cut.ends_with('…'));
        assert_eq!(ten_a_line(&cut), 2);
        assert_eq!(cut.chars().count(), 20);
        let japanese = fit_text(&"雨".repeat(45), 2, ten_a_line);
        assert_eq!(japanese, format!("{}…", "雨".repeat(19)));
        assert_eq!(fit_text("x", 0, ten_a_line), "…");
    }

    #[test]
    fn a_space_before_the_cut_is_not_kept() {
        let cut = fit_text("aaaaaaaa bbbbbbbbbb", 1, ten_a_line);
        assert_eq!(cut, "aaaaaaaa…");
    }

    fn near((offset, next): (f32, Duration), want: f32, wait: f64) -> bool {
        (offset - want).abs() < 1e-3 && (next.as_secs_f64() - wait).abs() < 1e-5
    }

    #[test]
    fn the_title_goes_to_its_end_and_back_in_steps_with_a_rest_at_each_end() {
        let marquee = Marquee {
            overflow: 60.,
            frame: MARQUEE_FRAME,
        };
        for cycles in [0, 1, 7, 500] {
            let at = |ms: u64| marquee.at(Duration::from_millis(cycles * 8000 + ms));
            for (ms, offset, wait) in [
                (0, 0., 2.),
                (1500, 0., 0.5),
                (2050, 0., 0.05),
                (3050, 30., 0.05),
                (3080, 30., 0.02),
                (3950, 57., 0.05),
                (4050, 60., 1.95),
                (5000, 60., 1.),
                (6050, 60., 0.05),
                (7050, 30., 0.05),
                (7080, 30., 0.02),
                (7950, 3., 0.05),
            ] {
                assert!(near(at(ms), offset, wait), "{cycles} at {ms}: {:?}", at(ms));
            }
        }
        assert_eq!(marquee.at(Duration::from_secs(8)), (0., MARQUEE_REST));
    }

    #[test]
    fn the_way_back_mirrors_the_way_there() {
        for (overflow, frame) in [(100., MARQUEE_SOFTWARE_FRAME), (61., MARQUEE_FRAME)] {
            let marquee = Marquee { overflow, frame };
            let pass = MARQUEE_REST + marquee.travel();
            for ms in (5..pass.as_millis() as u64).step_by(37) {
                let elapsed = Duration::from_millis(ms);
                let (there, _) = marquee.at(elapsed);
                let (back, _) = marquee.at(pass + elapsed);
                assert!(
                    (there + back - overflow).abs() < 1e-3,
                    "{ms}: {there} {back}"
                );
            }
        }
    }

    /// The bar draws the title when it wakes: following only the wake-ups, no step is longer
    /// than one frame's, both ends are reached exactly, and a rest is one sleep.
    #[test]
    fn waking_when_told_never_jumps_and_sleeps_through_the_rests() {
        for (overflow, frame) in [
            (100., MARQUEE_SOFTWARE_FRAME),
            (61., MARQUEE_FRAME),
            (2., MARQUEE_SOFTWARE_FRAME),
            (0.6, MARQUEE_FRAME),
        ] {
            let marquee = Marquee { overflow, frame };
            let step = frame.as_secs_f32() * MARQUEE_SPEED;
            let (mut elapsed, mut last) = (Duration::ZERO, 0.);
            let (mut rests, mut ends) = (0, Vec::new());
            while rests < 6 {
                let (offset, next) = marquee.at(elapsed);
                assert!((offset - last).abs() <= step + 1e-2, "{last} to {offset}");
                if next > Duration::from_secs(1) {
                    rests += 1;
                    ends.push(offset);
                } else {
                    assert!(next <= frame);
                }
                last = offset;
                elapsed += next + Duration::from_micros(50);
            }
            for (index, end) in ends.iter().enumerate() {
                let want = if index % 2 == 0 { 0. } else { overflow };
                assert!((end - want).abs() < 1e-3, "{ends:?}");
            }
            let cycles = marquee.travel() * 5 + MARQUEE_REST * 6;
            assert!((elapsed.as_secs_f32() - cycles.as_secs_f32()).abs() < 0.05);
        }
    }

    #[test]
    fn a_step_never_asks_to_wake_at_once() {
        let marquee = Marquee {
            overflow: 1000.,
            frame: Duration::ZERO,
        };
        let (_, next) = marquee.at(Duration::from_millis(2500));
        assert!(next >= Duration::from_micros(999));
    }
}

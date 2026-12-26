//! When the subtitle deck opens, grows and closes (ADR 0114): closed until a line has rows, then
//! open to the height that line needs; while lines follow each other it only grows, and once no
//! line has been spoken for `HOLD`, or playback has been paused for as long, it closes. While
//! paused no line opens it. Every change of height is eased over `MOTION`.
//! Heights are logical pixels over the short bar.

use std::time::{Duration, Instant};

pub const MOTION: Duration = Duration::from_millis(200);
pub const HOLD: Duration = Duration::from_secs(2);
/// A frame of a motion: about 60 a second with a GPU, 25 when the frames are drawn on the CPU.
pub const FRAME: Duration = Duration::from_millis(16);
pub const SOFTWARE_FRAME: Duration = Duration::from_millis(40);

#[derive(Clone, Copy, Debug, PartialEq)]
struct Motion {
    from: f32,
    started: Instant,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Deck {
    target: f32,
    motion: Option<Motion>,
    close_at: Option<Instant>,
    /// The height the current line needs, 0 without one.
    need: f32,
    playing: bool,
}

impl Deck {
    /// A line arrived: `need` is the height its rows take, 0 for a bare line or one the fonts
    /// cannot draw. A bare line starts the hold; the first one counts, so the deck closes `HOLD`
    /// after the speaking stopped. While paused a line neither opens the deck nor puts the close
    /// off; it only grows a deck that is still open.
    pub fn line(&mut self, now: Instant, need: f32) {
        self.settle(now);
        self.need = need.max(0.);
        if self.need <= 0. {
            self.hold(now);
        } else if self.playing {
            self.close_at = None;
            self.show_line(now);
        } else if self.target > 0. {
            self.show_line(now);
        }
    }

    /// Playback paused, which starts the hold, or running again, which opens the deck for the
    /// line that is current then.
    pub fn play(&mut self, now: Instant, playing: bool) {
        if self.playing == playing {
            return;
        }
        self.settle(now);
        self.playing = playing;
        if !playing {
            self.hold(now);
        } else if self.need > 0. {
            self.close_at = None;
            self.show_line(now);
        }
    }

    fn hold(&mut self, now: Instant) {
        if self.target > 0. && self.close_at.is_none() {
            self.close_at = Some(now + HOLD);
        }
    }

    fn show_line(&mut self, now: Instant) {
        if self.need > self.target {
            self.move_to(now, self.need);
        }
    }

    /// A new track or captions off: the deck closes now.
    pub fn close(&mut self, now: Instant) {
        self.settle(now);
        self.close_at = None;
        self.need = 0.;
        if self.target > 0. {
            self.move_to(now, 0.);
        }
    }

    /// What time has done since the last call: a hold that ran out started the closing at its
    /// end, and a motion that ran its course has stopped.
    pub fn settle(&mut self, now: Instant) {
        if let Some(deadline) = self.close_at.filter(|deadline| *deadline <= now) {
            self.close_at = None;
            self.move_to(deadline, 0.);
        }
        if self
            .motion
            .is_some_and(|motion| now >= motion.started + MOTION)
        {
            self.motion = None;
        }
    }

    fn move_to(&mut self, now: Instant, target: f32) {
        let from = self.height(now);
        self.motion = (from != target).then_some(Motion { from, started: now });
        self.target = target;
    }

    pub fn height(&self, now: Instant) -> f32 {
        match self.motion {
            Some(motion) => motion.from + (self.target - motion.from) * ease(progress(motion, now)),
            None => self.target,
        }
    }

    /// The height the deck is going to, or has.
    pub fn target(&self) -> f32 {
        self.target
    }

    /// The tallest the deck is during a motion, else its height: the room its rows are laid out
    /// in and the part of the bar that takes clicks.
    pub fn reach(&self) -> f32 {
        self.motion
            .map_or(self.target, |motion| motion.from.max(self.target))
    }

    /// How much the text shows: it comes in over the second half of an opening or growth, so
    /// that rows are never seen cut by a half-open deck, and goes over the first half of a
    /// closing.
    pub fn text_opacity(&self, now: Instant) -> f32 {
        match self.motion {
            None => 1.,
            Some(motion) => {
                let progress = progress(motion, now);
                if self.target > motion.from {
                    ((progress - 0.5) * 2.).clamp(0., 1.)
                } else {
                    (1. - progress * 2.).clamp(0., 1.)
                }
            }
        }
    }

    /// When to look again: every `frame` while the height moves, at the end of a hold, or not
    /// at all, so that a deck at rest draws nothing.
    pub fn next(&self, now: Instant, frame: Duration) -> Option<Duration> {
        if self.motion.is_some() {
            return Some(frame);
        }
        self.close_at
            .map(|deadline| deadline.saturating_duration_since(now))
    }
}

fn progress(motion: Motion, now: Instant) -> f32 {
    (now.saturating_duration_since(motion.started).as_secs_f32() / MOTION.as_secs_f32())
        .clamp(0., 1.)
}

/// Ease in and out, cubic.
fn ease(progress: f32) -> f32 {
    if progress < 0.5 {
        4. * progress * progress * progress
    } else {
        1. - (-2. * progress + 2.).powi(3) / 2.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE_ROW_EACH: f32 = 67.;
    const TWO_ROWS_EACH: f32 = 117.;

    fn at(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    fn playing(start: Instant) -> Deck {
        let mut deck = Deck::default();
        deck.play(start, true);
        deck
    }

    fn opened(start: Instant, need: f32) -> Deck {
        let mut deck = playing(start);
        deck.line(start, need);
        deck.settle(at(start, 200));
        deck
    }

    #[test]
    fn closed_until_a_line_with_rows() {
        let start = Instant::now();
        let mut deck = playing(start);
        assert_eq!(deck.height(start), 0.);
        assert_eq!(deck.next(start, FRAME), None);
        deck.line(start, 0.);
        assert_eq!(deck.height(at(start, 3000)), 0.);
        assert_eq!(deck.next(start, FRAME), None);
    }

    #[test]
    fn a_line_opens_the_deck_to_its_height_over_the_motion() {
        let start = Instant::now();
        let mut deck = playing(start);
        deck.line(start, ONE_ROW_EACH);
        assert_eq!(deck.height(start), 0.);
        assert_eq!(deck.next(start, FRAME), Some(FRAME));
        let middle = deck.height(at(start, 100));
        assert!((middle - ONE_ROW_EACH / 2.).abs() < 0.01, "{middle}");
        let heights: Vec<f32> = (0..=200)
            .step_by(10)
            .map(|ms| deck.height(at(start, ms)))
            .collect();
        assert!(
            heights.windows(2).all(|pair| pair[0] <= pair[1]),
            "{heights:?}"
        );
        assert_eq!(deck.height(at(start, 200)), ONE_ROW_EACH);
        deck.settle(at(start, 216));
        assert_eq!(deck.height(at(start, 216)), ONE_ROW_EACH);
        assert_eq!(deck.next(at(start, 216), FRAME), None);
    }

    #[test]
    fn the_text_comes_in_with_the_second_half_of_the_opening() {
        let start = Instant::now();
        let mut deck = playing(start);
        deck.line(start, ONE_ROW_EACH);
        assert_eq!(deck.text_opacity(start), 0.);
        assert_eq!(deck.text_opacity(at(start, 100)), 0.);
        assert!((deck.text_opacity(at(start, 150)) - 0.5).abs() < 0.01);
        assert_eq!(deck.text_opacity(at(start, 200)), 1.);
        deck.settle(at(start, 250));
        assert_eq!(deck.text_opacity(at(start, 250)), 1.);
    }

    #[test]
    fn while_open_it_only_grows() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 500), 29.);
        assert_eq!(deck.height(at(start, 500)), ONE_ROW_EACH);
        assert_eq!(deck.next(at(start, 500), FRAME), None);
        deck.line(at(start, 1000), TWO_ROWS_EACH);
        assert_eq!(deck.height(at(start, 1000)), ONE_ROW_EACH);
        assert_eq!(deck.text_opacity(at(start, 1000)), 0.);
        let middle = deck.height(at(start, 1100));
        assert!(ONE_ROW_EACH < middle && middle < TWO_ROWS_EACH, "{middle}");
        assert_eq!(deck.height(at(start, 1200)), TWO_ROWS_EACH);
        deck.line(at(start, 1500), ONE_ROW_EACH);
        assert_eq!(deck.height(at(start, 1700)), TWO_ROWS_EACH);
        assert_eq!(deck.reach(), TWO_ROWS_EACH);
    }

    #[test]
    fn it_closes_two_seconds_after_a_bare_line() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 1000), 0.);
        assert_eq!(deck.next(at(start, 1000), FRAME), Some(HOLD));
        deck.settle(at(start, 2999));
        assert_eq!(deck.height(at(start, 2999)), ONE_ROW_EACH);
        assert_eq!(
            deck.next(at(start, 2999), FRAME),
            Some(Duration::from_millis(1))
        );
        deck.settle(at(start, 3100));
        let closing = deck.height(at(start, 3100));
        assert!((closing - ONE_ROW_EACH / 2.).abs() < 0.01, "{closing}");
        assert_eq!(deck.reach(), ONE_ROW_EACH);
        deck.settle(at(start, 3200));
        assert_eq!(deck.height(at(start, 3200)), 0.);
        assert_eq!(deck.reach(), 0.);
        assert_eq!(deck.next(at(start, 3200), FRAME), None);
    }

    #[test]
    fn a_late_look_closes_from_the_end_of_the_hold() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 1000), 0.);
        deck.settle(at(start, 3500));
        assert_eq!(deck.height(at(start, 3500)), 0.);
    }

    #[test]
    fn a_new_line_inside_the_hold_keeps_it_open() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        for second in 1..10u64 {
            deck.line(at(start, second * 1000), 0.);
            deck.settle(at(start, second * 1000 + 900));
            deck.line(at(start, second * 1000 + 900), ONE_ROW_EACH);
            assert_eq!(deck.height(at(start, second * 1000 + 950)), ONE_ROW_EACH);
        }
        assert_eq!(deck.next(at(start, 10_000), FRAME), None);
    }

    #[test]
    fn a_second_bare_line_does_not_put_the_close_off() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 1000), 0.);
        deck.line(at(start, 2500), 0.);
        deck.settle(at(start, 3200));
        assert_eq!(deck.height(at(start, 3200)), 0.);
    }

    #[test]
    fn a_new_track_or_captions_off_closes_it_now() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 500), 0.);
        deck.close(at(start, 600));
        assert_eq!(deck.target(), 0.);
        assert_eq!(deck.text_opacity(at(start, 600)), 1.);
        assert_eq!(deck.text_opacity(at(start, 700)), 0.);
        assert_eq!(deck.height(at(start, 800)), 0.);
        deck.settle(at(start, 800));
        assert_eq!(deck.next(at(start, 800), FRAME), None);
        deck.close(at(start, 900));
        assert_eq!(deck.next(at(start, 900), FRAME), None);
    }

    #[test]
    fn a_line_while_closing_opens_it_again_from_where_it_is() {
        let start = Instant::now();
        let mut deck = opened(start, TWO_ROWS_EACH);
        deck.close(at(start, 1000));
        let halfway = deck.height(at(start, 1100));
        deck.line(at(start, 1100), ONE_ROW_EACH);
        assert_eq!(deck.height(at(start, 1100)), halfway);
        assert_eq!(deck.height(at(start, 1300)), ONE_ROW_EACH);
    }

    #[test]
    fn a_bare_line_while_opening_lets_it_open_then_close() {
        let start = Instant::now();
        let mut deck = playing(start);
        deck.line(start, ONE_ROW_EACH);
        deck.line(at(start, 100), 0.);
        assert_eq!(deck.height(at(start, 200)), ONE_ROW_EACH);
        deck.settle(at(start, 2099));
        assert_eq!(deck.height(at(start, 2099)), ONE_ROW_EACH);
        deck.settle(at(start, 2300));
        assert_eq!(deck.height(at(start, 2300)), 0.);
    }

    #[test]
    fn paused_with_a_line_it_closes_two_seconds_later() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        assert_eq!(deck.next(at(start, 1000), FRAME), Some(HOLD));
        deck.play(at(start, 2000), false);
        deck.settle(at(start, 2999));
        assert_eq!(deck.height(at(start, 2999)), ONE_ROW_EACH);
        deck.settle(at(start, 3100));
        let closing = deck.height(at(start, 3100));
        assert!((closing - ONE_ROW_EACH / 2.).abs() < 0.01, "{closing}");
        assert_eq!(deck.text_opacity(at(start, 3100)), 0.);
        deck.settle(at(start, 3200));
        assert_eq!(deck.height(at(start, 3200)), 0.);
        assert_eq!(deck.next(at(start, 3200), FRAME), None);
    }

    #[test]
    fn playing_again_opens_it_for_the_current_line() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        deck.settle(at(start, 5000));
        assert_eq!(deck.height(at(start, 5000)), 0.);
        deck.play(at(start, 6000), true);
        assert_eq!(deck.height(at(start, 6000)), 0.);
        assert_eq!(deck.text_opacity(at(start, 6100)), 0.);
        assert_eq!(deck.height(at(start, 6200)), ONE_ROW_EACH);
        deck.settle(at(start, 9000));
        assert_eq!(deck.height(at(start, 9000)), ONE_ROW_EACH);
        assert_eq!(deck.next(at(start, 9000), FRAME), None);
    }

    #[test]
    fn a_short_pause_never_closes_it() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        deck.play(at(start, 2900), true);
        assert_eq!(deck.next(at(start, 2900), FRAME), None);
        deck.settle(at(start, 4000));
        assert_eq!(deck.height(at(start, 4000)), ONE_ROW_EACH);
    }

    #[test]
    fn lines_while_paused_do_not_open_it_until_it_plays() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        deck.settle(at(start, 4000));
        deck.line(at(start, 5000), ONE_ROW_EACH);
        deck.line(at(start, 6000), 0.);
        deck.line(at(start, 7000), TWO_ROWS_EACH);
        assert_eq!(deck.target(), 0.);
        assert_eq!(deck.next(at(start, 7000), FRAME), None);
        deck.play(at(start, 8000), true);
        assert_eq!(deck.height(at(start, 8200)), TWO_ROWS_EACH);

        let mut deck = Deck::default();
        deck.line(start, ONE_ROW_EACH);
        assert_eq!(deck.target(), 0.);
    }

    #[test]
    fn a_line_in_the_hold_of_a_pause_grows_it_and_does_not_put_the_close_off() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        deck.line(at(start, 2000), TWO_ROWS_EACH);
        assert_eq!(deck.height(at(start, 2200)), TWO_ROWS_EACH);
        deck.settle(at(start, 3200));
        assert_eq!(deck.height(at(start, 3200)), 0.);
        deck.line(at(start, 3300), 0.);
        deck.play(at(start, 4000), true);
        assert_eq!(deck.target(), 0.);
    }

    #[test]
    fn a_pause_after_the_speaking_stopped_does_not_put_the_close_off() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.line(at(start, 1000), 0.);
        deck.play(at(start, 2000), false);
        deck.play(at(start, 2500), true);
        deck.settle(at(start, 3200));
        assert_eq!(deck.height(at(start, 3200)), 0.);
    }

    #[test]
    fn a_new_track_forgets_the_line_a_pause_kept() {
        let start = Instant::now();
        let mut deck = opened(start, ONE_ROW_EACH);
        deck.play(at(start, 1000), false);
        deck.close(at(start, 1500));
        deck.play(at(start, 2000), true);
        assert_eq!(deck.target(), 0.);
        assert_eq!(deck.height(at(start, 2000)), 0.);
    }
}

use std::collections::VecDeque;

/// GAMESCOPE_NESTED_STATE as patch 0005 writes it on the root window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NestedState {
    pub width: u32,
    pub height: u32,
    pub full_screen: bool,
    pub relative_pointer: bool,
    pub shown_frames: u32,
    pub width_points: u32,
    pub height_points: u32,
    pub pin_presses: u32,
    pub refresh_hz: u32,
}

impl NestedState {
    pub fn parse(values: &[u32]) -> Option<Self> {
        let [
            width,
            height,
            full_screen,
            relative,
            frames,
            width_points,
            height_points,
            pin,
            refresh,
            ..,
        ] = *values
        else {
            return None;
        };
        if width == 0 || height == 0 {
            return None;
        }
        Some(Self {
            width,
            height,
            full_screen: full_screen != 0,
            relative_pointer: relative != 0,
            shown_frames: frames,
            width_points,
            height_points,
            pin_presses: pin,
            refresh_hz: refresh,
        })
    }

    /// Output pixels per point: above 1 where the desktop scales windows up.
    pub fn scale(&self) -> f32 {
        if self.width_points == 0 {
            return 1.0;
        }
        let ratio = self.width as f32 / self.width_points as f32;
        ((ratio * 100.0).round() / 100.0).clamp(1.0, 4.0)
    }

    pub fn frame_interval(&self) -> f64 {
        1.0 / f64::from(self.refresh_hz.clamp(24, 360))
    }
}

/// Frames shown per second, averaged over at least a second of gamescope's frame count.
#[derive(Debug, Default)]
pub struct FrameRate {
    samples: VecDeque<(f64, u32)>,
}

const WINDOW: f64 = 1.0;
/// gamescope writes a new count at most every 250 ms while frames come; a longer silence means
/// none came.
const SILENCE: f64 = 0.5;

impl FrameRate {
    pub fn push(&mut self, now: f64, frames: u32) {
        if self.samples.back().is_some_and(|(_, last)| *last == frames) {
            return;
        }
        self.samples.push_back((now, frames));
        while self.samples.len() > 2 && self.samples[1].0 < now - 3.0 * WINDOW {
            self.samples.pop_front();
        }
    }

    pub fn value(&self, now: f64) -> Option<u32> {
        let &(last_time, last_frames) = self.samples.back()?;
        let end = if now - last_time > SILENCE {
            now
        } else {
            last_time
        };
        let &(start_time, start_frames) = self
            .samples
            .iter()
            .rev()
            .find(|(t, _)| *t <= end - WINDOW)?;
        let frames = last_frames.wrapping_sub(start_frames);
        Some((f64::from(frames) / (end - start_time)).round() as u32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn state(values: &[u32]) -> NestedState {
        NestedState::parse(values).unwrap()
    }

    #[test]
    fn parses_the_nine_values() {
        let s = state(&[2560, 1440, 1, 0, 1234, 1280, 720, 3, 60]);
        assert_eq!(
            (s.width, s.height, s.full_screen, s.relative_pointer),
            (2560, 1440, true, false)
        );
        assert_eq!((s.shown_frames, s.pin_presses, s.refresh_hz), (1234, 3, 60));
        assert_eq!(s.scale(), 2.0);
        assert!(NestedState::parse(&[1280, 720, 0, 0, 5]).is_none());
        assert!(NestedState::parse(&[0, 0, 0, 0, 0, 0, 0, 0, 0]).is_none());
    }

    #[test]
    fn scale_falls_back_to_one() {
        assert_eq!(state(&[1280, 720, 0, 0, 0, 0, 0, 0, 60]).scale(), 1.0);
        assert_eq!(state(&[1600, 900, 0, 0, 0, 1280, 720, 0, 60]).scale(), 1.25);
        assert_eq!(state(&[1920, 1080, 0, 0, 0, 1280, 720, 0, 60]).scale(), 1.5);
        assert_eq!(
            state(&[1280, 720, 0, 0, 0, 0, 0, 0, 0]).frame_interval(),
            1.0 / 24.0
        );
    }

    #[test]
    fn frame_rate_needs_a_full_second() {
        let mut rate = FrameRate::default();
        rate.push(0.0, 100);
        rate.push(0.25, 115);
        assert_eq!(rate.value(0.3), None);
        rate.push(0.5, 130);
        rate.push(0.75, 145);
        rate.push(1.0, 160);
        assert_eq!(rate.value(1.1), Some(60));
    }

    #[test]
    fn frame_rate_uses_sample_times_while_counts_arrive() {
        let mut rate = FrameRate::default();
        for i in 0..=8 {
            rate.push(f64::from(i) * 0.25, 1000 + i * 36);
        }
        assert_eq!(rate.value(2.2), Some(144));
    }

    #[test]
    fn frame_rate_falls_when_frames_stop() {
        let mut rate = FrameRate::default();
        for i in 0..=8 {
            rate.push(f64::from(i) * 0.25, i * 15);
        }
        assert_eq!(rate.value(2.0), Some(60));
        assert_eq!(rate.value(2.5), Some(60));
        assert_eq!(rate.value(2.75), Some(15));
        assert_eq!(rate.value(4.0), Some(0));
    }

    #[test]
    fn frame_rate_survives_the_counter_wrapping() {
        let mut rate = FrameRate::default();
        rate.push(0.0, u32::MAX - 29);
        rate.push(1.0, 30);
        assert_eq!(rate.value(1.0), Some(60));
    }
}

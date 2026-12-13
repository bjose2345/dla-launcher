//! When the pill shows, hides and slides. Times are seconds on a monotonic clock.

pub const SLIDE: f64 = 0.16;
pub const HIDE_DELAY: f64 = 0.4;

#[derive(Debug)]
pub struct Bar {
    pinned: bool,
    inside: bool,
    left_at: Option<f64>,
    shown: bool,
    slide_from: f32,
    slide_start: f64,
    pin_presses: Option<u32>,
}

impl Default for Bar {
    fn default() -> Self {
        Self {
            pinned: false,
            inside: false,
            left_at: None,
            shown: false,
            slide_from: 0.0,
            slide_start: f64::NEG_INFINITY,
            pin_presses: None,
        }
    }
}

impl Bar {
    fn linear(&self, now: f64) -> f32 {
        let step = ((now - self.slide_start) / SLIDE) as f32;
        let p = if self.shown {
            self.slide_from + step
        } else {
            self.slide_from - step
        };
        p.clamp(0.0, 1.0)
    }

    fn turn(&mut self, shown: bool, now: f64) {
        if self.shown != shown {
            self.slide_from = self.linear(now);
            self.slide_start = now;
            self.shown = shown;
        }
    }

    pub fn pointer_inside(&mut self, now: f64) {
        self.inside = true;
        self.left_at = None;
        self.turn(true, now);
    }

    pub fn pointer_left(&mut self, now: f64) {
        self.inside = false;
        self.left_at = Some(now);
    }

    pub fn toggle_pin(&mut self, now: f64) {
        self.pinned = !self.pinned;
        if self.pinned {
            self.turn(true, now);
        } else if !self.inside {
            self.left_at = Some(now);
        }
    }

    /// Super+K presses as gamescope counts them; the first count read is where counting starts.
    pub fn pin_presses(&mut self, count: u32, now: f64) -> bool {
        let pressed = self.pin_presses.is_some_and(|last| last != count);
        self.pin_presses = Some(count);
        if pressed {
            self.toggle_pin(now);
        }
        pressed
    }

    pub fn tick(&mut self, now: f64) {
        let Some(left) = self.left_at else { return };
        if now >= left + HIDE_DELAY {
            self.left_at = None;
            if !self.pinned && !self.inside {
                self.turn(false, now);
            }
        }
    }

    /// Shown from the moment the slide down starts, so the whole region takes the pointer then.
    pub fn shown(&self) -> bool {
        self.shown
    }

    pub fn pinned(&self) -> bool {
        self.pinned
    }

    /// 0 hidden above the edge, 1 at rest; slides out fast and settles slowly, and leaves slowly
    /// before speeding up.
    pub fn position(&self, now: f64) -> f32 {
        let p = self.linear(now);
        1.0 - (1.0 - p).powi(3)
    }

    pub fn sliding(&self, now: f64) -> bool {
        let p = self.linear(now);
        if self.shown { p < 1.0 } else { p > 0.0 }
    }

    pub fn visible(&self, now: f64) -> bool {
        self.shown || self.linear(now) > 0.0
    }

    pub fn deadline(&self) -> Option<f64> {
        self.left_at.map(|left| left + HIDE_DELAY)
    }
}

/// How far above its resting place the pill is drawn, in pixels, for a band `track` pixels high.
pub fn offset(position: f32, track: i32) -> i32 {
    -((1.0 - position) * track as f32).round() as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hover_slides_the_pill_down() {
        let mut bar = Bar::default();
        assert!(!bar.visible(0.0));
        bar.pointer_inside(1.0);
        assert!(bar.shown());
        assert!(bar.sliding(1.05));
        let mid = bar.position(1.08);
        assert!(mid > 0.5 && mid < 1.0, "{mid}");
        assert_eq!(bar.position(1.001 + SLIDE), 1.0);
        assert!(!bar.sliding(1.001 + SLIDE));
    }

    #[test]
    fn leaving_hides_after_the_delay_unless_the_pointer_returns() {
        let mut bar = Bar::default();
        bar.pointer_inside(0.0);
        bar.pointer_left(1.0);
        bar.tick(1.2);
        assert!(bar.shown());
        bar.pointer_inside(1.3);
        bar.tick(2.0);
        assert!(bar.shown());
        bar.pointer_left(2.0);
        assert_eq!(bar.deadline(), Some(2.0 + HIDE_DELAY));
        bar.tick(2.0 + HIDE_DELAY);
        assert!(!bar.shown());
        assert!(bar.visible(2.5));
        assert!(!bar.visible(2.0 + HIDE_DELAY + SLIDE + 0.001));
    }

    #[test]
    fn a_pinned_bar_stays_and_unpinning_outside_hides_it() {
        let mut bar = Bar::default();
        bar.toggle_pin(0.0);
        assert!(bar.shown() && bar.pinned());
        bar.pointer_inside(0.5);
        bar.pointer_left(1.0);
        bar.tick(5.0);
        assert!(bar.shown());
        bar.toggle_pin(6.0);
        bar.tick(6.1);
        assert!(bar.shown());
        bar.tick(6.0 + HIDE_DELAY);
        assert!(!bar.shown());
    }

    #[test]
    fn super_k_presses_toggle_the_pin_after_the_first_count() {
        let mut bar = Bar::default();
        assert!(!bar.pin_presses(4, 0.0));
        assert!(!bar.pinned());
        assert!(bar.pin_presses(5, 0.1));
        assert!(bar.pinned() && bar.shown());
        assert!(!bar.pin_presses(5, 0.2));
        assert!(bar.pin_presses(6, 0.3));
        assert!(!bar.pinned());
    }

    #[test]
    fn turning_back_mid_slide_keeps_the_place() {
        let mut bar = Bar::default();
        bar.pointer_inside(0.0);
        let before = bar.position(0.08);
        bar.turn(false, 0.08);
        assert!(!bar.shown());
        assert!((bar.position(0.08) - before).abs() < 1e-6);
        assert!(bar.position(0.1) < before);
    }

    #[test]
    fn offsets_run_from_above_the_edge_to_rest() {
        assert_eq!(offset(0.0, 44), -44);
        assert_eq!(offset(1.0, 44), 0);
        assert_eq!(offset(0.5, 44), -22);
    }
}

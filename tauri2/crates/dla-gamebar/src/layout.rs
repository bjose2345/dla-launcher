//! Where the pill, its buttons and the pointer regions sit on the output, in output pixels.
//! Sizes are in points and multiplied by the pixel ratio gamescope reports.

use crate::glyphs;

const TOP: f32 = 8.0;
pub const PILL_HEIGHT: f32 = 36.0;
const PADDING: f32 = 4.0;
const BUTTON: f32 = 36.0;
const DIVIDER: f32 = 9.0;
const FPS_SLOT: f32 = glyphs::FPS_TEXT_WIDTH + 16.0;
const HOT_MARGIN: f32 = 32.0;
const HOT_DEPTH_FULL_SCREEN: f32 = 2.0;
/// A button takes the pointer only over its highlight; the rim around it is part of the handle.
pub const BUTTON_INSET_X: f32 = 3.0;
pub const BUTTON_INSET_Y: f32 = 4.0;
const READOUT_INSET: f32 = 8.0;
const READOUT_WIDTH: f32 = glyphs::FPS_TEXT_WIDTH + 20.0;
pub const READOUT_HEIGHT: f32 = 27.0;

/// Flag 1 of GAMESCOPE_OVERLAY_INPUT (patch 0005): the bar is pinned, so the game's relative
/// pointer motion is lifted and the pointer can reach it.
pub const REGION_PINNED: u32 = 1;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn intersects(&self, other: &Rect) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }

    pub fn offset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w, self.h)
    }

    pub fn inset(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(self.x + dx, self.y + dy, self.w - 2 * dx, self.h - 2 * dy)
    }

    fn clip(&self, width: i32, height: i32) -> Rect {
        let x0 = self.x.clamp(0, width);
        let y0 = self.y.clamp(0, height);
        let x1 = (self.x + self.w).clamp(0, width);
        let y1 = (self.y + self.h).clamp(0, height);
        Rect::new(x0, y0, x1 - x0, y1 - y0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Pin,
    Screenshot,
    Minimize,
    FullScreen,
    Close,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    Padding,
    Button(Button),
    Divider,
    Fps,
}

const SLOTS: [(Slot, f32); 10] = [
    (Slot::Padding, PADDING),
    (Slot::Button(Button::Pin), BUTTON),
    (Slot::Button(Button::Screenshot), BUTTON),
    (Slot::Divider, DIVIDER),
    (Slot::Fps, FPS_SLOT),
    (Slot::Divider, DIVIDER),
    (Slot::Button(Button::Minimize), BUTTON),
    (Slot::Button(Button::FullScreen), BUTTON),
    (Slot::Button(Button::Close), BUTTON),
    (Slot::Padding, PADDING),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub scale: f32,
    pub width: i32,
    pub height: i32,
    /// The pill where it rests when shown.
    pub pill: Rect,
    /// Slots relative to the pill's top left corner.
    pub slots: Vec<(Slot, Rect)>,
    pub hot_zone: Rect,
    /// The band the pill slides through, from the output's top edge to the pill's bottom.
    pub track: Rect,
    pub readout: Rect,
}

pub fn px(points: f32, scale: f32) -> i32 {
    (points * scale).round() as i32
}

impl Layout {
    pub fn new(width: i32, height: i32, scale: f32, full_screen: bool) -> Self {
        let mut slots = Vec::with_capacity(SLOTS.len());
        let mut x = 0.0f32;
        for (slot, w) in SLOTS {
            let x0 = px(x, scale);
            x += w;
            slots.push((
                slot,
                Rect::new(x0, 0, px(x, scale) - x0, px(PILL_HEIGHT, scale)),
            ));
        }
        let pill_width = px(x, scale);
        let pill_height = px(PILL_HEIGHT, scale);
        let pill = Rect::new(
            (width - pill_width) / 2,
            px(TOP, scale),
            pill_width,
            pill_height,
        );
        let margin = px(HOT_MARGIN, scale);
        // In a window nothing stops the pointer at the top edge, so the zone reaches as low as the
        // pill; in full screen the screen edge stops it, and a thin strip keeps the game's top free.
        let depth = if full_screen {
            px(HOT_DEPTH_FULL_SCREEN, scale).max(1)
        } else {
            pill.y + pill.h
        };
        let hot_zone =
            Rect::new(pill.x - margin, 0, pill.w + 2 * margin, depth).clip(width, height);
        let track = Rect::new(pill.x, 0, pill.w, pill.y + pill.h);
        let readout = Rect::new(
            px(READOUT_INSET, scale),
            px(READOUT_INSET, scale),
            px(READOUT_WIDTH, scale),
            px(READOUT_HEIGHT, scale),
        );
        Self {
            scale,
            width,
            height,
            pill,
            slots,
            hot_zone,
            track,
            readout,
        }
    }

    /// Where each button takes the pointer, relative to the pill: its highlight.
    pub fn button_rects(&self) -> impl Iterator<Item = (Button, Rect)> + '_ {
        let (ix, iy) = (
            px(BUTTON_INSET_X, self.scale),
            px(BUTTON_INSET_Y, self.scale),
        );
        self.slots
            .iter()
            .filter_map(move |(slot, rect)| match slot {
                Slot::Button(button) => Some((*button, rect.inset(ix, iy))),
                _ => None,
            })
    }

    pub fn button_at(&self, x: i32, y: i32) -> Option<Button> {
        let (x, y) = (x - self.pill.x, y - self.pill.y);
        self.button_rects()
            .find_map(|(button, rect)| rect.contains(x, y).then_some(button))
    }

    /// The handle the window is moved by while the bar shows: the band from the top edge down
    /// to the pill and the whole pill except the buttons, as rows of rectangles.
    pub fn drag_rects(&self) -> Vec<Rect> {
        let buttons: Vec<Rect> = self
            .button_rects()
            .map(|(_, r)| r.offset(self.pill.x, self.pill.y))
            .collect();
        let Some(first) = buttons.first() else {
            return vec![self.track];
        };
        let (top, bottom) = (first.y, first.y + first.h);
        let mut rects = vec![
            Rect::new(self.pill.x, 0, self.pill.w, top),
            Rect::new(
                self.pill.x,
                bottom,
                self.pill.w,
                self.pill.y + self.pill.h - bottom,
            ),
        ];
        let mut x = self.pill.x;
        for button in &buttons {
            rects.push(Rect::new(x, top, button.x - x, bottom - top));
            x = button.x + button.w;
        }
        rects.push(Rect::new(
            x,
            top,
            self.pill.x + self.pill.w - x,
            bottom - top,
        ));
        rects
            .into_iter()
            .map(|r| r.clip(self.width, self.height))
            .filter(|r| r.w > 0 && r.h > 0)
            .collect()
    }

    pub fn drag_at(&self, x: i32, y: i32) -> bool {
        self.drag_rects().iter().any(|r| r.contains(x, y))
    }

    /// Whether the point is in the region the bar takes the pointer from.
    pub fn in_region(&self, x: i32, y: i32, shown: bool) -> bool {
        self.hot_zone.contains(x, y) || (shown && self.track.contains(x, y))
    }

    /// GAMESCOPE_OVERLAY_INPUT: [flags, input rects, drag rects, x y w h ...]. Hidden, only the
    /// hot zone takes the pointer; shown, so does the band from the top edge down to the pill's
    /// bottom, and everything in that band but the buttons moves the window.
    pub fn region(&self, shown: bool, pinned: bool) -> Vec<u32> {
        let mut inputs = vec![self.hot_zone];
        let mut drags = Vec::new();
        if shown {
            inputs.insert(0, self.track.clip(self.width, self.height));
            drags = self.drag_rects();
        }
        let inputs: Vec<_> = inputs.into_iter().filter(|r| r.w > 0 && r.h > 0).collect();
        let mut values = vec![
            if pinned { REGION_PINNED } else { 0 },
            inputs.len() as u32,
            drags.len() as u32,
        ];
        for r in inputs.iter().chain(&drags) {
            values.extend([r.x as u32, r.y as u32, r.w as u32, r.h as u32]);
        }
        values
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pill_is_centred_eight_points_below_the_top() {
        let layout = Layout::new(1920, 1080, 1.0, false);
        assert_eq!(layout.pill, Rect::new(821, 8, 278, 36));
        let two = Layout::new(3840, 2160, 2.0, false);
        assert_eq!(two.pill, Rect::new(1642, 16, 556, 72));
    }

    #[test]
    fn slots_fill_the_pill_without_gaps_at_any_ratio() {
        for scale in [1.0, 1.25, 1.5, 1.75, 2.0, 3.0] {
            let layout = Layout::new(2560, 1440, scale, false);
            let mut x = 0;
            for (_, rect) in &layout.slots {
                assert_eq!(rect.x, x);
                x += rect.w;
            }
            assert_eq!(x, layout.pill.w, "at {scale}");
        }
    }

    #[test]
    fn buttons_are_found_by_point() {
        let layout = Layout::new(1920, 1080, 1.0, false);
        assert_eq!(layout.button_at(821 + 4 + 18, 26), Some(Button::Pin));
        assert_eq!(
            layout.button_at(821 + 40 + 18, 26),
            Some(Button::Screenshot)
        );
        assert_eq!(layout.button_at(821 + 130, 26), None);
        assert_eq!(
            layout.button_at(821 + 278 - 4 - 18, 26),
            Some(Button::Close)
        );
        assert_eq!(layout.button_at(821 + 278 - 4 - 18, 4), None);
        assert_eq!(
            layout.button_at(821 + 4 + 18, 8 + 2),
            None,
            "the rim above a button"
        );
        assert_eq!(
            layout.button_at(821 + 4 + 1, 26),
            None,
            "the rim beside a button"
        );
    }

    #[test]
    fn the_hot_zone_spans_the_middle_and_is_deeper_in_a_window() {
        let window = Layout::new(1280, 720, 1.0, false);
        assert_eq!(window.hot_zone, Rect::new(501 - 32, 0, 278 + 64, 44));
        let full = Layout::new(1280, 720, 1.0, true);
        assert_eq!(full.hot_zone.h, 2);
        let narrow = Layout::new(300, 200, 1.0, false);
        assert_eq!(narrow.hot_zone, Rect::new(0, 0, 300, 44));
        let doubled = Layout::new(2560, 1440, 2.0, false);
        assert_eq!(doubled.hot_zone.h, 88);
    }

    #[test]
    fn hidden_region_is_the_hot_zone_only() {
        let layout = Layout::new(1280, 720, 1.0, true);
        assert_eq!(layout.region(false, false), vec![0, 1, 0, 469, 0, 342, 2]);
        assert!(layout.in_region(640, 1, false));
        assert!(!layout.in_region(640, 20, false));
        let window = Layout::new(1280, 720, 1.0, false);
        assert!(
            window.in_region(640, 43, false),
            "as low as the pill in a window"
        );
        assert!(!window.in_region(640, 44, false));
        assert!(window.in_region(469, 10, false) && !window.in_region(468, 10, false));
    }

    #[test]
    fn shown_region_covers_the_gap_and_drags_by_all_but_the_buttons() {
        let layout = Layout::new(1280, 720, 1.0, false);
        let values = layout.region(true, true);
        assert_eq!(values[..3], [REGION_PINNED, 2, 8]);
        assert_eq!(values[3..7], [501, 0, 278, 44]);
        let drags: Vec<_> = values[11..]
            .chunks(4)
            .map(|c| [c[0], c[1], c[2], c[3]])
            .collect();
        assert_eq!(
            drags,
            vec![
                [501, 0, 278, 12],
                [501, 40, 278, 4],
                [501, 12, 7, 28],
                [538, 12, 6, 28],
                [574, 12, 96, 28],
                [700, 12, 6, 28],
                [736, 12, 6, 28],
                [772, 12, 7, 28],
            ]
        );
        assert!(layout.in_region(640, 3, true));
        assert!(layout.in_region(510, 43, true));
        assert!(!layout.in_region(510, 44, true));
    }

    #[test]
    fn the_handle_and_the_buttons_share_the_band_without_overlap() {
        for scale in [1.0, 1.25, 1.5, 2.0] {
            let layout = Layout::new(2560, 1440, scale, false);
            let track = layout.track;
            for y in track.y..track.y + track.h {
                for x in track.x..track.x + track.w {
                    let drag = layout.drag_at(x, y);
                    let button = layout.button_at(x, y).is_some();
                    assert!(
                        drag != button,
                        "at {scale}: ({x}, {y}) drag {drag} button {button}"
                    );
                }
            }
            assert!(!layout.drag_at(track.x - 1, 2));
            assert!(!layout.drag_at(track.x, track.y + track.h));
        }
    }

    #[test]
    fn the_readout_sits_in_the_top_left_corner() {
        assert_eq!(
            Layout::new(1280, 720, 1.0, false).readout,
            Rect::new(8, 8, 76, 27)
        );
        assert_eq!(
            Layout::new(1280, 720, 1.5, false).readout,
            Rect::new(12, 12, 114, 41)
        );
    }
}

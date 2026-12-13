use crate::glyphs;
use crate::icons::{self, Icon};
use crate::layout::{BUTTON_INSET_X, BUTTON_INSET_Y, Button, Layout, Rect, Slot, px};
use crate::paint::{Canvas, Color, Shape};

const BACKGROUND: Color = Color::rgba(20, 20, 24, 0.78);
const OUTLINE: Color = Color::rgba(255, 255, 255, 0.22);
const INK: Color = Color::rgba(240, 240, 244, 0.95);
const HOVER: Color = Color::rgba(255, 255, 255, 0.14);
const PRESSED: Color = Color::rgba(255, 255, 255, 0.26);
const PINNED: Color = Color::rgba(110, 170, 255, 0.30);
const PINNED_INK: Color = Color::rgba(160, 205, 255, 1.0);
const CLOSE_HOVER: Color = Color::rgba(220, 50, 50, 0.90);
const DIVIDER: Color = Color::rgba(255, 255, 255, 0.20);
const SAVED_INK: Color = Color::rgba(120, 220, 140, 1.0);

const PILL_RADIUS: f32 = 12.0;
const READOUT_RADIUS: f32 = 8.0;
const HIGHLIGHT_RADIUS: f32 = 8.0;
const DIVIDER_HEIGHT: f32 = 18.0;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PillView {
    pub hover: Option<Button>,
    pub pressed: Option<Button>,
    pub pinned: bool,
    pub full_screen: bool,
    pub saved: bool,
    pub fps: Option<u32>,
}

fn background(canvas: &mut Canvas, radius: f32, scale: f32) {
    let (w, h) = (canvas.width as f32, canvas.height as f32);
    canvas.fill(
        &[Shape::RoundRect {
            x: 0.0,
            y: 0.0,
            w,
            h,
            r: radius * scale,
        }],
        BACKGROUND,
    );
    let inset = 0.5 * scale;
    canvas.fill(
        &[Shape::RoundRectStroke {
            x: inset,
            y: inset,
            w: w - 2.0 * inset,
            h: h - 2.0 * inset,
            r: radius * scale - inset,
            width: scale,
        }],
        OUTLINE,
    );
}

fn text_top(height: u32, scale: f32) -> f32 {
    ((height as f32 - glyphs::HEIGHT * scale) / 2.0).floor()
}

fn fps_text(canvas: &mut Canvas, rect: Rect, fps: Option<u32>, scale: f32) {
    let x = rect.x as f32 + ((rect.w as f32 - glyphs::FPS_TEXT_WIDTH * scale) / 2.0).floor();
    canvas.fill(
        &glyphs::fps_text(fps, x, text_top(canvas.height, scale), scale),
        INK,
    );
}

fn icon_of(button: Button, view: &PillView) -> Icon {
    match button {
        Button::Pin => Icon::Pin,
        Button::Screenshot if view.saved => Icon::Check,
        Button::Screenshot => Icon::Camera,
        Button::Minimize => Icon::Minimize,
        Button::FullScreen if view.full_screen => Icon::Window,
        Button::FullScreen => Icon::FullScreen,
        Button::Close => Icon::Close,
    }
}

fn button(canvas: &mut Canvas, rect: Rect, button: Button, view: &PillView, scale: f32) {
    let pinned = button == Button::Pin && view.pinned;
    let highlight = if view.pressed == Some(button) {
        Some(if button == Button::Close {
            CLOSE_HOVER
        } else {
            PRESSED
        })
    } else if view.hover == Some(button) {
        Some(if button == Button::Close {
            CLOSE_HOVER
        } else {
            HOVER
        })
    } else if pinned {
        Some(PINNED)
    } else {
        None
    };
    if let Some(color) = highlight {
        let (ix, iy) = (px(BUTTON_INSET_X, scale), px(BUTTON_INSET_Y, scale));
        canvas.fill(
            &[Shape::RoundRect {
                x: (rect.x + ix) as f32,
                y: (rect.y + iy) as f32,
                w: (rect.w - 2 * ix) as f32,
                h: (rect.h - 2 * iy) as f32,
                r: HIGHLIGHT_RADIUS * scale,
            }],
            color,
        );
    }
    let ink = if pinned {
        PINNED_INK
    } else if button == Button::Screenshot && view.saved {
        SAVED_INK
    } else {
        INK
    };
    let size = icons::SIZE * scale;
    let ox = rect.x as f32 + ((rect.w as f32 - size) / 2.0).floor();
    let oy = rect.y as f32 + ((rect.h as f32 - size) / 2.0).floor();
    canvas.fill(&icons::shapes(icon_of(button, view), ox, oy, scale), ink);
}

pub fn pill(layout: &Layout, view: &PillView) -> Canvas {
    let scale = layout.scale;
    let mut canvas = Canvas::new(layout.pill.w as u32, layout.pill.h as u32);
    background(&mut canvas, PILL_RADIUS, scale);
    for (slot, rect) in &layout.slots {
        match slot {
            Slot::Button(b) => button(&mut canvas, *rect, *b, view, scale),
            Slot::Divider => {
                let line = px(1.0, scale).max(1);
                let height = DIVIDER_HEIGHT * scale;
                canvas.fill(
                    &[Shape::RoundRect {
                        x: (rect.x + (rect.w - line) / 2) as f32,
                        y: ((rect.h as f32 - height) / 2.0).floor(),
                        w: line as f32,
                        h: height,
                        r: 0.0,
                    }],
                    DIVIDER,
                );
            }
            Slot::Fps => fps_text(&mut canvas, *rect, view.fps, scale),
            Slot::Padding => {}
        }
    }
    canvas
}

pub fn readout(layout: &Layout, fps: Option<u32>) -> Canvas {
    let scale = layout.scale;
    let mut canvas = Canvas::new(layout.readout.w as u32, layout.readout.h as u32);
    background(&mut canvas, READOUT_RADIUS, scale);
    let rect = Rect::new(0, 0, layout.readout.w, layout.readout.h);
    fps_text(&mut canvas, rect, fps, scale);
    canvas
}

/// The band the pill slides through, with the pill `offset` pixels above its resting place and
/// the part of the readout that falls in the band.
pub fn track(layout: &Layout, pill: &Canvas, offset: i32, readout: Option<&Canvas>) -> Canvas {
    let mut canvas = Canvas::new(layout.track.w as u32, layout.track.h as u32);
    if let Some(readout) = readout.filter(|_| layout.readout.intersects(&layout.track)) {
        canvas.draw(
            readout,
            layout.readout.x - layout.track.x,
            layout.readout.y - layout.track.y,
        );
    }
    canvas.draw(pill, 0, layout.pill.y - layout.track.y + offset);
    canvas
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layout() -> Layout {
        Layout::new(1280, 720, 1.0, false)
    }

    #[test]
    fn the_pill_is_dark_with_clear_corners() {
        let canvas = pill(&layout(), &PillView::default());
        assert_eq!((canvas.width, canvas.height), (278, 36));
        assert_eq!(canvas.alpha(0, 0), 0);
        let middle_of_divider_gap = canvas.pixel(80, 3);
        assert!(middle_of_divider_gap >> 24 > 180);
        assert!((middle_of_divider_gap >> 16 & 0xff) < 80);
    }

    #[test]
    fn hover_pin_and_saved_change_the_picture() {
        let plain = pill(&layout(), &PillView::default());
        for view in [
            PillView {
                hover: Some(Button::Minimize),
                ..Default::default()
            },
            PillView {
                pinned: true,
                ..Default::default()
            },
            PillView {
                saved: true,
                ..Default::default()
            },
            PillView {
                full_screen: true,
                ..Default::default()
            },
            PillView {
                fps: Some(60),
                ..Default::default()
            },
        ] {
            assert_ne!(pill(&layout(), &view), plain, "{view:?}");
        }
    }

    #[test]
    fn the_track_moves_the_pill_and_clears_what_it_leaves() {
        let layout = layout();
        let picture = pill(&layout, &PillView::default());
        let rest = track(&layout, &picture, 0, None);
        assert_eq!((rest.width, rest.height), (278, 44));
        assert_eq!(rest.alpha(140, 4), 0);
        assert!(rest.alpha(140, 20) > 0);
        let hidden = track(&layout, &picture, -44, None);
        assert!(hidden.pixels.iter().all(|p| *p == 0));
    }

    #[test]
    fn the_readout_joins_the_track_only_where_they_meet() {
        let narrow = Layout::new(320, 240, 1.0, false);
        let picture = pill(&narrow, &PillView::default());
        let numbers = readout(&narrow, Some(60));
        let band = track(&narrow, &picture, -44, Some(&numbers));
        assert!(band.pixels.iter().any(|p| *p != 0));
        let wide = layout();
        let band = track(
            &wide,
            &pill(&wide, &PillView::default()),
            -44,
            Some(&readout(&wide, Some(60))),
        );
        assert!(band.pixels.iter().all(|p| *p == 0));
    }
}

//! The bar's only text, the frame rate as "60 FPS", drawn as strokes so no font is needed.
//! Glyphs sit in a 7 by 11 box with 2-unit strokes; straight strokes lie on whole units so
//! they are sharp at a pixel ratio of 1.

use crate::paint::Shape;

pub const HEIGHT: f32 = 11.0;
const WIDTH: f32 = 7.0;
const ADVANCE: f32 = 9.0;
const STROKE: f32 = 2.0;
const WORD_GAP: f32 = 6.0;
const DIGITS: usize = 3;

/// Width of the frame-rate text: three digit places, a gap and "FPS".
pub const FPS_TEXT_WIDTH: f32 = 2.0 * (DIGITS as f32 * ADVANCE - (ADVANCE - WIDTH)) + WORD_GAP;

enum Stroke {
    Line(Vec<(f32, f32)>),
    Arc {
        c: (f32, f32),
        r: f32,
        from: f32,
        to: f32,
    },
    Ring {
        c: (f32, f32),
        r: f32,
    },
    Box {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
    },
}

fn strokes(glyph: char) -> Vec<Stroke> {
    use Stroke::*;
    match glyph {
        '0' => vec![Box {
            x: 1.0,
            y: 1.0,
            w: 5.0,
            h: 9.0,
            r: 2.5,
        }],
        '1' => vec![Line(vec![(1.5, 3.0), (4.0, 1.0), (4.0, 10.0)])],
        '2' => vec![
            Arc {
                c: (3.5, 3.5),
                r: 2.5,
                from: 180.0,
                to: 380.0,
            },
            Line(vec![(5.85, 4.36), (1.0, 10.0), (6.0, 10.0)]),
        ],
        '3' => vec![
            Arc {
                c: (3.5, 3.25),
                r: 2.25,
                from: 200.0,
                to: 450.0,
            },
            Arc {
                c: (3.5, 7.75),
                r: 2.25,
                from: 270.0,
                to: 520.0,
            },
        ],
        '4' => vec![Line(vec![(5.0, 10.0), (5.0, 1.0), (1.0, 7.0), (6.0, 7.0)])],
        '5' => vec![
            Line(vec![(6.0, 1.0), (1.5, 1.0), (1.2, 5.0), (2.83, 4.54)]),
            Arc {
                c: (3.3, 7.2),
                r: 2.7,
                from: 260.0,
                to: 495.0,
            },
        ],
        '6' => vec![
            Ring {
                c: (3.5, 7.5),
                r: 2.5,
            },
            Line(vec![(1.0, 7.5), (1.0, 4.0)]),
            Arc {
                c: (3.75, 4.0),
                r: 2.75,
                from: 180.0,
                to: 300.0,
            },
        ],
        '7' => vec![Line(vec![(1.0, 1.0), (6.0, 1.0), (2.5, 10.0)])],
        '8' => vec![
            Ring {
                c: (3.5, 3.25),
                r: 2.25,
            },
            Ring {
                c: (3.5, 7.6),
                r: 2.4,
            },
        ],
        '9' => vec![
            Ring {
                c: (3.5, 3.5),
                r: 2.5,
            },
            Line(vec![(6.0, 3.5), (6.0, 7.0)]),
            Arc {
                c: (3.25, 7.0),
                r: 2.75,
                from: 0.0,
                to: 120.0,
            },
        ],
        '-' => vec![Line(vec![(1.5, 6.0), (5.5, 6.0)])],
        'F' => vec![
            Line(vec![(6.0, 1.0), (1.0, 1.0), (1.0, 10.0)]),
            Line(vec![(1.0, 5.0), (5.0, 5.0)]),
        ],
        'P' => vec![
            Line(vec![(1.0, 10.0), (1.0, 1.0), (3.5, 1.0)]),
            Arc {
                c: (3.5, 3.5),
                r: 2.5,
                from: 270.0,
                to: 450.0,
            },
            Line(vec![(3.5, 6.0), (1.0, 6.0)]),
        ],
        'S' => vec![
            Arc {
                c: (3.5, 3.25),
                r: 2.25,
                from: 340.0,
                to: 90.0,
            },
            Arc {
                c: (3.5, 7.75),
                r: 2.25,
                from: 270.0,
                to: 520.0,
            },
        ],
        _ => Vec::new(),
    }
}

fn arc_points(c: (f32, f32), r: f32, from: f32, to: f32) -> Vec<(f32, f32)> {
    let steps = (((to - from).abs() / 15.0).ceil() as usize).max(2);
    (0..=steps)
        .map(|i| {
            let angle = (from + (to - from) * i as f32 / steps as f32).to_radians();
            (c.0 + r * angle.cos(), c.1 + r * angle.sin())
        })
        .collect()
}

fn polyline(points: &[(f32, f32)], ox: f32, oy: f32, scale: f32, out: &mut Vec<Shape>) {
    let at = |p: (f32, f32)| (ox + p.0 * scale, oy + p.1 * scale);
    for pair in points.windows(2) {
        out.push(Shape::Segment {
            a: at(pair[0]),
            b: at(pair[1]),
            width: STROKE * scale,
        });
    }
}

/// The glyph's shapes with its box's top left corner at (ox, oy).
pub fn glyph(c: char, ox: f32, oy: f32, scale: f32) -> Vec<Shape> {
    let mut out = Vec::new();
    for stroke in strokes(c) {
        match stroke {
            Stroke::Line(points) => polyline(&points, ox, oy, scale, &mut out),
            Stroke::Arc { c, r, from, to } => {
                polyline(&arc_points(c, r, from, to), ox, oy, scale, &mut out)
            }
            Stroke::Ring { c, r } => out.push(Shape::Ring {
                c: (ox + c.0 * scale, oy + c.1 * scale),
                r: r * scale,
                width: STROKE * scale,
            }),
            Stroke::Box { x, y, w, h, r } => out.push(Shape::RoundRectStroke {
                x: ox + x * scale,
                y: oy + y * scale,
                w: w * scale,
                h: h * scale,
                r: r * scale,
                width: STROKE * scale,
            }),
        }
    }
    out
}

/// The digits of a frame rate right-aligned in three places, or two dashes when it is not known yet.
pub fn fps_digits(value: Option<u32>) -> String {
    match value {
        Some(v) => format!("{:>width$}", v.min(999), width = DIGITS),
        None => format!("{:>width$}", "--", width = DIGITS),
    }
}

/// Shapes of the frame-rate text with its top left corner at (x, y); the width never changes.
pub fn fps_text(value: Option<u32>, x: f32, y: f32, scale: f32) -> Vec<Shape> {
    let mut out = Vec::new();
    for (i, c) in fps_digits(value).chars().enumerate() {
        out.extend(glyph(c, x + i as f32 * ADVANCE * scale, y, scale));
    }
    let word = x + (DIGITS as f32 * ADVANCE - (ADVANCE - WIDTH) + WORD_GAP) * scale;
    for (i, c) in "FPS".chars().enumerate() {
        out.extend(glyph(c, word + i as f32 * ADVANCE * scale, y, scale));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{Canvas, Color};

    fn ink(shapes: &[Shape], w: u32, h: u32) -> Canvas {
        let mut canvas = Canvas::new(w, h);
        canvas.fill(shapes, Color::rgba(255, 255, 255, 1.0));
        canvas
    }

    #[test]
    fn every_glyph_has_ink_inside_its_box() {
        for c in "0123456789-FPS".chars() {
            let canvas = ink(&glyph(c, 2.0, 2.0, 1.0), 11, 15);
            let lit = canvas.pixels.iter().filter(|p| **p >> 24 > 0).count();
            assert!(lit > 6, "{c} has {lit} pixels");
            for y in 0..15 {
                for x in 0..11 {
                    let inside = (2..=9).contains(&x) && (2..=13).contains(&y);
                    assert!(inside || canvas.alpha(x, y) == 0, "{c} spills at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn glyphs_are_told_apart() {
        let pictures: Vec<_> = "0123456789FPS"
            .chars()
            .map(|c| ink(&glyph(c, 0.0, 0.0, 1.0), 7, 11).pixels)
            .collect();
        for i in 0..pictures.len() {
            for j in i + 1..pictures.len() {
                assert_ne!(pictures[i], pictures[j]);
            }
        }
    }

    #[test]
    fn straight_stems_are_sharp_at_ratio_one() {
        let canvas = ink(&glyph('F', 0.0, 0.0, 1.0), 7, 11);
        assert_eq!(canvas.alpha(0, 6), 255);
        assert_eq!(canvas.alpha(1, 6), 255);
        assert_eq!(canvas.alpha(2, 7), 0);
    }

    #[test]
    fn the_frame_rate_keeps_a_fixed_width() {
        assert_eq!(fps_digits(Some(7)), "  7");
        assert_eq!(fps_digits(Some(60)), " 60");
        assert_eq!(fps_digits(Some(1440)), "999");
        assert_eq!(fps_digits(None), " --");
        assert_eq!(FPS_TEXT_WIDTH, 56.0);
        let right_edge = |value| {
            let canvas = ink(&fps_text(value, 0.0, 0.0, 1.0), 60, 11);
            (0..60)
                .rev()
                .find(|x| (0..11).any(|y| canvas.alpha(*x, y) > 0))
        };
        assert_eq!(right_edge(Some(7)), right_edge(Some(144)));
        assert!(right_edge(Some(60)).unwrap() < 56);
    }
}

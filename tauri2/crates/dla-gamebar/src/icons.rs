//! Outline icons of our own on a 20-unit grid with 2-unit strokes; straight strokes lie on whole
//! units so they are sharp at a pixel ratio of 1.

use crate::paint::Shape;

pub const SIZE: f32 = 20.0;
const STROKE: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Pin,
    Camera,
    Check,
    Minimize,
    FullScreen,
    Window,
    Close,
}

fn lines(icon: Icon) -> Vec<Vec<(f32, f32)>> {
    match icon {
        Icon::Pin => vec![
            vec![(7.0, 2.0), (13.0, 2.0)],
            vec![
                (8.0, 2.0),
                (8.0, 8.0),
                (5.0, 12.0),
                (15.0, 12.0),
                (12.0, 8.0),
                (12.0, 2.0),
            ],
            vec![(10.0, 12.0), (10.0, 18.0)],
        ],
        Icon::Camera => vec![vec![(7.0, 6.0), (8.0, 3.0), (12.0, 3.0), (13.0, 6.0)]],
        Icon::Check => vec![vec![(4.0, 10.0), (8.0, 14.0), (16.0, 6.0)]],
        Icon::Minimize => vec![vec![(5.0, 10.0), (15.0, 10.0)]],
        Icon::FullScreen => vec![
            vec![(3.0, 7.0), (3.0, 3.0), (7.0, 3.0)],
            vec![(13.0, 3.0), (17.0, 3.0), (17.0, 7.0)],
            vec![(17.0, 13.0), (17.0, 17.0), (13.0, 17.0)],
            vec![(7.0, 17.0), (3.0, 17.0), (3.0, 13.0)],
        ],
        Icon::Window => vec![
            vec![(7.0, 3.0), (7.0, 7.0), (3.0, 7.0)],
            vec![(13.0, 3.0), (13.0, 7.0), (17.0, 7.0)],
            vec![(17.0, 13.0), (13.0, 13.0), (13.0, 17.0)],
            vec![(3.0, 13.0), (7.0, 13.0), (7.0, 17.0)],
        ],
        Icon::Close => vec![
            vec![(5.0, 5.0), (15.0, 15.0)],
            vec![(15.0, 5.0), (5.0, 15.0)],
        ],
    }
}

/// The icon's shapes with its grid's top left corner at (ox, oy).
pub fn shapes(icon: Icon, ox: f32, oy: f32, scale: f32) -> Vec<Shape> {
    let at = |p: (f32, f32)| (ox + p.0 * scale, oy + p.1 * scale);
    let mut out = Vec::new();
    for line in lines(icon) {
        for pair in line.windows(2) {
            out.push(Shape::Segment {
                a: at(pair[0]),
                b: at(pair[1]),
                width: STROKE * scale,
            });
        }
    }
    if icon == Icon::Camera {
        out.push(Shape::RoundRectStroke {
            x: ox + 2.0 * scale,
            y: oy + 6.0 * scale,
            w: 16.0 * scale,
            h: 10.0 * scale,
            r: 2.0 * scale,
            width: STROKE * scale,
        });
        out.push(Shape::Ring {
            c: at((10.0, 11.0)),
            r: 3.0 * scale,
            width: STROKE * scale,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paint::{Canvas, Color};

    const ALL: [Icon; 7] = [
        Icon::Pin,
        Icon::Camera,
        Icon::Check,
        Icon::Minimize,
        Icon::FullScreen,
        Icon::Window,
        Icon::Close,
    ];

    fn ink(icon: Icon, scale: f32) -> Canvas {
        let size = (SIZE * scale) as u32;
        let mut canvas = Canvas::new(size, size);
        canvas.fill(
            &shapes(icon, 0.0, 0.0, scale),
            Color::rgba(255, 255, 255, 1.0),
        );
        canvas
    }

    #[test]
    fn icons_stay_inside_their_grid_and_differ() {
        let pictures: Vec<_> = ALL.iter().map(|icon| ink(*icon, 1.0)).collect();
        for (icon, picture) in ALL.iter().zip(&pictures) {
            let edge = (0..20).any(|i| {
                picture.alpha(i, 0) > 0
                    || picture.alpha(0, i) > 0
                    || picture.alpha(i, 19) > 0
                    || picture.alpha(19, i) > 0
            });
            assert!(!edge, "{icon:?} touches the grid's edge");
        }
        for i in 0..pictures.len() {
            for j in i + 1..pictures.len() {
                assert_ne!(pictures[i].pixels, pictures[j].pixels);
            }
        }
    }

    #[test]
    fn minimize_is_two_whole_rows_at_ratio_one_and_four_at_two() {
        let one = ink(Icon::Minimize, 1.0);
        assert_eq!(
            (
                one.alpha(10, 8),
                one.alpha(10, 9),
                one.alpha(10, 10),
                one.alpha(10, 11)
            ),
            (0, 255, 255, 0)
        );
        let two = ink(Icon::Minimize, 2.0);
        assert_eq!(
            (
                two.alpha(20, 17),
                two.alpha(20, 18),
                two.alpha(20, 21),
                two.alpha(20, 22)
            ),
            (0, 255, 255, 0)
        );
    }
}

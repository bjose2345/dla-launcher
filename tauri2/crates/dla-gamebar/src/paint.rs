#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Color {
    pub const fn rgba(r: u8, g: u8, b: u8, a: f32) -> Self {
        Self {
            r: r as f32 / 255.0,
            g: g as f32 / 255.0,
            b: b as f32 / 255.0,
            a,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shape {
    Segment {
        a: (f32, f32),
        b: (f32, f32),
        width: f32,
    },
    Ring {
        c: (f32, f32),
        r: f32,
        width: f32,
    },
    RoundRect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
    },
    RoundRectStroke {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        r: f32,
        width: f32,
    },
}

impl Shape {
    fn bounds(&self) -> (f32, f32, f32, f32) {
        let (x0, y0, x1, y1) = match *self {
            Shape::Segment { a, b, width } => (
                a.0.min(b.0) - width,
                a.1.min(b.1) - width,
                a.0.max(b.0) + width,
                a.1.max(b.1) + width,
            ),
            Shape::Ring { c, r, width } => (
                c.0 - r - width,
                c.1 - r - width,
                c.0 + r + width,
                c.1 + r + width,
            ),
            Shape::RoundRect { x, y, w, h, .. } => (x, y, x + w, y + h),
            Shape::RoundRectStroke {
                x, y, w, h, width, ..
            } => (x - width, y - width, x + w + width, y + h + width),
        };
        (x0 - 1.0, y0 - 1.0, x1 + 1.0, y1 + 1.0)
    }

    fn distance(&self, px: f32, py: f32) -> f32 {
        match *self {
            Shape::Segment { a, b, width } => segment_distance(px, py, a, b) - width / 2.0,
            Shape::Ring { c, r, width } => ((px - c.0).hypot(py - c.1) - r).abs() - width / 2.0,
            Shape::RoundRect { x, y, w, h, r } => round_rect_distance(px, py, x, y, w, h, r),
            Shape::RoundRectStroke {
                x,
                y,
                w,
                h,
                r,
                width,
            } => round_rect_distance(px, py, x, y, w, h, r).abs() - width / 2.0,
        }
    }
}

fn segment_distance(px: f32, py: f32, a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx * dx + dy * dy;
    let t = if length > 0.0 {
        (((px - a.0) * dx + (py - a.1) * dy) / length).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - a.0 - t * dx).hypot(py - a.1 - t * dy)
}

fn round_rect_distance(px: f32, py: f32, x: f32, y: f32, w: f32, h: f32, r: f32) -> f32 {
    let (hx, hy) = (w / 2.0, h / 2.0);
    let r = r.min(hx).min(hy);
    let qx = (px - x - hx).abs() - (hx - r);
    let qy = (py - y - hy).abs() - (hy - r);
    qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r
}

/// Premultiplied 0xAARRGGBB pixels, the layout of a depth-32 X image on a little-endian machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

impl Canvas {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize],
        }
    }

    #[cfg(test)]
    pub fn pixel(&self, x: u32, y: u32) -> u32 {
        self.pixels[(y * self.width + x) as usize]
    }

    #[cfg(test)]
    pub fn alpha(&self, x: u32, y: u32) -> u8 {
        (self.pixel(x, y) >> 24) as u8
    }

    /// Paints the union of the shapes once, so overlapping strokes do not darken where they meet.
    pub fn fill(&mut self, shapes: &[Shape], color: Color) {
        if shapes.is_empty() || self.width == 0 || self.height == 0 {
            return;
        }
        let boxes: Vec<_> = shapes.iter().map(Shape::bounds).collect();
        let (mut x0, mut y0, mut x1, mut y1) = boxes[0];
        for b in &boxes[1..] {
            x0 = x0.min(b.0);
            y0 = y0.min(b.1);
            x1 = x1.max(b.2);
            y1 = y1.max(b.3);
        }
        let xs = x0.floor().max(0.0) as u32;
        let ys = y0.floor().max(0.0) as u32;
        let xe = (x1.ceil().max(0.0) as u32).min(self.width);
        let ye = (y1.ceil().max(0.0) as u32).min(self.height);
        for y in ys..ye {
            let py = y as f32 + 0.5;
            for x in xs..xe {
                let px = x as f32 + 0.5;
                let mut coverage = 0.0f32;
                for (shape, b) in shapes.iter().zip(&boxes) {
                    if px < b.0 || px > b.2 || py < b.1 || py > b.3 {
                        continue;
                    }
                    coverage = coverage.max((0.5 - shape.distance(px, py)).clamp(0.0, 1.0));
                    if coverage >= 1.0 {
                        break;
                    }
                }
                if coverage > 0.0 {
                    let index = (y * self.width + x) as usize;
                    self.pixels[index] = over(premultiply(color, coverage), self.pixels[index]);
                }
            }
        }
    }

    /// Composites `source` over this canvas with its top left corner at (x, y).
    pub fn draw(&mut self, source: &Canvas, x: i32, y: i32) {
        for sy in 0..source.height as i32 {
            let dy = y + sy;
            if dy < 0 || dy >= self.height as i32 {
                continue;
            }
            for sx in 0..source.width as i32 {
                let dx = x + sx;
                if dx < 0 || dx >= self.width as i32 {
                    continue;
                }
                let s = source.pixels[(sy as u32 * source.width + sx as u32) as usize];
                if s >> 24 == 0 {
                    continue;
                }
                let index = (dy as u32 * self.width + dx as u32) as usize;
                self.pixels[index] = over(s, self.pixels[index]);
            }
        }
    }

    pub fn to_bytes(&self) -> Vec<u8> {
        self.pixels.iter().flat_map(|p| p.to_le_bytes()).collect()
    }
}

fn premultiply(color: Color, coverage: f32) -> u32 {
    let a = (color.a * coverage).clamp(0.0, 1.0);
    let channel = |v: f32| (v * a * 255.0).round() as u32;
    ((a * 255.0).round() as u32) << 24
        | channel(color.r) << 16
        | channel(color.g) << 8
        | channel(color.b)
}

fn over(source: u32, target: u32) -> u32 {
    let sa = source >> 24;
    if sa == 255 {
        return source;
    }
    let inverse = 255 - sa;
    let mut out = 0u32;
    for shift in [0, 8, 16, 24] {
        let s = (source >> shift) & 0xff;
        let t = (target >> shift) & 0xff;
        let v = (s + (t * inverse + 127) / 255).min(255);
        out |= v << shift;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: Color = Color::rgba(255, 255, 255, 1.0);

    #[test]
    fn a_horizontal_stroke_on_whole_pixels_is_sharp() {
        let mut canvas = Canvas::new(20, 20);
        canvas.fill(
            &[Shape::Segment {
                a: (4.0, 10.0),
                b: (16.0, 10.0),
                width: 2.0,
            }],
            WHITE,
        );
        assert_eq!(canvas.alpha(10, 8), 0);
        assert_eq!(canvas.alpha(10, 9), 255);
        assert_eq!(canvas.alpha(10, 10), 255);
        assert_eq!(canvas.alpha(10, 11), 0);
    }

    #[test]
    fn round_rect_corners_stay_clear_and_the_middle_is_filled() {
        let mut canvas = Canvas::new(40, 20);
        canvas.fill(
            &[Shape::RoundRect {
                x: 0.0,
                y: 0.0,
                w: 40.0,
                h: 20.0,
                r: 8.0,
            }],
            Color::rgba(10, 20, 30, 0.5),
        );
        assert_eq!(canvas.alpha(0, 0), 0);
        assert_eq!(canvas.alpha(20, 10), 128);
        assert_eq!(canvas.pixel(20, 10) & 0xff, (30.0f32 * 0.5).round() as u32);
    }

    #[test]
    fn overlapping_strokes_paint_once() {
        let mut canvas = Canvas::new(20, 20);
        let half = Color::rgba(255, 255, 255, 0.5);
        canvas.fill(
            &[
                Shape::Segment {
                    a: (2.0, 10.0),
                    b: (18.0, 10.0),
                    width: 2.0,
                },
                Shape::Segment {
                    a: (10.0, 2.0),
                    b: (10.0, 18.0),
                    width: 2.0,
                },
            ],
            half,
        );
        assert_eq!(canvas.alpha(9, 9), canvas.alpha(4, 9));
    }

    #[test]
    fn drawing_composites_over_and_clips() {
        let mut target = Canvas::new(4, 4);
        target.pixels.fill(0xff00_0000);
        let mut source = Canvas::new(2, 2);
        source.pixels.fill(0x8080_8080);
        target.draw(&source, 3, 3);
        assert_eq!(target.pixel(3, 3), 0xff80_8080);
        assert_eq!(target.pixel(2, 2), 0xff00_0000);
        assert_eq!(target.to_bytes()[60..64], [0x80, 0x80, 0x80, 0xff]);
    }
}

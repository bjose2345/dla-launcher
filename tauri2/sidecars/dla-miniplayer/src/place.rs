//! Where the bar goes, in the desktop's physical pixels (the unit of `place` and `moved`).

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Rect {
    fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    fn overlap(&self, other: &Rect) -> i64 {
        let width = self.right().min(other.right()) - i64::from(self.x.max(other.x));
        let height = self.bottom().min(other.bottom()) - i64::from(self.y.max(other.y));
        width.max(0).saturating_mul(height.max(0))
    }

    fn intersect(&self, other: &Rect) -> Option<Rect> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let width = self.right().min(other.right()) - i64::from(x);
        let height = self.bottom().min(other.bottom()) - i64::from(y);
        Some(Rect {
            x,
            y,
            width: u32::try_from(width).ok().filter(|width| *width > 0)?,
            height: u32::try_from(height).ok().filter(|height| *height > 0)?,
        })
    }

    fn distance_squared(&self, x: i64, y: i64) -> i64 {
        let dx = (i64::from(self.x) - x).max(x - self.right()).max(0);
        let dy = (i64::from(self.y) - y).max(y - self.bottom()).max(0);
        dx.saturating_mul(dx).saturating_add(dy.saturating_mul(dy))
    }
}

/// The monitor the bar overlaps most, else the nearest one.
fn monitor_of<'a>(bar: &Rect, monitors: &'a [Rect]) -> Option<&'a Rect> {
    let center = (
        i64::from(bar.x) + i64::from(bar.width) / 2,
        i64::from(bar.y) + i64::from(bar.height) / 2,
    );
    monitors.iter().max_by_key(|monitor| {
        (
            monitor.overlap(bar),
            -monitor.distance_squared(center.0, center.1),
        )
    })
}

/// Keeps the whole bar on one monitor: the one it overlaps most, else the nearest one.
pub fn clamp(origin: (i32, i32), size: (u32, u32), monitors: &[Rect]) -> (i32, i32) {
    let bar = Rect {
        x: origin.0,
        y: origin.1,
        width: size.0,
        height: size.1,
    };
    let Some(monitor) = monitor_of(&bar, monitors) else {
        return origin;
    };
    (
        fit(origin.0, size.0, monitor.x, monitor.width),
        fit(origin.1, size.1, monitor.y, monitor.height),
    )
}

fn fit(start: i32, length: u32, low: i32, span: u32) -> i32 {
    let high = i64::from(low) + i64::from(span) - i64::from(length);
    let start = i64::from(start).min(high).max(i64::from(low));
    i32::try_from(start).unwrap_or(low)
}

/// The bar's size in physical pixels: its width, and its height with captions off (short) and
/// on (tall).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Sizes {
    pub width: u32,
    pub short: u32,
    pub tall: u32,
}

impl Sizes {
    fn short_size(&self) -> (u32, u32) {
        (self.width, self.short)
    }

    fn tall_size(&self) -> (u32, u32) {
        (self.width, self.tall)
    }

    fn growth(&self) -> i64 {
        i64::from(self.tall) - i64::from(self.short)
    }
}

pub struct Screen<'a> {
    pub monitors: &'a [Rect],
    pub work_area: Option<Rect>,
}

/// Whether the short bar at `short` grows upward: its middle is in the lower half of the work
/// area on its monitor.
fn grows_up(short: (i32, i32), sizes: Sizes, screen: &Screen) -> bool {
    let bar = Rect {
        x: short.0,
        y: short.1,
        width: sizes.width,
        height: sizes.short,
    };
    let area = monitor_of(&bar, screen.monitors)
        .map(|monitor| {
            screen
                .work_area
                .and_then(|work| monitor.intersect(&work))
                .unwrap_or(*monitor)
        })
        .or(screen.work_area);
    area.is_some_and(|area| {
        i64::from(bar.y) * 2 + i64::from(bar.height)
            > i64::from(area.y) * 2 + i64::from(area.height)
    })
}

fn shifted(y: i32, by: i64) -> i32 {
    i32::try_from((i64::from(y) + by).clamp(i64::from(i32::MIN), i64::from(i32::MAX))).unwrap_or(y)
}

/// The top left of a bar `sizes.tall` high grown from the short bar at `short`: up from its
/// bottom edge in the lower half, down from its top edge in the upper half, then kept on its
/// monitor.
pub fn grown(short: (i32, i32), sizes: Sizes, screen: &Screen) -> (i32, i32) {
    let top = if grows_up(short, sizes, screen) {
        shifted(short.1, -sizes.growth())
    } else {
        short.1
    };
    clamp((short.0, top), sizes.tall_size(), screen.monitors)
}

/// The short bar's top left whose grown bar is the bar `sizes.tall` high at `tall`: the inverse
/// of [`grown`] for a bar the player moved. Near the half line both edges can fit; the bar's own
/// half then decides.
pub fn shrunk(tall: (i32, i32), sizes: Sizes, screen: &Screen) -> (i32, i32) {
    let up = (tall.0, shifted(tall.1, sizes.growth()));
    let down = tall;
    let short = match (grows_up(up, sizes, screen), grows_up(down, sizes, screen)) {
        (true, true) => up,
        (false, false) => down,
        _ => {
            let middle = shifted(tall.1, sizes.growth() / 2);
            if grows_up((tall.0, middle), sizes, screen) {
                up
            } else {
                down
            }
        }
    };
    clamp(short, sizes.short_size(), screen.monitors)
}

/// Where the bar is. The short bar's top left (captions off) is the one place kept:
/// `hello.place`, `place` and `moved` all mean it, and only a move by the player changes it. The
/// window, `height` high, is grown from it by the half rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    sizes: Sizes,
    short: (i32, i32),
    height: u32,
    window: (i32, i32),
}

/// Where the short bar sits in the window and the edge it keeps, in physical pixels: enough to
/// draw a bar of any height in the window at the right place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    pub height: u32,
    pub short: u32,
    pub short_top: u32,
    pub grows_up: bool,
}

impl Frame {
    /// The top of a bar `drawn` high inside the window: it keeps the short bar's bottom edge in
    /// the lower half and its top edge in the upper half, and stays inside the window.
    pub fn top(&self, drawn: u32) -> u32 {
        let drawn = drawn.min(self.height);
        let top = if self.grows_up {
            (self.short_top + self.short).saturating_sub(drawn)
        } else {
            self.short_top
        };
        top.min(self.height - drawn)
    }
}

/// What a window that stood still somewhere new changed: the short place to report as `moved`,
/// and where the window has to go when the edge the bar keeps changed sides.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Settled {
    pub moved: Option<(i32, i32)>,
    pub window: Option<(i32, i32)>,
}

impl Placement {
    pub fn open(
        place: Option<(i32, i32)>,
        primary: Option<usize>,
        sizes: Sizes,
        height: u32,
        screen: &Screen,
    ) -> Self {
        let short = match place {
            Some(place) => clamp(place, sizes.short_size(), screen.monitors),
            None => default_origin(screen.monitors, primary, sizes.short_size()),
        };
        let mut placement = Self {
            sizes,
            short,
            height: sizes.short,
            window: short,
        };
        placement.set_height(height, screen);
        placement
    }

    pub fn size(&self) -> (u32, u32) {
        (self.sizes.width, self.height)
    }

    /// The window's top left.
    pub fn window(&self) -> (i32, i32) {
        self.window
    }

    pub fn frame(&self, screen: &Screen) -> Frame {
        let room = i64::from(self.height - self.sizes.short);
        let offset = i64::from(self.short.1) - i64::from(self.window.1);
        Frame {
            height: self.height,
            short: self.sizes.short,
            short_top: offset.clamp(0, room) as u32,
            grows_up: grows_up(self.short, self.sizes, screen),
        }
    }

    fn grown(&self, screen: &Screen) -> (i32, i32) {
        let window = Sizes {
            tall: self.height,
            ..self.sizes
        };
        grown(self.short, window, screen)
    }

    pub fn place(&mut self, place: (i32, i32), screen: &Screen) {
        self.short = clamp(place, self.sizes.short_size(), screen.monitors);
        self.window = self.grown(screen);
    }

    /// A new window height, from the short bar's up to the tall one's; the short place stays.
    /// Returns whether the window changes.
    pub fn set_height(&mut self, height: u32, screen: &Screen) -> bool {
        let height = height.clamp(self.sizes.short, self.sizes.tall.max(self.sizes.short));
        let before = (self.height, self.window);
        self.height = height;
        self.window = self.grown(screen);
        (self.height, self.window) != before
    }

    /// The window stood still at `at` with a bar `drawn` high in it. When that is not where it
    /// was put, the player moved it: the short place becomes the one whose bar of that height
    /// is where the player left it, by the inverse of the growth. The window stays there unless
    /// the edge the bar keeps changed sides; then it goes where the new short place puts it, so
    /// that the bar on screen stays where it is.
    pub fn settled(&mut self, at: (i32, i32), drawn: u32, screen: &Screen) -> Settled {
        if at == self.window {
            return Settled::default();
        }
        let before = self.frame(screen);
        let drawn = drawn.clamp(self.sizes.short, self.height);
        let visible = (at.0, shifted(at.1, i64::from(before.top(drawn))));
        let bar = Sizes {
            tall: drawn,
            ..self.sizes
        };
        let short = shrunk(visible, bar, screen);
        let moved = (short != self.short).then_some(short);
        self.short = short;
        self.window = at;
        let mut window = None;
        if grows_up(short, self.sizes, screen) != before.grows_up {
            self.window = self.grown(screen);
            window = (self.window != at).then_some(self.window);
        }
        Settled { moved, window }
    }
}

/// The bottom right of the primary monitor, clear of a panel along its bottom edge.
pub fn default_origin(monitors: &[Rect], primary: Option<usize>, size: (u32, u32)) -> (i32, i32) {
    let Some(monitor) = primary
        .and_then(|index| monitors.get(index))
        .or_else(|| monitors.first())
    else {
        return (0, 0);
    };
    let origin = (
        monitor.right() - i64::from(size.0) - 32,
        monitor.bottom() - i64::from(size.1) - 72,
    );
    clamp(
        (
            i32::try_from(origin.0).unwrap_or(monitor.x),
            i32::try_from(origin.1).unwrap_or(monitor.y),
        ),
        size,
        monitors,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEFT: Rect = Rect {
        x: 0,
        y: 0,
        width: 1920,
        height: 1080,
    };
    const RIGHT: Rect = Rect {
        x: 1920,
        y: 200,
        width: 1280,
        height: 1024,
    };
    const BAR: (u32, u32) = (420, 72);

    #[test]
    fn a_place_inside_a_monitor_is_kept() {
        assert_eq!(clamp((100, 300), BAR, &[LEFT, RIGHT]), (100, 300));
        assert_eq!(clamp((2000, 900), BAR, &[LEFT, RIGHT]), (2000, 900));
    }

    #[test]
    fn a_bar_across_an_edge_moves_onto_the_monitor_it_overlaps_most() {
        assert_eq!(clamp((1800, 500), BAR, &[LEFT, RIGHT]), (1920, 500));
        assert_eq!(clamp((1600, 500), BAR, &[LEFT, RIGHT]), (1500, 500));
        assert_eq!(clamp((-50, -20), BAR, &[LEFT]), (0, 0));
    }

    #[test]
    fn a_place_off_every_monitor_goes_to_the_nearest() {
        assert_eq!(clamp((5000, 5000), BAR, &[LEFT, RIGHT]), (2780, 1152));
        assert_eq!(clamp((-900, 50), BAR, &[LEFT, RIGHT]), (0, 50));
        assert_eq!(clamp((2500, 0), BAR, &[LEFT, RIGHT]), (2500, 200));
    }

    #[test]
    fn a_bar_larger_than_the_monitor_starts_at_its_corner() {
        let small = Rect {
            x: 10,
            y: 10,
            width: 300,
            height: 50,
        };
        assert_eq!(clamp((40, 40), BAR, &[small]), (10, 10));
    }

    #[test]
    fn without_monitors_the_place_is_kept() {
        assert_eq!(clamp((-7, 9), BAR, &[]), (-7, 9));
        assert_eq!(default_origin(&[], None, BAR), (0, 0));
    }

    #[test]
    fn the_default_is_the_bottom_right_of_the_primary_monitor() {
        assert_eq!(default_origin(&[LEFT, RIGHT], Some(1), BAR), (2748, 1080));
        assert_eq!(default_origin(&[LEFT, RIGHT], None, BAR), (1468, 936));
    }

    const SCALE_2: Sizes = Sizes {
        width: 940,
        short: 188,
        tall: 422,
    };

    fn on(monitors: &[Rect]) -> Screen<'_> {
        Screen {
            monitors,
            work_area: None,
        }
    }

    #[test]
    fn a_bar_in_the_lower_half_grows_up_from_its_bottom_edge() {
        let screen = on(&[LEFT]);
        assert_eq!(grown((900, 800), SCALE_2, &screen), (900, 566));
        assert_eq!(shrunk((900, 566), SCALE_2, &screen), (900, 800));
    }

    #[test]
    fn a_bar_in_the_upper_half_grows_down_from_its_top_edge() {
        let screen = on(&[LEFT]);
        assert_eq!(grown((900, 100), SCALE_2, &screen), (900, 100));
        assert_eq!(shrunk((900, 100), SCALE_2, &screen), (900, 100));
        let middle = (1080 - 188) / 2;
        assert_eq!(grown((0, middle), SCALE_2, &screen), (0, middle));
        assert_eq!(
            grown((0, middle + 1), SCALE_2, &screen),
            (0, middle + 1 - 234)
        );
    }

    #[test]
    fn the_halves_are_those_of_the_work_area_on_the_bars_monitor() {
        let panel_on_top = Rect {
            x: 0,
            y: 600,
            width: 3200,
            height: 624,
        };
        let worked = Screen {
            monitors: &[LEFT, RIGHT],
            work_area: Some(panel_on_top),
        };
        assert_eq!(grown((300, 650), SCALE_2, &worked), (300, 650));
        assert_eq!(grown((300, 650), SCALE_2, &on(&[LEFT, RIGHT])), (300, 416));
        assert_eq!(grown((2000, 700), SCALE_2, &worked), (2000, 700));
        assert_eq!(grown((2000, 1000), SCALE_2, &worked), (2000, 766));
    }

    #[test]
    fn a_growing_bar_stays_on_its_monitor() {
        assert_eq!(grown((900, 950), SCALE_2, &on(&[LEFT])), (900, 658));
        assert_eq!(grown((900, -60), SCALE_2, &on(&[LEFT])), (900, 0));
        assert_eq!(grown((900, 40), SCALE_2, &on(&[])), (900, 40));
    }

    fn sizes(scale: u32) -> Sizes {
        Sizes {
            width: 470 * scale,
            short: 94 * scale,
            tall: 211 * scale,
        }
    }

    /// Screens with the clamps the round trip must survive: a plain monitor, panels above and
    /// below, two monitors, a work area lower than the tall bar, a monitor lower than it.
    fn screens(scale: u32) -> Vec<(Vec<Rect>, Option<Rect>)> {
        let s = |value: u32| value * scale;
        let main = Rect {
            x: 0,
            y: 0,
            width: s(1280),
            height: s(800),
        };
        let side = Rect {
            x: s(1280) as i32,
            y: s(120) as i32,
            width: s(1024),
            height: s(768),
        };
        let low = Rect {
            x: 0,
            y: 0,
            width: s(1280),
            height: s(180),
        };
        vec![
            (vec![main], None),
            (
                vec![main],
                Some(Rect {
                    x: 0,
                    y: s(32) as i32,
                    width: s(1280),
                    height: s(720),
                }),
            ),
            (
                vec![main, side],
                Some(Rect {
                    x: 0,
                    y: s(32) as i32,
                    width: s(2304),
                    height: s(856),
                }),
            ),
            (
                vec![main],
                Some(Rect {
                    x: 0,
                    y: s(600) as i32,
                    width: s(1280),
                    height: s(200),
                }),
            ),
            (vec![low], None),
        ]
    }

    /// Places to try on a screen: a grid, every edge, the half line of each work area and the
    /// pixels around it, and places off the screen.
    fn places(monitors: &[Rect], work_area: Option<Rect>, sizes: Sizes) -> Vec<(i32, i32)> {
        let mut ys = vec![-500, -1, 0, 1];
        let mut xs = vec![-500, 0, 7];
        for monitor in monitors {
            let area = work_area
                .and_then(|work| monitor.intersect(&work))
                .unwrap_or(*monitor);
            let half =
                (i64::from(area.y) * 2 + i64::from(area.height) - i64::from(sizes.short)) / 2;
            for delta in -2..=2 {
                ys.push((half + delta) as i32);
            }
            for step in 0..=10 {
                ys.push(monitor.y + (monitor.height as i32) * step / 10);
                xs.push(monitor.x + (monitor.width as i32) * step / 10);
            }
            ys.push(monitor.bottom() as i32 - sizes.short as i32);
            ys.push(monitor.bottom() as i32 - sizes.tall as i32);
            ys.push(area.y);
            ys.push(area.bottom() as i32 - sizes.short as i32);
            xs.push(monitor.right() as i32 - sizes.width as i32);
        }
        ys.push(100_000);
        xs.push(100_000);
        xs.iter()
            .flat_map(|x| ys.iter().map(move |y| (*x, *y)))
            .collect()
    }

    fn every_case(mut check: impl FnMut(&Screen, Sizes, (i32, i32))) {
        for scale in [1, 2] {
            let sizes = sizes(scale);
            for (monitors, work_area) in screens(scale) {
                let screen = Screen {
                    monitors: &monitors,
                    work_area,
                };
                for place in places(&monitors, work_area, sizes) {
                    check(&screen, sizes, place);
                }
            }
        }
    }

    /// The heights a bar takes in those cases: short, one row of English, one row of each
    /// script, and the tall bar.
    fn heights(sizes: Sizes) -> [u32; 4] {
        let scale = sizes.short / 94;
        [sizes.short, 123 * scale, 161 * scale, sizes.tall]
    }

    fn on_screen(bar: &Placement, drawn: u32, screen: &Screen) -> (i32, i32) {
        let (x, y) = bar.window();
        (x, y + bar.frame(screen).top(drawn) as i32)
    }

    /// Open, grow, let the window stand where it was put, end; the launcher keeps the last
    /// `moved`, and the next bar opens there. Without a compositor the window is the bar's own
    /// height; with one it is tall and the bar inside it is drawn at its height.
    #[test]
    fn showing_the_bar_again_and_again_opens_it_at_the_same_pixels() {
        every_case(|screen, sizes, place| {
            for drawn in heights(sizes) {
                for window in [drawn, sizes.tall] {
                    let mut kept = place;
                    let mut shown = Vec::new();
                    for _ in 0..5 {
                        let mut bar = Placement::open(Some(kept), None, sizes, sizes.short, screen);
                        let short = bar.window();
                        bar.set_height(window, screen);
                        let open = (bar.window(), on_screen(&bar, drawn, screen));
                        if let Some(moved) = bar.settled(bar.window(), drawn, screen).moved {
                            kept = moved;
                        }
                        shown.push((short, open));
                    }
                    assert!(
                        shown.iter().all(|seen| *seen == shown[0]),
                        "{place:?} at {sizes:?} on {:?}: {shown:?}",
                        screen.monitors
                    );
                }
            }
        });
    }

    #[test]
    fn growing_and_shrinking_alone_never_move_the_short_bar_or_report() {
        every_case(|screen, sizes, place| {
            let mut bar = Placement::open(Some(place), None, sizes, sizes.short, screen);
            let short = bar.window();
            for _ in 0..2 {
                for height in heights(sizes).into_iter().chain([sizes.short]) {
                    bar.set_height(height, screen);
                    let settled = bar.settled(bar.window(), height, screen);
                    assert_eq!(settled, Settled::default());
                }
                assert_eq!(bar.window(), short, "{place:?} at {sizes:?}");
            }
        });
    }

    #[test]
    fn a_bar_opened_tall_is_where_the_short_bar_would_have_grown() {
        every_case(|screen, sizes, place| {
            for height in heights(sizes) {
                let mut short = Placement::open(Some(place), None, sizes, sizes.short, screen);
                short.set_height(height, screen);
                let tall = Placement::open(Some(place), None, sizes, height, screen);
                assert_eq!(tall, short);
                assert_eq!(tall.size(), (sizes.width, height));
            }
        });
    }

    /// Inside the tall window a bar of any height keeps the short bar's bottom edge in the lower
    /// half and its top edge in the upper half, wherever the window could be grown in full.
    #[test]
    fn a_bar_of_any_height_keeps_the_short_bars_edge() {
        every_case(|screen, sizes, place| {
            let bar = Placement::open(Some(place), None, sizes, sizes.tall, screen);
            let short = Placement::open(Some(place), None, sizes, sizes.short, screen).window();
            let frame = bar.frame(screen);
            let in_full = if frame.grows_up {
                bar.window().1 + sizes.tall as i32 == short.1 + sizes.short as i32
            } else {
                bar.window().1 == short.1
            };
            for drawn in heights(sizes) {
                let (x, top) = on_screen(&bar, drawn, screen);
                assert_eq!(x, short.0);
                assert!(frame.top(drawn) + drawn <= sizes.tall);
                if in_full && frame.grows_up {
                    assert_eq!(
                        top + drawn as i32,
                        short.1 + sizes.short as i32,
                        "{place:?}"
                    );
                } else if in_full {
                    assert_eq!(top, short.1, "{place:?}");
                }
            }
            assert_eq!(
                on_screen(&bar, sizes.short, screen).1 - short.1,
                0,
                "{place:?}"
            );
        });
    }

    /// The player drags the bar, drawn at some height, so that it stands at `to`; the short
    /// place reported grows that bar back to exactly there, the bar on screen does not jump,
    /// captions off put the short bar at the reported place, and the next show opens there.
    #[test]
    fn a_drag_reports_the_place_that_grows_back_to_where_the_bar_was_left() {
        every_case(|screen, sizes, place| {
            for drawn in heights(sizes) {
                for window in [drawn, sizes.tall] {
                    let mut bar = Placement::open(Some((0, 0)), None, sizes, window, screen);
                    let to = clamp(place, (sizes.width, drawn), screen.monitors);
                    let top = bar.frame(screen).top(drawn) as i32;
                    let at = (to.0, to.1 - top);
                    let settled = bar.settled(at, drawn, screen);
                    let reported = settled.moved.unwrap_or(bar.short);
                    let piece = Sizes {
                        tall: drawn,
                        ..sizes
                    };
                    assert_eq!(
                        grown(reported, piece, screen),
                        to,
                        "{to:?} {drawn} in {window}"
                    );
                    assert_eq!(
                        on_screen(&bar, drawn, screen),
                        to,
                        "{to:?} {drawn} in {window}"
                    );
                    assert_eq!(settled.window.unwrap_or(at), bar.window());
                    let again = Placement::open(Some(reported), None, sizes, window, screen);
                    assert_eq!(
                        on_screen(&again, drawn, screen),
                        to,
                        "{to:?} {drawn} in {window}"
                    );
                    bar.set_height(sizes.short, screen);
                    assert_eq!(bar.window(), reported);
                    assert_eq!(
                        bar.settled(reported, sizes.short, screen),
                        Settled::default()
                    );
                }
            }
        });
    }

    #[test]
    fn a_collapsed_bar_dragged_across_the_half_line_stays_where_it_was_left() {
        let screen = on(&[LEFT]);
        let sizes = sizes(1);
        let mut bar = Placement::open(Some((700, 900)), None, sizes, sizes.tall, &screen);
        assert_eq!(bar.window(), (700, 783));
        assert_eq!(on_screen(&bar, sizes.short, &screen), (700, 900));
        let settled = bar.settled((700, 83), sizes.short, &screen);
        assert_eq!(settled.moved, Some((700, 200)));
        assert_eq!(settled.window, Some((700, 200)));
        assert_eq!(on_screen(&bar, sizes.short, &screen), (700, 200));
        assert_eq!(on_screen(&bar, sizes.tall, &screen), (700, 200));
        assert_eq!(
            bar.settled((700, 200), sizes.short, &screen),
            Settled::default()
        );
    }

    #[test]
    fn a_place_is_the_short_bars_place_and_reports_nothing() {
        let screen = on(&[LEFT]);
        let mut bar = Placement::open(None, Some(0), SCALE_2, SCALE_2.tall, &screen);
        bar.place((900, 800), &screen);
        assert_eq!(bar.window(), (900, 566));
        assert_eq!(
            bar.settled((900, 566), SCALE_2.short, &screen),
            Settled::default()
        );
        bar.place((5000, 5000), &screen);
        assert_eq!(bar.window(), (980, 658));
        assert!(bar.set_height(SCALE_2.short, &screen));
        assert_eq!(bar.window(), (980, 892));
        assert!(!bar.set_height(SCALE_2.short, &screen));
    }

    #[test]
    fn the_frame_puts_a_bar_of_any_height_against_the_kept_edge() {
        let up = Frame {
            height: 211,
            short: 94,
            short_top: 117,
            grows_up: true,
        };
        assert_eq!([94, 161, 211].map(|drawn| up.top(drawn)), [117, 50, 0]);
        let down = Frame {
            short_top: 0,
            grows_up: false,
            ..up
        };
        assert_eq!([94, 161, 211].map(|drawn| down.top(drawn)), [0, 0, 0]);
        let pushed = Frame {
            short_top: 30,
            ..up
        };
        assert_eq!(
            [94, 161, 211, 400].map(|drawn| pushed.top(drawn)),
            [30, 0, 0, 0]
        );
        let low = Frame {
            short_top: 100,
            grows_up: false,
            ..up
        };
        assert_eq!([94, 161].map(|drawn| low.top(drawn)), [100, 50]);
    }

    #[test]
    fn extreme_values_do_not_overflow() {
        let huge = Sizes {
            width: u32::MAX,
            short: 0,
            tall: u32::MAX,
        };
        assert_eq!(grown((i32::MAX, i32::MAX), huge, &on(&[LEFT])), (0, 0));
        assert_eq!(shrunk((i32::MIN, i32::MAX), huge, &on(&[LEFT])), (0, 1080));
        assert_eq!(
            grown((i32::MAX, i32::MIN), huge, &on(&[])),
            (i32::MAX, i32::MIN)
        );
        assert_eq!(
            clamp((i32::MAX, i32::MIN), (u32::MAX, u32::MAX), &[LEFT]),
            (0, 0)
        );
    }
}

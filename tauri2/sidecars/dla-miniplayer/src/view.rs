//! The bar, look B (ADR 0114): cover, a title that scrolls when it is too long, the buttons, the
//! waveform between its times, and under them the subtitle deck, which opens while a line is
//! spoken with captions on.

use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::channel::mpsc::UnboundedReceiver;
use gpui::{
    AnyElement, App, AsyncApp, Bounds, Context, Corners, DispatchPhase, Div, Entity, Font,
    FontFallbacks, Hsla, Image, ImageFormat, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels, QuitMode, Render, SharedString, Task, TextRun, Window,
    WindowBackgroundAppearance, WindowBounds, WindowDecorations, WindowKind, WindowOptions, canvas,
    div, fill, font, img, point, prelude::*, px, rgb, size, svg,
};

use crate::accent::{self, Palette};
use crate::cover::{self, Cover};
use crate::deck::{self, Deck};
use crate::fonts::{self, Fonts};
use crate::icons;
use crate::input::Input;
use crate::layout::{self, Marquee};
use crate::place::Frame;
use crate::protocol::{
    self, Captions, Command, Incoming, Outgoing, PROTOCOL, Playback, Point, SubtitleLine, Track,
};
use crate::state::{Heading, Player, Script, has_japanese_script};

const BACKGROUND: u32 = 0x15171d;
const RAISED: u32 = 0x2c303a;
const TEXT: u32 = 0xe8e8ee;
const MUTED: u32 = 0x9aa0ad;
const MAIN: u32 = 0xffffff;
const ENGLISH: u32 = 0xc8ccd6;
const ROMAJI: u32 = 0xaeb3bf;
const UNPLAYED: u32 = 0x3a3f4b;
/// How often a position dragged on the waveform goes to the launcher while the button is held.
const SCRUB_SEND: Duration = Duration::from_millis(100);

pub struct Setup {
    pub rounded: bool,
}

pub fn run(setup: Setup, inputs: UnboundedReceiver<Input>) {
    gpui_platform::application()
        .with_assets(icons::Icons)
        .with_quit_mode(QuitMode::Explicit)
        .run(move |cx: &mut App| {
            let Some(fonts) = fonts::choose(&cx.text_system().all_font_names()) else {
                eprintln!("{}: no font is installed", crate::PROGRAM);
                std::process::exit(crate::EXIT_FONTS);
            };
            eprintln!(
                "{}: fonts {} and {}",
                crate::PROGRAM,
                fonts.latin,
                fonts.japanese.as_deref().unwrap_or("no Japanese font")
            );
            let bar = cx.new(|_| MiniBar {
                player: Player::default(),
                fonts,
                rounded: setup.rounded,
                palette: accent::DEFAULT,
                cover: None,
                title: None,
                source: None,
                rows: None,
                deck: Deck::default(),
                deck_frames: None,
                frame: Frame {
                    height: layout::SHORT_HEIGHT as u32,
                    short: layout::SHORT_HEIGHT as u32,
                    short_top: 0,
                    grows_up: false,
                },
                scrub: None,
                scale: 1.,
                software: true,
                #[cfg(target_os = "linux")]
                keeper: None,
                #[cfg(target_os = "linux")]
                sent: None,
            });
            cx.spawn(async move |cx| session(bar, inputs, setup, cx).await)
                .detach();
        });
}

async fn session(
    bar: Entity<MiniBar>,
    mut inputs: UnboundedReceiver<Input>,
    setup: Setup,
    cx: &mut AsyncApp,
) {
    let mut setup = Some(setup);
    let mut early_place = None;
    let mut waiting = VecDeque::new();
    loop {
        let input = match waiting.pop_front() {
            Some(input) => input,
            None => match inputs.next().await {
                Some(input) => input,
                None => break,
            },
        };
        match input {
            Input::Message(Incoming::Quit) => break,
            Input::Message(Incoming::Hello(hello)) => {
                if hello.protocol != PROTOCOL {
                    eprintln!(
                        "{}: the launcher speaks protocol {}, this program {PROTOCOL}",
                        crate::PROGRAM,
                        hello.protocol
                    );
                    protocol::send(&Outgoing::Unsupported { protocol: PROTOCOL });
                    std::process::exit(crate::EXIT_USAGE);
                }
                let place = hello.place.or(early_place.take());
                let palette = accent::palette(hello.accent.as_deref());
                bar.update(cx, |bar, cx| {
                    bar.palette = palette;
                    bar.player.apply(Incoming::Hello(hello));
                    cx.notify();
                });
                match setup.take() {
                    Some(setup) => {
                        // The launcher sends `captions` right after `hello`: read with it, the
                        // window opens at its height instead of changing it at once.
                        while let Ok(input) = inputs.try_recv() {
                            waiting.push_back(input);
                        }
                        let captions = waiting.iter().rev().find_map(|input| match input {
                            Input::Message(Incoming::Captions(captions)) => Some(captions.on),
                            _ => None,
                        });
                        if let Some(on) = captions {
                            bar.update(cx, |bar, _| bar.player.captions = on);
                        }
                        open(&bar, place, setup, cx).await
                    }
                    None => {
                        if let Some(place) = place {
                            bar.update(cx, |bar, _| bar.place(place));
                        }
                    }
                }
            }
            Input::Message(Incoming::Place(place)) => {
                if setup.is_some() {
                    early_place = Some(place);
                } else {
                    bar.update(cx, |bar, _| bar.place(place));
                }
            }
            Input::Message(Incoming::Captions(captions)) => {
                bar.update(cx, |bar, cx| bar.set_captions(captions, cx));
            }
            Input::Message(Incoming::Playback(playback)) => {
                bar.update(cx, |bar, cx| bar.playback(playback, cx));
            }
            Input::Message(message) => bar.update(cx, |bar, cx| {
                bar.player.apply(message);
                cx.notify();
            }),
            Input::Track(track, cover) => bar.update(cx, |bar, cx| {
                bar.set_track(track, cover, cx);
                cx.notify();
            }),
        }
    }
    cx.update(|cx| cx.quit());
}

async fn open(bar: &Entity<MiniBar>, place: Option<Point>, setup: Setup, cx: &mut AsyncApp) {
    let (title, japanese_font, captions) = bar.read_with(cx, |bar, _| {
        (
            bar.player.labels.title.clone(),
            bar.fonts.japanese.is_some(),
            bar.player.captions,
        )
    });
    // With a compositor the window is the tall bar's while captions are on and the deck is drawn
    // inside it; without one it is the bar's own height, which starts closed.
    let height = if captions && setup.rounded {
        layout::TALL_HEIGHT
    } else {
        layout::SHORT_HEIGHT
    };
    // On X11 the window is created unmapped and mapped by the keeper once its hints are set, so
    // the window manager reads them when it first takes the window.
    let show = cfg!(not(target_os = "linux"));
    let origin = place.map_or(point(px(0.), px(0.)), |place| {
        point(px(place.x as f32), px(place.y as f32))
    });
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds {
            origin,
            size: size(px(layout::WIDTH), px(height)),
        })),
        titlebar: None,
        focus: false,
        show,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: if setup.rounded {
            WindowBackgroundAppearance::Transparent
        } else {
            WindowBackgroundAppearance::Opaque
        },
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(crate::PROGRAM.into()),
        ..Default::default()
    };
    let root = bar.clone();
    let opened = cx
        .open_window(options, move |window, cx| {
            window.set_window_title(&title);
            let software = window
                .gpu_specs()
                .is_none_or(|specs| specs.is_software_emulated);
            root.update(cx, |bar, _| bar.software = software);
            #[cfg(target_os = "linux")]
            keep(window, &root, place, height, cx);
            root
        })
        .await;
    match opened {
        Ok(_) => protocol::send(&Outgoing::Ready {
            program: crate::PROGRAM,
            version: env!("CARGO_PKG_VERSION"),
            protocol: PROTOCOL,
            japanese_font,
        }),
        Err(error) => {
            eprintln!("{}: no window could be drawn: {error:#}", crate::PROGRAM);
            std::process::exit(crate::EXIT_GRAPHICS);
        }
    }
}

#[cfg(target_os = "linux")]
fn keep(
    window: &mut Window,
    bar: &Entity<MiniBar>,
    place: Option<Point>,
    height: f32,
    cx: &mut App,
) {
    let scale = window.scale_factor();
    let physical = |length: f32| (length * scale).round() as u32;
    let sizes = crate::place::Sizes {
        width: physical(layout::WIDTH),
        short: physical(layout::SHORT_HEIGHT),
        tall: physical(layout::TALL_HEIGHT),
    };
    let Some(id) = crate::x11::window_id(window) else {
        eprintln!("{}: the window is not an X11 window", crate::PROGRAM);
        std::process::exit(crate::EXIT_DISPLAY);
    };
    let (frames, mut received) = futures::channel::mpsc::unbounded();
    let place = place.map(|place| (place.x, place.y));
    match crate::x11::keep(id, place, sizes, physical(height), frames) {
        Ok(kept) => {
            let shown = kept.window;
            eprintln!(
                "{}: window 0x{id:x} at {},{} size {}x{}",
                crate::PROGRAM,
                shown.x,
                shown.y,
                shown.width,
                shown.height
            );
            bar.update(cx, |bar, _| {
                bar.scale = scale;
                bar.frame = kept.frame;
                bar.keeper = Some(kept.keeper);
            });
            let bar = bar.downgrade();
            cx.spawn(async move |cx| {
                while let Some(frame) = received.next().await {
                    let shown = bar.update(cx, |bar, cx| {
                        bar.frame = frame;
                        cx.notify();
                    });
                    if shown.is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        Err(error) => {
            eprintln!(
                "{}: window 0x{id:x} cannot be shown: {error}",
                crate::PROGRAM
            );
            std::process::exit(crate::EXIT_DISPLAY);
        }
    }
}

struct MiniBar {
    player: Player,
    fonts: Fonts,
    rounded: bool,
    palette: Palette,
    cover: Option<Arc<Image>>,
    title: Option<Title>,
    source: Option<Source>,
    rows: Option<Rows>,
    deck: Deck,
    deck_frames: Option<Task<()>>,
    /// Where the short bar sits in the window, from the keeper.
    frame: Frame,
    scrub: Option<Scrub>,
    scale: f32,
    /// Frames are drawn on the CPU (llvmpipe and the like), so a moving title takes bigger steps.
    software: bool,
    #[cfg(target_os = "linux")]
    keeper: Option<crate::x11::Keeper>,
    /// The window and bar heights last asked of the keeper.
    #[cfg(target_os = "linux")]
    sent: Option<(u32, u32)>,
}

/// The title on show, measured once; a title wider than its box scrolls on frames of its own
/// task, which ends when the title changes.
struct Title {
    text: String,
    scroll: Option<Scroll>,
}

/// The line under the title, its work name cut once per heading.
struct Source {
    heading: Heading,
    text: SharedString,
}

struct Scroll {
    marquee: Marquee,
    started: Instant,
    _frames: Task<()>,
}

/// The subtitle line's rows, each cut to its lines once per line.
struct Rows {
    line: SubtitleLine,
    rows: Vec<(Script, SharedString)>,
}

struct Scrub {
    sent_at: Instant,
    sent: f64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    Play,
    Small,
}

impl MiniBar {
    fn place(&self, place: Point) {
        #[cfg(target_os = "linux")]
        if let Some(keeper) = &self.keeper {
            keeper.place(place.x, place.y);
        }
        #[cfg(not(target_os = "linux"))]
        let _ = place;
    }

    fn set_captions(&mut self, captions: Captions, cx: &mut Context<Self>) {
        self.player.apply(Incoming::Captions(captions));
        if !captions.on {
            self.close_deck(cx);
        }
        cx.notify();
    }

    fn close_deck(&mut self, cx: &mut Context<Self>) {
        self.deck.close(Instant::now());
        self.watch_deck(cx);
    }

    /// Wakes the bar for the deck's next change, or for none at rest; a task waiting for an
    /// earlier change is dropped.
    fn watch_deck(&mut self, cx: &mut Context<Self>) {
        let frame = if self.software {
            deck::SOFTWARE_FRAME
        } else {
            deck::FRAME
        };
        self.deck_frames = self
            .deck
            .next(Instant::now(), frame)
            .map(|wait| deck_frames(wait, frame, cx));
    }

    fn physical(&self, length: f32) -> u32 {
        (length * self.scale).round() as u32
    }

    /// The window and the part of it that takes clicks. With a compositor the window stays the
    /// tall bar's while captions are on or the deck still closes, and the bar is drawn in it at
    /// the deck's height; without one the window is the bar, changed in one step.
    fn ask_keeper(&mut self) {
        #[cfg(target_os = "linux")]
        {
            let (height, drawn) = if self.rounded {
                let tall = self.player.captions || self.deck.reach() > 0.;
                let height = if tall {
                    layout::TALL_HEIGHT
                } else {
                    layout::SHORT_HEIGHT
                };
                (height, layout::SHORT_HEIGHT + self.deck.reach())
            } else {
                let height = layout::SHORT_HEIGHT + self.deck.target();
                (height, height)
            };
            let wanted = (self.physical(height), self.physical(drawn));
            if self.sent != Some(wanted)
                && let Some(keeper) = &self.keeper
            {
                keeper.bar(wanted.0, wanted.1);
                self.sent = Some(wanted);
            }
        }
    }

    /// While the player drags on the waveform, the position is theirs until they let go. Most
    /// positions change nothing on screen (the clock shows seconds, a bar stands for many), and
    /// those draw no frame.
    fn playback(&mut self, playback: Playback, cx: &mut Context<Self>) {
        let before = self.shown();
        let turned = self.player.playing != playback.playing;
        if self.scrub.is_some() {
            self.player.playing = playback.playing;
            if let Some(duration) = playback.duration {
                self.player.duration = duration;
            }
        } else {
            self.player.apply(Incoming::Playback(playback));
        }
        if turned {
            self.deck.play(Instant::now(), self.player.playing);
            self.watch_deck(cx);
        }
        if self.shown() != before {
            cx.notify();
        }
    }

    fn shown(&self) -> (bool, String, String, usize) {
        (
            self.player.playing,
            self.player.elapsed(),
            self.player.total(),
            layout::played_step(
                self.player.progress(),
                layout::bar_count(self.player.peaks.len()),
                self.scale,
            ),
        )
    }

    fn set_track(&mut self, track: Track, cover: Option<Cover>, cx: &mut Context<Self>) {
        let image = cover.map(|cover| {
            let format = match cover.format {
                cover::Format::Png => ImageFormat::Png,
                cover::Format::Jpeg => ImageFormat::Jpeg,
            };
            Arc::new(Image::from_bytes(format, cover.bytes))
        });
        let same = matches!((&self.cover, &image), (Some(old), Some(new)) if old.id == new.id);
        if !same {
            if let Some(old) = self.cover.take() {
                old.remove_asset(cx);
            }
            self.cover = image;
        }
        self.scrub = None;
        self.player.apply(Incoming::Track(track));
        // The deck forgets the line with the track, so the same line again counts as new.
        self.rows = None;
        self.close_deck(cx);
    }

    fn latin_font(&self) -> Font {
        named_font(&self.fonts.latin, self.fonts.japanese.as_deref())
    }

    fn japanese_font(&self) -> Font {
        match &self.fonts.japanese {
            Some(japanese) => named_font(japanese, Some(&self.fonts.latin)),
            None => self.latin_font(),
        }
    }

    fn font_for(&self, text: &str) -> Font {
        if has_japanese_script(text) {
            self.japanese_font()
        } else {
            self.latin_font()
        }
    }

    fn title_offset(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) -> f32 {
        if self.title.as_ref().is_none_or(|title| title.text != text) {
            let font = self.font_for(text);
            let shaped = window.text_system().shape_line(
                SharedString::from(text.to_owned()),
                px(layout::TITLE_SIZE),
                &[text_run(text.len(), font)],
                None,
            );
            let overflow = f32::from(shaped.width) - layout::TITLE_WIDTH;
            let frame = if self.software {
                layout::MARQUEE_SOFTWARE_FRAME
            } else {
                layout::MARQUEE_FRAME
            };
            let scroll = (overflow > 0.5).then(|| Scroll {
                marquee: Marquee { overflow, frame },
                started: Instant::now(),
                _frames: title_frames(cx),
            });
            self.title = Some(Title {
                text: text.to_owned(),
                scroll,
            });
        }
        self.title
            .as_ref()
            .and_then(|title| title.scroll.as_ref())
            .map_or(0., |scroll| scroll.marquee.at(scroll.started.elapsed()).0)
    }

    fn source_text(&mut self, heading: &Heading, window: &Window) -> SharedString {
        if let Some(source) = self
            .source
            .as_ref()
            .filter(|source| source.heading == *heading)
        {
            return source.text.clone();
        }
        let fits = |line: &str| {
            let shaped = window.text_system().shape_line(
                SharedString::from(line.to_owned()),
                px(layout::SOURCE_SIZE),
                &[text_run(line.len(), self.font_for(line))],
                None,
            );
            f32::from(shaped.width) <= layout::TITLE_WIDTH - 1.
        };
        let text = SharedString::from(heading.source(fits));
        self.source = Some(Source {
            heading: heading.clone(),
            text: text.clone(),
        });
        text
    }

    fn next_title_frame(&self) -> Option<Duration> {
        let scroll = self.title.as_ref()?.scroll.as_ref()?;
        Some(scroll.marquee.at(scroll.started.elapsed()).1)
    }

    /// The line's rows, each cut to its lines; a new line tells the deck the height it needs.
    fn deck_rows(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<(Script, SharedString)> {
        if !self.player.captions {
            self.rows = None;
            return Vec::new();
        }
        if let Some(rows) = self
            .rows
            .as_ref()
            .filter(|rows| rows.line == self.player.line)
        {
            return rows.rows.clone();
        }
        let system = window.text_system().clone();
        let mut lines = Vec::new();
        let rows: Vec<(Script, SharedString)> = self
            .player
            .deck(self.fonts.japanese.is_some())
            .into_iter()
            .map(|(script, text)| {
                let (text_size, _) = layout::type_of(script);
                let font = self.script_font(script);
                let mut lines_of = |candidate: &str| {
                    system
                        .shape_text(
                            SharedString::from(candidate.to_owned()),
                            px(text_size),
                            &[text_run(candidate.len(), font.clone())],
                            Some(px(layout::DECK_WIDTH)),
                            None,
                        )
                        .map(|lines| {
                            lines
                                .iter()
                                .map(|line| line.wrap_boundaries().len() + 1)
                                .sum()
                        })
                        .unwrap_or(1)
                };
                let fitted = layout::fit_text(&text, layout::DECK_LINES, &mut lines_of);
                lines.push((script, lines_of(&fitted)));
                (script, SharedString::from(fitted))
            })
            .collect();
        self.deck.line(Instant::now(), layout::deck_extra(&lines));
        self.watch_deck(cx);
        self.rows = Some(Rows {
            line: self.player.line.clone(),
            rows: rows.clone(),
        });
        rows
    }

    fn script_font(&self, script: Script) -> Font {
        match script {
            Script::Japanese => self.japanese_font(),
            Script::Romaji | Script::English => self.latin_font(),
        }
    }

    fn scrub_start(&mut self, x: f32, cx: &mut Context<Self>) {
        if let Some(position) = self.player.seek_to(layout::wave_fraction(x)) {
            protocol::send(&Outgoing::Seek { position });
            self.scrub = Some(Scrub {
                sent_at: Instant::now(),
                sent: position,
            });
            cx.notify();
        }
    }

    fn scrub_move(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some(scrub) = self.scrub.as_mut() else {
            return;
        };
        let Some(position) = self.player.seek_to(layout::wave_fraction(x)) else {
            return;
        };
        if scrub.sent_at.elapsed() >= SCRUB_SEND && position != scrub.sent {
            protocol::send(&Outgoing::Seek { position });
            scrub.sent_at = Instant::now();
            scrub.sent = position;
        }
        cx.notify();
    }

    fn scrub_end(&mut self, x: Option<f32>, cx: &mut Context<Self>) {
        let Some(scrub) = self.scrub.take() else {
            return;
        };
        if let Some(position) = x.and_then(|x| self.player.seek_to(layout::wave_fraction(x)))
            && position != scrub.sent
        {
            protocol::send(&Outgoing::Seek { position });
        }
        cx.notify();
    }

    fn cover(&self) -> AnyElement {
        match &self.cover {
            Some(image) => img(image.clone())
                .flex_none()
                .size(px(layout::COVER))
                .rounded(px(layout::COVER_RADIUS))
                .object_fit(ObjectFit::Cover)
                .with_fallback(|| no_picture().into_any_element())
                .into_any_element(),
            None => no_picture().into_any_element(),
        }
    }

    fn heading(
        &self,
        title: String,
        source: SharedString,
        offset: f32,
    ) -> impl IntoElement + use<> {
        let title_font = self.font_for(&title);
        let source_font = self.font_for(&source);
        div()
            .ml(px(layout::COVER_GAP))
            .w(px(layout::TITLE_WIDTH))
            .flex_none()
            .flex()
            .flex_col()
            .justify_center()
            .child(
                div()
                    .relative()
                    .w(px(layout::TITLE_WIDTH))
                    .h(px(layout::TITLE_LINE))
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left(px(-offset))
                            .whitespace_nowrap()
                            .text_size(px(layout::TITLE_SIZE))
                            .line_height(px(layout::TITLE_LINE))
                            .text_color(rgb(MAIN))
                            .font(title_font)
                            .child(title),
                    ),
            )
            .child(
                div()
                    .w(px(layout::TITLE_WIDTH))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(px(layout::SOURCE_SIZE))
                    .line_height(px(layout::SOURCE_LINE))
                    .text_color(rgb(MUTED))
                    .font(source_font)
                    .child(source),
            )
    }

    fn buttons(&self, inside: bool) -> impl IntoElement + use<> {
        let labels = &self.player.labels;
        // A new id per state, as a tooltip keeps the text it was built with.
        let (play_id, play_icon, play_label) = if self.player.playing {
            ("pause", icons::PAUSE, labels.pause.as_str())
        } else {
            ("play", icons::PLAY, labels.play.as_str())
        };
        div()
            .ml(px(layout::TITLE_GAP))
            .w(px(layout::BUTTONS))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(layout::GROUP_GAP))
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(layout::BUTTON_GAP))
                    .child(self.button(
                        "previous",
                        icons::PREVIOUS,
                        &labels.previous,
                        Command::Previous,
                        Look::Plain,
                        inside,
                    ))
                    .child(self.button(
                        play_id,
                        play_icon,
                        play_label,
                        Command::PlayPause,
                        Look::Play,
                        inside,
                    ))
                    .child(self.button(
                        "next",
                        icons::NEXT,
                        &labels.next,
                        Command::Next,
                        Look::Plain,
                        inside,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(self.button(
                        "restore",
                        icons::RESTORE,
                        &labels.restore,
                        Command::Restore,
                        Look::Small,
                        inside,
                    ))
                    .child(self.button(
                        "close",
                        icons::CLOSE,
                        &labels.close,
                        Command::Close,
                        Look::Small,
                        inside,
                    )),
            )
    }

    fn button(
        &self,
        id: &'static str,
        icon: &'static str,
        label: &str,
        command: Command,
        look: Look,
        inside: bool,
    ) -> impl IntoElement + use<> {
        let (side, icon_side, icon_color) = match look {
            Look::Plain => (layout::BUTTON, layout::ICON, MAIN),
            Look::Play => (layout::PLAY_BUTTON, layout::ICON, self.palette.on_fill),
            Look::Small => (layout::SMALL_BUTTON, layout::SMALL_ICON, MUTED),
        };
        let label = SharedString::from(label.to_owned());
        let tip_font = self.latin_font();
        div()
            .id(id)
            .flex_none()
            .size(px(side))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(side / 2.))
            .cursor_pointer()
            .when(look == Look::Play, |button| {
                button.bg(rgb(self.palette.fill))
            })
            // GPUI keeps the last hover after the pointer leaves the window on X11, so hover
            // styles follow the window's own hover state.
            .when(inside, |button| {
                if look == Look::Play {
                    button.hover(|style| style.opacity(0.85))
                } else {
                    button.hover(|style| style.bg(rgb(RAISED)))
                }
            })
            .aria_label(label.clone())
            .tooltip(move |_, cx| {
                let tip = Tip {
                    text: label.clone(),
                    font: tip_font.clone(),
                };
                cx.new(|_| tip).into()
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| {
                protocol::send(&Outgoing::Command { name: command });
                if command == Command::Close {
                    cx.quit();
                }
            })
            .child(
                svg()
                    .path(icon)
                    .size(px(icon_side))
                    .text_color(rgb(icon_color)),
            )
    }

    fn wave_row(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let time = |text: String| {
            div()
                .w(px(layout::TIME_WIDTH))
                .flex_none()
                .flex()
                .text_size(px(layout::TIME_SIZE))
                .line_height(px(layout::TIME_SIZE + 3.))
                .text_color(rgb(MUTED))
                .child(text)
        };
        div()
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .h(px(layout::WAVE_ROW))
            .mt(px(layout::ROW_GAP))
            .px(px(layout::PAD_X))
            .gap(px(layout::TIME_GAP))
            .child(time(self.player.elapsed()).justify_end())
            .child(self.waveform(cx))
            .child(time(self.player.total()))
    }

    fn waveform(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let bars = layout::bars(&self.player.peaks);
        let progress = self.player.progress();
        let played = self.palette.fill;
        let scrubbing = self.scrub.is_some();
        let entity = cx.entity();
        div()
            .id("waveform")
            .flex_none()
            .w(px(layout::BARS_WIDTH))
            .h(px(layout::WAVE_ROW))
            .cursor_pointer()
            .aria_label(SharedString::from(self.player.labels.seek.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|bar, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    bar.scrub_start(f32::from(event.position.x), cx);
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|bar, event: &MouseUpEvent, _, cx| {
                    bar.scrub_end(Some(f32::from(event.position.x)), cx);
                }),
            )
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, (), window, _| {
                        paint_waveform(bounds, &bars, progress, played, window);
                        if scrubbing {
                            follow_scrub(&entity, window);
                        }
                    },
                )
                .size_full(),
            )
    }

    /// The rule and the rows, laid out in `room`, the deck's height or the tallest it is during
    /// a motion, so that the bar's edge uncovers or covers them without moving them.
    fn deck_block(
        &self,
        rows: Vec<(Script, SharedString)>,
        room: f32,
        opacity: f32,
    ) -> impl IntoElement + use<> {
        div()
            .flex_none()
            .h(px(room))
            .flex()
            .flex_col()
            .child(
                div()
                    .mt(px(layout::DECK_MARGIN))
                    .mx(px(layout::PAD_X))
                    .h(px(layout::DECK_RULE))
                    .bg(rgb(RAISED)),
            )
            .child(
                div()
                    .mt(px(layout::DECK_MARGIN))
                    .mx(px(layout::DECK_PAD_X))
                    .w(px(layout::DECK_WIDTH))
                    .h(px((room - layout::DECK_TOP).max(0.)))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .justify_center()
                    .gap(px(layout::DECK_ROW_GAP))
                    .opacity(opacity)
                    .children(rows.into_iter().map(|(script, text)| {
                        let (text_size, line) = layout::type_of(script);
                        let color = match script {
                            Script::Japanese => MAIN,
                            Script::Romaji => ROMAJI,
                            Script::English => ENGLISH,
                        };
                        div()
                            .w(px(layout::DECK_WIDTH))
                            .text_center()
                            .text_size(px(text_size))
                            .line_height(px(line))
                            .line_clamp(layout::DECK_LINES)
                            .text_color(rgb(color))
                            .font(self.script_font(script))
                            .child(text)
                    })),
            )
    }
}

/// Frames while the deck's height moves, and a wake at the end of a hold; the task ends when the
/// deck is at rest. The frame that started a change is already drawn, so it waits first.
fn deck_frames(mut wait: Duration, frame: Duration, cx: &mut Context<MiniBar>) -> Task<()> {
    cx.spawn(async move |bar, cx| {
        loop {
            cx.background_executor().timer(wait).await;
            let next = bar.update(cx, |bar, cx| {
                let now = Instant::now();
                bar.deck.settle(now);
                cx.notify();
                bar.deck.next(now, frame)
            });
            match next {
                Ok(Some(next)) => wait = next,
                _ => return,
            }
        }
    })
}

fn title_frames(cx: &mut Context<MiniBar>) -> Task<()> {
    cx.spawn(async move |bar, cx| {
        loop {
            let wait = bar.update(cx, |bar, cx| {
                cx.notify();
                bar.next_title_frame()
            });
            match wait {
                Ok(Some(wait)) => cx.background_executor().timer(wait).await,
                _ => return,
            }
        }
    })
}

/// While a drag on the waveform lasts, every move and the release count, wherever the pointer
/// is: X11 keeps sending them to the window that took the press.
fn follow_scrub(entity: &Entity<MiniBar>, window: &mut Window) {
    let moving = entity.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase != DispatchPhase::Bubble {
            return;
        }
        moving.update(cx, |bar, cx| {
            if event.pressed_button == Some(MouseButton::Left) {
                bar.scrub_move(f32::from(event.position.x), cx);
            } else {
                bar.scrub_end(None, cx);
            }
        });
    });
    let ending = entity.clone();
    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
        if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
            ending.update(cx, |bar, cx| {
                bar.scrub_end(Some(f32::from(event.position.x)), cx);
            });
        }
    });
}

fn paint_waveform(
    bounds: Bounds<Pixels>,
    bars: &[f32],
    progress: f32,
    played: u32,
    window: &mut Window,
) {
    let middle = bounds.origin.y + bounds.size.height / 2.;
    if bars.is_empty() {
        let line = Bounds::new(
            point(bounds.origin.x, middle - px(layout::PROGRESS_LINE / 2.)),
            size(bounds.size.width, px(layout::PROGRESS_LINE)),
        );
        let round = Corners::all(px(layout::PROGRESS_LINE / 2.));
        window.paint_quad(fill(line, color(UNPLAYED)).corner_radii(round));
        let done = Bounds::new(
            line.origin,
            size(line.size.width * progress, line.size.height),
        );
        window.paint_quad(fill(done, color(played)).corner_radii(round));
        return;
    }
    let width = layout::bar_width(bars.len());
    let played_bars = layout::played_bars(progress, bars.len());
    for (index, peak) in bars.iter().enumerate() {
        let height = (peak * layout::TALLEST_BAR).max(layout::LOWEST_BAR);
        let quad = Bounds::new(
            point(
                bounds.origin.x + px(index as f32 * (width + layout::BAR_GAP)),
                middle - px(height / 2.),
            ),
            size(px(width), px(height)),
        );
        let shade = if index < played_bars {
            played
        } else {
            UNPLAYED
        };
        window.paint_quad(
            fill(quad, color(shade)).corner_radii(Corners::all(px(width.min(height) / 2.))),
        );
    }
}

fn no_picture() -> Div {
    div()
        .flex_none()
        .size(px(layout::COVER))
        .rounded(px(layout::COVER_RADIUS))
        .bg(rgb(RAISED))
        .flex()
        .items_center()
        .justify_center()
        .child(
            svg()
                .path(icons::HEADPHONES)
                .size(px(22.))
                .text_color(rgb(MUTED)),
        )
}

fn color(value: u32) -> Hsla {
    Hsla::from(rgb(value))
}

fn text_run(len: usize, font: Font) -> TextRun {
    TextRun {
        len,
        font,
        color: color(MAIN),
        background_color: None,
        underline: None,
        strikethrough: None,
    }
}

fn named_font(family: &str, fallback: Option<&str>) -> Font {
    let mut named = font(SharedString::from(family.to_owned()));
    named.fallbacks = fallback
        .filter(|fallback| *fallback != family)
        .map(|fallback| FontFallbacks::from_fonts(vec![fallback.to_owned()]));
    named
}

impl Render for MiniBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Instant::now();
        let inside = window.is_window_hovered();
        let heading = self.player.heading(self.fonts.japanese.is_some());
        let offset = self.title_offset(&heading.title, window, cx);
        let source = self.source_text(&heading, window);
        self.deck.settle(now);
        let rows = self.deck_rows(window, cx);
        self.ask_keeper();
        let viewport = f32::from(window.viewport_size().height);
        let (top, height, room) = if self.rounded {
            let height = layout::SHORT_HEIGHT + self.deck.height(now);
            let top = self.frame.top(self.physical(height)) as f32 / self.scale;
            (
                top.min((viewport - height).max(0.)),
                height,
                self.deck.reach(),
            )
        } else {
            (0., viewport, self.deck.target())
        };
        let deck = (room > 0.).then(|| self.deck_block(rows, room, self.deck.text_opacity(now)));
        div().size_full().relative().child(
            div()
                .id("bar")
                .absolute()
                .left_0()
                .top(px(top))
                .w(px(layout::WIDTH))
                .h(px(height))
                .flex()
                .flex_col()
                .bg(rgb(BACKGROUND))
                .rounded(px(if self.rounded { layout::RADIUS } else { 0. }))
                .overflow_hidden()
                .text_color(rgb(TEXT))
                .font(self.latin_font())
                .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .flex_row()
                        .items_center()
                        .h(px(layout::COVER))
                        .mt(px(layout::PAD_TOP))
                        .px(px(layout::PAD_X))
                        .child(self.cover())
                        .child(self.heading(heading.title, source, offset))
                        .child(self.buttons(inside)),
                )
                .child(self.wave_row(cx))
                .children(deck),
        )
    }
}

struct Tip {
    text: SharedString,
    font: Font,
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        if !window.is_window_hovered() {
            return div();
        }
        div()
            .px(px(6.))
            .py(px(2.))
            .rounded(px(4.))
            .bg(rgb(RAISED))
            .text_color(rgb(MAIN))
            .text_size(px(11.))
            .font(self.font.clone())
            .child(self.text.clone())
    }
}

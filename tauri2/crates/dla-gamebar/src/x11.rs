use std::error::Error;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use x11rb::connection::{Connection, RequestConnection};
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ColormapAlloc, ConfigureWindowAux, ConnectionExt as _,
    CreateGCAux, CreateWindowAux, EventMask, Gcontext, ImageFormat, PropMode, Property,
    VisualClass, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::bar::{self, Bar};
use crate::layout::{Button, Layout};
use crate::paint::Canvas;
use crate::pill::{self, PillView};
use crate::shot::{self, LocalTime};
use crate::state::{FrameRate, NestedState};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const OPAQUE: u32 = u32::MAX;
const FPS_REFRESH: f64 = 0.5;
const SAVED_SIGN: f64 = 1.5;
const SHOT_TIMEOUT: f64 = 5.0;
/// gamescope_control_screenshot_type 3: the picture as shown, with the look applied.
const SCREENSHOT_AS_SHOWN: u32 = 3;
const REQUEST_MINIMIZE: u32 = 1;
const REQUEST_FULL_SCREEN: u32 = 2;
const REQUEST_CLOSE: u32 = 3;

struct Atoms {
    external_overlay: u32,
    overlay_input: u32,
    window_request: u32,
    nested_state: u32,
    screenshot: u32,
    opacity: u32,
}

impl Atoms {
    fn intern(conn: &RustConnection) -> Result<Self> {
        let atom = |name: &str| -> Result<u32> {
            Ok(conn.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        Ok(Self {
            external_overlay: atom("GAMESCOPE_EXTERNAL_OVERLAY")?,
            overlay_input: atom("GAMESCOPE_OVERLAY_INPUT")?,
            window_request: atom("GAMESCOPE_NESTED_WINDOW_REQUEST")?,
            nested_state: atom("GAMESCOPE_NESTED_STATE")?,
            screenshot: atom("GAMESCOPECTRL_REQUEST_SCREENSHOT")?,
            opacity: atom("_NET_WM_WINDOW_OPACITY")?,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Capture {
    Idle,
    Hiding { until: f64 },
    Waiting { since: f64, requested: SystemTime },
}

struct Settings {
    readout: bool,
    label: String,
    pictures: PathBuf,
}

impl Settings {
    fn from_environment() -> Self {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/"));
        let config_home = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from);
        let user_dirs =
            std::fs::read_to_string(shot::user_dirs_file(&home, config_home.as_deref())).ok();
        Self {
            readout: std::env::var("DLA_GAMEBAR_FPS").is_ok_and(|v| v == "1"),
            label: std::env::var("DLA_GAMEBAR_NAME").unwrap_or_default(),
            pictures: shot::pictures_dir(&home, user_dirs.as_deref()).join(shot::FOLDER),
        }
    }
}

struct App {
    conn: RustConnection,
    root: Window,
    window: Window,
    gc: Gcontext,
    atoms: Atoms,
    max_request: usize,
    settings: Settings,
    started: Instant,
    layout: Layout,
    state: Option<NestedState>,
    bar: Bar,
    rate: FrameRate,
    fps: Option<u32>,
    next_fps: f64,
    hover: Option<Button>,
    pressed: Option<Button>,
    cursors: Cursors,
    look: Option<Look>,
    view: Option<PillView>,
    pill: Option<Canvas>,
    readout: Option<Canvas>,
    drawn_offset: Option<i32>,
    region: Vec<u32>,
    opaque: Option<bool>,
    capture: Capture,
    saved_until: Option<f64>,
}

pub fn run() -> i32 {
    let mut app = match App::start() {
        Ok(app) => app,
        Err(error) => {
            eprintln!("dla-gamebar: {error}");
            return 1;
        }
    };
    if let Err(error) = app.run() {
        eprintln!("dla-gamebar: {error}");
    }
    0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Look {
    Arrow,
    Hand,
    Grab,
}

#[derive(Clone, Copy, Debug, Default)]
struct Cursors {
    arrow: u32,
    hand: u32,
    grab: u32,
}

impl Cursors {
    fn get(&self, look: Look) -> u32 {
        match look {
            Look::Arrow => self.arrow,
            Look::Hand => self.hand,
            Look::Grab => self.grab,
        }
    }
}

/// The desktop theme's cursors, else the X server's own. The bar names one wherever it takes the
/// pointer, because gamescope's root cursor is a copy of whatever the desktop showed at its start.
fn load_cursors(conn: &RustConnection, screen: usize) -> Result<Cursors> {
    let database = x11rb::resource_manager::new_from_default(conn)?;
    let handle = x11rb::cursor::Handle::new(conn, screen, &database)?.reply()?;
    let load = |names: [&str; 2]| -> Result<u32> {
        for name in names {
            let cursor = handle.load_cursor(conn, name)?;
            if cursor != x11rb::NONE {
                return Ok(cursor);
            }
        }
        Ok(x11rb::NONE)
    };
    Ok(Cursors {
        arrow: load(["default", "left_ptr"])?,
        hand: load(["pointer", "hand2"])?,
        grab: load(["grab", "fleur"])?,
    })
}

fn read_state(conn: &RustConnection, root: Window, atom: u32) -> Result<Option<NestedState>> {
    let reply = conn
        .get_property(false, root, atom, AtomEnum::CARDINAL, 0, 32)?
        .reply()?;
    Ok(reply
        .value32()
        .and_then(|values| NestedState::parse(&values.collect::<Vec<_>>())))
}

fn local_now() -> LocalTime {
    // SAFETY: time and localtime_r only write to the locals passed in.
    let tm = unsafe {
        let mut seconds: libc::time_t = 0;
        let mut tm: libc::tm = std::mem::zeroed();
        libc::time(&mut seconds);
        libc::localtime_r(&seconds, &mut tm);
        tm
    };
    LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

fn wait(fd: i32, timeout: Option<f64>) {
    let millis = timeout.map_or(-1, |t| (t.max(0.0) * 1000.0).ceil().min(60_000.0) as i32);
    let mut poll = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one valid pollfd for the duration of the call.
    unsafe {
        libc::poll(&mut poll, 1, millis);
    }
}

impl App {
    fn start() -> Result<Self> {
        let (conn, screen_number) = RustConnection::connect(None)?;
        let screen = conn.setup().roots[screen_number].clone();
        let root = screen.root;
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|depth| depth.depth == 32)
            .flat_map(|depth| &depth.visuals)
            .find(|visual| visual.class == VisualClass::TRUE_COLOR)
            .map(|visual| visual.visual_id)
            .ok_or("the X server has no 32-bit visual")?;
        let atoms = Atoms::intern(&conn)?;
        let max_request = conn.maximum_request_bytes();
        let state = read_state(&conn, root, atoms.nested_state)?;
        let (width, height) = state.map_or(
            (
                u32::from(screen.width_in_pixels),
                u32::from(screen.height_in_pixels),
            ),
            |s| (s.width, s.height),
        );
        let layout = Layout::new(
            width as i32,
            height as i32,
            state.map_or(1.0, |s| s.scale()),
            state.is_some_and(|s| s.full_screen),
        );

        let colormap = conn.generate_id()?;
        conn.create_colormap(ColormapAlloc::NONE, colormap, root, visual)?;
        let window = conn.generate_id()?;
        conn.create_window(
            32,
            window,
            root,
            0,
            0,
            width.min(u32::from(u16::MAX)) as u16,
            height.min(u32::from(u16::MAX)) as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            visual,
            &CreateWindowAux::new()
                .background_pixel(0)
                .border_pixel(0)
                .colormap(colormap)
                .event_mask(
                    EventMask::ENTER_WINDOW
                        | EventMask::LEAVE_WINDOW
                        | EventMask::POINTER_MOTION
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::EXPOSURE,
                ),
        )?;
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"dla-gamebar",
        )?;
        conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"dla-gamebar\0dla-gamebar\0",
        )?;
        conn.change_property32(
            PropMode::REPLACE,
            window,
            atoms.external_overlay,
            AtomEnum::CARDINAL,
            &[1],
        )?;
        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::PROPERTY_CHANGE),
        )?;
        let gc = conn.generate_id()?;
        conn.create_gc(gc, window, &CreateGCAux::new())?;
        let cursors = load_cursors(&conn, screen_number).unwrap_or_default();

        let mut app = Self {
            conn,
            root,
            window,
            gc,
            atoms,
            max_request,
            settings: Settings::from_environment(),
            started: Instant::now(),
            layout,
            state: None,
            bar: Bar::default(),
            rate: FrameRate::default(),
            fps: None,
            next_fps: 0.0,
            hover: None,
            pressed: None,
            cursors,
            look: None,
            view: None,
            pill: None,
            readout: None,
            drawn_offset: None,
            region: Vec::new(),
            opaque: None,
            capture: Capture::Idle,
            saved_until: None,
        };
        if let Some(state) = state {
            app.apply_state(state, 0.0)?;
        }
        app.sync_region()?;
        app.sync_opacity(0.0)?;
        app.conn.map_window(window)?;
        app.conn.flush()?;
        Ok(app)
    }

    fn now(&self) -> f64 {
        self.started.elapsed().as_secs_f64()
    }

    fn run(&mut self) -> Result<()> {
        loop {
            while let Some(event) = self.conn.poll_for_event()? {
                self.handle(event)?;
            }
            let now = self.now();
            self.update(now)?;
            self.conn.flush()?;
            if let Some(event) = self.conn.poll_for_event()? {
                self.handle(event)?;
                continue;
            }
            wait(self.conn.stream().as_raw_fd(), self.timeout(now));
        }
    }

    fn frame_interval(&self) -> f64 {
        self.state.map_or(1.0 / 60.0, |s| s.frame_interval())
    }

    fn timeout(&self, now: f64) -> Option<f64> {
        let mut deadlines = Vec::new();
        if self.bar.sliding(now) {
            deadlines.push(now + self.frame_interval());
        }
        deadlines.extend(self.bar.deadline());
        if self.settings.readout || self.bar.visible(now) {
            deadlines.push(self.next_fps);
        }
        deadlines.extend(self.saved_until);
        match self.capture {
            Capture::Idle => {}
            Capture::Hiding { until } => deadlines.push(until),
            Capture::Waiting { since, .. } => deadlines.push(since + SHOT_TIMEOUT),
        }
        deadlines.into_iter().reduce(f64::min).map(|d| d - now)
    }

    fn handle(&mut self, event: Event) -> Result<()> {
        let now = self.now();
        match event {
            Event::EnterNotify(e) => self.pointer(e.event_x, e.event_y, now)?,
            Event::MotionNotify(e) => self.pointer(e.event_x, e.event_y, now)?,
            Event::LeaveNotify(_) => {
                self.bar.pointer_left(now);
                self.hover = None;
                self.pressed = None;
            }
            Event::ButtonPress(e) if e.detail == 1 => {
                self.pressed = self.button_at(e.event_x, e.event_y);
            }
            Event::ButtonRelease(e) if e.detail == 1 => {
                let button = self.button_at(e.event_x, e.event_y);
                if let Some(button) = button.filter(|b| self.pressed == Some(*b)) {
                    self.act(button, now)?;
                }
                self.pressed = None;
            }
            Event::Expose(e) if e.count == 0 => {
                self.drawn_offset = None;
                self.readout = None;
            }
            Event::PropertyNotify(e) if e.window == self.root => {
                if e.atom == self.atoms.nested_state && e.state == Property::NEW_VALUE {
                    if let Some(state) = read_state(&self.conn, self.root, self.atoms.nested_state)?
                    {
                        self.apply_state(state, now)?;
                    }
                } else if e.atom == self.atoms.screenshot && e.state == Property::DELETE {
                    self.capture_done(now);
                }
            }
            Event::Error(error) => eprintln!("dla-gamebar: X error {error:?}"),
            _ => {}
        }
        Ok(())
    }

    fn pointer(&mut self, x: i16, y: i16, now: f64) -> Result<()> {
        let (x, y) = (i32::from(x), i32::from(y));
        if self.layout.in_region(x, y, self.bar.shown()) {
            self.bar.pointer_inside(now);
        }
        self.hover = self.button_at_point(x, y);
        let movable = !self.state.is_some_and(|s| s.full_screen);
        let look = if self.hover.is_some() {
            Look::Hand
        } else if movable && self.bar.shown() && self.layout.drag_at(x, y) {
            Look::Grab
        } else {
            Look::Arrow
        };
        self.sync_cursor(look)
    }

    fn sync_cursor(&mut self, look: Look) -> Result<()> {
        let cursor = self.cursors.get(look);
        if self.look != Some(look) && cursor != x11rb::NONE {
            self.conn.change_window_attributes(
                self.window,
                &ChangeWindowAttributesAux::new().cursor(cursor),
            )?;
            self.look = Some(look);
        }
        Ok(())
    }

    fn button_at(&self, x: i16, y: i16) -> Option<Button> {
        self.button_at_point(i32::from(x), i32::from(y))
    }

    fn button_at_point(&self, x: i32, y: i32) -> Option<Button> {
        if self.bar.shown() {
            self.layout.button_at(x, y)
        } else {
            None
        }
    }

    fn act(&mut self, button: Button, now: f64) -> Result<()> {
        match button {
            Button::Pin => self.bar.toggle_pin(now),
            Button::Screenshot => {
                if self.capture == Capture::Idle {
                    self.capture = Capture::Hiding {
                        until: now + (3.0 * self.frame_interval()).max(0.05),
                    };
                }
            }
            Button::Minimize => self.request(REQUEST_MINIMIZE)?,
            Button::FullScreen => self.request(REQUEST_FULL_SCREEN)?,
            Button::Close => self.request(REQUEST_CLOSE)?,
        }
        Ok(())
    }

    fn request(&self, code: u32) -> Result<()> {
        self.conn.change_property32(
            PropMode::REPLACE,
            self.root,
            self.atoms.window_request,
            AtomEnum::CARDINAL,
            &[code],
        )?;
        Ok(())
    }

    fn capture_done(&mut self, now: f64) {
        let Capture::Waiting { requested, .. } = self.capture else {
            return;
        };
        self.capture = Capture::Idle;
        let name = shot::file_name(&self.settings.label, local_now());
        let target = shot::free_path(&self.settings.pictures, &name);
        // SAFETY: geteuid has no preconditions.
        let owner = unsafe { libc::geteuid() };
        match shot::take(Path::new(shot::GAMESCOPE_FILE), &target, requested, owner) {
            Ok(()) => self.saved_until = Some(now + SAVED_SIGN),
            Err(error) => eprintln!(
                "dla-gamebar: screenshot not saved to {}: {error}",
                target.display()
            ),
        }
    }

    fn apply_state(&mut self, state: NestedState, now: f64) -> Result<()> {
        let old = self.state.replace(state);
        self.rate.push(now, state.shown_frames);
        self.bar.pin_presses(state.pin_presses, now);
        let shape = |s: &NestedState| (s.width, s.height, s.full_screen, s.scale().to_bits());
        if old.as_ref().map(shape) == Some(shape(&state)) {
            return Ok(());
        }
        let resized = old.is_none_or(|o| (o.width, o.height) != (state.width, state.height));
        if resized {
            self.conn.configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .width(state.width)
                    .height(state.height),
            )?;
        }
        self.layout = Layout::new(
            state.width as i32,
            state.height as i32,
            state.scale(),
            state.full_screen,
        );
        self.conn.clear_area(false, self.window, 0, 0, 0, 0)?;
        self.pill = None;
        self.readout = None;
        self.drawn_offset = None;
        Ok(())
    }

    fn update(&mut self, now: f64) -> Result<()> {
        self.bar.tick(now);
        if self.saved_until.is_some_and(|until| now >= until) {
            self.saved_until = None;
        }
        if now >= self.next_fps {
            self.next_fps = now + FPS_REFRESH;
            self.fps = self.rate.value(now);
        }
        match self.capture {
            Capture::Hiding { until } if now >= until => {
                self.conn.change_property32(
                    PropMode::REPLACE,
                    self.root,
                    self.atoms.screenshot,
                    AtomEnum::CARDINAL,
                    &[SCREENSHOT_AS_SHOWN],
                )?;
                self.capture = Capture::Waiting {
                    since: now,
                    requested: SystemTime::now() - Duration::from_secs(1),
                };
            }
            Capture::Waiting { since, .. } if now >= since + SHOT_TIMEOUT => {
                eprintln!("dla-gamebar: gamescope did not answer the screenshot request");
                self.capture = Capture::Idle;
            }
            _ => {}
        }
        self.sync_region()?;
        self.sync_opacity(now)?;
        self.draw(now)
    }

    fn sync_region(&mut self) -> Result<()> {
        let region = self.layout.region(self.bar.shown(), self.bar.pinned());
        if region != self.region {
            self.conn.change_property32(
                PropMode::REPLACE,
                self.window,
                self.atoms.overlay_input,
                AtomEnum::CARDINAL,
                &region,
            )?;
            self.region = region;
        }
        Ok(())
    }

    fn sync_opacity(&mut self, now: f64) -> Result<()> {
        let opaque =
            self.capture == Capture::Idle && (self.settings.readout || self.bar.visible(now));
        if self.opaque != Some(opaque) {
            self.conn.change_property32(
                PropMode::REPLACE,
                self.window,
                self.atoms.opacity,
                AtomEnum::CARDINAL,
                &[if opaque { OPAQUE } else { 0 }],
            )?;
            self.opaque = Some(opaque);
        }
        Ok(())
    }

    fn draw(&mut self, now: f64) -> Result<()> {
        let view = PillView {
            hover: self.hover,
            pressed: self.pressed,
            pinned: self.bar.pinned(),
            full_screen: self.state.is_some_and(|s| s.full_screen),
            saved: self.saved_until.is_some(),
            fps: self.fps,
        };
        if self.view != Some(view) {
            if self.view.map(|v| v.fps) != Some(view.fps) {
                self.readout = None;
            }
            self.view = Some(view);
            self.pill = None;
        }
        let overlap = self.layout.readout.intersects(&self.layout.track);
        let mut readout_drawn = false;
        if self.settings.readout && self.readout.is_none() {
            let canvas = pill::readout(&self.layout, self.fps);
            self.put(&canvas, self.layout.readout.x, self.layout.readout.y)?;
            self.readout = Some(canvas);
            readout_drawn = true;
        }
        let pill_changed = self.pill.is_none();
        let pill = match self.pill.take() {
            Some(canvas) => canvas,
            None => pill::pill(&self.layout, &view),
        };
        let offset = bar::offset(self.bar.position(now), self.layout.track.h);
        let hidden = offset <= -self.layout.track.h;
        let moved = self.drawn_offset != Some(offset);
        if moved || (pill_changed && !hidden) || (readout_drawn && overlap) {
            let band = pill::track(&self.layout, &pill, offset, self.readout.as_ref());
            self.put(&band, self.layout.track.x, self.layout.track.y)?;
            self.drawn_offset = Some(offset);
        }
        self.pill = Some(pill);
        Ok(())
    }

    fn put(&self, canvas: &Canvas, x: i32, y: i32) -> Result<()> {
        if canvas.width == 0 || canvas.height == 0 {
            return Ok(());
        }
        let row = canvas.width as usize * 4;
        let rows = (self.max_request.saturating_sub(64) / row).clamp(1, canvas.height as usize);
        let bytes = canvas.to_bytes();
        for start in (0..canvas.height as usize).step_by(rows) {
            let count = rows.min(canvas.height as usize - start);
            self.conn.put_image(
                ImageFormat::Z_PIXMAP,
                self.window,
                self.gc,
                canvas.width as u16,
                count as u16,
                x as i16,
                (y + start as i32) as i16,
                0,
                32,
                &bytes[start * row..(start + count) * row],
            )?;
        }
        Ok(())
    }
}

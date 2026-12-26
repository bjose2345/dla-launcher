//! What GPUI does not offer on X11 (ADR 0114): keep the bar above other windows and off the
//! taskbar, never take the keyboard on a click, no frame, open at a place, grow and shrink about
//! an edge, let clicks through the part of the window the bar does not use, and tell the
//! launcher where the player moved the bar. All of it goes through a second connection of our
//! own.

use std::error::Error;
use std::io::Read as _;
use std::io::Write as _;
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use futures::channel::mpsc::UnboundedSender;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use x11rb::connection::Connection;
use x11rb::properties::{WmHints, WmSizeHints, WmSizeHintsSpecification};
use x11rb::protocol::Event;
use x11rb::protocol::randr::ConnectionExt as _;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::{
    AtomEnum, ChangeWindowAttributesAux, ClientMessageEvent, ClipOrdering, ConfigureWindowAux,
    ConnectionExt as _, EventMask, Gravity, PropMode, Rectangle, Window,
};
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use crate::place::{Frame, Placement, Rect, Screen, Sizes};
use crate::protocol::{self, Outgoing};

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        WM_STATE,
        _MOTIF_WM_HINTS,
        _NET_WM_STATE,
        _NET_WM_STATE_ABOVE,
        _NET_WM_STATE_SKIP_TASKBAR,
        _NET_WM_STATE_SKIP_PAGER,
        _NET_WORKAREA,
        _NET_CURRENT_DESKTOP,
    }
}

const SETTLE: Duration = Duration::from_millis(300);
const STATE_REQUESTS: u8 = 3;
const NET_WM_STATE_ADD: u32 = 1;
const SOURCE_APPLICATION: u32 = 1;
const MOTIF_DECORATIONS: u32 = 2;

type Failure = Box<dyn Error>;

pub struct Desktop {
    pub compositor: bool,
}

pub fn desktop() -> Result<Desktop, Failure> {
    let (connection, screen) = x11rb::connect(None)?;
    let selection = connection
        .intern_atom(false, format!("_NET_WM_CM_S{screen}").as_bytes())?
        .reply()?
        .atom;
    let compositor = connection.get_selection_owner(selection)?.reply()?.owner != x11rb::NONE;
    Ok(Desktop { compositor })
}

fn monitors(connection: &RustConnection, screen: usize) -> (Vec<Rect>, Option<usize>) {
    let setup_screen = &connection.setup().roots[screen];
    let listed = connection
        .randr_get_monitors(setup_screen.root, true)
        .ok()
        .and_then(|cookie| cookie.reply().ok());
    if let Some(reply) = listed.filter(|reply| !reply.monitors.is_empty()) {
        let primary = reply.monitors.iter().position(|monitor| monitor.primary);
        let rects = reply
            .monitors
            .iter()
            .map(|monitor| Rect {
                x: monitor.x.into(),
                y: monitor.y.into(),
                width: monitor.width.into(),
                height: monitor.height.into(),
            })
            .collect();
        return (rects, primary);
    }
    let whole = Rect {
        x: 0,
        y: 0,
        width: setup_screen.width_in_pixels.into(),
        height: setup_screen.height_in_pixels.into(),
    };
    (vec![whole], Some(0))
}

pub fn window_id(window: &impl HasWindowHandle) -> Option<u32> {
    match window.window_handle().ok()?.as_raw() {
        RawWindowHandle::Xcb(handle) => Some(handle.window.get()),
        RawWindowHandle::Xlib(handle) => u32::try_from(handle.window).ok(),
        _ => None,
    }
}

enum Request {
    Place(i32, i32),
    Bar { height: u32, drawn: u32 },
}

pub struct Keeper {
    requests: Sender<Request>,
    wake: UnixStream,
}

impl Keeper {
    pub fn place(&self, x: i32, y: i32) {
        self.send(Request::Place(x, y));
    }

    /// The window's height and the bar's drawn in it, in physical pixels; the keeper picks the
    /// edge that stays and lets clicks through the rest.
    pub fn bar(&self, height: u32, drawn: u32) {
        self.send(Request::Bar { height, drawn });
    }

    fn send(&self, request: Request) {
        if self.requests.send(request).is_ok() {
            let _ = (&self.wake).write_all(&[1]);
        }
    }
}

pub struct Kept {
    pub keeper: Keeper,
    pub window: Rect,
    pub frame: Frame,
}

/// Sets the hints on the window GPUI created unmapped, maps it at the place (the short bar's,
/// or the default) `height` high, and watches it on a thread of its own from then on, sending
/// each new frame to `frames`.
pub fn keep(
    window: Window,
    place: Option<(i32, i32)>,
    sizes: Sizes,
    height: u32,
    frames: UnboundedSender<Frame>,
) -> Result<Kept, Failure> {
    let (connection, screen) = x11rb::connect(None)?;
    let atoms = Atoms::new(&connection)?.reply()?;
    let (monitors, primary) = monitors(&connection, screen);
    let screen_now = Screen {
        monitors: &monitors,
        work_area: work_area(&connection, screen, &atoms),
    };
    let placement = Placement::open(place, primary, sizes, height, &screen_now);
    let (origin, size) = (placement.window(), placement.size());
    let frame = placement.frame(&screen_now);
    prepare(&connection, window, &atoms, origin, size)?;
    let (requests, received) = mpsc::channel();
    let (wake, woken) = UnixStream::pair()?;
    woken.set_nonblocking(true)?;
    std::thread::Builder::new()
        .name("x11".into())
        .spawn(move || {
            Watch {
                connection,
                screen,
                window,
                atoms,
                placement,
                drawn: size.1,
                frames,
                frame,
                state_requests: 0,
                settle_at: None,
            }
            .run(&received, woken)
        })?;
    Ok(Kept {
        keeper: Keeper { requests, wake },
        window: Rect {
            x: origin.0,
            y: origin.1,
            width: size.0,
            height: size.1,
        },
        frame,
    })
}

/// EWMH: the current desktop's work area, outside panels and docks.
fn work_area(connection: &RustConnection, screen: usize, atoms: &Atoms) -> Option<Rect> {
    let root = connection.setup().roots[screen].root;
    let property = |atom, length| {
        connection
            .get_property(false, root, atom, AtomEnum::CARDINAL, 0, length)
            .ok()?
            .reply()
            .ok()
    };
    let desktop = property(atoms._NET_CURRENT_DESKTOP, 1)
        .and_then(|reply| reply.value32()?.next())
        .unwrap_or(0) as usize;
    let areas: Vec<u32> = property(atoms._NET_WORKAREA, 4 * 64)?.value32()?.collect();
    let (areas, _) = areas.as_chunks::<4>();
    let [x, y, width, height] = *areas.get(desktop).or(areas.first())?;
    Some(Rect {
        x: i32::try_from(x).ok()?,
        y: i32::try_from(y).ok()?,
        width,
        height,
    })
}

/// A fixed size the window manager keeps, and a position it honours.
fn size_hints(
    connection: &RustConnection,
    window: Window,
    origin: (i32, i32),
    size: (u32, u32),
) -> Result<(), Failure> {
    let width = i32::try_from(size.0)?;
    let height = i32::try_from(size.1)?;
    let mut normal = WmSizeHints::get_normal_hints(connection, window)?
        .reply()?
        .unwrap_or_else(WmSizeHints::new);
    normal.position = Some((WmSizeHintsSpecification::UserSpecified, origin.0, origin.1));
    normal.size = Some((WmSizeHintsSpecification::ProgramSpecified, width, height));
    normal.min_size = Some((width, height));
    normal.max_size = Some((width, height));
    normal.win_gravity = Some(Gravity::NORTH_WEST);
    normal.set_normal_hints(connection, window)?;
    Ok(())
}

fn prepare(
    connection: &RustConnection,
    window: Window,
    atoms: &Atoms,
    origin: (i32, i32),
    size: (u32, u32),
) -> Result<(), Failure> {
    // ICCCM: with input false and no WM_TAKE_FOCUS (GPUI sets none), the window manager never
    // gives the bar the keyboard, so a click leaves the game or program in front with it.
    let mut hints = WmHints::get(connection, window)?
        .reply()?
        .unwrap_or_else(WmHints::new);
    hints.input = Some(false);
    hints.set(connection, window)?;

    size_hints(connection, window, origin, size)?;

    connection.change_property32(
        PropMode::REPLACE,
        window,
        atoms._MOTIF_WM_HINTS,
        atoms._MOTIF_WM_HINTS,
        &[MOTIF_DECORATIONS, 0, 0, 0, 0],
    )?;
    connection.change_property32(
        PropMode::REPLACE,
        window,
        atoms._NET_WM_STATE,
        AtomEnum::ATOM,
        &[
            atoms._NET_WM_STATE_ABOVE,
            atoms._NET_WM_STATE_SKIP_TASKBAR,
            atoms._NET_WM_STATE_SKIP_PAGER,
        ],
    )?;
    connection.change_window_attributes(
        window,
        &ChangeWindowAttributesAux::new()
            .event_mask(EventMask::STRUCTURE_NOTIFY | EventMask::PROPERTY_CHANGE),
    )?;
    connection.configure_window(window, &ConfigureWindowAux::new().x(origin.0).y(origin.1))?;
    connection.map_window(window)?;
    connection.flush()?;
    Ok(())
}

struct Watch {
    connection: RustConnection,
    screen: usize,
    window: Window,
    atoms: Atoms,
    placement: Placement,
    /// The height of the bar drawn in the window, which alone takes clicks.
    drawn: u32,
    frames: UnboundedSender<Frame>,
    frame: Frame,
    state_requests: u8,
    settle_at: Option<Instant>,
}

impl Watch {
    fn root(&self) -> Window {
        self.connection.setup().roots[self.screen].root
    }

    fn run(mut self, requests: &Receiver<Request>, mut woken: UnixStream) {
        if self.is_managed() {
            self.request_state();
        }
        loop {
            let mut drained = [0u8; 64];
            loop {
                match woken.read(&mut drained) {
                    Ok(0) => return,
                    Ok(_) => {}
                    Err(_) => break,
                }
            }
            while let Ok(request) = requests.try_recv() {
                match request {
                    Request::Place(x, y) => self.place((x, y)),
                    Request::Bar { height, drawn } => self.set_bar(height, drawn),
                }
            }
            if self
                .settle_at
                .is_some_and(|deadline| deadline <= Instant::now())
            {
                self.settle_at = None;
                self.report_move();
            }
            // Replies read in the steps above may have queued events inside the connection, where
            // poll(2) cannot see them, so the queue is emptied last.
            loop {
                match self.connection.poll_for_event() {
                    Ok(Some(event)) => {
                        if !self.handle(event) {
                            return;
                        }
                    }
                    Ok(None) => break,
                    Err(_) => return,
                }
            }
            let timeout = self
                .settle_at
                .map(|deadline| deadline.saturating_duration_since(Instant::now()));
            if !wait(&self.connection, &woken, timeout) {
                return;
            }
        }
    }

    fn handle(&mut self, event: Event) -> bool {
        match event {
            Event::PropertyNotify(event) if event.window == self.window => {
                let managed = event.atom == self.atoms.WM_STATE && self.state_requests == 0;
                let refused = event.atom == self.atoms._NET_WM_STATE
                    && (1..STATE_REQUESTS).contains(&self.state_requests)
                    && !self.is_above();
                if managed || refused {
                    self.request_state();
                }
            }
            Event::ConfigureNotify(event) if event.window == self.window => {
                self.settle_at = Some(Instant::now() + SETTLE);
            }
            Event::DestroyNotify(event) if event.window == self.window => return false,
            _ => {}
        }
        true
    }

    fn is_managed(&self) -> bool {
        self.connection
            .get_property(
                false,
                self.window,
                self.atoms.WM_STATE,
                self.atoms.WM_STATE,
                0,
                2,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .is_some_and(|reply| reply.value_len > 0)
    }

    fn is_above(&self) -> bool {
        self.connection
            .get_property(
                false,
                self.window,
                self.atoms._NET_WM_STATE,
                AtomEnum::ATOM,
                0,
                32,
            )
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .and_then(|reply| {
                reply
                    .value32()
                    .map(|mut atoms| atoms.any(|atom| atom == self.atoms._NET_WM_STATE_ABOVE))
            })
            .unwrap_or(false)
    }

    /// EWMH: once the window manager has taken the window, its state changes only through these
    /// messages to the root window; the property set before mapping is read by some managers only.
    fn request_state(&mut self) {
        self.state_requests += 1;
        let root = self.root();
        for (first, second) in [
            (self.atoms._NET_WM_STATE_ABOVE, 0),
            (
                self.atoms._NET_WM_STATE_SKIP_TASKBAR,
                self.atoms._NET_WM_STATE_SKIP_PAGER,
            ),
        ] {
            let message = ClientMessageEvent::new(
                32,
                self.window,
                self.atoms._NET_WM_STATE,
                [NET_WM_STATE_ADD, first, second, SOURCE_APPLICATION, 0],
            );
            let _ = self.connection.send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_REDIRECT | EventMask::SUBSTRUCTURE_NOTIFY,
                message,
            );
        }
        let _ = self.connection.flush();
    }

    fn place(&mut self, place: (i32, i32)) {
        let (monitors, work_area) = self.desktop_now();
        let screen = Screen {
            monitors: &monitors,
            work_area,
        };
        self.placement.place(place, &screen);
        let origin = self.placement.window();
        let _ = self.connection.configure_window(
            self.window,
            &ConfigureWindowAux::new().x(origin.0).y(origin.1),
        );
        self.show(&screen);
    }

    /// The window goes where the short bar's place puts it, never from where it is now: GPUI
    /// creates its window 2 pixels right of the place it is given, and the window manager applies
    /// the place asked for before mapping in its own time.
    fn set_bar(&mut self, height: u32, drawn: u32) {
        let (monitors, work_area) = self.desktop_now();
        let screen = Screen {
            monitors: &monitors,
            work_area,
        };
        self.drawn = drawn;
        if self.placement.set_height(height, &screen) {
            self.tell(&screen);
            let (origin, size) = (self.placement.window(), self.placement.size());
            log::info!("height {}: at {origin:?}", size.1);
            let _ = size_hints(&self.connection, self.window, origin, size);
            let _ = self.connection.configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .x(origin.0)
                    .y(origin.1)
                    .height(size.1),
            );
        }
        self.show(&screen);
    }

    /// The view hears of a new frame before the window takes its new height: drawn for the new
    /// frame in the old window the bar is held inside it, while drawn for the old frame in a
    /// grown window it would stand a frame away from its edge.
    fn tell(&mut self, screen: &Screen) -> Frame {
        let frame = self.placement.frame(screen);
        if frame != self.frame {
            self.frame = frame;
            let _ = self.frames.unbounded_send(frame);
        }
        frame
    }

    /// Clicks reach the bar only where it is drawn; the rest of the window lets them through to
    /// what is under it.
    fn show(&mut self, screen: &Screen) {
        let frame = self.tell(screen);
        let drawn = self.drawn.clamp(frame.short, frame.height);
        let shape = Rectangle {
            x: 0,
            y: i16::try_from(frame.top(drawn)).unwrap_or(i16::MAX),
            width: u16::try_from(self.placement.size().0).unwrap_or(u16::MAX),
            height: u16::try_from(drawn).unwrap_or(u16::MAX),
        };
        let _ = self.connection.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            self.window,
            0,
            0,
            &[shape],
        );
        let _ = self.connection.flush();
    }

    fn desktop_now(&self) -> (Vec<Rect>, Option<Rect>) {
        let (monitors, _) = monitors(&self.connection, self.screen);
        (
            monitors,
            work_area(&self.connection, self.screen, &self.atoms),
        )
    }

    fn position(&self) -> Option<(i32, i32)> {
        let reply = self
            .connection
            .translate_coordinates(self.window, self.root(), 0, 0)
            .ok()?
            .reply()
            .ok()?;
        Some((i32::from(reply.dst_x), i32::from(reply.dst_y)))
    }

    fn report_move(&mut self) {
        let Some(at) = self.position() else {
            return;
        };
        let (monitors, work_area) = self.desktop_now();
        let screen = Screen {
            monitors: &monitors,
            work_area,
        };
        let settled = self.placement.settled(at, self.drawn, &screen);
        if let Some((x, y)) = settled.moved {
            protocol::send(&Outgoing::Moved { x, y });
        }
        if let Some((x, y)) = settled.window {
            log::info!("the kept edge changed sides: window to {x},{y}");
            let _ = self
                .connection
                .configure_window(self.window, &ConfigureWindowAux::new().x(x).y(y));
        }
        self.show(&screen);
    }
}

fn wait(connection: &RustConnection, woken: &UnixStream, timeout: Option<Duration>) -> bool {
    let mut descriptors = [
        libc::pollfd {
            fd: connection.stream().as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
        libc::pollfd {
            fd: woken.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    let timeout = timeout.map_or(-1, |timeout| {
        i32::try_from(timeout.as_millis().saturating_add(1)).unwrap_or(i32::MAX)
    });
    // SAFETY: two valid pollfd entries that outlive the call.
    let result = unsafe {
        libc::poll(
            descriptors.as_mut_ptr(),
            descriptors.len() as libc::nfds_t,
            timeout,
        )
    };
    result >= 0 || std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted
}

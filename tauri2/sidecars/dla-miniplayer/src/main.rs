//! The mini player (ADR 0114): a small bar above other windows that the launcher starts while it
//! is minimized. It shows what the launcher writes to its stdin and writes the player's presses
//! to its stdout, one JSON object per line, and it ends when its stdin ends.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod accent;
mod cover;
mod deck;
mod fonts;
mod icons;
mod input;
mod layout;
mod place;
mod protocol;
mod state;
mod view;
#[cfg(target_os = "linux")]
mod x11;

pub const PROGRAM: &str = "dla-miniplayer";
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_GRAPHICS: i32 = 3;
pub const EXIT_DISPLAY: i32 = 4;
pub const EXIT_FONTS: i32 = 5;

fn main() {
    match std::env::args().nth(1).as_deref() {
        None => {}
        Some("--version") => {
            println!("{PROGRAM} {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some(_) => {
            eprintln!("usage: {PROGRAM} [--version]");
            std::process::exit(EXIT_USAGE);
        }
    }
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(match std::env::var("DLA_MINIPLAYER_LOG").as_deref() {
            Ok("trace") => log::LevelFilter::Trace,
            Ok("debug") => log::LevelFilter::Debug,
            Ok("info") => log::LevelFilter::Info,
            _ => log::LevelFilter::Warn,
        });
    }
    #[cfg(target_os = "linux")]
    let setup = linux_setup();
    #[cfg(not(target_os = "linux"))]
    let setup = view::Setup { rounded: true };
    view::run(setup, input::start());
}

#[cfg(target_os = "linux")]
fn linux_setup() -> view::Setup {
    // SAFETY: no thread exists yet. GPUI is built with X11 only; the launcher runs on X11 too
    // (GDK_BACKEND=x11), and a Wayland address left in the environment must not lead GPUI away.
    // Mesa's software renderer (llvmpipe) spreads each frame over one thread per core, which for
    // a window this small costs nearly twice the CPU of one thread (ADR 0114); hardware drivers
    // do not read the variable, and a value the player set is kept.
    unsafe {
        std::env::remove_var("WAYLAND_DISPLAY");
        std::env::remove_var("WAYLAND_SOCKET");
        if std::env::var_os("LP_NUM_THREADS").is_none() {
            std::env::set_var("LP_NUM_THREADS", "1");
        }
    }
    let desktop = match x11::desktop() {
        Ok(desktop) => desktop,
        Err(error) => {
            eprintln!("{PROGRAM}: no X11 display: {error}");
            std::process::exit(EXIT_DISPLAY);
        }
    };
    if !desktop.compositor {
        eprintln!("{PROGRAM}: no compositor, square corners");
    }
    view::Setup {
        rounded: desktop.compositor,
    }
}

struct StderrLog;

impl log::Log for StderrLog {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        !metadata.target().starts_with("zbus") && !metadata.target().starts_with("tracing")
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!(
                "{PROGRAM}: [{} {}] {}",
                record.level(),
                record.target(),
                record.args()
            );
        }
    }

    fn flush(&self) {}
}

static LOGGER: StderrLog = StderrLog;

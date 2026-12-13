//! The hover bar the launcher starts beside a game inside its bundled gamescope (ADR 0087): an
//! output-sized overlay window that gamescope composites over the game and hands the pointer to
//! over the regions the bar names (patch 0005).
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

mod bar;
mod glyphs;
mod icons;
mod layout;
mod paint;
mod pill;
mod shot;
mod state;
#[cfg(target_os = "linux")]
mod x11;

fn main() {
    #[cfg(target_os = "linux")]
    std::process::exit(x11::run());
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("dla-gamebar runs only inside gamescope on Linux");
        std::process::exit(2);
    }
}

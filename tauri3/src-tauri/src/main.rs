#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // `pkexec` runs this program as root to install a launcher update (ADR
    // 0100). That start is told apart before anything else, so no argument
    // it is given can send it into CEF's code below.
    #[cfg(all(target_os = "linux", feature = "chromium"))]
    dla_launcher_tauri::install_launcher_update_if_asked();
    // Chromium starts this executable again for its renderer, GPU and other
    // helper processes; they go to CEF before the launcher starts. This is
    // what `#[tauri_runtime_cef::cef_entry_point]` does, written out so the
    // line above comes first.
    if std::env::args_os().any(|argument| argument.to_string_lossy().starts_with("--type=")) {
        tauri_runtime_cef::run_cef_helper_process();
        return;
    }
    configure_linux_display_backend();
    dla_launcher_tauri::run();
}

#[cfg(target_os = "linux")]
fn configure_linux_display_backend() {
    // As in tauri2/src-tauri/src/main.rs: the native video surface must track
    // absolute bounds, which Wayland does not expose. CEF's runtime is X11 too.
    unsafe {
        std::env::set_var("GDK_BACKEND", "x11");
    }
    // GTK 4 names every window's WM_CLASS after GLib's program name, which,
    // unlike GTK 3, it never sets from the command line. Left unset, the class
    // is empty and the desktop cannot tie the windows to the desktop entry,
    // whose StartupWMClass is this program's name too (ADR 0054).
    let program = std::ffi::CString::new(env!("CARGO_BIN_NAME")).expect("program name");
    // SAFETY: GLib copies the name, and nothing that reads it has started yet.
    unsafe { glib_sys::g_set_prgname(program.as_ptr()) };
}

#[cfg(not(target_os = "linux"))]
fn configure_linux_display_backend() {}

//! The experimental Chromium build (tauri3/): the same launcher on Tauri 3 with
//! its CEF runtime instead of the system webview. Only that build compiles
//! this module.

use tauri_runtime_cef::{AutoplayPolicy, Cef, RemoteDebugging, SandboxPolicy};

/// Chromium's settings for the launcher. The development container cannot
/// start Chromium's sandbox, as it cannot start WebKit's (compose.yaml), so
/// `DLA_CHROMIUM_DISABLE_SANDBOX` turns it off there.
///
/// The page only ever loads the launcher's own files and protocols; every
/// remote request (covers, downloads, translation) goes through Rust. So the
/// Chromium services that call Google on their own stay off: Safe Browsing's
/// hash list, the component updater's certificate data and the spell checker's
/// dictionary download. Playback starts from the launcher's own code (a resumed
/// track, the next one in a queue), which Chromium's default autoplay policy
/// would block until a click.
///
/// The Chromium profile is [`Profile::root_cache_path`].
pub fn runtime(profile: &Profile) -> Cef {
    let sandbox = if std::env::var_os("DLA_CHROMIUM_DISABLE_SANDBOX").is_some() {
        SandboxPolicy::Disabled
    } else {
        SandboxPolicy::Auto
    };
    let runtime = Cef::default()
        .sandbox(sandbox)
        .safe_browsing(false)
        .component_updates(false)
        .spell_checking(false)
        .autoplay(AutoplayPolicy::NoUserGestureRequired)
        .root_cache_path(profile.root_cache_path());
    // For checking the page from inside the development container only: the
    // protocol has no authentication and any local process can reach the port.
    match std::env::var("DLA_CHROMIUM_DEVTOOLS_PORT")
        .ok()
        .and_then(|port| port.parse().ok())
    {
        Some(port) => runtime.remote_debugging(RemoteDebugging::Port {
            port,
            allowed_origins: Vec::new(),
        }),
        None => runtime,
    }
}

/// How long a start waits for a launcher of the same profile that is still
/// starting or closing.
#[cfg(target_os = "linux")]
const HAND_OFF_WAIT: std::time::Duration = std::time::Duration::from_secs(30);
#[cfg(target_os = "linux")]
const HAND_OFF_RETRY: std::time::Duration = std::time::Duration::from_millis(100);

/// The lock of the profile this process claimed. Never dropped: the kernel
/// releases it when the process ends, also when it is killed.
#[cfg(target_os = "linux")]
static PROFILE_LOCK: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();

/// The folders a start of the launcher works in: its Chromium profile and its
/// library (the app data folder).
///
/// Chromium opens a profile in one process at a time. Tauri's single-instance
/// plugin registers only after the runtime has started CEF, so on its own a
/// second start reaches `cef::initialize` first: CEF passes the start to the
/// open launcher's Chromium, which does nothing with it, and refuses to start.
/// The profile is therefore claimed before the runtime is built
/// ([`Profile::claim_or_hand_off`]), and the plugin's D-Bus name carries the
/// profile's key ([`Profile::dbus_id`]).
///
/// A development build keeps its own Chromium profile (`cef-dev` beside the
/// runtime's default `cef` under the app's cache directory): a release build
/// writes `devtools.remote_debugging.allowed = false` into the profile it
/// opens, which closed the development build's DevTools port whenever a
/// packaged build had run, and a profile Chromium migrated forward is not
/// meant to be opened by an older Chromium again.
pub struct Profile {
    identifier: String,
    cache_root: std::path::PathBuf,
    key: u64,
}

impl Profile {
    pub fn new(identifier: &str) -> Self {
        let cache_root = dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(identifier)
            .join(if cfg!(debug_assertions) {
                "cef-dev"
            } else {
                "cef"
            });
        let data = dirs::data_dir().unwrap_or_default().join(identifier);
        Self::at(identifier, &data, cache_root)
    }

    fn at(identifier: &str, data: &std::path::Path, cache_root: std::path::PathBuf) -> Self {
        use std::os::unix::ffi::OsStrExt;

        // FNV-1a: the key names a lock file and a D-Bus name that launchers of
        // different versions must agree on, so it cannot come from a hasher
        // whose output may change between Rust releases.
        let mut key: u64 = 0xcbf2_9ce4_8422_2325;
        for byte in data
            .as_os_str()
            .as_bytes()
            .iter()
            .chain(std::iter::once(&0))
            .chain(cache_root.as_os_str().as_bytes())
        {
            key = (key ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3);
        }
        Self {
            identifier: identifier.to_owned(),
            cache_root,
            key,
        }
    }

    pub fn root_cache_path(&self) -> &std::path::Path {
        &self.cache_root
    }

    /// The single-instance plugin's D-Bus ID. A launcher with another data or
    /// cache folder, as test launchers have, gets another name and never
    /// reaches this one, even on the same session bus.
    pub fn dbus_id(&self) -> String {
        format!("{}.Profile{:016x}", self.identifier, self.key)
    }

    #[cfg(target_os = "linux")]
    fn lock_path(&self) -> std::path::PathBuf {
        self.cache_root
            .with_file_name(format!("instance-{:016x}.lock", self.key))
    }

    /// Returns when this process is the profile's launcher, holding the
    /// profile's lock until it ends. While another launcher holds the lock,
    /// hands this start's arguments and working folder to it through the
    /// single-instance plugin, as the plugin's own second start does, and
    /// ends the process with code 0; that launcher then runs the plugin's
    /// callback, which shows its window. The other launcher may be starting,
    /// before its plugin has registered, or closing, after it gave up its
    /// name ([`stop_taking_starts`]), so a start retries until it can hand
    /// over or the lock is free, for [`HAND_OFF_WAIT`] at most.
    #[cfg(target_os = "linux")]
    pub fn claim_or_hand_off(&self, arguments: &[std::ffi::OsString]) {
        let file = match self.open_lock() {
            Ok(file) => file,
            Err(error) => {
                eprintln!("DLA Launcher could not open its profile lock: {error}");
                return;
            }
        };
        let deadline = std::time::Instant::now() + HAND_OFF_WAIT;
        let mut bus = None;
        loop {
            match try_lock(&file) {
                Ok(true) => {
                    let _ = PROFILE_LOCK.set(file);
                    return;
                }
                Ok(false) => {}
                Err(error) => {
                    eprintln!("DLA Launcher could not lock its profile: {error}");
                    return;
                }
            }
            let bus = bus.get_or_insert_with(|| {
                zbus::blocking::Connection::session().unwrap_or_else(|error| {
                    eprintln!(
                        "DLA Launcher is already open, and this start cannot reach it without a D-Bus session: {error}"
                    );
                    std::process::exit(1)
                })
            });
            if self.hand_off(bus, arguments).is_ok() {
                std::process::exit(0);
            }
            if std::time::Instant::now() >= deadline {
                eprintln!(
                    "DLA Launcher is already open and did not answer within {} seconds",
                    HAND_OFF_WAIT.as_secs()
                );
                std::process::exit(1);
            }
            std::thread::sleep(HAND_OFF_RETRY);
        }
    }

    #[cfg(target_os = "linux")]
    fn open_lock(&self) -> std::io::Result<std::fs::File> {
        let lock_path = self.lock_path();
        if let Some(folder) = lock_path.parent() {
            let _ = std::fs::create_dir_all(folder);
        }
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&lock_path)
    }

    /// The profile's lock once no launcher of this profile runs, or `None`
    /// after `wait`. The update runner holds it while the system replaces
    /// the launcher's files, so a start meanwhile waits as it waits for a
    /// closing launcher, instead of starting from files being replaced. The
    /// lock goes with the returned file.
    #[cfg(target_os = "linux")]
    pub fn lock_once_closed(&self, wait: std::time::Duration) -> Option<std::fs::File> {
        let file = self.open_lock().ok()?;
        let deadline = std::time::Instant::now() + wait;
        loop {
            if try_lock(&file).ok()? {
                return Some(file);
            }
            if std::time::Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(HAND_OFF_RETRY);
        }
    }

    /// The bus name and object path the plugin serves for [`Self::dbus_id`]
    /// (tauri-plugin-single-instance 3.0.0-alpha.3, `platform_impl/linux.rs`).
    #[cfg(target_os = "linux")]
    fn single_instance_address(&self) -> (String, String) {
        let name = format!("{}.SingleInstance", self.dbus_id());
        let path = format!("/{}", name.replace('.', "/").replace('-', "_"));
        (name, path)
    }

    /// The plugin's own call, with the arguments as `std::env::args_os`
    /// gives them, lossily as text.
    #[cfg(target_os = "linux")]
    fn hand_off(
        &self,
        bus: &zbus::blocking::Connection,
        arguments: &[std::ffi::OsString],
    ) -> zbus::Result<()> {
        let (name, path) = self.single_instance_address();
        let arguments = arguments
            .iter()
            .map(|argument| argument.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        let folder = std::env::current_dir().unwrap_or_default();
        bus.call_method(
            Some(name.as_str()),
            path.as_str(),
            Some("org.SingleInstance.DBus"),
            "ExecuteCallback",
            &(arguments, folder.to_string_lossy().as_ref()),
        )
        .map(|_| ())
    }
}

/// Whether this call took the lock; false while another open file holds it.
#[cfg(target_os = "linux")]
fn try_lock(file: &std::fs::File) -> std::io::Result<bool> {
    use std::os::fd::AsRawFd;

    loop {
        // SAFETY: flock only reads the descriptor, which `file` keeps open.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
            return Ok(true);
        }
        let error = std::io::Error::last_os_error();
        match error.raw_os_error() {
            Some(libc::EWOULDBLOCK) => return Ok(false),
            Some(libc::EINTR) => continue,
            _ => return Err(error),
        }
    }
}

/// Gives up the single-instance name once the launcher is closing for sure.
/// A start that comes later finds the profile still locked but no one to hand
/// over to, waits for this process to end and then opens a launcher of its
/// own, instead of showing a window that is about to close.
///
/// The plugin releases the name with a blocking D-Bus call, which panics on a
/// thread of the async runtime, where commands run; so it runs on a thread of
/// its own.
#[cfg(target_os = "linux")]
pub fn stop_taking_starts(app: &tauri::AppHandle) {
    let app = app.clone();
    std::thread::spawn(move || tauri_plugin_single_instance::destroy(&app));
}

/// Lets the main thread sleep between events on Linux. The runtime drives CEF
/// from the GLib loop that GTK runs (CEF's external message pump), but CEF
/// still builds Chromium's GLib pump for the main thread, and that pump's work
/// source joins the same loop. CEF never runs the pump, so the source asks GLib
/// for a poll timeout of zero on every pass (`MessagePumpGlib::HandlePrepare`
/// returns 0 while the pump is not running) and the loop spins one core at
/// 100%. Nothing else uses the source: its check is false while the pump is
/// not running, and CEF schedules Chromium's work through the runtime instead
/// of the source's wake-up pipe. Must run on the main thread after CEF starts.
#[cfg(target_os = "linux")]
pub fn remove_idle_glib_work_source() {
    use glib_sys::{
        G_PRIORITY_DEFAULT_IDLE, GFALSE, g_idle_source_new, g_main_context_default,
        g_main_context_find_source_by_id, g_source_attach, g_source_destroy, g_source_get_priority,
        g_source_unref,
    };

    let mut removed = 0;
    // SAFETY: the main thread owns the default main context, and every source
    // is used only while the context holds it. GSourceFuncs is GLib's public
    // vtable; calling a work source's prepare outside a loop pass only reads
    // the pump's state.
    unsafe {
        let context = g_main_context_default();
        // A context numbers its sources in order, so a new source's ID is one
        // past every source attached so far.
        let probe = g_idle_source_new();
        let next_id = g_source_attach(probe, context);
        g_source_destroy(probe);
        g_source_unref(probe);
        for id in 1..next_id {
            let source = g_main_context_find_source_by_id(context, id);
            if source.is_null() || g_source_get_priority(source) != G_PRIORITY_DEFAULT_IDLE {
                continue;
            }
            let funcs = (*source).source_funcs;
            let Some(prepare) = (*funcs).prepare else {
                continue;
            };
            if (*funcs).dispatch.is_none() || !defined_in_libcef(prepare as *const libc::c_void) {
                continue;
            }
            let mut timeout = -1;
            if prepare(source, &mut timeout) == GFALSE && timeout == 0 {
                g_source_destroy(source);
                removed += 1;
            }
        }
    }
    log::info!(target: "dla::lifecycle", "event=chromium_glib_work_source_removed count={removed}");
}

#[cfg(target_os = "linux")]
fn defined_in_libcef(address: *const libc::c_void) -> bool {
    // SAFETY: dladdr only reads the loader's tables and fills `info`, whose
    // file name stays valid while the library is loaded, as libcef always is.
    unsafe {
        let mut info: libc::Dl_info = std::mem::zeroed();
        if libc::dladdr(address, &mut info) == 0 || info.dli_fname.is_null() {
            return false;
        }
        std::ffi::CStr::from_ptr(info.dli_fname)
            .to_bytes()
            .rsplit(|byte| *byte == b'/')
            .next()
            == Some(b"libcef.so")
    }
}

#[cfg(test)]
#[path = "../cef_runtime.rs"]
mod cef_runtime;

#[cfg(test)]
mod cef_runtime_tests {
    use super::cef_runtime::{distribution, place, program_folder};
    use std::{fs, path::Path};

    const LOCK_FILE: &str = "version = 4\n\n[[package]]\nname = \"cef\"\nversion = \"1.0.0+9.9.9\"\n\n[[package]]\nname = \"cef-dll-sys\"\nversion = \"1.0.0+2.3.4\"\n";

    #[test]
    fn replaces_the_cef_an_earlier_build_left_beside_the_program() {
        let folder = std::env::temp_dir().join(format!("dla-cef-{}", uuid::Uuid::new_v4()));
        let ours = folder.join("cef/2.3.4/cef_linux_x86_64");
        let target = folder.join("target/debug");
        fs::create_dir_all(ours.join("locales")).unwrap();
        fs::create_dir_all(&target).unwrap();
        fs::write(ours.join("libcef.so"), "ours").unwrap();
        fs::write(ours.join("locales/en-US.pak"), "words").unwrap();
        fs::write(target.join("libcef.so"), "spotify's").unwrap();

        let found = distribution(&folder.join("cef"), LOCK_FILE, "x86_64").unwrap();
        assert_eq!(found, ours);
        for out_dir in ["build/launcher-0a1b/out", "build/launcher/0a1b/out"] {
            assert_eq!(
                program_folder(&target.join(out_dir)),
                Some(target.as_path())
            );
        }
        assert_eq!(place(&found, &target).unwrap(), 2);
        assert_eq!(fs::read(target.join("libcef.so")).unwrap(), b"ours");
        assert_eq!(
            fs::read(target.join("locales/en-US.pak")).unwrap(),
            b"words"
        );
        assert_eq!(place(&found, &target).unwrap(), 0);

        // Another CEF of the same size is still another CEF.
        fs::write(target.join("libcef.so"), "sour").unwrap();
        assert_eq!(place(&found, &target).unwrap(), 1);
        assert_eq!(fs::read(target.join("libcef.so")).unwrap(), b"ours");
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn knows_no_distribution_before_the_download() {
        assert_eq!(
            distribution(Path::new("/nowhere"), LOCK_FILE, "x86_64"),
            None
        );
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    fn profile(data: &str, cache: &str) -> Profile {
        Profile::at(
            "org.example.launcher",
            Path::new(data),
            PathBuf::from(cache),
        )
    }

    #[test]
    fn the_key_stays_the_same_between_builds() {
        let profile = profile(
            "/data/org.example.launcher",
            "/cache/org.example.launcher/cef",
        );

        assert_eq!(profile.key, 0x53a5_2682_684e_e840);
        assert_eq!(
            profile.dbus_id(),
            "org.example.launcher.Profile53a52682684ee840"
        );
    }

    #[test]
    fn another_data_or_cache_folder_is_another_profile() {
        let owner = profile("/home/a/.local/share/x", "/home/a/.cache/x/cef");

        assert_eq!(
            owner.dbus_id(),
            profile("/home/a/.local/share/x", "/home/a/.cache/x/cef").dbus_id()
        );
        assert_ne!(
            owner.dbus_id(),
            profile("/tmp/test/share/x", "/home/a/.cache/x/cef").dbus_id()
        );
        assert_ne!(
            owner.dbus_id(),
            profile("/home/a/.local/share/x", "/tmp/test/cache/x/cef").dbus_id()
        );
        assert_ne!(
            owner.lock_path(),
            profile("/tmp/test/share/x", "/home/a/.cache/x/cef").lock_path()
        );
    }

    #[test]
    fn the_lock_sits_beside_the_chromium_profile() {
        let profile = profile("/data/x", "/cache/x/cef");

        assert_eq!(
            profile.lock_path(),
            PathBuf::from(format!("/cache/x/instance-{:016x}.lock", profile.key))
        );
    }

    #[test]
    fn the_single_instance_address_is_valid_on_d_bus() {
        let (name, path) = profile("/data/x", "/cache/x/cef").single_instance_address();

        assert!(zbus::names::WellKnownName::try_from(name.as_str()).is_ok());
        assert!(zbus::zvariant::ObjectPath::try_from(path.as_str()).is_ok());
        assert!(path.ends_with("/SingleInstance"));
    }

    #[test]
    fn the_update_runner_locks_the_profile_once_its_launcher_has_ended() {
        let cache = tempfile::tempdir().unwrap();
        let profile = Profile::at(
            "org.example.launcher",
            Path::new("/data/x"),
            cache.path().join("cef"),
        );
        let launcher = profile.open_lock().unwrap();
        assert!(try_lock(&launcher).unwrap());
        let short = std::time::Duration::from_millis(250);

        assert!(profile.lock_once_closed(short).is_none());
        drop(launcher);
        let runner = profile
            .lock_once_closed(short)
            .expect("free once the launcher ended");
        let start = profile.open_lock().unwrap();
        assert!(
            !try_lock(&start).unwrap(),
            "a start waits while the runner installs"
        );
        drop(runner);
        assert!(try_lock(&start).unwrap());
    }

    #[test]
    fn a_second_open_file_gets_the_lock_only_after_the_first_closes() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("instance.lock");
        let open = || {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(&path)
                .unwrap()
        };
        let first = open();
        let second = open();

        assert!(try_lock(&first).unwrap());
        assert!(!try_lock(&second).unwrap());
        drop(first);
        assert!(try_lock(&second).unwrap());
    }
}

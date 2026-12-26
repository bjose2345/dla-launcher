use dla_application::paths::resolve_within;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
};

use dla_application::launch::{
    LaunchClock, LaunchError, LaunchExecutionPlan, LaunchExecutionResult, LaunchExecutor,
    LaunchProcessExit, ManagedLaunchProcess,
};
#[cfg(any(target_os = "windows", target_os = "linux"))]
use dla_domain::installation::InstallationPlatform;
use dla_domain::{
    installation::{LaunchActionKind, RelativePath},
    launch::{LaunchAdapter, PictureFilter, Strength, WindowScale},
};
use sha2::{Digest, Sha256};

mod activation_layer;
#[cfg(any(target_os = "linux", test))]
mod closed_game;
mod enlarged;
mod fix_marks;
mod gamescope;
mod handed_over;
#[cfg(any(target_os = "linux", target_os = "windows"))]
mod install_registry;
mod locale;
mod looks;
mod magpie;
#[cfg(any(target_os = "windows", test))]
mod plain_drive;
mod release;
#[cfg(target_os = "linux")]
mod rtp;
mod start_corrections;
#[cfg(any(target_os = "windows", test))]
mod started_programs;
#[cfg(target_os = "windows")]
mod windows_process;
#[cfg(target_os = "linux")]
mod wine_fonts;

pub use fix_marks::DesktopFixMarks;
use gamescope::Gamescope;
pub use locale::{LocaleRemulator, VisualCppRuntime};
use looks::Look;
pub use magpie::Magpie;
pub use start_corrections::DesktopStartFiles;
pub use start_corrections::{
    BUILT_IN_START_CORRECTIONS, PUBLISHED_START_CORRECTIONS, PublishedStartCorrections,
    StartCorrectionFile, installed_program,
};

const HASH_BUFFER_BYTES: usize = 1024 * 1024;

pub struct SystemLaunchClock;

impl LaunchClock for SystemLaunchClock {
    fn now(&self) -> String {
        time::OffsetDateTime::now_utc()
            .format(&time::format_description::well_known::Rfc3339)
            .expect("RFC 3339 timestamps are always representable")
    }
}

struct DesktopManagedProcess {
    child: Child,
    /// Set for a game started through Wine, whose process may stay after
    /// its window has closed.
    #[cfg(target_os = "linux")]
    closed: Option<closed_game::ClosedGameWatch>,
}

impl ManagedLaunchProcess for DesktopManagedProcess {
    fn process_id(&self) -> u32 {
        self.child.id()
    }

    fn try_wait(&mut self) -> Result<Option<LaunchProcessExit>, LaunchError> {
        let exit = self
            .child
            .try_wait()
            .map(|status| {
                status.map(|status| LaunchProcessExit {
                    exit_code: status.code(),
                })
            })
            .map_err(|error| LaunchError::adapter(format!("could not monitor process: {error}")))?;
        #[cfg(target_os = "linux")]
        if exit.is_none()
            && let Some(closed) = &mut self.closed
            && closed.gone()
        {
            // The player closed the game; what is left of it only waits.
            log::info!(target: "dla::launch", "event=game_ended_after_its_window_closed");
            closed.end_started();
            let _ = self.child.kill();
            let _ = self.child.wait();
            return Ok(Some(LaunchProcessExit { exit_code: Some(0) }));
        }
        Ok(exit)
    }

    fn terminate(&mut self) -> Result<(), LaunchError> {
        if self
            .child
            .try_wait()
            .map_err(|error| LaunchError::adapter(format!("could not inspect process: {error}")))?
            .is_some()
        {
            return Ok(());
        }
        #[cfg(target_os = "windows")]
        let started = started_programs::StartedPrograms::of(self.child.id());
        self.child
            .kill()
            .map_err(|error| LaunchError::adapter(format!("could not stop process: {error}")))?;
        #[cfg(target_os = "windows")]
        started.end();
        Ok(())
    }

    fn wait(&mut self) -> Result<LaunchProcessExit, LaunchError> {
        self.child
            .wait()
            .map(|status| LaunchProcessExit {
                exit_code: status.code(),
            })
            .map_err(|error| LaunchError::adapter(format!("could not reap process: {error}")))
    }
}

#[derive(Clone)]
pub struct DesktopLaunchExecutor {
    wine_binary: String,
    wine32_binary: Option<String>,
    locale: Option<LocaleRemulator>,
    magpie: Option<Magpie>,
    runtime_downloads: Option<PathBuf>,
    picture_effects: Option<PathBuf>,
    #[cfg(target_os = "linux")]
    wrapped: activation_layer::KnownPrograms,
}

impl DesktopLaunchExecutor {
    pub fn new() -> Self {
        let wine_binary = configured_program("DLA_WINE_BINARY", "wine");
        Self {
            wine32_binary: (wine_binary == "wine").then(|| "wine32".to_owned()),
            wine_binary,
            locale: None,
            magpie: None,
            runtime_downloads: None,
            picture_effects: None,
            #[cfg(target_os = "linux")]
            wrapped: Default::default(),
        }
    }

    /// Keeps the runtimes it fetches for games in this folder, on Linux.
    pub fn with_runtime_downloads(mut self, folder: PathBuf) -> Self {
        self.runtime_downloads = Some(folder);
        self
    }

    /// Keeps the effect files of the Picture looks in this folder, on Linux.
    /// Without one a look is shown with its filter alone.
    pub fn with_picture_effects(mut self, folder: PathBuf) -> Self {
        self.picture_effects = Some(folder);
        self
    }

    /// Runs the works the player asked for in a Japanese locale through
    /// Locale Remulator, on Windows.
    pub fn with_locale_remulator(mut self, locale: LocaleRemulator) -> Self {
        self.locale = Some(locale);
        self
    }

    /// Shows the works the player gave a Resolution enlarged through Magpie,
    /// on Windows.
    pub fn with_magpie(mut self, magpie: Magpie) -> Self {
        self.magpie = Some(magpie);
        self
    }

    #[cfg(test)]
    fn with_wine_binary(wine_binary: impl Into<String>) -> Self {
        Self {
            wine_binary: wine_binary.into(),
            wine32_binary: None,
            locale: None,
            magpie: None,
            runtime_downloads: None,
            picture_effects: None,
            #[cfg(target_os = "linux")]
            wrapped: Default::default(),
        }
    }
}

impl DesktopLaunchExecutor {
    /// A 32-bit game goes to the 32-bit Wine loader when the system has one
    /// beside `wine` (Ubuntu's `wine32`). `wine` there is the 64-bit loader,
    /// which runs a 32-bit game through Wine's new WoW64 mode, where its
    /// OpenGL Direct3D drew a WOLF RPG Editor game at one frame a second.
    fn wine_program(&self, target: &Path) -> &str {
        match &self.wine32_binary {
            Some(wine32) if is_32_bit_windows_program(target) && program_found(wine32) => wine32,
            _ => &self.wine_binary,
        }
    }

    fn command(
        &self,
        adapter: LaunchAdapter,
        target: &Path,
        enlargement: Option<(Enlargement, &Gamescope)>,
        effects: Option<&Path>,
        session: DisplaySession,
        screenshot_name: Option<&str>,
    ) -> Command {
        let (program, arguments): (&OsStr, Vec<&OsStr>) = match adapter {
            LaunchAdapter::WindowsNative | LaunchAdapter::LinuxNative => {
                (target.as_os_str(), vec![])
            }
            LaunchAdapter::LinuxWine => (
                OsStr::new(self.wine_program(target)),
                vec![target.as_os_str()],
            ),
        };
        let mut command = match enlargement {
            // gamescope gives the game a screen of its own and draws that
            // screen enlarged on the monitor, so a game that only knows how
            // to open a 640x480 window fills a 4K screen.
            Some((enlargement, gamescope)) if adapter != LaunchAdapter::WindowsNative => {
                let bar = gamescope.hover_bar().filter(|_| enlargement.hover_bar);
                // With the hover bar the bar draws the frame rate; mangoapp
                // would take the overlay's place in gamescope. Without
                // mangoapp gamescope would start the game with no overlay
                // and an error in its log.
                let overlay = enlargement.performance_overlay
                    && bar.is_none()
                    && performance_overlay_available();
                let mut command = gamescope.command();
                if overlay && std::env::var_os("MANGOHUD_CONFIG").is_none() {
                    command.env("MANGOHUD_CONFIG", OVERLAY_CONFIG);
                }
                if let Some(bar) = bar {
                    command.env("DLA_GAMEBAR", bar);
                    if enlargement.performance_overlay {
                        command.env("DLA_GAMEBAR_FPS", "1");
                    }
                    if let Some(name) = screenshot_name {
                        command.env("DLA_GAMEBAR_NAME", name);
                    }
                }
                let look = effects
                    .filter(|_| gamescope.draws_looks())
                    .and_then(|effects| Some((enlargement.look()?, effects)));
                if let Some((look, effects)) = look {
                    command.envs(look.environment(effects));
                }
                command
                    .args(gamescope_arguments(
                        Enlargement {
                            performance_overlay: overlay,
                            hover_bar: bar.is_some(),
                            ..enlargement
                        },
                        look.map(|(look, _)| look.effect),
                    ))
                    .arg("--")
                    .args(["sh", "-c", GAME_SUPERVISOR])
                    .arg(program)
                    .args(&arguments);
                // gamescope's window is a Wayland window through SDL: libdecor
                // gives it a title bar with a close button (its cairo plugin;
                // GTK's cannot start inside gamescope) and the desktop gets
                // complete frames, where gamescope's X11 window on Xwayland
                // was sampled mid-copy and tore on every scroll (2026-11-08).
                // SDL's mode scaling stays off: with it the decorated window
                // never settled its size under fractional scaling.
                match session {
                    DisplaySession::Wayland => {
                        command
                            .env("SDL_VIDEODRIVER", "wayland")
                            .env("SDL_VIDEO_WAYLAND_SCALE_TO_DISPLAY", "0")
                            .env("SDL_VIDEO_WAYLAND_MODE_SCALING", "none");
                    }
                    DisplaySession::X11 => {
                        command.env("SDL_VIDEODRIVER", "x11");
                    }
                }
                command
            }
            _ => {
                let mut command = Command::new(program);
                command.args(&arguments);
                command
            }
        };
        if adapter == LaunchAdapter::LinuxWine {
            // Japanese games expect Japanese Windows: Wine takes the code
            // page for their file names and text from the locale, as
            // Locale Emulator or DLsite Nest set it on Windows.
            let locale = wine_locale();
            command.env("LANG", locale).env("LC_ALL", locale);
        }
        command
    }
}

/// What the player chose for a game shown through gamescope.
#[derive(Clone, Copy, Debug)]
struct Enlargement {
    scale: WindowScale,
    refresh_rate: Option<u32>,
    picture_filter: Option<PictureFilter>,
    performance_overlay: bool,
    cursor_hide_delay: Option<u32>,
    hover_bar: bool,
}

impl Enlargement {
    fn of(plan: &LaunchExecutionPlan) -> Option<Self> {
        plan.window_scale.map(|scale| Self {
            scale,
            refresh_rate: plan.refresh_rate,
            picture_filter: plan.picture_filter,
            performance_overlay: plan.performance_overlay,
            cursor_hide_delay: plan.cursor_hide_delay,
            hover_bar: plan.hover_bar,
        })
    }

    /// The look the player chose, where this resolution can show it. Whole
    /// steps keep hard pixels, so there only a look whose effect draws the
    /// enlarged picture itself applies.
    fn look(&self) -> Option<Look> {
        self.picture_filter
            .and_then(Look::of)
            .filter(|look| look.enlarges || self.scale != WindowScale::Integer)
    }
}

/// Full screen with the picture fitted to the monitor, cropped to cover it or
/// stretched over it, full screen enlarged by whole numbers so every game
/// pixel keeps one size, or a window of the chosen size with the picture
/// fitted in. The picture keeps hard pixels unless the player chose another
/// filter; whole numbers always do. gamescope's pixel-art filter is a choice
/// and not the default: at full screen on integrated graphics it drew 20
/// frames a second where hard pixels drew 60 (measured 2026-11-11). `effect`
/// is the effect file of a look, for the gamescope that can draw one. With
/// the hover bar the window has no title bar: the bar moves and closes it.
fn gamescope_arguments(enlargement: Enlargement, effect: Option<&str>) -> Vec<String> {
    let Enlargement {
        scale,
        refresh_rate,
        picture_filter,
        performance_overlay,
        cursor_hide_delay,
        hover_bar,
    } = enlargement;
    // The game paces itself by gamescope's nested display: at 120 Hz, with
    // every new frame shown at once, a 60 fps game no longer judders
    // against gamescope's own 60 Hz tick; 60 Hz stays a choice for games
    // that misbehave at the higher rate.
    let rate = refresh_rate.unwrap_or(DEFAULT_REFRESH_RATE).to_string();
    let pacing = ["--backend", "sdl", "-r", rate.as_str(), "--immediate-flips"];
    let (output, scaler): (Vec<String>, &str) = match scale {
        WindowScale::Fit => (vec!["-f".to_owned()], "fit"),
        WindowScale::Fill => (vec!["-f".to_owned()], "fill"),
        WindowScale::Stretch => (vec!["-f".to_owned()], "stretch"),
        WindowScale::Integer => (vec!["-f".to_owned()], "integer"),
        WindowScale::Window { width, height } => (
            vec![
                "-W".to_owned(),
                width.to_string(),
                "-H".to_owned(),
                height.to_string(),
            ],
            "fit",
        ),
    };
    let (filter, sharpness) = match (scale, picture_filter) {
        (WindowScale::Integer, _) => ("nearest", None),
        (_, None) => ("nearest", None),
        (_, Some(PictureFilter::EvenPixels)) => ("pixel", None),
        (_, Some(PictureFilter::Smooth)) => ("linear", None),
        (_, Some(PictureFilter::Fsr(sharpness))) => ("fsr", Some(sharpness)),
        (_, Some(PictureFilter::Nis(sharpness))) => ("nis", Some(sharpness)),
        // The filter a look is paired with is also what the player sees
        // where no effect is drawn: with the system's gamescope, or when the
        // effect file does not load. The first three draw the enlarged
        // picture themselves and step aside for an upscaler, so they never
        // get one; the lines are drawn at the game's size and enlarged
        // smoothly afterwards.
        (
            _,
            Some(
                PictureFilter::OldTv(_)
                | PictureFilter::Scanlines(_)
                | PictureFilter::RoundedPixels,
            ),
        ) => ("nearest", None),
        (_, Some(PictureFilter::ClearLines(_))) => ("linear", None),
    };
    pacing
        .map(str::to_owned)
        .into_iter()
        .chain(output)
        .chain(["-S", scaler, "-F", filter].map(str::to_owned))
        .chain(
            sharpness
                .into_iter()
                .flat_map(|sharpness| ["--sharpness", gamescope_sharpness(sharpness)])
                .map(str::to_owned),
        )
        .chain(
            effect
                .into_iter()
                .flat_map(|effect| ["--reshade-effect", effect])
                .map(str::to_owned),
        )
        .chain(performance_overlay.then(|| "--mangoapp".to_owned()))
        .chain(hover_bar.then(|| "--borderless".to_owned()))
        .chain(
            cursor_hide_delay
                .into_iter()
                .flat_map(|delay| ["--hide-cursor-delay".to_owned(), delay.to_string()]),
        )
        .collect()
}

/// gamescope counts sharpness from 0, the most, to 20, the least.
fn gamescope_sharpness(sharpness: Strength) -> &'static str {
    match sharpness {
        Strength::Strong => "0",
        Strength::Medium => "5",
        Strength::Soft => "10",
    }
}

const DEFAULT_REFRESH_RATE: u32 = 120;

/// The desktop gamescope opens its window on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DisplaySession {
    Wayland,
    X11,
}

fn display_session() -> DisplaySession {
    if std::env::var_os("WAYLAND_DISPLAY").is_some_and(|value| !value.is_empty()) {
        DisplaySession::Wayland
    } else {
        DisplaySession::X11
    }
}

/// Runs the game inside gamescope. gamescope ends only once every process of
/// its tree has gone, and Wine leaves helpers behind that outlive the game
/// (`winedevice.exe`, in a session of its own), which left gamescope and the
/// launcher's activity running after the game had closed (2026-11-08). So the
/// game runs in a systemd scope of its own, stopped as soon as the game ends;
/// without systemd it runs as it is. When gamescope's window is closed, its
/// reaper sends the supervisor SIGTERM while the game is still dying: the trap
/// keeps the shell alive until the game has gone, so the scope is still
/// stopped (a bare `trap ''` would be inherited by the game and ignored there).
/// The hover bar (ADR 0087) starts first, beside the game and outside its
/// scope; the reaper ends it with the supervisor, and it ends by itself when
/// gamescope's X server goes.
const GAME_SUPERVISOR: &str = r#"unit="dla-game-$$"
if [ -n "${DLA_GAMEBAR:-}" ]; then
  "$DLA_GAMEBAR" &
fi
unset DLA_GAMEBAR DLA_GAMEBAR_FPS DLA_GAMEBAR_NAME
if systemd-run --user --scope --quiet --collect --unit "dla-probe-$$" true 2>/dev/null; then
  trap 'true' TERM INT HUP
  systemd-run --user --scope --quiet --collect --unit "$unit" -p TimeoutStopSec=5s -- "$0" "$@"
  status=$?
  systemctl --user stop "$unit.scope" 2>/dev/null
else
  "$0" "$@"
  status=$?
fi
exit $status
"#;

fn configured_program(variable: &str, default: &str) -> String {
    std::env::var(variable)
        .ok()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| default.to_owned())
}

/// The overlay goes top right, where MangoHud alone would put it top left.
/// `read_cfg` keeps the player's own MangoHud file in force for the rest.
const OVERLAY_CONFIG: &str = "read_cfg,position=top-right";

/// Whether gamescope can draw the performance overlay: Linux with MangoHud's
/// `mangoapp`, which gamescope starts itself. Where the hover bar shows, the
/// bar draws the frame rate instead.
pub fn performance_overlay_available() -> bool {
    cfg!(target_os = "linux") && program_found("mangoapp")
}

/// Whether games can show the hover bar (ADR 0087): only through the
/// gamescope the packages bring, with the bar beside it.
pub fn hover_bar_available() -> bool {
    cfg!(target_os = "linux") && gamescope::chosen().is_some_and(|g| g.hover_bar().is_some())
}

/// The program that shows a game's window enlarged.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enlarger {
    Gamescope,
    Magpie,
}

impl Enlarger {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Gamescope => "gamescope",
            Self::Magpie => "magpie",
        }
    }
}

/// What can enlarge a game's window on this computer: gamescope on Linux
/// where the bundled build or the system's starts, Magpie on Windows, which
/// the launcher fetches itself.
pub fn enlarger() -> Option<Enlarger> {
    if cfg!(target_os = "windows") {
        Some(Enlarger::Magpie)
    } else if cfg!(target_os = "linux") && gamescope::chosen().is_some() {
        Some(Enlarger::Gamescope)
    } else {
        None
    }
}

/// Whether the Picture looks drawn through effect files can be shown on this
/// computer: only by the gamescope the packages bring. A look chosen
/// elsewhere is shown with its filter alone.
pub fn picture_looks_available() -> bool {
    cfg!(target_os = "linux") && gamescope::chosen().is_some_and(Gamescope::draws_looks)
}

fn program_found(program: &str) -> bool {
    let path = Path::new(program);
    if path.components().count() > 1 {
        return path.is_file();
    }
    std::env::var_os("PATH").is_some_and(|paths| {
        std::env::split_paths(&paths).any(|directory| directory.join(program).is_file())
    })
}

fn is_32_bit_windows_program(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};

    const I386: u16 = 0x014c;
    let read = || -> std::io::Result<bool> {
        let mut file = std::fs::File::open(path)?;
        let mut dos = [0u8; 0x40];
        file.read_exact(&mut dos)?;
        if &dos[..2] != b"MZ" {
            return Ok(false);
        }
        let pe = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]);
        file.seek(SeekFrom::Start(u64::from(pe)))?;
        let mut header = [0u8; 6];
        file.read_exact(&mut header)?;
        Ok(&header[..4] == b"PE\0\0" && u16::from_le_bytes([header[4], header[5]]) == I386)
    };
    read().unwrap_or(false)
}

fn enlargement_unavailable() -> LaunchError {
    LaunchError::adapter(
        "this game's window cannot be enlarged on this computer: gamescope was not found or \
         did not start (it needs a graphics driver with Vulkan)",
    )
}

fn wine_missing(wine_binary: &str) -> LaunchError {
    LaunchError::adapter(format!(
        "Wine is required to launch this Windows game, but '{wine_binary}' was not found"
    ))
}

const JAPANESE_LOCALE: &str = "ja_JP.UTF-8";
const FALLBACK_LOCALE: &str = "C.UTF-8";

/// The locale Wine runs a game in: Japanese when the system has it generated.
/// A locale the system lacks makes Wine fall back to "C", where it cannot
/// open paths with non-ASCII names at all, so C.UTF-8 keeps the game
/// startable then, with Windows' code page instead of Japan's.
fn wine_locale() -> &'static str {
    static LOCALE: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();
    LOCALE.get_or_init(|| {
        if locale_available(JAPANESE_LOCALE) {
            JAPANESE_LOCALE
        } else {
            FALLBACK_LOCALE
        }
    })
}

#[cfg(unix)]
fn locale_available(name: &str) -> bool {
    let Ok(name) = std::ffi::CString::new(name) else {
        return false;
    };
    // SAFETY: newlocale reads the C string and returns a handle, or null when
    // the locale is not installed; the handle is freed right away.
    unsafe {
        let locale = libc::newlocale(libc::LC_ALL_MASK, name.as_ptr(), std::ptr::null_mut());
        if locale.is_null() {
            return false;
        }
        libc::freelocale(locale);
    }
    true
}

#[cfg(not(unix))]
fn locale_available(_name: &str) -> bool {
    true
}

/// The folder the loader keeps its Windows in: `WINEPREFIX`, or the one
/// Ubuntu's `wine32` wrapper picks, or Wine's own.
#[cfg(target_os = "linux")]
fn wine_prefix(wine: &str) -> Option<PathBuf> {
    if let Some(prefix) = std::env::var_os("WINEPREFIX").filter(|prefix| !prefix.is_empty()) {
        return Some(PathBuf::from(prefix));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let loader = Path::new(wine).file_name()?.to_str()?;
    Some(home.join(if loader == "wine32" {
        ".wine32"
    } else {
        ".wine"
    }))
}

impl Default for DesktopLaunchExecutor {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(target_os = "linux")]
impl DesktopLaunchExecutor {
    /// The program of a Windows game the plan starts through Wine, and the
    /// loader it starts with.
    fn wine_game(&self, plan: &LaunchExecutionPlan) -> Option<(PathBuf, &str)> {
        let target = wine_target(plan)?;
        let wine = self.wine_program(&target);
        Some((target, wine))
    }
}

/// The program of a Windows game the plan starts through Wine.
#[cfg(target_os = "linux")]
fn wine_target(plan: &LaunchExecutionPlan) -> Option<PathBuf> {
    if plan.action != LaunchActionKind::LaunchExecutable
        || select_adapter(plan).ok()? != LaunchAdapter::LinuxWine
    {
        return None;
    }
    resolve_launch_target(&plan.root_path, &plan.relative_target, None).ok()
}

impl LaunchExecutor for DesktopLaunchExecutor {
    #[cfg(target_os = "linux")]
    fn missing_runtime(
        &self,
        plan: &LaunchExecutionPlan,
    ) -> Result<Option<dla_domain::launch::MissingRuntime>, LaunchError> {
        Ok(self
            .wine_game(plan)
            .and_then(|(target, wine)| rtp::missing(&target, wine))
            .map(rtp::Rtp::missing))
    }

    #[cfg(target_os = "linux")]
    fn install_runtime(
        &self,
        plan: &LaunchExecutionPlan,
        runtime: dla_domain::launch::GameRuntime,
    ) -> Result<(), LaunchError> {
        let (_, wine) = self
            .wine_game(plan)
            .ok_or_else(|| LaunchError::adapter("the work does not start through Wine"))?;
        let downloads = self
            .runtime_downloads
            .as_ref()
            .ok_or_else(|| LaunchError::adapter("the launcher has no folder for runtimes"))?;
        rtp::install(rtp::of(runtime), wine, downloads)
    }

    #[cfg(target_os = "linux")]
    fn windows_only(&self, plan: &LaunchExecutionPlan) -> bool {
        wine_target(plan).is_some_and(|target| self.wrapped.wraps(&target))
    }

    fn game_still_running(&self, plan: &LaunchExecutionPlan) -> bool {
        handed_over::game_runs_on(Path::new(&plan.root_path))
    }

    fn execute(&self, plan: &LaunchExecutionPlan) -> Result<LaunchExecutionResult, LaunchError> {
        if plan.action != LaunchActionKind::LaunchExecutable {
            return Err(LaunchError::adapter(
                "the desktop executor accepts executable actions only",
            ));
        }
        let target = resolve_launch_target(
            &plan.root_path,
            &plan.relative_target,
            plan.expected_sha256.as_deref(),
        )?;
        let adapter = select_adapter(plan)?;
        #[cfg(target_os = "windows")]
        let (target, drive) = plain_drive::PlainDrive::for_game(target);
        let working_directory = target
            .parent()
            .ok_or_else(|| LaunchError::adapter("the executable has no valid working directory"))?;
        #[cfg(target_os = "windows")]
        if adapter == LaunchAdapter::WindowsNative {
            install_registry::ensure_on_windows(&target);
        }
        #[cfg(target_os = "linux")]
        if adapter == LaunchAdapter::LinuxWine {
            let wine = self.wine_program(&target);
            let prefix = wine_prefix(wine);
            install_registry::ensure_in_wine(&target, wine, prefix.as_deref());
            wine_fonts::ensure_in_wine(wine, prefix.as_deref());
        }
        #[cfg(target_os = "windows")]
        if plan.japanese_locale
            && adapter == LaunchAdapter::WindowsNative
            && let Some(locale) = &self.locale
        {
            let process = start_in_japanese(locale, &target, working_directory)?;
            return Ok(LaunchExecutionResult {
                adapter,
                process: plain_drive::on_drive(self.enlarged_through_magpie(plan, process), drive),
            });
        }
        let enlarged = plan.window_scale.is_some() && adapter != LaunchAdapter::WindowsNative;
        let wine = self.wine_program(&target);
        if enlarged && adapter == LaunchAdapter::LinuxWine && !program_found(wine) {
            return Err(wine_missing(wine));
        }
        let gamescope = if enlarged {
            Some(gamescope::chosen().ok_or_else(enlargement_unavailable)?)
        } else {
            None
        };
        let start = {
            let executor = self.clone();
            let target = target.clone();
            let working_directory = working_directory.to_path_buf();
            let enlargement = Enlargement::of(plan).zip(gamescope);
            let effects = enlargement
                .and_then(|(enlargement, gamescope)| self.written_effects(enlargement, gamescope));
            let session = display_session();
            let screenshot_name = plan.screenshot_name.clone();
            move |watched: bool| {
                let mut command = executor.command(
                    adapter,
                    &target,
                    enlargement,
                    effects.as_deref(),
                    session,
                    screenshot_name.as_deref(),
                );
                command.current_dir(&working_directory);
                if watched {
                    command.stderr(Stdio::piped());
                }
                command.spawn()
            }
        };
        let process: std::io::Result<Box<dyn ManagedLaunchProcess>> = if enlarged {
            enlarged::EnlargedProcess::start(Box::new(move || start(true)))
                .map(|process| Box::new(process) as Box<dyn ManagedLaunchProcess>)
        } else {
            start(false).map(|child| {
                Box::new(DesktopManagedProcess {
                    #[cfg(target_os = "linux")]
                    closed: (adapter == LaunchAdapter::LinuxWine)
                        .then(|| closed_game::ClosedGameWatch::new(child.id())),
                    child,
                }) as Box<dyn ManagedLaunchProcess>
            })
        };
        let process = process.map_err(|error| {
            if error.kind() != std::io::ErrorKind::NotFound {
                LaunchError::adapter(format!("could not start {}: {error}", target.display()))
            } else if enlarged {
                enlargement_unavailable()
            } else if adapter == LaunchAdapter::LinuxWine {
                wine_missing(wine)
            } else {
                LaunchError::adapter(format!("could not start {}: {error}", target.display()))
            }
        })?;
        #[cfg(target_os = "windows")]
        let process = plain_drive::on_drive(self.enlarged_through_magpie(plan, process), drive);
        Ok(LaunchExecutionResult { adapter, process })
    }
}

impl DesktopLaunchExecutor {
    /// The folder gamescope reads the chosen look's effect from, with the
    /// files in place. None where there is no look to draw; a folder that
    /// cannot be written costs the look, never the start of the game.
    #[cfg(target_os = "linux")]
    fn written_effects(&self, enlargement: Enlargement, gamescope: &Gamescope) -> Option<PathBuf> {
        let folder = self.picture_effects.as_ref()?;
        if !gamescope.draws_looks() || enlargement.look().is_none() {
            return None;
        }
        match looks::write(folder) {
            Ok(()) => Some(folder.clone()),
            Err(error) => {
                log::warn!(
                    target: "dla::launch",
                    "event=picture_effects_not_written folder={} error={error}",
                    folder.display()
                );
                None
            }
        }
    }

    #[cfg(not(target_os = "linux"))]
    fn written_effects(&self, _: Enlargement, _: &Gamescope) -> Option<PathBuf> {
        None
    }
}

#[cfg(target_os = "windows")]
impl DesktopLaunchExecutor {
    /// Magpie works on a window that is already there, so the game starts as
    /// it always does and is followed until its window opens.
    fn enlarged_through_magpie(
        &self,
        plan: &LaunchExecutionPlan,
        game: Box<dyn ManagedLaunchProcess>,
    ) -> Box<dyn ManagedLaunchProcess> {
        match (&self.magpie, plan.window_scale) {
            (Some(magpie), Some(scale)) => Box::new(magpie::windows::EnlargedGame::follow(
                game,
                magpie.clone(),
                magpie::settings::Shown {
                    scale,
                    picture_filter: plan.picture_filter,
                    cursor_hide_delay: plan.cursor_hide_delay,
                },
            )),
            _ => game,
        }
    }
}

/// Starts the game through LRProc, which ends once the game runs, and
/// follows the game itself.
#[cfg(target_os = "windows")]
fn start_in_japanese(
    locale: &LocaleRemulator,
    target: &Path,
    folder: &Path,
) -> Result<Box<dyn ManagedLaunchProcess>, LaunchError> {
    use std::time::{Duration, Instant};

    const LRPROC_LIMIT: Duration = Duration::from_secs(30);

    let missing = LocaleRemulator::missing_runtimes();
    if !missing.is_empty() {
        let names = missing
            .iter()
            .map(|runtime| runtime.as_str())
            .collect::<Vec<_>>()
            .join(" and ");
        return Err(LaunchError::adapter(format!(
            "Locale Remulator needs Microsoft's Visual C++ Redistributable ({names}), \
             which is not installed"
        )));
    }
    locale.install()?;
    let mut lrproc = locale.command(target, folder).spawn().map_err(|error| {
        LaunchError::adapter(format!("could not start Locale Remulator: {error}"))
    })?;
    let started = Instant::now();
    loop {
        match lrproc.try_wait() {
            Ok(Some(status)) if status.success() => break,
            // LRProc ends with 0 once it has started the game; a .NET
            // failure in it ends with 0xE0434352.
            Ok(Some(status)) => {
                return Err(LaunchError::adapter(format!(
                    "Locale Remulator failed before starting the game (exit code {:#010X})",
                    status.code().unwrap_or_default() as u32
                )));
            }
            Ok(None) if started.elapsed() < LRPROC_LIMIT => {
                std::thread::sleep(Duration::from_millis(50));
            }
            Ok(None) => {
                let _ = lrproc.kill();
                return Err(LaunchError::adapter(
                    "Locale Remulator did not start the game",
                ));
            }
            Err(error) => {
                return Err(LaunchError::adapter(format!(
                    "could not follow Locale Remulator: {error}"
                )));
            }
        }
    }
    Ok(Box::new(windows_process::GameProcess::started_by(
        lrproc.id(),
        target,
    )?))
}

fn resolve_launch_target(
    root_path: &str,
    relative_target: &RelativePath,
    expected_sha256: Option<&str>,
) -> Result<PathBuf, LaunchError> {
    let unresolved_root = Path::new(root_path);
    let root_metadata = fs::symlink_metadata(unresolved_root).map_err(|error| {
        LaunchError::adapter(format!("installation root is unavailable: {error}"))
    })?;
    if !root_metadata.is_dir() || root_metadata.file_type().is_symlink() {
        return Err(LaunchError::adapter(
            "installation root must be a regular directory",
        ));
    }
    let canonical_root = unresolved_root
        .canonicalize()
        .map_err(|error| LaunchError::adapter(format!("installation root is invalid: {error}")))?;
    let unresolved_target = relative_target
        .as_str()
        .split('/')
        .fold(canonical_root.clone(), |path, segment| path.join(segment));
    reject_symlink_path(&canonical_root, relative_target)?;
    let target_metadata = fs::metadata(&unresolved_target)
        .map_err(|error| LaunchError::adapter(format!("launch target is unavailable: {error}")))?;
    if !target_metadata.is_file() {
        return Err(LaunchError::adapter("launch target is not a regular file"));
    }
    let canonical_target = resolve_within(&canonical_root, Path::new(relative_target.as_str()))
        .map_err(|error| LaunchError::adapter(format!("launch target is invalid: {error}")))?;
    if let Some(expected) = expected_sha256 {
        let actual = sha256_file(&canonical_target)?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(LaunchError::adapter(
                "launch target hash no longer matches the verified package",
            ));
        }
    }
    Ok(canonical_target)
}

fn reject_symlink_path(root: &Path, relative_target: &RelativePath) -> Result<(), LaunchError> {
    let mut current = root.to_path_buf();
    for segment in relative_target.as_str().split('/') {
        current.push(segment);
        let metadata = fs::symlink_metadata(&current).map_err(|error| {
            LaunchError::adapter(format!("launch target path is unavailable: {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(LaunchError::adapter(
                "launch target path must not contain symbolic links",
            ));
        }
    }
    Ok(())
}

fn select_adapter(plan: &LaunchExecutionPlan) -> Result<LaunchAdapter, LaunchError> {
    #[cfg(target_os = "windows")]
    {
        if plan
            .supported_platforms
            .contains(&InstallationPlatform::Windows)
        {
            return Ok(LaunchAdapter::WindowsNative);
        }
        Err(LaunchError::adapter(
            "the selected executable does not support Windows",
        ))
    }

    #[cfg(target_os = "linux")]
    {
        let windows_executable = plan
            .relative_target
            .as_str()
            .to_ascii_lowercase()
            .ends_with(".exe")
            && plan
                .supported_platforms
                .contains(&InstallationPlatform::Windows);
        if windows_executable {
            return Ok(LaunchAdapter::LinuxWine);
        }
        if plan
            .supported_platforms
            .contains(&InstallationPlatform::Linux)
        {
            return Ok(LaunchAdapter::LinuxNative);
        }
        Err(LaunchError::adapter(
            "the selected executable is not supported on Linux",
        ))
    }

    #[cfg(not(any(target_os = "windows", target_os = "linux")))]
    {
        let _ = plan;
        Err(LaunchError::adapter(
            "desktop executable launch is not supported on this platform",
        ))
    }
}

fn sha256_file(path: &Path) -> Result<String, LaunchError> {
    let mut file = File::open(path).map_err(|error| {
        LaunchError::adapter(format!("could not verify launch target: {error}"))
    })?;
    let mut digest = Sha256::new();
    let mut buffer = [0_u8; HASH_BUFFER_BYTES];
    loop {
        let count = file.read(&mut buffer).map_err(|error| {
            LaunchError::adapter(format!("could not verify launch target: {error}"))
        })?;
        if count == 0 {
            break;
        }
        digest.update(&buffer[..count]);
    }
    Ok(hex::encode(digest.finalize()))
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    #[cfg(target_os = "linux")]
    use dla_domain::installation::{InstallationId, InstallationPlatform, LaunchActionKind};
    use tempfile::tempdir;

    use super::*;

    #[cfg(target_os = "linux")]
    fn plan(root: &Path, target: &str) -> LaunchExecutionPlan {
        LaunchExecutionPlan {
            installation_id: InstallationId("installation-1".to_owned()),
            root_path: root.to_string_lossy().into_owned(),
            action: LaunchActionKind::LaunchExecutable,
            relative_target: RelativePath::parse(target).expect("relative target"),
            supported_platforms: vec![InstallationPlatform::Windows],
            expected_sha256: None,
            japanese_locale: false,
            window_scale: None,
            refresh_rate: None,
            picture_filter: None,
            performance_overlay: false,
            cursor_hide_delay: None,
            hover_bar: true,
            screenshot_name: None,
        }
    }

    #[test]
    fn resolves_a_regular_target_below_the_approved_root() {
        let directory = tempdir().expect("temporary directory");
        fs::create_dir(directory.path().join("game")).expect("game directory");
        fs::write(directory.path().join("game/Game.exe"), b"fixture").expect("fixture target");
        let target = RelativePath::parse("game/Game.exe").expect("target");

        let resolved = resolve_launch_target(
            directory.path().to_str().expect("root"),
            &target,
            Some("1e4ed5d2ea330d1a1ee2d2d2d2d6f11698b1629756d7a22cc2f2aa96c3a29c4c"),
        );

        assert!(matches!(resolved, Err(LaunchError::Adapter(_))));
        let resolved = resolve_launch_target(
            directory.path().to_str().expect("root"),
            &target,
            Some(&sha256_file(&directory.path().join("game/Game.exe")).expect("hash")),
        )
        .expect("resolved target");
        assert_eq!(
            resolved,
            directory
                .path()
                .join("game")
                .join("Game.exe")
                .canonicalize()
                .expect("canonical target")
        );
    }

    #[cfg(unix)]
    #[test]
    fn rejects_a_symlink_even_when_it_points_back_inside_the_root() {
        let directory = tempdir().expect("temporary directory");
        fs::write(directory.path().join("Game.exe"), b"fixture").expect("fixture target");
        symlink("Game.exe", directory.path().join("Alias.exe")).expect("symlink");

        let error = resolve_launch_target(
            directory.path().to_str().expect("root"),
            &RelativePath::parse("Alias.exe").expect("target"),
            None,
        )
        .expect_err("symlink must fail");

        assert!(error.to_string().contains("symbolic links"));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn routes_windows_executables_through_wine_on_linux() {
        let directory = tempdir().expect("temporary directory");
        let execution = plan(directory.path(), "Game.exe");
        assert_eq!(
            select_adapter(&execution).expect("adapter"),
            LaunchAdapter::LinuxWine
        );
        assert_eq!(
            DesktopLaunchExecutor::with_wine_binary("wine64").wine_binary,
            "wine64"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_game_wrapped_in_the_activation_layer_runs_only_on_windows() {
        let directory = tempdir().expect("temporary directory");
        fs::write(
            directory.path().join("Game.exe"),
            activation_layer::tests::wrapped_program(),
        )
        .expect("wrapped program");
        fs::write(directory.path().join("Plain.exe"), b"MZ").expect("plain program");
        let executor = DesktopLaunchExecutor::with_wine_binary("wine");

        assert!(executor.windows_only(&plan(directory.path(), "Game.exe")));
        assert!(!executor.windows_only(&plan(directory.path(), "Plain.exe")));
        assert!(!executor.windows_only(&plan(directory.path(), "Missing.exe")));
        let mut native = plan(directory.path(), "Game.exe");
        native.supported_platforms = vec![InstallationPlatform::Linux];
        assert!(!executor.windows_only(&native));
        let mut audio = plan(directory.path(), "Game.exe");
        audio.action = LaunchActionKind::PlayAudio;
        assert!(!executor.windows_only(&audio));

        // An update puts another program in the same place.
        fs::write(directory.path().join("Game.exe"), b"MZ, not wrapped").expect("new program");
        assert!(!executor.windows_only(&plan(directory.path(), "Game.exe")));
        fs::remove_file(directory.path().join("Game.exe")).expect("no program");
        assert!(!executor.windows_only(&plan(directory.path(), "Game.exe")));
    }

    fn windows_program(machine: u16) -> tempfile::NamedTempFile {
        use std::io::Write;

        let mut bytes = vec![0u8; 0x80];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x40u32.to_le_bytes());
        bytes[0x40..0x44].copy_from_slice(b"PE\0\0");
        bytes[0x44..0x46].copy_from_slice(&machine.to_le_bytes());
        let mut file = tempfile::NamedTempFile::new().unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn sends_32_bit_games_to_the_32_bit_wine_loader_when_there_is_one() {
        let loader = tempfile::NamedTempFile::new().unwrap();
        let wine32 = loader.path().to_str().unwrap().to_owned();
        let mut executor = DesktopLaunchExecutor::with_wine_binary("wine");
        executor.wine32_binary = Some(wine32.clone());
        let game32 = windows_program(0x014c);
        let game64 = windows_program(0x8664);

        assert_eq!(executor.wine_program(game32.path()), wine32);
        assert_eq!(executor.wine_program(game64.path()), "wine");
        assert_eq!(
            executor.wine_program(Path::new("/games/Missing.exe")),
            "wine"
        );

        executor.wine32_binary = Some("/missing/wine32".to_owned());
        assert_eq!(executor.wine_program(game32.path()), "wine");
        executor.wine32_binary = None;
        assert_eq!(executor.wine_program(game32.path()), "wine");
    }

    #[test]
    fn runs_wine_games_in_japanese_and_leaves_other_games_alone() {
        let executor = DesktopLaunchExecutor::with_wine_binary("wine");
        let wine = executor.command(
            LaunchAdapter::LinuxWine,
            Path::new("/games/Game.exe"),
            None,
            None,
            DisplaySession::Wayland,
            None,
        );
        let settings = wine.get_envs().collect::<Vec<_>>();
        let locale = wine_locale();
        assert!([JAPANESE_LOCALE, FALLBACK_LOCALE].contains(&locale));
        for name in ["LANG", "LC_ALL"] {
            assert!(
                settings.contains(&(
                    std::ffi::OsStr::new(name),
                    Some(std::ffi::OsStr::new(locale))
                )),
                "{name}"
            );
        }
        let native = executor.command(
            LaunchAdapter::LinuxNative,
            Path::new("/games/game"),
            None,
            None,
            DisplaySession::Wayland,
            None,
        );
        assert_eq!(native.get_envs().count(), 0);
        assert_eq!(native.get_program(), "/games/game");
        assert_eq!(native.get_args().count(), 0);
    }

    #[test]
    fn enlarges_the_window_through_gamescope_when_asked() {
        let executor = DesktopLaunchExecutor::with_wine_binary("wine");
        let fit = executor.command(
            LaunchAdapter::LinuxWine,
            Path::new("/games/Game.exe"),
            Some((shown(WindowScale::Fit), &Gamescope::system())),
            None,
            DisplaySession::Wayland,
            None,
        );
        assert_eq!(fit.get_program(), "gamescope");
        assert!(fit.get_envs().all(|(name, _)| name != "GAMESCOPE_REAPER"));
        assert_eq!(
            fit.get_args().collect::<Vec<_>>(),
            [
                "--backend",
                "sdl",
                "-r",
                "120",
                "--immediate-flips",
                "-f",
                "-S",
                "fit",
                "-F",
                "nearest",
                "--",
                "sh",
                "-c",
                GAME_SUPERVISOR,
                "wine",
                "/games/Game.exe"
            ]
        );
        let settings = fit.get_envs().collect::<Vec<_>>();
        for (name, value) in [
            ("LANG", wine_locale()),
            ("SDL_VIDEODRIVER", "wayland"),
            ("SDL_VIDEO_WAYLAND_MODE_SCALING", "none"),
        ] {
            assert!(
                settings.contains(&(OsStr::new(name), Some(OsStr::new(value)))),
                "{name}"
            );
        }

        let integer = executor.command(
            LaunchAdapter::LinuxNative,
            Path::new("/games/game"),
            Some((
                Enlargement {
                    refresh_rate: Some(60),
                    ..shown(WindowScale::Integer)
                },
                &Gamescope::system(),
            )),
            None,
            DisplaySession::X11,
            None,
        );
        assert_eq!(
            integer.get_args().collect::<Vec<_>>(),
            [
                "--backend",
                "sdl",
                "-r",
                "60",
                "--immediate-flips",
                "-f",
                "-S",
                "integer",
                "-F",
                "nearest",
                "--",
                "sh",
                "-c",
                GAME_SUPERVISOR,
                "/games/game"
            ]
        );
        assert!(integer.get_envs().any(|(name, value)| {
            name == "SDL_VIDEODRIVER" && value == Some(OsStr::new("x11"))
        }));

        let sized = executor.command(
            LaunchAdapter::LinuxWine,
            Path::new("/games/Game.exe"),
            Some((
                shown(WindowScale::Window {
                    width: 1920,
                    height: 1440,
                }),
                &Gamescope::system(),
            )),
            None,
            DisplaySession::Wayland,
            None,
        );
        assert_eq!(
            sized.get_args().take(9).collect::<Vec<_>>(),
            [
                "--backend",
                "sdl",
                "-r",
                "120",
                "--immediate-flips",
                "-W",
                "1920",
                "-H",
                "1440"
            ]
        );

        let windows = executor.command(
            LaunchAdapter::WindowsNative,
            Path::new("C:/games/Game.exe"),
            Some((shown(WindowScale::Fit), &Gamescope::system())),
            None,
            DisplaySession::Wayland,
            None,
        );
        assert_eq!(windows.get_program(), "C:/games/Game.exe");
    }

    #[test]
    fn starts_the_bundled_gamescope_with_its_own_helper() {
        let executor = DesktopLaunchExecutor::with_wine_binary("wine");
        let bundled = Gamescope {
            program: "/usr/bin/dla-gamescope".into(),
            reaper: Some("/usr/bin/dla-gamescopereaper".into()),
            bar: None,
        };
        let command = executor.command(
            LaunchAdapter::LinuxWine,
            Path::new("/games/Game.exe"),
            Some((shown(WindowScale::Fit), &bundled)),
            None,
            DisplaySession::Wayland,
            None,
        );
        assert_eq!(command.get_program(), "/usr/bin/dla-gamescope");
        assert!(command.get_envs().any(|(name, value)| {
            name == "GAMESCOPE_REAPER" && value == Some(OsStr::new("/usr/bin/dla-gamescopereaper"))
        }));
    }

    #[test]
    fn draws_the_enlarged_picture_the_way_the_player_chose() {
        let arguments = |scale, picture_filter| {
            gamescope_arguments(
                Enlargement {
                    picture_filter,
                    ..shown(scale)
                },
                None,
            )
            .into_iter()
            .skip(5)
            .collect::<Vec<_>>()
        };
        assert_eq!(
            arguments(WindowScale::Fill, None),
            ["-f", "-S", "fill", "-F", "nearest"]
        );
        assert_eq!(
            arguments(WindowScale::Fit, Some(PictureFilter::EvenPixels)),
            ["-f", "-S", "fit", "-F", "pixel"]
        );
        assert_eq!(
            arguments(WindowScale::Stretch, Some(PictureFilter::Smooth)),
            ["-f", "-S", "stretch", "-F", "linear"]
        );
        assert_eq!(
            arguments(WindowScale::Fit, Some(PictureFilter::Fsr(Strength::Strong))),
            ["-f", "-S", "fit", "-F", "fsr", "--sharpness", "0"]
        );
        assert_eq!(
            arguments(
                WindowScale::Window {
                    width: 1280,
                    height: 960
                },
                Some(PictureFilter::Nis(Strength::Soft))
            ),
            [
                "-W",
                "1280",
                "-H",
                "960",
                "-S",
                "fit",
                "-F",
                "nis",
                "--sharpness",
                "10"
            ]
        );
        // Whole steps keep hard pixels whatever was chosen.
        assert_eq!(
            arguments(
                WindowScale::Integer,
                Some(PictureFilter::Fsr(Strength::Medium))
            ),
            ["-f", "-S", "integer", "-F", "nearest"]
        );
    }

    const BUNDLED: &str = "/usr/bin/dla-gamescope";
    const EFFECTS: &str = "/data/tools/gamescope";

    fn bundled_gamescope() -> Gamescope {
        Gamescope {
            program: BUNDLED.into(),
            reaper: Some("/usr/bin/dla-gamescopereaper".into()),
            bar: None,
        }
    }

    const BAR: &str = "/usr/bin/dla-gamebar";

    fn bundled_with_bar() -> Gamescope {
        Gamescope {
            bar: Some(BAR.into()),
            ..bundled_gamescope()
        }
    }

    #[test]
    fn starts_the_hover_bar_in_place_of_the_title_bar_and_mangoapp() {
        let executor = DesktopLaunchExecutor::with_wine_binary("wine");
        let chosen = Enlargement {
            performance_overlay: true,
            hover_bar: true,
            ..shown(WindowScale::Window {
                width: 1280,
                height: 960,
            })
        };
        let start = |enlargement, gamescope: &Gamescope| {
            executor.command(
                LaunchAdapter::LinuxNative,
                Path::new("/games/game"),
                Some((enlargement, gamescope)),
                None,
                DisplaySession::Wayland,
                Some("RJ01234567"),
            )
        };

        let with_bar = start(chosen, &bundled_with_bar());
        let arguments = with_bar.get_args().collect::<Vec<_>>();
        assert!(arguments.contains(&OsStr::new("--borderless")));
        assert!(!arguments.contains(&OsStr::new("--mangoapp")));
        let variable = |name: &str| {
            with_bar
                .get_envs()
                .find(|(key, _)| *key == OsStr::new(name))
                .and_then(|(_, value)| value)
        };
        assert_eq!(variable("DLA_GAMEBAR"), Some(OsStr::new(BAR)));
        assert_eq!(variable("DLA_GAMEBAR_FPS"), Some(OsStr::new("1")));
        assert_eq!(variable("DLA_GAMEBAR_NAME"), Some(OsStr::new("RJ01234567")));
        assert_eq!(variable("MANGOHUD_CONFIG"), None);

        let quiet = start(
            Enlargement {
                performance_overlay: false,
                ..chosen
            },
            &bundled_with_bar(),
        );
        assert!(quiet.get_envs().all(|(key, _)| key != "DLA_GAMEBAR_FPS"));

        let system_with_a_bar = Gamescope {
            bar: Some(BAR.into()),
            ..Gamescope::system()
        };
        for (enlargement, gamescope) in [
            (
                Enlargement {
                    hover_bar: false,
                    ..chosen
                },
                bundled_with_bar(),
            ),
            (chosen, bundled_gamescope()),
            (chosen, system_with_a_bar),
        ] {
            let command = start(enlargement, &gamescope);
            assert!(
                command
                    .get_args()
                    .all(|argument| argument != "--borderless")
            );
            assert!(
                command
                    .get_envs()
                    .all(|(key, _)| !key.to_string_lossy().starts_with("DLA_GAMEBAR"))
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn the_supervisor_starts_the_bar_and_keeps_its_settings_from_the_game() {
        use std::time::{Duration, Instant};

        let folder = tempdir().expect("folder");
        let bar = folder.path().join("bar");
        let bar_ran = folder.path().join("bar-ran");
        let game_saw = folder.path().join("game-saw");
        // Written by a shell, so no test's forked child holds it open for
        // writing when it starts.
        let written = Command::new("sh")
            .args(["-c", r#"printf '#!/bin/sh\necho "$DLA_GAMEBAR_NAME" > "%s"\n' "$1" > "$0" && chmod +x "$0""#])
            .arg(&bar)
            .arg(&bar_ran)
            .status()
            .expect("sh");
        assert!(written.success());

        let status = Command::new("sh")
            .args(["-c", GAME_SUPERVISOR, "/bin/sh", "-c", r#"env > "$0""#])
            .arg(&game_saw)
            .env("DLA_GAMEBAR", &bar)
            .env("DLA_GAMEBAR_FPS", "1")
            .env("DLA_GAMEBAR_NAME", "My game")
            .status()
            .expect("supervisor");
        assert!(status.success());
        let seen = fs::read_to_string(&game_saw).expect("the game ran");
        assert!(!seen.contains("DLA_GAMEBAR"), "{seen}");
        // The bar runs beside the game: its shell makes the file before it
        // writes the name.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut bar_wrote = fs::read_to_string(&bar_ran).ok();
        while bar_wrote.as_deref() != Some("My game\n") && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
            bar_wrote = fs::read_to_string(&bar_ran).ok();
        }
        assert_eq!(bar_wrote.as_deref(), Some("My game\n"));
    }

    /// The picture part of gamescope's arguments and the variables of the
    /// looks, for a game started through `gamescope` with or without the
    /// folder of effect files.
    fn drawn(
        gamescope: &Gamescope,
        effects: Option<&str>,
        scale: WindowScale,
        picture_filter: PictureFilter,
    ) -> (Vec<String>, Vec<(String, String)>) {
        let command = DesktopLaunchExecutor::with_wine_binary("wine").command(
            LaunchAdapter::LinuxNative,
            Path::new("/games/game"),
            Some((
                Enlargement {
                    picture_filter: Some(picture_filter),
                    ..shown(scale)
                },
                gamescope,
            )),
            effects.map(Path::new),
            DisplaySession::Wayland,
            None,
        );
        let text = |value: &OsStr| value.to_string_lossy().into_owned();
        let arguments = command
            .get_args()
            .map(text)
            .skip_while(|argument| argument != "-F")
            .take_while(|argument| argument != "--")
            .collect();
        let variables = command
            .get_envs()
            .filter(|(name, _)| name.to_string_lossy().starts_with("GAMESCOPE_RESHADE"))
            .map(|(name, value)| (text(name), text(value.expect("value"))))
            .collect();
        (arguments, variables)
    }

    fn texts<const N: usize>(values: [&str; N]) -> Vec<String> {
        values.map(str::to_owned).to_vec()
    }

    fn variables<const N: usize>(values: [(&str, &str); N]) -> Vec<(String, String)> {
        values
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .to_vec()
    }

    #[test]
    fn the_bundled_gamescope_draws_each_look_through_its_effect_file() {
        let bundled = bundled_gamescope();
        let drawn = |scale, filter| drawn(&bundled, Some(EFFECTS), scale, filter);
        assert_eq!(
            drawn(WindowScale::Fit, PictureFilter::OldTv(Strength::Medium)),
            (
                texts(["-F", "nearest", "--reshade-effect", "dla-crt-light.fx"]),
                variables([
                    ("GAMESCOPE_RESHADE_DEFINES", "DLA_STRENGTH=1.0"),
                    ("GAMESCOPE_RESHADE_DIR", EFFECTS),
                    ("GAMESCOPE_RESHADE_OUTPUT_SIZE", "1"),
                ])
            )
        );
        assert_eq!(
            drawn(WindowScale::Fill, PictureFilter::Scanlines(Strength::Soft)),
            (
                texts(["-F", "nearest", "--reshade-effect", "dla-scanlines.fx"]),
                variables([
                    ("GAMESCOPE_RESHADE_DEFINES", "DLA_STRENGTH=0.5"),
                    ("GAMESCOPE_RESHADE_DIR", EFFECTS),
                    ("GAMESCOPE_RESHADE_OUTPUT_SIZE", "1"),
                ])
            )
        );
        assert_eq!(
            drawn(
                WindowScale::Window {
                    width: 1920,
                    height: 1440
                },
                PictureFilter::RoundedPixels
            ),
            (
                texts(["-F", "nearest", "--reshade-effect", "dla-xbr.fx"]),
                variables([
                    ("GAMESCOPE_RESHADE_DIR", EFFECTS),
                    ("GAMESCOPE_RESHADE_OUTPUT_SIZE", "1"),
                ])
            )
        );
        assert_eq!(
            drawn(
                WindowScale::Stretch,
                PictureFilter::ClearLines(Strength::Strong)
            ),
            (
                texts(["-F", "linear", "--reshade-effect", "dla-lines.fx"]),
                variables([
                    ("GAMESCOPE_RESHADE_DEFINES", "DLA_STRENGTH=1.5"),
                    ("GAMESCOPE_RESHADE_DIR", EFFECTS),
                ])
            )
        );
    }

    #[test]
    fn whole_steps_keep_the_looks_that_draw_the_enlarged_picture_themselves() {
        let bundled = bundled_gamescope();
        let drawn = |filter| drawn(&bundled, Some(EFFECTS), WindowScale::Integer, filter).0;
        assert_eq!(
            drawn(PictureFilter::OldTv(Strength::Strong)),
            ["-F", "nearest", "--reshade-effect", "dla-crt-light.fx"]
        );
        assert_eq!(
            drawn(PictureFilter::Scanlines(Strength::Medium)),
            ["-F", "nearest", "--reshade-effect", "dla-scanlines.fx"]
        );
        assert_eq!(
            drawn(PictureFilter::RoundedPixels),
            ["-F", "nearest", "--reshade-effect", "dla-xbr.fx"]
        );
        assert_eq!(
            drawn(PictureFilter::ClearLines(Strength::Medium)),
            ["-F", "nearest"]
        );
    }

    #[test]
    fn a_look_is_shown_with_its_filter_alone_where_no_effect_can_be_drawn() {
        let looks = [
            (PictureFilter::OldTv(Strength::Medium), "nearest"),
            (PictureFilter::Scanlines(Strength::Strong), "nearest"),
            (PictureFilter::RoundedPixels, "nearest"),
            (PictureFilter::ClearLines(Strength::Soft), "linear"),
        ];
        let named = Gamescope {
            program: "/opt/gamescope/bin/gamescope".into(),
            reaper: None,
            bar: None,
        };
        for (gamescope, effects) in [
            (Gamescope::system(), Some(EFFECTS)),
            (named, Some(EFFECTS)),
            (bundled_gamescope(), None),
        ] {
            for (look, filter) in looks {
                assert_eq!(
                    drawn(&gamescope, effects, WindowScale::Fit, look),
                    (texts(["-F", filter]), vec![]),
                    "{look} through {}",
                    gamescope.program.display()
                );
            }
        }
    }

    #[test]
    fn a_filter_that_is_no_look_gets_no_effect_from_the_bundled_gamescope() {
        let bundled = bundled_gamescope();
        for (filter, arguments) in [
            (PictureFilter::EvenPixels, texts(["-F", "pixel"])),
            (PictureFilter::Smooth, texts(["-F", "linear"])),
            (
                PictureFilter::Fsr(Strength::Medium),
                texts(["-F", "fsr", "--sharpness", "5"]),
            ),
            (
                PictureFilter::Nis(Strength::Strong),
                texts(["-F", "nis", "--sharpness", "0"]),
            ),
        ] {
            assert_eq!(
                drawn(&bundled, Some(EFFECTS), WindowScale::Fit, filter),
                (arguments, vec![]),
                "{filter}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn writes_the_effect_files_only_for_a_look_the_bundled_gamescope_draws() {
        let folder = tempdir().expect("folder");
        let effects = folder.path().join("gamescope");
        let executor =
            DesktopLaunchExecutor::with_wine_binary("wine").with_picture_effects(effects.clone());
        let look = Enlargement {
            picture_filter: Some(PictureFilter::Scanlines(Strength::Medium)),
            ..shown(WindowScale::Fit)
        };
        let bundled = bundled_gamescope();

        assert_eq!(executor.written_effects(look, &Gamescope::system()), None);
        assert_eq!(
            executor.written_effects(shown(WindowScale::Fit), &bundled),
            None
        );
        assert_eq!(
            executor.written_effects(
                Enlargement {
                    picture_filter: Some(PictureFilter::ClearLines(Strength::Medium)),
                    ..shown(WindowScale::Integer)
                },
                &bundled
            ),
            None
        );
        assert!(!effects.exists());
        assert_eq!(
            DesktopLaunchExecutor::with_wine_binary("wine").written_effects(look, &bundled),
            None
        );

        assert_eq!(
            executor.written_effects(look, &bundled),
            Some(effects.clone())
        );
        assert!(effects.join("Shaders/dla-scanlines.fx").is_file());
        assert!(effects.join("Shaders/dla-common.fxh").is_file());

        fs::write(folder.path().join("taken"), "").expect("file");
        let blocked = DesktopLaunchExecutor::with_wine_binary("wine")
            .with_picture_effects(folder.path().join("taken").join("gamescope"));
        assert_eq!(blocked.written_effects(look, &bundled), None);
    }

    #[test]
    fn adds_the_performance_overlay_and_the_cursor_delay_when_chosen() {
        let plain = gamescope_arguments(shown(WindowScale::Fit), None);
        assert!(!plain.iter().any(|argument| argument == "--mangoapp"));
        assert!(!plain.iter().any(|argument| argument == "--borderless"));
        assert!(
            !plain
                .iter()
                .any(|argument| argument == "--hide-cursor-delay")
        );

        let chosen = gamescope_arguments(
            Enlargement {
                performance_overlay: true,
                cursor_hide_delay: Some(3000),
                ..shown(WindowScale::Fit)
            },
            None,
        );
        assert_eq!(
            chosen[chosen.len() - 3..],
            ["--mangoapp", "--hide-cursor-delay", "3000"]
        );
    }

    fn shown(scale: WindowScale) -> Enlargement {
        Enlargement {
            scale,
            refresh_rate: None,
            picture_filter: None,
            performance_overlay: false,
            cursor_hide_delay: None,
            hover_bar: false,
        }
    }
}

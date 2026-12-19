//! New versions of the launcher itself (ADR 0100): the worker that checks
//! and downloads while the member is signed in, taking turns with game
//! deliveries on the account's one transfer, and the system side of
//! installing a verified installer: in one click where the system allows it
//! (`deb_install`, `passive_setup`), otherwise by opening it for the player.

#[cfg(all(target_os = "linux", feature = "chromium"))]
pub mod deb_install;
#[cfg(windows)]
mod passive_setup;

use std::{
    path::{Path, PathBuf},
    sync::{Arc, Condvar, Mutex, PoisonError},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[cfg(any(debug_assertions, not(windows)))]
use dla_application::launcher_update::InstallStart;
use dla_application::{
    delivery::{DeliveryControl, DeliveryError, DeliveryTransfer},
    launch::LaunchService,
    launcher_update::{
        LauncherInstallBlockers, LauncherInstaller, LauncherInstallerVerifier, LauncherReleaseFeed,
        LauncherUpdateEvents, LauncherUpdateService, LauncherUpdateStep, LauncherUpdateView,
    },
};
use dla_delivery::{DeliveryClient, FileTransfer, LauncherReleases};
use dla_domain::launcher_update::{LauncherInstallBlocker, LauncherPackage};
use tauri::{AppHandle, Emitter, Manager};

use crate::{
    delivery::{AccountLine, DeliveryController},
    file_jobs::FileJobs,
    library_add::LibraryAddController,
    package_preparation::PackagePreparationController,
    scan_installs::ScanInstallController,
};

pub const LAUNCHER_UPDATE_CHANGED_EVENT: &str = "launcher-update-changed";
const TICK: Duration = Duration::from_secs(60);
const WAITING_TICK: Duration = Duration::from_secs(5);
const AFTER_START: Duration = Duration::from_secs(15);
/// Ranges this small let a game delivery that wants the account's transfer
/// start within moments.
pub const RANGE_BYTES: u64 = 4 << 20;
/// How fast a development build copies from a releases folder on disk.
#[cfg(debug_assertions)]
const DEVELOPMENT_RATE: u64 = 4 << 20;

/// Where releases come from, what this copy installs from, and how an
/// installer is installed.
pub struct UpdateSources {
    pub feed: Arc<dyn LauncherReleaseFeed>,
    pub transfer: Arc<dyn DeliveryTransfer>,
    pub package: Option<LauncherPackage>,
    pub installer: Arc<dyn LauncherInstaller>,
    /// The system's own installer, for a version whose one-click install
    /// failed; `None` where `installer` already is that one.
    pub player_installer: Option<Arc<dyn LauncherInstaller>>,
}

/// The archive's releases folder through `client`, which can reach DLA when
/// `reachable`. A development build reads the folder that
/// `DLA_LAUNCHER_UPDATE_FOLDER` names instead, and only shows installers.
pub fn sources(
    client: Arc<DeliveryClient>,
    reachable: bool,
    verifier: Arc<dyn LauncherInstallerVerifier>,
) -> UpdateSources {
    #[cfg(debug_assertions)]
    if let Some(folder) = development_folder() {
        let local = Arc::new(
            dla_launcher_update::LocalReleaseFolder::new(folder).at_most(DEVELOPMENT_RATE),
        );
        return UpdateSources {
            feed: local.clone(),
            transfer: local,
            package: development_package(),
            installer: Arc::new(ShowInstaller),
            player_installer: None,
        };
    }
    let package = installed_package().filter(|_| reachable);
    let (installer, player_installer) = system_installer(package, verifier);
    UpdateSources {
        feed: Arc::new(LauncherReleases::new(Arc::clone(&client))),
        transfer: Arc::new(FileTransfer::with_range_bytes(client, RANGE_BYTES)),
        package,
        installer,
        player_installer,
    }
}

/// Installs in one click where it can: the NSIS setup's passive update on
/// Windows; on Linux the installed deb through `pkexec` and `apt-get` when
/// the system has them, with the system's own installer kept for a version
/// that failed. Otherwise the installer opens for the player from a copy in
/// Downloads, as in stage 1.
fn system_installer(
    package: Option<LauncherPackage>,
    verifier: Arc<dyn LauncherInstallerVerifier>,
) -> (
    Arc<dyn LauncherInstaller>,
    Option<Arc<dyn LauncherInstaller>>,
) {
    #[cfg(windows)]
    {
        let _ = package;
        (Arc::new(passive_setup::PassiveSetup { verifier }), None)
    }
    #[cfg(not(windows))]
    {
        let _ = verifier;
        #[cfg(all(target_os = "linux", feature = "chromium"))]
        if package == Some(LauncherPackage::Deb)
            && let Some(one_click) = deb_install::DebInstaller::for_this_system()
        {
            return (Arc::new(one_click), Some(Arc::new(PlayerInstaller)));
        }
        let _ = package;
        (Arc::new(PlayerInstaller), None)
    }
}

/// Where a verified installer is copied for the system's installer program:
/// on Linux the player's Downloads folder, or the home folder without one.
/// The default program for Debian packages on Ubuntu 24.04 and later is the
/// App Center snap, which cannot read hidden folders such as the launcher's
/// own.
pub fn hand_out_folder(app: &AppHandle) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let paths = app.path();
    paths
        .download_dir()
        .ok()
        .filter(|folder| folder.is_dir())
        .or_else(|| paths.home_dir().ok().filter(|folder| folder.is_dir()))
}

/// The public key installers must be signed with, when this build has one.
pub fn embedded_key() -> Option<&'static str> {
    option_env!("DLA_LAUNCHER_UPDATE_KEY")
}

/// The installer kind of this copy when its own installer put it where it
/// runs from; `None` for every other copy, which never updates itself: a
/// development build, the WebKitGTK build, a copy run from elsewhere, or
/// an MSI install, whose version numbers cannot follow the alphas.
fn installed_package() -> Option<LauncherPackage> {
    if cfg!(debug_assertions) || !cfg!(target_arch = "x86_64") {
        return None;
    }
    let program = std::env::current_exe().ok()?.canonicalize().ok()?;
    installed_package_at(&program)
}

#[cfg(windows)]
fn installed_package_at(program: &Path) -> Option<LauncherPackage> {
    // Only the NSIS setup leaves its uninstaller beside the program.
    program
        .with_file_name("uninstall.exe")
        .is_file()
        .then_some(LauncherPackage::NsisSetup)
}

#[cfg(all(target_os = "linux", feature = "chromium"))]
fn installed_package_at(program: &Path) -> Option<LauncherPackage> {
    // The deb keeps the program below /usr/share and links it from
    // /usr/bin under the same name.
    let linked = Path::new("/usr/bin").join(program.file_name()?);
    (program.starts_with("/usr/share") && linked.canonicalize().ok()? == program)
        .then_some(LauncherPackage::Deb)
}

#[cfg(not(any(windows, all(target_os = "linux", feature = "chromium"))))]
fn installed_package_at(_: &Path) -> Option<LauncherPackage> {
    None
}

/// The installer kind a development build pretends to be installed from
/// while it reads a releases folder on disk.
#[cfg(debug_assertions)]
fn development_package() -> Option<LauncherPackage> {
    if cfg!(windows) {
        Some(LauncherPackage::NsisSetup)
    } else if cfg!(target_os = "linux") {
        Some(LauncherPackage::Deb)
    } else {
        None
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

pub struct LauncherUpdater {
    service: Arc<LauncherUpdateService>,
    feed: Arc<dyn LauncherReleaseFeed>,
    line: Arc<AccountLine>,
    woken: Mutex<bool>,
    wake: Condvar,
}

impl LauncherUpdater {
    pub fn new(
        service: Arc<LauncherUpdateService>,
        feed: Arc<dyn LauncherReleaseFeed>,
        line: Arc<AccountLine>,
    ) -> Self {
        Self {
            service,
            feed,
            line,
            woken: Mutex::new(false),
            wake: Condvar::new(),
        }
    }

    pub fn service(&self) -> &LauncherUpdateService {
        &self.service
    }

    /// Looks at once for work, such as after a sign-in or a click.
    pub fn wake(&self) {
        *self.woken.lock().unwrap_or_else(PoisonError::into_inner) = true;
        self.wake.notify_all();
    }

    fn sleep(&self, duration: Duration) {
        let mut woken = self.woken.lock().unwrap_or_else(PoisonError::into_inner);
        if !*woken {
            woken = self
                .wake
                .wait_timeout(woken, duration)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *woken = false;
    }

    /// Checks the downloaded installer soon after start, then does one step
    /// at a time: a check every six hours and after each sign-in, and the
    /// download of what it finds while the switch is on.
    pub fn start(self: &Arc<Self>) {
        if !self.service.available() {
            return;
        }
        let updater = Arc::clone(self);
        let started = thread::Builder::new()
            .name("dla-launcher-update".to_owned())
            .spawn(move || {
                updater.sleep(AFTER_START);
                updater.service.recheck();
                let mut signed_in = false;
                loop {
                    let now = unix_seconds();
                    if updater.feed.ready() != signed_in {
                        signed_in = !signed_in;
                        if signed_in {
                            updater.service.signed_in(now);
                        } else {
                            updater.service.changed();
                        }
                    }
                    let pause = updater.step(now);
                    updater.sleep(pause);
                }
            });
        if let Err(error) = started {
            log::warn!(target: "dla::update", "event=update_worker_failed error={error}");
        }
    }

    fn step(&self, now: u64) -> Duration {
        let Some(step) = self.service.next_step(now) else {
            self.service.set_waiting(false);
            return TICK;
        };
        let Some(_turn) = self.line.update() else {
            self.service.set_waiting(true);
            return WAITING_TICK;
        };
        self.service.set_waiting(false);
        match step {
            LauncherUpdateStep::Check => self.service.check(now),
            LauncherUpdateStep::Download => self.service.download(now, self),
        }
        log::info!(target: "dla::update", "event=update_step step={step:?}");
        Duration::from_secs(1)
    }
}

/// A download goes on while the member is signed in, the switch or a click
/// wants it, and no game delivery waits for the account's transfer.
impl DeliveryControl for LauncherUpdater {
    fn check(&self) -> Result<(), DeliveryError> {
        if self.line.deliveries_want_it() || !self.feed.ready() || !self.service.download_wanted() {
            return Err(DeliveryError::Paused);
        }
        Ok(())
    }
}

pub struct TauriUpdateEvents(pub AppHandle);

impl LauncherUpdateEvents for TauriUpdateEvents {
    fn changed(&self, view: &LauncherUpdateView) {
        if let Err(error) = self.0.emit(LAUNCHER_UPDATE_CHANGED_EVENT, view) {
            log::warn!("could not emit launcher update changes: {error}");
        }
    }
}

/// What keeps an installer from being opened: a game the launcher started,
/// or a job the member started that writes game files. The translations the
/// launcher prepares by itself are not waited for: each file is written
/// through a rename, and the next start prepares on from the cache.
pub struct InstallBlockers {
    pub launch: Arc<LaunchService>,
    pub delivery: Arc<DeliveryController>,
    pub file_jobs: Arc<FileJobs>,
    pub preparation: Arc<PackagePreparationController>,
    pub scan_installs: Arc<ScanInstallController>,
    pub library_add: Arc<LibraryAddController>,
}

impl LauncherInstallBlockers for InstallBlockers {
    fn blocker(&self) -> Option<LauncherInstallBlocker> {
        blocker(&Running {
            game: self.launch.is_running(),
            delivery: self.delivery.busy(),
            file_job: self.file_jobs.any_held(),
            unpack: self.preparation.has_active_operation(),
            scan_install: self.scan_installs.busy(),
            library_add: self.library_add.busy(),
        })
    }
}

/// What runs now that Install waits for.
#[derive(Default)]
struct Running {
    game: bool,
    /// A game download or a game update.
    delivery: bool,
    /// A fix job, or a command that writes a game's files.
    file_job: bool,
    unpack: bool,
    scan_install: bool,
    library_add: bool,
}

fn blocker(running: &Running) -> Option<LauncherInstallBlocker> {
    if running.game {
        return Some(LauncherInstallBlocker::Game);
    }
    let files = running.delivery
        || running.file_job
        || running.unpack
        || running.scan_install
        || running.library_add;
    files.then_some(LauncherInstallBlocker::Files)
}

/// Opens the verified deb for the player to click through (stage 1): with
/// the system's program for Debian packages, or in its folder when there is
/// none.
#[cfg(not(windows))]
struct PlayerInstaller;

#[cfg(not(windows))]
impl LauncherInstaller for PlayerInstaller {
    fn open(
        &self,
        installer: &Path,
        _: &dla_domain::launcher_update::LauncherRelease,
    ) -> Result<InstallStart, String> {
        if has_package_handler() {
            tauri_plugin_opener::open_path(installer, None::<&str>)
                .map(|()| InstallStart::Opened)
                .map_err(|error| error.to_string())
        } else {
            reveal(installer)
        }
    }
}

#[cfg(not(windows))]
fn has_package_handler() -> bool {
    std::process::Command::new("xdg-mime")
        .args(["query", "default", "application/vnd.debian.binary-package"])
        .output()
        .is_ok_and(|output| output.status.success() && !output.stdout.trim_ascii().is_empty())
}

#[cfg(any(debug_assertions, not(windows)))]
fn reveal(installer: &Path) -> Result<InstallStart, String> {
    tauri_plugin_opener::reveal_item_in_dir(installer)
        .map(|()| InstallStart::Shown)
        .map_err(|error| error.to_string())
}

/// A development build never runs an installer: it shows the verified file.
#[cfg(debug_assertions)]
struct ShowInstaller;

#[cfg(debug_assertions)]
impl LauncherInstaller for ShowInstaller {
    fn open(
        &self,
        installer: &Path,
        _: &dla_domain::launcher_update::LauncherRelease,
    ) -> Result<InstallStart, String> {
        reveal(installer)
    }
}

/// The releases folder on disk that a development build reads in place of
/// the archive's, if one is named.
#[cfg(debug_assertions)]
fn development_folder() -> Option<std::path::PathBuf> {
    std::env::var_os("DLA_LAUNCHER_UPDATE_FOLDER")
        .map(std::path::PathBuf::from)
        .filter(|folder| folder.is_dir())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_waits_for_a_running_game_and_the_jobs_the_member_started_only() {
        assert_eq!(blocker(&Running::default()), None);

        let jobs: [fn(&mut Running); 5] = [
            |running| running.delivery = true,
            |running| running.file_job = true,
            |running| running.unpack = true,
            |running| running.scan_install = true,
            |running| running.library_add = true,
        ];
        for start in jobs {
            let mut running = Running::default();
            start(&mut running);
            assert_eq!(blocker(&running), Some(LauncherInstallBlocker::Files));
        }

        let game = Running {
            game: true,
            delivery: true,
            ..Running::default()
        };
        assert_eq!(blocker(&game), Some(LauncherInstallBlocker::Game));
    }
}

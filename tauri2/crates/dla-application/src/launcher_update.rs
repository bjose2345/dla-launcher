//! New versions of the launcher itself (ADR 0100). Releases are published in
//! the read-only `/releases/dla-launcher` folder, which the launcher reads
//! with the member's own sign-in; the folder's mapping decides who may read
//! it. `latest.json` names the newest version and, per platform, an
//! installer with its size, SHA-256 and the minisign signature `cargo tauri
//! build` made with the DLA update key.
//!
//! An installer is kept only when its size, SHA-256 and signature match,
//! and it is checked again right before it is opened: write access to the
//! folder alone can never ship code. Nothing is installed without the
//! player's click, and a version is offered only when it is later than the
//! running one.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use dla_domain::{
    delivery::{DeliveryArchive, DeliveryPhase, DeliveryProblem},
    launcher_update::{
        LauncherInstallBlocker, LauncherPackage, LauncherRelease, is_newer, is_version,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use crate::delivery::{DeliveryControl, DeliveryError, DeliveryTransfer};

/// The launcher's folder in the archive.
pub const RELEASES: &str = "/releases/dla-launcher";
/// Written last when a release is published, so it never names a missing file.
pub const MANIFEST: &str = "/releases/dla-launcher/latest.json";
pub const MANIFEST_LIMIT: u64 = 256 << 10;
const MAX_INSTALLER: u64 = 2 << 30;
/// How often the releases folder is asked while signed in, in seconds.
pub const EVERY: u64 = 6 * 3600;
/// A sign-in this soon after a check does not check again.
const SIGN_IN_GAP: u64 = 10 * 60;
/// After a failure, automatic checks and downloads wait this long.
const RETRY_AFTER: u64 = 30 * 60;
/// The account's one transfer is in use elsewhere, such as on another
/// computer: asked again after this long.
const BUSY_RETRY_AFTER: u64 = 2 * 60;

/// Where releases are published.
pub trait LauncherReleaseFeed: Send + Sync {
    /// Whether the folder can be asked now, that is, signed in.
    fn ready(&self) -> bool;

    /// The release list, or `None` when this account has nothing there:
    /// the folder refuses the account or holds no release list.
    fn latest(&self) -> Result<Option<Vec<u8>>, DeliveryError>;
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerifyFailure {
    Missing,
    /// The size or SHA-256 differs from the release list's.
    Contents,
    /// Not signed with the update key built into this launcher.
    Signature,
    Unreadable,
}

/// Checks a downloaded installer against its release.
pub trait LauncherInstallerVerifier: Send + Sync {
    fn verify(&self, installer: &Path, release: &LauncherRelease) -> Result<(), VerifyFailure>;
}

/// What became of a verified installer handed to the system.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallStart {
    /// The installer runs, or runs once the launcher has closed, and
    /// replaces the launcher's own files, so the launcher closes through its
    /// normal close path. The installer starts the launcher again.
    Replacing,
    /// The installer opened beside the launcher, which keeps running until
    /// the player restarts it.
    Opened,
    /// No program opens installers of this kind: the file is shown in its
    /// folder.
    Shown,
    /// The player declined the system's administrator prompt.
    Declined,
}

/// Hands a verified installer to the system: for the player to click
/// through, or to install by itself and start the new version. A step that
/// installs with administrator rights checks `release`'s size, SHA-256 and
/// signature on a copy of its own, and never trusts this check.
pub trait LauncherInstaller: Send + Sync {
    fn open(&self, installer: &Path, release: &LauncherRelease) -> Result<InstallStart, String>;
}

/// Why a ready version was not installed: the launcher started again on the
/// old version after an install that closed it, or the installer was
/// declined or did not start while the launcher ran.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallReturn {
    /// The player cancelled the system's password box or administrator
    /// prompt.
    Cancelled,
    /// The install was refused, did not start or did not finish.
    Failed,
}

/// What stops an installer from being opened now.
pub trait LauncherInstallBlockers: Send + Sync {
    fn blocker(&self) -> Option<LauncherInstallBlocker>;
}

/// Where the switch, the last answer and the downloads are kept.
pub trait LauncherUpdateStore: Send + Sync {
    fn read_record(&self) -> Result<Option<LauncherUpdateRecord>, String>;
    fn write_record(&self, record: &LauncherUpdateRecord) -> Result<(), String>;
    /// `None` until the player has used the switch.
    fn read_automatic(&self) -> Result<Option<bool>, String>;
    fn write_automatic(&self, automatic: bool) -> Result<(), String>;
    /// The folder a version's installer is downloaded into.
    fn folder(&self, version: &str) -> PathBuf;
    /// Deletes every downloaded version except `keep`.
    fn remove_downloads(&self, keep: Option<&str>) -> Result<(), String>;
    /// A copy of the verified `installer` where the system's installer
    /// program can read it, or `None` where it reads the download itself.
    fn hand_out(
        &self,
        installer: &Path,
        release: &LauncherRelease,
    ) -> Result<Option<PathBuf>, String>;
    /// Deletes a copy [`Self::hand_out`] made, only while the file there is
    /// still that copy.
    fn take_back(&self, copy: &HandedOut);
}

pub trait LauncherUpdateEvents: Send + Sync {
    fn changed(&self, view: &LauncherUpdateView);
}

pub struct LauncherUpdatePorts {
    pub feed: Arc<dyn LauncherReleaseFeed>,
    pub transfer: Arc<dyn DeliveryTransfer>,
    pub verifier: Arc<dyn LauncherInstallerVerifier>,
    pub installer: Arc<dyn LauncherInstaller>,
    /// Opens the update for the player to finish in the system's own
    /// installer, from the copy [`LauncherUpdateStore::hand_out`] makes.
    /// Where `installer` installs in one click, this one takes over for a
    /// version whose one-click install failed, so a failure never leaves
    /// the player without a way to install. `None` where `installer`
    /// already opens it for the player.
    pub player_installer: Option<Arc<dyn LauncherInstaller>>,
    pub blockers: Arc<dyn LauncherInstallBlockers>,
    pub store: Arc<dyn LauncherUpdateStore>,
    pub events: Arc<dyn LauncherUpdateEvents>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherUpdateAnswer {
    /// The folder refused this account or holds no release list.
    Nothing,
    /// No later version with an installer for this copy.
    UpToDate,
    /// A later version with an installer for this copy.
    Newer,
}

/// What survives a restart.
#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherUpdateRecord {
    /// Unix seconds of the last answer from the releases folder.
    pub last_checked: Option<u64>,
    pub answer: Option<LauncherUpdateAnswer>,
    /// The later version's installer for this copy.
    pub release: Option<LauncherRelease>,
    /// That installer is downloaded and verified.
    pub downloaded: bool,
    /// The version whose corner notice was answered.
    pub noticed: Option<String>,
    /// The copy of the installer last handed to the system's installer
    /// program, outside the launcher's own folder.
    pub handed_out: Option<HandedOut>,
    /// The version whose one-click install failed: it opens for the player
    /// from then on.
    pub one_click_failed: Option<String>,
}

/// A copy of a verified installer the launcher put outside its own folder.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HandedOut {
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
}

/// A short reason shown under the version, as a stable code.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherUpdateProblem {
    Check,
    Download,
    Verify,
    DiskSpace,
    Install,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherUpdateProgress {
    pub received: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherUpdateView {
    /// Counts changes; the higher revision is the newer view.
    pub revision: u64,
    /// This copy updates itself. Otherwise the interface shows nothing
    /// about updates.
    pub available: bool,
    pub automatic: bool,
    pub current: String,
    pub signed_in: bool,
    pub checking: bool,
    /// A check or download waits for the game downloads to finish.
    pub waiting: bool,
    pub answer: Option<LauncherUpdateAnswer>,
    /// The later version, while one is known.
    pub latest: Option<String>,
    pub download: Option<LauncherUpdateProgress>,
    /// The later version is downloaded and verified.
    pub ready: bool,
    /// Why the ready version cannot be installed right now.
    pub blocked: Option<LauncherInstallBlocker>,
    /// The corner notice is due: ready, and not answered for this version.
    pub notice: bool,
    /// The installer was opened beside the running launcher.
    pub opened: bool,
    /// The install of this version did not happen: the launcher came back
    /// from an install that closed it, or the installer was declined or did
    /// not start. A short notice says so once.
    pub not_installed: Option<InstallReturn>,
    pub problem: Option<LauncherUpdateProblem>,
}

#[derive(Debug, Error)]
pub enum LauncherUpdateError {
    #[error("this copy of the launcher does not update itself")]
    Off,
    #[error("no verified update is ready")]
    NotReady,
    #[error("the update cannot be installed now")]
    Blocked(LauncherInstallBlocker),
    #[error("the update could not be verified")]
    NotVerified,
    #[error("the installer did not open: {0}")]
    Install(String),
    #[error("the update settings could not be saved: {0}")]
    Storage(String),
}

/// The work the updater's worker should do next.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LauncherUpdateStep {
    Check,
    Download,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Activity {
    #[default]
    Idle,
    Checking,
    Downloading(LauncherUpdateProgress),
}

#[derive(Default)]
struct State {
    record: LauncherUpdateRecord,
    automatic: bool,
    revision: u64,
    activity: Activity,
    waiting: bool,
    check_asked: bool,
    download_asked: bool,
    sign_in_check: bool,
    opened: bool,
    /// The version an install that closed the launcher did not install.
    not_installed: Option<(String, InstallReturn)>,
    problem: Option<LauncherUpdateProblem>,
    /// No automatic check or download before this time (unix seconds).
    not_before: u64,
}

pub struct LauncherUpdateService {
    current: String,
    /// The installer kind this copy updates through; `None` turns updates
    /// off, as in a build without the update key or a copy installed some
    /// other way.
    package: Option<LauncherPackage>,
    ports: LauncherUpdatePorts,
    state: Mutex<State>,
}

impl LauncherUpdateService {
    pub fn new(
        current: String,
        package: Option<LauncherPackage>,
        ports: LauncherUpdatePorts,
    ) -> Self {
        let read = ports.store.read_record().ok().flatten().unwrap_or_default();
        let automatic = ports.store.read_automatic().ok().flatten().unwrap_or(true);
        let mut record = read.clone();
        // Installed since, or found by another kind of copy: the release is
        // not one this launcher may move to.
        let stale = record.release.as_ref().is_some_and(|release| {
            !is_newer(&release.version, &current)
                || package.is_none_or(|package| !has_extension(&release.file_name, package))
        });
        if stale {
            record = LauncherUpdateRecord {
                last_checked: record.last_checked,
                handed_out: record.handed_out,
                ..LauncherUpdateRecord::default()
            };
        }
        take_back_stale_copy(ports.store.as_ref(), &mut record);
        if record != read {
            let _ = ports.store.write_record(&record);
        }
        let keep = record
            .release
            .as_ref()
            .map(|release| release.version.clone());
        let _ = ports.store.remove_downloads(keep.as_deref());
        Self {
            current,
            package,
            ports,
            state: Mutex::new(State {
                record,
                automatic,
                ..State::default()
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn available(&self) -> bool {
        self.package.is_some()
    }

    pub fn automatic(&self) -> bool {
        self.lock().automatic
    }

    pub fn view(&self) -> LauncherUpdateView {
        let view = self.snapshot(&self.lock());
        self.with_blocker(view)
    }

    fn snapshot(&self, state: &State) -> LauncherUpdateView {
        let record = &state.record;
        let ready = record.downloaded && record.release.is_some();
        let latest = record
            .release
            .as_ref()
            .map(|release| release.version.clone());
        LauncherUpdateView {
            revision: state.revision,
            available: self.available(),
            automatic: state.automatic,
            current: self.current.clone(),
            signed_in: self.ports.feed.ready(),
            checking: state.activity == Activity::Checking,
            waiting: state.waiting,
            answer: record.answer,
            download: match state.activity {
                Activity::Downloading(progress) => Some(progress),
                _ => None,
            },
            ready,
            blocked: None,
            notice: ready && record.noticed != latest,
            opened: state.opened,
            not_installed: state
                .not_installed
                .as_ref()
                .filter(|(version, _)| ready && latest.as_ref() == Some(version))
                .map(|(_, why)| *why),
            latest,
            problem: state.problem,
        }
    }

    // Asked outside the lock: the blockers read other controllers' state.
    fn with_blocker(&self, mut view: LauncherUpdateView) -> LauncherUpdateView {
        if view.ready {
            view.blocked = self.ports.blockers.blocker();
        }
        view
    }

    fn emit(&self, mut state: MutexGuard<'_, State>) -> LauncherUpdateView {
        state.revision += 1;
        let view = self.snapshot(&state);
        drop(state);
        let view = self.with_blocker(view);
        self.ports.events.changed(&view);
        view
    }

    // A record that could not be written is written again with the next
    // change; until then a restart asks the folder again.
    fn save(&self, state: &mut State) {
        take_back_stale_copy(self.ports.store.as_ref(), &mut state.record);
        let _ = self.ports.store.write_record(&state.record);
    }

    /// Tells the interface about a change outside the updater, such as a
    /// sign-in.
    pub fn changed(&self) -> LauncherUpdateView {
        self.emit(self.lock())
    }

    pub fn set_automatic(
        &self,
        automatic: bool,
    ) -> Result<LauncherUpdateView, LauncherUpdateError> {
        if !self.available() {
            return Err(LauncherUpdateError::Off);
        }
        self.ports
            .store
            .write_automatic(automatic)
            .map_err(LauncherUpdateError::Storage)?;
        let mut state = self.lock();
        state.automatic = automatic;
        if automatic {
            state.not_before = 0;
        }
        Ok(self.emit(state))
    }

    /// After a sign-in, the folder is asked unless it was asked a moment ago.
    pub fn signed_in(&self, now: u64) -> LauncherUpdateView {
        let mut state = self.lock();
        let recent = state
            .record
            .last_checked
            .is_some_and(|last| now < last.saturating_add(SIGN_IN_GAP));
        state.sign_in_check = !recent;
        self.emit(state)
    }

    /// "Check now": asks the folder at the next step, whatever the switch.
    pub fn ask_check(&self) -> Result<LauncherUpdateView, LauncherUpdateError> {
        if !self.available() {
            return Err(LauncherUpdateError::Off);
        }
        let mut state = self.lock();
        state.check_asked = true;
        state.problem = None;
        Ok(self.emit(state))
    }

    /// "Download" with the switch off: fetches the later version found.
    pub fn ask_download(&self) -> Result<LauncherUpdateView, LauncherUpdateError> {
        if !self.available() {
            return Err(LauncherUpdateError::Off);
        }
        let mut state = self.lock();
        if state.record.release.is_some() && !state.record.downloaded {
            state.download_asked = true;
            state.problem = None;
            state.not_before = 0;
        }
        Ok(self.emit(state))
    }

    /// "Later" on the corner notice: it does not show again for `version`.
    pub fn later(&self, version: &str) -> LauncherUpdateView {
        let mut state = self.lock();
        if state
            .record
            .release
            .as_ref()
            .is_some_and(|release| release.version == version)
        {
            state.record.noticed = Some(version.to_owned());
            self.save(&mut state);
        }
        state.not_installed = None;
        self.emit(state)
    }

    /// The launcher started again after an install that closed it, and the
    /// ready version is still not the one running: the update stays ready
    /// for another try, and a short notice says why the launcher is back.
    /// After a failure, not a cancelled password box, that version opens
    /// for the player instead ([`LauncherUpdatePorts::player_installer`]).
    pub fn came_back(&self, why: InstallReturn) -> LauncherUpdateView {
        let mut state = self.lock();
        let ready = state
            .record
            .release
            .as_ref()
            .filter(|_| state.record.downloaded)
            .map(|release| release.version.clone());
        if let Some(version) = ready {
            if why == InstallReturn::Failed {
                state.problem = Some(LauncherUpdateProblem::Install);
                state.record.one_click_failed = Some(version.clone());
                self.save(&mut state);
            }
            state.not_installed = Some((version, why));
        }
        self.emit(state)
    }

    /// A check or download waits while game downloads use the account's
    /// one transfer.
    pub fn set_waiting(&self, waiting: bool) {
        let mut state = self.lock();
        if state.waiting != waiting {
            state.waiting = waiting;
            self.emit(state);
        }
    }

    /// Whether a running download should go on: one the player asked for,
    /// or one the switch allows.
    pub fn download_wanted(&self) -> bool {
        let state = self.lock();
        state.download_asked || state.automatic
    }

    pub fn next_step(&self, now: u64) -> Option<LauncherUpdateStep> {
        if !self.available() || !self.ports.feed.ready() {
            return None;
        }
        let state = self.lock();
        if state.activity != Activity::Idle {
            return None;
        }
        let automatic = state.automatic && now >= state.not_before;
        let due = state
            .record
            .last_checked
            .is_none_or(|last| now >= last.saturating_add(EVERY));
        if state.check_asked || (automatic && (state.sign_in_check || due)) {
            return Some(LauncherUpdateStep::Check);
        }
        let pending = state.record.release.is_some() && !state.record.downloaded;
        let allowed = (state.download_asked && now >= state.not_before) || automatic;
        (pending && allowed).then_some(LauncherUpdateStep::Download)
    }

    /// Asks the releases folder and keeps its answer. Blocks.
    pub fn check(&self, now: u64) {
        let Some(package) = self.package else {
            return;
        };
        let manual = {
            let mut state = self.lock();
            if state.activity != Activity::Idle {
                return;
            }
            state.activity = Activity::Checking;
            let manual = state.check_asked;
            self.emit(state);
            manual
        };
        let answer = self.ports.feed.latest();
        let mut state = self.lock();
        state.activity = Activity::Idle;
        state.check_asked = false;
        state.sign_in_check = false;
        match answer.map(|list| list.map(|list| evaluate(&list, &self.current, package))) {
            Ok(None) => {
                state.record.last_checked = Some(now);
                // An update downloaded while the account could read the
                // folder stays installable after it no longer can.
                if !state.record.downloaded {
                    set_release(&mut state.record, LauncherUpdateAnswer::Nothing, None);
                }
                state.problem = None;
            }
            Ok(Some(Ok(release))) => {
                state.record.last_checked = Some(now);
                let answer = if release.is_some() {
                    LauncherUpdateAnswer::Newer
                } else {
                    LauncherUpdateAnswer::UpToDate
                };
                set_release(&mut state.record, answer, release);
                state.problem = None;
            }
            Ok(Some(Err(_))) => {
                state.not_before = now + RETRY_AFTER;
                state.problem = Some(LauncherUpdateProblem::Check);
            }
            Err(DeliveryError::Problem {
                problem: DeliveryProblem::Busy | DeliveryProblem::AccountRefused,
                ..
            }) => {
                state.not_before = now + BUSY_RETRY_AFTER;
                state.problem = manual.then_some(LauncherUpdateProblem::Check);
            }
            Err(_) => {
                state.not_before = now + RETRY_AFTER;
                state.problem = Some(LauncherUpdateProblem::Check);
            }
        }
        self.save(&mut state);
        self.emit(state);
    }

    /// Downloads the later version found and keeps it only once verified.
    /// `control` stops it between ranges: a paused download continues from
    /// its last byte. Blocks.
    pub fn download(&self, now: u64, control: &dyn DeliveryControl) {
        let release = {
            let mut state = self.lock();
            let Some(release) = state.record.release.clone() else {
                return;
            };
            if state.activity != Activity::Idle || state.record.downloaded {
                return;
            }
            state.activity = Activity::Downloading(LauncherUpdateProgress {
                received: 0,
                total: release.size,
            });
            state.problem = None;
            self.emit(state);
            release
        };
        let _ = self.ports.store.remove_downloads(Some(&release.version));
        let folder = self.ports.store.folder(&release.version);
        let archive = DeliveryArchive {
            file_name: release.file_name.clone(),
            size: release.size,
            sha256: release.sha256.clone(),
            remote_path: Some(release.remote_path.clone()),
            complete: false,
        };
        let mut shown = 0;
        let mut progress = |_: DeliveryPhase, received: u64| {
            let percent = received.saturating_mul(100) / release.size.max(1);
            if percent != shown {
                shown = percent;
                let mut state = self.lock();
                state.activity = Activity::Downloading(LauncherUpdateProgress {
                    received: received.min(release.size),
                    total: release.size,
                });
                self.emit(state);
            }
        };
        let fetched =
            self.ports
                .transfer
                .fetch(&archive, &folder.to_string_lossy(), control, &mut progress);
        let installer = folder.join(&release.file_name);
        let verified = fetched.map(|()| self.ports.verifier.verify(&installer, &release));
        let mut state = self.lock();
        state.activity = Activity::Idle;
        let current = state.record.release.as_ref() == Some(&release);
        match verified {
            Ok(Ok(())) if current => {
                state.record.downloaded = true;
                state.download_asked = false;
            }
            Ok(Ok(())) | Err(DeliveryError::Paused | DeliveryError::Cancelled) => {}
            Ok(Err(_)) => {
                let _ = self.ports.store.remove_downloads(None);
                state.not_before = now + RETRY_AFTER;
                state.download_asked = false;
                state.problem = Some(LauncherUpdateProblem::Verify);
            }
            Err(DeliveryError::Problem { problem, .. }) => match problem {
                DeliveryProblem::Credentials
                | DeliveryProblem::SignInEnded
                | DeliveryProblem::Forbidden
                | DeliveryProblem::NotInArchive
                | DeliveryProblem::Allowance => {
                    let _ = self.ports.store.remove_downloads(None);
                    set_release(&mut state.record, LauncherUpdateAnswer::Nothing, None);
                    state.download_asked = false;
                }
                DeliveryProblem::Busy | DeliveryProblem::AccountRefused => {
                    state.not_before = now + BUSY_RETRY_AFTER;
                }
                other => {
                    state.not_before = now + RETRY_AFTER;
                    state.download_asked = false;
                    state.problem = Some(match other {
                        DeliveryProblem::DiskSpace => LauncherUpdateProblem::DiskSpace,
                        DeliveryProblem::Corrupt => LauncherUpdateProblem::Verify,
                        _ => LauncherUpdateProblem::Download,
                    });
                }
            },
            Err(DeliveryError::Persistence(_)) => {
                state.not_before = now + RETRY_AFTER;
                state.download_asked = false;
                state.problem = Some(LauncherUpdateProblem::Download);
            }
        }
        self.save(&mut state);
        self.emit(state);
    }

    /// Checks soon after start that a downloaded installer is still intact.
    pub fn recheck(&self) {
        let (release, installer) = {
            let state = self.lock();
            match (&state.record.release, state.record.downloaded) {
                (Some(release), true) => (
                    release.clone(),
                    self.ports
                        .store
                        .folder(&release.version)
                        .join(&release.file_name),
                ),
                _ => return,
            }
        };
        if self.ports.verifier.verify(&installer, &release).is_ok() {
            return;
        }
        let mut state = self.lock();
        if state.record.release.as_ref() == Some(&release) {
            state.record.downloaded = false;
            self.save(&mut state);
            self.emit(state);
        }
    }

    /// Hands the verified installer to the system, unless a game runs or a
    /// job writes files. It is verified once more right before.
    pub fn install(&self) -> Result<InstallStart, LauncherUpdateError> {
        let release = {
            let state = self.lock();
            match (&state.record.release, state.record.downloaded) {
                (Some(release), true) if is_newer(&release.version, &self.current) => {
                    release.clone()
                }
                _ => return Err(LauncherUpdateError::NotReady),
            }
        };
        if let Some(blocker) = self.ports.blockers.blocker() {
            return Err(LauncherUpdateError::Blocked(blocker));
        }
        let installer = self
            .ports
            .store
            .folder(&release.version)
            .join(&release.file_name);
        if self.ports.verifier.verify(&installer, &release).is_err() {
            let _ = self.ports.store.remove_downloads(None);
            let mut state = self.lock();
            state.record.downloaded = false;
            state.problem = Some(LauncherUpdateProblem::Verify);
            self.save(&mut state);
            self.emit(state);
            return Err(LauncherUpdateError::NotVerified);
        }
        let one_click = self.ports.player_installer.is_some()
            && self.lock().record.one_click_failed.as_deref() != Some(&release.version);
        let (opened, copy) = self.open_installer(&installer, &release, one_click);
        let mut state = self.lock();
        state.record.noticed = Some(release.version.clone());
        state.not_installed = match &opened {
            Ok(InstallStart::Declined) => Some((release.version.clone(), InstallReturn::Cancelled)),
            Err(_) => Some((release.version.clone(), InstallReturn::Failed)),
            Ok(_) => None,
        };
        if let Some(copy) = copy {
            let path = copy.path.clone();
            if let Some(earlier) = state.record.handed_out.replace(copy)
                && earlier.path != path
            {
                self.ports.store.take_back(&earlier);
            }
        }
        let result = match opened {
            Ok(start) => {
                state.problem = None;
                state.opened = start == InstallStart::Opened;
                Ok(start)
            }
            Err(detail) => {
                state.problem = Some(LauncherUpdateProblem::Install);
                if one_click {
                    state.record.one_click_failed = Some(release.version.clone());
                }
                Err(LauncherUpdateError::Install(detail))
            }
        };
        self.save(&mut state);
        self.emit(state);
        result
    }

    /// Installs the verified download in one click, or opens it for the
    /// player: from the copy the system's installer program reads instead,
    /// verified once it is there. The copy is returned for the record, so it
    /// is taken back with the download.
    fn open_installer(
        &self,
        installer: &Path,
        release: &LauncherRelease,
        one_click: bool,
    ) -> (Result<InstallStart, String>, Option<HandedOut>) {
        if one_click {
            return (self.ports.installer.open(installer, release), None);
        }
        let opener = self
            .ports
            .player_installer
            .as_ref()
            .unwrap_or(&self.ports.installer);
        let copy = match self.ports.store.hand_out(installer, release) {
            Ok(None) => return (opener.open(installer, release), None),
            Ok(Some(copy)) => copy,
            Err(detail) => return (Err(detail), None),
        };
        if self.ports.verifier.verify(&copy, release).is_err() {
            return (Err(format!("{} changed", copy.display())), None);
        }
        let handed_out = HandedOut {
            path: copy.clone(),
            size: release.size,
            sha256: release.sha256.clone(),
        };
        (opener.open(&copy, release), Some(handed_out))
    }
}

/// Takes back a copy handed out for an installer that is no longer the
/// downloaded one: replaced by another version, found changed, withdrawn,
/// or installed since.
fn take_back_stale_copy(store: &dyn LauncherUpdateStore, record: &mut LauncherUpdateRecord) {
    let Some(copy) = &record.handed_out else {
        return;
    };
    let current = record.downloaded
        && record
            .release
            .as_ref()
            .is_some_and(|release| release.sha256 == copy.sha256);
    if !current {
        store.take_back(copy);
        record.handed_out = None;
    }
}

fn set_release(
    record: &mut LauncherUpdateRecord,
    answer: LauncherUpdateAnswer,
    release: Option<LauncherRelease>,
) {
    if record.release != release {
        record.downloaded = false;
        record.one_click_failed = None;
    }
    record.answer = Some(answer);
    record.release = release;
}

fn has_extension(file_name: &str, package: LauncherPackage) -> bool {
    Path::new(file_name)
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case(package.extension()))
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    // Read past: `notes`, `pub_date`, `minimum_version` (an update is never
    // forced) and any field a later publisher adds.
    #[serde(default)]
    platforms: BTreeMap<String, Value>,
}

#[derive(Deserialize)]
struct Platform {
    /// Relative to [`RELEASES`], such as `0.1.0-alpha.10/<installer>`.
    file: String,
    size: u64,
    sha256: String,
    signature: String,
}

/// The installer `list` offers this copy, if its version is later than
/// `current`; an error when the list cannot be trusted to say so.
pub fn evaluate(
    list: &[u8],
    current: &str,
    package: LauncherPackage,
) -> Result<Option<LauncherRelease>, String> {
    let manifest: Manifest = serde_json::from_slice(list).map_err(|error| error.to_string())?;
    let version = manifest.version.trim();
    if !is_version(version) {
        return Err(format!("{version} is not a version number"));
    }
    if !is_newer(version, current) {
        return Ok(None);
    }
    let Some(entry) = manifest.platforms.get(package.platform()) else {
        return Ok(None);
    };
    let platform: Platform =
        serde_json::from_value(entry.clone()).map_err(|error| error.to_string())?;
    let parts: Vec<&str> = platform.file.split('/').collect();
    let unsafe_part = |part: &&str| {
        part.is_empty() || *part == "." || *part == ".." || part.contains(['\\', '\0', ':'])
    };
    if parts.iter().any(unsafe_part) {
        return Err(format!(
            "{} is not a file in the releases folder",
            platform.file
        ));
    }
    let file_name = parts[parts.len() - 1];
    if !safe_file_name(file_name) || !has_extension(file_name, package) {
        return Err(format!("{file_name} is not an installer for this copy"));
    }
    if platform.size == 0 || platform.size > MAX_INSTALLER {
        return Err(format!("an installer of {} bytes", platform.size));
    }
    let sha256 = platform.sha256.trim().to_ascii_lowercase();
    if sha256.len() != 64 || !sha256.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err("an installer without its SHA-256".to_owned());
    }
    let signature = platform.signature.trim();
    if signature.is_empty() {
        return Err("an installer without its signature".to_owned());
    }
    Ok(Some(LauncherRelease {
        version: version.to_owned(),
        remote_path: format!("{RELEASES}/{}", platform.file),
        file_name: file_name.to_owned(),
        size: platform.size,
        sha256,
        signature: signature.to_owned(),
    }))
}

/// A name the transfer keeps as it is on Linux and Windows.
fn safe_file_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 200
        && name.trim_start() == name
        && !name.ends_with(['.', ' '])
        && !name
            .chars()
            .any(|letter| letter.is_control() || "<>:\"/\\|?*".contains(letter))
}

#[cfg(test)]
mod tests;

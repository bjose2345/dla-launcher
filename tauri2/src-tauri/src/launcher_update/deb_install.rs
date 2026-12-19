//! The one-click install of the installed Chromium deb (ADR 0100, stage 2).
//! The rules and the privileged step are in `dla_launcher_update::deb`; this
//! is the process side: starting the runner as the launcher closes, the
//! runner's wait, `pkexec` and the start afterwards, and the entry `pkexec`
//! runs as root.

use std::{
    ffi::OsString,
    fs,
    io::Write,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
    time::Duration,
};

use dla_application::launcher_update::{InstallReturn, InstallStart, LauncherInstaller};
use dla_domain::launcher_update::LauncherRelease;
use dla_launcher_update::{
    InstallerVerifier,
    deb::{self, RunnerRequest},
};

use crate::chromium::Profile;

/// How long the runner waits for the launcher to close: it finishes the
/// pending save backups first.
const CLOSE_WAIT: Duration = Duration::from_secs(10 * 60);
/// How much of what `pkexec`, the privileged step and `apt-get` wrote the
/// runner keeps for the launcher's log.
const LOG_TAIL: usize = 16 << 10;
pub const INSTALL_LOG: &str = "updates/install.log";
const NOTIFICATIONS: &str = "org.freedesktop.Notifications";
const NOTIFICATIONS_PATH: &str = "/org/freedesktop/Notifications";
/// How long the notification server may take to answer one call.
const NOTICE_WAIT: Duration = Duration::from_secs(2);

/// Starts the runner and lets the launcher close: the runner installs once
/// the launcher has ended and starts it again.
pub struct DebInstaller {
    /// `/usr/bin/<program>`, which `pkexec` runs and the runner starts again.
    program: PathBuf,
}

impl DebInstaller {
    /// The one-click install when this program is the installed deb's, root
    /// owned, and the system has a set-user-ID `pkexec` and the package
    /// tools; `None` otherwise, and the update then opens as in stage 1.
    pub fn for_this_system() -> Option<Self> {
        let running = std::env::current_exe().ok()?.canonicalize().ok()?;
        let program = Path::new("/usr/bin").join(running.file_name()?);
        let ready = program.canonicalize().ok()? == running
            && deb::root_owned(&program)
            && deb::setuid_root(Path::new(deb::PKEXEC))
            && deb::PACKAGE_TOOLS
                .iter()
                .all(|tool| Path::new(tool).is_file());
        ready.then_some(Self { program })
    }
}

impl LauncherInstaller for DebInstaller {
    fn open(&self, installer: &Path, release: &LauncherRelease) -> Result<InstallStart, String> {
        let mut runner = Command::new(&self.program);
        runner
            .args(deb::runner_arguments(&self.program, installer, release))
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        only_standard_descriptors(&mut runner)
            .spawn()
            .map_err(|error| error.to_string())?;
        Ok(InstallStart::Replacing)
    }
}

/// Leaves `command` only its standard input, output and error. Chromium opens
/// many descriptors without close-on-exec; the runner and the launcher it
/// starts again would otherwise keep the old version's files, its DevTools
/// socket and Chromium's sockets open for as long as they run.
fn only_standard_descriptors(command: &mut Command) -> &mut Command {
    // SAFETY: close_range is a system call, async-signal-safe, and touches no
    // Rust state. It marks the descriptors rather than closing them, so the
    // standard library's pipe that reports a failed exec still works. A
    // kernel before 5.11 refuses the flag, and the child then keeps them.
    unsafe {
        command.pre_exec(|| {
            libc::close_range(
                3,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC as libc::c_int,
            );
            Ok(())
        })
    }
}

/// The runner: waits until the launcher that started it has ended, has
/// `pkexec` run the privileged step on the download, keeps what they wrote
/// in `<app data>/updates/install.log`, and starts the launcher again, which
/// is the new version once installed. Holding the profile's lock meanwhile
/// keeps any other start of the launcher waiting. Never returns.
pub fn finish(request: RunnerRequest, profile: &Profile, data: &Path) -> ! {
    let Some(lock) = profile.lock_once_closed(CLOSE_WAIT) else {
        eprintln!("DLA Launcher did not close, so its update was not installed");
        std::process::exit(1);
    };
    let notice = InstallingNotice::show();
    let (why, log) = install_through_pkexec(&request);
    notice.close();
    write_log(&data.join(INSTALL_LOG), &log);
    drop(lock);
    let mut start = Command::new(&request.program);
    if let Some(why) = why {
        start.arg(deb::return_argument(why));
    }
    start
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let started = only_standard_descriptors(&mut start).spawn();
    std::process::exit(i32::from(started.is_err()));
}

/// "Installing update…" on the desktop while the launcher window is gone.
/// Shown from a thread of its own, so a session bus or notification server
/// that fails or hangs never holds the install up.
struct InstallingNotice(mpsc::Receiver<(zbus::blocking::Connection, u32)>);

impl InstallingNotice {
    fn show() -> Self {
        let text = installing_text(&system_language());
        let (shown, notice) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(answer) = notify(text) {
                let _ = shown.send(answer);
            }
        });
        Self(notice)
    }

    /// Waits for the notice at most [`NOTICE_WAIT`]: an install refused at
    /// once can end before the server has answered, and the notice does not
    /// expire by itself.
    fn close(self) {
        if let Ok((bus, id)) = self.0.recv_timeout(NOTICE_WAIT) {
            let _ = bus.call_method(
                Some(NOTIFICATIONS),
                NOTIFICATIONS_PATH,
                Some(NOTIFICATIONS),
                "CloseNotification",
                &(id,),
            );
        }
    }
}

fn notify(text: &str) -> zbus::Result<(zbus::blocking::Connection, u32)> {
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(NOTICE_WAIT)
        .build()?;
    let hints = std::collections::HashMap::<&str, zbus::zvariant::Value<'_>>::new();
    let reply = bus.call_method(
        Some(NOTIFICATIONS),
        NOTIFICATIONS_PATH,
        Some(NOTIFICATIONS),
        "Notify",
        &(
            "DLA Launcher",
            0_u32,
            "dla-launcher",
            text,
            "",
            Vec::<&str>::new(),
            hints,
            0_i32,
        ),
    )?;
    let id = reply.body().deserialize::<u32>()?;
    Ok((bus, id))
}

/// The language the polkit password box beside the notice speaks: the
/// launcher's own choice lives in its Chromium profile, out of the runner's
/// reach.
fn system_language() -> String {
    ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn installing_text(language: &str) -> &'static str {
    match language.get(..2) {
        Some("de") => "Update wird installiert…",
        Some("es") => "Instalando la actualización…",
        Some("fr") => "Installation de la mise à jour…",
        Some("it") => "Installazione dell’aggiornamento…",
        Some("ja") => "アップデートをインストール中…",
        Some("pt") => "A instalar a atualização…",
        Some("ru") => "Установка обновления…",
        _ => "Installing update…",
    }
}

fn install_through_pkexec(request: &RunnerRequest) -> (Option<InstallReturn>, Vec<u8>) {
    if !deb::root_owned(&request.program) {
        return (
            Some(InstallReturn::Failed),
            b"the program is not root owned\n".to_vec(),
        );
    }
    let input = match deb::open_download(&request.installer) {
        Ok(input) => input,
        Err(error) => return (Some(InstallReturn::Failed), error.to_string().into_bytes()),
    };
    let output = Command::new(deb::PKEXEC)
        .arg(&request.program)
        .arg(deb::INSTALL_MODE)
        .args(deb::request_arguments(&request.release))
        .stdin(input)
        .output();
    match output {
        Ok(output) => {
            let mut log = format!("pkexec: {}\n", status_text(output.status)).into_bytes();
            log.extend_from_slice(tail(&output.stdout));
            log.extend_from_slice(tail(&output.stderr));
            (deb::pkexec_return(output.status.code()), log)
        }
        Err(error) => (Some(InstallReturn::Failed), error.to_string().into_bytes()),
    }
}

fn status_text(status: ExitStatus) -> String {
    status
        .code()
        .map_or_else(|| status.to_string(), |code| format!("exit code {code}"))
}

fn tail(bytes: &[u8]) -> &[u8] {
    &bytes[bytes.len().saturating_sub(LOG_TAIL)..]
}

fn write_log(path: &Path, log: &[u8]) {
    let write = || -> std::io::Result<()> {
        if let Some(folder) = path.parent() {
            fs::create_dir_all(folder)?;
        }
        fs::File::create(path)?.write_all(log)
    };
    if let Err(error) = write() {
        eprintln!("DLA Launcher could not keep its update log: {error}");
    }
}

/// What the runner kept of the last install, for the launcher's log.
pub fn read_log(data: &Path) -> String {
    fs::read(data.join(INSTALL_LOG))
        .map(|log| String::from_utf8_lossy(tail(&log)).into_owned())
        .unwrap_or_default()
}

/// The privileged step, when this start is the one `pkexec` runs as root:
/// ends the process with the step's exit code. Decided before anything of
/// CEF runs, as this program also serves CEF's helper processes.
pub fn install_as_root_if_asked() {
    let arguments: Vec<OsString> = std::env::args_os().collect();
    if arguments
        .get(1)
        .is_none_or(|mode| mode != deb::INSTALL_MODE)
    {
        return;
    }
    std::process::exit(install_as_root(&arguments[2..]));
}

fn install_as_root(arguments: &[OsString]) -> i32 {
    let Some(release) = deb::parse_request(arguments) else {
        eprintln!("DLA Launcher update: unexpected arguments");
        return deb::Refusal::Usage.exit_code();
    };
    let program = match std::env::current_exe() {
        Ok(program) => program,
        Err(error) => {
            let refusal = deb::Refusal::NotPackaged(error.to_string());
            eprintln!("DLA Launcher update not installed: {refusal:?}");
            return refusal.exit_code();
        }
    };
    let verifier = InstallerVerifier::new(super::embedded_key());
    let installed = deb::install(
        &mut std::io::stdin().lock(),
        &release,
        &program,
        &verifier,
        &deb::Dpkg,
        Path::new(deb::ROOT_WORK),
    );
    match installed {
        Ok(fields) => {
            eprintln!(
                "DLA Launcher update installed: {} {}",
                fields.package, fields.version
            );
            0
        }
        Err(refusal) => {
            eprintln!("DLA Launcher update not installed: {refusal:?}");
            refusal.exit_code()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_installing_in_the_systems_language() {
        for (language, text) in [
            ("de_DE.UTF-8", "Update wird installiert…"),
            ("ja_JP.UTF-8", "アップデートをインストール中…"),
            ("pt_BR.UTF-8", "A instalar a atualização…"),
            ("fr:en", "Installation de la mise à jour…"),
            ("C.UTF-8", "Installing update…"),
            ("", "Installing update…"),
        ] {
            assert_eq!(installing_text(language), text, "{language}");
        }
    }
}

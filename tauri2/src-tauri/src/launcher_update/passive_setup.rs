//! The one-click install of the per-machine NSIS setup (ADR 0100, stage 2):
//! the setup's own passive update with a restart, `/P /R /UPDATE`, started
//! through the shell so Windows shows its administrator prompt.

use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    os::windows::{ffi::OsStrExt, fs::OpenOptionsExt},
    path::Path,
    sync::Arc,
};

use dla_application::launcher_update::{
    InstallStart, LauncherInstaller, LauncherInstallerVerifier,
};
use dla_domain::launcher_update::LauncherRelease;
use windows_sys::Win32::{
    Foundation::{CloseHandle, ERROR_CANCELLED, GetLastError},
    UI::{
        Shell::{
            SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW,
            ShellExecuteExW,
        },
        WindowsAndMessaging::SW_SHOWNORMAL,
    },
};

/// `FILE_SHARE_READ`: others may read the file, never write, rename or
/// delete it, while this handle is open.
const SHARE_READ_ONLY: u32 = 0x1;
/// Passive (a progress window, no questions), an update of the installed
/// copy, and the launcher started again as the member afterwards.
const PASSIVE_UPDATE: &str = "/P /R /UPDATE";

pub struct PassiveSetup {
    pub verifier: Arc<dyn LauncherInstallerVerifier>,
}

impl LauncherInstaller for PassiveSetup {
    /// The setup is held open so that no one can change, rename or delete it,
    /// verified again through that hold, and started. The installer replaces
    /// the launcher's files, so the launcher closes; a declined prompt leaves
    /// it as it is.
    fn open(&self, installer: &Path, release: &LauncherRelease) -> Result<InstallStart, String> {
        let held = hold(installer).map_err(|error| error.to_string())?;
        if let Err(failure) = self.verifier.verify(installer, release) {
            return Err(format!(
                "{} did not verify again: {failure:?}",
                installer.display()
            ));
        }
        let started = start_elevated(installer, PASSIVE_UPDATE);
        if started == Ok(InstallStart::Replacing) {
            // An NSIS setup reads its packed files from its own file once
            // it runs, so the hold lasts until the launcher has closed.
            std::mem::forget(held);
        }
        started
    }
}

fn hold(installer: &Path) -> std::io::Result<File> {
    OpenOptions::new()
        .read(true)
        .share_mode(SHARE_READ_ONLY)
        .open(installer)
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain(std::iter::once(0)).collect()
}

/// Through the shell, as only the shell shows the administrator prompt the
/// per-machine setup asks for. Returns once the setup's process exists.
fn start_elevated(program: &Path, parameters: &str) -> Result<InstallStart, String> {
    let file = wide(program.as_os_str());
    let parameters = wide(OsStr::new(parameters));
    // SAFETY: an all-zero SHELLEXECUTEINFOW is its documented empty value;
    // the strings outlive the call, and the process handle it returns is
    // closed here.
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
        info.lpFile = file.as_ptr();
        info.lpParameters = parameters.as_ptr();
        info.nShow = SW_SHOWNORMAL;
        if ShellExecuteExW(&mut info) == 0 {
            let error = GetLastError();
            return if error == ERROR_CANCELLED {
                Ok(InstallStart::Declined)
            } else {
                Err(std::io::Error::from_raw_os_error(error as i32).to_string())
            };
        }
        if !info.hProcess.is_null() {
            CloseHandle(info.hProcess);
        }
    }
    Ok(InstallStart::Replacing)
}

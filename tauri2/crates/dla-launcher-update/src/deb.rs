//! The one-click install of the Chromium deb (ADR 0100, stage 2).
//!
//! Three processes take part. The launcher starts a runner of its own
//! program ([`RUNNER_MODE`]) and closes. The runner waits until the launcher
//! has ended, then asks `pkexec` to run the installed program as root in
//! [`INSTALL_MODE`] with the downloaded deb as its standard input, and
//! afterwards starts the launcher again, with [`RESULT_ARGUMENT`] when the
//! new version is not the one installed.
//!
//! The privileged step trusts nothing the member's processes give it: it
//! copies the bytes into a folder only root can write, checks that copy's
//! size, SHA-256 and signature against the key built into the program, reads
//! the package's name, version and architecture from the copy, compares them
//! with the package that installed the running program, and installs that
//! copy with `apt-get`. Only a signed, newer release of the same package can
//! ever be installed this way, whoever starts it.

use std::{
    ffi::OsString,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use dla_application::launcher_update::{InstallReturn, LauncherInstallerVerifier, VerifyFailure};
use dla_domain::launcher_update::{LauncherRelease, is_newer, is_version};

/// The first argument of the privileged step; the polkit policy shipped in
/// the deb names the program and this argument.
pub const INSTALL_MODE: &str = "--install-launcher-update";
/// The first argument of the runner the launcher leaves behind as it closes.
pub const RUNNER_MODE: &str = "--finish-launcher-update";
/// Given to the launcher the runner starts again when the update was not
/// installed.
pub const RESULT_ARGUMENT: &str = "--launcher-update-result=";
pub const PKEXEC: &str = "/usr/bin/pkexec";
const APT_GET: &str = "/usr/bin/apt-get";
const DPKG_DEB: &str = "/usr/bin/dpkg-deb";
const DPKG_QUERY: &str = "/usr/bin/dpkg-query";
/// The tools the privileged step needs, beside `pkexec` to reach it.
pub const PACKAGE_TOOLS: [&str; 3] = [APT_GET, DPKG_DEB, DPKG_QUERY];
/// Where the privileged step keeps its copy: a folder only root can write.
pub const ROOT_WORK: &str = "/var/cache";
/// `pkexec`'s exit code when the player dismissed the password box.
const PKEXEC_DISMISSED: i32 = 126;
const MAX_INSTALLER: u64 = 2 << 30;
const COPY_NAME: &str = "update.deb";
const READ: usize = 1 << 20;
const SAFE_PATH: &str = "/usr/sbin:/usr/bin:/sbin:/bin";

/// The fields the privileged step is given after [`INSTALL_MODE`]: the
/// release's version, size, SHA-256 and signature.
pub fn request_arguments(release: &LauncherRelease) -> [String; 4] {
    [
        release.version.clone(),
        release.size.to_string(),
        release.sha256.clone(),
        release.signature.clone(),
    ]
}

/// The release [`request_arguments`] describe, or `None` for anything else,
/// such as another number of arguments or one that could be read as an
/// option.
pub fn parse_request(arguments: &[OsString]) -> Option<LauncherRelease> {
    let [version, size, sha256, signature] = arguments else {
        return None;
    };
    let (version, size, sha256, signature) = (
        plain(version)?,
        plain(size)?,
        plain(sha256)?,
        plain(signature)?,
    );
    let size = size
        .parse::<u64>()
        .ok()
        .filter(|size| (1..=MAX_INSTALLER).contains(size))?;
    let hex = |text: &str| {
        text.len() == 64
            && text
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    };
    let base64 = |text: &str| {
        text.bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"+/=".contains(&byte))
    };
    (is_version(version) && version.trim() == version && hex(sha256) && base64(signature)).then(
        || LauncherRelease {
            version: version.to_owned(),
            remote_path: String::new(),
            file_name: COPY_NAME.to_owned(),
            size,
            sha256: sha256.to_owned(),
            signature: signature.to_owned(),
        },
    )
}

/// An argument that is text and cannot be read as an option.
fn plain(argument: &OsString) -> Option<&str> {
    argument
        .to_str()
        .filter(|text| !text.is_empty() && !text.starts_with('-'))
}

/// What the runner is given after [`RUNNER_MODE`].
pub fn runner_arguments(
    program: &Path,
    installer: &Path,
    release: &LauncherRelease,
) -> Vec<OsString> {
    let mut arguments = vec![
        OsString::from(RUNNER_MODE),
        program.as_os_str().to_owned(),
        installer.as_os_str().to_owned(),
    ];
    arguments.extend(request_arguments(release).map(OsString::from));
    arguments
}

/// The runner's work: the installed program to run as root and to start
/// again, the verified download, and its release.
#[derive(Debug, Eq, PartialEq)]
pub struct RunnerRequest {
    pub program: PathBuf,
    pub installer: PathBuf,
    pub release: LauncherRelease,
}

/// The runner's request from its whole command line, when this start is
/// the runner.
pub fn parse_runner(arguments: &[OsString]) -> Option<RunnerRequest> {
    let [_, mode, program, installer, request @ ..] = arguments else {
        return None;
    };
    if mode != RUNNER_MODE {
        return None;
    }
    let (program, installer) = (PathBuf::from(program), PathBuf::from(installer));
    if !program.is_absolute() || !installer.is_absolute() {
        return None;
    }
    Some(RunnerRequest {
        program,
        installer,
        release: parse_request(request)?,
    })
}

/// What `pkexec`'s exit code says: `None` when the update was installed.
pub fn pkexec_return(code: Option<i32>) -> Option<InstallReturn> {
    match code {
        Some(0) => None,
        Some(PKEXEC_DISMISSED) => Some(InstallReturn::Cancelled),
        _ => Some(InstallReturn::Failed),
    }
}

pub fn return_argument(why: InstallReturn) -> String {
    let name = match why {
        InstallReturn::Cancelled => "cancelled",
        InstallReturn::Failed => "failed",
    };
    format!("{RESULT_ARGUMENT}{name}")
}

/// The return [`return_argument`] gave this start, if any.
pub fn parse_return(arguments: &[OsString]) -> Option<InstallReturn> {
    arguments.iter().find_map(|argument| {
        match argument.to_str()?.strip_prefix(RESULT_ARGUMENT)? {
            "cancelled" => Some(InstallReturn::Cancelled),
            "failed" => Some(InstallReturn::Failed),
            _ => None,
        }
    })
}

/// Whether `path`, the file it resolves to and every folder above it belong
/// to root and no one else may write them: what `pkexec` runs as root must
/// not be a file the member can change.
pub fn root_owned(path: &Path) -> bool {
    let Ok(resolved) = path.canonicalize() else {
        return false;
    };
    resolved.ancestors().all(|part| {
        fs::symlink_metadata(part)
            .is_ok_and(|metadata| metadata.uid() == 0 && metadata.mode() & 0o022 == 0)
    })
}

/// Whether `path` is a set-user-ID program of root, as `pkexec` must be.
pub fn setuid_root(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| {
        metadata.is_file() && metadata.uid() == 0 && metadata.mode() & 0o4000 != 0
    })
}

/// A package's name, version and architecture.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PackageFields {
    pub package: String,
    pub version: String,
    pub architecture: String,
}

/// The system's package tools, as root.
pub trait PackageSystem {
    /// The installed package that holds `program`.
    fn owner(&self, program: &Path) -> Result<String, String>;
    /// That package as installed.
    fn installed(&self, package: &str) -> Result<PackageFields, String>;
    /// What the package file `deb` says it is.
    fn read(&self, deb: &Path) -> Result<PackageFields, String>;
    /// Installs `deb` with the dependencies it names.
    fn install(&self, deb: &Path) -> Result<(), String>;
}

/// Why the privileged step installed nothing, with its exit code. None is
/// 126 or 127, which `pkexec` keeps for itself.
#[derive(Debug, Eq, PartialEq)]
pub enum Refusal {
    Usage,
    /// The running program is not an installed package's.
    NotPackaged(String),
    Copy(String),
    NotVerified(VerifyFailure),
    /// Another package, or another architecture.
    NotOurs(PackageFields),
    NotNewer {
        offered: String,
        installed: String,
    },
    Install(String),
}

impl Refusal {
    pub fn exit_code(&self) -> i32 {
        match self {
            Self::Usage => 2,
            Self::NotPackaged(_) => 3,
            Self::Copy(_) => 4,
            Self::NotVerified(_) => 5,
            Self::NotOurs(_) => 6,
            Self::NotNewer { .. } => 7,
            Self::Install(_) => 8,
        }
    }
}

/// The privileged step: reads the installer from `input`, keeps it only in a
/// new folder below `work` that only this user (root) can write, and
/// installs that copy once it is verified and is a newer release of the
/// package that holds `program`. The folder goes afterwards, whatever the
/// outcome. Returns what was installed.
pub fn install(
    input: &mut dyn Read,
    release: &LauncherRelease,
    program: &Path,
    verifier: &dyn LauncherInstallerVerifier,
    system: &dyn PackageSystem,
    work: &Path,
) -> Result<PackageFields, Refusal> {
    let package = system.owner(program).map_err(Refusal::NotPackaged)?;
    let installed = system.installed(&package).map_err(Refusal::NotPackaged)?;
    if !is_newer(&release.version, &installed.version) {
        return Err(Refusal::NotNewer {
            offered: release.version.clone(),
            installed: installed.version,
        });
    }
    let folder = WorkFolder::create(work).map_err(|error| Refusal::Copy(error.to_string()))?;
    let copy = folder.path.join(COPY_NAME);
    copy_exactly(input, &copy, release.size).map_err(|error| Refusal::Copy(error.to_string()))?;
    verifier
        .verify(&copy, release)
        .map_err(Refusal::NotVerified)?;
    let offered = system.read(&copy).map_err(Refusal::Copy)?;
    if offered.package != installed.package || offered.architecture != installed.architecture {
        return Err(Refusal::NotOurs(offered));
    }
    if offered.version != release.version || !is_newer(&offered.version, &installed.version) {
        return Err(Refusal::NotNewer {
            offered: offered.version,
            installed: installed.version,
        });
    }
    system.install(&copy).map_err(Refusal::Install)?;
    Ok(offered)
}

/// A folder of this process, removed with everything in it when dropped.
struct WorkFolder {
    path: PathBuf,
}

impl WorkFolder {
    /// A new folder below `parent`. Both must belong to this user or root,
    /// and only their owner may write them, so no other account can replace
    /// the copy kept there between its check and its install.
    fn create(parent: &Path) -> io::Result<Self> {
        let refused = |what: &str| io::Error::other(format!("{what} can be written by others"));
        for number in 0..100u32 {
            let path = parent.join(format!(
                "dla-launcher-update.{}.{number}",
                std::process::id()
            ));
            match DirBuilder::new().mode(0o755).create(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
            let folder = Self { path };
            // Readable by apt's own download user, whatever the umask.
            fs::set_permissions(&folder.path, fs::Permissions::from_mode(0o755))?;
            let own = fs::symlink_metadata(&folder.path)?;
            let above = fs::symlink_metadata(parent)?;
            if !own.is_dir() || own.mode() & 0o022 != 0 {
                return Err(refused("the work folder"));
            }
            if !above.is_dir()
                || above.mode() & 0o022 != 0
                || ![0, own.uid()].contains(&above.uid())
            {
                return Err(refused("the folder above the work folder"));
            }
            return Ok(folder);
        }
        Err(io::Error::other("no free name for a work folder"))
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// Copies exactly `size` bytes of `input` into the new file `target`, and
/// refuses an input that is shorter or longer.
fn copy_exactly(input: &mut dyn Read, target: &Path, size: u64) -> io::Result<()> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .open(target)?;
    let mut buffer = vec![0; READ];
    let mut copied: u64 = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            break;
        }
        copied += count as u64;
        if copied > size {
            return Err(io::Error::other(
                "the installer is longer than its release says",
            ));
        }
        file.write_all(&buffer[..count])?;
    }
    if copied != size {
        return Err(io::Error::other(
            "the installer is shorter than its release says",
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.sync_all()
}

/// `dpkg-query`, `dpkg-deb` and `apt-get` by their full paths, with a
/// fixed environment.
pub struct Dpkg;

fn tool(program: &str) -> Command {
    let mut command = Command::new(program);
    command
        .env_clear()
        .env("PATH", SAFE_PATH)
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::null());
    command
}

fn answer(command: &mut Command) -> Result<String, String> {
    let output = command.output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

const FIELDS: &str = "${Package}\t${Version}\t${Architecture}\n";

/// The one package `dpkg-query --search` names for exactly `program`.
fn parse_owner(listing: &str, program: &Path) -> Result<String, String> {
    let program = program.to_string_lossy();
    let mut owners = listing.lines().filter_map(|line| {
        let (packages, path) = line.split_once(": ")?;
        (path == program && !packages.starts_with("diversion by")).then_some(packages)
    });
    let packages = owners
        .next()
        .ok_or_else(|| format!("no package holds {program}"))?;
    let [package] = packages.split(", ").collect::<Vec<_>>()[..] else {
        return Err(format!("{packages} hold {program}"));
    };
    let package = package.split(':').next().unwrap_or_default();
    valid_package_name(package)
        .then(|| package.to_owned())
        .ok_or_else(|| format!("{package} is not a package name"))
}

fn parse_fields(line: &str) -> Result<PackageFields, String> {
    let line = line.trim_end_matches('\n');
    let [package, version, architecture] = line.split('\t').collect::<Vec<_>>()[..] else {
        return Err(format!("unexpected package fields: {line}"));
    };
    Ok(PackageFields {
        package: package.to_owned(),
        version: version.to_owned(),
        architecture: architecture.to_owned(),
    })
}

fn valid_package_name(name: &str) -> bool {
    name.len() >= 2
        && name.starts_with(|letter: char| letter.is_ascii_lowercase() || letter.is_ascii_digit())
        && name.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"+-.".contains(&byte)
        })
}

impl PackageSystem for Dpkg {
    fn owner(&self, program: &Path) -> Result<String, String> {
        let listing = answer(tool(DPKG_QUERY).arg("--search").arg(program))?;
        parse_owner(&listing, program)
    }

    fn installed(&self, package: &str) -> Result<PackageFields, String> {
        let status = answer(
            tool(DPKG_QUERY)
                .arg("--show")
                .arg("--showformat=${db:Status-Status}\n")
                .arg(package),
        )?;
        if status.trim() != "installed" {
            return Err(format!("{package} is {}", status.trim()));
        }
        parse_fields(&answer(
            tool(DPKG_QUERY)
                .arg("--show")
                .arg(format!("--showformat={FIELDS}"))
                .arg(package),
        )?)
    }

    fn read(&self, deb: &Path) -> Result<PackageFields, String> {
        parse_fields(&answer(
            tool(DPKG_DEB)
                .arg("--show")
                .arg(format!("--showformat={FIELDS}"))
                .arg(deb),
        )?)
    }

    /// With the system's package lists as they are, and once more after
    /// refreshing them when that fails, as a dependency the new version adds
    /// may be missing from old lists. Never removes a package, and waits up
    /// to two minutes for another package tool to finish.
    fn install(&self, deb: &Path) -> Result<(), String> {
        let install = || {
            tool(APT_GET)
                .args([
                    "install",
                    "--yes",
                    "--no-remove",
                    "-o",
                    "DPkg::Lock::Timeout=120",
                    "-o",
                    "Dpkg::Options::=--force-confdef",
                    "-o",
                    "Dpkg::Options::=--force-confold",
                ])
                .arg(deb)
                .status()
                .map_err(|error| error.to_string())
        };
        if install()?.success() {
            return Ok(());
        }
        let _ = tool(APT_GET)
            .args(["update", "-o", "DPkg::Lock::Timeout=120"])
            .status();
        let status = install()?;
        status
            .success()
            .then_some(())
            .ok_or_else(|| format!("apt-get install ended with {status}"))
    }
}

/// Opens the verified download for the runner to hand to the privileged
/// step as its standard input, refusing anything but a plain file.
pub fn open_download(installer: &Path) -> io::Result<File> {
    let file = File::open(installer)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other(format!(
            "{} is not a file",
            installer.display()
        )));
    }
    Ok(file)
}

#[cfg(test)]
mod tests;

use std::{
    cell::RefCell,
    fs,
    io::Cursor,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use super::*;
use crate::{InstallerVerifier, test_signer::Signer};

const PROGRAM: &str = "/usr/share/dla-launcher/dla-launcher";

fn release(data: &[u8], signature: String) -> LauncherRelease {
    LauncherRelease {
        version: "0.1.0-alpha.10".into(),
        remote_path: String::new(),
        file_name: COPY_NAME.into(),
        size: data.len() as u64,
        sha256: hex::encode(Sha256::digest(data)),
        signature,
    }
}

fn fields(package: &str, version: &str) -> PackageFields {
    PackageFields {
        package: package.into(),
        version: version.into(),
        architecture: "amd64".into(),
    }
}

/// A package system with `dla-launcher-chromium` 0.1.0-alpha.9 installed,
/// whose package files say what `offered` says.
struct Packages {
    owner: Result<String, String>,
    installed: PackageFields,
    offered: PackageFields,
    install_result: Result<(), String>,
    /// Each install: the file's path and its bytes at that moment.
    installs: RefCell<Vec<(PathBuf, Vec<u8>)>>,
    /// The permissions of the file and of its folder at that moment.
    modes: RefCell<Vec<(u32, u32)>>,
    /// Runs as the install starts, as another process could.
    meanwhile: Box<dyn Fn()>,
}

impl Default for Packages {
    fn default() -> Self {
        Self {
            owner: Ok("dla-launcher-chromium".into()),
            installed: fields("dla-launcher-chromium", "0.1.0-alpha.9"),
            offered: fields("dla-launcher-chromium", "0.1.0-alpha.10"),
            install_result: Ok(()),
            installs: RefCell::default(),
            modes: RefCell::default(),
            meanwhile: Box::new(|| {}),
        }
    }
}

impl PackageSystem for Packages {
    fn owner(&self, program: &Path) -> Result<String, String> {
        assert_eq!(program, Path::new(PROGRAM));
        self.owner.clone()
    }

    fn installed(&self, package: &str) -> Result<PackageFields, String> {
        assert_eq!(package, "dla-launcher-chromium");
        Ok(self.installed.clone())
    }

    fn read(&self, deb: &Path) -> Result<PackageFields, String> {
        assert!(deb.is_file());
        Ok(self.offered.clone())
    }

    fn install(&self, deb: &Path) -> Result<(), String> {
        (self.meanwhile)();
        let mode = |path: &Path| fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777;
        self.modes
            .borrow_mut()
            .push((mode(deb), mode(deb.parent().unwrap())));
        self.installs
            .borrow_mut()
            .push((deb.to_path_buf(), fs::read(deb).unwrap()));
        self.install_result.clone()
    }
}

struct Case {
    signer: Signer,
    data: Vec<u8>,
    work: tempfile::TempDir,
}

impl Case {
    fn new() -> Self {
        Self {
            signer: Signer::new(),
            data: b"!<arch>\ndebian-binary the new launcher".repeat(1000),
            work: tempfile::tempdir().unwrap(),
        }
    }

    fn release(&self) -> LauncherRelease {
        release(&self.data, self.signer.sign(&self.data))
    }

    fn run(
        &self,
        input: &[u8],
        release: &LauncherRelease,
        packages: &Packages,
    ) -> Result<PackageFields, Refusal> {
        let verifier = InstallerVerifier::new(Some(&self.signer.public_key()));
        install(
            &mut Cursor::new(input.to_vec()),
            release,
            Path::new(PROGRAM),
            &verifier,
            packages,
            self.work.path(),
        )
    }

    fn left_behind(&self) -> usize {
        fs::read_dir(self.work.path()).unwrap().count()
    }
}

#[test]
fn installs_its_own_verified_copy_of_a_newer_release_of_the_same_package() {
    let case = Case::new();
    let packages = Packages::default();
    let installed = case.run(&case.data, &case.release(), &packages).unwrap();
    assert_eq!(installed, fields("dla-launcher-chromium", "0.1.0-alpha.10"));
    let installs = packages.installs.borrow();
    let [(path, bytes)] = &installs[..] else {
        panic!("one install, not {}", installs.len());
    };
    assert!(path.starts_with(case.work.path()));
    assert_eq!(path.file_name().unwrap(), COPY_NAME);
    assert_eq!(bytes, &case.data);
    assert_eq!(
        case.left_behind(),
        0,
        "the copy and its folder go afterwards"
    );
}

#[test]
fn the_copy_is_out_of_reach_of_the_members_processes() {
    let case = Case::new();
    let source_folder = tempfile::tempdir().unwrap();
    let source = source_folder.path().join("download.deb");
    fs::write(&source, &case.data).unwrap();
    let swap = source.clone();
    let packages = Packages {
        meanwhile: Box::new(move || {
            fs::write(&swap, b"something else, swapped in after the check").unwrap();
        }),
        ..Packages::default()
    };
    let verifier = InstallerVerifier::new(Some(&case.signer.public_key()));
    let mut input = File::open(&source).unwrap();
    let work = case.work.path();
    let result = install(
        &mut input,
        &case.release(),
        Path::new(PROGRAM),
        &verifier,
        &packages,
        work,
    );
    assert!(result.is_ok());
    let installs = packages.installs.borrow();
    assert_eq!(installs[0].1, case.data, "the verified bytes, not the swap");
    assert_ne!(installs[0].0, source);

    assert!(!installs[0].0.parent().unwrap().exists());
}

#[test]
fn keeps_the_copy_in_a_folder_only_its_owner_can_write() {
    let case = Case::new();
    let packages = Packages::default();
    assert!(case.run(&case.data, &case.release(), &packages).is_ok());
    assert_eq!(*packages.modes.borrow(), vec![(0o644, 0o755)]);

    for open in [0o777, 0o775, 0o757] {
        fs::set_permissions(case.work.path(), fs::Permissions::from_mode(open)).unwrap();
        let packages = Packages::default();
        let refused = case.run(&case.data, &case.release(), &packages);
        assert!(
            matches!(refused, Err(Refusal::Copy(_))),
            "{open:o}: {refused:?}"
        );
        assert!(packages.installs.borrow().is_empty());
    }
    fs::set_permissions(case.work.path(), fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(case.left_behind(), 0);
}

#[test]
fn refuses_a_wrong_signature() {
    let case = Case::new();
    let other = Signer::new();
    let packages = Packages::default();
    let foreign = release(&case.data, other.sign(&case.data));
    assert_eq!(
        case.run(&case.data, &foreign, &packages),
        Err(Refusal::NotVerified(VerifyFailure::Signature))
    );
    let of_other_bytes = release(&case.data, case.signer.sign(b"another file"));
    assert_eq!(
        case.run(&case.data, &of_other_bytes, &packages),
        Err(Refusal::NotVerified(VerifyFailure::Signature))
    );
    assert!(packages.installs.borrow().is_empty());
    assert_eq!(case.left_behind(), 0);
}

#[test]
fn refuses_a_changed_file() {
    let case = Case::new();
    let packages = Packages::default();
    let mut changed = case.data.clone();
    changed[100] ^= 1;
    assert_eq!(
        case.run(&changed, &case.release(), &packages),
        Err(Refusal::NotVerified(VerifyFailure::Contents))
    );
    let wrong_hash = LauncherRelease {
        sha256: "0".repeat(64),
        ..case.release()
    };
    assert_eq!(
        case.run(&case.data, &wrong_hash, &packages),
        Err(Refusal::NotVerified(VerifyFailure::Contents))
    );
    assert!(packages.installs.borrow().is_empty());
}

#[test]
fn refuses_a_wrong_size() {
    let case = Case::new();
    let packages = Packages::default();
    let shorter = &case.data[..case.data.len() - 1];
    assert!(matches!(
        case.run(shorter, &case.release(), &packages),
        Err(Refusal::Copy(_))
    ));
    let mut longer = case.data.clone();
    longer.push(0);
    assert!(matches!(
        case.run(&longer, &case.release(), &packages),
        Err(Refusal::Copy(_))
    ));
    let larger = LauncherRelease {
        size: case.data.len() as u64 + 1,
        ..case.release()
    };
    assert!(matches!(
        case.run(&case.data, &larger, &packages),
        Err(Refusal::Copy(_))
    ));
    assert!(packages.installs.borrow().is_empty());
    assert_eq!(case.left_behind(), 0);
}

#[test]
fn refuses_an_older_or_the_same_version() {
    let case = Case::new();
    for installed in ["0.1.0-alpha.10", "0.1.0-alpha.11", "0.1.0"] {
        let packages = Packages {
            installed: fields("dla-launcher-chromium", installed),
            ..Packages::default()
        };
        assert!(
            matches!(
                case.run(&case.data, &case.release(), &packages),
                Err(Refusal::NotNewer { .. })
            ),
            "over {installed}"
        );
        assert!(packages.installs.borrow().is_empty());
    }

    for inside in ["0.1.0-alpha.8", "0.1.0-alpha.9", "0.1.0-alpha.11"] {
        let packages = Packages {
            offered: fields("dla-launcher-chromium", inside),
            ..Packages::default()
        };
        assert!(
            matches!(
                case.run(&case.data, &case.release(), &packages),
                Err(Refusal::NotNewer { .. })
            ),
            "a signed file whose package says {inside}"
        );
        assert!(packages.installs.borrow().is_empty());
    }
}

#[test]
fn refuses_another_package_or_architecture() {
    let case = Case::new();
    let other_package = Packages {
        offered: fields("dla-launcher", "0.1.0-alpha.10"),
        ..Packages::default()
    };
    assert_eq!(
        case.run(&case.data, &case.release(), &other_package),
        Err(Refusal::NotOurs(fields("dla-launcher", "0.1.0-alpha.10")))
    );
    let other_architecture = Packages {
        offered: PackageFields {
            architecture: "arm64".into(),
            ..fields("dla-launcher-chromium", "0.1.0-alpha.10")
        },
        ..Packages::default()
    };
    assert!(matches!(
        case.run(&case.data, &case.release(), &other_architecture),
        Err(Refusal::NotOurs(_))
    ));
    let not_packaged = Packages {
        owner: Err("no package holds it".into()),
        ..Packages::default()
    };
    assert!(matches!(
        case.run(&case.data, &case.release(), &not_packaged),
        Err(Refusal::NotPackaged(_))
    ));
    for packages in [other_package, other_architecture, not_packaged] {
        assert!(packages.installs.borrow().is_empty());
    }
}

#[test]
fn a_failed_install_says_so_and_leaves_nothing() {
    let case = Case::new();
    let packages = Packages {
        install_result: Err("apt-get install ended with exit status: 100".into()),
        ..Packages::default()
    };
    let refused = case
        .run(&case.data, &case.release(), &packages)
        .unwrap_err();
    assert_eq!(refused.exit_code(), 8);
    assert_eq!(case.left_behind(), 0);
}

#[test]
fn no_refusal_takes_an_exit_code_pkexec_keeps_for_itself() {
    let refusals = [
        Refusal::Usage,
        Refusal::NotPackaged(String::new()),
        Refusal::Copy(String::new()),
        Refusal::NotVerified(VerifyFailure::Signature),
        Refusal::NotOurs(fields("x", "1")),
        Refusal::NotNewer {
            offered: String::new(),
            installed: String::new(),
        },
        Refusal::Install(String::new()),
    ];
    let mut codes: Vec<i32> = refusals.iter().map(Refusal::exit_code).collect();
    assert!(codes.iter().all(|code| ![0, 101, 126, 127].contains(code)));
    codes.sort_unstable();
    codes.dedup();
    assert_eq!(codes.len(), refusals.len());
}

#[test]
fn reads_back_the_request_it_writes_and_nothing_else() {
    let release = release(b"bytes", "dW50cnVzdGVkIGNvbW1lbnQ=".into());
    let arguments: Vec<OsString> = request_arguments(&release)
        .into_iter()
        .map(OsString::from)
        .collect();
    assert_eq!(parse_request(&arguments), Some(release.clone()));

    let with = |index: usize, value: &str| {
        let mut changed = arguments.clone();
        changed[index] = value.into();
        parse_request(&changed)
    };
    assert_eq!(with(0, "alpha.10"), None);
    assert_eq!(with(0, " 0.1.0-alpha.10"), None);
    assert_eq!(with(0, "--type=renderer"), None);
    assert_eq!(with(1, "0"), None);
    assert_eq!(with(1, "-5"), None);
    assert_eq!(with(1, "3000000000"), None);
    assert_eq!(with(2, &"A".repeat(64)), None);
    assert_eq!(with(2, "abc"), None);
    assert_eq!(with(3, ""), None);
    assert_eq!(with(3, "not base64!"), None);
    assert_eq!(parse_request(&arguments[..3]), None);
    let mut more = arguments.clone();
    more.push("--type=gpu-process".into());
    assert_eq!(parse_request(&more), None);
}

#[test]
fn the_runner_reads_its_own_command_line() {
    let release = release(b"bytes", "c2lnbmF0dXJl".into());
    let program = Path::new("/usr/bin/dla-launcher");
    let installer = Path::new("/home/member/.local/share/x/updates/0.1.0-alpha.10/l.deb");
    let mut arguments = vec![OsString::from(program)];
    arguments.extend(runner_arguments(program, installer, &release));
    assert_eq!(
        parse_runner(&arguments),
        Some(RunnerRequest {
            program: program.into(),
            installer: installer.into(),
            release,
        })
    );
    let mut relative = arguments.clone();
    relative[3] = "updates/l.deb".into();
    assert_eq!(parse_runner(&relative), None);
    assert_eq!(parse_runner(&arguments[..5]), None);
    assert_eq!(parse_runner(&[OsString::from(program)]), None);
    let mut other_mode = arguments;
    other_mode[1] = INSTALL_MODE.into();
    assert_eq!(parse_runner(&other_mode), None);
}

#[test]
fn reads_what_pkexec_answered() {
    assert_eq!(pkexec_return(Some(0)), None);
    assert_eq!(pkexec_return(Some(126)), Some(InstallReturn::Cancelled));
    for failed in [Some(127), Some(1), Some(5), Some(8), Some(101), None] {
        assert_eq!(pkexec_return(failed), Some(InstallReturn::Failed));
    }
}

#[test]
fn the_launcher_started_again_learns_why() {
    for why in [InstallReturn::Cancelled, InstallReturn::Failed] {
        let arguments = [
            OsString::from("/usr/bin/dla-launcher"),
            OsString::from(return_argument(why)),
        ];
        assert_eq!(parse_return(&arguments), Some(why));
    }
    assert_eq!(
        parse_return(&[OsString::from("/usr/bin/dla-launcher")]),
        None
    );
    assert_eq!(
        parse_return(&[OsString::from("--launcher-update-result=installed")]),
        None
    );
}

#[test]
fn reads_the_package_tools_answers() {
    let program = Path::new(PROGRAM);
    assert_eq!(
        parse_owner(
            "dla-launcher-chromium: /usr/share/dla-launcher/dla-launcher\n",
            program
        ),
        Ok("dla-launcher-chromium".into())
    );
    assert_eq!(
        parse_owner(
            "diversion by other from: /usr/share/dla-launcher/dla-launcher\n\
             dla-launcher-chromium:amd64: /usr/share/dla-launcher/dla-launcher\n",
            program
        ),
        Ok("dla-launcher-chromium".into())
    );
    assert!(parse_owner("dla-launcher-chromium: /usr/share/dla-launcher\n", program).is_err());
    assert!(parse_owner("a, b: /usr/share/dla-launcher/dla-launcher\n", program).is_err());
    assert!(parse_owner("", program).is_err());
    assert_eq!(
        parse_fields("dla-launcher-chromium\t0.1.0-alpha.10\tamd64\n"),
        Ok(fields("dla-launcher-chromium", "0.1.0-alpha.10"))
    );
    assert!(parse_fields("dla-launcher-chromium 0.1.0-alpha.10 amd64\n").is_err());
}

#[test]
fn only_root_owned_programs_and_a_setuid_pkexec_count() {
    let folder = tempfile::tempdir().unwrap();
    let program = folder.path().join("dla-launcher");
    fs::write(&program, b"#!/bin/sh\n").unwrap();
    assert!(!root_owned(&program));
    assert!(!root_owned(&folder.path().join("missing")));
    assert!(!setuid_root(&program));
    let system = Path::new("/usr/bin/env");
    if fs::metadata(system).is_ok_and(|metadata| metadata.uid() == 0) {
        assert!(root_owned(system));
        assert!(!setuid_root(system));
    }
}

//! New versions of the launcher itself (ADR 0100).

use semver::Version;
use serde::{Deserialize, Serialize};

/// The kind of installer a copy of the launcher was installed from, and so
/// the only kind it is offered: a copy updates through the installer of its
/// own kind or not at all.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherPackage {
    /// The Chromium build's Debian package on Linux.
    Deb,
    /// The per-machine NSIS setup program on Windows.
    NsisSetup,
}

impl LauncherPackage {
    /// The platform name in a release list, as Tauri's updater names it.
    pub fn platform(self) -> &'static str {
        match self {
            Self::Deb => "linux-x86_64",
            Self::NsisSetup => "windows-x86_64",
        }
    }

    /// The installer's file name extension, lowercase.
    pub fn extension(self) -> &'static str {
        match self {
            Self::Deb => "deb",
            Self::NsisSetup => "exe",
        }
    }
}

/// A newer version's installer for this copy, as the release list names it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LauncherRelease {
    pub version: String,
    /// The installer below the archive root.
    pub remote_path: String,
    /// The installer's file name, safe on Linux and Windows.
    pub file_name: String,
    pub size: u64,
    /// Lowercase hexadecimal.
    pub sha256: String,
    /// The `.sig` text `cargo tauri build` wrote beside the installer.
    pub signature: String,
}

/// What stops an update from being installed now.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LauncherInstallBlocker {
    /// A game started from the launcher is running.
    Game,
    /// A job the member started is writing game files: a download, a game
    /// update, a fix, an unpacking, an install from the Scanner or an add
    /// from the Library. The translations the launcher prepares by itself
    /// are not one.
    Files,
}

/// Whether `text` is a semantic version number, such as `0.1.0-alpha.10`.
pub fn is_version(text: &str) -> bool {
    Version::parse(text.trim()).is_ok()
}

/// Whether `candidate` is a later version than `current` by semantic
/// version precedence: build metadata (`+…`) never makes a version later.
/// False when either is not a version number.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        Version::parse(candidate.trim()),
        Version::parse(current.trim()),
    ) {
        (Ok(candidate), Ok(current)) => candidate.cmp_precedence(&current).is_gt(),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orders_versions_by_precedence() {
        assert!(is_newer("0.1.0-alpha.10", "0.1.0-alpha.9"));
        assert!(is_newer("0.1.0-alpha.8", "0.1.0-alpha.7.nightly.20261206"));
        assert!(is_newer("0.1.0-alpha.7.nightly.20261206", "0.1.0-alpha.7"));
        assert!(is_newer("0.1.0", "0.1.0-alpha.9"));
        assert!(is_newer("0.2.0-alpha.1", "0.1.0"));
        assert!(is_newer(" 0.1.0-alpha.10 ", "0.1.0-alpha.9"));
    }

    #[test]
    fn never_offers_the_same_or_an_older_version() {
        assert!(!is_newer("0.1.0-alpha.9", "0.1.0-alpha.9"));
        assert!(!is_newer("0.1.0-alpha.8", "0.1.0-alpha.9"));
        assert!(!is_newer("0.1.0-alpha.7", "0.1.0-alpha.7.nightly.20261206"));
        assert!(!is_newer("0.1.0-alpha.9+build.2", "0.1.0-alpha.9+build.1"));
        assert!(!is_newer("0.1.0-alpha.9", "0.1.0"));
    }

    #[test]
    fn a_malformed_version_is_never_newer() {
        assert!(is_version("0.1.0-alpha.7.nightly.20261206"));
        assert!(!is_version("alpha.10"));
        assert!(!is_newer("alpha.10", "0.1.0-alpha.9"));
        assert!(!is_newer("v0.1.0-alpha.10", "0.1.0-alpha.9"));
        assert!(!is_newer("0.1", "0.0.1"));
        assert!(!is_newer("", "0.1.0"));
        assert!(!is_newer("0.1.0-alpha.10", "not a version"));
    }

    #[test]
    fn each_package_has_its_platform_and_extension() {
        assert_eq!(LauncherPackage::Deb.platform(), "linux-x86_64");
        assert_eq!(LauncherPackage::Deb.extension(), "deb");
        assert_eq!(LauncherPackage::NsisSetup.platform(), "windows-x86_64");
        assert_eq!(LauncherPackage::NsisSetup.extension(), "exe");
    }
}

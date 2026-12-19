//! The launcher's own updates on this computer (ADR 0100): the installer
//! check against the update key built into the launcher, the files that
//! keep the switch, the last answer and the downloads, the one-click install
//! of the Linux deb, and a releases folder on disk for trying the flow in a
//! development build.

#[cfg(target_os = "linux")]
pub mod deb;
mod files;
mod local_folder;
#[cfg(test)]
mod test_signer;
mod verifier;

pub use files::UpdateFiles;
pub use local_folder::LocalReleaseFolder;
pub use verifier::InstallerVerifier;

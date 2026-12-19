//! Checks a releases folder the way an installed launcher reads it, before
//! it is published or tried with a development build (ADR 0100):
//!
//! ```text
//! DLA_RELEASE_FOLDER=<folder holding latest.json> \
//! DLA_LAUNCHER_UPDATE_KEY_FILE=<update-key.pub> \
//! DLA_RELEASE_AFTER=<the version it must be later than> \
//! cargo test -p dla-launcher-update --test release_folder -- --ignored --nocapture
//! ```

use std::{env, fs, path::PathBuf};

use dla_application::launcher_update::{
    LauncherInstallerVerifier, LauncherReleaseFeed, RELEASES, evaluate,
};
use dla_domain::launcher_update::LauncherPackage;
use dla_launcher_update::{InstallerVerifier, LocalReleaseFolder};

#[test]
#[ignore = "reads the releases folder and the key the environment names"]
fn the_releases_folder_offers_verified_installers() {
    let folder = PathBuf::from(env::var_os("DLA_RELEASE_FOLDER").expect("DLA_RELEASE_FOLDER"));
    let key_file =
        env::var_os("DLA_LAUNCHER_UPDATE_KEY_FILE").expect("DLA_LAUNCHER_UPDATE_KEY_FILE");
    let after = env::var("DLA_RELEASE_AFTER").unwrap_or_else(|_| "0.0.0".to_owned());
    let verifier = InstallerVerifier::new(Some(&fs::read_to_string(key_file).unwrap()));
    assert!(verifier.has_key(), "not a `cargo tauri signer` public key");
    let list = LocalReleaseFolder::new(&folder)
        .latest()
        .unwrap()
        .expect("latest.json in the folder");
    let mut offered = 0;
    for package in [LauncherPackage::Deb, LauncherPackage::NsisSetup] {
        let Some(release) = evaluate(&list, &after, package).unwrap() else {
            continue;
        };
        let installer = release
            .remote_path
            .trim_start_matches(RELEASES)
            .split('/')
            .filter(|part| !part.is_empty())
            .fold(folder.clone(), |path, part| path.join(part));
        if let Err(failure) = verifier.verify(&installer, &release) {
            panic!("{}: {failure:?}", installer.display());
        }
        println!(
            "{} {}: {}, {} bytes, verified",
            package.platform(),
            release.version,
            release.file_name,
            release.size
        );
        offered += 1;
    }
    assert!(offered > 0, "nothing later than {after} in the list");
}

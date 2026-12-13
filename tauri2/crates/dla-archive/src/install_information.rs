use std::{fs::File, io::Read, path::Path};

use dla_application::package_preparation::{
    PackageInstallExecution, PackagePreparationCancellationToken, PackagePreparationError,
};
use dla_detection::{
    INSTALL_INFORMATION_FILE, MAX_INSTALL_INFORMATION_BYTES, install_information_start,
};
use dla_domain::{
    installation::RelativePath,
    package::{PackageLaunchCandidate, PackageManifest},
};

use crate::{installer::sha256_file, portable_path};

/// The start program named by the install information file that lies
/// directly in the content root of a package installed as its files
/// (ADR 0089). It is read from staging once the tree matches the manifest,
/// and matched against the manifest's files. A file that names no usable
/// program leaves the classifier's pick, with a log line saying why.
pub(crate) fn named_start(
    request: &PackageInstallExecution,
    staging: &Path,
    manifest: &PackageManifest,
    cancellation: &PackagePreparationCancellationToken,
) -> Result<Option<PackageLaunchCandidate>, PackagePreparationError> {
    let folder = request.inspection.install_plan.content_root.as_ref();
    let files = manifest
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter_map(|entry| {
            entry
                .relative_path
                .as_ref()
                .map(|path| (path, entry.uncompressed_size))
        })
        .collect::<Vec<_>>();
    let mut named = files.iter().filter(|(path, _)| {
        let (parent, name) = match path.as_str().rsplit_once('/') {
            Some((parent, name)) => (Some(parent), name),
            None => (None, path.as_str()),
        };
        parent == folder.map(RelativePath::as_str)
            && name.eq_ignore_ascii_case(INSTALL_INFORMATION_FILE)
    });
    let Some((information, size)) = named.next() else {
        return Ok(None);
    };
    if named.next().is_some() {
        return not_named(request, information, "several_install_information_files");
    }
    if *size > MAX_INSTALL_INFORMATION_BYTES {
        return not_named(request, information, "too_large");
    }
    let mut bytes = Vec::new();
    if File::open(staging.join(portable_path(information)))
        .and_then(|file| {
            file.take(MAX_INSTALL_INFORMATION_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .is_err()
    {
        return not_named(request, information, "unreadable");
    }
    let mut start =
        match install_information_start(&bytes, folder, files.iter().map(|(path, _)| *path)) {
            Ok(start) => start,
            Err(reason) => return not_named(request, information, reason),
        };
    // The catalog's hash of that program, when the classifier knew one, is
    // checked as the classifier's own pick is checked.
    start.expected_sha256 = request
        .inspection
        .classification
        .launch_candidates
        .iter()
        .find(|candidate| candidate.relative_path == start.relative_path)
        .and_then(|candidate| candidate.expected_sha256.clone());
    if let Some(expected) = start.expected_sha256.as_deref() {
        let actual = sha256_file(
            &staging.join(portable_path(&start.relative_path)),
            cancellation,
        )?;
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(PackagePreparationError::adapter(
                "the start program's hash does not match the catalog",
            ));
        }
    }
    log::info!(
        target: "dla::install",
        "event=start_program_named installation_id={} program={:?}",
        request.installation_id.0,
        start.relative_path.as_str()
    );
    Ok(Some(start))
}

fn not_named(
    request: &PackageInstallExecution,
    information: &RelativePath,
    reason: &str,
) -> Result<Option<PackageLaunchCandidate>, PackagePreparationError> {
    log::info!(
        target: "dla::install",
        "event=start_program_not_named installation_id={} file={:?} reason={reason}",
        request.installation_id.0,
        information.as_str()
    );
    Ok(None)
}

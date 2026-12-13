use dla_domain::{
    installation::RelativePath,
    package::{
        InnerUnpack, InnerUnpackFile, PackageLaunchCandidate, PackageManifest,
        PackageManifestEntry, PackageSafety,
    },
};

use crate::package::{classify_safe_manifest, named_program, parent_path, relative_parent};

/// The file of a package that holds nothing but one Windows program. Such a
/// program may be an installer the launcher can unpack as data.
pub fn sole_executable(manifest: &PackageManifest) -> Option<&RelativePath> {
    let mut files = manifest.entries.iter().filter(|entry| !entry.is_directory);
    let only = files.next()?;
    if files.next().is_some() {
        return None;
    }
    let path = only.relative_path.as_ref()?;
    path.as_str()
        .to_ascii_lowercase()
        .ends_with(".exe")
        .then_some(path)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnpackedSetupStart {
    pub content_root: Option<RelativePath>,
    pub preferred_action: Option<PackageLaunchCandidate>,
}

/// What starts a work unpacked from its installer: the program the
/// installer's own command names when that is a game program among the
/// unpacked files, else what the package classifier makes of those files,
/// as for a package that held them.
pub fn unpacked_setup_start(
    command: Option<&str>,
    unpack: &InnerUnpack,
    files: &[InnerUnpackFile],
) -> UnpackedSetupStart {
    if let Some(action) = command.and_then(|command| {
        named_program(
            command,
            parent_path(unpack.setup.relative_path.as_str()).as_deref(),
            files.iter().map(|file| &file.relative_path),
            "setup_command",
        )
    }) {
        return UnpackedSetupStart {
            content_root: relative_parent(&action.relative_path),
            preferred_action: Some(action),
        };
    }
    let classification = classify_safe_manifest(None, &unpacked_manifest(unpack, files), None);
    UnpackedSetupStart {
        content_root: classification.content_root,
        preferred_action: classification.launch_candidates.into_iter().next(),
    }
}

fn unpacked_manifest(unpack: &InnerUnpack, files: &[InnerUnpackFile]) -> PackageManifest {
    let entries = files
        .iter()
        .enumerate()
        .map(|(index, file)| PackageManifestEntry {
            entry_index: index as u64,
            relative_path: Some(file.relative_path.clone()),
            raw_name: file.relative_path.as_str().to_owned(),
            is_directory: false,
            is_symlink: false,
            encrypted: false,
            compressed_size: file.size_bytes,
            uncompressed_size: file.size_bytes,
            crc32: 0,
        })
        .collect::<Vec<_>>();
    let total_bytes = files
        .iter()
        .fold(0_u64, |total, file| total.saturating_add(file.size_bytes));
    PackageManifest {
        format: unpack.family.archive_format(),
        file_count: entries.len() as u64,
        entries,
        directory_count: 0,
        total_compressed_bytes: total_bytes,
        total_uncompressed_bytes: total_bytes,
        common_root: shared_folder(files),
        safety: PackageSafety::Safe,
        issues: Vec::new(),
    }
}

/// The one top folder all the files lie in, as the archive reader gives a
/// package's common root, except that a lone file at the top is no folder.
fn shared_folder(files: &[InnerUnpackFile]) -> Option<RelativePath> {
    let mut tops = files.iter().map(|file| {
        file.relative_path
            .as_str()
            .split_once('/')
            .map(|(top, _)| top)
    });
    let first = tops.next()??;
    if !tops.all(|top| top == Some(first)) {
        return None;
    }
    RelativePath::parse(first).ok()
}

#[cfg(test)]
mod tests {
    use dla_domain::{
        installation::{InferenceConfidence, InstallationPlatform, LaunchActionKind},
        package::{
            ArchiveFormat, InnerUnpackSetup, SelfExtractorFamily, SourceArtifact,
            SourceArtifactKind,
        },
        scanner::ScanEntryId,
    };

    use crate::classify_package;

    use super::*;

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).expect("fixture path")
    }

    fn entry(index: u64, value: &str, is_directory: bool) -> PackageManifestEntry {
        PackageManifestEntry {
            entry_index: index,
            relative_path: Some(path(value)),
            raw_name: value.to_owned(),
            is_directory,
            is_symlink: false,
            encrypted: false,
            compressed_size: 10,
            uncompressed_size: 10,
            crc32: 0,
        }
    }

    fn manifest(entries: Vec<PackageManifestEntry>) -> PackageManifest {
        PackageManifest {
            format: ArchiveFormat::Zip,
            file_count: entries.iter().filter(|entry| !entry.is_directory).count() as u64,
            directory_count: entries.iter().filter(|entry| entry.is_directory).count() as u64,
            entries,
            total_compressed_bytes: 10,
            total_uncompressed_bytes: 10,
            common_root: None,
            safety: PackageSafety::Safe,
            issues: Vec::new(),
        }
    }

    fn unpack(setup: &str) -> InnerUnpack {
        InnerUnpack {
            family: SelfExtractorFamily::LhaSfx,
            setup: InnerUnpackSetup {
                relative_path: path(setup),
                size_bytes: 100,
                sha256: "a".repeat(64),
            },
        }
    }

    fn files(paths: &[&str]) -> Vec<InnerUnpackFile> {
        paths
            .iter()
            .map(|file| InnerUnpackFile {
                relative_path: path(file),
                size_bytes: 10,
            })
            .collect()
    }

    #[test]
    fn a_package_of_one_program_is_a_setup_candidate() {
        let single = manifest(vec![entry(0, "Setup.exe", false)]);
        assert_eq!(sole_executable(&single), Some(&path("Setup.exe")));

        let nested = manifest(vec![
            entry(0, "Work", true),
            entry(1, "Work/Disc 1", true),
            entry(2, "Work/Disc 1/INSTALL.EXE", false),
        ]);
        assert_eq!(
            sole_executable(&nested),
            Some(&path("Work/Disc 1/INSTALL.EXE"))
        );
    }

    #[test]
    fn a_package_with_more_than_one_file_or_no_program_is_not_a_setup_candidate() {
        let with_readme = manifest(vec![
            entry(0, "Work/Setup.exe", false),
            entry(1, "Work/readme.txt", false),
        ]);
        assert_eq!(sole_executable(&with_readme), None);

        let not_a_program = manifest(vec![entry(0, "Work/data.bin", false)]);
        assert_eq!(sole_executable(&not_a_program), None);

        let only_folders = manifest(vec![entry(0, "Work", true)]);
        assert_eq!(sole_executable(&only_folders), None);
    }

    #[test]
    fn the_setup_command_names_the_start_program_in_the_files_own_spelling() {
        let unpacked = files(&["Work/GAME.EXE", "Work/Other.exe", "Work/DATA/readme.txt"]);

        let start = unpacked_setup_start(Some(" game.exe\r"), &unpack("Work/Setup.exe"), &unpacked);

        let action = start.preferred_action.expect("start program");
        assert_eq!(action.relative_path, path("Work/GAME.EXE"));
        assert_eq!(action.reason_codes, vec!["setup_command"]);
        assert_eq!(action.confidence, InferenceConfidence::High);
        assert_eq!(
            action.supported_platforms,
            vec![InstallationPlatform::Windows]
        );
        assert_eq!(action.expected_sha256, None);
        assert_eq!(start.content_root, Some(path("Work")));

        let at_root = files(&["Bin/Start.exe", "Bin/data.dat"]);
        let start = unpacked_setup_start(Some("bin\\start.exe"), &unpack("Setup.exe"), &at_root);
        assert_eq!(
            start.preferred_action.map(|action| action.relative_path),
            Some(path("Bin/Start.exe"))
        );
        assert_eq!(start.content_root, Some(path("Bin")));
    }

    #[test]
    fn a_command_that_names_no_game_program_falls_back_to_the_classifier() {
        let unpacked = files(&["Work/Game.exe", "Work/config.exe", "Work/notes.txt"]);

        for command in [
            Some("Missing.exe"),
            Some("config.exe"),
            Some("notes.txt"),
            Some(""),
            None,
        ] {
            let start = unpacked_setup_start(command, &unpack("Work/Setup.exe"), &unpacked);
            let action = start.preferred_action.expect("classified program");
            assert_eq!(action.relative_path, path("Work/Game.exe"), "{command:?}");
            assert!(
                action
                    .reason_codes
                    .contains(&"windows_executable".to_owned())
            );
            assert_eq!(action.expected_sha256, None);
            assert_eq!(start.content_root, Some(path("Work")));
        }
    }

    #[test]
    fn an_installer_of_media_only_starts_as_a_package_of_those_files_would() {
        for (unpacked, action) in [
            (
                &["Work/Disc/02.wav", "Work/Disc/01.wav", "Work/uninstall.exe"][..],
                LaunchActionKind::PlayAudio,
            ),
            (
                &["Work/op.mp4", "Work/readme.txt"][..],
                LaunchActionKind::PlayVideo,
            ),
            (
                &["Work/CG/001.png", "Work/CG/002.png"][..],
                LaunchActionKind::ReadImages,
            ),
        ] {
            let start = unpacked_setup_start(
                Some("PLAYER.EXE"),
                &unpack("Work/Setup.exe"),
                &files(unpacked),
            );

            let mut zip = manifest(
                unpacked
                    .iter()
                    .enumerate()
                    .map(|(index, file)| entry(index as u64, file, false))
                    .collect(),
            );
            zip.common_root = Some(path("Work"));
            let package = classify_package(
                SourceArtifact {
                    scan_entry_id: ScanEntryId("entry".to_owned()),
                    kind: SourceArtifactKind::Archive,
                    relative_path: path("Work.zip"),
                    size_bytes: None,
                    sha256: None,
                },
                zip,
                None,
                "2026-12-06T00:00:00Z".to_owned(),
            );
            let preferred = start.preferred_action.as_ref().expect("media action");
            assert_eq!(preferred.action, action, "{unpacked:?}");
            assert_eq!(
                start.preferred_action,
                package.install_plan.preferred_action
            );
            assert_eq!(start.content_root, package.install_plan.content_root);
        }
    }

    #[test]
    fn unpacked_files_that_nothing_opens_have_no_start_program() {
        let start = unpacked_setup_start(
            Some("uninstall.exe"),
            &unpack("Work/Setup.exe"),
            &files(&["Work/data.bin", "Work/uninstall.exe"]),
        );
        assert_eq!(start.preferred_action, None);
        assert_eq!(start.content_root, Some(path("Work")));

        let at_root = unpacked_setup_start(None, &unpack("Setup.exe"), &files(&["data.bin"]));
        assert_eq!(at_root.preferred_action, None);
        assert_eq!(at_root.content_root, None);
    }
}

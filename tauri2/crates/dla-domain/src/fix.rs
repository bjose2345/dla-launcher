//! Fixes published for one version of a work (ADR 0093), and where a fix's
//! files go in an installation (ADR 0094).

use std::{collections::BTreeMap, fmt};

use serde::{Serialize, Serializer};

use crate::{
    CatalogRom, CatalogRomContents, CatalogWorkDetail,
    installation::{InstallationId, RelativePath},
    package::{
        CatalogPackageRelease, GameVersion, PreparedPackageInstallation, SourceArtifactKind,
    },
};

/// The version day fixes are published under for the release unpacked into
/// an installation (ADR 0094), or none when the launcher cannot be sure
/// which release that is.
///
/// A release the catalog lists with an update day is that day, which the
/// prepared package keeps from when it was unpacked. A release it lists
/// with none was never updated: it is the release of the day the work came
/// out. That one is found from the archive the package was unpacked from,
/// by the SHA-256 recorded with it, among the catalog's releases of the
/// work, read now through `catalog`, which is called only then. A catalog
/// that lacks the work, the release or a sound release day gives none.
///
/// A release with an update day may also take the release day, but only
/// when no fix is listed under its own day and the catalog proves it holds
/// the files of the release never updated: [`repacked_release`] and
/// [`same_files`].
pub fn fix_version_day(
    prepared: &PreparedPackageInstallation,
    catalog: impl FnOnce() -> Option<CatalogWorkDetail>,
) -> Option<String> {
    if let Some(stated) = &prepared.version {
        return stated.is_sound().then(|| stated.day.clone());
    }
    let sha256 = installed_archive_sha256(prepared)?;
    let detail = catalog()?;
    let mut releases = detail
        .roms
        .iter()
        .filter(|rom| same_archive(rom, sha256))
        .peekable();
    releases.peek()?;
    if !releases.all(|rom| rom.update_date.trim().is_empty()) {
        return None;
    }
    release_day(&detail)
}

/// A release with an update day whose files may be those of the work's
/// release never updated, repacked into a dated archive (ADR 0094).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RepackedRelease {
    /// The day the work came out, which the fixes of its release never
    /// updated are listed under.
    pub day: String,
    /// The position of the installed archive among the work's releases.
    pub archive: usize,
    /// The positions of the archives of the release never updated: one, or
    /// the parts of a split set.
    pub original: Vec<usize>,
}

/// For an installation whose prepared package states an update day: where
/// the catalog keeps the file records that can prove its archive is the
/// release never updated, repacked. The archive is found as
/// [`fix_version_day`] finds it, by the SHA-256 recorded with the package,
/// and every release of the work with that SHA-256 must be listed with the
/// very day and version the package states. None when it is not, when the
/// work has no release without an update day, or no sound release day other
/// than the stated one.
pub fn repacked_release(
    prepared: &PreparedPackageInstallation,
    detail: &CatalogWorkDetail,
) -> Option<RepackedRelease> {
    let stated = prepared
        .version
        .as_ref()
        .filter(|version| version.is_sound())?;
    let sha256 = installed_archive_sha256(prepared)?;
    let count = detail.roms.len();
    let archives = detail
        .roms
        .iter()
        .enumerate()
        .filter(|(_, rom)| same_archive(rom, sha256))
        .collect::<Vec<_>>();
    let (archive, _) = *archives.first()?;
    let listed_as_stated = archives.iter().all(|(position, rom)| {
        CatalogPackageRelease {
            rom_position: *position,
            rom_count: count,
            name: rom.name.clone(),
            version: rom.version.clone(),
            update_date: rom.update_date.clone(),
        }
        .game_version()
        .as_ref()
            == Some(stated)
    });
    if !listed_as_stated {
        return None;
    }
    let original = detail
        .roms
        .iter()
        .enumerate()
        .filter(|(_, rom)| rom.update_date.trim().is_empty())
        .map(|(position, _)| position)
        .collect::<Vec<_>>();
    if original.is_empty() {
        return None;
    }
    let day = release_day(detail).filter(|day| *day != stated.day)?;
    Some(RepackedRelease {
        day,
        archive,
        original,
    })
}

/// The statuses the catalog gives a scan, and each file in it: `complete`
/// is what the DAT import writes for every scan and file an export carries,
/// `hashed` what the archive's own records say of a file read and hashed.
/// Any other, an unknown one included, proves nothing.
pub const PROVING_STATUSES: [&str; 2] = ["complete", "hashed"];

/// Whether the catalog's file records prove that `archive` holds the very
/// files of `original`, the scans of the archives of one release: the same
/// files, each with the same path, size and SHA-256 in one of the readings
/// below. Folders do not count. Every scan must be whole (not truncated, a
/// proving status, as many entries as it says) and every file must have a
/// proving status, a size and a SHA-256; anything else, or an empty
/// release, proves nothing.
///
/// Each side is read with whole paths and, when every file lies inside a
/// folder, with the first part of each path dropped; a reading in which two
/// files meet at one path is not taken. One reading of the archive equal to
/// one of the release's proves it, so the folders at the top, how many there
/// are and which file lies in which, are not compared: the fix is placed by
/// the installed game's own files, not by the catalog's layout. The files of
/// a split set are taken together.
pub fn same_files(archive: &CatalogRomContents, original: &[CatalogRomContents]) -> bool {
    let (Some(archive), Some(original)) = (
        release_files(std::slice::from_ref(archive)),
        release_files(original),
    ) else {
        return false;
    };
    let original = readings(&original);
    readings(&archive)
        .iter()
        .any(|reading| original.contains(reading))
}

/// A release's files by path, with size and lower-case SHA-256.
type Reading = BTreeMap<String, (u64, String)>;

/// Every file of a release with its path, size and lower-case SHA-256, as
/// [`same_files`] reads them.
pub(crate) fn release_files(scans: &[CatalogRomContents]) -> Option<Vec<(String, u64, String)>> {
    let mut files = Vec::new();
    for scan in scans {
        let whole = !scan.truncated
            && PROVING_STATUSES.contains(&scan.status.as_str())
            && scan.entry_count == Some(scan.entries.len() as u64);
        if !whole {
            return None;
        }
        for entry in &scan.entries {
            let path = entry.path.replace('\\', "/");
            if entry.is_directory || path.ends_with('/') {
                continue;
            }
            let size = entry.size.as_deref()?.trim().parse::<u64>().ok()?;
            let sha256 = entry.sha256.trim();
            let hashed = PROVING_STATUSES.contains(&entry.hash_status.as_str())
                && sha256.len() == 64
                && sha256.bytes().all(|byte| byte.is_ascii_hexdigit());
            if !hashed || path.is_empty() {
                return None;
            }
            files.push((path, size, sha256.to_ascii_lowercase()));
        }
    }
    (!files.is_empty()).then_some(files)
}

/// The readings [`same_files`] compares: whole paths, and the paths below
/// the folders at the top when no file lies at the top.
fn readings(files: &[(String, u64, String)]) -> Vec<Reading> {
    let whole = reading(
        files
            .iter()
            .map(|(path, size, sha256)| Some((path.as_str(), *size, sha256))),
    );
    let below = reading(files.iter().map(|(path, size, sha256)| {
        path.split_once('/')
            .filter(|(top, _)| !top.is_empty())
            .map(|(_, below)| (below, *size, sha256))
    }));
    whole.into_iter().chain(below).collect()
}

fn reading<'a>(files: impl Iterator<Item = Option<(&'a str, u64, &'a String)>>) -> Option<Reading> {
    let mut reading = Reading::new();
    for file in files {
        let (path, size, sha256) = file?;
        if reading
            .insert(path.to_owned(), (size, sha256.clone()))
            .is_some()
        {
            return None;
        }
    }
    Some(reading)
}

/// The SHA-256 of the archive the package was unpacked from, when the scan
/// took one.
fn installed_archive_sha256(prepared: &PreparedPackageInstallation) -> Option<&str> {
    prepared
        .source_set
        .volumes
        .first()
        .filter(|archive| archive.kind == SourceArtifactKind::Archive)?
        .sha256
        .as_deref()
        .filter(|sha256| !sha256.is_empty())
}

fn same_archive(rom: &CatalogRom, sha256: &str) -> bool {
    !rom.sha256.is_empty() && rom.sha256.eq_ignore_ascii_case(sha256)
}

/// The version day of a release the catalog lists, as [`fix_version_day`]
/// tells it of an installed one.
pub fn listed_version_day(detail: &CatalogWorkDetail, rom: &CatalogRom) -> Option<String> {
    match rom.update_date.trim() {
        "" => release_day(detail),
        day => {
            let stated = GameVersion {
                day: day.to_owned(),
                version: None,
            };
            stated.is_sound().then_some(stated.day)
        }
    }
}

/// The day the work came out, when the catalog's release date reads as one.
fn release_day(detail: &CatalogWorkDetail) -> Option<String> {
    let released = GameVersion {
        day: detail.work.release_date.trim().get(..10)?.to_owned(),
        version: None,
    };
    released.is_sound().then_some(released.day)
}

/// Whether a fix recorded as applied to the package prepared at
/// `applied_to`, with the version day `fix_day`, is the fix of the package
/// the installation plays now, prepared at `prepared_at` and stating
/// `stated`. Only a new preparation (an install or an update) and Repair
/// give a package a new time, and both leave the fix's files behind: the
/// update in the folder of the release before, Repair by rebuilding the
/// folder. Neither a day nor the catalog decides it, so an import never
/// makes an applied fix look like another release's.
///
/// A record written before it kept its package (migration 0041) has no
/// `applied_to`. A fix was then applied only with the day its package
/// stated, or with the release day to a package that stated none, so such
/// a record is another release's exactly when the package states another
/// day.
pub fn fix_of_installed_package(
    applied_to: Option<&str>,
    fix_day: &str,
    prepared_at: &str,
    stated: Option<&GameVersion>,
) -> bool {
    match applied_to {
        Some(applied_to) => applied_to == prepared_at,
        None => stated
            .filter(|version| version.is_sound())
            .is_none_or(|version| version.day == fix_day),
    }
}

/// A fix's letter, one capital letter from A to Z. Every letter of a version
/// day is made against the game's original files; the highest is the one
/// offered.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct FixLetter(char);

impl FixLetter {
    pub fn parse(text: &str) -> Option<Self> {
        let mut characters = text.chars();
        match (characters.next(), characters.next()) {
            (Some(letter @ 'A'..='Z'), None) => Some(Self(letter)),
            _ => None,
        }
    }

    pub fn as_char(self) -> char {
        self.0
    }
}

impl fmt::Display for FixLetter {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

impl Serialize for FixLetter {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

/// A file a fix's zip holds: its path from the zip's top, and its size.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixFile {
    pub path: RelativePath,
    pub bytes: u64,
}

/// A file, folder or other entry of an installation, as found on disk.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InstalledEntry {
    pub path: RelativePath,
    pub kind: InstalledEntryKind,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InstalledEntryKind {
    File,
    Folder,
    /// A link, or anything else that is neither a regular file nor a folder.
    Other,
}

/// Where each file of a fix goes in an installation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FixPlacement {
    /// The folder the zip's top goes to; `None` for the installation's root.
    pub base: Option<RelativePath>,
    pub files: Vec<PlacedFile>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlacedFile {
    /// The file's path in the zip.
    pub from: RelativePath,
    /// Where it goes, from the installation's root: the installed spelling
    /// of every file and folder that exists, the zip's below them.
    pub to: RelativePath,
    /// Whether it replaces an installed file; otherwise it is added.
    pub replaces: bool,
}

impl FixPlacement {
    pub fn replaced(&self) -> impl Iterator<Item = &PlacedFile> {
        self.files.iter().filter(|file| file.replaces)
    }
}

/// A fix applied to an installation, or being applied or undone: user-owned
/// library state (ADR 0094). Its folder aside, `.dla-fix-<operation id>`
/// beside the installation's folder, is found from the operation id and the
/// installation's folder of the moment; its path is never stored.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedFix {
    pub installation_id: InstallationId,
    pub operation_id: String,
    pub work: String,
    pub day: String,
    pub letter: FixLetter,
    pub zip_sha256: String,
    pub base: Option<RelativePath>,
    pub state: AppliedFixState,
    pub started_at: String,
    pub applied_at: Option<String>,
    /// When the prepared package the fix was applied to was prepared; none
    /// for a record written before migration 0041.
    pub package_prepared_at: Option<String>,
    /// In the order they were switched in; undone in the reverse order.
    pub files: Vec<AppliedFixFile>,
}

impl AppliedFix {
    /// Whether this is the fix of the package the installation plays now,
    /// by [`fix_of_installed_package`].
    pub fn of_package(&self, prepared: &PreparedPackageInstallation) -> bool {
        fix_of_installed_package(
            self.package_prepared_at.as_deref(),
            &self.day,
            &prepared.prepared_at,
            prepared.version.as_ref(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AppliedFixState {
    /// The intent is written and files may be switching: a start-up rolls
    /// it back.
    Applying,
    Applied,
    /// Undo began: a start-up completes it.
    Undoing,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AppliedFixFile {
    /// From the installation's root.
    pub path: RelativePath,
    pub change: FixFileChange,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FixFileChange {
    /// A folder the fix made for the files it added.
    Folder,
    /// A file the fix added. While applying it waits in the folder aside
    /// as `new/<slot>`.
    Added { slot: u32, written: FileHash },
    /// A file the fix replaced. The original is kept in the folder aside as
    /// `old/<slot>`.
    Replaced {
        slot: u32,
        written: FileHash,
        original: FileHash,
    },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FileHash {
    /// Lower-case hex.
    pub sha256: String,
    pub bytes: u64,
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use crate::{
        CatalogDescriptions, CatalogRomEntry, CatalogWork,
        package::{ArchiveRetentionPolicy, PackageSourceSet, PackageSourceSetKind, SourceArtifact},
        scanner::ScanEntryId,
    };

    const ARCHIVE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";
    const PART_ONE: &str = "1111111111111111111111111111111111111111111111111111111111111111";
    const PART_TWO: &str = "2222222222222222222222222222222222222222222222222222222222222222";

    fn file(path: &str, size: u64, sha256: &str) -> CatalogRomEntry {
        CatalogRomEntry {
            entry_index: 0,
            path: path.to_owned(),
            extension: String::new(),
            is_directory: false,
            size: Some(size.to_string()),
            crc32: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha256.to_owned(),
            hash_status: "complete".to_owned(),
        }
    }

    fn folder(path: &str) -> CatalogRomEntry {
        CatalogRomEntry {
            is_directory: true,
            size: Some("0".to_owned()),
            sha256: String::new(),
            hash_status: "skipped".to_owned(),
            ..file(path, 0, "")
        }
    }

    fn scan(entries: Vec<CatalogRomEntry>) -> CatalogRomContents {
        CatalogRomContents {
            status: "complete".to_owned(),
            archive_format: "zip".to_owned(),
            entry_count: Some(entries.len() as u64),
            total_uncompressed_size: None,
            truncated: false,
            entries,
        }
    }

    fn hash(text: char) -> String {
        text.to_string().repeat(64)
    }

    /// The game of a release never updated, below the folder `top`.
    fn game(top: &str) -> Vec<CatalogRomEntry> {
        vec![
            folder(top),
            file(&format!("{top}/Game.exe"), 100, &hash('a')),
            folder(&format!("{top}/data")),
            file(&format!("{top}/data/resources.pak"), 2000, &hash('b')),
            file(&format!("{top}/readme.txt"), 7, &hash('c')),
        ]
    }

    fn prepared(
        version: Option<(&str, Option<&str>)>,
        kind: SourceArtifactKind,
        sha256: Option<&str>,
    ) -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: InstallationId("installation-1".to_owned()),
            destination_root: "/library/RJ000001".to_owned(),
            content_root: None,
            preferred_action: None,
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![SourceArtifact {
                    scan_entry_id: ScanEntryId("entry-1".to_owned()),
                    kind,
                    relative_path: RelativePath::parse("RJ000001.zip").unwrap(),
                    size_bytes: Some(10),
                    sha256: sha256.map(str::to_owned),
                }],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 1,
            installed_bytes: 1,
            prepared_at: "2026-12-10T00:00:00Z".to_owned(),
            version: version.map(|(day, number)| GameVersion {
                day: day.to_owned(),
                version: number.map(str::to_owned),
            }),
            inner_unpack: None,
        }
    }

    fn unpacked(sha256: Option<&str>) -> PreparedPackageInstallation {
        prepared(None, SourceArtifactKind::Archive, sha256)
    }

    fn release(sha256: &str, update_date: &str) -> CatalogRom {
        CatalogRom {
            name: "RJ000001.zip".to_owned(),
            size: "10".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha256.to_owned(),
            file_count: None,
            update_date: update_date.to_owned(),
            version: String::new(),
        }
    }

    fn work(release_date: &str, roms: Vec<CatalogRom>) -> CatalogWorkDetail {
        CatalogWorkDetail {
            work: CatalogWork {
                code: "RJ000001".to_owned(),
                source_code: "RJ000001".to_owned(),
                title: String::new(),
                title_english: String::new(),
                added_date: "2024-08-01".to_owned(),
                release_date: release_date.to_owned(),
                updated_date: String::new(),
                age_rating: String::new(),
                release_type: String::new(),
                main_image_urls: Vec::new(),
                thumbnail_urls: Vec::new(),
                circles: Vec::new(),
                categories: Vec::new(),
                tags: Vec::new(),
                synthetic: false,
                latest_update: None,
            },
            sample_image_urls: Vec::new(),
            file_formats: Vec::new(),
            supported_languages: Vec::new(),
            miscellanies: Vec::new(),
            voice_actors: Vec::new(),
            roms,
            related_works: Vec::new(),
            rating: None,
            descriptions: CatalogDescriptions::default(),
        }
    }

    #[test]
    fn a_release_never_updated_is_the_release_of_the_day_the_work_came_out() {
        let never_updated = || Some(work("2024-07-17", vec![release(ARCHIVE, "")]));
        assert_eq!(
            fix_version_day(&unpacked(Some(ARCHIVE)), never_updated),
            Some("2024-07-17".to_owned())
        );
        // The catalog's hex may be upper case, and a time may follow the day.
        let upper = || {
            Some(work(
                "2024-07-17T00:00:00",
                vec![
                    release("ff".repeat(32).as_str(), "2025-01-01"),
                    release(&ARCHIVE.to_ascii_uppercase(), " "),
                ],
            ))
        };
        assert_eq!(
            fix_version_day(&unpacked(Some(ARCHIVE)), upper),
            Some("2024-07-17".to_owned())
        );
    }

    #[test]
    fn a_release_with_an_update_day_keeps_the_day_its_package_states_and_the_catalog_is_not_read() {
        let read = Cell::new(0);
        let catalog = || {
            read.set(read.get() + 1);
            Some(work("2024-07-17", vec![release(ARCHIVE, "2025-10-31")]))
        };
        let stated = prepared(
            Some(("2025-10-31", Some("1.1"))),
            SourceArtifactKind::Archive,
            Some(ARCHIVE),
        );
        assert_eq!(
            fix_version_day(&stated, catalog),
            Some("2025-10-31".to_owned())
        );
        let unsound = prepared(
            Some(("2025-10", None)),
            SourceArtifactKind::Archive,
            Some(ARCHIVE),
        );
        assert_eq!(fix_version_day(&unsound, catalog), None);
        assert_eq!(read.get(), 0);

        // The same release unpacked before the package kept its day: the
        // release day would be another release's, so there is none.
        assert_eq!(fix_version_day(&unpacked(Some(ARCHIVE)), catalog), None);
        assert_eq!(read.get(), 1);
    }

    #[test]
    fn nothing_else_has_a_day() {
        let never_updated = || Some(work("2024-07-17", vec![release(ARCHIVE, "")]));
        let not_read = || -> Option<CatalogWorkDetail> { panic!("the catalog is not read") };
        // A folder, no archive, or an archive the scan took no SHA-256 of.
        for package in [
            prepared(None, SourceArtifactKind::Directory, Some(ARCHIVE)),
            unpacked(None),
            unpacked(Some("")),
        ] {
            assert_eq!(fix_version_day(&package, not_read), None);
        }
        let mut no_volume = unpacked(Some(ARCHIVE));
        no_volume.source_set.volumes.clear();
        assert_eq!(fix_version_day(&no_volume, not_read), None);

        let other = "ee".repeat(32);
        for (catalog, case) in [
            (None, "the catalog lacks the work"),
            (Some(work("2024-07-17", Vec::new())), "it lists no release"),
            (
                // The only release the catalog lists, but not this archive.
                Some(work("2024-07-17", vec![release(&other, "")])),
                "another archive",
            ),
            (
                Some(work("2024-07-17", vec![release("", "")])),
                "a release without a SHA-256",
            ),
            (Some(work("", vec![release(ARCHIVE, "")])), "no release day"),
            (
                Some(work("2024-7-17", vec![release(ARCHIVE, "")])),
                "a release day that is not a day",
            ),
            (
                Some(work("2024-07-17", vec![release(ARCHIVE, "unknown")])),
                "an update day that does not read as one",
            ),
            (
                Some(work(
                    "2024-07-17",
                    vec![release(ARCHIVE, ""), release(ARCHIVE, "2025-01-01")],
                )),
                "the archive listed once without and once with an update day",
            ),
        ] {
            assert_eq!(
                fix_version_day(&unpacked(Some(ARCHIVE)), || catalog),
                None,
                "{case}"
            );
        }
        assert!(fix_version_day(&unpacked(Some(ARCHIVE)), never_updated).is_some());
    }

    #[test]
    fn a_fix_is_the_installed_packages_by_the_time_that_package_was_prepared_whatever_its_day() {
        let stated = |day: &str| GameVersion {
            day: day.to_owned(),
            version: None,
        };
        let at = "2026-12-11T08:00:00.123456789Z";
        // Applied with the release day to a package that states a later one.
        assert!(fix_of_installed_package(
            Some(at),
            "2024-07-17",
            at,
            Some(&stated("2025-10-31"))
        ));
        assert!(fix_of_installed_package(Some(at), "2024-07-17", at, None));
        // An update or a Repair prepared the package again: even the same day
        // is another package's.
        for stated in [None, Some(stated("2024-07-17"))] {
            assert!(!fix_of_installed_package(
                Some(at),
                "2024-07-17",
                "2026-12-11T09:00:00Z",
                stated.as_ref()
            ));
        }
    }

    #[test]
    fn a_record_written_before_it_kept_its_package_is_another_releases_only_by_a_stated_day() {
        let stated = |day: &str| GameVersion {
            day: day.to_owned(),
            version: None,
        };
        let now = "2026-12-11T09:00:00Z";
        assert!(fix_of_installed_package(None, "2024-07-17", now, None));
        assert!(fix_of_installed_package(
            None,
            "2024-07-17",
            now,
            Some(&stated("2024-07-17"))
        ));
        assert!(!fix_of_installed_package(
            None,
            "2024-07-17",
            now,
            Some(&stated("2025-10-31"))
        ));
        assert!(fix_of_installed_package(
            None,
            "2024-07-17",
            now,
            Some(&stated("2025"))
        ));
    }

    /// A work out on 2024-07-17 as a split set never updated, its parts at
    /// positions 0 and 1, and the same game repacked into a zip dated
    /// 2025-10-31 at position 2.
    fn repacked_work() -> CatalogWorkDetail {
        work(
            "2024-07-17",
            vec![
                release(PART_ONE, ""),
                release(PART_TWO, ""),
                release(ARCHIVE, "2025-10-31"),
            ],
        )
    }

    fn dated(day: &str, number: Option<&str>) -> PreparedPackageInstallation {
        prepared(
            Some((day, number)),
            SourceArtifactKind::Archive,
            Some(ARCHIVE),
        )
    }

    #[test]
    fn a_dated_archive_of_a_work_with_a_release_never_updated_may_be_that_release_repacked() {
        assert_eq!(
            repacked_release(&dated("2025-10-31", None), &repacked_work()),
            Some(RepackedRelease {
                day: "2024-07-17".to_owned(),
                archive: 2,
                original: vec![0, 1],
            })
        );
        let mut upper = repacked_work();
        upper.roms[2].sha256 = ARCHIVE.to_ascii_uppercase();
        upper.roms[2].update_date = "2025-10-31 ".to_owned();
        upper.work.release_date = "2024-07-17T00:00:00".to_owned();
        assert!(repacked_release(&dated("2025-10-31", None), &upper).is_some());
    }

    #[test]
    fn a_dated_archive_the_catalog_does_not_list_with_the_stated_day_and_version_is_no_repack() {
        let work_with = |change: &dyn Fn(&mut CatalogWorkDetail)| {
            let mut work = repacked_work();
            change(&mut work);
            work
        };
        for (package, work, case) in [
            (
                unpacked(Some(ARCHIVE)),
                repacked_work(),
                "the package states no day",
            ),
            (
                dated("2025-10", None),
                repacked_work(),
                "a stated day that is not a day",
            ),
            (
                prepared(
                    Some(("2025-10-31", None)),
                    SourceArtifactKind::Archive,
                    None,
                ),
                repacked_work(),
                "the scan took no SHA-256",
            ),
            (
                prepared(
                    Some(("2025-10-31", None)),
                    SourceArtifactKind::Directory,
                    Some(ARCHIVE),
                ),
                repacked_work(),
                "a folder",
            ),
            (
                dated("2025-11-01", None),
                repacked_work(),
                "the row has another day than the package states",
            ),
            (
                dated("2025-10-31", Some("1.1")),
                repacked_work(),
                "the package states a version the row does not",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| work.roms[2].version = "1.1".to_owned()),
                "the row has a version the package does not state",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| work.roms.push(release(ARCHIVE, "2025-12-01"))),
                "the archive listed again with another day",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| work.roms[2].sha256 = hash('e')),
                "the archive is not listed",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| {
                    work.roms[0].update_date = "2025-01-01".to_owned();
                    work.roms[1].update_date = "2025-01-01".to_owned();
                }),
                "every other release is dated too",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| work.work.release_date = String::new()),
                "no release day",
            ),
            (
                dated("2025-10-31", None),
                work_with(&|work| work.work.release_date = "2025-10-31".to_owned()),
                "the release day is the stated day",
            ),
        ] {
            assert_eq!(repacked_release(&package, &work), None, "{case}");
        }
    }

    #[test]
    fn the_same_files_below_each_top_folder_prove_a_repack_and_a_split_set_counts_whole() {
        let repacked = scan(game("Game 2025-10-31"));
        let split = [scan(game("Game")), scan(Vec::new())];
        assert!(same_files(&repacked, &split));
        // Without folder entries, in another order, with the archive's own
        // statuses and upper-case hex.
        let mut entries = game("Game")
            .into_iter()
            .filter(|entry| !entry.is_directory)
            .rev()
            .map(|entry| CatalogRomEntry {
                sha256: entry.sha256.to_ascii_uppercase(),
                hash_status: "hashed".to_owned(),
                ..entry
            })
            .collect::<Vec<_>>();
        entries[0].path = entries[0].path.replace('/', "\\");
        let hashed = CatalogRomContents {
            status: "hashed".to_owned(),
            ..scan(entries)
        };
        assert!(same_files(&hashed, &split));
        // The files spread over the parts of the set.
        let mut first = game("Game");
        let second = first.split_off(3);
        assert!(same_files(&repacked, &[scan(first), scan(second)]));
        // One archive has no top folder: its paths are compared whole.
        let at_top = game("Game")
            .into_iter()
            .filter(|entry| !entry.is_directory)
            .map(|entry| CatalogRomEntry {
                path: entry.path["Game/".len()..].to_owned(),
                ..entry
            })
            .collect::<Vec<_>>();
        assert!(same_files(&repacked, &[scan(at_top)]));
    }

    /// The three files of `game` at `paths`, in that order.
    fn laid_out(paths: [&str; 3]) -> Vec<CatalogRomEntry> {
        paths
            .into_iter()
            .zip([(100, 'a'), (2000, 'b'), (7, 'c')])
            .map(|(path, (size, text))| file(path, size, &hash(text)))
            .collect()
    }

    type Entries = Vec<CatalogRomEntry>;

    /// Releases whose files are the same, laid out otherwise at the top: the
    /// archive installed, then the release never updated.
    fn same_files_laid_out_otherwise() -> Vec<(&'static str, Entries, Entries)> {
        let one_top = laid_out([
            "Game/Game.exe",
            "Game/data/resources.pak",
            "Game/readme.txt",
        ]);
        let two_tops = laid_out([
            "Game/Game.exe",
            "Game/data/resources.pak",
            "Manual/readme.txt",
        ]);
        let at_top = laid_out(["Game.exe", "data/resources.pak", "readme.txt"]);
        let wrapped = laid_out([
            "RJ000001/Game/Game.exe",
            "RJ000001/Game/data/resources.pak",
            "RJ000001/Game/readme.txt",
        ]);
        vec![
            ("one top folder for two", one_top.clone(), two_tops.clone()),
            ("two top folders for one", two_tops, one_top.clone()),
            ("a wrapping folder added", one_top.clone(), at_top.clone()),
            ("a wrapping folder removed", at_top, one_top.clone()),
            ("a wrapping folder around the top one", wrapped, one_top),
        ]
    }

    #[test]
    fn the_folders_at_the_top_are_not_compared_but_every_file_is() {
        for (case, installed, original) in same_files_laid_out_otherwise() {
            // A split set whose later part holds no file.
            assert!(
                same_files(
                    &scan(installed.clone()),
                    &[scan(original.clone()), scan(Vec::new())]
                ),
                "{case}"
            );
            for changed in 0..3 {
                let mut other = installed.clone();
                other[changed].sha256 = hash('d');
                assert!(
                    !same_files(&scan(other), &[scan(original.clone())]),
                    "{case}, {changed}"
                );
                let mut other = original.clone();
                other[changed].sha256 = hash('d');
                assert!(
                    !same_files(&scan(installed.clone()), &[scan(other)]),
                    "{case}, {changed}"
                );
            }
        }
    }

    #[test]
    fn a_reading_where_two_files_meet_or_a_file_lies_at_the_top_proves_nothing_alone() {
        let at_top = laid_out(["Game.exe", "data/resources.pak", "readme.txt"]);
        let one_top = laid_out([
            "Game/Game.exe",
            "Game/data/resources.pak",
            "Game/readme.txt",
        ]);
        // Two files of the release meet at `readme.txt` below the top: that
        // reading is not taken, whatever the files hold.
        let mut meeting = one_top.clone();
        meeting.push(file("Manual/readme.txt", 7, &hash('c')));
        assert!(!same_files(&scan(at_top.clone()), &[scan(meeting.clone())]));
        assert!(!same_files(&scan(meeting), &[scan(at_top.clone())]));
        // A file at the top of the release leaves it only its whole paths,
        // which the archive's readings do not match.
        let beside = laid_out(["Game/Game.exe", "Game/data/resources.pak", "readme.txt"]);
        assert!(!same_files(&scan(one_top.clone()), &[scan(beside.clone())]));
        assert!(!same_files(&scan(beside.clone()), &[scan(one_top)]));
        assert!(!same_files(&scan(beside.clone()), &[scan(at_top.clone())]));
        assert!(!same_files(&scan(at_top), &[scan(beside)]));
    }

    #[test]
    fn any_difference_in_the_files_is_no_proof() {
        let split = [scan(game("Game"))];
        let changed = |change: &dyn Fn(&mut Vec<CatalogRomEntry>)| {
            let mut entries = game("Game 2025-10-31");
            change(&mut entries);
            scan(entries)
        };
        for (repacked, case) in [
            (
                changed(&|entries| entries[3].sha256 = hash('d')),
                "one file changed, same size",
            ),
            (
                changed(&|entries| entries[3].size = Some("2001".to_owned())),
                "one file of another size",
            ),
            (changed(&|entries| drop(entries.remove(4))), "a file fewer"),
            (
                changed(&|entries| entries.push(file("Game 2025-10-31/new.txt", 1, &hash('f')))),
                "a file more",
            ),
            (
                changed(&|entries| entries[4].path = "Game 2025-10-31/Readme.txt".to_owned()),
                "a file renamed",
            ),
            (
                changed(&|entries| entries[3].path = "Game 2025-10-31/resources.pak".to_owned()),
                "a file moved",
            ),
            (
                changed(&|entries| entries.push(file("extra.txt", 7, &hash('c')))),
                "a file beside the top folder",
            ),
        ] {
            assert!(!same_files(&repacked, &split), "{case}");
        }
    }

    #[test]
    fn a_scan_not_whole_or_a_file_without_its_hash_is_no_proof() {
        let original = || scan(game("Game"));
        // The scan says as many entries as it has.
        let entries_with = |change: &dyn Fn(&mut Vec<CatalogRomEntry>)| {
            let mut entries = game("Game 2025-10-31");
            change(&mut entries);
            scan(entries)
        };
        let scan_with = |change: &dyn Fn(&mut CatalogRomContents)| {
            let mut contents = scan(game("Game 2025-10-31"));
            change(&mut contents);
            contents
        };
        for (broken, case) in [
            (
                scan_with(&|contents| contents.truncated = true),
                "truncated",
            ),
            (
                scan_with(&|contents| contents.status = "listed".to_owned()),
                "a status that proves nothing",
            ),
            (
                scan_with(&|contents| contents.status = String::new()),
                "no status",
            ),
            (
                scan_with(&|contents| contents.entry_count = Some(6)),
                "fewer entries than it says",
            ),
            (
                scan_with(&|contents| contents.entry_count = None),
                "no entry count",
            ),
            (
                entries_with(&|entries| entries[3].sha256 = String::new()),
                "a file without SHA-256",
            ),
            (
                entries_with(&|entries| entries[3].sha256 = "ab".to_owned()),
                "a SHA-256 cut short",
            ),
            (
                entries_with(&|entries| entries[3].hash_status = "skipped".to_owned()),
                "a file the scan skipped",
            ),
            (
                entries_with(&|entries| entries[3].size = None),
                "a file without size",
            ),
            (
                entries_with(&|entries| entries.retain(|entry| entry.is_directory)),
                "folders only",
            ),
            (entries_with(&|entries| entries.clear()), "no entry"),
            (
                entries_with(&|entries| {
                    let twice = entries[1].clone();
                    entries.push(twice);
                }),
                "a path twice",
            ),
        ] {
            assert!(!same_files(&broken, &[original()]), "{case}, installed");
            assert!(!same_files(&original(), &[broken]), "{case}, original");
        }
        // Every part of a split set is read whole, an empty one included.
        let mut empty_part = scan(Vec::new());
        empty_part.truncated = true;
        let repacked = scan(game("Game 2025-10-31"));
        assert!(!same_files(&repacked, &[original(), empty_part]));
        assert!(!same_files(&repacked, &[]));
        assert!(same_files(&repacked, &[original(), scan(Vec::new())]));
    }

    #[test]
    fn a_letter_is_one_capital_letter() {
        assert_eq!(FixLetter::parse("D").map(FixLetter::as_char), Some('D'));
        for text in ["", "d", "CD", "1", "Ä", " D"] {
            assert_eq!(FixLetter::parse(text), None, "{text:?}");
        }
        assert!(FixLetter::parse("C") < FixLetter::parse("D"));
        assert_eq!(
            serde_json::to_string(&FixLetter::parse("Z").unwrap()).unwrap(),
            "\"Z\""
        );
    }
}

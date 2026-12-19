use serde::{Deserialize, Serialize};

use crate::{
    CatalogRom, CatalogRomContents,
    installation::{InferenceConfidence, InstallationPlatform, LaunchActionKind, RelativePath},
    scanner::ScanEntryId,
};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceArtifactKind {
    Archive,
    Directory,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveFormat {
    Zip,
    Rar,
    Lzh,
}

/// A self-extracting installer the launcher knows how to unpack as data,
/// without running it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SelfExtractorFamily {
    LhaSfx,
}

impl SelfExtractorFamily {
    pub fn archive_format(self) -> ArchiveFormat {
        match self {
            Self::LhaSfx => ArchiveFormat::Lzh,
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InnerUnpackSetup {
    pub relative_path: RelativePath,
    pub size_bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InnerUnpackFile {
    pub relative_path: RelativePath,
    pub size_bytes: u64,
}

/// The second stage of a preparation: the package held one installer, which
/// was unpacked in place of itself. The files that came out are the final
/// tree of the installation; they are stored apart from this record, which
/// travels with every read of the prepared package.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InnerUnpack {
    pub family: SelfExtractorFamily,
    pub setup: InnerUnpackSetup,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSourceSetKind {
    SingleArchive,
    MultipartRar,
    MultipartRarSfx,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageSafety {
    Safe,
    Unsafe,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackageContentKind {
    WindowsGame,
    WindowsApplication,
    AudioCollection,
    ImageCollection,
    VideoCollection,
    AndroidApplication,
    MixedMedia,
    Unknown,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ArchiveRetentionPolicy {
    Keep,
    DeleteAfterVerifiedInstall,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceArtifact {
    pub scan_entry_id: ScanEntryId,
    pub kind: SourceArtifactKind,
    pub relative_path: RelativePath,
    pub size_bytes: Option<u64>,
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageSourceSet {
    pub kind: PackageSourceSetKind,
    pub volumes: Vec<SourceArtifact>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageIssue {
    pub code: String,
    pub entry_index: Option<u64>,
    pub path: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageManifestEntry {
    pub entry_index: u64,
    pub relative_path: Option<RelativePath>,
    pub raw_name: String,
    pub is_directory: bool,
    pub is_symlink: bool,
    pub encrypted: bool,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub crc32: u32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageManifest {
    pub format: ArchiveFormat,
    pub entries: Vec<PackageManifestEntry>,
    pub file_count: u64,
    pub directory_count: u64,
    pub total_compressed_bytes: u64,
    pub total_uncompressed_bytes: u64,
    pub common_root: Option<RelativePath>,
    pub safety: PackageSafety,
    pub issues: Vec<PackageIssue>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CatalogPackageContext {
    pub work_code: String,
    pub category_names: Vec<String>,
    pub file_format_names: Vec<String>,
    pub rom_position: usize,
    pub rom_count: usize,
    pub rom: CatalogRom,
    pub contents: Option<CatalogRomContents>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogPackageRelease {
    pub rom_position: usize,
    pub rom_count: usize,
    pub name: String,
    pub version: String,
    pub update_date: String,
}

impl CatalogPackageRelease {
    /// The version this release is, when its day reads as one.
    pub fn game_version(&self) -> Option<GameVersion> {
        let day = self.update_date.trim().get(..10)?;
        let number = self.version.trim();
        let version = GameVersion {
            day: day.to_owned(),
            version: (!number.is_empty()).then(|| number.to_owned()),
        };
        version.is_sound().then_some(version)
    }
}

/// The folder of the version a game had before an update, kept until the
/// player deletes it.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OldVersion {
    pub installation_id: crate::installation::InstallationId,
    pub folder: String,
    pub version: Option<GameVersion>,
    pub bytes: u64,
    pub kept_at: String,
}

/// A version of a game: the day that release came out, which every release
/// has, and the number its maker gave it, which many have not.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GameVersion {
    /// `YYYY-MM-DD`.
    pub day: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

impl GameVersion {
    pub fn is_sound(&self) -> bool {
        let day = self.day.as_bytes();
        let dated = day.len() == 10
            && day.iter().enumerate().all(|(index, byte)| match index {
                4 | 7 => *byte == b'-',
                _ => byte.is_ascii_digit(),
            });
        let numbered = self
            .version
            .as_ref()
            .is_none_or(|version| !version.trim().is_empty());
        dated && numbered
    }

    /// The number when the maker gave one, else the day.
    pub fn label(&self) -> &str {
        self.version.as_deref().unwrap_or(&self.day)
    }
}

/// Whether the file name of `path` is one of a setup, uninstaller, updater,
/// crash reporter or settings program, which no game starts with. Compared
/// without regard to ASCII case.
pub fn is_helper_program(path: &str) -> bool {
    let file_name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    [
        "notification_helper",
        "unins",
        "uninstall",
        "setup",
        "update",
        "updater",
        "crashpad",
        "config",
        "configuration",
    ]
    .iter()
    .any(|marker| file_name.contains(marker))
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageLaunchCandidate {
    pub action: LaunchActionKind,
    pub relative_path: RelativePath,
    pub supported_platforms: Vec<InstallationPlatform>,
    pub confidence: InferenceConfidence,
    pub reason_codes: Vec<String>,
    #[serde(default)]
    pub expected_sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageClassification {
    pub content_kind: PackageContentKind,
    pub engine: Option<String>,
    pub platform: InstallationPlatform,
    pub confidence: InferenceConfidence,
    pub reason_codes: Vec<String>,
    pub content_root: Option<RelativePath>,
    pub launch_candidates: Vec<PackageLaunchCandidate>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallPlan {
    pub requires_extraction: bool,
    pub content_root: Option<RelativePath>,
    pub preferred_action: Option<PackageLaunchCandidate>,
    pub archive_retention: ArchiveRetentionPolicy,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackageInspection {
    pub source: SourceArtifact,
    #[serde(default)]
    pub source_set: Option<PackageSourceSet>,
    #[serde(default)]
    pub catalog_release: Option<CatalogPackageRelease>,
    pub format: ArchiveFormat,
    pub safety: PackageSafety,
    pub entry_count: u64,
    pub file_count: u64,
    pub directory_count: u64,
    pub total_compressed_bytes: u64,
    pub total_uncompressed_bytes: u64,
    pub common_root: Option<RelativePath>,
    pub issues: Vec<PackageIssue>,
    pub classification: PackageClassification,
    pub install_plan: InstallPlan,
    pub inspected_at: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PackagePreparationStage {
    Queued,
    Validating,
    Extracting,
    Verifying,
    UnpackingSetup,
    Activating,
    CleaningSources,
    Completed,
    Cancelled,
    Failed,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePreparationCounters {
    pub total_bytes: u64,
    pub processed_bytes: u64,
    pub total_files: u64,
    pub processed_files: u64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackagePreparationProgress {
    pub operation_id: String,
    pub installation_id: crate::installation::InstallationId,
    pub stage: PackagePreparationStage,
    pub counters: PackagePreparationCounters,
    pub current_path: Option<String>,
    pub detail: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedPackageInstallation {
    pub installation_id: crate::installation::InstallationId,
    pub destination_root: String,
    pub content_root: Option<RelativePath>,
    pub preferred_action: Option<PackageLaunchCandidate>,
    pub source_set: PackageSourceSet,
    pub archive_retention: ArchiveRetentionPolicy,
    pub sources_deleted: bool,
    pub source_cleanup_error: Option<String>,
    pub installed_file_count: u64,
    pub installed_bytes: u64,
    /// An applied fix belongs to the package while its record keeps this
    /// value (ADR 0094): only a new preparation and Repair may change it.
    pub prepared_at: String,
    /// The release unpacked, when the package said which. Kept with the
    /// unpacked files: a later scan of the folder the work was added from
    /// reads the archive lying there, which may be an older release.
    #[serde(default)]
    pub version: Option<GameVersion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub inner_unpack: Option<InnerUnpack>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(update_date: &str, version: &str) -> CatalogPackageRelease {
        CatalogPackageRelease {
            rom_position: 0,
            rom_count: 1,
            name: "RJ00000107 (2026-11-12).zip".to_owned(),
            version: version.to_owned(),
            update_date: update_date.to_owned(),
        }
    }

    #[test]
    fn a_release_is_a_version_by_its_day_with_the_makers_number_when_there_is_one() {
        let numbered = release("2026-11-12", "1.11").game_version().unwrap();
        assert_eq!(
            (numbered.day.as_str(), numbered.label()),
            ("2026-11-12", "1.11")
        );

        let dated = release("2026-11-12T00:00:00Z", " ").game_version().unwrap();
        assert_eq!(dated.version, None);
        assert_eq!(dated.label(), "2026-11-12");
        assert_eq!(
            serde_json::to_value(&dated).unwrap(),
            serde_json::json!({ "day": "2026-11-12" })
        );

        assert_eq!(release("", "1.0").game_version(), None);
        assert_eq!(release("12 Nov 2026", "1.0").game_version(), None);
    }
}

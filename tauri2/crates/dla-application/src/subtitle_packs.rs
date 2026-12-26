//! Subtitle packs the Archive publishes for audio works (ADR 0111). The index
//! lists them; a pack is fetched once the listener asks, unpacked into a
//! cache the launcher may rebuild, and matched to the player's tracks one by
//! one. Nothing is written into the work's folder, the Library or the
//! catalog.

use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, PoisonError},
};

use dla_detection::folded_name;
use dla_domain::{
    CatalogRomEntry,
    fix::{PROVING_STATUSES, fix_version_day},
    installation::RelativePath,
    package::{GameVersion, PreparedPackageInstallation, SourceArtifactKind},
};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::catalog::CatalogReader;

pub const SUBTITLE_PACK_KIND: &str = "subtitles";
pub const SUBTITLE_PACK_FORMAT: u32 = 1;
/// The overlay service serves no larger file.
pub const MAX_SUBTITLE_PACK_ZIP_BYTES: u64 = 64 * 1024 * 1024;
/// The subtitle reader reads no larger file.
pub const MAX_SUBTITLE_PACK_FILE_BYTES: u64 = 16 * 1024 * 1024;
pub const MAX_SUBTITLE_PACK_BYTES: u64 = 256 * 1024 * 1024;
pub const MAX_SUBTITLE_PACK_TRACKS: usize = 1024;
/// Two lengths this close are taken for one recording (ADR 0111, matching).
const SAME_LENGTH_MS: u64 = 1_000;
const MAX_STEM_BYTES: usize = 255;

/// A pack's `manifest.json`, as published beside its zip.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SubtitlePackManifest {
    pub kind: String,
    pub format: u32,
    pub work: String,
    /// The version day of the work the pack was made from (ADR 0094).
    pub version: String,
    pub languages: Vec<String>,
    /// When the pack was made, in UTC (`2026-12-20T12:00:00Z`).
    pub made: String,
    pub reviewed: bool,
    #[serde(default)]
    pub tool: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speech: Option<SubtitlePackModel>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub translator: Option<SubtitlePackModel>,
    pub file: SubtitlePackFile,
    pub tracks: Vec<SubtitlePackTrack>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SubtitlePackModel {
    pub model: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SubtitlePackFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SubtitlePackTrack {
    /// The track's file name without its extension.
    pub stem: String,
    pub duration_ms: u64,
    pub cues: u64,
    /// The subtitle file of each language, `subs/<stem>.<language>.vtt`.
    pub files: BTreeMap<String, SubtitlePackFile>,
    /// The audio files the subtitles were made from, by their path in the
    /// work's folder.
    #[serde(default)]
    pub audio: Vec<SubtitlePackAudio>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct SubtitlePackAudio {
    pub path: String,
    pub bytes: u64,
    pub sha256: String,
}

impl SubtitlePackManifest {
    /// The manifest of `work`'s pack for the version `day`, refused when it
    /// is not one this launcher reads.
    pub fn read(bytes: &[u8], work: &str, day: &str) -> Result<Self, String> {
        let manifest: Self =
            serde_json::from_slice(bytes).map_err(|error| format!("manifest.json: {error}"))?;
        match manifest.problem(work, day) {
            Some(problem) => Err(problem),
            None => Ok(manifest),
        }
    }

    /// Every subtitle file the zip holds, as the manifest lists them.
    pub fn files(&self) -> impl Iterator<Item = &SubtitlePackFile> {
        self.tracks.iter().flat_map(|track| track.files.values())
    }

    fn problem(&self, work: &str, day: &str) -> Option<String> {
        if self.kind != SUBTITLE_PACK_KIND {
            return Some(format!("{:?} is not a subtitle pack", self.kind));
        }
        if self.format != SUBTITLE_PACK_FORMAT {
            return Some("the pack is for another version of the launcher".to_owned());
        }
        if self.work != work || self.version != day || !is_day(day) {
            return Some(format!("the pack is for {} {}", self.work, self.version));
        }
        if !self.made.get(..10).is_some_and(is_day) {
            return Some("the pack does not say when it was made".to_owned());
        }
        let mut languages = HashSet::new();
        let plain_languages = !self.languages.is_empty()
            && self.languages.iter().all(|language| {
                (2..=3).contains(&language.len())
                    && language.bytes().all(|byte| byte.is_ascii_lowercase())
                    && languages.insert(language.as_str())
            });
        if !plain_languages {
            return Some("the pack does not list its languages".to_owned());
        }
        if !plain_zip_name(&self.file.name)
            || !(1..=MAX_SUBTITLE_PACK_ZIP_BYTES).contains(&self.file.bytes)
            || !is_sha256(&self.file.sha256)
        {
            return Some("the pack does not name its zip".to_owned());
        }
        if self.tracks.is_empty() || self.tracks.len() > MAX_SUBTITLE_PACK_TRACKS {
            return Some("the pack lists no track, or too many".to_owned());
        }
        let mut stems = HashSet::new();
        for track in &self.tracks {
            if !plain_stem(&track.stem) || !stems.insert(track.stem.to_lowercase()) {
                return Some(format!("the track {:?} is not named plainly", track.stem));
            }
            let files_fit = track.duration_ms > 0
                && !track.files.is_empty()
                && track.files.iter().all(|(language, file)| {
                    languages.contains(language.as_str())
                        && file.name == format!("subs/{}.{language}.vtt", track.stem)
                        && (1..=MAX_SUBTITLE_PACK_FILE_BYTES).contains(&file.bytes)
                        && is_sha256(&file.sha256)
                });
            let audio_fits = track.audio.iter().all(|audio| {
                plain_path(&audio.path) && audio.bytes > 0 && is_sha256(&audio.sha256)
            });
            if !files_fit || !audio_fits {
                return Some(format!("the track {:?} is not listed whole", track.stem));
            }
        }
        None
    }
}

/// A pack the index lists, in a format this launcher reads.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ListedSubtitlePack {
    /// The version day of the work (ADR 0094).
    pub day: String,
    pub made: String,
}

/// A pack downloaded: its manifest, read for its work and day, and its zip,
/// checked against the manifest's size and SHA-256.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FetchedSubtitlePack {
    pub manifest: SubtitlePackManifest,
    pub zip: Vec<u8>,
}

/// The pack kept for a work, whole: its manifest and the folder its files
/// were unpacked into, each at the manifest's `subs/<stem>.<language>.vtt`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeptSubtitlePack {
    pub manifest: SubtitlePackManifest,
    pub folder: String,
}

#[derive(Clone, Debug, Error, Eq, PartialEq)]
pub enum SubtitlePackError {
    #[error("sign in to DLA first")]
    SignedOut,
    #[error("this account may not download subtitles")]
    Refused,
    #[error("subtitles could not be fetched: {0}")]
    Unavailable(String),
    #[error("subtitle pack cache failed: {0}")]
    Cache(String),
}

/// The subtitle packs the Archive publishes, read through the overlays index.
pub trait PublishedSubtitlePacks: Send + Sync {
    /// The packs the index lists for a work.
    fn listed(&self, work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError>;
    fn download(&self, work: &str, day: &str) -> Result<FetchedSubtitlePack, SubtitlePackError>;
}

/// Packs unpacked on this computer, one per work, in a cache the launcher
/// may delete and fetch again.
pub trait SubtitlePackCache: Send + Sync {
    fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError>;
    /// Unpacks a fetched pack in place of the one kept for its work. The zip
    /// is checked again, and only the files its manifest lists are written.
    fn keep(&self, pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError>;
}

/// The length of an audio file, read from its header, or from its packets
/// without decoding them when the header does not say.
pub trait AudioDurations: Send + Sync {
    fn duration_ms(&self, root_path: &str, relative_path: &RelativePath) -> Option<u64>;
}

/// What the Text tab offers for a work's subtitle pack.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioSubtitlePack {
    /// The index lists none, or cannot be read: nothing is shown.
    None,
    /// The index lists one not fetched yet: "Subtitles available", "Get".
    Offer,
    /// The index lists another than the one kept: it is fetched quietly.
    Update,
    /// The pack kept is the one listed, or the index cannot tell.
    Ready,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioSubtitlePackFetch {
    Fetched,
    SignedOut,
    Refused,
    Unavailable,
}

/// The subtitle files of the kept pack for one track.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PackSubtitles {
    /// No pack is kept for the work.
    None,
    /// A pack is kept but none of its tracks is this one.
    OtherVersion,
    /// Each language's file, by its path on this computer.
    Files(Vec<(String, String)>),
}

pub struct SubtitlePacks {
    published: Arc<dyn PublishedSubtitlePacks>,
    cache: Arc<dyn SubtitlePackCache>,
    durations: Arc<dyn AudioDurations>,
    catalog: Option<Arc<dyn CatalogReader>>,
    fetching: Mutex<()>,
}

impl SubtitlePacks {
    pub fn new(
        published: Arc<dyn PublishedSubtitlePacks>,
        cache: Arc<dyn SubtitlePackCache>,
        durations: Arc<dyn AudioDurations>,
    ) -> Self {
        Self {
            published,
            cache,
            durations,
            catalog: None,
            fetching: Mutex::new(()),
        }
    }

    pub fn with_catalog(mut self, catalog: Arc<dyn CatalogReader>) -> Self {
        self.catalog = Some(catalog);
        self
    }

    /// What the Text tab offers for `work`. A signed-out or non-Elite
    /// account, or an index that cannot be read, is shown nothing, as for
    /// fixes (ADR 0094); a pack kept still shows.
    pub fn offer(
        &self,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
    ) -> AudioSubtitlePack {
        let kept = self.cache.kept(work).ok().flatten();
        let listed = self.chosen(work, prepared).ok().flatten();
        match (listed, kept) {
            (None, None) => AudioSubtitlePack::None,
            (None, Some(_)) => AudioSubtitlePack::Ready,
            (Some(_), None) => AudioSubtitlePack::Offer,
            (Some(listed), Some(kept))
                if kept.manifest.version == listed.day && kept.manifest.made == listed.made =>
            {
                AudioSubtitlePack::Ready
            }
            (Some(_), Some(_)) => AudioSubtitlePack::Update,
        }
    }

    /// Fetches the pack the index lists for the installed version, or else
    /// its newest, in place of the one kept.
    pub fn fetch(
        &self,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
    ) -> Result<(), SubtitlePackError> {
        let _one_at_a_time = self.fetching.lock().unwrap_or_else(PoisonError::into_inner);
        let listed = self.chosen(work, prepared)?.ok_or_else(|| {
            SubtitlePackError::Unavailable("the index lists no subtitles for the work".to_owned())
        })?;
        let pack = self.published.download(work, &listed.day)?;
        self.cache.keep(&pack)
    }

    /// The kept pack's files for the track at `relative_path`, by the
    /// matching rule of ADR 0111. Times are never shifted.
    pub fn subtitles(
        &self,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> PackSubtitles {
        let Some(kept) = self.cache.kept(work).ok().flatten() else {
            return PackSubtitles::None;
        };
        let Some(track) = self.matching(&kept.manifest, work, prepared, root_path, relative_path)
        else {
            return PackSubtitles::OtherVersion;
        };
        let folder = Path::new(&kept.folder);
        PackSubtitles::Files(
            kept.manifest
                .languages
                .iter()
                .filter_map(|language| {
                    let file = track.files.get(language)?;
                    let path = folder.join(&file.name).to_str()?.to_owned();
                    Some((language.clone(), path))
                })
                .collect(),
        )
    }

    /// 1. The audio file the catalog says the release holds at this path,
    ///    by its size and SHA-256, is one the pack was made from.
    /// 2. Else a track of the same name, folded, whose length is within a
    ///    second of the file's.
    fn matching<'a>(
        &self,
        manifest: &'a SubtitlePackManifest,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
        root_path: &str,
        relative_path: &RelativePath,
    ) -> Option<&'a SubtitlePackTrack> {
        let relative = relative_path.as_str().replace('\\', "/");
        if let Some((bytes, sha256)) = self.release_file(work, prepared, &relative) {
            let same = manifest.tracks.iter().find(|track| {
                track.audio.iter().any(|audio| {
                    audio.bytes == bytes
                        && audio.sha256.eq_ignore_ascii_case(&sha256)
                        && paths_meet(&audio.path.replace('\\', "/"), &relative)
                })
            });
            if same.is_some() {
                return same;
            }
        }
        let stem = folded_name(Path::new(&relative).file_stem()?.to_str()?);
        let mut named = manifest
            .tracks
            .iter()
            .filter(|track| folded_name(&track.stem) == stem)
            .peekable();
        named.peek()?;
        let length = self.durations.duration_ms(root_path, relative_path)?;
        named.find(|track| track.duration_ms.abs_diff(length) <= SAME_LENGTH_MS)
    }

    /// The size and SHA-256 the catalog's file records give the file at
    /// `relative` in the release the package was unpacked from. Nothing is
    /// hashed here; a release, scan or file the catalog lacks or cannot
    /// prove gives none, as does a path two files meet at.
    fn release_file(
        &self,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
        relative: &str,
    ) -> Option<(u64, String)> {
        let catalog = self.catalog.as_ref()?;
        let archive = prepared?
            .source_set
            .volumes
            .first()
            .filter(|archive| archive.kind == SourceArtifactKind::Archive)?
            .sha256
            .as_deref()
            .filter(|sha256| !sha256.is_empty())?;
        let detail = catalog.read(work).ok()??;
        detail
            .roms
            .iter()
            .enumerate()
            .filter(|(_, rom)| !rom.sha256.is_empty() && rom.sha256.eq_ignore_ascii_case(archive))
            .find_map(|(position, _)| {
                let scan = catalog.read_rom_contents(work, position).ok()??;
                if scan.truncated || !PROVING_STATUSES.contains(&scan.status.as_str()) {
                    return None;
                }
                let mut meeting = scan
                    .entries
                    .iter()
                    .filter(|entry| !entry.is_directory)
                    .filter(|entry| paths_meet(&entry.path.replace('\\', "/"), relative));
                let entry = meeting.next()?;
                if meeting.next().is_some() {
                    return None;
                }
                proven(entry)
            })
    }

    /// The day the installed version's pack is listed under when the index
    /// lists it, or else the newest listed.
    fn chosen(
        &self,
        work: &str,
        prepared: Option<&PreparedPackageInstallation>,
    ) -> Result<Option<ListedSubtitlePack>, SubtitlePackError> {
        let listed = self.published.listed(work)?;
        if listed.is_empty() {
            return Ok(None);
        }
        let installed = prepared.and_then(|prepared| {
            fix_version_day(prepared, || {
                self.catalog.as_ref()?.read(work).ok().flatten()
            })
        });
        Ok(installed
            .and_then(|day| listed.iter().find(|pack| pack.day == day).cloned())
            .or_else(|| {
                listed
                    .into_iter()
                    .max_by(|one, other| one.day.cmp(&other.day))
            }))
    }
}

fn proven(entry: &CatalogRomEntry) -> Option<(u64, String)> {
    let bytes = entry.size.as_deref()?.trim().parse::<u64>().ok()?;
    let sha256 = entry.sha256.trim();
    (PROVING_STATUSES.contains(&entry.hash_status.as_str()) && is_sha256(sha256))
        .then(|| (bytes, sha256.to_ascii_lowercase()))
}

/// Whether two paths name one file: equal, or one is the other below the
/// folders at its top, as an install may keep or drop a folder around the
/// work.
fn paths_meet(one: &str, other: &str) -> bool {
    one == other || one.ends_with(&format!("/{other}")) || other.ends_with(&format!("/{one}"))
}

fn is_day(text: &str) -> bool {
    GameVersion {
        day: text.to_owned(),
        version: None,
    }
    .is_sound()
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

fn plain_zip_name(name: &str) -> bool {
    name.ends_with(".zip") && !name.starts_with('.') && !name.contains(['/', '\\', '%', '\0'])
}

/// A name that makes a file name on Windows and Linux alike, as the index
/// command checks it.
fn plain_stem(stem: &str) -> bool {
    let device = stem
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end()
        .to_ascii_uppercase();
    let reserved = matches!(device.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (device.len() == 4
            && (device.starts_with("COM") || device.starts_with("LPT"))
            && matches!(device.as_bytes()[3], b'1'..=b'9'));
    !stem.is_empty()
        && stem.len() <= MAX_STEM_BYTES
        && !stem.starts_with('.')
        && !stem.ends_with(['.', ' '])
        && !reserved
        && !stem.chars().any(|character| {
            character.is_control()
                || matches!(
                    character,
                    '/' | '\\' | '<' | '>' | ':' | '"' | '|' | '?' | '*'
                )
        })
}

fn plain_path(path: &str) -> bool {
    !path.is_empty()
        && path.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && !part
                    .chars()
                    .any(|character| character.is_control() || character == '\\')
        })
}

#[cfg(test)]
mod tests {
    use std::{
        collections::HashMap,
        sync::atomic::{AtomicUsize, Ordering},
    };

    use dla_domain::{
        CatalogDescriptions, CatalogRom, CatalogRomContents, CatalogWork, CatalogWorkDetail,
        installation::InstallationId,
        package::{ArchiveRetentionPolicy, PackageSourceSet, PackageSourceSetKind, SourceArtifact},
        scanner::ScanEntryId,
    };
    use serde_json::json;

    use super::*;
    use crate::catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery,
    };

    const WORK: &str = "RJ01";
    const DAY: &str = "2024-05-01";
    const OLDER: &str = "2023-01-02";
    const MADE: &str = "2026-12-20T12:00:00Z";
    const ARCHIVE: &str = "0a1b2c3d4e5f60718293a4b5c6d7e8f90a1b2c3d4e5f60718293a4b5c6d7e8f9";

    fn hash(letter: char) -> String {
        letter.to_string().repeat(64)
    }

    fn manifest_json(day: &str, made: &str) -> serde_json::Value {
        let file = |stem: &str, language: &str| json!({"name": format!("subs/{stem}.{language}.vtt"), "bytes": 40, "sha256": hash('e')});
        json!({
            "kind": "subtitles", "format": 1, "work": WORK, "version": day,
            "languages": ["ja", "en"], "made": made, "reviewed": false, "tool": "made-up 1.0",
            "speech": {"model": "made-up speech"}, "translator": {"model": "made-up translator"},
            "file": {"name": "subs.zip", "bytes": 300, "sha256": hash('f')},
            "tracks": [
                {"stem": "01_opening", "duration_ms": 60_000, "cues": 2,
                 "files": {"ja": file("01_opening", "ja"), "en": file("01_opening", "en")},
                 "audio": [{"path": "mp3/01_opening.mp3", "bytes": 1000, "sha256": hash('a')}]},
                {"stem": "ﾄﾗｯｸ02", "duration_ms": 120_000, "cues": 1,
                 "files": {"ja": file("ﾄﾗｯｸ02", "ja")},
                 "audio": [{"path": "mp3/ﾄﾗｯｸ02.mp3", "bytes": 2000, "sha256": hash('b')}]}
            ]
        })
    }

    fn manifest(day: &str, made: &str) -> SubtitlePackManifest {
        let bytes = manifest_json(day, made).to_string();
        SubtitlePackManifest::read(bytes.as_bytes(), WORK, day).unwrap()
    }

    type Change = dyn Fn(&mut serde_json::Value);

    #[test]
    fn reads_only_a_subtitle_pack_of_its_work_and_day_in_this_format() {
        let read = |change: &Change| {
            let mut value = manifest_json(DAY, MADE);
            change(&mut value);
            SubtitlePackManifest::read(value.to_string().as_bytes(), WORK, DAY)
        };
        let pack = read(&|_| {}).unwrap();
        assert_eq!(pack.files().count(), 3);
        assert_eq!(pack.tracks[1].files["ja"].name, "subs/ﾄﾗｯｸ02.ja.vtt");

        let refused: [(&str, &Change); 16] = [
            ("kind", &|value| value["kind"] = json!("translation")),
            ("format", &|value| value["format"] = json!(2)),
            ("format as text", &|value| value["format"] = json!("1")),
            ("work", &|value| value["work"] = json!("RJ02")),
            ("day", &|value| value["version"] = json!(OLDER)),
            ("made", &|value| value["made"] = json!("soon")),
            ("languages", &|value| {
                value["languages"] = json!(["ja", "ja"])
            }),
            ("zip", &|value| value["file"]["name"] = json!("../subs.zip")),
            ("no track", &|value| value["tracks"] = json!([])),
            ("stem", &|value| {
                value["tracks"][0]["stem"] = json!("mp3/01_opening")
            }),
            ("device", &|value| value["tracks"][0]["stem"] = json!("con")),
            ("colon", &|value| {
                value["tracks"][0]["stem"] = json!("01:opening")
            }),
            ("layout", &|value| {
                value["tracks"][0]["files"]["ja"]["name"] = json!("01_opening.ja.vtt")
            }),
            ("language", &|value| value["languages"] = json!(["ja"])),
            ("large", &|value| {
                value["tracks"][0]["files"]["ja"]["bytes"] = json!(MAX_SUBTITLE_PACK_FILE_BYTES + 1)
            }),
            ("audio", &|value| {
                value["tracks"][0]["audio"][0]["path"] = json!("../x.mp3")
            }),
        ];
        for (reason, change) in refused {
            assert!(read(change).is_err(), "{reason}");
        }
    }

    struct Index {
        listed: Mutex<Result<Vec<ListedSubtitlePack>, SubtitlePackError>>,
        download: Mutex<Option<SubtitlePackError>>,
        downloaded: Mutex<Vec<String>>,
    }

    impl Index {
        fn listing(days: &[(&str, &str)]) -> Self {
            let index = Self {
                listed: Mutex::new(Ok(Vec::new())),
                download: Mutex::new(None),
                downloaded: Mutex::new(Vec::new()),
            };
            index.lists(days);
            index
        }

        fn lists(&self, days: &[(&str, &str)]) {
            *self.listed.lock().unwrap() = Ok(days
                .iter()
                .map(|(day, made)| ListedSubtitlePack {
                    day: (*day).to_owned(),
                    made: (*made).to_owned(),
                })
                .collect());
        }
    }

    impl PublishedSubtitlePacks for Index {
        fn listed(&self, work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError> {
            assert_eq!(work, WORK);
            self.listed.lock().unwrap().clone()
        }

        fn download(
            &self,
            work: &str,
            day: &str,
        ) -> Result<FetchedSubtitlePack, SubtitlePackError> {
            if let Some(error) = self.download.lock().unwrap().clone() {
                return Err(error);
            }
            self.downloaded.lock().unwrap().push(day.to_owned());
            let made = self
                .listed(work)?
                .into_iter()
                .find(|pack| pack.day == day)
                .unwrap()
                .made;
            Ok(FetchedSubtitlePack {
                manifest: manifest(day, &made),
                zip: vec![1],
            })
        }
    }

    #[derive(Default)]
    struct Kept(Mutex<Option<KeptSubtitlePack>>);

    impl SubtitlePackCache for Kept {
        fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError> {
            assert_eq!(work, WORK);
            Ok(self.0.lock().unwrap().clone())
        }

        fn keep(&self, pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError> {
            *self.0.lock().unwrap() = Some(KeptSubtitlePack {
                folder: format!("/cache/subtitles/packs/{WORK}/{}", pack.manifest.version),
                manifest: pack.manifest.clone(),
            });
            Ok(())
        }
    }

    #[derive(Default)]
    struct Lengths {
        of: HashMap<&'static str, u64>,
        asked: AtomicUsize,
    }

    impl AudioDurations for Lengths {
        fn duration_ms(&self, root_path: &str, relative_path: &RelativePath) -> Option<u64> {
            assert_eq!(root_path, "/library/RJ01");
            self.asked.fetch_add(1, Ordering::SeqCst);
            self.of.get(relative_path.as_str()).copied()
        }
    }

    struct Catalog(Vec<CatalogRomEntry>);

    impl CatalogReader for Catalog {
        fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
            unreachable!()
        }
        fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
            unreachable!()
        }
        fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
            assert_eq!(code, WORK);
            Ok(Some(listed_work(vec![
                release(&hash('9')),
                release(ARCHIVE),
            ])))
        }
        fn read_rom_contents(
            &self,
            code: &str,
            position: usize,
        ) -> Result<Option<CatalogRomContents>, CatalogError> {
            assert_eq!((code, position), (WORK, 1));
            Ok(Some(CatalogRomContents {
                status: "complete".to_owned(),
                archive_format: "zip".to_owned(),
                entry_count: Some(self.0.len() as u64),
                total_uncompressed_size: None,
                truncated: false,
                entries: self.0.clone(),
            }))
        }
    }

    fn release(sha256: &str) -> CatalogRom {
        CatalogRom {
            name: "RJ01.zip".to_owned(),
            size: "10".to_owned(),
            crc: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha256.to_owned(),
            file_count: None,
            update_date: String::new(),
            version: String::new(),
        }
    }

    fn listed_work(roms: Vec<CatalogRom>) -> CatalogWorkDetail {
        CatalogWorkDetail {
            work: CatalogWork {
                code: WORK.to_owned(),
                source_code: WORK.to_owned(),
                title: String::new(),
                title_english: String::new(),
                added_date: OLDER.to_owned(),
                release_date: OLDER.to_owned(),
                updated_date: String::new(),
                age_rating: String::new(),
                release_type: String::new(),
                main_image_urls: Vec::new(),
                thumbnail_urls: Vec::new(),
                circles: Vec::new(),
                categories: Vec::new(),
                tags: Vec::new(),
                synthetic: true,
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

    fn entry(path: &str, bytes: u64, sha256: &str) -> CatalogRomEntry {
        CatalogRomEntry {
            entry_index: 0,
            path: path.to_owned(),
            extension: String::new(),
            is_directory: false,
            size: Some(bytes.to_string()),
            crc32: String::new(),
            md5: String::new(),
            sha1: String::new(),
            sha256: sha256.to_owned(),
            hash_status: "complete".to_owned(),
        }
    }

    /// Unpacked from `ARCHIVE`, the work's second release, which states the
    /// version `day` when given.
    fn prepared(day: Option<&str>) -> PreparedPackageInstallation {
        PreparedPackageInstallation {
            installation_id: InstallationId("installation-audio".to_owned()),
            destination_root: "/library/RJ01".to_owned(),
            content_root: None,
            preferred_action: None,
            source_set: PackageSourceSet {
                kind: PackageSourceSetKind::SingleArchive,
                volumes: vec![SourceArtifact {
                    scan_entry_id: ScanEntryId("entry-1".to_owned()),
                    kind: SourceArtifactKind::Archive,
                    relative_path: RelativePath::parse("RJ01.zip").unwrap(),
                    size_bytes: Some(10),
                    sha256: Some(ARCHIVE.to_owned()),
                }],
            },
            archive_retention: ArchiveRetentionPolicy::Keep,
            sources_deleted: false,
            source_cleanup_error: None,
            installed_file_count: 2,
            installed_bytes: 2,
            prepared_at: MADE.to_owned(),
            version: day.map(|day| GameVersion {
                day: day.to_owned(),
                version: None,
            }),
            inner_unpack: None,
        }
    }

    fn packs(index: Arc<Index>, kept: Arc<Kept>, lengths: Arc<Lengths>) -> SubtitlePacks {
        SubtitlePacks::new(index, kept, lengths).with_catalog(Arc::new(Catalog(vec![
            entry("RJ01/mp3/01_opening.mp3", 1000, &hash('a')),
            entry("RJ01/wav/01_opening.wav", 9000, &hash('c')),
            entry("RJ01/mp3/ﾄﾗｯｸ02.mp3", 2000, &hash('b')),
        ])))
    }

    #[test]
    fn offers_a_listed_pack_until_it_is_kept_then_fetches_only_another_quietly() {
        let index = Arc::new(Index::listing(&[(OLDER, MADE), (DAY, MADE)]));
        let kept = Arc::new(Kept::default());
        let packs = packs(Arc::clone(&index), Arc::clone(&kept), Arc::default());
        let installed = prepared(Some(DAY));

        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Offer
        );
        packs.fetch(WORK, Some(&installed)).unwrap();
        assert_eq!(*index.downloaded.lock().unwrap(), [DAY]);
        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Ready
        );

        index.lists(&[(OLDER, MADE), (DAY, "2026-12-21T08:00:00Z")]);
        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Update
        );
        packs.fetch(WORK, Some(&installed)).unwrap();
        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Ready
        );

        *index.listed.lock().unwrap() = Err(SubtitlePackError::SignedOut);
        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Ready
        );
        index.lists(&[]);
        assert_eq!(
            packs.offer(WORK, Some(&installed)),
            AudioSubtitlePack::Ready
        );

        *kept.0.lock().unwrap() = None;
        assert_eq!(packs.offer(WORK, Some(&installed)), AudioSubtitlePack::None);
        for refusal in [SubtitlePackError::SignedOut, SubtitlePackError::Refused] {
            *index.listed.lock().unwrap() = Err(refusal.clone());
            assert_eq!(packs.offer(WORK, Some(&installed)), AudioSubtitlePack::None);
            assert_eq!(packs.fetch(WORK, Some(&installed)), Err(refusal));
        }
    }

    #[test]
    fn takes_the_installed_versions_pack_or_else_the_newest() {
        let index = Arc::new(Index::listing(&[(OLDER, MADE), (DAY, MADE)]));
        let packs = packs(Arc::clone(&index), Arc::default(), Arc::default());
        packs.fetch(WORK, Some(&prepared(Some(OLDER)))).unwrap();
        packs
            .fetch(WORK, Some(&prepared(Some("2025-07-07"))))
            .unwrap();
        packs.fetch(WORK, None).unwrap();
        // A release the catalog lists without an update day is the release
        // of the day the work came out.
        packs.fetch(WORK, Some(&prepared(None))).unwrap();
        assert_eq!(*index.downloaded.lock().unwrap(), [OLDER, DAY, DAY, OLDER]);

        *index.download.lock().unwrap() = Some(SubtitlePackError::Unavailable("cut".to_owned()));
        assert!(matches!(
            packs.fetch(WORK, None),
            Err(SubtitlePackError::Unavailable(_))
        ));
        index.lists(&[]);
        assert!(matches!(
            packs.fetch(WORK, None),
            Err(SubtitlePackError::Unavailable(_))
        ));
    }

    #[test]
    fn matches_by_the_catalogs_file_records_then_by_name_and_length() {
        let index = Arc::new(Index::listing(&[(DAY, MADE)]));
        let kept = Arc::new(Kept::default());
        let lengths = Arc::new(Lengths {
            of: HashMap::from([
                ("wav/01_opening.wav", 60_400),
                ("wav/トラック02.wav", 119_100),
                ("other/01_opening.mp3", 61_500),
                ("wav/01_OPENING.wav", 60_000),
            ]),
            asked: AtomicUsize::new(0),
        });
        let packs = packs(index, Arc::clone(&kept), Arc::clone(&lengths));
        let installed = prepared(Some(DAY));
        let read = |relative: &str| {
            packs.subtitles(
                WORK,
                Some(&installed),
                "/library/RJ01",
                &RelativePath::parse(relative).unwrap(),
            )
        };
        assert_eq!(read("mp3/01_opening.mp3"), PackSubtitles::None);

        packs.fetch(WORK, Some(&installed)).unwrap();
        let folder = format!("/cache/subtitles/packs/{WORK}/{DAY}");
        let in_pack = |name: &str| Path::new(&folder).join(name).to_string_lossy().into_owned();
        let both = PackSubtitles::Files(vec![
            ("ja".to_owned(), in_pack("subs/01_opening.ja.vtt")),
            ("en".to_owned(), in_pack("subs/01_opening.en.vtt")),
        ]);
        assert_eq!(read("mp3/01_opening.mp3"), both);
        assert_eq!(lengths.asked.load(Ordering::SeqCst), 0);

        assert_eq!(read("wav/01_opening.wav"), both);
        assert_eq!(
            read("wav/トラック02.wav"),
            PackSubtitles::Files(vec![("ja".to_owned(), in_pack("subs/ﾄﾗｯｸ02.ja.vtt"))])
        );
        assert_eq!(read("mp3/ﾄﾗｯｸ02.mp3"), read("wav/トラック02.wav"));
        assert_eq!(read("wav/01_OPENING.wav"), both);
        assert_eq!(lengths.asked.load(Ordering::SeqCst), 4);
        assert_eq!(read("other/01_opening.mp3"), PackSubtitles::OtherVersion);
        assert_eq!(read("wav/03_closing.wav"), PackSubtitles::OtherVersion);
        assert_eq!(lengths.asked.load(Ordering::SeqCst), 5);
    }
}

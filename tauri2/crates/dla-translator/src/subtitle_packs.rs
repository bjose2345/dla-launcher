//! Subtitle packs fetched by exact paths from the read-only overlay service
//! (ADR 0111): `<WORK>/subs/<day>/manifest.json` and the zip it names,
//! listed under the index's `subtitles` key; and the cache they are unpacked
//! into, one folder per work and day.

use std::{
    collections::HashMap,
    fs,
    io::{Cursor, ErrorKind, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use dla_application::subtitle_packs::{
    FetchedSubtitlePack, KeptSubtitlePack, ListedSubtitlePack, MAX_SUBTITLE_PACK_BYTES,
    PublishedSubtitlePacks, SubtitlePackCache, SubtitlePackError, SubtitlePackManifest,
};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::pack::{
    ArchivePacks, FileError, MANIFEST_FILE, MAX_SMALL_BYTES, OVERLAYS, Unlisted, is_day, safe_work,
};

/// The folder beside `translations/` and `fixes/` that holds a work's packs.
const SUBTITLES_FOLDER: &str = "subs";
/// The one folder inside a pack's zip.
const SUBS_ENTRY: &str = "subs/";
static STAGING_SEQUENCE: AtomicU64 = AtomicU64::new(0);

impl PublishedSubtitlePacks for ArchivePacks {
    fn listed(&self, work: &str) -> Result<Vec<ListedSubtitlePack>, SubtitlePackError> {
        if !safe_work(work) {
            return Ok(Vec::new());
        }
        match self.listed(false) {
            Ok(listed) => Ok(listed.subtitle_packs(work).to_vec()),
            Err(Unlisted::File(FileError::NotFound)) => Ok(Vec::new()),
            Err(unlisted) => Err(index_failure(unlisted)),
        }
    }

    fn download(&self, work: &str, day: &str) -> Result<FetchedSubtitlePack, SubtitlePackError> {
        if !safe_work(work) || !is_day(day) {
            return Err(SubtitlePackError::Unavailable(
                "not a work and day the archive names".to_owned(),
            ));
        }
        let listed = self.listed(true).map_err(index_failure)?;
        if !listed
            .subtitle_packs(work)
            .iter()
            .any(|pack| pack.day == day)
        {
            return Err(SubtitlePackError::Unavailable(format!(
                "the index no longer lists subtitles of {work} {day}"
            )));
        }
        let folder = format!("{OVERLAYS}/{work}/{SUBTITLES_FOLDER}/{day}");
        let manifest = self
            .files
            .read(&format!("{folder}/{MANIFEST_FILE}"), MAX_SMALL_BYTES)
            .map_err(file_failure)?;
        let manifest = SubtitlePackManifest::read(&manifest, work, day)
            .map_err(SubtitlePackError::Unavailable)?;
        let zip = self
            .files
            .read(
                &format!("{folder}/{}", manifest.file.name),
                manifest.file.bytes,
            )
            .map_err(file_failure)?;
        if !zip_matches(&zip, &manifest) {
            return Err(SubtitlePackError::Unavailable(format!(
                "{} does not match {MANIFEST_FILE}; it may still be uploading",
                manifest.file.name
            )));
        }
        Ok(FetchedSubtitlePack { manifest, zip })
    }
}

fn index_failure(unlisted: Unlisted) -> SubtitlePackError {
    match unlisted {
        Unlisted::File(error) => file_failure(error),
        Unlisted::Invalid(error) => SubtitlePackError::Unavailable(error.to_string()),
    }
}

fn file_failure(error: FileError) -> SubtitlePackError {
    match error {
        FileError::SignedOut => SubtitlePackError::SignedOut,
        FileError::Forbidden => SubtitlePackError::Refused,
        FileError::NotFound => SubtitlePackError::Unavailable("not in the archive".to_owned()),
        FileError::Other(message) => SubtitlePackError::Unavailable(message),
    }
}

fn zip_matches(zip: &[u8], manifest: &SubtitlePackManifest) -> bool {
    zip.len() as u64 == manifest.file.bytes
        && hex::encode(Sha256::digest(zip)) == manifest.file.sha256.to_ascii_lowercase()
}

/// `<cache>/subtitles/packs`: each work's pack in `<WORK>/<day>/`, its
/// manifest written last as the mark that the folder is whole. Deleting any
/// of it only means the pack is offered and fetched again.
pub struct SubtitlePackFolder {
    root: PathBuf,
}

impl SubtitlePackFolder {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }

    fn whole(&self, work: &str, day: &str) -> Option<KeptSubtitlePack> {
        let folder = self.root.join(work).join(day);
        let manifest = read_small(&folder.join(MANIFEST_FILE))?;
        let manifest = SubtitlePackManifest::read(&manifest, work, day).ok()?;
        let complete = manifest.files().all(|file| {
            fs::symlink_metadata(folder.join(&file.name))
                .is_ok_and(|metadata| metadata.is_file() && metadata.len() == file.bytes)
        });
        complete.then(|| KeptSubtitlePack {
            manifest,
            folder: folder.to_string_lossy().into_owned(),
        })
    }
}

impl SubtitlePackCache for SubtitlePackFolder {
    fn kept(&self, work: &str) -> Result<Option<KeptSubtitlePack>, SubtitlePackError> {
        if !safe_work(work) {
            return Ok(None);
        }
        let entries = match fs::read_dir(self.root.join(work)) {
            Ok(entries) => entries,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(cache_failure(error)),
        };
        let mut days = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| is_day(name))
            .collect::<Vec<_>>();
        days.sort_unstable();
        Ok(days.iter().rev().find_map(|day| self.whole(work, day)))
    }

    fn keep(&self, pack: &FetchedSubtitlePack) -> Result<(), SubtitlePackError> {
        let manifest = &pack.manifest;
        let (work, day) = (manifest.work.as_str(), manifest.version.as_str());
        let manifest_bytes = serde_json::to_vec(manifest).map_err(cache_failure)?;
        if !safe_work(work)
            || SubtitlePackManifest::read(&manifest_bytes, work, day).is_err()
            || !zip_matches(&pack.zip, manifest)
        {
            return Err(SubtitlePackError::Unavailable(
                "the pack does not match its manifest".to_owned(),
            ));
        }
        let work_folder = self.root.join(work);
        fs::create_dir_all(&work_folder).map_err(cache_failure)?;
        let staging = work_folder.join(format!(
            ".part-{day}-{}-{}",
            std::process::id(),
            STAGING_SEQUENCE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&staging).map_err(cache_failure)?;
        let unpacked = unpack(&pack.zip, manifest, &staging)
            .and_then(|()| write_new(&staging.join(MANIFEST_FILE), &manifest_bytes));
        if let Err(error) = unpacked {
            let _ = fs::remove_dir_all(&staging);
            return Err(error);
        }
        let target = work_folder.join(day);
        if fs::symlink_metadata(&target).is_ok() {
            let aside = work_folder.join(format!(".old-{day}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&aside);
            fs::rename(&target, &aside).map_err(cache_failure)?;
        }
        if let Err(error) = fs::rename(&staging, &target) {
            let _ = fs::remove_dir_all(&staging);
            return Err(cache_failure(error));
        }
        for entry in fs::read_dir(&work_folder)
            .map_err(cache_failure)?
            .filter_map(Result::ok)
        {
            if entry.file_name() != day {
                let path = entry.path();
                let _ = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    fs::remove_dir_all(path)
                } else {
                    fs::remove_file(path)
                };
            }
        }
        Ok(())
    }
}

/// Writes the files the manifest lists, each checked against its size and
/// SHA-256, into `folder`, and nothing else: an entry it does not list, a
/// link, an encrypted entry or a file missing refuses the whole pack.
fn unpack(
    zip: &[u8],
    manifest: &SubtitlePackManifest,
    folder: &Path,
) -> Result<(), SubtitlePackError> {
    let refused =
        |reason: String| SubtitlePackError::Unavailable(format!("the pack's zip {reason}"));
    let listed = manifest
        .files()
        .map(|file| (file.name.as_bytes(), file))
        .collect::<HashMap<_, _>>();
    let total = manifest.files().map(|file| file.bytes).sum::<u64>();
    if total > MAX_SUBTITLE_PACK_BYTES {
        return Err(refused("unpacks to more than a pack may".to_owned()));
    }
    let mut archive = ZipArchive::new(Cursor::new(zip))
        .map_err(|error| refused(format!("cannot be read: {error}")))?;
    if archive.len() > listed.len() + 1 {
        return Err(refused("holds files its manifest does not list".to_owned()));
    }
    let names = archive
        .file_names_raw()
        .map(<[u8]>::to_vec)
        .collect::<Vec<_>>();
    if let Some(name) = names.iter().find(|name| {
        name.as_slice() != SUBS_ENTRY.as_bytes() && !listed.contains_key(name.as_slice())
    }) {
        return Err(refused(format!(
            "holds {}, which its manifest does not list",
            String::from_utf8_lossy(name)
        )));
    }
    fs::create_dir(folder.join("subs")).map_err(cache_failure)?;
    for (name, file) in &listed {
        let mut entry = archive
            .index_for_name_raw(name)
            .ok_or_else(|| refused(format!("lacks {}", file.name)))
            .and_then(|index| {
                archive
                    .by_index(index)
                    .map_err(|error| refused(format!("{}: {error}", file.name)))
            })?;
        if !entry.is_file() || entry.encrypted() {
            return Err(refused(format!(
                "holds {} as a link, a folder or encrypted",
                file.name
            )));
        }
        if entry.size() != file.bytes {
            return Err(refused(format!(
                "holds {} of {} bytes, not {}",
                file.name,
                entry.size(),
                file.bytes
            )));
        }
        let mut bytes = Vec::with_capacity(file.bytes as usize);
        (&mut entry)
            .take(file.bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|error| refused(format!("{}: {error}", file.name)))?;
        if bytes.len() as u64 != file.bytes
            || hex::encode(Sha256::digest(&bytes)) != file.sha256.to_ascii_lowercase()
        {
            return Err(refused(format!(
                "holds {} with other text than listed",
                file.name
            )));
        }
        write_new(&folder.join(&file.name), &bytes)?;
    }
    Ok(())
}

/// A file that must not be there yet, so that nothing planted in its place
/// is written through.
fn write_new(path: &Path, bytes: &[u8]) -> Result<(), SubtitlePackError> {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .and_then(|mut file| file.write_all(bytes))
        .map_err(cache_failure)
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_SMALL_BYTES {
        return None;
    }
    fs::read(path).ok()
}

fn cache_failure(error: impl std::fmt::Display) -> SubtitlePackError {
    SubtitlePackError::Cache(error.to_string())
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    use super::*;
    use crate::pack::FolderFiles;

    const WORK: &str = "RJ01";
    const DAY: &str = "2024-05-01";
    const MADE: &str = "2026-12-20T12:00:00Z";

    fn vtt(text: &str) -> Vec<u8> {
        format!("WEBVTT\n\n00:00:01.000 --> 00:00:02.000\n{text}\n").into_bytes()
    }

    fn zip_of(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        for (name, bytes) in entries {
            if name.ends_with('/') {
                zip.add_directory(*name, options).unwrap();
            } else {
                zip.start_file(*name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
        }
        zip.finish().unwrap().into_inner()
    }

    fn files() -> Vec<(&'static str, Vec<u8>)> {
        vec![
            ("subs/01_opening.ja.vtt", vtt("見本")),
            ("subs/01_opening.en.vtt", vtt("Made up")),
            ("subs/ﾄﾗｯｸ02.ja.vtt", vtt("見本二")),
        ]
    }

    /// A manifest listing `files()`, for a zip `zip`.
    fn manifest_for(zip: &[u8], day: &str, made: &str) -> serde_json::Value {
        let file = |name: &str| {
            let bytes = &files()
                .into_iter()
                .find(|(entry, _)| *entry == name)
                .unwrap()
                .1;
            json!({"name": name, "bytes": bytes.len(), "sha256": hex::encode(Sha256::digest(bytes))})
        };
        json!({
            "kind": "subtitles", "format": 1, "work": WORK, "version": day,
            "languages": ["ja", "en"], "made": made, "reviewed": false, "tool": "made-up 1.0",
            "file": {"name": "subs.zip", "bytes": zip.len(), "sha256": hex::encode(Sha256::digest(zip))},
            "tracks": [
                {"stem": "01_opening", "duration_ms": 60_000, "cues": 1,
                 "files": {"ja": file("subs/01_opening.ja.vtt"), "en": file("subs/01_opening.en.vtt")},
                 "audio": [{"path": "mp3/01_opening.mp3", "bytes": 1000, "sha256": "a".repeat(64)}]},
                {"stem": "ﾄﾗｯｸ02", "duration_ms": 120_000, "cues": 1,
                 "files": {"ja": file("subs/ﾄﾗｯｸ02.ja.vtt")}, "audio": []}
            ]
        })
    }

    fn good_zip() -> Vec<u8> {
        let files = files();
        let mut entries = vec![("subs/", &b""[..])];
        entries.extend(files.iter().map(|(name, bytes)| (*name, bytes.as_slice())));
        zip_of(&entries)
    }

    /// The pack folder of `day` and the index, as the owner publishes them.
    fn publish(root: &Path, day: &str, made: &str, zip: &[u8]) {
        let folder = root.join(format!("{WORK}/subs/{day}"));
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("subs.zip"), zip).unwrap();
        fs::write(
            folder.join(MANIFEST_FILE),
            manifest_for(zip, day, made).to_string(),
        )
        .unwrap();
        let index = root.join("index.json");
        let mut value = fs::read(&index)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .unwrap_or_else(|| json!({"format": 1, "works": {}}));
        value["subtitles"][WORK][day] = json!({"format": 1, "made": made});
        fs::write(index, value.to_string()).unwrap();
    }

    fn fetched(zip: Vec<u8>, day: &str, made: &str) -> FetchedSubtitlePack {
        let manifest = manifest_for(&zip, day, made).to_string();
        FetchedSubtitlePack {
            manifest: SubtitlePackManifest::read(manifest.as_bytes(), WORK, day).unwrap(),
            zip,
        }
    }

    #[test]
    fn lists_and_downloads_a_pack_and_refuses_one_that_does_not_match() {
        let root = tempfile::tempdir().unwrap();
        let packs = ArchivePacks::new(Arc::new(FolderFiles::new(root.path().to_owned())));
        assert_eq!(PublishedSubtitlePacks::listed(&packs, WORK).unwrap(), []);

        publish(root.path(), DAY, MADE, &good_zip());
        let packs = ArchivePacks::new(Arc::new(FolderFiles::new(root.path().to_owned())));
        assert_eq!(
            PublishedSubtitlePacks::listed(&packs, WORK).unwrap(),
            [ListedSubtitlePack {
                day: DAY.to_owned(),
                made: MADE.to_owned()
            }]
        );
        let pack = packs.download(WORK, DAY).unwrap();
        assert_eq!(pack.zip, good_zip());
        assert_eq!(pack.manifest.tracks.len(), 2);

        assert!(matches!(
            packs.download(WORK, "2020-01-01"),
            Err(SubtitlePackError::Unavailable(_))
        ));
        fs::write(
            root.path().join(format!("{WORK}/subs/{DAY}/subs.zip")),
            b"cut",
        )
        .unwrap();
        assert!(matches!(
            packs.download(WORK, DAY),
            Err(SubtitlePackError::Unavailable(_))
        ));
        let manifest = root
            .path()
            .join(format!("{WORK}/subs/{DAY}/{MANIFEST_FILE}"));
        let mut value: serde_json::Value =
            serde_json::from_slice(&fs::read(&manifest).unwrap()).unwrap();
        for (key, refused) in [("kind", json!("translation")), ("format", json!(2))] {
            let mut changed = value.clone();
            changed[key] = refused;
            fs::write(&manifest, changed.to_string()).unwrap();
            assert!(matches!(
                packs.download(WORK, DAY),
                Err(SubtitlePackError::Unavailable(_))
            ));
        }
        value["work"] = json!("RJ02");
        fs::write(&manifest, value.to_string()).unwrap();
        assert!(packs.download(WORK, DAY).is_err());
    }

    #[test]
    fn lists_only_well_formed_packs_in_this_format() {
        let root = tempfile::tempdir().unwrap();
        let index = json!({"format": 1, "works": {}, "subtitles": {
            "RJ01": {"2024-05-01": {"format": 1, "made": MADE}, "2025-01-01": {"format": 2, "made": MADE},
                     "soon": {"format": 1, "made": MADE}, "2023-01-02": {"format": 1, "made": "x"}},
            "../x": {"2024-05-01": {"format": 1, "made": MADE}},
            "RJ02": ["2024-05-01"]
        }});
        fs::write(root.path().join("index.json"), index.to_string()).unwrap();
        let packs = ArchivePacks::new(Arc::new(FolderFiles::new(root.path().to_owned())));
        assert_eq!(
            PublishedSubtitlePacks::listed(&packs, WORK).unwrap(),
            [ListedSubtitlePack {
                day: DAY.to_owned(),
                made: MADE.to_owned()
            }]
        );
        assert_eq!(PublishedSubtitlePacks::listed(&packs, "RJ02").unwrap(), []);
        assert_eq!(PublishedSubtitlePacks::listed(&packs, "../x").unwrap(), []);
    }

    #[test]
    fn tells_a_signed_out_player_from_a_refused_account() {
        struct Refusing(FileError);
        impl crate::pack::ArchiveFiles for Refusing {
            fn read(&self, _path: &str, _limit: u64) -> Result<Vec<u8>, FileError> {
                Err(self.0.clone())
            }
        }
        for (error, expected) in [
            (FileError::SignedOut, SubtitlePackError::SignedOut),
            (FileError::Forbidden, SubtitlePackError::Refused),
        ] {
            let packs = ArchivePacks::new(Arc::new(Refusing(error)));
            assert_eq!(
                PublishedSubtitlePacks::listed(&packs, WORK),
                Err(expected.clone())
            );
            assert_eq!(packs.download(WORK, DAY), Err(expected));
        }
    }

    #[test]
    fn keeps_one_whole_pack_per_work_and_a_newer_one_replaces_it() {
        let cache = tempfile::tempdir().unwrap();
        let folder = SubtitlePackFolder::new(cache.path().join("subtitles/packs"));
        assert_eq!(folder.kept(WORK).unwrap(), None);

        folder
            .keep(&fetched(good_zip(), "2023-01-02", MADE))
            .unwrap();
        folder.keep(&fetched(good_zip(), DAY, MADE)).unwrap();
        let kept = folder.kept(WORK).unwrap().unwrap();
        assert_eq!(kept.manifest.version, DAY);
        let day_folder = cache.path().join("subtitles/packs").join(WORK).join(DAY);
        assert_eq!(kept.folder, day_folder.to_string_lossy());
        assert_eq!(
            fs::read(day_folder.join("subs/ﾄﾗｯｸ02.ja.vtt")).unwrap(),
            vtt("見本二")
        );
        let mut left = fs::read_dir(cache.path().join(format!("subtitles/packs/{WORK}")))
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>();
        left.sort();
        assert_eq!(left, [DAY]);

        folder
            .keep(&fetched(good_zip(), DAY, "2026-12-21T08:00:00Z"))
            .unwrap();
        assert_eq!(
            folder.kept(WORK).unwrap().unwrap().manifest.made,
            "2026-12-21T08:00:00Z"
        );

        fs::remove_file(day_folder.join("subs/01_opening.en.vtt")).unwrap();
        assert_eq!(folder.kept(WORK).unwrap(), None);
        fs::remove_dir_all(cache.path().join("subtitles")).unwrap();
        assert_eq!(folder.kept(WORK).unwrap(), None);
        folder.keep(&fetched(good_zip(), DAY, MADE)).unwrap();
        assert_eq!(folder.kept(WORK).unwrap().unwrap().manifest.made, MADE);
    }

    #[test]
    fn unpacks_only_the_files_its_manifest_lists_as_listed() {
        let files = files();
        let listed = files
            .iter()
            .map(|(name, bytes)| (*name, bytes.as_slice()))
            .collect::<Vec<_>>();
        let with = |extra: (&'static str, &'static [u8])| {
            let mut entries = listed.clone();
            entries.push(extra);
            zip_of(&entries)
        };
        let other_text = vtt("Other");
        let mut changed = listed.clone();
        changed[1] = ("subs/01_opening.en.vtt", other_text.as_slice());
        let link = {
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            let options = SimpleFileOptions::default();
            for (name, bytes) in &listed[..2] {
                zip.start_file(*name, options).unwrap();
                zip.write_all(bytes).unwrap();
            }
            zip.add_symlink("subs/ﾄﾗｯｸ02.ja.vtt", "../../outside.vtt", options)
                .unwrap();
            zip.finish().unwrap().into_inner()
        };
        let cases = [
            ("outside", with(("../01_opening.ja.vtt", b"x"))),
            ("link", link),
            ("unlisted", with(("subs/03.ja.vtt", b"x"))),
            ("missing", zip_of(&listed[..2])),
            ("other text", zip_of(&changed)),
            ("not a zip", b"not a zip".to_vec()),
        ];
        for (reason, zip) in cases {
            let cache = tempfile::tempdir().unwrap();
            let folder = SubtitlePackFolder::new(cache.path().to_owned());
            assert!(folder.keep(&fetched(zip, DAY, MADE)).is_err(), "{reason}");
            assert_eq!(folder.kept(WORK).unwrap(), None, "{reason}");
            let left = fs::read_dir(cache.path().join(WORK)).map_or(0, Iterator::count);
            assert_eq!(left, 0, "{reason}");
        }

        let cache = tempfile::tempdir().unwrap();
        let folder = SubtitlePackFolder::new(cache.path().to_owned());
        let mut pack = fetched(good_zip(), DAY, MADE);
        pack.zip[0] ^= 1;
        assert!(matches!(
            folder.keep(&pack),
            Err(SubtitlePackError::Unavailable(_))
        ));
        assert!(!cache.path().join(WORK).exists());
    }
}

//! The real folders of an audio work, to pick what plays from (ADR 0116,
//! ADR 0117).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use dla_detection::{WorkAudio, classify_media_type, natural_cmp};
use dla_domain::{
    installation::{Installation, InstallationId, MediaType, RelativePath},
    media::AudioSource,
};
use serde::Serialize;

use super::{
    MediaError, MediaSelection, MediaService, SetSize, checked_ordinal, compare_manual_order,
    manual_order, parent_path,
};

/// The files looked at before the listing stops.
const MAX_FILES: usize = 20_000;
/// The files that are not audio listed of one folder; the rest is counted.
const MAX_OTHER_FILES: usize = 200;

const TEXT: [&str; 15] = [
    "txt", "md", "rtf", "pdf", "htm", "html", "doc", "docx", "csv", "lrc", "vtt", "srt", "ass",
    "ssa", "log",
];

/// The files below a folder, with paths from the root. Hidden and system
/// files are left out, and links are not followed.
pub trait WorkFolderReader: Send + Sync {
    /// Reads the folder `within` the root, or the root itself when it is
    /// empty, and stops after `limit` files.
    fn read_folder(
        &self,
        root_path: &str,
        within: &str,
        limit: usize,
    ) -> Result<FolderFiles, MediaError>;

    /// Whether a file below the root is there.
    fn has_file(&self, root_path: &str, path: &RelativePath) -> bool;
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct FolderFiles {
    pub files: Vec<(RelativePath, u64)>,
    /// False where the limit or a folder that cannot be read left files out.
    pub complete: bool,
}

/// An audio work's folders and files as they are on disk.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFiles {
    /// The folder all of it is in, empty where that is the root of the paths.
    pub root: String,
    /// The folders with files below them, the work's own among them.
    pub folders: Vec<AudioFolder>,
    pub files: Vec<AudioFile>,
    /// What plays together and is no folder's own list.
    pub sets: Vec<AudioFileSet>,
    /// The folder or set that is what the launcher picks; none where that is
    /// the top folder's own list.
    pub automatic: Option<AudioSource>,
    /// All audio is always listed; false where other files were left out.
    pub complete: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFolder {
    pub path: String,
    /// What it plays: the audio directly in it, or of a folder without any,
    /// that in the folders below, each recording once.
    pub tracks: u32,
    /// Those tracks, in order, where they are not just the audio in it.
    pub plays: Vec<RelativePath>,
    pub size_bytes: Option<u64>,
    pub largest_track_bytes: Option<u64>,
    pub lossless: bool,
    /// The audio and all files, also in the folders below.
    pub audio: u32,
    pub files: u32,
    pub total_bytes: u64,
    /// Its own files that are not listed.
    pub unlisted: u32,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFileSet {
    /// The folder it is in, as `AudioFolder::path`.
    pub folder: String,
    pub source: AudioSource,
    /// Its tracks are the folder's own files.
    pub own: bool,
    pub tracks: Vec<RelativePath>,
    pub size_bytes: Option<u64>,
    pub largest_track_bytes: Option<u64>,
    pub lossless: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFile {
    pub path: RelativePath,
    pub kind: AudioFileKind,
    pub size_bytes: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum AudioFileKind {
    Audio,
    Picture,
    Text,
    Other,
}

impl MediaService {
    /// The folders and files of an audio work, to pick what plays from.
    pub fn audio_files(&self, installation_id: &InstallationId) -> Result<AudioFiles, MediaError> {
        let reader = self
            .work_folders
            .as_ref()
            .ok_or(MediaError::UnsupportedAction)?;
        let (installation, selection) = self.audio_work(installation_id)?;
        let sizes = self.audio_sizes(&installation, &selection)?;
        let hidden = hidden_files(&installation, &selection);
        let root = work_folder(&installation, &selection);
        let alone = root.is_none();
        let found = match root {
            Some(root) => reader.read_folder(&selection.root_path, root, MAX_FILES)?,
            // A single file among other works.
            None => FolderFiles {
                files: Vec::new(),
                complete: false,
            },
        };
        let mut files = found
            .files
            .into_iter()
            .filter(|(path, _)| !hidden.contains(path))
            .map(|(path, size)| AudioFile {
                kind: if sizes.contains_key(&path) {
                    AudioFileKind::Audio
                } else {
                    other_kind(&path)
                },
                size_bytes: Some(size),
                path,
            })
            .collect::<Vec<_>>();
        if !found.complete {
            let listed = files
                .iter()
                .map(|file| file.path.clone())
                .collect::<HashSet<_>>();
            files.extend(
                sizes
                    .iter()
                    .filter(|(path, _)| !listed.contains(*path))
                    .map(|(path, size)| AudioFile {
                        path: path.clone(),
                        kind: AudioFileKind::Audio,
                        size_bytes: *size,
                    }),
            );
        }
        let manual_order = manual_order(&installation);
        files.sort_by(|left, right| {
            let folders = [left, right].map(|file| parent_path(file.path.as_str()));
            natural_cmp(folders[0], folders[1])
                .then_with(|| folders[0].cmp(folders[1]))
                .then_with(|| compare_manual_order(&left.path, &right.path, &manual_order))
                .then_with(|| natural_cmp(left.path.as_str(), right.path.as_str()))
                .then_with(|| left.path.cmp(&right.path))
        });
        let root = shared_folder(&files, root.unwrap_or_default()).to_owned();
        let paths = sizes.keys().cloned().collect::<Vec<_>>();
        let audio = WorkAudio::read(&paths);
        let sets = audio
            .sets(&root)
            .into_iter()
            .map(|set| {
                let size = SetSize::of(&set.tracks, &sizes)?;
                Ok(AudioFileSet {
                    folder: set.folder,
                    source: set.source,
                    own: set.own,
                    tracks: set.tracks,
                    size_bytes: size.size_bytes,
                    largest_track_bytes: size.largest_track_bytes,
                    lossless: size.lossless,
                })
            })
            .collect::<Result<Vec<_>, MediaError>>()?;
        let picked = audio
            .tracks(&AudioSource::Automatic)
            .into_iter()
            .map(|track| track.relative_path)
            .collect::<BTreeSet<_>>();
        let automatic = audio.folder_that_plays(&picked, &root).or_else(|| {
            sets.iter()
                .find(|set| set.tracks.iter().cloned().collect::<BTreeSet<_>>() == picked)
                .map(|set| set.source.clone())
        });
        let mut folders = folders_of(&root, &files, &sizes, &audio)?;
        files.retain(|file| {
            if file.kind == AudioFileKind::Audio {
                return true;
            }
            let Some(folder) = folders.get_mut(parent_path(file.path.as_str())) else {
                return false;
            };
            folder.others += 1;
            folder.others <= MAX_OTHER_FILES
        });
        Ok(AudioFiles {
            root,
            sets,
            automatic,
            folders: folders
                .into_values()
                .map(|counted| {
                    Ok(AudioFolder {
                        unlisted: checked_ordinal(counted.others.saturating_sub(MAX_OTHER_FILES))?,
                        ..counted.folder
                    })
                })
                .collect::<Result<_, MediaError>>()?,
            files,
            complete: found.complete || alone,
        })
    }
}

struct CountedFolder {
    folder: AudioFolder,
    /// The files directly in it that are not audio.
    others: usize,
}

#[derive(Default)]
struct Below {
    audio: usize,
    /// The audio directly in it.
    own_audio: usize,
    files: usize,
    bytes: u64,
}

fn folders_of(
    root: &str,
    files: &[AudioFile],
    sizes: &BTreeMap<RelativePath, Option<u64>>,
    audio: &WorkAudio<'_>,
) -> Result<BTreeMap<String, CountedFolder>, MediaError> {
    let mut counts = BTreeMap::<&str, Below>::from([(root, Below::default())]);
    for file in files {
        let own = parent_path(file.path.as_str());
        let mut folder = file.path.as_str();
        while folder != root {
            folder = parent_path(folder);
            let below = counts.entry(folder).or_default();
            below.files += 1;
            let audio = usize::from(file.kind == AudioFileKind::Audio);
            below.audio += audio;
            below.own_audio += if folder == own { audio } else { 0 };
            below.bytes += file.size_bytes.unwrap_or_default();
            if folder.is_empty() {
                break;
            }
        }
    }
    counts
        .into_iter()
        .map(|(path, below)| {
            let source = if path.is_empty() {
                AudioSource::TopFolder
            } else {
                AudioSource::Folder(RelativePath::parse(path).map_err(MediaError::inventory)?)
            };
            let tracks: Vec<RelativePath> = if below.audio > 0 {
                audio
                    .tracks(&source)
                    .into_iter()
                    .map(|track| track.relative_path)
                    .collect()
            } else {
                Vec::new()
            };
            let size = SetSize::of(&tracks, sizes)?;
            let all_of_its_own = below.own_audio > 0 && tracks.len() == below.own_audio;
            Ok((
                path.to_owned(),
                CountedFolder {
                    folder: AudioFolder {
                        path: path.to_owned(),
                        tracks: size.tracks,
                        plays: if all_of_its_own { Vec::new() } else { tracks },
                        size_bytes: size.size_bytes,
                        largest_track_bytes: size.largest_track_bytes,
                        lossless: size.lossless,
                        audio: checked_ordinal(below.audio)?,
                        files: checked_ordinal(below.files)?,
                        total_bytes: below.bytes,
                        unlisted: 0,
                    },
                    others: 0,
                },
            ))
        })
        .collect()
}

/// The deepest folder all the files are in, below `root`.
fn shared_folder<'a>(files: &'a [AudioFile], root: &'a str) -> &'a str {
    let mut files = files.iter();
    let Some(first) = files.next() else {
        return root;
    };
    files.fold(parent_path(first.path.as_str()), |mut shared, file| {
        while !shared.is_empty()
            && !file
                .path
                .as_str()
                .strip_prefix(shared)
                .is_some_and(|rest| rest.starts_with('/'))
        {
            shared = parent_path(shared);
        }
        shared
    })
}

/// The folder that holds the work and nothing else, from the root of its
/// paths: none for a single file in a folder of other works.
pub(super) fn work_folder<'a>(
    installation: &'a Installation,
    selection: &MediaSelection,
) -> Option<&'a str> {
    if selection.prepared {
        return Some("");
    }
    installation.added_folder()
}

/// The files the player took out of the work.
fn hidden_files(installation: &Installation, selection: &MediaSelection) -> HashSet<RelativePath> {
    installation
        .overrides
        .content_items
        .iter()
        .filter(|item| item.ignored && !selection.prepared)
        .map(|item| item.relative_path.clone())
        .collect()
}

fn other_kind(path: &RelativePath) -> AudioFileKind {
    let extension = path
        .as_str()
        .rsplit_once('.')
        .map(|(_, extension)| extension.to_ascii_lowercase());
    if classify_media_type(path) == MediaType::Image {
        AudioFileKind::Picture
    } else if extension.is_some_and(|extension| TEXT.contains(&extension.as_str())) {
        AudioFileKind::Text
    } else {
        AudioFileKind::Other
    }
}

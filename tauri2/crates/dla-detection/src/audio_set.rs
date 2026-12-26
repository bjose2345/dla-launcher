//! What of a work's audio plays: the launcher's pick when the player chose
//! nothing, what each folder plays, and the sets no folder holds (ADR 0116).
//!
//! A voice work ships its recordings in several versions (formats, with and
//! without sound effects) and splits them over folders. The words in the
//! folder and file names tell the versions apart; what is left of a name
//! tells the recording.

use std::{
    cmp::Ordering,
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
};

use dla_domain::{
    installation::RelativePath,
    media::{AudioSource, AudioVersion},
};

use crate::file_names::{folded_name, natural_cmp};

/// One track of a list that plays.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioTrack {
    pub relative_path: RelativePath,
    /// The place of the track's part of the work, main parts first. Tracks of
    /// one part share it.
    pub part: u32,
    pub bonus: bool,
    /// The file's name without its version words, to sort by within a part
    /// whose tracks come from folders of several versions.
    pub name: String,
    /// The other versions of the recording, left out of the list.
    pub copies: Vec<RelativePath>,
}

/// Tracks that play together where no folder of the work holds just them:
/// two formats side by side in one folder, or one spread over several.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AudioSet {
    /// The folder it is in, empty for the top one.
    pub folder: String,
    pub source: AudioSource,
    /// Its tracks are the folder's own files. A folder with such sets has
    /// each of its own files in one of them.
    pub own: bool,
    pub tracks: Vec<RelativePath>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Word {
    /// Names a format or a quality.
    Version,
    /// The unit of a quality after its number: 320kbps, 96 kHz, 24bit.
    Unit,
    /// Sound that a version may leave out.
    Effects,
    /// Before the effects ("no SE") or after them ("SEなし").
    WithoutBefore,
    WithoutAfter,
    WithBefore,
    WithAfter,
    /// Names a version without effects by itself.
    Quiet,
    Main,
    Bonus,
    Trial,
    /// What a trial word may run into: "サンプルボイス".
    AfterTrial,
    /// Says nothing beside a version word: "MP3版", "SEなし差分".
    Filler,
}

/// The words of file names, folded (lower case, full-width kana, half-width
/// Latin letters). A space stands for any separator or none. A Latin word
/// must stand alone: "main" is not found in "remain".
const WORDS: &[(Word, &[&str])] = &[
    (
        Word::Version,
        &[
            "mp3",
            "wav",
            "wave",
            "flac",
            "m4a",
            "aac",
            "alac",
            "ogg",
            "opus",
            "wma",
            "lossless",
            "ロスレス",
            "hi res",
            "high res",
            "high resolution",
            "ハイレゾ",
            "高音質",
            "圧縮",
        ],
    ),
    (Word::Unit, &["kbps", "k hz", "bit", "bits"]),
    (
        Word::Effects,
        &[
            "se",
            "sfx",
            "bgm",
            "sound effects",
            "sound effect",
            "効果音",
            "環境音",
            "se音",
        ],
    ),
    (Word::WithoutBefore, &["no", "non", "without"]),
    (
        Word::WithoutAfter,
        &[
            "なし",
            "無し",
            "ナシ",
            "無",
            "ない",
            "抜き",
            "カット",
            "オフ",
            "off",
            "less",
            "free",
            "cut",
        ],
    ),
    (Word::WithBefore, &["with"]),
    (
        Word::WithAfter,
        &["あり", "有り", "アリ", "有", "入り", "付き", "オン", "on"],
    ),
    (
        Word::Quiet,
        &[
            "voice only",
            "ボイスのみ",
            "声のみ",
            "音声のみ",
            "se差分",
            "なし版",
            "無し版",
            "nse",
            "なしver",
            "無しver",
            "なしバージョン",
            "無しバージョン",
        ],
    ),
    (Word::Main, &["本編", "main"]),
    (
        Word::Bonus,
        &[
            "bonus",
            "bonuses",
            "bonus track",
            "bonus tracks",
            "extra",
            "extras",
            "tokuten",
            "omake",
            "特典",
            "おまけ",
            "オマケ",
        ],
    ),
    (
        Word::Trial,
        &["体験版", "trial", "sample", "samples", "サンプル"],
    ),
    (
        Word::AfterTrial,
        &[
            "音声",
            "ボイス",
            "トラック",
            "版",
            "用",
            "データ",
            "まとめ",
            "詰め合わせ",
        ],
    ),
    (
        Word::Filler,
        &[
            "版",
            "ver",
            "version",
            "バージョン",
            "データ",
            "ファイル",
            "形式",
            "音声",
            "音源",
            "差分",
            "audio",
        ],
    ),
];

/// Best first; an unknown format comes last.
const FORMATS: &[&[&str]] = &[
    &["mp3"],
    &["m4a", "aac"],
    &["ogg", "opus"],
    &["flac"],
    &["wav"],
];

/// Words a track's name has whatever it holds.
const TRACK_WORDS: &[&str] = &["track", "tr", "trk", "トラック", "part", "パート"];

/// Of the names two folders share, how many must be the same for them to
/// hold two versions of one part.
const SAME_NAMES_PERCENT: usize = 80;

#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
enum Effects {
    With,
    #[default]
    Unsaid,
    Without,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
struct Name {
    /// What the name says once version words are gone; equal for two
    /// versions of the same thing.
    key: String,
    /// The same with its numbers and main words, to sort by.
    order: String,
    versions: BTreeSet<String>,
    effects: Effects,
    bonus: bool,
    trial: bool,
}

/// The tracks the launcher plays of a work's audio files when the player
/// chose nothing.
pub fn automatic_audio(paths: &[RelativePath]) -> Vec<AudioTrack> {
    WorkAudio::read(paths).tracks(&AudioSource::Automatic)
}

/// A work's audio files, read once for what plays and what can be chosen.
pub struct WorkAudio<'a> {
    files: Vec<AudioFile<'a>>,
    /// The files of each recording, by their place in `files`.
    recordings: Vec<Vec<usize>>,
}

impl<'a> WorkAudio<'a> {
    pub fn read(paths: &'a [RelativePath]) -> Self {
        let mut files = read_files(paths);
        let trials_only = files.iter().all(|file| file.trial);
        let parts = same_parts(
            &files
                .iter()
                .filter(|file| trials_only || !file.trial)
                .collect::<Vec<_>>(),
        );
        for file in &mut files {
            if let Some(part) = parts.get(file.folder) {
                file.part.clone_from(part);
            }
        }
        let mut recordings = BTreeMap::<_, Vec<usize>>::new();
        for (at, file) in files.iter().enumerate() {
            recordings
                .entry((file.trial, &file.part, &file.recording))
                .or_default()
                .push(at);
        }
        let recordings = recordings.into_values().collect::<Vec<_>>();
        for (number, recording) in recordings.iter().enumerate() {
            // Beside a version that says it has the effects, one that says
            // nothing is the one without.
            let with = recording
                .iter()
                .any(|at| files[*at].effects == Effects::With);
            for at in recording {
                let file = &mut files[*at];
                file.number = number;
                file.plain =
                    file.effects == Effects::Without || with && file.effects == Effects::Unsaid;
            }
        }
        Self { files, recordings }
    }

    /// The tracks of `source` in order; none when the work has none of it.
    /// The player's own list is not here: `listed` plays its files.
    ///
    /// Automatic plays main parts in order and bonus tracks last. Of each
    /// recording one version is kept: with sound effects before without,
    /// then the most widely played format. Files that differ in nothing a
    /// version word says are never taken for copies.
    pub fn tracks(&self, source: &AudioSource) -> Vec<AudioTrack> {
        match source {
            AudioSource::Automatic => self.one_of_each(self.main_of(self.files.iter().collect())),
            AudioSource::Version(version) => self.in_version(version),
            AudioSource::TopFolder => self.in_folder(""),
            AudioSource::Folder(folder) => self.in_folder(folder.as_str()),
            AudioSource::List => Vec::new(),
            AudioSource::Picked(paths) => self.listed(paths),
        }
    }

    /// Just the files of `paths` that the work has, in that order.
    pub fn listed(&self, paths: &[RelativePath]) -> Vec<AudioTrack> {
        let files = self
            .files
            .iter()
            .map(|file| (file.path, file))
            .collect::<HashMap<_, _>>();
        let mut listed = HashSet::new();
        self.each_file(
            &paths
                .iter()
                .filter(|path| listed.insert(*path))
                .filter_map(|path| files.get(path).copied())
                .collect::<Vec<_>>(),
        )
    }

    /// The sets of the work below `root` that are not what one of its
    /// folders plays. The deepest folder that holds a whole set has it.
    pub fn sets(&self, root: &str) -> Vec<AudioSet> {
        let folders = self.folders_below(root);
        let mut known = folders
            .iter()
            .filter(|folder| **folder != root)
            .map(|folder| paths_of(&self.in_folder(folder)))
            .collect::<HashSet<_>>();
        let mut sets = Vec::new();
        let mut add = |folder: &str, source: AudioSource, own: bool, tracks: Vec<AudioTrack>| {
            // Every file of a folder in two versions is in one of its sets,
            // also where a folder below holds the same.
            if known.insert(paths_of(&tracks)) || own {
                sets.push(AudioSet {
                    folder: folder.to_owned(),
                    source,
                    own,
                    tracks: tracks
                        .into_iter()
                        .map(|track| track.relative_path)
                        .collect(),
                });
            }
        };
        for folder in &folders {
            let own = self.own_files(folder);
            for version in self.own_versions(folder, &own) {
                let tracks = self.in_version(&version);
                add(folder, AudioSource::Version(version), true, tracks);
            }
        }
        let automatic = self.tracks(&AudioSource::Automatic);
        let around = folders.iter().find(|folder| {
            automatic
                .iter()
                .all(|track| is_below(track.relative_path.as_str(), folder))
        });
        // The top folder has no row of its own: its tracks are the list.
        let top = self.own_files(root);
        let is_top_list = !top.is_empty()
            && self.own_versions(root, &top).is_empty()
            && paths_of(&automatic) == paths_of(&self.in_folder(root));
        if let Some(around) = around
            && !is_top_list
        {
            add(around, AudioSource::Automatic, false, automatic);
        }
        for folder in &folders {
            if !self.own_files(folder).is_empty() {
                continue;
            }
            let below = self.main_of(self.files_below(folder));
            if self.one_of_each(below.clone()).len() == below.len() {
                continue;
            }
            // The versions without the effects stay in their folders: a set of
            // each would bury the work's own folders.
            for version in self.versions(folder, &below) {
                if version.plain {
                    continue;
                }
                let tracks = self.in_version(&version);
                add(folder, AudioSource::Version(version), false, tracks);
            }
        }
        sets
    }

    /// What to remember when the player picks `source`: a folder or version
    /// that is just what Automatic plays is Automatic, and a version that is
    /// just what a folder below `root` plays is that folder, so that both
    /// share one place.
    pub fn settled(&self, source: AudioSource, root: &str) -> AudioSource {
        if matches!(
            source,
            AudioSource::Automatic | AudioSource::List | AudioSource::Picked(_)
        ) {
            return source;
        }
        let picked = paths_of(&self.tracks(&source));
        if picked.is_empty() {
            source
        } else if picked == paths_of(&self.tracks(&AudioSource::Automatic)) {
            AudioSource::Automatic
        } else if matches!(source, AudioSource::Version(_)) {
            self.folder_that_plays(&picked, root).unwrap_or(source)
        } else {
            source
        }
    }

    /// The deepest folder below `root` that plays just `tracks`.
    pub fn folder_that_plays(
        &self,
        tracks: &BTreeSet<RelativePath>,
        root: &str,
    ) -> Option<AudioSource> {
        self.folders_below(root)
            .into_iter()
            .filter(|folder| *folder != root)
            .find(|folder| paths_of(&self.in_folder(folder)) == *tracks)
            .and_then(|folder| RelativePath::parse(folder).ok())
            .map(AudioSource::Folder)
    }

    /// The other files of a file's recording, whichever words tell them
    /// apart.
    pub fn versions_of(&self, path: &RelativePath) -> Vec<RelativePath> {
        self.files
            .iter()
            .find(|file| file.path == path)
            .map(|file| self.other_versions(file))
            .unwrap_or_default()
    }

    fn other_versions(&self, of: &AudioFile<'a>) -> Vec<RelativePath> {
        self.recording(of)
            .filter(|file| file.path != of.path)
            .map(|file| file.path.clone())
            .collect()
    }

    fn recording(&self, of: &AudioFile<'a>) -> impl Iterator<Item = &AudioFile<'a>> {
        self.recordings[of.number].iter().map(|at| &self.files[*at])
    }

    /// `root` and the folders below it with audio in or below them, the
    /// deepest first.
    fn folders_below(&self, root: &str) -> Vec<&'a str> {
        let mut folders = BTreeSet::new();
        for file in &self.files {
            let mut folder = file.folder;
            while folder != root && folders.insert(folder) && !folder.is_empty() {
                folder = folder.rsplit_once('/').map_or("", |(outer, _)| outer);
            }
            if folder == root {
                folders.insert(folder);
            }
        }
        let depth = |folder: &str| folder.split('/').filter(|name| !name.is_empty()).count();
        let mut folders = folders.into_iter().collect::<Vec<_>>();
        folders.sort_by(|left, right| {
            depth(right)
                .cmp(&depth(left))
                .then_with(|| natural_cmp(left, right))
        });
        folders
    }

    fn own_files(&self, folder: &str) -> Vec<&AudioFile<'a>> {
        self.files
            .iter()
            .filter(|file| file.folder == folder)
            .collect()
    }

    fn files_below(&self, folder: &str) -> Vec<&AudioFile<'a>> {
        self.files
            .iter()
            .filter(|file| is_below(file.path.as_str(), folder))
            .collect()
    }

    /// The files without the trials, unless there is nothing else.
    fn main_of<'f>(&self, files: Vec<&'f AudioFile<'a>>) -> Vec<&'f AudioFile<'a>> {
        if files.iter().all(|file| file.trial) {
            return files;
        }
        files.into_iter().filter(|file| !file.trial).collect()
    }

    /// The versions a folder's own files come in, where playing all of them
    /// would play a recording twice or a trial among the rest.
    fn own_versions(&self, folder: &str, own: &[&AudioFile<'a>]) -> Vec<AudioVersion> {
        if self.one_of_each(self.main_of(own.to_vec())).len() == own.len() {
            return Vec::new();
        }
        let versions = self.versions(folder, own);
        if versions.len() > 1 {
            versions
        } else {
            Vec::new()
        }
    }

    /// The versions `files` of a folder come in, those with the effects and
    /// the most widely played format first and trials last.
    fn versions(&self, folder: &str, files: &[&AudioFile<'a>]) -> Vec<AudioVersion> {
        let mut versions = files
            .iter()
            .map(|file| {
                (
                    file.trial,
                    file.plain,
                    format_place(&file.format),
                    file.format.as_str(),
                    file.quality(),
                )
            })
            .collect::<Vec<_>>();
        versions.sort();
        versions.dedup();
        versions
            .into_iter()
            .map(|(trial, plain, _, format, quality)| AudioVersion {
                folder: RelativePath::parse(folder).ok(),
                format: format.to_owned(),
                plain,
                quality,
                trial,
            })
            .collect()
    }

    /// One version of a folder. A version that names no quality is every
    /// quality of its format where each file says one.
    fn in_version(&self, version: &AudioVersion) -> Vec<AudioTrack> {
        let folder = version.folder.as_ref().map_or("", RelativePath::as_str);
        let own = self.own_files(folder);
        let spread = own.is_empty();
        let files = if spread {
            self.files_below(folder)
        } else {
            own
        }
        .into_iter()
        .filter(|file| {
            file.format == version.format
                && file.plain == version.plain
                && file.trial == version.trial
        })
        .collect::<Vec<_>>();
        let exact = files
            .iter()
            .copied()
            .filter(|file| file.quality() == version.quality)
            .collect::<Vec<_>>();
        let files = if exact.is_empty() && version.quality.is_empty() {
            files
        } else {
            exact
        };
        if spread {
            self.one_of_each(files)
        } else {
            self.each_file(&files)
        }
    }

    /// The audio a folder holds, or, of a folder that only holds folders,
    /// that in them. Either way each recording once.
    fn in_folder(&self, folder: &str) -> Vec<AudioTrack> {
        let own = self.own_files(folder);
        if own.is_empty() {
            self.one_of_each(self.main_of(self.files_below(folder)))
        } else if self.own_versions(folder, &own).is_empty() {
            self.each_file(&own)
        } else {
            self.one_of_each(self.main_of(own))
        }
    }

    fn each_file(&self, files: &[&AudioFile<'a>]) -> Vec<AudioTrack> {
        let mut heard = HashMap::<usize, usize>::new();
        for file in files {
            *heard.entry(file.number).or_default() += 1;
        }
        files
            .iter()
            .map(|file| AudioTrack {
                relative_path: file.path.clone(),
                part: 0,
                bonus: file.bonus,
                name: file.stem.to_owned(),
                copies: if heard[&file.number] == 1 {
                    self.other_versions(file)
                } else {
                    Vec::new()
                },
            })
            .collect()
    }

    fn one_of_each(&self, files: Vec<&AudioFile<'a>>) -> Vec<AudioTrack> {
        let mut recordings = BTreeMap::<usize, Vec<&AudioFile<'a>>>::new();
        for file in files {
            recordings.entry(file.number).or_default().push(file);
        }
        let mut kept = Vec::new();
        for mut versions in recordings.into_values() {
            versions.sort_by(|left, right| left.compare_version(right));
            let best = versions[0];
            let bonus = self.recording(best).all(|file| file.bonus);
            versions.retain(|file| file.version() == best.version());
            let copies = if versions.len() == 1 {
                self.other_versions(best)
            } else {
                Vec::new()
            };
            for file in versions {
                kept.push((file.part.as_str(), file, bonus, copies.clone()));
            }
        }

        let mut places = kept
            .iter()
            .map(|(part, file, bonus, _)| (*bonus, file.order.as_str(), *part))
            .collect::<Vec<_>>();
        places.sort_by(|left, right| {
            left.0
                .cmp(&right.0)
                .then_with(|| natural_cmp(left.1, right.1))
                .then_with(|| left.cmp(right))
        });
        places.dedup();
        let places = places.into_iter().zip(0..).collect::<HashMap<_, u32>>();

        let mut tracks = kept
            .into_iter()
            .map(|(part, file, bonus, copies)| AudioTrack {
                relative_path: file.path.clone(),
                part: places[&(bonus, file.order.as_str(), part)],
                bonus,
                name: file.name.clone(),
                copies,
            })
            .collect::<Vec<_>>();
        tracks.sort_by(|left, right| {
            left.part
                .cmp(&right.part)
                .then_with(|| natural_cmp(&left.name, &right.name))
                .then_with(|| left.relative_path.cmp(&right.relative_path))
        });
        tracks
    }
}

struct AudioFile<'a> {
    path: &'a RelativePath,
    folder: &'a str,
    stem: &'a str,
    part: String,
    order: String,
    name: String,
    recording: String,
    format: String,
    versions: BTreeSet<String>,
    effects: Effects,
    /// The version of its recording that leaves the effects out.
    plain: bool,
    bonus: bool,
    trial: bool,
    /// Its recording among the work's.
    number: usize,
}

impl AudioFile<'_> {
    /// Its version words that name no format.
    fn quality(&self) -> String {
        self.versions
            .iter()
            .filter(|word| *word != "wave" && !FORMATS.concat().contains(&word.as_str()))
            .map(String::as_str)
            .collect::<Vec<_>>()
            .join(" ")
    }

    fn version(&self) -> (Effects, &str, &BTreeSet<String>) {
        (self.effects, &self.format, &self.versions)
    }

    fn compare_version(&self, other: &Self) -> Ordering {
        self.effects
            .cmp(&other.effects)
            .then_with(|| format_place(&self.format).cmp(&format_place(&other.format)))
            .then_with(|| natural_cmp(self.path.as_str(), other.path.as_str()))
    }
}

fn paths_of(tracks: &[AudioTrack]) -> BTreeSet<RelativePath> {
    tracks
        .iter()
        .map(|track| track.relative_path.clone())
        .collect()
}

fn is_below(path: &str, folder: &str) -> bool {
    folder.is_empty()
        || path
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn format_place(format: &str) -> usize {
    FORMATS
        .iter()
        .position(|formats| formats.contains(&format))
        .unwrap_or(FORMATS.len())
}

fn read_files(paths: &[RelativePath]) -> Vec<AudioFile<'_>> {
    let split = |path: &'_ str| path.rfind('/').unwrap_or(0);
    // Files macOS writes beside each file when it packs a folder.
    let real = |path: &&RelativePath| {
        !path.as_str()[split(path.as_str())..]
            .trim_start_matches('/')
            .starts_with("._")
    };
    let paths = paths.iter().filter(real).collect::<Vec<_>>();
    // The folders around the whole work carry its title, not a version.
    let around = common_folders(&paths);
    let mut names = HashMap::<&str, Name>::new();
    paths
        .into_iter()
        .map(|path| {
            let (folder, file) = path.as_str().split_at(split(path.as_str()));
            let file = file.trim_start_matches('/');
            let (stem, format) = file.rsplit_once('.').unwrap_or((file, ""));
            let name = read_name(stem);
            let mut read = AudioFile {
                path,
                folder,
                stem,
                part: String::new(),
                order: String::new(),
                name: name.order,
                recording: if name.key.is_empty() {
                    folded_name(stem)
                } else {
                    name.key
                },
                format: format.to_ascii_lowercase(),
                versions: name.versions,
                effects: name.effects,
                plain: false,
                bonus: name.bonus,
                trial: name.trial,
                number: 0,
            };
            let segments = folder
                .split('/')
                .skip(around)
                .filter(|name| !name.is_empty());
            for segment in segments {
                let name = names.entry(segment).or_insert_with(|| read_folder(segment));
                for (path, part) in [(&mut read.part, &name.key), (&mut read.order, &name.order)] {
                    if !part.is_empty() {
                        if !path.is_empty() {
                            path.push('/');
                        }
                        path.push_str(part);
                    }
                }
                read.versions.extend(name.versions.iter().cloned());
                read.effects = match (read.effects, name.effects) {
                    (Effects::Unsaid, said) | (said, Effects::Unsaid) => said,
                    (one, other) => one.max(other),
                };
                read.bonus |= name.bonus;
                read.trial |= name.trial;
            }
            read
        })
        .collect()
}

fn common_folders(paths: &[&RelativePath]) -> usize {
    let mut folders = paths.iter().map(|path| {
        let mut segments = path.as_str().split('/').collect::<Vec<_>>();
        segments.pop();
        segments
    });
    let Some(first) = folders.next() else {
        return 0;
    };
    folders.fold(first.len(), |common, other| {
        first
            .iter()
            .zip(&other)
            .take(common)
            .take_while(|(left, right)| left == right)
            .count()
    })
}

struct Folder<'f, 'a> {
    path: &'a str,
    part: &'f str,
    effects: Effects,
    formats: BTreeSet<&'f str>,
    names: BTreeSet<&'f str>,
}

/// Parts of folders whose names do not say that they are versions of one
/// part, by the names of their tracks: `disc A` in MP3 and `disc B` in WAV
/// with the same titles. Plain numbers name nothing, so folders of `01`,
/// `02` stay apart.
fn same_parts<'a>(files: &[&AudioFile<'a>]) -> HashMap<&'a str, String> {
    let mut folders = BTreeMap::<&str, Folder<'_, 'a>>::new();
    for file in files {
        let folder = folders.entry(file.folder).or_insert_with(|| Folder {
            path: file.folder,
            part: &file.part,
            effects: file.effects,
            formats: BTreeSet::new(),
            names: BTreeSet::new(),
        });
        folder.effects = folder.effects.min(file.effects);
        folder.formats.insert(&file.format);
        if tells_a_track(&file.recording) {
            folder.names.insert(&file.recording);
        }
    }
    let mut folders = folders.into_values().collect::<Vec<_>>();
    folders.sort_by(|left, right| {
        let best = |folder: &Folder<'_, '_>| {
            folder
                .formats
                .iter()
                .map(|format| format_place(format))
                .min()
        };
        left.effects
            .cmp(&right.effects)
            .then_with(|| best(left).cmp(&best(right)))
            .then_with(|| natural_cmp(left.path, right.path))
    });
    let mut parts = HashMap::new();
    let mut joined = Vec::<(usize, Effects, &BTreeSet<&str>)>::new();
    for (at, folder) in folders.iter().enumerate() {
        // Two folders of one version are two parts, so a folder belongs to
        // the first one no folder of its own version belongs to yet.
        let first = folders[..at].iter().enumerate().position(|(place, first)| {
            !parts.contains_key(first.path)
                && first.part != folder.part
                && !joined.contains(&(place, folder.effects, &folder.formats))
                && (first.effects != folder.effects || first.formats.is_disjoint(&folder.formats))
                && same_names(&first.names, &folder.names)
        });
        if let Some(first) = first {
            joined.push((first, folder.effects, &folder.formats));
            parts.insert(folder.path, folders[first].part.to_owned());
        }
    }
    parts
}

fn same_names(left: &BTreeSet<&str>, right: &BTreeSet<&str>) -> bool {
    let most = left.len().max(right.len());
    left.len().min(right.len()) >= 2
        && left.intersection(right).count() * 100 >= most * SAME_NAMES_PERCENT
}

fn tells_a_track(recording: &str) -> bool {
    let letters = recording
        .chars()
        .filter(|character| !character.is_numeric())
        .collect::<String>();
    !letters.is_empty() && !TRACK_WORDS.contains(&letters.as_str())
}

/// A folder's name. A number before a version word counts the versions
/// ("1_MP3", "2_WAV"), so it is no part of what the folder holds.
fn read_folder(segment: &str) -> Name {
    let mut name = read_name(segment);
    if name.versions.is_empty() && name.effects == Effects::Unsaid {
        if spellings(Word::Effects).any(|word| word == name.key) {
            name.effects = Effects::With;
            name.key.clear();
            name.order.clear();
        }
        return name;
    }
    let text = characters(segment);
    let number = text
        .iter()
        .skip_while(|character| !character.is_alphanumeric())
        .take_while(|character| character.is_ascii_digit())
        .collect::<String>();
    let counted = !number.is_empty() && name.order.starts_with(&number);
    let rest = if counted {
        name.key
            .strip_prefix(&number)
            .unwrap_or(&name.key)
            .to_owned()
    } else {
        name.key.clone()
    };
    if rest.is_empty() && counted && !read_main(&text) || is_filler(&rest) {
        name.order.clear();
    }
    name.key = if is_filler(&rest) {
        String::new()
    } else {
        rest
    };
    name
}

fn read_main(text: &[char]) -> bool {
    (0..text.len()).any(|at| find(Word::Main, text, at).is_some())
}

fn is_filler(rest: &str) -> bool {
    spellings(Word::Filler).any(|word| word == rest)
}

fn read_name(name: &str) -> Name {
    let text = characters(name);
    let mut read = Name::default();
    let mut order = String::new();
    let mut at = 0;
    let mut word_end = 0;
    while at < text.len() {
        // "WAVSEoff": a word may follow a version word without a space.
        let said = (at == word_end || starts_word(&text, at))
            .then(|| effects_at(&text, at))
            .flatten();
        if let Some((length, effects)) = said {
            read.effects = read.effects_with(effects);
            order.push(' ');
            at = after_filler(&text, at + length);
            word_end = at;
        } else if let Some(length) = version_at(&text, at) {
            read.versions.insert(
                text[at..at + length]
                    .iter()
                    .filter(|character| character.is_alphanumeric())
                    .collect(),
            );
            order.push(' ');
            at = after_filler(&text, at + length);
            word_end = at;
        } else if let Some(length) = find(Word::Main, &text, at) {
            order.extend(&text[at..at + length]);
            at += length;
        } else {
            read.bonus |= find(Word::Bonus, &text, at).is_some();
            read.trial |= trial_at(&text, at);
            read.key
                .extend(text[at].is_alphanumeric().then_some(text[at]));
            order.push(text[at]);
            at += 1;
        }
    }
    read.order = order
        .trim_matches(|character: char| !character.is_alphanumeric())
        .to_owned();
    read
}

impl Name {
    /// A name that says both is a version without one kind of effects.
    fn effects_with(&self, said: Effects) -> Effects {
        if self.effects == Effects::Unsaid {
            said
        } else {
            self.effects.max(said)
        }
    }
}

/// The name folded, with a space where a capital starts a word: "NoSE" is
/// "no se".
fn characters(name: &str) -> Vec<char> {
    let mut words = String::with_capacity(name.len());
    let mut lower = false;
    for character in name.chars() {
        if lower && character.is_uppercase() {
            words.push(' ');
        }
        lower = character.is_lowercase();
        words.push(character);
    }
    folded_name(&words).chars().collect()
}

fn version_at(text: &[char], at: usize) -> Option<usize> {
    if starts_word(text, at)
        && let Some(end) = ends(Word::Version, text, at)
            .filter(|end| ends_word(text, *end) || effects_at(text, *end).is_some())
            .max()
    {
        return Some(end - at);
    }
    if !text[at].is_ascii_digit()
        || at > 0 && (text[at - 1].is_ascii_digit() || text[at - 1] == '.')
    {
        return None;
    }
    let number = text[at..]
        .iter()
        .take_while(|character| character.is_ascii_digit() || **character == '.')
        .count();
    let unit = at + number + separators(&text[at + number..]);
    let length = find_after(Word::Unit, text, unit)?;
    Some(unit + length - at)
}

/// Words that say whether the effects are in, and their length. They may be
/// written as one word: "NOSE", "SEoff".
fn effects_at(text: &[char], at: usize) -> Option<(usize, Effects)> {
    if let Some(length) = find_after(Word::Quiet, text, at) {
        return Some((length, Effects::Without));
    }
    for (word, effects) in [
        (Word::WithoutBefore, Effects::Without),
        (Word::WithBefore, Effects::With),
    ] {
        for before in ends(word, text, at) {
            let names = before + separators(&text[before..]);
            if let Some(end) = effect_names(text, names).filter(|end| ends_word(text, *end)) {
                return Some((end - at, effects));
            }
        }
    }
    let names = effect_names(text, at)?;
    let after = names + separators(&text[names..]);
    [
        (Word::WithoutAfter, Effects::Without),
        (Word::WithAfter, Effects::With),
    ]
    .into_iter()
    .find_map(|(word, effects)| {
        find_after(word, text, after).map(|length| (after + length - at, effects))
    })
}

/// The end of one or more names of effects: "SE・BGM".
fn effect_names(text: &[char], at: usize) -> Option<usize> {
    let mut end = ends(Word::Effects, text, at).max()?;
    loop {
        let next = end + separators(&text[end..]);
        match ends(Word::Effects, text, next).max() {
            Some(further) => end = further,
            None => return Some(end),
        }
    }
}

/// Whether a name calls itself a trial here. A trial word a sentence goes on
/// from is part of a title ("collecting a sample"), and in doubt the track
/// plays.
fn trial_at(text: &[char], at: usize) -> bool {
    let Some(end) = find(Word::Trial, text, at).map(|length| at + length) else {
        return false;
    };
    text.get(end)
        .is_none_or(|character| !character.is_alphabetic())
        || ends(Word::AfterTrial, text, end).next().is_some()
        || version_at(text, end).is_some()
        || effects_at(text, end).is_some()
}

/// The end of the filler after a version word: "SEなしver", "WAV版".
fn after_filler(text: &[char], at: usize) -> usize {
    let filler = at + separators(&text[at..]);
    find_after(Word::Filler, text, filler).map_or(at, |length| filler + length)
}

fn separators(text: &[char]) -> usize {
    text.iter()
        .take_while(|character| !character.is_alphanumeric())
        .count()
}

fn spellings(word: Word) -> impl Iterator<Item = &'static str> {
    WORDS
        .iter()
        .filter(move |(kind, _)| *kind == word)
        .flat_map(|(_, spellings)| spellings.iter().copied())
}

fn starts_word(text: &[char], at: usize) -> bool {
    at == 0
        || !(text[at - 1].is_ascii_alphabetic()
            && text.get(at).is_some_and(char::is_ascii_alphabetic))
}

fn ends_word(text: &[char], end: usize) -> bool {
    starts_word(text, end)
}

/// The length of the longest spelling of `word` that stands alone at `at`.
fn find(word: Word, text: &[char], at: usize) -> Option<usize> {
    starts_word(text, at)
        .then(|| find_after(word, text, at))
        .flatten()
}

/// The same, where the word may follow a letter or number directly.
fn find_after(word: Word, text: &[char], at: usize) -> Option<usize> {
    ends(word, text, at)
        .filter(|end| ends_word(text, *end))
        .max()
        .map(|end| end - at)
}

/// Where each spelling of `word` that is written at `at` ends.
fn ends<'a>(word: Word, text: &'a [char], at: usize) -> impl Iterator<Item = usize> + 'a {
    spellings(word).filter_map(move |spelling| {
        let mut end = at;
        for character in spelling.chars() {
            if character == ' ' {
                end += separators(text.get(end..)?);
            } else if text.get(end) == Some(&character) {
                end += 1;
            } else {
                return None;
            }
        }
        Some(end)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picked(paths: &[&str]) -> Vec<AudioTrack> {
        automatic_audio(
            &paths
                .iter()
                .map(|path| RelativePath::parse(*path).expect("path"))
                .collect::<Vec<_>>(),
        )
    }

    fn list(paths: &[&str]) -> Vec<String> {
        picked(paths)
            .into_iter()
            .map(|track| track.relative_path.as_str().to_owned())
            .collect()
    }

    #[test]
    fn version_words_leave_the_name_of_what_a_folder_holds() {
        for (folder, key) in [
            ("MP3", ""),
            ("ＭＰ３版", ""),
            ("1_mp3", ""),
            ("02. WAVファイル", ""),
            ("WAV 24bit／96kHz", ""),
            ("Hi-Res", ""),
            ("ﾊｲﾚｿﾞ", ""),
            ("320kbps", ""),
            ("第1章 [flac]", "第1章"),
            ("前半mp3", "前半"),
            ("本編", ""),
            ("本編2(wav)", "2"),
            ("Main", ""),
            ("Remain", "remain"),
            ("Heatwave", "heatwave"),
            ("03_後半", "03後半"),
        ] {
            assert_eq!(read_folder(folder).key, key, "{folder}");
        }
    }

    #[test]
    fn effects_words_say_with_or_without() {
        for (name, effects) in [
            ("SEなし", Effects::Without),
            ("ＳＥ無し版", Effects::Without),
            ("SE・BGMカット", Effects::Without),
            ("効果音（無し）", Effects::Without),
            ("環境音オフ", Effects::Without),
            ("NoSE", Effects::Without),
            ("No SFX", Effects::Without),
            ("without BGM", Effects::Without),
            ("声のみ", Effects::Without),
            ("Voice_Only", Effects::Without),
            ("SEあり", Effects::With),
            ("効果音有り", Effects::With),
            ("BGM入り", Effects::With),
            ("With SE", Effects::With),
            ("SE", Effects::With),
            ("NOSE", Effects::Without),
            ("SEoff", Effects::Without),
            ("SEless", Effects::Without),
            ("SEcut", Effects::Without),
            ("SFXless", Effects::Without),
            ("NonSE", Effects::Without),
            ("NSE", Effects::Without),
            ("SE無", Effects::Without),
            ("WAVSEなし", Effects::Without),
            ("効果音無しMP3", Effects::Without),
            ("SE付き", Effects::With),
            ("Sex", Effects::Unsaid),
            ("Course", Effects::Unsaid),
            ("Nosebleed", Effects::Unsaid),
            ("Season", Effects::Unsaid),
            ("Sense", Effects::Unsaid),
            ("環境音のある部屋", Effects::Unsaid),
        ] {
            assert_eq!(read_folder(name).effects, effects, "{name}");
        }
        for name in [
            "01 朝 (SEなし)",
            "01_朝_SEなしver",
            "01朝 WAVSEoff",
            "01_朝 SE無し差分",
            "01_朝_SE音カット",
        ] {
            let read = read_name(name);
            assert_eq!(
                (read.key.as_str(), read.effects),
                ("01朝", Effects::Without),
                "{name}"
            );
        }
    }

    #[test]
    fn bonus_and_trial_words_mark_a_name() {
        for name in [
            "特典",
            "04_おまけ",
            "オマケ音声",
            "Bonus",
            "BonusTrack",
            "omake2",
            "EXTRA",
        ] {
            let read = read_name(name);
            assert!(read.bonus && !read.trial, "{name}");
        }
        for name in ["体験版", "Trial", "sample_01", "ｻﾝﾌﾟﾙ"] {
            let read = read_name(name);
            assert!(read.trial && !read.bonus, "{name}");
        }
        for name in ["Extraction", "Industrial", "本編"] {
            let read = read_name(name);
            assert!(!read.trial && !read.bonus, "{name}");
        }
    }

    #[test]
    fn one_version_plays_of_a_work_in_two_formats() {
        let tracks = picked(&["wav/01.wav", "wav/02.wav", "mp3/01.mp3", "mp3/02.mp3"]);
        assert_eq!(
            tracks
                .iter()
                .map(|track| track.relative_path.as_str())
                .collect::<Vec<_>>(),
            ["mp3/01.mp3", "mp3/02.mp3"]
        );
        assert_eq!(tracks[0].copies[0].as_str(), "wav/01.wav");
        assert_eq!(
            list(&["01.wav", "01.mp3", "02.flac", "02.wav"]),
            ["01.mp3", "02.flac"]
        );
        assert_eq!(list(&["1_WAV/a.wav", "2_MP3/a.mp3"]), ["2_MP3/a.mp3"]);
    }

    #[test]
    fn effects_come_before_the_format_whichever_folder_is_outside() {
        for paths in [
            [
                "mp3/SEなし/01.mp3",
                "mp3/SEあり/01.mp3",
                "wav/SEなし/01.wav",
                "wav/SEあり/01.wav",
            ],
            [
                "SEなし/mp3/01.mp3",
                "SEあり/mp3/01.mp3",
                "SEなし/wav/01.wav",
                "SEあり/wav/01.wav",
            ],
        ] {
            assert_eq!(list(&paths), [paths[1]]);
        }
        assert_eq!(
            list(&["効果音あり/01.wav", "効果音なし/01.mp3"]),
            ["効果音あり/01.wav"]
        );
        assert_eq!(list(&["01_朝.mp3", "01_朝(SEなし).mp3"]), ["01_朝.mp3"]);
    }

    #[test]
    fn parts_play_in_order_and_bonus_tracks_last() {
        assert_eq!(
            list(&[
                "おまけ/01.mp3",
                "mp3/part10/01.mp3",
                "mp3/part2/01.mp3",
                "mp3/part2/02.mp3",
                "wav/part1/01.wav",
                "wav/part2/01.wav",
                "00_intro.mp3",
            ]),
            [
                "00_intro.mp3",
                "wav/part1/01.wav",
                "mp3/part2/01.mp3",
                "mp3/part2/02.mp3",
                "mp3/part10/01.mp3",
                "おまけ/01.mp3",
            ]
        );
        assert_eq!(
            list(&["01_本編/a.mp3", "02_後日談/b.mp3", "03_本編後半/c.mp3"]),
            ["01_本編/a.mp3", "02_後日談/b.mp3", "03_本編後半/c.mp3"]
        );
    }

    #[test]
    fn files_no_version_word_tells_apart_all_play() {
        let twins = [
            "1_トラック(mp3)/01.mp3",
            "1_トラック(mp3)/02.mp3",
            "2_トラック(mp3)/01.mp3",
            "2_トラック(mp3)/02.mp3",
        ];
        assert_eq!(list(&twins), twins);
        let parts = ["left/rain.mp3", "left/wind.mp3", "right/rain.mp3"];
        assert_eq!(list(&parts), parts);
    }

    #[test]
    fn folders_of_the_same_titles_in_other_formats_are_one_part() {
        assert_eq!(
            list(&[
                "for phones/1 rain.mp3",
                "for phones/2 wind.mp3",
                "for speakers/1 rain.wav",
                "for speakers/2 wind.wav",
            ]),
            ["for phones/1 rain.mp3", "for phones/2 wind.mp3"]
        );
        let numbered = [
            "day/track01.mp3",
            "day/track02.mp3",
            "night/track01.wav",
            "night/track02.wav",
        ];
        assert_eq!(list(&numbered), numbered);
        let bonus = picked(&[
            "a/rain.wav",
            "a/wind.wav",
            "bonus/no SE/rain.wav",
            "bonus/no SE/wind.wav",
            "bonus/talk.wav",
        ]);
        assert_eq!(
            bonus
                .iter()
                .map(|track| (track.relative_path.as_str(), track.bonus))
                .collect::<Vec<_>>(),
            [
                ("a/rain.wav", false),
                ("a/wind.wav", false),
                ("bonus/talk.wav", true),
            ]
        );
        assert_eq!(
            list(&[
                "1 left/rain.mp3",
                "1 left/wind.mp3",
                "2 right/rain.mp3",
                "2 right/wind.mp3",
                "3 left/rain.wav",
                "3 left/wind.wav",
                "4 right/rain.wav",
                "4 right/wind.wav",
            ]),
            [
                "1 left/rain.mp3",
                "1 left/wind.mp3",
                "2 right/rain.mp3",
                "2 right/wind.mp3",
            ]
        );
        assert_eq!(
            list(&[
                "one/rain.mp3",
                "one/wind.mp3",
                "two/rain.wav",
                "two/wind.wav",
                "three/rain.wav",
                "three/wind.wav",
            ])
            .len(),
            4
        );
    }

    #[test]
    fn a_trial_word_inside_a_title_is_no_trial() {
        for name in [
            "03_サンプル集め",
            "サンプルを渡す日",
            "00 はじめに（体験版共通）",
            "0_体験版を聴く前に",
        ] {
            assert!(!read_name(name).trial, "{name}");
        }
        for name in [
            "音声サンプル",
            "サンプル1",
            "サンプルボイス_海",
            "体験版用音声",
            "体験版SEなし",
            "【体験版】海の家",
            "サンプル♪",
        ] {
            assert!(read_name(name).trial, "{name}");
        }
        let main = ["01_海.mp3", "02_サンプル集め.mp3"];
        assert_eq!(list(&main), main);
    }

    #[test]
    fn trials_play_only_when_there_is_nothing_else() {
        assert_eq!(
            list(&["体験版/other work/01.mp3", "wav/01.wav", "sample.mp3"]),
            ["wav/01.wav"]
        );
        let trial = ["体験版/01.mp3", "体験版/02.mp3"];
        assert_eq!(list(&trial), trial);
        let trial = ["trial/01.mp3", "sample/01.mp3"];
        assert_eq!(list(&trial).len(), 2);
    }

    #[test]
    fn the_folders_around_the_whole_work_say_nothing() {
        assert_eq!(
            list(&[
                "おまけ付き SEなし 体験版/b/01.mp3",
                "おまけ付き SEなし 体験版/a (SEあり)/01.mp3",
                "おまけ付き SEなし 体験版/a (SEなし)/01.mp3",
            ]),
            [
                "おまけ付き SEなし 体験版/a (SEあり)/01.mp3",
                "おまけ付き SEなし 体験版/b/01.mp3",
            ]
        );
    }

    #[test]
    fn files_macos_adds_are_no_tracks() {
        assert_eq!(
            list(&["mp3/01.mp3", "__MACOSX/mp3/._01.mp3"]),
            ["mp3/01.mp3"]
        );
        assert!(list(&[]).is_empty());
    }

    /// Each set: its folder, what it is, its tracks. `>` marks one of a
    /// folder's own files.
    fn sets(root: &str, paths: &[&str]) -> Vec<String> {
        let paths = parsed(paths);
        WorkAudio::read(&paths)
            .sets(root)
            .into_iter()
            .map(|set| {
                let what = match &set.source {
                    AudioSource::Automatic => "all".to_owned(),
                    AudioSource::Version(version) => [
                        version.trial.then_some("trial"),
                        Some(version.format.as_str()),
                        version.plain.then_some("plain"),
                        Some(version.quality.as_str()),
                    ]
                    .into_iter()
                    .flatten()
                    .filter(|word| !word.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                    other => panic!("not a set: {other:?}"),
                };
                format!(
                    "{}{} {what} {}",
                    set.folder,
                    if set.own { ">" } else { ":" },
                    set.tracks.len()
                )
            })
            .collect()
    }

    fn parsed(paths: &[&str]) -> Vec<RelativePath> {
        paths
            .iter()
            .map(|path| RelativePath::parse(*path).expect("path"))
            .collect()
    }

    #[test]
    fn a_work_whose_folders_say_it_all_has_no_other_set() {
        for paths in [
            &["01.mp3", "02.mp3"][..],
            &["mp3/01.mp3", "mp3/02.mp3"],
            &["mp3/01.mp3", "wav/01.wav"],
            &["体験版/01.mp3"],
            &[
                "mp3/SEあり/01.mp3",
                "mp3/SEなし/01.mp3",
                "wav/SEあり/01.wav",
            ],
            &["WAV 48kHz/01.wav", "WAV 96kHz/01.wav", "MP3/01.mp3"],
            &["01.mp3", "体験版/01.mp3"],
        ] {
            assert!(sets("", paths).is_empty(), "{paths:?}");
        }
        assert!(sets("", &[]).is_empty());
    }

    #[test]
    fn two_versions_side_by_side_are_a_set_each() {
        assert_eq!(
            sets("", &["work/a.mp3", "work/a (SEなし).mp3", "work/a.wav"]),
            ["work> mp3 1", "work> wav 1", "work> mp3 plain 1"]
        );
        assert_eq!(
            sets("", &["01.wav", "02.wav", "01.mp3", "sample.mp3"]),
            ["> mp3 1", "> wav 2", "> trial mp3 1", ": all 2"]
        );
        assert_eq!(
            sets("", &["a/01 48kHz.wav", "a/01 96kHz.wav", "a/01.mp3"]),
            ["a> mp3 1", "a> wav 48khz 1", "a> wav 96khz 1"]
        );
        // Two versions of different tracks play one after the other.
        assert!(sets("", &["a/01.mp3", "a/02.wav"]).is_empty());
    }

    #[test]
    fn a_version_spread_over_folders_is_a_set_of_the_folder_around_them() {
        assert_eq!(
            sets(
                "work",
                &[
                    "work/disc 1/mp3/01.mp3",
                    "work/disc 1/wav/01.wav",
                    "work/disc 2/mp3/01.mp3",
                    "work/disc 2/wav/01.wav",
                ]
            ),
            ["work: all 2", "work: wav 2"]
        );
        assert_eq!(
            sets(
                "",
                &[
                    "work/main/a (mp3)/01.mp3",
                    "work/main/a (wav)/01.wav",
                    "work/main/b (mp3)/01.mp3",
                    "work/main/b (wav)/01.wav",
                    "work/bonus/talk.ogg",
                ]
            ),
            ["work/main: wav 2"]
        );
        assert_eq!(
            sets("", &["mp3/01.mp3", "wav/01.wav", "bonus/talk.mp3"]),
            [": all 2"]
        );
    }

    #[test]
    fn a_folder_of_two_versions_plays_one_of_them() {
        let paths = ["a/01.wav", "a/01.mp3", "a/02.mp3", "a/sample.mp3"];
        assert_eq!(played(&paths, &folder("a")), ["a/01.mp3", "a/02.mp3"]);
        let audio = parsed(&paths);
        let audio = WorkAudio::read(&audio);
        for set in audio.sets("") {
            assert_eq!(
                audio
                    .tracks(&set.source)
                    .into_iter()
                    .map(|track| track.relative_path)
                    .collect::<Vec<_>>(),
                set.tracks
            );
        }
    }

    #[test]
    fn picked_files_play_in_the_order_given_each_once() {
        let paths = ["mp3/01.mp3", "mp3/02.mp3", "wav/01.wav", "wav/02.wav"];
        let picked = AudioSource::Picked(parsed(&[
            "wav/02.wav",
            "mp3/01.mp3",
            "gone.mp3",
            "wav/02.wav",
        ]));
        assert_eq!(played(&paths, &picked), ["wav/02.wav", "mp3/01.mp3"]);
        assert!(played(&paths, &AudioSource::List).is_empty());
    }

    #[test]
    fn each_list_knows_the_other_versions_of_its_tracks() {
        let paths = ["mp3/01.mp3", "wav/01.wav", "wav SEなし/01.wav"]
            .map(|path| RelativePath::parse(path).expect("path"));
        let audio = WorkAudio::read(&paths);
        let folder = AudioSource::Folder(RelativePath::parse("wav").expect("path"));
        let version = AudioSource::Version(AudioVersion {
            folder: None,
            format: "wav".to_owned(),
            plain: false,
            quality: String::new(),
            trial: false,
        });
        for source in [folder, version] {
            let tracks = audio.tracks(&source);
            assert_eq!(tracks.len(), 1, "{source:?}");
            assert_eq!(tracks[0].relative_path.as_str(), "wav/01.wav");
            assert_eq!(tracks[0].copies, [paths[0].clone(), paths[2].clone()]);
        }
        assert_eq!(
            audio.tracks(&AudioSource::TopFolder)[0].relative_path,
            paths[0]
        );
    }

    fn folder(path: &str) -> AudioSource {
        AudioSource::Folder(RelativePath::parse(path).expect("path"))
    }

    fn played(paths: &[&str], source: &AudioSource) -> Vec<String> {
        let paths = paths
            .iter()
            .map(|path| RelativePath::parse(*path).expect("path"))
            .collect::<Vec<_>>();
        WorkAudio::read(&paths)
            .tracks(source)
            .into_iter()
            .map(|track| track.relative_path.as_str().to_owned())
            .collect()
    }

    #[test]
    fn a_folder_plays_its_own_files_or_one_version_of_those_below() {
        let paths = [
            "本編/mp3/01.mp3",
            "本編/mp3/02.mp3",
            "本編/wav/01.wav",
            "本編/wav/02.wav",
            "本編/体験版/01.mp3",
            "おまけ/a.mp3",
            "おまけ/深い/b.mp3",
            "本編 2/03.mp3",
        ];
        for (source, tracks) in [
            ("本編", &["本編/mp3/01.mp3", "本編/mp3/02.mp3"] as &[_]),
            ("本編/wav", &["本編/wav/01.wav", "本編/wav/02.wav"]),
            ("本編/体験版", &["本編/体験版/01.mp3"]),
            ("おまけ", &["おまけ/a.mp3"]),
            ("本", &[]),
        ] {
            assert_eq!(played(&paths, &folder(source)), tracks, "{source}");
        }
        assert_eq!(
            played(&["体験/01/a.mp3", "02.mp3"], &folder("体験")),
            ["体験/01/a.mp3"]
        );
    }

    #[test]
    fn a_pick_of_what_something_else_plays_is_that() {
        let paths = parsed(&["mp3/01.mp3", "wav/01.wav", "wav/more/03.wav"]);
        let audio = WorkAudio::read(&paths[..2]);
        let wav = AudioSource::Version(AudioVersion {
            folder: None,
            format: "wav".to_owned(),
            plain: false,
            quality: String::new(),
            trial: false,
        });
        assert_eq!(audio.settled(folder("mp3"), ""), AudioSource::Automatic);
        assert_eq!(audio.settled(folder("wav"), ""), folder("wav"));
        assert_eq!(audio.settled(wav.clone(), ""), folder("wav"));
        assert_eq!(audio.settled(folder("gone"), ""), folder("gone"));
        assert_eq!(
            audio.settled(AudioSource::Picked(vec![paths[0].clone()]), ""),
            AudioSource::Picked(vec![paths[0].clone()])
        );

        let audio = WorkAudio::read(&paths);
        assert_eq!(audio.settled(wav.clone(), ""), wav);
    }

    fn common_folder(paths: &[RelativePath]) -> String {
        let folders = common_folders(&paths.iter().collect::<Vec<_>>());
        paths.first().map_or_else(String::new, |path| {
            path.as_str()
                .split('/')
                .take(folders)
                .collect::<Vec<_>>()
                .join("/")
        })
    }

    /// Runs the rules over many works at once, to measure a change of them or
    /// of the words. `DLA_AUDIO_PATHS` names a file of `work<TAB>path` lines;
    /// beside it go `.lists` (what Automatic plays: path, part, bonus,
    /// versions left out) and `.sets` (each set: folder, own files or not,
    /// source, number of tracks).
    #[test]
    #[ignore = "measures a file named by DLA_AUDIO_PATHS"]
    fn lists_the_works_of_a_file() {
        use std::fmt::Write as _;

        let input = std::env::var("DLA_AUDIO_PATHS").expect("DLA_AUDIO_PATHS names a file");
        let mut works = BTreeMap::<String, Vec<RelativePath>>::new();
        for line in std::fs::read_to_string(&input).expect("the file").lines() {
            if let Some((work, path)) = line.split_once('\t')
                && let Ok(path) = RelativePath::parse(path)
            {
                works.entry(work.to_owned()).or_default().push(path);
            }
        }
        let (mut lists, mut sets) = (String::new(), String::new());
        for (work, paths) in works {
            let audio = WorkAudio::read(&paths);
            for track in audio.tracks(&AudioSource::Automatic) {
                writeln!(
                    lists,
                    "{work}\t{}\t{}\t{}\t{}",
                    track.relative_path.as_str(),
                    track.part,
                    track.bonus,
                    track.copies.len(),
                )
                .expect("text");
            }
            for set in audio.sets(&common_folder(&paths)) {
                writeln!(
                    sets,
                    "{work}\t{}\t{}\t{:?}\t{}",
                    set.folder,
                    set.own,
                    set.source,
                    set.tracks.len()
                )
                .expect("text");
            }
        }
        for (name, text) in [("lists", lists), ("sets", sets)] {
            std::fs::write(format!("{input}.{name}"), text).expect("written");
        }
    }
}

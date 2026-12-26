//! Where an add-on's files go in its base game (ADR 0120), worked out from
//! what is in the two folders alone, or from a published place whose parts
//! were found in the add-on (ADR 0121). Nothing here knows a work.

use std::collections::{BTreeMap, HashSet};

use crate::{
    addon::readme_rank,
    fix::{InstalledEntry, InstalledEntryKind, PlacedFile},
    installation::RelativePath,
    installed_tree::{Found, InstalledTree, LauncherPaths, TargetRefusal, joined},
    published_place::DATA_FOLDER,
    translation::GameFileChange,
};

const DOCUMENTS: [&str; 9] = [
    "txt", "pdf", "htm", "html", "url", "md", "rtf", "webloc", "lnk",
];
const PAGES_AND_PICTURES: [&str; 8] = ["htm", "html", "png", "jpg", "jpeg", "gif", "bmp", "webp"];
const SYSTEM_FILES: [&str; 3] = ["thumbs.db", "desktop.ini", ".ds_store"];
const PROGRAMS: [&str; 18] = [
    "exe", "com", "scr", "pif", "bat", "cmd", "msi", "msp", "vbs", "vbe", "wsf", "ps1", "jar",
    "reg", "sh", "command", "apk", "dmg",
];
const PROGRAM_FOLDERS: [&str; 2] = ["app", "pkg"];
/// Programs a running program loads into itself.
const LIBRARIES: [&str; 9] = [
    "dll", "so", "dylib", "node", "ocx", "ax", "asi", "drv", "pyd",
];
const SAVE_FOLDERS: [&str; 3] = ["save", "saves", "savedata"];
const SAVES: [&str; 6] = ["rpgsave", "rmmzsave", "sav", "ksd", "kdt", "savedata"];
const SAVE_FILES: [&str; 1] = ["savedata.dat"];
/// Endings a save shares with the game's own data: only `Save01.rvdata2`
/// and the like are saves.
const NUMBERED_SAVES: [&str; 3] = ["rvdata2", "rvdata", "rxdata"];
/// The files and folders the launcher keeps in a work's own folder.
const LAUNCHER_PREFIX: &str = ".dla-";

/// An add-on whose place in the game is sure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonPlacement {
    /// The folder of the add-on to copy from, past its wrappers; None for
    /// its own top.
    pub copy_from: Option<RelativePath>,
    /// The folder of the game to copy into; None for its own top.
    pub copy_into: Option<RelativePath>,
    /// What to copy: the folders, then the files, each by name.
    pub items: Vec<AddonItem>,
    /// Every file the items hold, and where each lands.
    pub files: Vec<PlacedFile>,
    /// Whether the game names what the files meet exactly as the add-on
    /// does. Copied by hand where case counts, a name that differs only in
    /// case would end beside the game's own.
    pub spelled_alike: bool,
    /// Set for a published place.
    pub published: Option<PublishedInto>,
}

/// What a published place says beyond the one the launcher finds itself.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PublishedInto {
    /// The folder of the game, from the start program's; None for that
    /// folder itself.
    pub folder: Option<RelativePath>,
    /// Whether the game lacks `copy_into`, the last folder of it.
    pub new_folder: bool,
    /// How many parts of the add-on go in. With more than one, `copy_from`
    /// is the add-on's top and `copy_into` the start program's folder.
    pub parts: usize,
}

/// A part of an add-on that a published place puts into the game.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FoundPart {
    pub from: PartFrom,
    /// As [`crate::published_place::PutPart::into`] writes it.
    pub into: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PartFrom {
    /// What is in this folder; `""` for the add-on's top.
    Folder(String),
    File(RelativePath),
}

impl AddonPlacement {
    pub fn replaces(&self) -> usize {
        self.files.iter().filter(|file| file.replaces).count()
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AddonItem {
    pub name: String,
    pub folder: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AddonRefusal {
    /// The add-on holds only documents.
    NothingToCopy,
    /// It brings a program, which may be how it is installed.
    OwnProgram,
    SaveFile,
    /// No place, or more than one.
    Unclear,
    /// A file would land on one of the launcher's.
    LaunchersFile,
    /// The program Play starts is not where it should be.
    StartMissing,
}

/// The place of an add-on's files, or why there is none to be sure of.
///
/// Documents say nothing about the place. Folders that every other file
/// shares may be wrappers, so each of them is tried as the top, against the
/// game's folder and each folder down to its start program. There, a file
/// is anchored when it replaces an installed file or lies in a top folder
/// the game has. The pair that anchors most files wins, then the one that
/// replaces most. It is taken only when every file in a folder is anchored
/// and no other pair does as well with another result.
pub fn place_addon(
    start: &RelativePath,
    addon: &[InstalledEntry],
    game: &[InstalledEntry],
    launchers: &[GameFileChange],
) -> Result<AddonPlacement, AddonRefusal> {
    let files = files_to_copy(addon)?;
    let payload = files
        .iter()
        .copied()
        .filter(|path| !is_document(path))
        .collect::<Vec<_>>();
    if payload.is_empty() {
        return Err(AddonRefusal::NothingToCopy);
    }
    if payload.iter().any(|path| is_save(path)) {
        return Err(AddonRefusal::SaveFile);
    }
    let tree = InstalledTree::new(game);
    let bases = tree
        .start_folders(start)
        .ok_or(AddonRefusal::StartMissing)?;
    let (top, base) = best_place(&tree, &payload, &bases)?;
    laid_out(
        &tree,
        &files,
        &payload,
        &top,
        &base,
        launchers,
        Loose::GamesOwn,
    )
}

/// The place of the `parts` a published place names (ADR 0121). The same is
/// refused as for a place found by the files alone: a program anywhere in
/// the add-on, a save, a file of the launcher's, a link.
pub fn place_parts(
    start: &RelativePath,
    addon: &[InstalledEntry],
    parts: &[FoundPart],
    game: &[InstalledEntry],
    launchers: &[GameFileChange],
) -> Result<AddonPlacement, AddonRefusal> {
    let files = files_to_copy(addon)?;
    let tree = InstalledTree::new(game);
    let bases = tree
        .start_folders(start)
        .ok_or(AddonRefusal::StartMissing)?;
    let start_folder = &bases[bases.len() - 1];
    let mut placed = Vec::new();
    for part in parts {
        let into = folder_named(&tree, start_folder, &part.into)?;
        let (top, taken, loose) = match &part.from {
            // A guide among them is no harm in a folder of their own.
            PartFrom::Folder(folder) if into.new => (folder.as_str(), files.clone(), Loose::All),
            PartFrom::Folder(folder) => (folder.as_str(), files.clone(), Loose::OfItsKind),
            PartFrom::File(file) => (
                file.as_str()
                    .rsplit_once('/')
                    .map_or("", |(folder, _)| folder),
                files.iter().copied().filter(|path| *path == file).collect(),
                Loose::All,
            ),
        };
        let payload = taken
            .iter()
            .copied()
            .filter(|path| below(path, top).is_some() && !is_document(path))
            .collect::<Vec<_>>();
        let place = laid_out(&tree, &taken, &payload, top, &into.path, launchers, loose)?;
        if place.files.is_empty() {
            return Err(AddonRefusal::NothingToCopy);
        }
        if place
            .files
            .iter()
            .any(|file| is_save(&file.from) || is_save(&file.to))
        {
            return Err(AddonRefusal::SaveFile);
        }
        placed.push((into, place));
    }
    let targets = placed
        .iter()
        .flat_map(|(_, place)| &place.files)
        .map(|file| file.to.as_str().to_lowercase())
        .collect::<Vec<_>>();
    let files = targets.iter().map(String::as_str).collect::<HashSet<_>>();
    // One part's file where another has a file, or a folder.
    let met = files.len() != targets.len()
        || targets.iter().any(|path| {
            path.match_indices('/')
                .any(|(end, _)| files.contains(&path[..end]))
        });
    if met {
        return Err(AddonRefusal::Unclear);
    }
    let count = placed.len();
    let mut placed = placed.into_iter();
    let (into, first) = placed.next().ok_or(AddonRefusal::Unclear)?;
    if count == 1 {
        return Ok(AddonPlacement {
            published: Some(PublishedInto {
                folder: RelativePath::parse(inside_folder(&into.path, start_folder)).ok(),
                new_folder: into.new,
                parts: count,
            }),
            ..first
        });
    }
    let mut whole = AddonPlacement {
        copy_from: None,
        copy_into: RelativePath::parse(start_folder.as_str()).ok(),
        published: Some(PublishedInto {
            folder: None,
            new_folder: false,
            parts: count,
        }),
        ..first
    };
    for (_, place) in placed {
        whole.items.extend(place.items);
        whole.files.extend(place.files);
        whole.spelled_alike &= place.spelled_alike;
    }
    Ok(whole)
}

/// The add-on's files without the launcher's own; refused with a link or a
/// program among them.
fn files_to_copy(addon: &[InstalledEntry]) -> Result<Vec<&RelativePath>, AddonRefusal> {
    let mut files = Vec::new();
    for entry in addon {
        if entry.path.as_str().starts_with(LAUNCHER_PREFIX) {
            continue;
        }
        match entry.kind {
            InstalledEntryKind::File => files.push(&entry.path),
            InstalledEntryKind::Folder => {}
            InstalledEntryKind::Other => return Err(AddonRefusal::Unclear),
        }
    }
    if files.iter().any(|path| is_program(path)) {
        return Err(AddonRefusal::OwnProgram);
    }
    Ok(files)
}

struct IntoFolder {
    /// In the installed spelling, from the game's root.
    path: String,
    /// The game lacks its last folder.
    new: bool,
}

/// The folder of the game that `into` names, from the start program's; at
/// most its last part may be missing.
fn folder_named(
    tree: &InstalledTree<'_>,
    start_folder: &str,
    into: &str,
) -> Result<IntoFolder, AddonRefusal> {
    let here = |path: String| IntoFolder { path, new: false };
    let (first, rest) = into.split_once('/').unwrap_or((into, ""));
    let (from, rest) = if first == DATA_FOLDER {
        let mut data = tree.children(start_folder).filter(|entry| {
            entry.kind == InstalledEntryKind::Folder
                && entry.path.as_str().to_lowercase().ends_with("_data")
        });
        match (data.next(), data.next()) {
            (Some(only), None) => (only.path.as_str(), rest),
            _ => return Err(AddonRefusal::Unclear),
        }
    } else {
        (start_folder, into)
    };
    if rest.is_empty() {
        return Ok(here(from.to_owned()));
    }
    match tree.find(from, rest) {
        Found::Entry(entry) if entry.kind == InstalledEntryKind::Folder => {
            Ok(here(entry.path.as_str().to_owned()))
        }
        Found::Absent { at, rest } if !rest.contains('/') => Ok(IntoFolder {
            path: joined(&at, &rest),
            new: true,
        }),
        _ => Err(AddonRefusal::Unclear),
    }
}

/// The folder of the add-on whose content goes into which of `bases`.
fn best_place(
    tree: &InstalledTree<'_>,
    payload: &[&RelativePath],
    bases: &[String],
) -> Result<(String, String), AddonRefusal> {
    let mut best: Vec<(Fit, String, String)> = Vec::new();
    for top in shared_folders(payload) {
        for base in bases {
            let fit = Fit::of(tree, payload, &top, base);
            match best.first().map(|(held, _, _)| fit.cmp(held)) {
                Some(std::cmp::Ordering::Less) => continue,
                Some(std::cmp::Ordering::Equal) => {}
                Some(std::cmp::Ordering::Greater) | None => best.clear(),
            }
            best.push((fit, top.clone(), base.clone()));
        }
    }
    let (fit, _, _) = best.first().ok_or(AddonRefusal::Unclear)?;
    if fit.anchored == 0 || fit.strays.0 > 0 {
        return Err(AddonRefusal::Unclear);
    }
    // Dropping a wrapper the game has too is the same place told twice.
    let results = best
        .iter()
        .map(|(_, top, base)| joined(base, inside(payload[0], top)).to_lowercase())
        .collect::<HashSet<_>>();
    if results.len() > 1 {
        return Err(AddonRefusal::Unclear);
    }
    let start_folder = &bases[bases.len() - 1];
    let chosen = best
        .iter()
        .position(|(_, _, base)| base == start_folder)
        .unwrap_or(0);
    let (_, top, base) = best.swap_remove(chosen);
    Ok((top, base))
}

/// How well the add-on fits a place, the better the greater.
#[derive(Eq, Ord, PartialEq, PartialOrd)]
struct Fit {
    anchored: usize,
    replaced: usize,
    /// Files in a folder the game does not have.
    strays: std::cmp::Reverse<usize>,
}

impl Fit {
    fn of(tree: &InstalledTree<'_>, payload: &[&RelativePath], top: &str, base: &str) -> Self {
        let mut fit = Self {
            anchored: 0,
            replaced: 0,
            strays: std::cmp::Reverse(0),
        };
        for path in payload {
            let path = inside(path, top);
            if is_installed(tree, base, path) {
                fit.anchored += 1;
                fit.replaced += 1;
            } else if let Some((folder, _)) = path.split_once('/') {
                if matches!(tree.find(base, folder), Found::Entry(entry) if entry.kind == InstalledEntryKind::Folder)
                {
                    fit.anchored += 1;
                } else {
                    fit.strays.0 += 1;
                }
            }
        }
        fit
    }
}

/// Which pictures at the top of what is copied go in: most only show how to
/// install the add-on. Documents there never do, but for the game's own.
#[derive(Clone, Copy, Eq, PartialEq)]
enum Loose {
    /// Those the game has.
    GamesOwn,
    /// Those of a kind the folder they go into holds.
    OfItsKind,
    /// Every one.
    All,
}

fn laid_out(
    tree: &InstalledTree<'_>,
    files: &[&RelativePath],
    payload: &[&RelativePath],
    top: &str,
    base: &str,
    launchers: &[GameFileChange],
    loose: Loose,
) -> Result<AddonPlacement, AddonRefusal> {
    let launchers = LauncherPaths::new(launchers);
    let folders = payload
        .iter()
        .filter_map(|path| inside(path, top).split_once('/'))
        .map(|(folder, _)| folder)
        .collect::<HashSet<_>>();
    let mut items = BTreeMap::new();
    let mut placed = Vec::new();
    let mut taken = HashSet::new();
    let mut spelled_alike = true;
    for path in files {
        let Some(rest) = below(path, top) else {
            continue;
        };
        let folder = rest.split_once('/').map(|(folder, _)| folder);
        // A copied folder brings its documents along. At the top, documents
        // are left out, and so are pictures, which show how to install,
        // unless the game has them.
        let copied = match folder {
            Some(folder) => folders.contains(folder),
            None => match name_and_extension(rest).1.as_str() {
                page_or_picture if PAGES_AND_PICTURES.contains(&page_or_picture) => match loose {
                    Loose::GamesOwn => {
                        readme_rank(rest).is_none() && is_installed(tree, base, rest)
                    }
                    Loose::OfItsKind => {
                        !names_a_document(rest) && has_kind(tree, base, page_or_picture)
                    }
                    Loose::All => !names_a_document(rest),
                },
                _ => !names_a_document(rest),
            },
        };
        if !copied {
            continue;
        }
        let relative = RelativePath::parse(rest).map_err(|_| AddonRefusal::Unclear)?;
        let target = tree
            .target(base, &relative, &launchers)
            .map_err(|refusal| match refusal {
                TargetRefusal::LaunchersOwn(_) => AddonRefusal::LaunchersFile,
                TargetRefusal::NotAFile(_)
                | TargetRefusal::InTheWay(_)
                | TargetRefusal::CaseClash(_) => AddonRefusal::Unclear,
            })?;
        // Its marker and folders aside too, which the record does not list.
        if target
            .to
            .as_str()
            .split('/')
            .any(|part| part.starts_with(LAUNCHER_PREFIX))
        {
            return Err(AddonRefusal::LaunchersFile);
        }
        if !taken.insert(target.to.as_str().to_lowercase()) {
            return Err(AddonRefusal::Unclear);
        }
        spelled_alike &= target.to.as_str() == joined(base, rest);
        items.insert(
            (folder.is_none(), folder.unwrap_or(rest).to_owned()),
            folder.is_some(),
        );
        placed.push(PlacedFile {
            from: (*path).clone(),
            to: target.to,
            replaces: target.replaces,
        });
    }
    Ok(AddonPlacement {
        copy_from: RelativePath::parse(top).ok(),
        copy_into: RelativePath::parse(base).ok(),
        items: items
            .into_iter()
            .map(|((_, name), folder)| AddonItem { name, folder })
            .collect(),
        files: placed,
        spelled_alike,
        published: None,
    })
}

/// The top (`""`) and each folder that all of `paths` are in.
fn shared_folders(paths: &[&RelativePath]) -> Vec<String> {
    let mut shared = vec![String::new()];
    let Some(first) = paths.first() else {
        return shared;
    };
    for (end, _) in first.as_str().match_indices('/') {
        let folder = &first.as_str()[..end];
        if !paths.iter().all(|path| below(path, folder).is_some()) {
            break;
        }
        shared.push(folder.to_owned());
    }
    shared
}

fn below<'a>(path: &'a RelativePath, folder: &str) -> Option<&'a str> {
    if folder.is_empty() {
        return Some(path.as_str());
    }
    path.as_str().strip_prefix(folder)?.strip_prefix('/')
}

/// `path` below `folder`, which holds it; `""` for the folder itself.
fn inside_folder<'a>(path: &'a str, folder: &str) -> &'a str {
    path.strip_prefix(folder)
        .map_or(path, |below| below.trim_start_matches('/'))
}

fn has_kind(tree: &InstalledTree<'_>, folder: &str, extension: &str) -> bool {
    tree.children(folder).any(|entry| {
        entry.kind == InstalledEntryKind::File
            && name_and_extension(entry.path.as_str()).1 == extension
    })
}

fn inside<'a>(path: &'a RelativePath, folder: &str) -> &'a str {
    below(path, folder).unwrap_or(path.as_str())
}

fn is_installed(tree: &InstalledTree<'_>, base: &str, path: &str) -> bool {
    matches!(tree.find(base, path), Found::Entry(entry) if entry.kind == InstalledEntryKind::File)
}

fn name_and_extension(path: &str) -> (String, String) {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let extension = name
        .rsplit_once('.')
        .map_or_else(String::new, |(_, extension)| extension.to_owned());
    (name, extension)
}

/// Whether the file is one to read, which says nothing about the place.
pub fn is_document(path: &RelativePath) -> bool {
    names_a_document(path.as_str())
}

fn names_a_document(path: &str) -> bool {
    let (name, extension) = name_and_extension(path);
    DOCUMENTS.contains(&extension.as_str())
        || SYSTEM_FILES.contains(&name.as_str())
        || name.starts_with("._")
        || path
            .split('/')
            .any(|part| part.eq_ignore_ascii_case("__MACOSX"))
}

/// Whether the file is a program, or a part of one that is a folder.
pub fn is_program(path: &RelativePath) -> bool {
    let path = path.as_str();
    let (_, extension) = name_and_extension(path);
    PROGRAMS.contains(&extension.as_str())
        || path
            .split('/')
            .any(|part| PROGRAM_FOLDERS.contains(&name_and_extension(part).1.as_str()))
}

/// Whether the file is a part of the game's engine, which an add-on never
/// changes: machine code by its name. What an engine reads and runs itself,
/// such as the scripts of a game, is the game's data.
pub fn is_library(path: &RelativePath) -> bool {
    let (name, extension) = name_and_extension(path.as_str());
    LIBRARIES.contains(&extension.as_str()) || name.contains(".so.")
}

pub(crate) fn is_save_folder(name: &str) -> bool {
    SAVE_FOLDERS.contains(&name.to_lowercase().as_str())
}

/// Whether the file is a player's save, by its name or folder.
pub fn is_save(path: &RelativePath) -> bool {
    let path = path.as_str();
    let (name, extension) = name_and_extension(path);
    SAVES.contains(&extension.as_str())
        || SAVE_FILES.contains(&name.as_str())
        || (name.starts_with("save") && NUMBERED_SAVES.contains(&extension.as_str()))
        || path
            .rsplit_once('/')
            .is_some_and(|(folders, _)| folders.split('/').any(is_save_folder))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translation::GameFileChangeKind;

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).expect("fixture path")
    }

    /// The files at `paths` with every folder on the way; `@` at the end
    /// makes a link.
    fn tree(paths: &[&str]) -> Vec<InstalledEntry> {
        let mut entries = BTreeMap::new();
        for value in paths {
            for (end, _) in value.match_indices('/') {
                entries.insert(value[..end].to_owned(), InstalledEntryKind::Folder);
            }
            match value.strip_suffix('@') {
                Some(link) => entries.insert(link.to_owned(), InstalledEntryKind::Other),
                None => entries.insert((*value).to_owned(), InstalledEntryKind::File),
            };
        }
        entries
            .into_iter()
            .map(|(value, kind)| InstalledEntry {
                path: path(&value),
                kind,
            })
            .collect()
    }

    fn placed(start: &str, addon: &[&str], game: &[&str]) -> Result<AddonPlacement, AddonRefusal> {
        place_addon(&path(start), &tree(addon), &tree(game), &[])
    }

    fn lines(placement: &AddonPlacement) -> Vec<(&str, &str, bool)> {
        placement
            .files
            .iter()
            .map(|file| (file.from.as_str(), file.to.as_str(), file.replaces))
            .collect()
    }

    fn names(placement: &AddonPlacement) -> Vec<(&str, bool)> {
        placement
            .items
            .iter()
            .map(|item| (item.name.as_str(), item.folder))
            .collect()
    }

    fn folder(path: &Option<RelativePath>) -> &str {
        path.as_ref().map_or("", RelativePath::as_str)
    }

    const GAME: [&str; 6] = [
        "Game.exe",
        "package.json",
        "readme.txt",
        "www/index.html",
        "www/data/Map001.json",
        "www/js/plugins.js",
    ];

    #[test]
    fn an_add_on_goes_where_its_folders_are_and_its_readme_stays() {
        let placement = placed(
            "Game.exe",
            &[
                "readme.txt",
                "www/data/Map001.json",
                "www/data/Map900.json",
                "www/data/notes.txt",
                "www/movies/end.webm",
            ],
            &GAME,
        )
        .unwrap();
        assert_eq!(folder(&placement.copy_from), "");
        assert_eq!(folder(&placement.copy_into), "");
        assert_eq!(names(&placement), [("www", true)]);
        assert_eq!(
            lines(&placement),
            [
                ("www/data/Map001.json", "www/data/Map001.json", true),
                ("www/data/Map900.json", "www/data/Map900.json", false),
                ("www/data/notes.txt", "www/data/notes.txt", false),
                ("www/movies/end.webm", "www/movies/end.webm", false),
            ]
        );
        assert_eq!(placement.replaces(), 1);
        assert!(placement.spelled_alike);
    }

    #[test]
    fn wrappers_of_the_add_on_and_of_the_game_are_passed() {
        let placement = placed(
            "作品/Game.exe",
            &[
                "追加データ/説明書.txt",
                "追加データ/本体/img/新しい絵.png",
                "追加データ/本体/data/Map900.json",
            ],
            &["作品/Game.exe", "作品/data/Map001.json", "作品/img/絵.png"],
        )
        .unwrap();
        assert_eq!(folder(&placement.copy_from), "追加データ/本体");
        assert_eq!(folder(&placement.copy_into), "作品");
        assert_eq!(names(&placement), [("data", true), ("img", true)]);
        assert_eq!(placement.replaces(), 0);
    }

    #[test]
    fn a_wrapper_the_game_has_too_is_one_place_told_by_the_start_folder() {
        let game = ["Work/Game.exe", "Work/data/a.json"];
        let placement = placed("Work/Game.exe", &["Work/data/b.json"], &game).unwrap();
        assert_eq!(folder(&placement.copy_from), "Work");
        assert_eq!(folder(&placement.copy_into), "Work");
        assert_eq!(names(&placement), [("data", true)]);
    }

    #[test]
    fn a_folder_only_some_files_share_is_no_wrapper() {
        assert_eq!(
            placed(
                "Game.exe",
                &["Part A/www/data/b.json", "Part B/www/data/c.json"],
                &GAME
            ),
            Err(AddonRefusal::Unclear)
        );
    }

    #[test]
    fn loose_files_go_only_beside_files_that_are_anchored() {
        let placement = placed(
            "Game.exe",
            &[
                "www/data/b.json",
                "package.json",
                "extra.pak",
                "index.html",
                "icon.png",
                "credits.html",
                "手順.PNG",
                "changes.txt",
                "Readme.txt",
            ],
            &[
                "Game.exe",
                "package.json",
                "index.html",
                "icon.png",
                "changes.txt",
                "readme.txt",
                "www/data/a.json",
            ],
        )
        .unwrap();
        assert_eq!(
            names(&placement),
            [
                ("www", true),
                ("extra.pak", false),
                ("icon.png", false),
                ("index.html", false),
                ("package.json", false),
            ]
        );
        assert_eq!(placement.replaces(), 3);
        assert_eq!(
            placed("Game.exe", &["extra.pak"], &GAME),
            Err(AddonRefusal::Unclear)
        );
        assert_eq!(
            names(&placed("Game.exe", &["data.dts"], &["Game.exe", "data.dts"]).unwrap()),
            [("data.dts", false)]
        );
    }

    #[test]
    fn a_folder_the_game_does_not_have_is_no_place() {
        for addon in [
            &["bonus/art.png"][..],
            &["www/data/b.json", "bonus/art.png"],
        ] {
            assert_eq!(placed("Game.exe", addon, &GAME), Err(AddonRefusal::Unclear));
        }
    }

    #[test]
    fn a_folder_of_documents_is_left_out() {
        let placement =
            placed("Game.exe", &["How to/step 1.txt", "www/data/b.json"], &GAME).unwrap();
        assert_eq!(names(&placement), [("www", true)]);
    }

    #[test]
    fn an_add_on_with_a_program_is_never_placed() {
        // An engine whose add-on has a data archive of the same name as the
        // game's: the program makes it a work of its own.
        assert_eq!(
            placed(
                "Start.exe",
                &["Extra/data.xp3", "Extra/Extra.exe"],
                &["Start.exe", "data.xp3"]
            ),
            Err(AddonRefusal::OwnProgram)
        );
        for program in [
            "Setup.EXE",
            "tools/apply.bat",
            "patch.msi",
            "Patch.app/Contents/run",
        ] {
            assert_eq!(
                placed("Game.exe", &["www/data/b.json", program], &GAME),
                Err(AddonRefusal::OwnProgram),
                "{program}"
            );
        }
    }

    #[test]
    fn two_places_that_do_equally_well_are_refused() {
        let game = [
            "Work/Game.exe",
            "Work/data/a.json",
            "data/a.json",
            "data/only here.json",
        ];
        for addon in [&["data/new.json"][..], &["data/a.json"]] {
            assert_eq!(
                placed("Work/Game.exe", addon, &game),
                Err(AddonRefusal::Unclear)
            );
        }
        let placement = placed("Work/Game.exe", &["data/only here.json"], &game).unwrap();
        assert_eq!(folder(&placement.copy_into), "");
    }

    #[test]
    fn names_meet_without_case_keep_the_games_spelling_and_say_so() {
        let game = ["GAME.EXE", "Www/Data/マップ.JSON"];
        let placement = placed("GAME.EXE", &["www/data/マップ.json"], &game).unwrap();
        assert_eq!(
            lines(&placement),
            [("www/data/マップ.json", "Www/Data/マップ.JSON", true)]
        );
        assert!(!placement.spelled_alike);
        assert!(
            placed("GAME.EXE", &["Www/Data/new.json"], &game)
                .unwrap()
                .spelled_alike
        );
    }

    #[test]
    fn names_that_meet_two_files_or_each_other_are_refused() {
        assert_eq!(
            placed(
                "Game.exe",
                &["DATA/new/a.json", "www/b.json"],
                &["Game.exe", "Data/a.json", "data/a.json", "www/a.json"]
            ),
            Err(AddonRefusal::Unclear)
        );
        assert_eq!(
            placed("Game.exe", &["www/data/A.png", "www/data/a.png"], &GAME),
            Err(AddonRefusal::Unclear)
        );
    }

    #[test]
    fn a_folder_or_link_where_a_file_goes_is_refused() {
        let game = [
            "Game.exe",
            "www/data/a.json",
            "www/movies/one/a.webm",
            "www/link@",
        ];
        for addon in [
            "www/movies/one",
            "www/link",
            "www/link/x.png",
            "www/data/a.json/x.png",
        ] {
            assert_eq!(
                placed("Game.exe", &[addon], &game),
                Err(AddonRefusal::Unclear),
                "{addon}"
            );
        }
        assert_eq!(
            placed("Game.exe", &["www/data/b.json", "www/shortcut@"], &GAME),
            Err(AddonRefusal::Unclear)
        );
    }

    #[test]
    fn a_save_is_never_placed() {
        let game = ["Game.exe", "save/config.rpgsave", "www/data/a.json"];
        for save in [
            "save/file1.rpgsave",
            "www/file1.rmmzsave",
            "Save01.rvdata2",
            "www/SaveData/one.bin",
            "www/slot1.SaveData",
            "www/SAVEDATA.dat",
        ] {
            assert_eq!(
                placed("Game.exe", &["www/data/b.json", save], &game),
                Err(AddonRefusal::SaveFile),
                "{save}"
            );
        }
        for own in [
            "www/se/Save1.ogg",
            "www/js/SaveScreen.js",
            "www/Map001.rvdata2",
        ] {
            assert!(placed("Game.exe", &[own], &game).is_ok(), "{own}");
        }
    }

    #[test]
    fn the_launchers_files_are_left_out_of_an_add_on_and_kept_in_a_game() {
        let marked = placed(
            "Game.exe",
            &[".dla-installation.json", "Pack/www/data/b.json"],
            &GAME,
        )
        .unwrap();
        assert_eq!(folder(&marked.copy_from), "Pack");

        let change = |value: &str, kind| GameFileChange {
            path: path(value),
            kind,
        };
        let changes = [
            change("www/js/plugins/Launcher.js", GameFileChangeKind::Added),
            change(
                "Data.wolf",
                GameFileChangeKind::Moved {
                    to: path("Data.wolf.original"),
                },
            ),
        ];
        let game = tree(&[
            "Game.exe",
            "Data.wolf",
            "Data.wolf.original",
            "www/js/plugins/Launcher.js",
        ]);
        for addon in [
            "www/js/plugins/launcher.js",
            "Data.wolf",
            "www/dla-translation/texts.json",
        ] {
            assert_eq!(
                place_addon(&path("Game.exe"), &tree(&[addon]), &game, &changes),
                Err(AddonRefusal::LaunchersFile),
                "{addon}"
            );
        }
        assert!(
            place_addon(
                &path("Game.exe"),
                &tree(&["www/js/plugins/Other.js"]),
                &game,
                &changes
            )
            .is_ok()
        );
    }

    #[test]
    fn documents_alone_and_a_missing_start_program_have_no_place() {
        assert_eq!(
            placed(
                "Game.exe",
                &["readme.txt", "Thumbs.db", "__MACOSX/a"],
                &GAME
            ),
            Err(AddonRefusal::NothingToCopy)
        );
        assert_eq!(
            placed("Other.exe", &["www/data/b.json"], &GAME),
            Err(AddonRefusal::StartMissing)
        );
    }

    #[test]
    fn files_copied_in_by_hand_all_replace_the_games() {
        let mut game = GAME.to_vec();
        game.push("www/data/Map900.json");
        let placement = placed("Game.exe", &["www/data/Map900.json"], &game).unwrap();
        assert_eq!(placement.replaces(), placement.files.len());
    }

    fn put(from: &str, into: &str) -> FoundPart {
        FoundPart {
            from: match from.strip_suffix('!') {
                Some(file) => PartFrom::File(path(file)),
                None => PartFrom::Folder(from.to_owned()),
            },
            into: into.to_owned(),
        }
    }

    const WORK: [&str; 6] = [
        "Work/Game.exe",
        "Work/Game_Data/app.info",
        "Work/Game_Data/StreamingAssets/base.dat",
        "Work/Game_Data/StreamingAssets/title.png",
        "Work/Save/one.bin",
        "Work/link@",
    ];

    fn parted(
        addon: &[&str],
        parts: &[FoundPart],
        game: &[&str],
    ) -> Result<AddonPlacement, AddonRefusal> {
        place_parts(
            &path("Work/Game.exe"),
            &tree(addon),
            parts,
            &tree(game),
            &[],
        )
    }

    fn told(placement: &AddonPlacement) -> (&str, bool, usize) {
        let told = placement.published.as_ref().expect("published");
        (folder(&told.folder), told.new_folder, told.parts)
    }

    #[test]
    fn a_published_place_puts_one_folder_where_it_says() {
        let addon = [
            "guide.png",
            "Content/extra.dat",
            "Content/base.dat",
            "Content/new.png",
            "Content/how.jpg",
            "Content/readme.txt",
            "Content/sub/notes.txt",
            "Content/sub/voice.dat",
        ];
        assert_eq!(
            place_addon(&path("Work/Game.exe"), &tree(&addon), &tree(&WORK), &[]),
            Err(AddonRefusal::Unclear)
        );
        let place = parted(&addon, &[put("Content", "{data}/streamingassets")], &WORK).unwrap();
        assert_eq!(folder(&place.copy_from), "Content");
        assert_eq!(folder(&place.copy_into), "Work/Game_Data/StreamingAssets");
        assert_eq!(told(&place), ("Game_Data/StreamingAssets", false, 1));
        assert_eq!(
            lines(&place)
                .iter()
                .map(|(from, to, replaces)| (
                    *from,
                    to.rsplit_once("StreamingAssets/").unwrap().1,
                    *replaces
                ))
                .collect::<Vec<_>>(),
            [
                ("Content/base.dat", "base.dat", true),
                ("Content/extra.dat", "extra.dat", false),
                ("Content/new.png", "new.png", false),
                ("Content/sub/notes.txt", "sub/notes.txt", false),
                ("Content/sub/voice.dat", "sub/voice.dat", false),
            ]
        );
        assert!(place.spelled_alike);

        let top = parted(&addon, &[put("Content", "")], &WORK).unwrap();
        assert_eq!(told(&top), ("", false, 1));
        assert_eq!(folder(&top.copy_into), "Work");
    }

    #[test]
    fn a_published_place_may_add_one_folder() {
        let addon = ["guide.png", "Content/a.dat"];
        let place = parted(&addon, &[put("Content", "{data}/Mods")], &WORK).unwrap();
        assert_eq!(told(&place), ("Game_Data/Mods", true, 1));
        assert_eq!(
            lines(&place),
            [("Content/a.dat", "Work/Game_Data/Mods/a.dat", false)]
        );
        for into in ["{data}/Mods/Extra", "New/Mods"] {
            assert_eq!(
                parted(&addon, &[put("Content", into)], &WORK),
                Err(AddonRefusal::Unclear),
                "{into}"
            );
        }
    }

    #[test]
    fn a_file_or_a_link_on_the_way_and_an_unsure_data_folder_are_refused() {
        let addon = ["guide.png", "Content/a.dat"];
        let into = |into: &str, game: &[&str]| parted(&addon, &[put("Content", into)], game);
        for path in ["link", "link/in", "Game.exe", "Game.exe/in"] {
            assert_eq!(into(path, &WORK), Err(AddonRefusal::Unclear), "{path}");
        }
        for game in [
            &["Work/Game.exe"][..],
            &["Work/Game.exe", "Work/A_Data/x", "Work/B_Data/x"],
            &["Work/Game.exe", "Work/A_Data@"],
        ] {
            assert_eq!(into("{data}", game), Err(AddonRefusal::Unclear), "{game:?}");
        }
        assert_eq!(
            into("Mods", &["Work/Game.exe", "Work/Mods/x", "Work/mods/y"]),
            Err(AddonRefusal::Unclear)
        );
        assert_eq!(
            into("", &["Work/Other.exe"]),
            Err(AddonRefusal::StartMissing)
        );
    }

    #[test]
    fn a_published_place_brings_no_program_save_link_or_launcher_file() {
        let into = |addon: &[&str], into: &str| parted(addon, &[put("Content", into)], &WORK);
        for (extra, refusal) in [
            ("Tools/setup.exe", AddonRefusal::OwnProgram),
            ("Content/run.bat", AddonRefusal::OwnProgram),
            ("elsewhere@", AddonRefusal::Unclear),
            ("Content/file1.rpgsave", AddonRefusal::SaveFile),
            ("Content/Save/one.bin", AddonRefusal::SaveFile),
            ("Content/slot.savedata", AddonRefusal::SaveFile),
            ("Content/SaveData.dat", AddonRefusal::SaveFile),
            ("Content/dla-cheats/x.js", AddonRefusal::LaunchersFile),
            (
                "Content/.dla-installation.json",
                AddonRefusal::LaunchersFile,
            ),
        ] {
            assert_eq!(into(&["Content/a.dat", extra], ""), Err(refusal), "{extra}");
        }
        assert_eq!(
            into(&["Content/a.dat"], "Save"),
            Err(AddonRefusal::SaveFile)
        );
        // What stays out of the game may be a save.
        assert!(into(&["Content/a.dat", "Save/all.sav"], "").is_ok());
        assert_eq!(
            into(&["Content/readme.txt", "Content/how.png"], ""),
            Err(AddonRefusal::NothingToCopy)
        );
        let moved = GameFileChange {
            path: path("Work/a.dat"),
            kind: GameFileChangeKind::Added,
        };
        assert_eq!(
            place_parts(
                &path("Work/Game.exe"),
                &tree(&["Content/a.dat"]),
                &[put("Content", "")],
                &tree(&["Work/Game.exe", "Work/a.dat"]),
                &[moved]
            ),
            Err(AddonRefusal::LaunchersFile)
        );
    }

    #[test]
    fn several_parts_go_in_together_or_not_at_all() {
        let addon = ["One/a.dat", "Two/b.dat", "extra.png", "guide.png"];
        let place = parted(
            &addon,
            &[
                put("One", "{data}"),
                put("Two", "{data}/StreamingAssets"),
                put("extra.png!", ""),
            ],
            &WORK,
        )
        .unwrap();
        assert_eq!(told(&place), ("", false, 3));
        assert_eq!(place.copy_from, None);
        assert_eq!(
            lines(&place)
                .iter()
                .map(|(_, to, _)| *to)
                .collect::<Vec<_>>(),
            [
                "Work/Game_Data/a.dat",
                "Work/Game_Data/StreamingAssets/b.dat",
                "Work/extra.png"
            ]
        );
        for meeting in [["One/a.dat", "Two/A.dat"], ["One/a.dat", "Two/a.dat/b.dat"]] {
            assert_eq!(
                parted(&meeting, &[put("One", ""), put("Two", "")], &WORK),
                Err(AddonRefusal::Unclear),
                "{meeting:?}"
            );
        }
        assert_eq!(parted(&addon, &[], &WORK), Err(AddonRefusal::Unclear));
    }
}

//! What the `addon_places` tool does for the writer of a published place
//! (ADR 0121). Each command answers with the lines to print.

use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fmt::Write,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use dla_application::{
    addon_layers::{AddonGameState, AddonLayerParts, AddonLayerService},
    addons::{
        AddonFolders, AddonPlaceTools, AddonService, MarkedFiles, PartMark, PlaceIgnored,
        PublishedPlaces, WorkRelationReader,
    },
    catalog::CatalogReader,
};
use dla_archive::{DesktopAddonFiles, DesktopAddonFolders};
use dla_domain::{
    CatalogWorkDetail,
    addon::readme_rank,
    addon_place::{
        AddonPlacement, FoundPart, PartFrom, is_document, is_library, is_program, is_save,
        place_addon, place_parts,
    },
    fix::{InstalledEntry, InstalledEntryKind, listed_version_day},
    installation::RelativePath,
    package::is_helper_program,
    published_place::{DATA_FOLDER, PublishedPlace, PutPart},
};
use dla_game_translation::{
    DesktopGameFolder, note_passed_check, pack_addon_places, read_addon_place,
};
use dla_sqlite::SqliteLibraryStore;

use super::library::{self, NOW, NoMarks, differences, id, snapshot};

const OPERATION: &str = "00000000-0000-4000-8000-0000000000a1";
const PICTURES: [&str; 6] = ["png", "jpg", "jpeg", "gif", "bmp", "webp"];

/// The file lists of works and which work needs which.
pub trait Lists: CatalogReader + WorkRelationReader {}

impl<T: CatalogReader + WorkRelationReader> Lists for T {}

/// What a writer who read the add-on's readme says himself.
#[derive(Default)]
pub struct Told<'a> {
    /// The program Play starts, from the game's top.
    pub start: Option<&'a str>,
    /// The folder or the file of the add-on that goes in.
    pub from: Option<&'a str>,
    /// Where to, as an entry writes it.
    pub into: Option<&'a str>,
}

/// The files of a release or a folder.
struct Files {
    sizes: BTreeMap<RelativePath, u64>,
    entries: Vec<InstalledEntry>,
}

impl Files {
    fn new(sizes: BTreeMap<RelativePath, u64>) -> Self {
        let mut folders = BTreeSet::new();
        for path in sizes.keys() {
            for (end, _) in path.as_str().match_indices('/') {
                folders.insert(&path.as_str()[..end]);
            }
        }
        let entry = |path, kind| InstalledEntry { path, kind };
        let entries = folders
            .into_iter()
            .filter_map(|folder| RelativePath::parse(folder).ok())
            .map(|folder| entry(folder, InstalledEntryKind::Folder))
            .chain(
                sizes
                    .keys()
                    .map(|file| entry(file.clone(), InstalledEntryKind::File)),
            )
            .collect();
        Self { sizes, entries }
    }

    fn read(root: &Path) -> Result<Self, String> {
        let folders = DesktopAddonFolders::new();
        let root = text(root)?;
        let entries = folders.entries(root)?;
        let files = entries
            .iter()
            .filter(|entry| entry.kind == InstalledEntryKind::File)
            .map(|entry| &entry.path)
            .collect::<Vec<_>>();
        let sizes = folders.sizes(root, &files)?;
        Ok(Self {
            sizes: files.into_iter().cloned().zip(sizes).collect(),
            entries,
        })
    }

    fn marked(&self) -> MarkedFiles<'_> {
        MarkedFiles::new(self.sizes.iter().map(|(path, size)| (path, *size)))
    }

    fn below(&self, folder: &str) -> Self {
        Self::new(
            self.sizes
                .iter()
                .filter(|(path, _)| is_below(path, folder))
                .map(|(path, size)| (path.clone(), *size))
                .collect(),
        )
    }

    /// The one program at the shallowest place that is no helper.
    fn start(&self) -> Result<RelativePath, String> {
        let depth = |path: &RelativePath| path.as_str().matches('/').count();
        let programs = self
            .sizes
            .keys()
            .filter(|path| {
                let name = path.as_str().to_lowercase();
                name.ends_with(".exe")
                    && !is_helper_program(&name)
                    // Comes with every game of one engine.
                    && !name.contains("unitycrashhandler")
            })
            .collect::<Vec<_>>();
        let top = programs.iter().map(|path| depth(path)).min();
        let first = programs
            .iter()
            .filter(|path| Some(depth(path)) == top)
            .collect::<Vec<_>>();
        match first.as_slice() {
            [only] => Ok((**only).clone()),
            [] => Err("the game has no program: it cannot take an add-on".to_owned()),
            several => Err(format!(
                "say which program Play starts with --start: {}",
                several
                    .iter()
                    .map(|path| path.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )),
        }
    }
}

fn is_below(path: &RelativePath, folder: &str) -> bool {
    folder.is_empty()
        || path
            .as_str()
            .strip_prefix(folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn text(path: &Path) -> Result<&str, String> {
    path.to_str()
        .ok_or_else(|| format!("{} is no plain text", path.display()))
}

fn parsed(path: &str) -> Result<RelativePath, String> {
    RelativePath::parse(path).map_err(|error| format!("{path}: {error}"))
}

/// The releases of a work by their version day, each with the positions of
/// its archives.
fn releases(detail: &CatalogWorkDetail) -> BTreeMap<String, Vec<usize>> {
    let mut releases = BTreeMap::<String, Vec<usize>>::new();
    for (position, rom) in detail.roms.iter().enumerate() {
        if let Some(day) = listed_version_day(detail, rom) {
            releases.entry(day).or_default().push(position);
        }
    }
    releases
}

fn work(lists: &dyn Lists, code: &str) -> Result<CatalogWorkDetail, String> {
    lists
        .read(code)
        .map_err(|error| error.to_string())?
        .ok_or_else(|| format!("the catalog has no work {code}"))
}

/// The files of one release; None when the catalog lists none of them. A
/// split set lists them with one of its parts, and of two whole archives of
/// one day the last counts.
fn listed(lists: &dyn Lists, code: &str, archives: &[usize]) -> Result<Option<Files>, String> {
    for position in archives.iter().rev() {
        let contents = lists
            .read_rom_contents(code, *position)
            .map_err(|error| error.to_string())?;
        let mut sizes = BTreeMap::new();
        for entry in contents
            .iter()
            .flat_map(|contents| &contents.entries)
            .filter(|entry| !entry.is_directory)
        {
            let size = entry
                .size
                .as_deref()
                .and_then(|size| size.trim().parse::<u64>().ok())
                .ok_or_else(|| format!("{code}: {} has no size", entry.path))?;
            sizes.insert(parsed(&entry.path.replace('\\', "/"))?, size);
        }
        if !sizes.is_empty() {
            return Ok(Some(Files::new(sizes)));
        }
    }
    Ok(None)
}

/// The newest release with a file list, and its day.
fn newest(lists: &dyn Lists, code: &str) -> Result<(String, Files), String> {
    for (day, archives) in releases(&work(lists, code)?).into_iter().rev() {
        if let Some(files) = listed(lists, code, &archives)? {
            return Ok((day, files));
        }
    }
    Err(format!("the catalog lists no files of {code}"))
}

fn base_of(lists: &dyn Lists, addon: &str) -> Result<String, String> {
    let relations = lists
        .read_work_relations(&[addon.to_owned()])
        .map_err(|error| error.to_string())?;
    let mut bases = relations
        .into_iter()
        .filter(|relation| {
            relation.child_work_code.eq_ignore_ascii_case(addon)
                && dla_domain::addon::needs_its_base(&relation.relation_type_code)
        })
        .map(|relation| relation.parent_work_code)
        .collect::<Vec<_>>();
    bases.sort();
    bases
        .into_iter()
        .next()
        .ok_or_else(|| format!("{addon} is no add-on in the catalog"))
}

/// A part of an add-on that looks like it goes into one folder, and why.
struct Look {
    from: PartFrom,
    into: String,
    why: String,
}

/// Reads the file lists of the add-on and of its base's newest release,
/// says what the add-on looks like, and writes a draft into
/// `<folder>/works` when the place is told by the lists or by `told`.
pub fn propose(
    lists: &dyn Lists,
    addon: &str,
    told: &Told<'_>,
    folder: &Path,
) -> Result<String, String> {
    let base = base_of(lists, addon)?;
    let (addon_day, files) = newest(lists, addon)?;
    let (day, game) = newest(lists, &base)?;
    let start = match told.start {
        Some(start) => parsed(start)?,
        None => game.start()?,
    };
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{addon}, release of {addon_day}, {} files\n{base}, release of {day}, {} files, starts {start}",
        files.sizes.len(),
        game.sizes.len()
    );

    let rule = place_addon(&start, &files.entries, &game.entries, &[]);
    let look = match (told.from, told.into) {
        (None, None) => match &rule {
            Ok(place) => {
                let _ = writeln!(
                    out,
                    "The launcher places it itself, into {:?}: it needs no entry.",
                    place.copy_into.as_ref().map_or("", RelativePath::as_str)
                );
                return Ok(out);
            }
            Err(refusal) => {
                let _ = writeln!(out, "The launcher finds no place itself: {refusal:?}");
                match looks_like(&start, &files, &game) {
                    Ok(look) => look,
                    Err(why) => {
                        let _ = writeln!(out, "{why}\nNo draft was written.");
                        return Ok(out);
                    }
                }
            }
        },
        (from, Some(into)) => Look {
            from: part_named(&files, from.unwrap_or_default())?,
            into: into.to_owned(),
            why: "As you say.".to_owned(),
        },
        (Some(_), None) => return Err("--from needs --into".to_owned()),
    };
    let mark = match &look.from {
        PartFrom::Folder(folder) => files.marked().of_folder(folder),
        PartFrom::File(file) => files
            .marked()
            .of_file(file)
            .ok_or("a document is no part to put in")?,
    };
    let _ = writeln!(out, "{}", look.why);
    let mut place = PublishedPlace {
        addon: addon.to_owned(),
        base: base.clone(),
        revision: 1,
        days: vec![day.clone()],
        put: vec![part(mark, &look.into)],
    };
    place.validate().map_err(|problem| problem.to_string())?;
    let (placed, listing) = listing(&start, &files, &game.entries, &place);
    out += &listing;
    let placed = match placed {
        Ok(placed) => placed,
        Err(reason) => {
            let _ = writeln!(
                out,
                "The launcher would not use it: {reason}. No draft was written."
            );
            return Ok(out);
        }
    };
    if placed.replaces() == 0 {
        out.push_str("It replaces no file of the game, so its names alone say that it fits.\n");
    }
    if let Some(library) = new_library(&placed) {
        let _ = writeln!(
            out,
            "The launcher would refuse it: {library} is a library, which an add-on never brings or changes. No draft was written."
        );
        return Ok(out);
    }
    for (other, archives) in releases(&work(lists, &base)?) {
        if other == day {
            continue;
        }
        let fits = match listed(lists, &base, &archives)? {
            None => "has no file list".to_owned(),
            Some(older) => {
                let older_start = if older.sizes.contains_key(&start) {
                    Ok(start.clone())
                } else {
                    older.start()
                };
                match older_start {
                    Ok(older_start) => {
                        match listing_place(&older_start, &files, &older.entries, &place) {
                            Ok(there)
                                if places_from(&there, &older_start)
                                    == places_from(&placed, &start) =>
                            {
                                "takes it the same way by its list".to_owned()
                            }
                            Ok(_) => "takes it another way".to_owned(),
                            Err(reason) => format!("does not take it: {reason}"),
                        }
                    }
                    Err(error) => format!("cannot be told: {error}"),
                }
            }
        };
        let _ = writeln!(out, "The base's release of {other} {fits}.");
    }

    let path = folder.join("works").join(format!("{addon}.json"));
    if path.exists() {
        let before = read_addon_place(&path)?;
        place.revision = before.revision + 1;
        if before.put == place.put {
            place.days.extend(before.days.iter().cloned());
            place.days.sort();
            place.days.dedup();
        }
        if (&before.put, &before.days) == (&place.put, &place.days) {
            let _ = writeln!(out, "{} says the same already.", path.display());
            return Ok(out);
        }
    }
    if let Some(works) = path.parent() {
        fs::create_dir_all(works).map_err(|error| error.to_string())?;
    }
    let draft = serde_json::to_string_pretty(&place).map_err(|error| error.to_string())?;
    fs::write(&path, format!("{draft}\n")).map_err(|error| error.to_string())?;
    let _ = writeln!(
        out,
        "A draft, revision {}, is in {}. It is a guess from file lists: read the add-on's readme, then run check.",
        place.revision,
        path.display()
    );
    Ok(out)
}

fn part(mark: PartMark, into: &str) -> PutPart {
    PutPart {
        files: mark.files,
        count: mark.count,
        bytes: mark.bytes,
        into: into.to_owned(),
    }
}

fn part_named(files: &Files, from: &str) -> Result<PartFrom, String> {
    if from.is_empty()
        || files
            .entries
            .iter()
            .any(|entry| entry.kind == InstalledEntryKind::Folder && entry.path.as_str() == from)
    {
        return Ok(PartFrom::Folder(from.to_owned()));
    }
    let file = parsed(from)?;
    match files.sizes.contains_key(&file) {
        true => Ok(PartFrom::File(file)),
        false => Err(format!("the add-on has no {from}")),
    }
}

/// What the lists tell of an add-on the rule does not place.
fn looks_like(start: &RelativePath, files: &Files, game: &Files) -> Result<Look, String> {
    let marked = files.marked();
    let content = marked.paths().collect::<Vec<_>>();
    if files.sizes.keys().any(is_program) {
        return Err("It holds a program, so it stays a guide.".to_owned());
    }
    if !content.is_empty() && content.iter().all(|path| is_save(path)) {
        return Err("It holds only saves, so it stays a guide.".to_owned());
    }
    let mut folders = marked
        .folders()
        .into_iter()
        .map(|folder| (marked.of_folder(folder).count, folder))
        .collect::<Vec<_>>();
    folders.sort_by_key(|(count, folder)| (std::cmp::Reverse(*count), folder.len()));

    let placed = folders
        .iter()
        .filter(|(_, folder)| !folder.is_empty())
        .filter_map(|(count, folder)| {
            let place =
                place_addon(start, &files.below(folder).entries, &game.entries, &[]).ok()?;
            Some((*count, *folder, content_folder(folder, &place, start)?))
        })
        .collect::<Vec<_>>();
    if let Some((count, folder, (from, into))) = placed.first() {
        let mut why = format!(
            "One folder is the game's content: {folder:?} with {count} of the {} files.",
            content.len()
        );
        let others = placed
            .iter()
            .map(|(_, other, _)| *other)
            .filter(|other| !nested(other, folder))
            .collect::<Vec<_>>();
        if !others.is_empty() {
            let _ = write!(why, " So could be: {}.", others.join(", "));
        }
        return Ok(Look {
            from: PartFrom::Folder(from.clone()),
            into: into.clone(),
            why,
        });
    }

    let home = parent(start);
    let kinds = kinds_by_folder(&game.sizes);
    for shape in [numbered as fn(&str) -> String, ending] {
        for (_, folder) in &folders {
            let own = content
                .iter()
                .filter(|path| parent(path) == *folder && !is_picture(path) && !is_save(path))
                .map(|path| shape(path.as_str()))
                .collect::<BTreeSet<_>>();
            if own.is_empty() || own.contains("") {
                continue;
            }
            let homes = kinds
                .iter()
                .filter(|(place, names)| {
                    let kinds = names.iter().map(|name| shape(name)).collect::<HashSet<_>>();
                    (home.is_empty() || **place == home || nested(place, home))
                        && own.iter().all(|kind| kinds.contains(kind))
                })
                .collect::<Vec<_>>();
            if let [(place, names)] = homes.as_slice() {
                return Ok(Look {
                    from: PartFrom::Folder((*folder).to_owned()),
                    into: into_text(place, home),
                    why: format!(
                        "Its files go beside their own kind: the game has {} only in {place:?}, such as {}.",
                        own.into_iter().collect::<Vec<_>>().join(", "),
                        names
                            .iter()
                            .take(3)
                            .map(|name| name.rsplit('/').next().unwrap_or(name))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                });
            }
        }
    }

    let readmes = files
        .sizes
        .keys()
        .filter(|path| readme_rank(path.as_str()).is_some())
        .map(RelativePath::as_str)
        .collect::<Vec<_>>();
    Err(match readmes.is_empty() {
        true => "The lists do not tell where it goes, and it has no readme.".to_owned(),
        false => format!(
            "The lists do not tell where it goes. Read {} and say it with --from and --into.",
            readmes.join(", ")
        ),
    })
}

/// The part and its folder, when the rule placed what is in `folder`.
fn content_folder(
    folder: &str,
    place: &AddonPlacement,
    start: &RelativePath,
) -> Option<(String, String)> {
    let home = parent(start);
    let from = place.copy_from.as_ref().map_or("", RelativePath::as_str);
    let into = place.copy_into.as_ref().map_or("", RelativePath::as_str);
    if !home.is_empty() && into != home && !nested(into, home) {
        return None;
    }
    // Copied by its name: the part is what is in it.
    let named = if from.is_empty() {
        Some(folder)
    } else {
        folder.strip_prefix(from)?.strip_prefix('/')
    };
    let joined = match (named, into) {
        (Some(named), "") => named.to_owned(),
        (Some(named), into) => format!("{into}/{named}"),
        (None, into) => into.to_owned(),
    };
    let part = if named.is_some() { folder } else { from };
    Some((part.to_owned(), into_text(&joined, home)))
}

/// A folder of the game as an entry writes it.
fn into_text(place: &str, home: &str) -> String {
    let below = place
        .strip_prefix(home)
        .unwrap_or(place)
        .trim_start_matches('/');
    let (first, rest) = below.split_once('/').unwrap_or((below, ""));
    match (first.to_lowercase().ends_with("_data"), rest) {
        (true, "") => DATA_FOLDER.to_owned(),
        (true, rest) => format!("{DATA_FOLDER}/{rest}"),
        (false, _) => below.to_owned(),
    }
}

fn nested(folder: &str, in_folder: &str) -> bool {
    folder == in_folder
        || in_folder.is_empty()
        || folder
            .strip_prefix(in_folder)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn parent(path: &RelativePath) -> &str {
    path.as_str()
        .rsplit_once('/')
        .map_or("", |(folder, _)| folder)
}

fn is_picture(path: &RelativePath) -> bool {
    PICTURES.contains(&ending(path.as_str()).as_str())
}

fn kinds_by_folder(files: &BTreeMap<RelativePath, u64>) -> BTreeMap<&str, Vec<&str>> {
    let mut kinds = BTreeMap::<&str, Vec<&str>>::new();
    for path in files.keys().filter(|path| !is_document(path)) {
        kinds.entry(parent(path)).or_default().push(path.as_str());
    }
    kinds
}

/// The name with `#` for each number: files of a numbered row are alike.
fn numbered(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    let mut shape = String::new();
    for character in name.chars() {
        match character.is_ascii_digit() {
            true if shape.ends_with('#') => {}
            true => shape.push('#'),
            false => shape.push(character),
        }
    }
    shape
}

fn ending(path: &str) -> String {
    let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
    name.rsplit_once('.')
        .map_or_else(String::new, |(_, ending)| ending.to_owned())
}

fn listing_place(
    start: &RelativePath,
    addon: &Files,
    game: &[InstalledEntry],
    place: &PublishedPlace,
) -> Result<AddonPlacement, PlaceIgnored> {
    let parts = addon.marked().parts(place)?;
    place_parts(start, &addon.entries, &parts, game, &[]).map_err(PlaceIgnored::Refused)
}

/// Where each file goes, from the start program's folder.
fn places_from<'a>(
    place: &'a AddonPlacement,
    start: &RelativePath,
) -> BTreeSet<(&'a str, &'a str, bool)> {
    let home = parent(start);
    place
        .files
        .iter()
        .map(|file| {
            let to = file.to.as_str();
            let below = to.strip_prefix(home).unwrap_or(to).trim_start_matches('/');
            (file.from.as_str(), below, file.replaces)
        })
        .collect()
}

fn new_library(place: &AddonPlacement) -> Option<&RelativePath> {
    place
        .files
        .iter()
        .map(|file| &file.to)
        .find(|path| is_library(path))
}

/// Every file of the parts with where it goes, and what stays out.
fn listing(
    start: &RelativePath,
    addon: &Files,
    game: &[InstalledEntry],
    place: &PublishedPlace,
) -> (Result<AddonPlacement, PlaceIgnored>, String) {
    let placed = listing_place(start, addon, game, place);
    let parts = addon.marked().parts(place).unwrap_or_default();
    let targets = placed
        .iter()
        .flat_map(|place| &place.files)
        .map(|file| (&file.from, file))
        .collect::<HashMap<_, _>>();
    let mut out = String::new();
    let mut outside = Vec::new();
    for (path, size) in &addon.sizes {
        let wanted = parts.iter().any(|part| holds(part, path));
        let target = targets.get(path);
        let mut marks = Vec::new();
        if is_save(path) || target.is_some_and(|file| is_save(&file.to)) {
            marks.push("SAVE");
        }
        if is_program(path) {
            marks.push("PROGRAM");
        }
        if is_library(path) {
            marks.push("LIBRARY");
        }
        let marks = match marks.is_empty() {
            true => String::new(),
            false => format!("  <- {}", marks.join(", ")),
        };
        match target {
            Some(file) => {
                let what = if file.replaces { "replaces" } else { "adds" };
                let _ = writeln!(out, "  {what:8} {} ({size} bytes){marks}", file.to);
            }
            None if wanted && placed.is_err() => {
                let _ = writeln!(out, "  wanted   {path} ({size} bytes){marks}");
            }
            None => outside.push(format!("  stays    {path} ({size} bytes){marks}\n")),
        }
    }
    out.extend(outside);
    if let Ok(place) = &placed {
        let replaces = place.replaces();
        let _ = writeln!(
            out,
            "{} files go in: {} added, {replaces} replaced.",
            place.files.len(),
            place.files.len() - replaces
        );
    }
    (placed, out)
}

fn holds(part: &FoundPart, path: &RelativePath) -> bool {
    match &part.from {
        PartFrom::Folder(folder) => is_below(path, folder),
        PartFrom::File(file) => file == path,
    }
}

struct Only(PublishedPlace);

impl PublishedPlaces for Only {
    fn place(&self, _: &str) -> Option<PublishedPlace> {
        Some(self.0.clone())
    }
}

/// Puts the add-on into a copy of the game with the launcher's own service,
/// compares, takes it out and compares again; notes the passed check beside
/// the entry. False when it did not pass.
pub fn check(
    entry: &Path,
    addon: &Path,
    game: &Path,
    start: Option<&str>,
    day: Option<&str>,
) -> Result<(bool, String), String> {
    let place = read_addon_place(entry)?;
    if place.put.is_empty() {
        return Err("the entry puts nothing in, so there is nothing to check".to_owned());
    }
    let day = match (day, place.days.as_slice()) {
        (Some(day), days) if days.iter().any(|listed| listed == day) => day,
        (Some(day), _) => return Err(format!("the entry does not list {day}")),
        (None, [only]) => only,
        (None, days) => {
            return Err(format!(
                "say which version the game is with --day: {}",
                days.join(", ")
            ));
        }
    };
    let work = tempfile::Builder::new()
        .prefix("addon-places-")
        .tempdir()
        .map_err(|error| error.to_string())?;
    // The launcher keeps what it moves aside beside the game.
    let library = work.path().join("library");
    let (addon_copy, game_copy) = (work.path().join("addon"), library.join("game"));
    copy(addon, &addon_copy)?;
    copy(game, &game_copy)?;
    fs::write(
        game_copy.join(".dla-installation.json"),
        format!(
            r#"{{"operationId":"check","installationId":"{}","installedFileCount":0,"installedBytes":0}}"#,
            id(&place.base).0
        ),
    )
    .map_err(|error| error.to_string())?;

    let (addon_files, game_files) = (Files::read(&addon_copy)?, Files::read(&game_copy)?);
    let start = match start {
        Some(start) => parsed(start)?,
        None => game_files.start()?,
    };
    let (placed, mut out) = listing(&start, &addon_files, &game_files.entries, &place);
    let placed = match placed {
        Ok(placed) => placed,
        Err(reason) => {
            let _ = writeln!(out, "FAILED: the launcher does not use the entry: {reason}");
            return Ok((false, out));
        }
    };
    if place_addon(&start, &addon_files.entries, &game_files.entries, &[]).is_ok() {
        out.push_str("The launcher finds a place itself; the entry goes before it.\n");
    }

    let store = Arc::new(
        SqliteLibraryStore::open(&work.path().join("library.sqlite"))
            .map_err(|error| error.to_string())?,
    );
    library::add(
        &store,
        &place.base,
        text(&game_copy)?,
        Some(start.as_str()),
        Some(day),
    )?;
    library::add(&store, &place.addon, text(&addon_copy)?, None, None)?;
    let service = service(&store, &place);
    let before = snapshot(&library)?;
    let view = service
        .read(&id(&place.addon))
        .map_err(|error| error.to_string())?;
    if view.state != AddonGameState::Ready {
        let _ = writeln!(
            out,
            "FAILED: the launcher does not offer to install it: {:?}",
            view.state
        );
        return Ok((false, out));
    }
    let end = service.install(&id(&place.addon), false, OPERATION, NOW, &|_, _, _| {});
    if let Err(error) = end.result {
        let _ = writeln!(out, "FAILED to install: {error}");
        return Ok((false, out));
    }
    let faults = not_as_told(&placed, &before, &library, &game_copy, &addon_copy)?;
    if !faults.is_empty() {
        let _ = writeln!(out, "FAILED after installing: {}", faults.join(", "));
        return Ok((false, out));
    }
    let end = service.remove(OPERATION, NOW, &|_, _, _| {});
    if let Err(error) = end.result {
        let _ = writeln!(out, "FAILED to remove: {error}");
        return Ok((false, out));
    }
    let left = differences(&before, &snapshot(&library)?);
    if left > 0 {
        let _ = writeln!(out, "FAILED after removing: {left} entries differ");
        return Ok((false, out));
    }
    note_passed_check(entry, &place, day)?;
    let _ = writeln!(
        out,
        "Passed for the version of {day}: {} files went in as told and out again, and the game is as it was byte for byte.\nBefore the entry is published, a person starts the game once with the add-on in.",
        placed.files.len()
    );
    Ok((true, out))
}

fn service(store: &Arc<SqliteLibraryStore>, place: &PublishedPlace) -> AddonLayerService {
    let catalog = Arc::new(library::Catalog {
        addon: place.addon.clone(),
        base: place.base.clone(),
    });
    let addons = AddonService::new(
        catalog.clone(),
        catalog.clone(),
        store.clone(),
        store.clone(),
    )
    .with_place_tools(AddonPlaceTools {
        folders: Arc::new(DesktopAddonFolders::new()),
        launcher_changes: store.clone(),
        packed_games: Arc::new(DesktopGameFolder::new()),
    })
    .with_published_places(Arc::new(Only(place.clone())));
    AddonLayerService::new(AddonLayerParts {
        addons: Arc::new(addons),
        installations: store.clone(),
        preparations: store.clone(),
        store: store.clone(),
        fixes: store.clone(),
        files: Arc::new(DesktopAddonFiles::new()),
        marks: Arc::new(NoMarks),
        catalog,
    })
}

/// Where the installed game is not the one before with exactly the files of
/// `placed` in it.
fn not_as_told(
    placed: &AddonPlacement,
    before: &BTreeMap<String, String>,
    library: &Path,
    game: &Path,
    addon: &Path,
) -> Result<Vec<String>, String> {
    let mut faults = Vec::new();
    let mut touched = HashSet::new();
    for file in &placed.files {
        let to = game.join(file.to.as_str());
        let read =
            |path: &PathBuf| fs::read(path).map_err(|error| format!("{}: {error}", path.display()));
        if read(&to)? != read(&addon.join(file.from.as_str()))? {
            faults.push(format!("{} has another content", file.to));
        }
        touched.extend(
            to.ancestors()
                .take_while(|path| *path != game)
                .map(Path::to_path_buf),
        );
    }
    let after = snapshot(library)?;
    let changed = after
        .iter()
        .filter(|(path, value)| before.get(*path) != Some(value))
        .map(|(path, _)| path)
        .chain(before.keys().filter(|path| !after.contains_key(*path)));
    for path in changed {
        // What it replaced lies aside until it goes out again.
        let aside = Path::new(path)
            .strip_prefix(library)
            .is_ok_and(|path| path.to_string_lossy().starts_with(".dla-"));
        if !aside && !touched.contains(Path::new(path)) {
            faults.push(format!("{path} changed too"));
        }
    }
    Ok(faults)
}

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry.map_err(|error| error.to_string())?;
        let below = entry
            .path()
            .strip_prefix(from)
            .map_err(|error| error.to_string())?;
        let target = to.join(below);
        let kind = entry.file_type();
        let done = if kind.is_dir() {
            fs::create_dir_all(&target)
        } else if kind.is_file() {
            fs::copy(entry.path(), &target).map(drop)
        } else {
            return Err(format!("{} is a link", entry.path().display()));
        };
        done.map_err(|error| format!("{}: {error}", target.display()))?;
    }
    Ok(())
}

/// Writes `<folder>/places.json` from the checked entries.
pub fn pack(folder: &Path) -> Result<String, String> {
    let published = pack_addon_places(folder)?;
    let file = folder.join("places.json");
    fs::write(&file, &published).map_err(|error| format!("{}: {error}", file.display()))?;
    Ok(format!(
        "{}: {} places\n",
        file.display(),
        published.matches("{\"addon\":").count()
    ))
}

/// The entries whose add-on or base has a release they do not name. False
/// when there is one.
pub fn stale(lists: &dyn Lists, folder: &Path) -> Result<(bool, String), String> {
    let works = folder.join("works");
    let mut paths = Vec::new();
    if works.exists() {
        for entry in fs::read_dir(&works).map_err(|error| error.to_string())? {
            let path = entry.map_err(|error| error.to_string())?.path();
            let name = path.file_name().and_then(|name| name.to_str());
            if name.is_some_and(|name| name.ends_with(".json") && name.matches('.').count() == 1) {
                paths.push(path);
            }
        }
    }
    paths.sort();
    let mut out = String::new();
    for path in &paths {
        let place = read_addon_place(path)?;
        if place.put.is_empty() && place.days.is_empty() {
            continue;
        }
        for day in releases(&work(lists, &place.base)?).into_keys() {
            if !place.days.contains(&day) {
                let _ = writeln!(
                    out,
                    "{}: its base {} has a release of {day} the entry does not list",
                    place.addon, place.base
                );
            }
        }
        if place.put.is_empty() {
            continue;
        }
        let known = releases(&work(lists, &place.addon)?)
            .into_iter()
            .map(|(day, archives)| {
                let files = listed(lists, &place.addon, &archives)?;
                Ok((
                    day,
                    files.is_some_and(|files| files.marked().parts(&place).is_ok()),
                ))
            })
            .collect::<Result<Vec<_>, String>>()?;
        // Releases before the one it is for are no news.
        let named = known.iter().rposition(|(_, fits)| *fits);
        for (day, _) in &known[named.map_or(0, |at| at + 1)..] {
            let _ = writeln!(
                out,
                "{}: the add-on's release of {day} has no such part",
                place.addon
            );
        }
    }
    let sound = out.is_empty();
    let _ = writeln!(
        out,
        "{} entries looked at{}",
        paths.len(),
        if sound { ", none is stale." } else { "." }
    );
    Ok((sound, out))
}

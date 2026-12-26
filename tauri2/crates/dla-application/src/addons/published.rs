//! Finds in an installed add-on the parts its published place names
//! (ADR 0121), by the names and sizes of their files.

use std::collections::{BTreeMap, BTreeSet};

use dla_domain::{
    addon_place::{AddonRefusal, FoundPart, PartFrom, is_document},
    installation::RelativePath,
    published_place::PublishedPlace,
};
use sha2::{Digest, Sha256};

/// The published places of add-ons.
pub trait PublishedPlaces: Send + Sync {
    fn place(&self, addon: &str) -> Option<PublishedPlace>;

    /// Told of each place that was not used, and why.
    fn ignored(&self, _place: &PublishedPlace, _reason: &PlaceIgnored) {}
}

/// Why a published place is not used here. The launcher then looks for the
/// place itself, as if none were published.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PlaceIgnored {
    /// The catalog names another base.
    OtherBase,
    /// The game's version is unknown, or not one it was looked at in.
    OtherDay,
    /// Nothing in the add-on is the part it names.
    NoSuchPart,
    /// More than one part of the add-on is.
    SeveralParts,
    /// It names a place the launcher puts nothing into.
    Refused(AddonRefusal),
}

impl std::fmt::Display for PlaceIgnored {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(match self {
            Self::OtherBase => "other_base",
            Self::OtherDay => "other_day",
            Self::NoSuchPart => "no_such_part",
            Self::SeveralParts => "several_parts",
            Self::Refused(refusal) => match refusal {
                AddonRefusal::NothingToCopy => "nothing_to_copy",
                AddonRefusal::OwnProgram => "own_program",
                AddonRefusal::SaveFile => "save_file",
                AddonRefusal::Unclear => "unclear_target",
                AddonRefusal::LaunchersFile => "launchers_file",
                AddonRefusal::StartMissing => "start_missing",
            },
        })
    }
}

/// What a part of an add-on is known by.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PartMark {
    /// SHA-256 of one line a file, sorted: its path below the part in lower
    /// case, a zero byte, its size and a line end.
    pub files: String,
    pub count: u64,
    pub bytes: u64,
}

/// The files of an add-on that say what it is: all but documents and what
/// the launcher keeps there, each with its size.
pub struct MarkedFiles<'a>(Vec<(&'a RelativePath, u64)>);

impl<'a> MarkedFiles<'a> {
    pub fn new(files: impl IntoIterator<Item = (&'a RelativePath, u64)>) -> Self {
        Self(files.into_iter().filter(|(path, _)| counts(path)).collect())
    }

    /// The add-on's top (`""`) and every folder with a file below it.
    pub fn folders(&self) -> BTreeSet<&'a str> {
        self.0
            .iter()
            .flat_map(|(path, _)| {
                let path = path.as_str();
                std::iter::once("").chain(path.match_indices('/').map(|(end, _)| &path[..end]))
            })
            .collect()
    }

    pub fn paths(&self) -> impl Iterator<Item = &'a RelativePath> {
        self.0.iter().map(|(path, _)| *path)
    }

    pub fn of_folder(&self, folder: &str) -> PartMark {
        mark(self.0.iter().filter_map(|(path, size)| {
            let path = path.as_str();
            let below = match folder {
                "" => path,
                folder => path.strip_prefix(folder)?.strip_prefix('/')?,
            };
            Some((below, *size))
        }))
    }

    pub fn of_file(&self, file: &RelativePath) -> Option<PartMark> {
        let (path, size) = self.0.iter().find(|(path, _)| *path == file)?;
        Some(mark([(name(path), *size)]))
    }

    /// The parts `place` names, each of which must be one folder, or one
    /// file when no folder has its mark.
    pub fn parts(&self, place: &PublishedPlace) -> Result<Vec<FoundPart>, PlaceIgnored> {
        let mut totals = BTreeMap::<&str, (u64, u64)>::new();
        for (path, size) in &self.0 {
            let path = path.as_str();
            for folder in
                std::iter::once("").chain(path.match_indices('/').map(|(end, _)| &path[..end]))
            {
                let (count, bytes) = totals.entry(folder).or_default();
                *count += 1;
                *bytes += size;
            }
        }
        place
            .put
            .iter()
            .map(|part| {
                let wanted = PartMark {
                    files: part.files.clone(),
                    count: part.count,
                    bytes: part.bytes,
                };
                let folders = totals
                    .iter()
                    .filter(|(folder, total)| {
                        **total == (wanted.count, wanted.bytes) && self.of_folder(folder) == wanted
                    })
                    .map(|(folder, _)| PartFrom::Folder((*folder).to_owned()))
                    .collect::<Vec<_>>();
                let found = if folders.is_empty() && wanted.count == 1 {
                    self.0
                        .iter()
                        .filter(|(path, size)| {
                            *size == wanted.bytes && mark([(name(path), *size)]) == wanted
                        })
                        .map(|(path, _)| PartFrom::File((*path).clone()))
                        .collect()
                } else {
                    folders
                };
                match <[PartFrom; 1]>::try_from(found) {
                    Ok([from]) => Ok(FoundPart {
                        from,
                        into: part.into.clone(),
                    }),
                    Err(none) if none.is_empty() => Err(PlaceIgnored::NoSuchPart),
                    Err(_) => Err(PlaceIgnored::SeveralParts),
                }
            })
            .collect()
    }
}

/// Whether a file counts for a mark.
pub(super) fn counts(path: &RelativePath) -> bool {
    !path.as_str().starts_with(".dla-") && !is_document(path)
}

fn name(path: &RelativePath) -> &str {
    path.as_str().rsplit('/').next().unwrap_or_default()
}

fn mark<'a>(files: impl IntoIterator<Item = (&'a str, u64)>) -> PartMark {
    let mut lines = Vec::new();
    let mut bytes = 0;
    for (path, size) in files {
        bytes += size;
        lines.push(format!("{}\0{size}\n", path.to_lowercase()));
    }
    lines.sort_unstable();
    let mut hash = Sha256::new();
    for line in &lines {
        hash.update(line);
    }
    PartMark {
        files: hex::encode(hash.finalize()),
        count: lines.len() as u64,
        bytes,
    }
}

#[cfg(test)]
mod tests {
    use dla_domain::published_place::PutPart;

    use super::*;

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).unwrap()
    }

    fn files(list: &[(&str, u64)]) -> Vec<(RelativePath, u64)> {
        list.iter()
            .map(|(name, size)| (path(name), *size))
            .collect()
    }

    fn marked(files: &[(RelativePath, u64)]) -> MarkedFiles<'_> {
        MarkedFiles::new(files.iter().map(|(path, size)| (path, *size)))
    }

    fn place(marks: &[PartMark]) -> PublishedPlace {
        PublishedPlace {
            addon: "RJ10000002".to_owned(),
            base: "RJ10000001".to_owned(),
            revision: 1,
            days: vec!["2030-01-10".to_owned()],
            put: marks
                .iter()
                .map(|mark| PutPart {
                    files: mark.files.clone(),
                    count: mark.count,
                    bytes: mark.bytes,
                    into: String::new(),
                })
                .collect(),
        }
    }

    fn found(list: &[(&str, u64)], mark: &PartMark) -> Result<PartFrom, PlaceIgnored> {
        marked(&files(list))
            .parts(&place(std::slice::from_ref(mark)))
            .map(|mut parts| parts.remove(0).from)
    }

    #[test]
    fn the_mark_is_the_same_whatever_the_order_the_case_and_the_documents() {
        let one = files(&[("Pack/絵/新しい絵.png", 10), ("Pack/Data/Map.json", 5)]);
        let other = files(&[
            ("Pack/data/map.JSON", 5),
            ("Pack/readme.txt", 99),
            ("Pack/Data/使い方.pdf", 99),
            ("Pack/thumbs.db", 99),
            (".dla-installation.json", 99),
            ("Pack/絵/新しい絵.PNG", 10),
        ]);
        let mark = marked(&one).of_folder("Pack");
        assert_eq!(mark, marked(&other).of_folder("Pack"));
        assert_eq!((mark.count, mark.bytes), (2, 15));
        // As a writer's list gives it: this value never changes.
        assert_eq!(
            mark.files,
            hex::encode(Sha256::digest(
                "data/map.json\u{0}5\n絵/新しい絵.png\u{0}10\n"
            ))
        );
        for changed in [
            files(&[("Pack/絵/新しい絵.png", 11), ("Pack/Data/Map.json", 5)]),
            files(&[("Pack/絵/新しい.png", 10), ("Pack/Data/Map.json", 5)]),
            files(&[("Pack/絵/新しい絵.png", 10)]),
        ] {
            assert_ne!(mark, marked(&changed).of_folder("Pack"));
        }
    }

    #[test]
    fn a_part_is_the_one_folder_or_file_with_the_mark() {
        let list = [("guide.png", 3), ("Content/a.dat", 1), ("Content/b.dat", 2)];
        let mark = marked(&files(&list)).of_folder("Content");
        assert_eq!(
            found(&list, &mark),
            Ok(PartFrom::Folder("Content".to_owned()))
        );
        assert_eq!(
            found(
                &[
                    ("Wrapper/Other name/a.dat", 1),
                    ("Wrapper/Other name/b.dat", 2),
                    ("x.png", 1)
                ],
                &mark
            ),
            Ok(PartFrom::Folder("Wrapper/Other name".to_owned()))
        );
        assert_eq!(
            found(&[("Content/a.dat", 1)], &mark),
            Err(PlaceIgnored::NoSuchPart)
        );
        assert_eq!(
            found(
                &[
                    ("One/a.dat", 1),
                    ("One/b.dat", 2),
                    ("Two/A.dat", 1),
                    ("Two/B.dat", 2)
                ],
                &mark
            ),
            Err(PlaceIgnored::SeveralParts)
        );

        let list = [("extra.pak", 7), ("guide.png", 3)];
        let mark = marked(&files(&list)).of_file(&path("extra.pak")).unwrap();
        assert_eq!(found(&list, &mark), Ok(PartFrom::File(path("extra.pak"))));
        // A folder with just that file is that part too.
        assert_eq!(
            found(&[("In/extra.pak", 7), ("guide.png", 3)], &mark),
            Ok(PartFrom::Folder("In".to_owned()))
        );
        assert_eq!(
            found(
                &[("extra.pak", 7), ("In/b.pak", 1), ("In/extra.pak", 7)],
                &mark
            ),
            Err(PlaceIgnored::SeveralParts)
        );
    }

    #[test]
    fn every_part_must_be_there() {
        let list = files(&[("One/a.dat", 1), ("Two/b.dat", 2)]);
        let marked = marked(&list);
        let (one, two) = (marked.of_folder("One"), marked.of_folder("Two"));
        assert_eq!(marked.parts(&place(&[one.clone(), two])).unwrap().len(), 2);
        let other = PartMark {
            files: "0a".repeat(32),
            ..one.clone()
        };
        assert_eq!(
            marked.parts(&place(&[one, other])),
            Err(PlaceIgnored::NoSuchPart)
        );
    }
}

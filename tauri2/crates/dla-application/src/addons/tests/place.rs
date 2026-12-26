use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};

use dla_domain::{
    fix::{InstalledEntry, InstalledEntryKind},
    installation::{ContentItem, InferenceConfidence, MediaType},
    translation::{GameFileChange, GameFileChangeKind},
};

use super::*;
use crate::{
    addons::{
        AddonFolder, AddonFolders, AddonPlace, AddonPlaceReason, AddonPlaceTools, PackedGames,
    },
    maintenance::{LauncherFileChanges, LibraryMaintenanceError},
    start_program::tests::player,
};

const ADDON: &str = "entry-dlc";
const GAME: &str = "entry-base";

/// Folders by their root, each file with its content.
#[derive(Default)]
struct Disk {
    roots: HashMap<String, BTreeMap<String, String>>,
    case_counts: bool,
    compared: Mutex<Vec<String>>,
    changes: Vec<GameFileChange>,
    packed: Option<&'static str>,
    /// How often sizes were read.
    sized: AtomicUsize,
}

impl Disk {
    fn of(addon: &[(&str, &str)], game: &[(&str, &str)]) -> Self {
        Self::at("/library/dlc", addon, "/library/base", game)
    }

    fn at(
        addon: &str,
        addon_files: &[(&str, &str)],
        game: &str,
        game_files: &[(&str, &str)],
    ) -> Self {
        let files = |files: &[(&str, &str)]| {
            files
                .iter()
                .map(|(path, content)| ((*path).to_owned(), (*content).to_owned()))
                .collect()
        };
        Self {
            roots: HashMap::from([
                (addon.to_owned(), files(addon_files)),
                (game.to_owned(), files(game_files)),
            ]),
            case_counts: true,
            ..Self::default()
        }
    }
}

impl AddonFolders for Disk {
    fn entries(&self, root: &str) -> Result<Vec<InstalledEntry>, String> {
        let files = self
            .roots
            .get(root)
            .ok_or_else(|| format!("{root} was not expected"))?;
        let mut entries = BTreeMap::new();
        for path in files.keys() {
            for (end, _) in path.match_indices('/') {
                entries.insert(path[..end].to_owned(), InstalledEntryKind::Folder);
            }
            entries.insert(path.clone(), InstalledEntryKind::File);
        }
        Ok(entries
            .into_iter()
            .map(|(path, kind)| InstalledEntry {
                path: RelativePath::parse(path).unwrap(),
                kind,
            })
            .collect())
    }

    fn same_files(
        &self,
        from_root: &str,
        to_root: &str,
        pairs: &[(&RelativePath, &RelativePath)],
    ) -> Result<bool, String> {
        self.compared
            .lock()
            .unwrap()
            .extend(pairs.iter().map(|(_, to)| to.as_str().to_owned()));
        Ok(pairs.iter().all(|(from, to)| {
            self.roots[from_root][from.as_str()] == self.roots[to_root][to.as_str()]
        }))
    }

    fn sizes(&self, root: &str, files: &[&RelativePath]) -> Result<Vec<u64>, String> {
        self.sized.fetch_add(1, Ordering::SeqCst);
        files
            .iter()
            .map(|file| {
                self.roots[root]
                    .get(file.as_str())
                    .map(|content| content.len() as u64)
                    .ok_or_else(|| format!("{file} is gone"))
            })
            .collect()
    }

    fn case_counts(&self) -> bool {
        self.case_counts
    }
}

impl LauncherFileChanges for Disk {
    fn launcher_file_changes(
        &self,
        id: &InstallationId,
    ) -> Result<Vec<GameFileChange>, LibraryMaintenanceError> {
        assert_eq!(id.0, GAME);
        Ok(self.changes.clone())
    }
}

impl PackedGames for Disk {
    fn packed(&self, _: &str, program: &RelativePath) -> bool {
        self.packed == Some(program.as_str())
    }
}

/// The add-on and its base, both unpacked, the base started by `start`.
fn library(start: &str) -> Library {
    let mut library =
        Library::default()
            .with(ADDON, "RJ10000002", true)
            .with(GAME, "RJ10000001", true);
    let (_, prepared) = archive(&[start]);
    library.unpacked[0].destination_root = "/library/dlc".to_owned();
    library.unpacked[1].destination_root = "/library/base".to_owned();
    library.unpacked[1].preferred_action = prepared.preferred_action;
    library
}

fn placing(library: Library, disk: &Arc<Disk>) -> AddonService {
    service(family(), Catalog::default(), library).with_place_tools(AddonPlaceTools {
        folders: Arc::clone(disk) as Arc<dyn AddonFolders>,
        launcher_changes: Arc::clone(disk) as Arc<dyn LauncherFileChanges>,
        packed_games: Arc::clone(disk) as Arc<dyn PackedGames>,
    })
}

fn asked(library: Library, disk: Disk) -> AddonPlace {
    placing(library, &Arc::new(disk))
        .place(&InstallationId(ADDON.to_owned()))
        .unwrap()
}

fn not_placed(reason: AddonPlaceReason) -> AddonPlace {
    AddonPlace::NotPlaced { reason }
}

fn already_in(place: &AddonPlace) -> bool {
    matches!(
        place,
        AddonPlace::Placed {
            already_in: true,
            ..
        }
    )
}

#[test]
fn the_screen_is_told_what_to_copy_where_and_what_it_replaces() {
    let disk = Arc::new(Disk::of(
        &[
            ("Pack/readme.txt", "read"),
            ("Pack/www/data/Map001.json", "new"),
            ("Pack/www/data/Map900.json", "new"),
            ("Pack/extra.pak", "new"),
        ],
        &[
            ("Work/Game.exe", "game"),
            ("Work/www/data/Map001.json", "old"),
        ],
    ));
    let service = placing(library("Work/Game.exe"), &disk);
    let id = InstallationId(ADDON.to_owned());
    let place = service.place(&id).unwrap();
    assert_eq!(
        place,
        AddonPlace::Placed {
            items: vec!["www".to_owned(), "extra.pak".to_owned()],
            copy_from: RelativePath::parse("Pack").ok(),
            copy_into: RelativePath::parse("Work").ok(),
            adds: 2,
            replaces: 1,
            inside: None,
            already_in: false,
        }
    );
    let folder = |folder| service.place_folder(&id, folder).unwrap().unwrap();
    assert_eq!(
        folder(AddonFolder::Addon),
        std::path::Path::new("/library/dlc").join("Pack")
    );
    assert_eq!(
        folder(AddonFolder::Game),
        std::path::Path::new("/library/base").join("Work")
    );
}

const ONE: (&str, &str) = ("www/data/b.json", "new");
const PLAYED: [(&str, &str); 2] = [("Game.exe", "game"), ("www/data/a.json", "old")];

#[test]
fn files_copied_in_by_hand_are_known_by_their_content() {
    let mut game = PLAYED.to_vec();
    game.push(ONE);
    let there = asked(library("Game.exe"), Disk::of(&[ONE], &game));
    assert!(already_in(&there));

    game[2].1 = "other";
    let other = asked(library("Game.exe"), Disk::of(&[ONE], &game));
    assert!(matches!(
        other,
        AddonPlace::Placed {
            adds: 0,
            replaces: 1,
            already_in: false,
            ..
        }
    ));
}

#[test]
fn a_file_the_launcher_changed_does_not_say_whether_the_add_on_is_in() {
    let addon = [ONE, ("www/js/plugins.js", "list")];
    let game = [
        PLAYED[0],
        ONE,
        ("www/js/plugins.js", "list and the launcher's"),
    ];
    let changed = |path: &str| GameFileChange {
        path: RelativePath::parse(path).unwrap(),
        kind: GameFileChangeKind::Changed {
            original: Vec::new(),
            written_sha256: String::new(),
            written_bytes: 0,
        },
    };
    let disk = Arc::new(Disk {
        changes: vec![changed("www/js/plugins.js")],
        ..Disk::of(&addon, &game)
    });
    let place = placing(library("Game.exe"), &disk)
        .place(&InstallationId(ADDON.to_owned()))
        .unwrap();
    assert!(already_in(&place));
    assert_eq!(*disk.compared.lock().unwrap(), ["www/data/b.json"]);

    let only_that = asked(
        library("Game.exe"),
        Disk {
            changes: vec![changed("www/js/plugins.js")],
            ..Disk::of(&addon[1..], &game)
        },
    );
    assert!(!already_in(&only_that));
}

#[test]
fn both_must_be_installed_and_related() {
    let disk = || Disk::of(&[ONE], &PLAYED);
    let mut base_waits = library("Game.exe");
    base_waits.unpacked.pop();
    assert_eq!(
        asked(base_waits, disk()),
        not_placed(AddonPlaceReason::BaseNotInstalled)
    );
    let mut addon_waits = library("Game.exe");
    addon_waits.unpacked.remove(0);
    assert_eq!(
        asked(addon_waits, disk()),
        not_placed(AddonPlaceReason::AddonNotInstalled)
    );
    assert_eq!(
        asked(Library::default(), disk()),
        not_placed(AddonPlaceReason::AddonNotInstalled)
    );
    let service = placing(library("Game.exe"), &Arc::new(disk()));
    let base = InstallationId(GAME.to_owned());
    assert_eq!(
        service.place(&base).unwrap(),
        not_placed(AddonPlaceReason::NotAvailable)
    );
    assert_eq!(
        service.place_folder(&base, AddonFolder::Game).unwrap(),
        None
    );
    let unread = super::service(family(), Catalog::default(), library("Game.exe"));
    assert_eq!(
        unread.place(&InstallationId(ADDON.to_owned())).unwrap(),
        not_placed(AddonPlaceReason::NotAvailable)
    );
}

#[test]
fn each_refusal_of_the_rule_is_named() {
    let place = |addon: &[(&str, &str)]| asked(library("Game.exe"), Disk::of(addon, &PLAYED));
    for (file, reason) in [
        ("Extra.exe", AddonPlaceReason::OwnProgram),
        ("readme.txt", AddonPlaceReason::NothingToCopy),
        ("save/file1.rpgsave", AddonPlaceReason::SaveFile),
        ("bonus/art.png", AddonPlaceReason::Unclear),
        ("www/dla-cheats/a.json", AddonPlaceReason::LaunchersFile),
    ] {
        assert_eq!(place(&[(file, "new")]), not_placed(reason), "{file}");
    }
    assert_eq!(
        asked(library("Gone.exe"), Disk::of(&[ONE], &PLAYED)),
        not_placed(AddonPlaceReason::StartUnknown)
    );
}

#[test]
fn a_name_in_another_case_is_a_place_only_where_case_does_not_count() {
    let addon = [("WWW/data/b.json", "new")];
    assert_eq!(
        asked(library("Game.exe"), Disk::of(&addon, &PLAYED)),
        not_placed(AddonPlaceReason::Spelling)
    );
    assert!(matches!(
        asked(
            library("Game.exe"),
            Disk {
                case_counts: false,
                ..Disk::of(&addon, &PLAYED)
            }
        ),
        AddonPlace::Placed { adds: 1, .. }
    ));
}

#[test]
fn a_packed_game_reads_no_files_beside_it() {
    let packed = not_placed(AddonPlaceReason::PackedGame);
    let disk = || Disk::of(&[ONE], &PLAYED);
    assert_eq!(
        asked(
            library("Game.exe"),
            Disk {
                packed: Some("Game.exe"),
                ..disk()
            }
        ),
        packed
    );
    let taken_out = GameFileChange {
        path: RelativePath::parse("www/data/a.json").unwrap(),
        kind: GameFileChangeKind::Unpacked {
            from: RelativePath::parse("Game.exe").unwrap(),
            sha256: String::new(),
            bytes: 3,
            starts: None,
        },
    };
    assert_eq!(
        asked(
            library("Game.exe"),
            Disk {
                changes: vec![taken_out],
                ..disk()
            }
        ),
        packed
    );
}

/// A work added from a folder inside a scanned one.
fn added(installation: &mut Installation, root: &str, files: &[&str]) {
    installation.root_path = root.to_owned();
    installation.detection.package_inspection = None;
    installation.detection.content_items = files
        .iter()
        .map(|path| ContentItem {
            relative_path: RelativePath::parse(*path).unwrap(),
            path_key: path.to_lowercase(),
            media_type: if path.ends_with(".exe") {
                MediaType::Executable
            } else {
                MediaType::Unknown
            },
            size_bytes: Some(1),
            modified_at: None,
            confidence: InferenceConfidence::High,
            reason_codes: Vec::new(),
        })
        .collect();
}

#[test]
fn works_added_from_folders_are_read_in_their_own_folder_only() {
    let mut library = library("Game.exe");
    library.unpacked.clear();
    added(
        &mut library.installations[0],
        "/scanned",
        &["Extra/www/data/b.json", "Extra/readme.txt"],
    );
    added(
        &mut library.installations[1],
        "/scanned",
        &["Played/Game.exe", "Played/www/data/a.json"],
    );
    library.installations[1].overrides.preferred_action = Some(player("Played/Game.exe"));
    let disk = || {
        let join = |folder: &str| {
            std::path::Path::new("/scanned")
                .join(folder)
                .to_string_lossy()
                .into_owned()
        };
        Disk::at(&join("Extra"), &[ONE], &join("Played"), &PLAYED)
    };
    assert!(matches!(
        asked(library_of(&library), disk()),
        AddonPlace::Placed { adds: 1, .. }
    ));

    added(&mut library.installations[0], "/scanned", &["b.json"]);
    assert_eq!(
        asked(library, disk()),
        not_placed(AddonPlaceReason::NoOwnFolder)
    );
}

fn library_of(library: &Library) -> Library {
    Library {
        installations: library.installations.clone(),
        ..Library::default()
    }
}

mod published {
    use dla_domain::{
        addon_place::AddonRefusal,
        package::GameVersion,
        published_place::{PublishedPlace, PutPart},
    };

    use super::*;
    use crate::addons::{MarkedFiles, PartMark, PlaceIgnored, PublishedPlaces};

    const DAY: &str = "2030-01-10";
    /// A guide beside the folder that goes in, which the rule cannot tell
    /// from more of the add-on.
    const EXTRA: [(&str, &str); 3] = [
        ("guide.png", "how"),
        ("Extra/b.json", "new"),
        ("Extra/readme.txt", "read"),
    ];

    #[derive(Default)]
    struct Places {
        place: Mutex<Option<PublishedPlace>>,
        ignored: Mutex<Vec<PlaceIgnored>>,
    }

    impl PublishedPlaces for Places {
        fn place(&self, addon: &str) -> Option<PublishedPlace> {
            self.place
                .lock()
                .unwrap()
                .clone()
                .filter(|place| place.addon == addon)
        }
        fn ignored(&self, _: &PublishedPlace, reason: &PlaceIgnored) {
            self.ignored.lock().unwrap().push(reason.clone());
        }
    }

    fn mark(files: &[(&str, &str)], folder: &str) -> PartMark {
        let files = files
            .iter()
            .map(|(path, content)| (RelativePath::parse(*path).unwrap(), content.len() as u64))
            .collect::<Vec<_>>();
        MarkedFiles::new(files.iter().map(|(path, size)| (path, *size))).of_folder(folder)
    }

    fn put(mark: PartMark, into: &str) -> PutPart {
        PutPart {
            files: mark.files,
            count: mark.count,
            bytes: mark.bytes,
            into: into.to_owned(),
        }
    }

    fn entry(put: Vec<PutPart>) -> PublishedPlace {
        PublishedPlace {
            addon: "RJ10000002".to_owned(),
            base: "RJ10000001".to_owned(),
            revision: 1,
            days: vec![DAY.to_owned()],
            put,
        }
    }

    fn into(into: &str) -> PublishedPlace {
        entry(vec![put(mark(&EXTRA, "Extra"), into)])
    }

    fn dated() -> Library {
        let mut library = library("Game.exe");
        library.unpacked[1].version = Some(GameVersion {
            day: DAY.to_owned(),
            version: None,
        });
        library
    }

    fn told(
        library: Library,
        disk: Disk,
        place: PublishedPlace,
    ) -> (AddonPlace, Vec<PlaceIgnored>) {
        let places = Arc::new(Places {
            place: Mutex::new(Some(place)),
            ..Places::default()
        });
        let place = placing(library, &Arc::new(disk))
            .with_published_places(places.clone())
            .place(&InstallationId(ADDON.to_owned()))
            .unwrap();
        let ignored = places.ignored.lock().unwrap().clone();
        (place, ignored)
    }

    #[test]
    fn a_published_place_is_used_where_the_rule_finds_none() {
        let disk = || Disk::of(&EXTRA, &PLAYED);
        assert_eq!(
            asked(dated(), disk()),
            not_placed(AddonPlaceReason::Unclear)
        );
        let (place, ignored) = told(dated(), disk(), into("www/data"));
        assert_eq!(
            place,
            AddonPlace::Placed {
                items: vec!["b.json".to_owned()],
                copy_from: RelativePath::parse("Extra").ok(),
                copy_into: RelativePath::parse("www/data").ok(),
                inside: RelativePath::parse("www/data").ok(),
                adds: 1,
                replaces: 0,
                already_in: false,
            }
        );
        assert!(ignored.is_empty());
    }

    #[test]
    fn the_folder_to_open_is_there_also_when_a_new_one_is_named() {
        let places = Arc::new(Places {
            place: Mutex::new(Some(into("www/new"))),
            ..Places::default()
        });
        let service =
            placing(dated(), &Arc::new(Disk::of(&EXTRA, &PLAYED))).with_published_places(places);
        assert_eq!(
            service
                .place_folder(&InstallationId(ADDON.to_owned()), AddonFolder::Game)
                .unwrap()
                .unwrap(),
            std::path::Path::new("/library/base").join("www")
        );
    }

    #[test]
    fn a_published_place_that_does_not_fit_is_as_none() {
        let days = |days: &[&str]| PublishedPlace {
            days: days.iter().map(|day| (*day).to_owned()).collect(),
            ..into("www/data")
        };
        let other_base = PublishedPlace {
            base: "RJ10000009".to_owned(),
            ..into("www/data")
        };
        let other_part = {
            let mut place = into("www/data");
            place.put[0].files = "0a".repeat(32);
            place
        };
        for (place, reason) in [
            (other_base, PlaceIgnored::OtherBase),
            (days(&["2030-01-09", "2030-01-11"]), PlaceIgnored::OtherDay),
            (other_part, PlaceIgnored::NoSuchPart),
            (
                into("www/one/two"),
                PlaceIgnored::Refused(AddonRefusal::Unclear),
            ),
        ] {
            assert_eq!(
                told(dated(), Disk::of(&EXTRA, &PLAYED), place),
                (not_placed(AddonPlaceReason::Unclear), vec![reason])
            );
        }
        // A game whose version is not known.
        let mut undated = dated();
        undated.unpacked[1].version = None;
        assert_eq!(
            told(undated, Disk::of(&EXTRA, &PLAYED), into("www/data")).1,
            [PlaceIgnored::OtherDay]
        );

        let twice = [EXTRA[0], EXTRA[1], ("Again/B.json", "wen")];
        assert_eq!(
            told(dated(), Disk::of(&twice, &PLAYED), into("www/data")).1,
            [PlaceIgnored::SeveralParts]
        );
        let with_program = [EXTRA[0], EXTRA[1], ("Tools/setup.exe", "run")];
        assert_eq!(
            told(dated(), Disk::of(&with_program, &PLAYED), into("www/data")),
            (
                not_placed(AddonPlaceReason::OwnProgram),
                vec![PlaceIgnored::Refused(AddonRefusal::OwnProgram)]
            )
        );
    }

    #[test]
    fn one_that_does_not_fit_leaves_the_rules_own_place() {
        let mut place = into("www/data");
        place.days = vec!["2030-01-09".to_owned()];
        assert_eq!(
            told(dated(), Disk::of(&[ONE], &PLAYED), place).0,
            asked(dated(), Disk::of(&[ONE], &PLAYED))
        );
    }

    #[test]
    fn a_place_taken_back_stops_the_rules_too() {
        let disk = || Disk::of(&[ONE], &PLAYED);
        assert!(matches!(asked(dated(), disk()), AddonPlace::Placed { .. }));
        let every = PublishedPlace {
            days: Vec::new(),
            ..entry(Vec::new())
        };
        let mut undated = dated();
        undated.unpacked[1].version = None;
        for (library, place) in [
            (dated(), every.clone()),
            (undated, every),
            (dated(), entry(Vec::new())),
        ] {
            assert_eq!(
                told(library, disk(), place).0,
                not_placed(AddonPlaceReason::TakenBack)
            );
        }
        let other_day = PublishedPlace {
            days: vec!["2030-01-09".to_owned()],
            ..entry(Vec::new())
        };
        assert!(matches!(
            told(dated(), disk(), other_day).0,
            AddonPlace::Placed { .. }
        ));
    }

    #[test]
    fn several_parts_are_not_told_as_one_folder_to_copy() {
        let files = [EXTRA[0], EXTRA[1], ("More/c.json", "more")];
        let place = entry(vec![
            put(mark(&files, "Extra"), "www/data"),
            put(mark(&files, "More"), "www"),
        ]);
        let (place, ignored) = told(dated(), Disk::of(&files, &PLAYED), place);
        assert_eq!(place, not_placed(AddonPlaceReason::Unclear));
        assert!(ignored.is_empty());
    }

    #[test]
    fn sizes_are_read_only_for_a_published_add_on_and_once_for_each_unpacking() {
        let places = Arc::new(Places::default());
        let disk = Arc::new(Disk::of(&EXTRA, &PLAYED));
        let service = placing(dated(), &disk).with_published_places(places.clone());
        let id = InstallationId(ADDON.to_owned());
        let read = || {
            service.place(&id).unwrap();
            disk.sized.load(Ordering::SeqCst)
        };
        assert_eq!((read(), read()), (0, 0));
        *places.place.lock().unwrap() = Some(into("www/data"));
        assert_eq!((read(), read()), (1, 1));
        *places.place.lock().unwrap() = Some(PublishedPlace {
            revision: 2,
            ..into("www/data")
        });
        assert_eq!((read(), read()), (2, 2));
        service.look_again(&id);
        assert_eq!(read(), 3);
        // Taken back: nothing is measured.
        *places.place.lock().unwrap() = Some(entry(Vec::new()));
        assert_eq!(read(), 3);
    }
}

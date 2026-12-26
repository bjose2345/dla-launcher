//! The commands of the `addon_places` tool on made-up works (ADR 0121).

#[path = "../examples/support/library.rs"]
mod library;
#[path = "../examples/support/places.rs"]
mod places;

use std::{collections::HashMap, fs, path::Path};

use dla_application::{
    addons::WorkRelationReader,
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
};
use dla_domain::{
    CatalogDescriptions, CatalogRelation, CatalogRom, CatalogRomContents, CatalogRomEntry,
    CatalogWork, CatalogWorkDetail, published_place::PublishedPlace,
};
use dla_game_translation::read_addon_place;
use tempfile::{TempDir, tempdir};

use places::Told;

const GAME: &str = "RJ10000001";
const ADDON: &str = "RJ10000002";
const DAY: &str = "2030-01-10";
const LATER: &str = "2030-02-10";

type FileList<'a> = &'a [(&'a str, &'a str)];

/// The releases of each work.
#[derive(Default)]
struct Lists(HashMap<String, Vec<Release>>);

/// A day and the files with their sizes.
type Release = (String, Vec<(String, u64)>);

impl Lists {
    fn of(addon: FileList, game: FileList) -> Self {
        let mut lists = Self::default();
        lists.release(ADDON, DAY, addon);
        lists.release(GAME, DAY, game);
        lists
    }

    fn release(&mut self, work: &str, day: &str, files: FileList) {
        self.0.entry(work.to_owned()).or_default().push((
            day.to_owned(),
            files
                .iter()
                .map(|(path, text)| ((*path).to_owned(), text.len() as u64))
                .collect(),
        ));
    }
}

impl WorkRelationReader for Lists {
    fn read_work_relations(&self, _: &[String]) -> Result<Vec<CatalogRelation>, CatalogError> {
        Ok(vec![CatalogRelation {
            parent_work_code: GAME.to_owned(),
            child_work_code: ADDON.to_owned(),
            relation_type_code: "dlc".to_owned(),
            relation_type_label: String::new(),
        }])
    }
}

impl CatalogReader for Lists {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        unreachable!()
    }
    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        unreachable!()
    }
    fn read(&self, code: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        let Some(releases) = self.0.get(code) else {
            return Ok(None);
        };
        Ok(Some(CatalogWorkDetail {
            work: CatalogWork {
                code: code.to_owned(),
                source_code: code.to_owned(),
                title: String::new(),
                title_english: String::new(),
                added_date: DAY.to_owned(),
                // The first release has no update day of its own.
                release_date: DAY.to_owned(),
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
            roms: releases
                .iter()
                .map(|(day, _)| CatalogRom {
                    name: format!("{code}.zip"),
                    size: "1".to_owned(),
                    crc: String::new(),
                    md5: String::new(),
                    sha1: String::new(),
                    sha256: String::new(),
                    file_count: None,
                    update_date: if day == DAY {
                        String::new()
                    } else {
                        day.clone()
                    },
                    version: String::new(),
                })
                .collect(),
            related_works: Vec::new(),
            rating: None,
            descriptions: CatalogDescriptions::default(),
        }))
    }
    fn read_rom_contents(
        &self,
        code: &str,
        position: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        Ok(self
            .0
            .get(code)
            .and_then(|releases| releases.get(position))
            .map(|(_, files)| CatalogRomContents {
                status: "complete".to_owned(),
                archive_format: "zip".to_owned(),
                entry_count: Some(files.len() as u64),
                total_uncompressed_size: None,
                truncated: false,
                entries: files
                    .iter()
                    .map(|(path, size)| CatalogRomEntry {
                        entry_index: 0,
                        path: path.clone(),
                        extension: String::new(),
                        is_directory: false,
                        size: Some(size.to_string()),
                        crc32: String::new(),
                        md5: String::new(),
                        sha1: String::new(),
                        sha256: String::new(),
                        hash_status: String::new(),
                    })
                    .collect(),
            }))
    }
}

/// A picture that shows how to install beside the folder that goes in.
const GUIDED: [(&str, &str); 4] = [
    ("Pack/how to install.png", "guide"),
    ("Pack/追加/www/data/a.json", "a, changed"),
    ("Pack/追加/www/img/新しい絵.png", "new"),
    ("Pack/追加/readme.txt", "read me"),
];
const PLAYED: [(&str, &str); 5] = [
    ("Work/Game.exe", "program"),
    ("Work/Setup.exe", "another program"),
    ("Work/UnityCrashHandler64.exe", "not the game"),
    ("Work/www/data/a.json", "a"),
    ("Work/www/img/b.png", "b"),
];
/// Data files of a numbered row, with extras that stay out.
const NUMBERED: [(&str, &str); 4] = [
    ("Soundtrack/01.ogg", "song"),
    ("Extra/art13", "thirteen"),
    ("Extra/art14", "fourteen"),
    ("all.savedata", "a save"),
];
const ENGINE: [(&str, &str); 6] = [
    ("Game.exe", "program"),
    ("Game_Data/app.info", "info"),
    ("Game_Data/level0", "level"),
    ("Game_Data/StreamingAssets/art1", "one"),
    ("Game_Data/StreamingAssets/art2", "two"),
    ("UnityPlayer.dll", "engine"),
];

fn put_down(root: &Path, files: FileList) {
    for (file, text) in files {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, text).unwrap();
    }
}

struct Desk {
    folder: TempDir,
    lists: Lists,
}

impl Desk {
    fn new(addon: FileList, game: FileList) -> Self {
        let folder = tempdir().unwrap();
        put_down(&folder.path().join("addon"), addon);
        put_down(&folder.path().join("game"), game);
        Self {
            folder,
            lists: Lists::of(addon, game),
        }
    }

    fn places(&self) -> std::path::PathBuf {
        self.folder.path().join("places")
    }

    fn entry(&self) -> std::path::PathBuf {
        self.places().join(format!("works/{ADDON}.json"))
    }

    fn propose(&self) -> String {
        self.propose_as(&Told::default())
    }

    fn propose_as(&self, told: &Told<'_>) -> String {
        places::propose(&self.lists, ADDON, told, &self.places()).unwrap()
    }

    fn draft(&self) -> PublishedPlace {
        read_addon_place(&self.entry()).unwrap()
    }

    fn check(&self, day: Option<&str>) -> Result<(bool, String), String> {
        places::check(
            &self.entry(),
            &self.folder.path().join("addon"),
            &self.folder.path().join("game"),
            None,
            day,
        )
    }

    fn untouched(&self) -> Vec<(String, String)> {
        ["addon", "game"]
            .into_iter()
            .flat_map(|folder| library::snapshot(&self.folder.path().join(folder)).unwrap())
            .collect()
    }
}

#[test]
fn an_entry_goes_from_the_lists_to_the_published_file() {
    let mut desk = Desk::new(&GUIDED, &PLAYED);
    let said = desk.propose();
    for line in [
        "One folder is the game's content: \"Pack/追加\" with 2 of the 3 files.",
        "  replaces Work/www/data/a.json (10 bytes)",
        "  adds     Work/www/img/新しい絵.png (3 bytes)",
        "  stays    Pack/how to install.png (5 bytes)",
        "2 files go in: 1 added, 1 replaced.",
    ] {
        assert!(said.contains(line), "{line}\n{said}");
    }
    let draft = desk.draft();
    assert_eq!(
        (draft.revision, draft.days.as_slice()),
        (1, &[DAY.to_owned()][..])
    );
    assert_eq!((draft.put.len(), draft.put[0].into.as_str()), (1, ""));
    assert!(
        places::pack(&desk.places())
            .unwrap_err()
            .contains("no passed check")
    );

    let before = desk.untouched();
    let (passed, lines) = desk.check(None).unwrap();
    assert!(passed, "{lines}");
    assert!(
        lines.contains("the game is as it was byte for byte"),
        "{lines}"
    );
    assert_eq!(desk.untouched(), before);

    assert!(
        places::pack(&desk.places())
            .unwrap()
            .ends_with(": 1 places\n")
    );
    let packed = fs::read_to_string(desk.places().join("places.json")).unwrap();
    assert!(packed.starts_with("{\"format\":1,\"places\":[\n{\"addon\":\"RJ10000002\""));
    let (sound, _) = places::stale(&desk.lists, &desk.places()).unwrap();
    assert!(sound);

    // Both works have a new release.
    desk.lists.release(GAME, LATER, &PLAYED);
    desk.lists.release(ADDON, LATER, &GUIDED[..2]);
    let (sound, lines) = places::stale(&desk.lists, &desk.places()).unwrap();
    assert!(!sound);
    assert!(
        lines.contains("its base RJ10000001 has a release of 2030-02-10"),
        "{lines}"
    );
    assert!(
        lines.contains("the add-on's release of 2030-02-10 has no such part"),
        "{lines}"
    );
}

#[test]
fn proposing_again_adds_the_new_day_with_a_higher_revision() {
    let mut desk = Desk::new(&GUIDED, &PLAYED);
    desk.propose();
    assert!(desk.propose().contains("says the same already"));
    assert!(desk.check(None).unwrap().0);

    // The folder around the game is named after its version.
    let later = PLAYED.map(|(file, text)| (file.replace("Work/", "Work 2/"), text));
    let later = later
        .iter()
        .map(|(file, text)| (file.as_str(), *text))
        .collect::<Vec<_>>();
    desk.lists.release(GAME, LATER, &later);
    assert!(
        desk.propose()
            .contains("The base's release of 2030-01-10 takes it the same way")
    );
    let draft = desk.draft();
    assert_eq!(draft.revision, 2);
    assert_eq!(draft.days, [DAY, LATER]);
    assert!(
        places::pack(&desk.places())
            .unwrap_err()
            .ends_with("no passed check for 2030-02-10")
    );
    assert!(desk.check(None).unwrap_err().contains("--day"));
    assert!(desk.check(Some("2030-03-10")).is_err());
    assert!(desk.check(Some(LATER)).unwrap().0);
    assert!(places::pack(&desk.places()).is_ok());
}

#[test]
fn files_of_a_numbered_row_go_beside_their_own_kind() {
    let desk = Desk::new(&NUMBERED, &ENGINE);
    let said = desk.propose();
    assert!(
        said.contains(
            "the game has art# only in \"Game_Data/StreamingAssets\", such as art1, art2"
        ),
        "{said}"
    );
    assert!(
        said.contains("  stays    all.savedata (6 bytes)  <- SAVE"),
        "{said}"
    );
    assert_eq!(desk.draft().put[0].into, "{data}/StreamingAssets");
    assert!(desk.check(None).unwrap().0);
}

#[test]
fn what_the_lists_do_not_tell_is_said_by_the_writer() {
    let addon = [
        ("Mods/one.pak", "one"),
        ("readme.txt", "put Mods beside the game"),
    ];
    let desk = Desk::new(&addon, &ENGINE);
    let said = desk.propose();
    assert!(
        said.contains("Read readme.txt and say it with --from and --into"),
        "{said}"
    );
    assert!(!desk.entry().exists());
    let said = desk.propose_as(&Told {
        from: Some("Mods"),
        into: Some("Mods"),
        ..Told::default()
    });
    assert!(said.contains("  adds     Mods/one.pak"), "{said}");
    let (passed, lines) = desk.check(None).unwrap();
    assert!(passed, "{lines}");
}

#[test]
fn no_draft_is_written_of_what_stays_a_guide() {
    let said = |addon: FileList, told: &Told<'_>| {
        let desk = Desk::new(addon, &ENGINE);
        let said = desk.propose_as(told);
        assert!(!desk.entry().exists(), "{said}");
        said
    };
    let none = Told::default();
    let into = Told {
        from: Some("In"),
        into: Some("{data}"),
        ..Told::default()
    };
    assert!(said(&[("one.sav", "x"), ("two.SaveData", "x")], &none).contains("only saves"));
    assert!(said(&[("In/setup.exe", "x"), ("In/a", "x")], &none).contains("holds a program"));
    for (file, mark, why) in [
        ("In/setup.exe", "PROGRAM", "own_program"),
        ("In/savedata.dat", "SAVE", "save_file"),
        ("In/marker.dll", "LIBRARY", "never brings or changes"),
    ] {
        let said = said(&[("In/a", "x"), (file, "x"), ("guide.png", "x")], &into);
        assert!(
            said.contains(&format!("<- {mark}")) && said.contains(why),
            "{said}"
        );
    }
    // One the launcher places itself needs no entry.
    let desk = Desk::new(&[("www/data/new.json", "x")], &PLAYED);
    assert!(desk.propose().contains("it needs no entry"));
    assert!(!desk.entry().exists());
}

#[test]
fn a_place_that_does_not_hold_fails_the_check() {
    let desk = Desk::new(&GUIDED, &PLAYED);
    desk.propose();
    // Not the version the entry is for.
    fs::write(
        desk.folder
            .path()
            .join("addon/Pack/追加/www/data/more.json"),
        "x",
    )
    .unwrap();
    let (passed, lines) = desk.check(None).unwrap();
    assert!(!passed);
    assert!(lines.contains("no_such_part"), "{lines}");
    assert!(places::pack(&desk.places()).is_err());

    let desk = Desk::new(&GUIDED, &PLAYED);
    desk.propose();
    let mut gone = desk.draft();
    gone.put[0].into = "one/two".to_owned();
    fs::write(desk.entry(), serde_json::to_string(&gone).unwrap()).unwrap();
    let (passed, lines) = desk.check(None).unwrap();
    assert!(!passed);
    assert!(lines.contains("unclear_target"), "{lines}");
}

//! Translation and cheats taken out of a game's files around an add-on and
//! put back over it (ADR 0120), with the launcher's own game folders and
//! library on disk.

use std::{fs, sync::Arc};

use dla_application::{
    addon_layers::{AddonLayerParts, AddonLayerService},
    addons::{AddonPlace, AddonPlaceReason, AddonPlaceTools, AddonService, WorkRelationReader},
    catalog::{
        CatalogContext, CatalogContextQuery, CatalogError, CatalogPage, CatalogQuery, CatalogReader,
    },
    installation::InstallationStore,
    package_preparation::PackagePreparationStore,
};
use dla_archive::{DesktopAddonFiles, DesktopAddonFolders};
use dla_domain::{
    CatalogRelation, CatalogRomContents, CatalogWorkDetail, installation::InstallationId,
};

use crate::{
    DesktopGameFolder,
    fix_interplay::{Bench, NOW, Unmarked, WORK, id, installation, prepared},
    tests::{LIST, mv_game, packed_game},
};

const ADDON: &str = "RJ000002";
const OPERATION: &str = "00000000-0000-4000-8000-0000000000b0";
const AGAIN: &str = "00000000-0000-4000-8000-0000000000b1";
const LATER: &str = "2026-12-12T00:00:00Z";

struct Catalog;

impl WorkRelationReader for Catalog {
    fn read_work_relations(&self, _: &[String]) -> Result<Vec<CatalogRelation>, CatalogError> {
        Ok(vec![CatalogRelation {
            parent_work_code: WORK.to_owned(),
            child_work_code: ADDON.to_owned(),
            relation_type_code: "dlc".to_owned(),
            relation_type_label: String::new(),
        }])
    }
}

impl CatalogReader for Catalog {
    fn browse(&self, _: &CatalogQuery) -> Result<CatalogPage, CatalogError> {
        unreachable!()
    }
    fn context(&self, _: &CatalogContextQuery) -> Result<CatalogContext, CatalogError> {
        unreachable!()
    }
    fn read(&self, _: &str) -> Result<Option<CatalogWorkDetail>, CatalogError> {
        Ok(None)
    }
    fn read_rom_contents(
        &self,
        _: &str,
        _: usize,
    ) -> Result<Option<CatalogRomContents>, CatalogError> {
        Ok(None)
    }
}

fn addon_id() -> InstallationId {
    InstallationId("installation-2".to_owned())
}

/// The add-on unpacked beside the game of `bench`, and the service that puts
/// it in.
fn with_addon(bench: &Bench, files: &[(&str, &[u8])]) -> AddonLayerService {
    let root = bench.root.parent().unwrap().join(ADDON);
    for (file, bytes) in files {
        let file = root.join(file);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, bytes).unwrap();
    }
    let root = root.to_str().unwrap();
    let mut entry = installation(root);
    entry.id = addon_id();
    entry.detection.catalog_identity.as_mut().unwrap().work_code = ADDON.to_owned();
    bench.store.create(&entry).unwrap();
    let mut package = prepared(root, "none.exe");
    package.installation_id = addon_id();
    package.preferred_action = None;
    bench.store.save_prepared_package(&package).unwrap();
    let addons = AddonService::new(
        Arc::new(Catalog),
        Arc::new(Catalog),
        bench.store.clone(),
        bench.store.clone(),
    )
    .with_place_tools(AddonPlaceTools {
        folders: Arc::new(DesktopAddonFolders::new()),
        launcher_changes: bench.store.clone(),
        packed_games: Arc::new(DesktopGameFolder::new()),
    });
    AddonLayerService::new(AddonLayerParts {
        addons: Arc::new(addons),
        installations: bench.store.clone(),
        preparations: bench.store.clone(),
        store: bench.store.clone(),
        fixes: bench.store.clone(),
        files: Arc::new(DesktopAddonFiles::new()),
        marks: Arc::new(Unmarked),
        catalog: Arc::new(Catalog),
    })
    .with_changes_around(bench.around.clone())
}

#[test]
fn an_add_on_replacing_the_plugin_list_translation_and_cheats_changed_lies_under_both() {
    let list = LIST.replace("\"A\"", "\"Extra\"");
    let files: [(&str, &[u8]); 2] = [
        ("www/js/plugins.js", list.as_bytes()),
        ("www/js/plugins/Extra.js", b"extra"),
    ];
    let bench = Bench::new(&mv_game(), "Game/Game.exe", &[]);
    let service = with_addon(&bench, &files);
    let installed = bench.game();
    let cheat = bench.turn_on(true).unwrap();
    let mut expected = installed.clone();
    for (file, bytes) in files {
        expected.insert(format!("Game/{file}"), bytes.to_vec());
    }

    let end = service.install(&addon_id(), false, OPERATION, NOW, &|_, _, _| {});
    end.result.unwrap();
    assert!(end.turned_off.is_empty());
    assert_eq!(bench.cheats_on(), std::slice::from_ref(&cheat));
    assert_eq!(bench.without_launcher_changes(), expected);

    let end = service.remove(OPERATION, NOW, &|_, _, _| {});
    end.result.unwrap();
    assert!(end.turned_off.is_empty());
    assert_eq!(bench.cheats_on(), [cheat]);
    assert!(!bench.translation_changes().is_empty());
    bench.around.take_out(&id(), NOW).unwrap();
    assert_eq!(bench.game(), installed);
}

/// A repair with translation and cheats on, and an update, which takes both
/// out before and puts them over the add-on after.
#[test]
fn an_add_on_back_after_a_repair_or_an_update_lies_under_translation_and_cheats() {
    let list = LIST.replace("\"A\"", "\"Extra\"");
    let files: [(&str, &[u8]); 2] = [
        ("www/js/plugins.js", list.as_bytes()),
        ("www/js/plugins/Extra.js", b"extra"),
    ];
    for update in [false, true] {
        let bench = Bench::new(&mv_game(), "Game/Game.exe", &[]);
        let service = with_addon(&bench, &files);
        let installed = bench.game();
        let cheat = bench.turn_on(true).unwrap();
        let mut expected = installed.clone();
        for (file, bytes) in files {
            expected.insert(format!("Game/{file}"), bytes.to_vec());
        }
        service
            .install(&addon_id(), false, OPERATION, NOW, &|_, _, _| {})
            .result
            .unwrap();
        let remembered = service.remember(&id()).unwrap();
        assert_eq!(remembered.len(), 1);

        let taken = update.then(|| bench.around.take_out(&id(), NOW).unwrap());
        fs::remove_dir_all(&bench.root).unwrap();
        for (file, bytes) in &installed {
            let file = bench.root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, bytes).unwrap();
        }
        let mut package = prepared(bench.root.to_str().unwrap(), "Game/Game.exe");
        package.prepared_at = LATER.to_owned();
        bench.store.save_prepared_package(&package).unwrap();
        service
            .replaced(&id(), bench.root.to_str().unwrap())
            .unwrap();
        let end = service.put_back(&id(), &remembered, LATER, &|| AGAIN.to_owned());
        assert!(end.turned_off.is_empty(), "{:?}", end.turned_off);
        for one in end.result.unwrap() {
            assert_eq!(one.result.unwrap(), AGAIN);
        }
        if let Some(taken) = taken {
            assert_eq!(bench.game(), expected);
            assert!(bench.around.put_back(&id(), &taken, LATER).is_empty());
        }
        assert_eq!(bench.cheats_on(), [cheat]);
        assert!(!bench.translation_changes().is_empty());
        let on = String::from_utf8(bench.game()["Game/www/js/plugins.js"].clone()).unwrap();
        assert!(on.contains("\"Extra\"") && on != list, "{on}");
        assert_eq!(bench.without_launcher_changes(), expected);
        service
            .remove(AGAIN, LATER, &|_, _, _| {})
            .result
            .map(|_| ())
            .unwrap();
        bench.around.take_out(&id(), NOW).unwrap();
        assert_eq!(bench.game(), installed);
    }
}

#[test]
fn a_game_packed_into_one_program_takes_no_add_on() {
    let bench = Bench::new(&packed_game(LIST, "{}"), "Game/Packed.exe", &[]);
    let service = with_addon(&bench, &[("www/img/b.png", b"picture")]);
    let installed = bench.game();
    assert_eq!(
        service.read(&addon_id()).unwrap().place,
        Some(AddonPlace::NotPlaced {
            reason: AddonPlaceReason::PackedGame
        })
    );
    let end = service.install(&addon_id(), true, OPERATION, NOW, &|_, _, _| {});
    assert_eq!(end.result.unwrap_err().code(), "no_place");
    assert_eq!(bench.game(), installed);
}

//! The launcher's cheat script in a game's folder, and the file that tells
//! it which cheats are on. An RPG Maker MV or MZ game gets a plugin and an
//! entry in its plugin list; an XP, VX or VX Ace game gets a section in the
//! scripts of its archive.

use std::fs;

use dla_application::{
    cheats::{CheatError, CheatFolder},
    game_translation::GameFolder,
};
use dla_domain::{
    cheat::{Cheat, CheatEffect},
    game_engine::{GameEngine, GameEngineDetection},
    installation::RelativePath,
    translation::{GameFileChange, GameFileChangeKind},
};
use serde_json::json;

use crate::{
    DesktopGameFolder, GameFiles, PLUGIN_FOLDER, PLUGIN_LIST, delete,
    rgss::{self, Generation, OurSection},
    rpg_maker, sha256,
};

const STATE_FOLDER: &str = "dla-cheats";
const STATE_FILE: &str = "dla-cheats/cheats.json";
// The Ruby of XP and VX reads no JSON: their script gets plain lines.
const STATE_LINES: &str = "dla-cheats/cheats.txt";

#[derive(Default)]
pub struct DesktopCheatFolder;

impl DesktopCheatFolder {
    pub fn new() -> Self {
        Self
    }

    fn install_plugin(&self, folder: &GameFiles) -> Result<Vec<GameFileChange>, CheatError> {
        let list = folder.read_text(PLUGIN_LIST).map_err(CheatError::folder)?;
        // A list the launcher cannot read gets nothing of it.
        let added = match rpg_maker::lists_cheats(&list).map_err(|_| unknown_list())? {
            true => None,
            false => Some(rpg_maker::add_cheats(&list).map_err(|_| unknown_list())?),
        };
        // The script is in place before the list names it.
        let script = format!("{PLUGIN_FOLDER}/{}", rpg_maker::CHEATS_PLUGIN.0);
        folder
            .replace(&script, rpg_maker::CHEATS_PLUGIN.1.as_bytes())
            .map_err(CheatError::folder)?;
        let written = match added {
            None => list,
            Some(added) => {
                folder
                    .replace(PLUGIN_LIST, added.as_bytes())
                    .map_err(CheatError::folder)?;
                added
            }
        };
        let relative = |path: &str| folder.relative(path).map_err(CheatError::folder);
        Ok(vec![
            GameFileChange {
                path: relative(&script)?,
                kind: GameFileChangeKind::Added,
            },
            // For the file check only: removal takes the entry out of the
            // list as it then is, and never writes this original back.
            GameFileChange {
                path: relative(PLUGIN_LIST)?,
                kind: GameFileChangeKind::Changed {
                    original: rpg_maker::without_launcher_plugins(&written)
                        .map_err(|_| unknown_list())?
                        .into_bytes(),
                    written_sha256: sha256(written.as_bytes()),
                    written_bytes: written.len() as u64,
                },
            },
        ])
    }

    fn remove_plugin(&self, folder: &GameFiles) -> Result<(), CheatError> {
        // The list stops naming the script before its file goes.
        if let Ok(list) = fs::read_to_string(folder.absolute(PLUGIN_LIST))
            && rpg_maker::lists_cheats(&list).unwrap_or(false)
        {
            let removed = rpg_maker::remove_cheats(&list).map_err(|_| unknown_list())?;
            folder
                .replace(PLUGIN_LIST, removed.as_bytes())
                .map_err(CheatError::folder)?;
        }
        let script = format!("{PLUGIN_FOLDER}/{}", rpg_maker::CHEATS_PLUGIN.0);
        delete(&folder.absolute(&script)).map_err(CheatError::folder)
    }
}

/// One line a cheat for the Ruby script: its id, 1 or 0, the effect, then
/// the effect's numbers, between a first line with the version and a last
/// line `end` that shows the file is whole.
fn state_lines(cheats: &[(&Cheat, bool)]) -> String {
    let mut lines = vec!["1".to_owned()];
    for (cheat, on) in cheats {
        let (effect, numbers) = match cheat.effect {
            CheatEffect::MoneyMax => ("money_max", Vec::new()),
            CheatEffect::LevelMax => ("level_max", Vec::new()),
            CheatEffect::NoDamage => ("no_damage", Vec::new()),
            CheatEffect::NoEncounters => ("no_encounters", Vec::new()),
            CheatEffect::Variables {
                from,
                to,
                below,
                value,
            } => (
                "variables",
                vec![i64::from(from), i64::from(to), below, value],
            ),
            CheatEffect::MpFull => ("mp_full", Vec::new()),
            CheatEffect::TpFull => ("tp_full", Vec::new()),
            CheatEffect::VariableFloor { id, value } => {
                ("variable_floor", vec![i64::from(id), value])
            }
            CheatEffect::SkillPoints { value } => ("skill_points", vec![i64::from(value)]),
        };
        let mut line = format!("{}\t{}\t{effect}", cheat.id, u8::from(*on));
        for number in numbers {
            line.push_str(&format!("\t{number}"));
        }
        lines.push(line);
    }
    lines.push("end".to_owned());
    lines.join("\n")
}

impl CheatFolder for DesktopCheatFolder {
    fn detect(&self, root: &str) -> Result<Option<GameEngineDetection>, CheatError> {
        Ok(DesktopGameFolder::new()
            .detect_engine(root)
            .map_err(CheatError::folder)?
            .filter(|detection| {
                let folder = GameFiles::new(root, detection.root.as_ref());
                match Generation::of(detection.engine) {
                    // The scripts of a game without an archive are one
                    // loose file, whose original the launcher could not
                    // keep apart from the translation's.
                    Some(generation) => rgss::archive_in(&folder.absolute(""), generation)
                        .ok()
                        .flatten()
                        .is_some(),
                    // A game still packed into its executable has no list
                    // to add the script to.
                    None => {
                        self.plugin(detection.engine).is_some()
                            && folder.absolute(PLUGIN_LIST).is_file()
                    }
                }
            }))
    }

    fn plugin(&self, engine: GameEngine) -> Option<String> {
        match engine {
            GameEngine::RpgMakerMz | GameEngine::RpgMakerMv => {
                Some(sha256(rpg_maker::CHEATS_PLUGIN.1.as_bytes()))
            }
            engine => Generation::of(engine).map(|_| sha256(rgss::CHEATS_SCRIPT.as_bytes())),
        }
    }

    fn install(
        &self,
        root: &str,
        detection: &GameEngineDetection,
    ) -> Result<Vec<GameFileChange>, CheatError> {
        let folder = GameFiles::new(root, detection.root.as_ref());
        let relative = |path: &str| folder.relative(path).map_err(CheatError::folder);
        let mut changes = match Generation::of(detection.engine) {
            Some(generation) => {
                let (archive, kind) = rgss::install_cheats(&folder.absolute(""), generation)
                    .map_err(CheatError::folder)?;
                vec![GameFileChange {
                    path: relative(&archive)?,
                    kind,
                }]
            }
            None => self.install_plugin(&folder)?,
        };
        fs::create_dir_all(folder.absolute(STATE_FOLDER)).map_err(CheatError::folder)?;
        changes.push(GameFileChange {
            path: relative(STATE_FOLDER)?,
            kind: GameFileChangeKind::Added,
        });
        changes.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));
        Ok(changes)
    }

    fn remove(
        &self,
        root: &str,
        engine: GameEngine,
        game_folder: Option<&RelativePath>,
    ) -> Result<(), CheatError> {
        let folder = GameFiles::new(root, game_folder);
        match Generation::of(engine) {
            Some(generation) => {
                // An archive a game update replaced holds no script of ours.
                if let Some(archive) = rgss::archive_in(&folder.absolute(""), generation)
                    .map_err(CheatError::folder)?
                {
                    rgss::remove_from_archive(&archive, OurSection::Cheats)
                        .map_err(CheatError::folder)?;
                }
            }
            None => self.remove_plugin(&folder)?,
        }
        delete(&folder.absolute(STATE_FOLDER)).map_err(CheatError::folder)
    }

    fn write_state(
        &self,
        root: &str,
        engine: GameEngine,
        game_folder: Option<&RelativePath>,
        cheats: &[(&Cheat, bool)],
    ) -> Result<(), CheatError> {
        let folder = GameFiles::new(root, game_folder);
        fs::create_dir_all(folder.absolute(STATE_FOLDER)).map_err(CheatError::folder)?;
        if Generation::of(engine).is_some() {
            return folder
                .replace(STATE_LINES, state_lines(cheats).as_bytes())
                .map_err(CheatError::folder);
        }
        let state = json!({
            "version": 1,
            "cheats": cheats
                .iter()
                .map(|(cheat, on)| json!({ "id": cheat.id, "on": on, "effect": cheat.effect }))
                .collect::<Vec<_>>(),
        });
        folder
            .replace(
                STATE_FILE,
                &serde_json::to_vec(&state).map_err(CheatError::folder)?,
            )
            .map_err(CheatError::folder)
    }
}

fn unknown_list() -> CheatError {
    CheatError::folder(format!(
        "the game's plugin list ({PLUGIN_LIST}) is laid out in a way the launcher does not know"
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{collections::BTreeMap, path::Path};

    use dla_domain::cheat::CheatEffect;
    use tempfile::{TempDir, tempdir};
    use walkdir::WalkDir;

    use super::*;
    use crate::{portable, rgss3a, ruby_marshal::Strings};

    const LIST: &str = "// Generated by RPG Maker.\n// Do not edit this file directly.\nvar $plugins =\n[\n{\"name\":\"A\",\"status\":true,\"description\":\"\",\"parameters\":{}},\n{\"name\":\"B\",\"status\":true,\"description\":\"\",\"parameters\":{\"x\":\"[1]\"}}\n];\n";

    fn mz_game(list: &str) -> TempDir {
        let directory = tempdir().unwrap();
        let game = directory.path().join("Game");
        fs::create_dir_all(game.join("js/plugins")).unwrap();
        fs::create_dir_all(game.join("save")).unwrap();
        fs::write(game.join("js/rmmz_core.js"), "core").unwrap();
        fs::write(game.join("js/plugins.js"), list).unwrap();
        fs::write(game.join("save/file1.rmmzsave"), "one").unwrap();
        fs::write(game.join("save/global.rmmzsave"), "global").unwrap();
        directory
    }

    fn root(directory: &TempDir) -> &str {
        directory.path().to_str().unwrap()
    }

    fn snapshot(directory: &Path) -> BTreeMap<String, Vec<u8>> {
        WalkDir::new(directory)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| {
                (
                    portable(directory, entry.path()).unwrap(),
                    fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    fn names(list: &str) -> Vec<String> {
        rpg_maker::entries(list)
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect()
    }

    fn folder(_directory: &TempDir) -> DesktopCheatFolder {
        DesktopCheatFolder::new()
    }

    #[test]
    fn adds_the_script_and_takes_it_out_without_a_trace() {
        let directory = mz_game(LIST);
        let cheats = folder(&directory);
        let before = snapshot(&directory.path().join("Game"));
        let detection = cheats.detect(root(&directory)).unwrap().unwrap();
        assert_eq!(detection.engine, GameEngine::RpgMakerMz);
        assert_eq!(detection.root.as_ref().unwrap().as_str(), "Game");

        let changes = cheats.install(root(&directory), &detection).unwrap();

        let game = directory.path().join("Game");
        let list = fs::read_to_string(game.join("js/plugins.js")).unwrap();
        assert_eq!(names(&list), ["A", "B", "DLA_Cheats"]);
        assert!(game.join("js/plugins/DLA_Cheats.js").is_file());
        assert_eq!(
            changes
                .iter()
                .map(|change| change.path.as_str())
                .collect::<Vec<_>>(),
            [
                "Game/dla-cheats",
                "Game/js/plugins.js",
                "Game/js/plugins/DLA_Cheats.js"
            ]
        );
        let GameFileChangeKind::Changed {
            original,
            written_bytes,
            ..
        } = &changes[1].kind
        else {
            panic!("the list is a changed file");
        };
        assert_eq!(original, LIST.as_bytes());
        assert_eq!(*written_bytes, list.len() as u64);
        // A second install changes nothing.
        assert_eq!(
            cheats.install(root(&directory), &detection).unwrap(),
            changes
        );
        assert_eq!(
            fs::read_to_string(game.join("js/plugins.js")).unwrap(),
            list
        );

        cheats
            .remove(root(&directory), detection.engine, detection.root.as_ref())
            .unwrap();
        assert_eq!(snapshot(&game), before);
    }

    #[test]
    fn stays_out_of_the_way_of_the_translation_plugins() {
        for cheats_first in [true, false] {
            let directory = mz_game(LIST);
            let cheats = folder(&directory);
            let games = DesktopGameFolder::new();
            let game = directory.path().join("Game");
            let before = snapshot(&game);
            let detection = cheats.detect(root(&directory)).unwrap().unwrap();

            let translation = if cheats_first {
                cheats.install(root(&directory), &detection).unwrap();
                games.install(root(&directory), &detection, &[]).unwrap()
            } else {
                let translation = games.install(root(&directory), &detection, &[]).unwrap();
                cheats.install(root(&directory), &detection).unwrap();
                translation
            };
            let list = fs::read_to_string(game.join("js/plugins.js")).unwrap();
            assert_eq!(
                names(&list),
                [
                    "DLA_TranslateSettings",
                    "A",
                    "B",
                    "DLA_Cheats",
                    "DLA_Translate"
                ]
            );
            // Either way the translation's record holds the game's own list.
            let recorded = translation
                .iter()
                .find(|change| change.path.as_str() == "Game/js/plugins.js")
                .unwrap();
            assert!(matches!(
                &recorded.kind,
                GameFileChangeKind::Changed { original, .. } if original == LIST.as_bytes()
            ));

            // Cheats go first: the translation plugins stay.
            cheats
                .remove(root(&directory), detection.engine, detection.root.as_ref())
                .unwrap();
            let list = fs::read_to_string(game.join("js/plugins.js")).unwrap();
            assert_eq!(
                names(&list),
                ["DLA_TranslateSettings", "A", "B", "DLA_Translate"]
            );
            games.remove(root(&directory), &translation).unwrap();
            assert_eq!(snapshot(&game), before, "cheats first: {cheats_first}");
        }
    }

    #[test]
    fn comes_back_after_the_translation_put_the_games_own_list_back() {
        let directory = mz_game(LIST);
        let cheats = folder(&directory);
        let games = DesktopGameFolder::new();
        let game = directory.path().join("Game");
        let detection = cheats.detect(root(&directory)).unwrap().unwrap();
        cheats.install(root(&directory), &detection).unwrap();
        let translation = games.install(root(&directory), &detection, &[]).unwrap();

        games.remove(root(&directory), &translation).unwrap();
        // The list the translation recorded came back whole, without the
        // cheat script's entry; the next refresh adds it again.
        cheats.install(root(&directory), &detection).unwrap();

        let list = fs::read_to_string(game.join("js/plugins.js")).unwrap();
        assert_eq!(names(&list), ["A", "B", "DLA_Cheats"]);
        cheats
            .remove(root(&directory), detection.engine, detection.root.as_ref())
            .unwrap();
        assert_eq!(
            fs::read_to_string(game.join("js/plugins.js")).unwrap(),
            LIST
        );
    }

    #[test]
    fn takes_its_entry_out_of_a_list_the_editor_wrote_again_or_an_empty_one() {
        let empty = "var $plugins =\n[\n];\n";
        let added = rpg_maker::add_cheats(empty).unwrap();
        assert_eq!(names(&added), ["DLA_Cheats"]);
        assert_eq!(rpg_maker::remove_cheats(&added).unwrap(), empty);

        let resaved = "var $plugins =\n[\n{\"name\":\"A\",\"status\":true,\"description\":\"\",\"parameters\":{}},\n{\"name\":\"DLA_Cheats\",\"status\":true,\"description\":\"changed\",\"parameters\":{}}\n];\n";
        let removed = rpg_maker::remove_cheats(resaved).unwrap();
        assert_eq!(names(&removed), ["A"]);
    }

    #[test]
    fn is_not_offered_for_other_engines_or_a_game_without_a_plugin_list() {
        let directory = mz_game(LIST);
        fs::remove_file(directory.path().join("Game/js/plugins.js")).unwrap();
        assert_eq!(folder(&directory).detect(root(&directory)).unwrap(), None);

        let other = tempdir().unwrap();
        fs::write(other.path().join("Game.wolf"), "archive").unwrap();
        fs::write(other.path().join("Game.exe"), "exe").unwrap();
        assert_eq!(folder(&other).detect(root(&other)).unwrap(), None);
        assert!(folder(&other).plugin(GameEngine::WolfRpg).is_none());
        assert!(folder(&other).plugin(GameEngine::RpgMakerMv).is_some());
    }

    const SECTIONS: [(i64, &str, &str); 2] = [
        (12_345, "Vocab", "module Vocab\nend\n"),
        (67_890, "Main", "rgss_main { SceneManager.run }\n"),
    ];

    pub(crate) fn vx_ace_game() -> (TempDir, Vec<u8>) {
        let directory = tempdir().unwrap();
        let archive = vx_ace_archive(&[]);
        fs::write(directory.path().join("Game.rgss3a"), &archive).unwrap();
        fs::write(directory.path().join("Game.exe"), "exe").unwrap();
        fs::write(
            directory.path().join("Game.ini"),
            "[Game]\r\nLibrary=System\\RGSS301.dll\r\n",
        )
        .unwrap();
        (directory, archive)
    }

    /// The archive of the VX Ace game, with `more` files beside its scripts.
    pub(crate) fn vx_ace_archive(more: &[(&str, &[u8])]) -> Vec<u8> {
        let scripts = rgss::scripts_file(&SECTIONS, Strings::Tagged);
        let mut files = vec![("Data\\Scripts.rvdata2", &scripts[..])];
        files.extend_from_slice(more);
        rgss3a::build(&files)
    }

    #[test]
    fn puts_its_section_into_a_vx_ace_archive_and_takes_it_out_without_a_trace() {
        let (directory, archive) = vx_ace_game();
        let cheats = folder(&directory);
        let detection = cheats.detect(root(&directory)).unwrap().unwrap();
        assert_eq!(detection.engine, GameEngine::RpgMakerVxAce);
        assert_ne!(
            cheats.plugin(GameEngine::RpgMakerVxAce),
            cheats.plugin(GameEngine::RpgMakerMz)
        );
        assert_eq!(
            cheats.plugin(GameEngine::RpgMakerVxAce),
            cheats.plugin(GameEngine::RpgMakerXp)
        );
        let before = snapshot(directory.path());

        let changes = cheats.install(root(&directory), &detection).unwrap();

        assert_eq!(
            changes
                .iter()
                .map(|change| change.path.as_str())
                .collect::<Vec<_>>(),
            ["Game.rgss3a", "dla-cheats"]
        );
        assert!(matches!(
            changes[0].kind,
            GameFileChangeKind::Patched { .. }
        ));
        assert_eq!(changes[1].kind, GameFileChangeKind::Added);
        assert_eq!(
            cheats.install(root(&directory), &detection).unwrap(),
            changes
        );
        assert_ne!(
            fs::read(directory.path().join("Game.rgss3a")).unwrap(),
            archive
        );

        cheats
            .remove(root(&directory), detection.engine, detection.root.as_ref())
            .unwrap();
        assert_eq!(snapshot(directory.path()), before);
        assert!(!directory.path().join("dla-cheats").exists());
    }

    #[test]
    fn stays_in_a_vx_ace_archive_when_the_translation_leaves() {
        let (directory, archive) = vx_ace_game();
        let cheats = folder(&directory);
        let games = DesktopGameFolder::new();
        let detection = cheats.detect(root(&directory)).unwrap().unwrap();

        let alone = cheats.install(root(&directory), &detection).unwrap();
        let translation = games.install(root(&directory), &detection, &[]).unwrap();
        // The archive changed under the cheats' record: a refresh brings
        // the record up to date.
        let both = cheats.install(root(&directory), &detection).unwrap();
        assert_ne!(both, alone);

        games.remove(root(&directory), &translation).unwrap();
        assert_eq!(cheats.install(root(&directory), &detection).unwrap(), alone);

        cheats
            .remove(root(&directory), detection.engine, detection.root.as_ref())
            .unwrap();
        assert_eq!(
            fs::read(directory.path().join("Game.rgss3a")).unwrap(),
            archive
        );
    }

    fn own(id: &str, effect: CheatEffect) -> Cheat {
        Cheat {
            id: id.to_owned(),
            name: BTreeMap::from([("en".to_owned(), id.to_owned())]),
            effect,
        }
    }

    #[test]
    fn writes_the_state_as_lines_for_the_ruby_script() {
        let (directory, _) = vx_ace_game();
        let cheats = folder(&directory);
        let money = Cheat {
            id: "max_money".to_owned(),
            name: BTreeMap::new(),
            effect: CheatEffect::MoneyMax,
        };
        let gallery = Cheat {
            id: "gallery".to_owned(),
            name: BTreeMap::new(),
            effect: CheatEffect::Variables {
                from: 501,
                to: 564,
                below: 1,
                value: 2,
            },
        };

        cheats
            .write_state(
                root(&directory),
                GameEngine::RpgMakerVxAce,
                None,
                &[
                    (&money, false),
                    (&gallery, true),
                    (&own("full_mp", CheatEffect::MpFull), true),
                    (&own("full_tp", CheatEffect::TpFull), false),
                    (
                        &own("guard", CheatEffect::VariableFloor { id: 67, value: 99 }),
                        true,
                    ),
                    (
                        &own("points", CheatEffect::SkillPoints { value: 999 }),
                        true,
                    ),
                ],
            )
            .unwrap();

        assert_eq!(
            fs::read_to_string(directory.path().join("dla-cheats/cheats.txt")).unwrap(),
            "1\nmax_money\t0\tmoney_max\ngallery\t1\tvariables\t501\t564\t1\t2\n\
             full_mp\t1\tmp_full\nfull_tp\t0\ttp_full\nguard\t1\tvariable_floor\t67\t99\n\
             points\t1\tskill_points\t999\nend"
        );
        assert!(!directory.path().join("dla-cheats/cheats.json").exists());
    }

    #[test]
    fn writes_which_cheats_are_on_for_the_script() {
        let directory = mz_game(LIST);
        let cheats = folder(&directory);
        let detection = cheats.detect(root(&directory)).unwrap().unwrap();
        let money = Cheat {
            id: "max_money".to_owned(),
            name: BTreeMap::new(),
            effect: CheatEffect::MoneyMax,
        };
        let gallery = Cheat {
            id: "gallery".to_owned(),
            name: BTreeMap::from([("en".to_owned(), "Every scene".to_owned())]),
            effect: CheatEffect::Variables {
                from: 501,
                to: 564,
                below: 1,
                value: 2,
            },
        };

        cheats
            .write_state(
                root(&directory),
                detection.engine,
                detection.root.as_ref(),
                &[(&money, false), (&gallery, true)],
            )
            .unwrap();

        let state: serde_json::Value = serde_json::from_slice(
            &fs::read(directory.path().join("Game/dla-cheats/cheats.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(
            state,
            json!({
                "version": 1,
                "cheats": [
                    { "id": "max_money", "on": false, "effect": { "type": "money_max" } },
                    { "id": "gallery", "on": true, "effect": { "type": "variables", "from": 501, "to": 564, "below": 1, "value": 2 } },
                ],
            })
        );
    }

    /// Logs the party once a second and, from the title, loads the newest
    /// save and goes to its map, so a run without a player shows what the
    /// cheats do. In a game with a pop script for damage numbers it also
    /// starts one battle and logs what a hit on a member pops. VX Ace.
    const PROBE: &str = r##"
module DLA_CheatsProbe
  LOG = "dla-cheats/probe.txt"
  @frames = 0
  @loaded = false
  @cheated = false
  def self.log(text)
    File.open(LOG, "a") { |file| file.write(text + "\n") }
  rescue StandardError
    nil
  end
  # Every instance variable of every party member and of the party.
  def self.snapshot
    parts = {}
    ($game_party.members + [$game_party]).each do |object|
      label = object.respond_to?(:id) ? "actor #{object.id}" : "party"
      object.instance_variables.each do |name|
        parts["#{label} #{name}"] = (Marshal.dump(object.instance_variable_get(name)) rescue "?")
      end
    end
    parts
  end
  def self.status
    members = $game_party.members.map do |actor|
      "#{actor.id} lv #{actor.level} exp #{actor.exp} hp #{actor.hp}/#{actor.mhp} mp #{actor.mp}/#{actor.mmp} tp #{actor.tp.to_i}/#{actor.max_tp}"
    end
    "gold #{$game_party.gold} | #{members.join(", ")} | #{floors.map { |id| "variable #{id} = #{$game_variables[id]}" }.join(", ")} | " +
      "memory #{$game_system.instance_variable_get(:@dla_cheats).inspect[0, 200]}"
  end
  # The variables the state file names a floor for, on or off.
  def self.floors
    File.read("dla-cheats/cheats.txt").split("\n").map { |line| line.split("\t") }
      .select { |parts| parts[2] == "variable_floor" }.map { |parts| parts[3].to_i }
  rescue StandardError
    []
  end
  def self.tick
    @frames += 1
    scene = SceneManager.scene
    if !@loaded && scene.is_a?(Scene_Title) && @frames > 120
      @loaded = true
      # A game may keep its saves elsewhere than the engine looks, so each
      # slot is tried through the game's own loader.
      # A save screen script may bring a loader of its own for its layout.
      loader = [:load_game_without_rescue2, :load_game_without_rescue].find { |name| DataManager.respond_to?(name) }
      slot = (0...99).find do |index|
        begin
          DataManager.send(loader, index)
        rescue Exception => error
          log("slot #{index + 1}: #{error.class}: #{error.message.to_s[0, 160]}") if index < 3
          false
        end
      end
      if slot
        $game_system.on_after_load
        SceneManager.goto(Scene_Map)
        @before = snapshot
        log("loaded save #{slot + 1}: " + status)
      else
        log("no save to load")
      end
    end
    return pop if scene.is_a?(Scene_Battle)
    return unless scene.is_a?(Scene_Map)
    # One battle, twenty seconds in, for the number a hit pops.
    if @frames == 1200 && !@battle && defined?(Sprite_Damage)
      @battle = @frames
      BattleManager.setup(1, true, false)
      SceneManager.call(Scene_Battle)
      return
    end
    cheated = !$game_system.instance_variable_get(:@dla_cheats).nil?
    if @cheated && !cheated
      left = snapshot.reject { |name, dump| @before[name] == dump }.keys
      log("after the cheats went off: " + (left.empty? ? "every actor and the party are as before" : "NOT as before: " + left.join(", ")))
    end
    log(cheated ? "cheats in the save: " + status : "no cheat in the save: " + status) if @cheated != cheated
    @cheated = cheated
    if @frames % 300 == 0
      actor = $game_party.members[0]
      before = actor.hp
      actor.hp -= 7
      log("a hit for 7: hp #{before} -> #{actor.hp}")
      before = [actor.mp, actor.tp.to_i]
      actor.mp -= 3
      actor.tp -= 4
      log("a skill for 3 MP and 4 TP: #{before.inspect} -> #{[actor.mp, actor.tp.to_i].inspect}")
      floors.each do |id|
        before = $game_variables[id]
        $game_variables[id] -= 1
        log("one taken from variable #{id}: #{before} -> #{$game_variables[id]}")
      end
      log("points to learn skills with: #{actor.max_skillpoint(actor.class_id)}") if actor.respond_to?(:max_skillpoint)
    end
  end
  # In the battle: what the game's own pop script draws for a hit of 17 on
  # a member, then out of the battle again.
  def self.pop
    return unless @battle && @frames == @battle + 240
    actor = $game_party.members[0]
    actor.result.clear
    actor.result.hp_damage = 17
    sprite = Sprite_Damage.new(nil, actor)
    digits = (sprite.instance_variable_get(:@num) || []).map { |digit| digit.src_rect.x / [digit.src_rect.width, 1].max }
    log("a hit of 17 on a member pops #{digits.reverse.join.inspect}; its result keeps #{actor.result.hp_damage}")
    sprite.dispose
    actor.result.clear
    BattleManager.process_abort
  end
end
class << Graphics
  alias_method :dla_cheats_probe_update, :update
  def update(*args)
    result = dla_cheats_probe_update(*args)
    begin
      DLA_CheatsProbe.tick
    rescue StandardError => error
      DLA_CheatsProbe.log("probe error: #{error.class}: #{error.message}")
    end
    result
  end
end
"##;

    /// On a copy of a real game: `DLA_CHEATS_GAME=<folder with Game.exe>`
    /// adds the cheat script and writes the state with the effects named in
    /// `DLA_CHEATS_ON` (`money_max,level_max,no_damage,no_encounters`,
    /// `mp_full,tp_full,variable_floor,skill_points`) on, the floor being
    /// the one `DLA_CHEATS_FLOOR` names (`67:99`, variable and value) and
    /// the skill points 999;
    /// `DLA_CHEATS_PROBE=1` adds the probe above; `DLA_CHEATS_REMOVE=1`
    /// takes the script out again.
    #[test]
    #[ignore = "needs DLA_CHEATS_GAME, a copy of an RPG Maker XP, VX or VX Ace game"]
    fn smoke_test_on_a_game_copy() {
        use std::io::Write as _;

        use flate2::{Compression, write::ZlibEncoder};

        use crate::ruby_marshal::{self, Writer};

        let game = std::path::PathBuf::from(std::env::var_os("DLA_CHEATS_GAME").unwrap());
        let root = game.to_str().unwrap();
        let cheats = DesktopCheatFolder::new();
        let detection = cheats
            .detect(root)
            .unwrap()
            .expect("a game cheats are offered for");
        let generation = Generation::of(detection.engine).expect("an XP, VX or VX Ace game");
        let archive = rgss::archive_in(&game, generation).unwrap().unwrap();
        if std::env::var_os("DLA_CHEATS_REMOVE").is_some() {
            cheats
                .remove(root, detection.engine, detection.root.as_ref())
                .unwrap();
            eprintln!(
                "removed; sections left {:?}",
                rgss::sections_in_archive(&archive, generation).unwrap()
            );
            return;
        }
        let changes = cheats.install(root, &detection).unwrap();
        eprintln!(
            "{:?}; sections {:?}; changes {:?}",
            detection.engine,
            rgss::sections_in_archive(&archive, generation).unwrap(),
            changes
                .iter()
                .map(|change| change.path.as_str())
                .collect::<Vec<_>>()
        );
        let on = std::env::var("DLA_CHEATS_ON").unwrap_or_default();
        let floor = std::env::var("DLA_CHEATS_FLOOR").ok().map(|floor| {
            let (id, value) = floor.split_once(':').expect("variable:value");
            CheatEffect::VariableFloor {
                id: id.parse().unwrap(),
                value: value.parse().unwrap(),
            }
        });
        let all = [
            ("max_money", Some(CheatEffect::MoneyMax)),
            ("max_level", Some(CheatEffect::LevelMax)),
            ("no_damage", Some(CheatEffect::NoDamage)),
            ("no_encounters", Some(CheatEffect::NoEncounters)),
            ("full_mp", Some(CheatEffect::MpFull)),
            ("full_tp", Some(CheatEffect::TpFull)),
            ("floor", floor),
            ("points", Some(CheatEffect::SkillPoints { value: 999 })),
        ]
        .into_iter()
        .filter_map(|(id, effect)| {
            Some(Cheat {
                id: id.to_owned(),
                name: BTreeMap::new(),
                effect: effect?,
            })
        })
        .collect::<Vec<_>>();
        let state = all
            .iter()
            .map(|cheat| {
                let effect = serde_json::to_value(&cheat.effect).unwrap();
                (cheat, on.split(',').any(|name| effect["type"] == name))
            })
            .collect::<Vec<_>>();
        cheats
            .write_state(root, detection.engine, detection.root.as_ref(), &state)
            .unwrap();
        eprintln!("state written, on: {on:?}");

        if std::env::var_os("DLA_CHEATS_PROBE").is_some() {
            assert_eq!(generation, Generation::VxAce, "the probe is for VX Ace");
            let data = rgss3a::Archive::open(&archive).unwrap();
            let entry = data.entry("Data/Scripts.rvdata2").unwrap();
            let ours = data.read(&archive, entry).unwrap();
            let sections = ruby_marshal::read(&ours).unwrap();
            let mut probe = ZlibEncoder::new(Vec::new(), Compression::default());
            probe.write_all(PROBE.as_bytes()).unwrap();
            let probe = probe.finish().unwrap();
            let mut writer = Writer::new();
            writer.array(sections.items().len() + 1);
            for (at, section) in sections.items().iter().enumerate() {
                let parts = section.items();
                writer.array(3);
                writer.integer(parts[0].as_integer().unwrap());
                writer.text(parts[1].as_str().unwrap_or("?"));
                writer.binary(parts[2].as_bytes().unwrap());
                if at == 0 {
                    writer.array(3);
                    writer.integer(77_000_099);
                    writer.text("DLA cheats probe");
                    writer.binary(&probe);
                }
            }
            rgss3a::remove_patch(&archive).unwrap();
            rgss3a::add_patch(&archive, &writer.finish(), [0; 32]).unwrap();
            eprintln!("probe added");
        }
    }
}

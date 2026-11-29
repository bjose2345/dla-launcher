use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::{
    game_engine::GameEngine,
    installation::{InstallationId, RelativePath},
    package::GameVersion,
    translation::GameFileChange,
};

pub const CHEAT_SHEET_FORMAT: u32 = 1;

// A sheet names game variables by number; a range this wide is a mistake.
const MAX_VARIABLES: u32 = 2_000;

/// The cheats the launcher has for one work, tried on the versions named.
/// A sheet is data only: what each cheat does is one of the effects the
/// launcher's own game script knows, so a sheet from outside can do nothing
/// else.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheatSheet {
    pub format: u32,
    pub work: String,
    /// Counts up with each change to the work's sheet. Of two sheets for a
    /// work, the launcher uses the one with the higher count.
    pub revision: u32,
    pub engines: Vec<GameEngine>,
    /// The versions of the game the cheats were tried on.
    pub tested: Vec<GameVersion>,
    pub cheats: Vec<Cheat>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Cheat {
    /// Names the cheat to the launcher's screens, which have words for the
    /// cheats many games share.
    pub id: String,
    /// What the screens call a cheat they have no words for, by language
    /// code; `en` is always there.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub name: BTreeMap<String, String>,
    pub effect: CheatEffect,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum CheatEffect {
    MoneyMax,
    LevelMax,
    NoDamage,
    NoEncounters,
    /// Raises the game variables `from` to `to` that are below `below` to
    /// `value`.
    Variables {
        from: u32,
        to: u32,
        below: i64,
        value: i64,
    },
}

impl CheatEffect {
    /// Whether the effect changes values a save keeps. The game script
    /// remembers those in the save and puts them back when the cheat goes
    /// off; the others last only while they are on.
    pub fn changes_save(&self) -> bool {
        !matches!(self, Self::NoDamage | Self::NoEncounters)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CheatSheetProblem {
    Format(u32),
    Work(String),
    Revision,
    Tested,
    NoCheats,
    Id(String),
    Name(String),
    Variables(String),
}

impl std::fmt::Display for CheatSheetProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Format(format) => write!(formatter, "format {format} is not known"),
            Self::Work(work) => write!(formatter, "{work:?} is not a work code"),
            Self::Revision => formatter.write_str("the revision starts at 1"),
            Self::Tested => formatter.write_str("a tested version needs its day as YYYY-MM-DD"),
            Self::NoCheats => formatter.write_str("the sheet has no cheats"),
            Self::Id(id) => write!(formatter, "cheat id {id:?} is not usable or is repeated"),
            Self::Name(id) => write!(
                formatter,
                "the name of cheat {id:?} needs English and no empty text"
            ),
            Self::Variables(id) => write!(formatter, "the variables of cheat {id:?} make no sense"),
        }
    }
}

impl CheatSheet {
    pub fn validate(&self) -> Result<(), CheatSheetProblem> {
        if self.format != CHEAT_SHEET_FORMAT {
            return Err(CheatSheetProblem::Format(self.format));
        }
        let code = !self.work.is_empty()
            && self
                .work
                .bytes()
                .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
        if !code {
            return Err(CheatSheetProblem::Work(self.work.clone()));
        }
        if self.revision == 0 {
            return Err(CheatSheetProblem::Revision);
        }
        if !self.tested.iter().all(GameVersion::is_sound) {
            return Err(CheatSheetProblem::Tested);
        }
        if self.cheats.is_empty() {
            return Err(CheatSheetProblem::NoCheats);
        }
        let mut seen = HashSet::new();
        for cheat in &self.cheats {
            let plain = !cheat.id.is_empty()
                && cheat
                    .id
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_');
            if !plain || !seen.insert(cheat.id.as_str()) {
                return Err(CheatSheetProblem::Id(cheat.id.clone()));
            }
            let named = cheat.name.is_empty()
                || (cheat.name.contains_key("en")
                    && cheat
                        .name
                        .iter()
                        .all(|(language, text)| !language.is_empty() && !text.trim().is_empty()));
            if !named {
                return Err(CheatSheetProblem::Name(cheat.id.clone()));
            }
            if let CheatEffect::Variables {
                from,
                to,
                below,
                value,
            } = cheat.effect
            {
                // A value under `below` would be raised again at every check.
                let sound = from >= 1 && from <= to && to - from < MAX_VARIABLES && value >= below;
                if !sound {
                    return Err(CheatSheetProblem::Variables(cheat.id.clone()));
                }
            }
        }
        Ok(())
    }

    pub fn cheat(&self, id: &str) -> Option<&Cheat> {
        self.cheats.iter().find(|cheat| cheat.id == id)
    }
}

/// The cheats of one installed game: whether the launcher's script is in
/// the game's folder, which cheats are switched on, and what the launcher
/// changed in the folder for it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct GameCheats {
    pub installation_id: InstallationId,
    pub engine: GameEngine,
    pub game_folder: Option<RelativePath>,
    pub enabled: bool,
    /// A fingerprint of the script written, so a newer one replaces it.
    pub plugin: String,
    pub on: Vec<String>,
    pub changes: Vec<GameFileChange>,
    pub turned_on_at: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sheet(cheats: &str) -> Result<CheatSheet, serde_json::Error> {
        serde_json::from_str(&format!(
            r#"{{"format":1,"work":"RJ000001","revision":1,"engines":["rpg_maker_mz"],"tested":[{{"day":"2026-11-12","version":"1.0"}}],"cheats":{cheats}}}"#
        ))
    }

    #[test]
    fn reads_every_effect_and_tells_which_change_the_save() {
        let sheet = sheet(
            r#"[{"id":"max_money","effect":{"type":"money_max"}},
                {"id":"max_level","effect":{"type":"level_max"}},
                {"id":"no_damage","effect":{"type":"no_damage"}},
                {"id":"no_encounters","effect":{"type":"no_encounters"}},
                {"id":"gallery","effect":{"type":"variables","from":501,"to":564,"below":1,"value":2}}]"#,
        )
        .unwrap();

        assert_eq!(sheet.validate(), Ok(()));
        assert_eq!(
            sheet
                .cheats
                .iter()
                .map(|cheat| cheat.effect.changes_save())
                .collect::<Vec<_>>(),
            [true, true, false, false, true]
        );
        assert!(sheet.cheat("gallery").is_some());
        assert!(sheet.cheat("other").is_none());
    }

    #[test]
    fn a_cheat_of_one_game_brings_its_own_name() {
        let sheet = sheet(
            r#"[{"id":"calm","name":{"en":"Stay calm","ja":"平静"},"effect":{"type":"no_damage"}}]"#,
        )
        .unwrap();

        assert_eq!(sheet.validate(), Ok(()));
        assert_eq!(sheet.cheats[0].name["ja"], "平静");
        assert_eq!(
            serde_json::to_value(&sheet.cheats[0]).unwrap()["name"]["en"],
            "Stay calm"
        );
        let unnamed = Cheat {
            name: BTreeMap::new(),
            ..sheet.cheats[0].clone()
        };
        assert!(serde_json::to_value(unnamed).unwrap().get("name").is_none());
    }

    #[test]
    fn refuses_what_the_game_script_does_not_know() {
        assert!(sheet(r#"[{"id":"x","effect":{"type":"run_code","code":"1"}}]"#).is_err());
        assert!(sheet(r#"[{"id":"x","effect":{"type":"money_max"},"script":"1"}]"#).is_err());
    }

    #[test]
    fn refuses_a_sheet_that_makes_no_sense() {
        let problem = |cheats: &str| sheet(cheats).unwrap().validate().unwrap_err();

        assert_eq!(problem("[]"), CheatSheetProblem::NoCheats);
        assert_eq!(
            problem(r#"[{"id":"Max Money","effect":{"type":"money_max"}}]"#),
            CheatSheetProblem::Id("Max Money".to_owned())
        );
        assert_eq!(
            problem(
                r#"[{"id":"a","effect":{"type":"money_max"}},{"id":"a","effect":{"type":"level_max"}}]"#
            ),
            CheatSheetProblem::Id("a".to_owned())
        );
        for name in [r#"{"ja":"平静"}"#, r#"{"en":" "}"#] {
            assert_eq!(
                problem(&format!(
                    r#"[{{"id":"calm","name":{name},"effect":{{"type":"no_damage"}}}}]"#
                )),
                CheatSheetProblem::Name("calm".to_owned())
            );
        }
        for variables in [
            r#"{"type":"variables","from":0,"to":5,"below":1,"value":2}"#,
            r#"{"type":"variables","from":9,"to":5,"below":1,"value":2}"#,
            r#"{"type":"variables","from":1,"to":9000,"below":1,"value":2}"#,
            r#"{"type":"variables","from":1,"to":5,"below":3,"value":2}"#,
        ] {
            assert_eq!(
                problem(&format!(r#"[{{"id":"v","effect":{variables}}}]"#)),
                CheatSheetProblem::Variables("v".to_owned())
            );
        }
        let plain = || sheet(r#"[{"id":"a","effect":{"type":"money_max"}}]"#).unwrap();
        let mut other_format = plain();
        other_format.format = 2;
        assert_eq!(other_format.validate(), Err(CheatSheetProblem::Format(2)));
        let mut undated = plain();
        undated.tested[0].day = "November 2026".to_owned();
        assert_eq!(undated.validate(), Err(CheatSheetProblem::Tested));
        let mut dated_only = plain();
        dated_only.tested[0].version = None;
        assert_eq!(dated_only.validate(), Ok(()));
        assert_eq!(dated_only.tested[0].label(), "2026-11-12");
        assert_eq!(plain().tested[0].label(), "1.0");
        let mut unnumbered = plain();
        unnumbered.revision = 0;
        assert_eq!(unnumbered.validate(), Err(CheatSheetProblem::Revision));
        let mut elsewhere = plain();
        elsewhere.work = "../RJ000001".to_owned();
        assert_eq!(
            elsewhere.validate(),
            Err(CheatSheetProblem::Work("../RJ000001".to_owned()))
        );
    }
}

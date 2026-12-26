//! A published place of an add-on in its base game (ADR 0121): which part of
//! the add-on goes into which folder of the game, for the versions it was
//! looked at in. It names no file or folder of the add-on.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::{
    addon_place::is_save_folder, installation::RelativePath, package::GameVersion,
    start_correction::LAUNCHER_FOLDERS,
};

pub const PUBLISHED_PLACE_FORMAT: u32 = 1;

/// Stands for the one folder beside the start program whose name ends with
/// `_Data`, which one engine names after the game.
pub const DATA_FOLDER: &str = "{data}";

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PublishedPlace {
    pub addon: String,
    pub base: String,
    /// Counts up with each change to the add-on's place. Of two for an
    /// add-on, the launcher uses the one with the higher count.
    pub revision: u32,
    /// The version days (ADR 0094) of the base it was looked at in. With
    /// nothing to put in, none means every version.
    pub days: Vec<String>,
    /// What goes where. Empty: the add-on has no place, whatever its files
    /// look like.
    pub put: Vec<PutPart>,
}

/// One folder of the add-on, or one file, and where it goes.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutPart {
    /// SHA-256 of the part's sorted list of names and sizes.
    pub files: String,
    pub count: u64,
    pub bytes: u64,
    /// From the start program's folder: `""` for that folder itself.
    pub into: String,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PublishedPlaceProblem {
    Work(String),
    SameWork,
    Revision,
    Day(String),
    NoDay,
    Mark(String),
    Into(String),
}

impl std::fmt::Display for PublishedPlaceProblem {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Work(work) => write!(formatter, "{work:?} is not a work code"),
            Self::SameWork => formatter.write_str("the add-on and its base are one work"),
            Self::Revision => formatter.write_str("the revision starts at 1"),
            Self::Day(day) => write!(
                formatter,
                "{day:?} is not a day such as 2030-01-31, or is repeated"
            ),
            Self::NoDay => formatter.write_str("it names no version day of the base"),
            Self::Mark(files) => write!(
                formatter,
                "{files:?} is not the mark of a part with files, or is repeated"
            ),
            Self::Into(into) => {
                write!(formatter, "{into:?} is not a folder an add-on may go into")
            }
        }
    }
}

impl PublishedPlace {
    pub fn validate(&self) -> Result<(), PublishedPlaceProblem> {
        for work in [&self.addon, &self.base] {
            let code = !work.is_empty()
                && work
                    .bytes()
                    .all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit());
            if !code {
                return Err(PublishedPlaceProblem::Work(work.clone()));
            }
        }
        if self.addon == self.base {
            return Err(PublishedPlaceProblem::SameWork);
        }
        if self.revision == 0 {
            return Err(PublishedPlaceProblem::Revision);
        }
        let mut days = HashSet::new();
        for day in &self.days {
            let sound = GameVersion {
                day: day.clone(),
                version: None,
            }
            .is_sound();
            if !sound || !days.insert(day) {
                return Err(PublishedPlaceProblem::Day(day.clone()));
            }
        }
        if days.is_empty() && !self.put.is_empty() {
            return Err(PublishedPlaceProblem::NoDay);
        }
        let mut marks = HashSet::new();
        for part in &self.put {
            let files = &part.files;
            let sound = part.count > 0
                && files.len() == 64
                && files
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte));
            if !sound || !marks.insert(files) {
                return Err(PublishedPlaceProblem::Mark(files.clone()));
            }
            if !usable_folder(&part.into) {
                return Err(PublishedPlaceProblem::Into(part.into.clone()));
            }
        }
        Ok(())
    }

    /// Whether it was looked at in the version of that day.
    pub fn is_for(&self, day: Option<&str>) -> bool {
        (self.put.is_empty() && self.days.is_empty())
            || day.is_some_and(|day| self.days.iter().any(|listed| listed == day))
    }
}

/// Whether an add-on may go into `into`: a plain path below the start
/// program's folder, no save folder and none of the launcher's.
fn usable_folder(into: &str) -> bool {
    if into.is_empty() {
        return true;
    }
    let named = match into.split_once('/') {
        Some((DATA_FOLDER, below)) => below,
        None if into == DATA_FOLDER => return true,
        _ => into,
    };
    RelativePath::parse(named).is_ok_and(|path| path.as_str() == named)
        && !named.chars().any(|character| {
            character.is_control() || matches!(character, ':' | '<' | '>' | '"' | '|' | '?' | '*')
        })
        && !named.split('/').any(|part| {
            let lower = part.to_lowercase();
            part == DATA_FOLDER
                || part.trim_end_matches([' ', '.']) != part
                || part.starts_with('.')
                || is_save_folder(part)
                || LAUNCHER_FOLDERS.contains(&lower.as_str())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(into: &str) -> PublishedPlace {
        PublishedPlace {
            addon: "RJ10000002".to_owned(),
            base: "RJ10000001".to_owned(),
            revision: 1,
            days: vec!["2030-01-10".to_owned()],
            put: vec![PutPart {
                files: "0a".repeat(32),
                count: 2,
                bytes: 0,
                into: into.to_owned(),
            }],
        }
    }

    #[test]
    fn it_is_written_as_it_is_read() {
        let text = format!(
            r#"{{"addon":"RJ10000002","base":"RJ10000001","revision":1,"days":["2030-01-10"],"put":[{{"files":"{}","count":2,"bytes":0,"into":"{{data}}/StreamingAssets"}}]}}"#,
            "0a".repeat(32)
        );
        let read = serde_json::from_str::<PublishedPlace>(&text).unwrap();
        assert_eq!(read, place("{data}/StreamingAssets"));
        assert_eq!(read.validate(), Ok(()));
        assert_eq!(serde_json::to_string(&read).unwrap(), text);
    }

    #[test]
    fn a_field_it_does_not_know_is_no_place() {
        let text = serde_json::to_string(&place("")).unwrap();
        for (known, other) in [
            (r#""revision""#, r#""note":"x","revision""#),
            (r#""into""#, r#""when":{},"into""#),
            (r#""days":["2030-01-10"],"#, ""),
            (r#","into":"""#, ""),
        ] {
            let changed = text.replace(known, other);
            assert_ne!(changed, text);
            assert!(
                serde_json::from_str::<PublishedPlace>(&changed).is_err(),
                "{changed}"
            );
        }
    }

    #[test]
    fn it_may_name_only_a_folder_an_add_on_may_go_into() {
        for into in [
            "",
            "Data",
            "Content/Paks",
            "{data}",
            "{data}/StreamingAssets",
            "ゲーム/データ",
        ] {
            assert_eq!(place(into).validate(), Ok(()), "{into}");
        }
        for into in [
            "..",
            "../Other",
            "Data/../../Other",
            "/Data",
            "C:/Data",
            "Data/",
            "Data//Maps",
            "./Data",
            r"Data\Maps",
            "Data/{data}",
            "{data}/",
            "{data}/..",
            "?",
            "Data:stream",
            "Data ",
            "Data./Maps",
            "Da\nta",
            "save",
            "www/SaveData",
            ".dla-fix-1",
            "www/dla-translation",
            "DLA-Cheats",
        ] {
            assert_eq!(
                place(into).validate(),
                Err(PublishedPlaceProblem::Into(into.to_owned())),
                "{into}"
            );
        }
    }

    #[test]
    fn works_revision_days_and_marks_must_be_sound() {
        let changed = |change: &dyn Fn(&mut PublishedPlace)| {
            let mut place = place("");
            change(&mut place);
            place.validate().unwrap_err()
        };
        assert_eq!(
            changed(&|place| place.addon = "rj1".to_owned()),
            PublishedPlaceProblem::Work("rj1".to_owned())
        );
        assert_eq!(
            changed(&|place| place.base = String::new()),
            PublishedPlaceProblem::Work(String::new())
        );
        assert_eq!(
            changed(&|place| place.base = place.addon.clone()),
            PublishedPlaceProblem::SameWork
        );
        assert_eq!(
            changed(&|place| place.revision = 0),
            PublishedPlaceProblem::Revision
        );
        assert_eq!(
            changed(&|place| place.days.clear()),
            PublishedPlaceProblem::NoDay
        );
        for day in ["2030-1-10", "", "2030-01-10"] {
            assert_eq!(
                changed(&|place| place.days.push(day.to_owned())),
                PublishedPlaceProblem::Day(day.to_owned())
            );
        }
        for files in [String::new(), "0A".repeat(32), "0g".repeat(32)] {
            assert_eq!(
                changed(&|place| place.put[0].files = files.clone()),
                PublishedPlaceProblem::Mark(files.clone())
            );
        }
        assert!(matches!(
            changed(&|place| place.put[0].count = 0),
            PublishedPlaceProblem::Mark(_)
        ));
        assert!(matches!(
            changed(&|place| place.put.push(place.put[0].clone())),
            PublishedPlaceProblem::Mark(_)
        ));
    }

    #[test]
    fn it_is_for_the_days_it_lists_and_one_without_a_part_may_list_none() {
        let mut place = place("");
        assert!(place.is_for(Some("2030-01-10")));
        assert!(!place.is_for(Some("2030-01-11")));
        assert!(!place.is_for(None));
        place.put.clear();
        assert!(!place.is_for(Some("2030-01-11")));
        place.days.clear();
        assert_eq!(place.validate(), Ok(()));
        assert!(place.is_for(Some("2030-01-11")));
        assert!(place.is_for(None));
    }
}

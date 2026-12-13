//! The registry values a game's setup would have written.
//!
//! Some works ship the game's files beside a setup the player is told to run
//! first. An `Install.ifo` beside the game's program names what that setup
//! writes: the installed folder and an install type, under
//! `HKCU\Software\<root>\<key>`. The launcher never runs the setup. Before
//! each start it makes sure those two values are there, with the folder as
//! the game sees it then, so a moved or updated installation, a work
//! installed earlier and a new Wine prefix get them too. Nothing else from
//! the file is ever written, and a failure costs the values, never the start.

use std::{path::Path, time::Instant};

use dla_detection::InstallInformation;

mod information;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "linux")]
pub(crate) mod wine;

#[derive(Clone, Debug, PartialEq, Eq)]
enum RegistryData {
    Text(String),
    Number(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct RegistryValue {
    name: String,
    data: RegistryData,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ensured {
    Present,
    Written(usize),
}

/// The key below `HKEY_CURRENT_USER`; nothing else is ever written.
fn key_path(information: &InstallInformation) -> String {
    format!(r"Software\{}\{}", information.root, information.key)
}

fn values(information: &InstallInformation, folder: String) -> Vec<RegistryValue> {
    let mut values = vec![RegistryValue {
        name: information.folder_value.clone(),
        data: RegistryData::Text(folder),
    }];
    if let Some((name, number)) = &information.install_type {
        values.push(RegistryValue {
            name: name.clone(),
            data: RegistryData::Number(*number),
        });
    }
    values
}

/// The values that are missing or hold other data. Value names compare
/// without regard to case, as in the registry.
fn values_to_write<'a>(
    wanted: &'a [RegistryValue],
    found: &[(String, RegistryData)],
) -> Vec<&'a RegistryValue> {
    wanted
        .iter()
        .filter(|value| {
            !found
                .iter()
                .any(|(name, data)| same_name(name, &value.name) && *data == value.data)
        })
        .collect()
}

pub(crate) fn same_name(one: &str, other: &str) -> bool {
    one.to_uppercase() == other.to_uppercase()
}

/// Before a Windows game starts through Wine: the values go into the
/// registry of `prefix`, the Wine the game runs in, through the loader that
/// starts it.
#[cfg(target_os = "linux")]
pub(crate) fn ensure_in_wine(program: &Path, wine: &str, prefix: Option<&Path>) {
    let Some(information) = information_beside(program) else {
        return;
    };
    // Without the loader the start itself says what is missing.
    if !crate::program_found(wine) {
        return;
    }
    let started = Instant::now();
    let result = match prefix {
        Some(prefix) => wine::ensure(&information, program, wine, prefix, wine::REG_LIMIT),
        None => Err("no_wine_prefix".to_owned()),
    };
    report(&information, result, started);
}

/// Before a game starts on Windows: the values go into the player's own part
/// of the registry, which needs no administrator.
#[cfg(target_os = "windows")]
pub(crate) fn ensure_on_windows(program: &Path) {
    let Some(information) = information_beside(program) else {
        return;
    };
    let started = Instant::now();
    let result = program
        .to_str()
        .and_then(windows_folder_value)
        .ok_or_else(|| "folder_not_windows".to_owned())
        .and_then(|folder| windows::ensure(&information, folder));
    report(&information, result, started);
}

fn information_beside(program: &Path) -> Option<InstallInformation> {
    match information::beside(program) {
        Ok(information) => information,
        Err(reason) => {
            log::info!(target: "dla::launch", "event=install_information_ignored reason={reason}");
            None
        }
    }
}

fn report(information: &InstallInformation, result: Result<Ensured, String>, started: Instant) {
    let elapsed_ms = started.elapsed().as_millis();
    let (root, key) = (&information.root, &information.key);
    match result {
        Ok(Ensured::Present) => log::debug!(
            target: "dla::launch",
            "event=install_registry_present root={root:?} key={key:?} elapsed_ms={elapsed_ms}"
        ),
        Ok(Ensured::Written(values)) => log::info!(
            target: "dla::launch",
            "event=install_registry_written root={root:?} key={key:?} values={values} elapsed_ms={elapsed_ms}"
        ),
        Err(reason) => log::warn!(
            target: "dla::launch",
            "event=install_registry_not_written root={root:?} key={key:?} reason={reason} elapsed_ms={elapsed_ms}"
        ),
    }
}

/// The folder a Windows program runs from as Windows writes it, with the
/// trailing backslash setups write: `Z:\sys\Game.exe` gives `Z:\sys\`. A
/// `\\?\` path is written as the ordinary one; any other path gives none.
#[cfg(any(target_os = "windows", test))]
fn windows_folder_value(program: &str) -> Option<String> {
    let program = match program.strip_prefix(r"\\?\") {
        Some(rest)
            if rest
                .get(..4)
                .is_some_and(|unc| unc.eq_ignore_ascii_case(r"UNC\")) =>
        {
            format!(r"\\{}", &rest[4..])
        }
        Some(rest) => rest.to_owned(),
        None => program.to_owned(),
    };
    let bytes = program.as_bytes();
    let on_drive = bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.get(1..3) == Some(br":\".as_slice());
    if !on_drive && !program.starts_with(r"\\") {
        return None;
    }
    let end = program.rfind('\\')?;
    Some(program[..=end].to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn value(name: &str, data: RegistryData) -> RegistryValue {
        RegistryValue {
            name: name.to_owned(),
            data,
        }
    }

    #[test]
    fn names_the_key_and_the_values_the_setup_would_write() {
        let mut information = InstallInformation {
            root: "見本メーカー".to_owned(),
            key: "SAMPLEGAME".to_owned(),
            folder_value: "Install folder".to_owned(),
            install_type: Some(("Type".to_owned(), 0)),
            execute_file: Some("Game.exe".to_owned()),
        };
        assert_eq!(key_path(&information), r"Software\見本メーカー\SAMPLEGAME");
        assert_eq!(
            values(&information, r"Z:\games\見本\".to_owned()),
            [
                value(
                    "Install folder",
                    RegistryData::Text(r"Z:\games\見本\".to_owned())
                ),
                value("Type", RegistryData::Number(0)),
            ]
        );
        information.install_type = None;
        assert_eq!(
            values(&information, r"Z:\games\".to_owned()),
            [value(
                "Install folder",
                RegistryData::Text(r"Z:\games\".to_owned())
            )]
        );
    }

    #[test]
    fn writes_only_the_values_that_are_missing_or_different() {
        let folder = RegistryData::Text(r"Z:\games\見本\".to_owned());
        let wanted = [
            value("Install folder", folder.clone()),
            value("Type", RegistryData::Number(0)),
        ];
        let names = |found: &[(String, RegistryData)]| {
            values_to_write(&wanted, found)
                .into_iter()
                .map(|value| value.name.as_str())
                .collect::<Vec<_>>()
        };

        assert_eq!(names(&[]), ["Install folder", "Type"]);
        assert!(
            names(&[
                ("INSTALL FOLDER".to_owned(), folder.clone()),
                ("type".to_owned(), RegistryData::Number(0)),
            ])
            .is_empty()
        );
        assert_eq!(
            names(&[
                (
                    "Install folder".to_owned(),
                    RegistryData::Text(r"Z:\games\見本".to_owned())
                ),
                ("Type".to_owned(), RegistryData::Number(0)),
            ]),
            ["Install folder"]
        );
        assert_eq!(
            names(&[
                ("Install folder".to_owned(), folder.clone()),
                ("Type".to_owned(), RegistryData::Text("0".to_owned())),
            ]),
            ["Type"]
        );
        assert_eq!(
            names(&[
                ("Install folder".to_owned(), folder),
                ("Type".to_owned(), RegistryData::Number(1)),
            ]),
            ["Type"]
        );
    }

    #[test]
    fn the_folder_value_is_the_programs_folder_as_windows_writes_it() {
        for (program, folder) in [
            (r"Z:\sys\Game.exe", Some(r"Z:\sys\")),
            (r"Z:\Game.exe", Some(r"Z:\")),
            (
                r"\\?\C:\Users\名前\DLA Library\見本\Game.exe",
                Some(r"C:\Users\名前\DLA Library\見本\"),
            ),
            (
                r"\\?\UNC\server\share\見本\Game.exe",
                Some(r"\\server\share\見本\"),
            ),
            (r"\\server\share\Game.exe", Some(r"\\server\share\")),
            (r"\\?\Volume{0}\Game.exe", None),
            ("Game.exe", None),
            (r"games\Game.exe", None),
            ("", None),
        ] {
            assert_eq!(
                windows_folder_value(program).as_deref(),
                folder,
                "{program}"
            );
        }
    }
}

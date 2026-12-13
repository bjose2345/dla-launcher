use std::{
    fs::{self, File},
    io::{ErrorKind, Read},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use dla_detection::InstallInformation;

use super::{Ensured, RegistryData, RegistryValue, key_path, same_name, values, values_to_write};

/// The longest a start waits for all its values. A first run in a prefix not
/// made yet makes it, which takes some seconds.
pub(super) const REG_LIMIT: Duration = Duration::from_secs(20);
const MAX_REGISTRY_BYTES: u64 = 64 * 1024 * 1024;

/// Reads the prefix's registry text first, so a start whose values are there
/// runs no Wine process. Wine writes that text a while after a change, so a
/// start soon after the values were added may add them again.
pub(super) fn ensure(
    information: &InstallInformation,
    program: &Path,
    wine: &str,
    prefix: &Path,
    limit: Duration,
) -> Result<Ensured, String> {
    let deadline = Instant::now() + limit;
    let folder = program.parent().ok_or("no_folder")?;
    let wanted = values(information, windows_folder(prefix, folder)?);
    let key = key_path(information);
    let found = read_registry(&prefix.join("user.reg"))
        .map(|registry| key_values(&registry, &key))
        .unwrap_or_default();
    let missing = values_to_write(&wanted, &found);
    if missing.is_empty() {
        return Ok(Ensured::Present);
    }
    for value in &missing {
        add(wine, &key, value, deadline)?;
    }
    Ok(Ensured::Written(missing.len()))
}

/// A registry file of a prefix, whole. A file over the limit is refused
/// rather than read in part, so a value past the cut is never taken for
/// one that is missing.
pub(crate) fn read_registry(path: &Path) -> Result<String, &'static str> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(|error| match error.kind() {
            ErrorKind::NotFound => "registry_file_missing",
            _ => "registry_file_unreadable",
        })?
        .take(MAX_REGISTRY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| "registry_file_unreadable")?;
    if bytes.len() as u64 > MAX_REGISTRY_BYTES {
        return Err("registry_file_too_large");
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The path Wine gives `folder`, with a trailing backslash. A prefix without
/// its `dosdevices` folder has not been made yet; Wine makes it with C: on
/// its own `drive_c` and Z: on the root, and only Z: can hold a game then.
pub(crate) fn windows_folder(prefix: &Path, folder: &Path) -> Result<String, &'static str> {
    let devices = prefix.join("dosdevices");
    let drives: Vec<(char, (u64, u64))> = if fs::symlink_metadata(&devices).is_ok() {
        ('a'..='z')
            .filter_map(|letter| {
                identity(&devices.join(format!("{letter}:"))).map(|identity| (letter, identity))
            })
            .collect()
    } else {
        identity(Path::new("/"))
            .map(|identity| ('z', identity))
            .into_iter()
            .collect()
    };
    dos_path(folder, |ancestor| {
        let identity = identity(ancestor)?;
        drives
            .iter()
            .find(|(_, drive)| *drive == identity)
            .map(|(letter, _)| *letter)
    })
}

/// Wine knows a drive's folder by its device and inode, not by its name.
fn identity(folder: &Path) -> Option<(u64, u64)> {
    fs::metadata(folder)
        .ok()
        .filter(|metadata| metadata.is_dir())
        .map(|metadata| (metadata.dev(), metadata.ino()))
}

/// Wine's rule for a Unix folder: the deepest folder at or above it that a
/// drive stands for, the first letter from A where several do, and the
/// rest of the path below that drive. A name Windows cannot hold gives
/// none, since Wine's name for it is not known.
fn dos_path(
    folder: &Path,
    drive_of: impl Fn(&Path) -> Option<char>,
) -> Result<String, &'static str> {
    let (letter, root) = folder
        .ancestors()
        .find_map(|ancestor| Some((drive_of(ancestor)?, ancestor)))
        .ok_or("no_drive_maps_folder")?;
    let mut path = format!(r"{}:\", letter.to_ascii_uppercase());
    let below = folder
        .strip_prefix(root)
        .map_err(|_| "no_drive_maps_folder")?;
    for component in below.components() {
        let Component::Normal(name) = component else {
            return Err("folder_name_not_windows");
        };
        let name = name
            .to_str()
            .filter(|name| windows_name(name))
            .ok_or("folder_name_not_windows")?;
        path.push_str(name);
        path.push('\\');
    }
    Ok(path)
}

fn windows_name(name: &str) -> bool {
    !name.chars().any(|letter| {
        letter.is_control() || matches!(letter, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
    })
}

/// The text and number values of `key` in a Wine registry file, whose key
/// and value names compare without regard to case. Values of other kinds
/// are left out.
fn key_values(registry: &str, key: &str) -> Vec<(String, RegistryData)> {
    value_lines(registry, key).filter_map(value_line).collect()
}

/// The names of all the values of `key` in a Wine registry file, of every
/// kind. The default value has no name and is left out.
pub(crate) fn key_value_names(registry: &str, key: &str) -> Vec<String> {
    value_lines(registry, key)
        .filter_map(|line| {
            let (name, rest) = unescape(line, '"')?;
            rest.starts_with('=').then_some(name)
        })
        .collect()
}

/// The lines of `key`'s named values, after the quote that opens each name.
fn value_lines<'a>(registry: &'a str, key: &'a str) -> impl Iterator<Item = &'a str> {
    let mut inside = false;
    registry.lines().filter_map(move |line| {
        if let Some(header) = line.strip_prefix('[') {
            inside = unescape(header, ']').is_some_and(|(name, _)| same_name(&name, key));
            None
        } else if inside {
            line.strip_prefix('"')
        } else {
            None
        }
    })
}

/// `"name"="text"` or `"name"=dword:0000000a`, after its first quote.
fn value_line(line: &str) -> Option<(String, RegistryData)> {
    let (name, rest) = unescape(line, '"')?;
    let data = rest.strip_prefix('=')?;
    let data = if let Some(text) = data.strip_prefix('"') {
        let (text, after) = unescape(text, '"')?;
        if !after.trim().is_empty() {
            return None;
        }
        RegistryData::Text(text)
    } else {
        let hex = data.strip_prefix("dword:")?.trim_end();
        if hex.len() != 8 || !hex.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return None;
        }
        RegistryData::Number(u32::from_str_radix(hex, 16).ok()?)
    };
    Some((name, data))
}

/// Wine's escaped text up to an unescaped `end`, read as Wine reads it: `\x`
/// and up to four hex digits, up to three octal digits, the C escapes, and
/// any other character after `\` as itself. Returns the text and what
/// follows `end`.
fn unescape(text: &str, end: char) -> Option<(String, &str)> {
    let mut units: Vec<u16> = Vec::new();
    let mut chars = text.char_indices().peekable();
    while let Some((index, letter)) = chars.next() {
        if letter == end {
            let rest = &text[index + letter.len_utf8()..];
            return Some((String::from_utf16(&units).ok()?, rest));
        }
        let unit = if letter == '\\' {
            let (_, escaped) = chars.next()?;
            match escaped {
                'a' => 0x07,
                'b' => 0x08,
                'e' => 0x1b,
                'f' => 0x0c,
                'n' => 0x0a,
                'r' => 0x0d,
                't' => 0x09,
                'v' => 0x0b,
                'x' => match digits(&mut chars, 16, 4, 0) {
                    (_, 0) => u32::from('x'),
                    (unit, _) => unit,
                },
                '0'..='7' => digits(&mut chars, 8, 2, u32::from(escaped) - u32::from('0')).0,
                other => {
                    units.extend_from_slice(other.encode_utf16(&mut [0; 2]));
                    continue;
                }
            }
        } else {
            units.extend_from_slice(letter.encode_utf16(&mut [0; 2]));
            continue;
        };
        // At most four hex or three octal digits: always one UTF-16 unit.
        units.push(unit as u16);
    }
    None
}

/// Up to `most` digits of `radix` that come next, added to `unit`, and how
/// many there were.
fn digits(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    radix: u32,
    most: usize,
    mut unit: u32,
) -> (u32, usize) {
    let mut count = 0;
    while count < most
        && let Some(digit) = chars.peek().and_then(|(_, next)| next.to_digit(radix))
    {
        unit = unit * radix + digit;
        count += 1;
        chars.next();
    }
    (unit, count)
}

fn add(wine: &str, key: &str, value: &RegistryValue, deadline: Instant) -> Result<(), String> {
    let (kind, data) = match &value.data {
        RegistryData::Text(text) => ("REG_SZ", text.clone()),
        RegistryData::Number(number) => ("REG_DWORD", number.to_string()),
    };
    let mut command = reg(wine);
    command
        .arg("add")
        .arg(format!(r"HKCU\{key}"))
        .arg("/v")
        .arg(&value.name)
        .args(["/t", kind, "/d"])
        .arg(data)
        .arg("/f");
    run(command, deadline)
}

/// Wine's `reg` in the loader and locale the game starts with. The prefix is
/// left to the loader, as for the game.
pub(crate) fn reg(wine: &str) -> Command {
    let locale = crate::wine_locale();
    let mut command = Command::new(wine);
    command
        .arg("reg")
        .env("LANG", locale)
        .env("LC_ALL", locale)
        .env("WINEDEBUG", "-all")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command
}

pub(crate) fn run(mut command: Command, deadline: Instant) -> Result<(), String> {
    if Instant::now() >= deadline {
        return Err("wine_reg_timed_out".to_owned());
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("wine_reg_not_started error={error}"))?;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let code = status
                    .code()
                    .map_or_else(|| "none".to_owned(), |code| code.to_string());
                return Err(format!("wine_reg_failed exit_code={code}"));
            }
            Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("wine_reg_timed_out".to_owned());
            }
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("wine_reg_not_followed error={error}"));
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::path::PathBuf;

    use tempfile::tempdir;

    use super::*;
    use dla_detection::parse_install_information;

    const INFORMATION: &str = "#インストール情報ファイル ver. 1.00\r\n$RegistryRoot = SAMPLEMAKER\r\n$RegistryKey = SAMPLEGAME\r\n$RegistryInstallDirValue = Install folder\r\n$RegistryInstallTypeValue = Type\r\n$InstallType = 0\r\n";

    /// A registry text as Wine writes it, with a synthetic key in the shape
    /// a setup left it, its folder name written as Wine escapes it.
    const REGISTRY: &str = "WINE REGISTRY Version 2\n;; All keys relative to \\\\User\\\\S-1-5-21-0-0-0-1000\n\n#arch=win32\n\n[Software\\\\SampleMaker\\\\SampleGame] 1796563995\n#time=1dd858658ee447a\n\"Install folder\"=\"C:\\\\Program Files\\\\\\x898b\\x672c\\\\Game\\\\\"\n\"Type\"=dword:0000000a\n\"Other\"=str(2):\"%ProgramFiles%\"\n\"Data\"=hex:01,02,\\\n  03\n@=\"default\"\n\n[Software\\\\SampleMaker\\\\SampleGame\\\\Sub] 1796563995\n\"Install folder\"=\"elsewhere\"\n\n[Software\\\\Wine\\\\Fonts] 1796563874\n\"Install folder\"=\"not this one\"\n";

    fn information() -> InstallInformation {
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(INFORMATION);
        parse_install_information(&bytes).expect("install information")
    }

    #[test]
    fn reads_a_keys_values_from_wines_registry_text() {
        assert_eq!(
            key_values(REGISTRY, r"Software\SAMPLEMAKER\SAMPLEGAME"),
            [
                (
                    "Install folder".to_owned(),
                    RegistryData::Text(r"C:\Program Files\見本\Game\".to_owned())
                ),
                ("Type".to_owned(), RegistryData::Number(10)),
            ]
        );
        assert!(key_values(REGISTRY, r"Software\SampleMaker\Missing").is_empty());
        assert!(key_values("", r"Software\SampleMaker\SampleGame").is_empty());
    }

    #[test]
    fn reads_wines_escapes() {
        for (escaped, text) in [
            (r#"C:\\Games\\"#, r"C:\Games\"),
            (r#"say \"hi\""#, r#"say "hi""#),
            (r"\x898b\x672c", "見本"),
            // A hex digit after the escape: Wine writes all four digits.
            (r"\x30a4a", "イa"),
            (r"\x5c\x41", r"\A"),
            (r"\xd83d\xde00", "\u{1f600}"),
            (r"\t\n\101\0", "\t\nA\0"),
            (r"\xg", "xg"),
            ("見本", "見本"),
            (r"\]", "]"),
        ] {
            let quoted = format!("{escaped}\" rest");
            assert_eq!(
                unescape(&quoted, '"'),
                Some((text.to_owned(), " rest")),
                "{escaped}"
            );
        }
        assert_eq!(unescape(r"no end", '"'), None);
        assert_eq!(unescape(r"ends in \", '"'), None);
        assert_eq!(unescape(r#"\xd83d""#, '"'), None);
        assert_eq!(
            key_values(
                "[Software\\\\A\\]B\\\\Key] 1\n\"Type\"=dword:00000001\n",
                r"software\a]b\key"
            ),
            [("Type".to_owned(), RegistryData::Number(1))]
        );
    }

    #[test]
    fn names_every_value_of_a_key_whatever_its_kind() {
        const FONTS: &str = r#"WINE REGISTRY Version 2

[Software\\Wine\\Fonts\\Replacements] 1794609841
#time=1dd73c07a56792a
"Meiryo"="IPAPGothic"
"\x30e1\x30a4\x30ea\x30aa"="IPAPGothic"
"\xff2d\xff33 \xff30\x30b4\x30b7\x30c3\x30af"=str(7):"IPAPGothic\0Noto Sans CJK JP\0"
"Say \"hi\""=dword:00000001
"Blob"=hex:00,01,\
  02
"Expand"=str(2):"%WINDIR%\\Fonts"
@="default"

[Software\\Wine\\Fonts\\Replacements\\Sub] 1794609841
"Elsewhere"="IPAPGothic"
"#;
        assert_eq!(
            key_value_names(FONTS, r"software\wine\fonts\REPLACEMENTS"),
            [
                "Meiryo",
                "メイリオ",
                "ＭＳ Ｐゴシック",
                r#"Say "hi""#,
                "Blob",
                "Expand"
            ]
        );
        assert_eq!(
            key_value_names(REGISTRY, r"Software\SampleMaker\SampleGame"),
            ["Install folder", "Type", "Other", "Data"]
        );
        assert!(key_value_names(FONTS, r"Software\Wine\Fonts").is_empty());
    }

    #[test]
    fn reads_a_registry_file_whole_or_not_at_all() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("user.reg");
        assert_eq!(read_registry(&path), Err("registry_file_missing"));
        fs::write(&path, "WINE REGISTRY Version 2\n").unwrap();
        assert_eq!(
            read_registry(&path).as_deref(),
            Ok("WINE REGISTRY Version 2\n")
        );
        File::create(&path)
            .unwrap()
            .set_len(MAX_REGISTRY_BYTES + 1)
            .unwrap();
        assert_eq!(read_registry(&path), Err("registry_file_too_large"));
        assert_eq!(
            read_registry(folder.path()),
            Err("registry_file_unreadable")
        );
    }

    #[test]
    fn a_value_written_otherwise_is_not_taken_for_the_wanted_one() {
        let registry = "[Software\\\\SampleMaker\\\\SampleGame] 1\n\"Install folder\"=\"C:\\\\Games\\\\Game\"\n\"Type\"=dword:1\n\"Kind\"=\"x\" trailing\n";
        let found = key_values(registry, r"Software\SampleMaker\SampleGame");
        assert_eq!(
            found,
            [(
                "Install folder".to_owned(),
                RegistryData::Text(r"C:\Games\Game".to_owned())
            )]
        );
        let wanted = values(&information(), r"C:\Games\Game\".to_owned());
        assert_eq!(values_to_write(&wanted, &found).len(), 2);
    }

    #[test]
    fn names_a_folder_as_wine_does_from_its_drives() {
        let drives = |drives: Vec<(&'static str, char)>| {
            move |folder: &Path| {
                drives
                    .iter()
                    .find(|(path, _)| Path::new(path) == folder)
                    .map(|(_, letter)| *letter)
            }
        };
        let folder = Path::new("/home/player/My Works/見本 作品");
        assert_eq!(
            dos_path(folder, drives(vec![("/", 'z')])),
            Ok(r"Z:\home\player\My Works\見本 作品\".to_owned())
        );
        assert_eq!(
            dos_path(
                folder,
                drives(vec![("/", 'z'), ("/home/player/My Works", 'd')])
            ),
            Ok(r"D:\見本 作品\".to_owned())
        );
        assert_eq!(
            dos_path(
                folder,
                drives(vec![
                    ("/home/player/My Works/見本 作品", 'e'),
                    ("/home/player/My Works", 'd')
                ])
            ),
            Ok(r"E:\".to_owned())
        );
        assert_eq!(
            dos_path(folder, drives(vec![("/home/elsewhere", 'd')])),
            Err("no_drive_maps_folder")
        );
        assert_eq!(
            dos_path(Path::new("/games/a:b"), drives(vec![("/", 'z')])),
            Err("folder_name_not_windows")
        );
        assert_eq!(
            dos_path(Path::new("/games/a\nb"), drives(vec![("/", 'z')])),
            Err("folder_name_not_windows")
        );
    }

    #[test]
    fn reads_the_drives_of_a_prefix_or_takes_wines_own_for_a_new_one() {
        let root = canonical_tempdir();
        let games = root.path().join("games");
        let folder = games.join("見本 作品");
        fs::create_dir_all(&folder).unwrap();
        let prefix = root.path().join("prefix");
        let expected_z = format!("Z:{}\\", folder.to_str().unwrap().replace('/', "\\"));

        assert_eq!(windows_folder(&prefix, &folder), Ok(expected_z.clone()));

        let devices = prefix.join("dosdevices");
        fs::create_dir_all(prefix.join("drive_c")).unwrap();
        fs::create_dir_all(&devices).unwrap();
        std::os::unix::fs::symlink("../drive_c", devices.join("c:")).unwrap();
        assert_eq!(
            windows_folder(&prefix, &folder),
            Err("no_drive_maps_folder")
        );
        std::os::unix::fs::symlink("/", devices.join("z:")).unwrap();
        assert_eq!(windows_folder(&prefix, &folder), Ok(expected_z));
        std::os::unix::fs::symlink(&games, devices.join("n:")).unwrap();
        std::os::unix::fs::symlink(&games, devices.join("m:")).unwrap();
        assert_eq!(
            windows_folder(&prefix, &folder),
            Ok(r"M:\見本 作品\".to_owned())
        );
    }

    fn canonical_tempdir() -> CanonicalTempDir {
        let directory = tempdir().unwrap();
        let path = directory.path().canonicalize().unwrap();
        CanonicalTempDir {
            _directory: directory,
            path,
        }
    }

    struct CanonicalTempDir {
        _directory: tempfile::TempDir,
        path: PathBuf,
    }

    impl CanonicalTempDir {
        fn path(&self) -> &Path {
            &self.path
        }
    }

    /// A stand-in for Wine's loader that writes down each start, one
    /// argument a line, with the locale it got, and fails `reg` with
    /// `reg_exit`.
    fn fake_wine(folder: &Path, reg_exit: i32) -> (PathBuf, PathBuf) {
        let wine = folder.join("wine");
        let calls = folder.join("calls");
        let script = format!(
            "#!/bin/sh\nfor argument in \"$@\"; do printf '%s\\n' \"$argument\" >> '{calls}'; done\nprintf 'LANG=%s LC_ALL=%s WINEDEBUG=%s\\n--\\n' \"$LANG\" \"$LC_ALL\" \"$WINEDEBUG\" >> '{calls}'\n[ \"$1\" = reg ] && exit {reg_exit}\nexit 0\n",
            calls = calls.display()
        );
        write_program(&wine, &script);
        (wine, calls)
    }

    pub(crate) fn write_program(path: &Path, script: &str) {
        // Written by a shell, so no test's forked child holds it open for
        // writing when it starts.
        let written = Command::new("sh")
            .args(["-c", r#"printf '%s' "$1" > "$0" && chmod +x "$0""#])
            .arg(path)
            .arg(script)
            .status()
            .expect("sh");
        assert!(written.success());
    }

    pub(crate) fn starts(calls: &Path) -> Vec<Vec<String>> {
        fs::read_to_string(calls)
            .unwrap_or_default()
            .split("--\n")
            .filter(|start| !start.is_empty())
            .map(|start| start.lines().map(str::to_owned).collect())
            .collect()
    }

    #[test]
    fn adds_each_missing_value_through_wines_reg_and_nothing_once_they_are_there() {
        let root = canonical_tempdir();
        let folder = root.path().join("見本 作品");
        fs::create_dir(&folder).unwrap();
        let program = folder.join("Game.exe");
        let (wine, calls) = fake_wine(root.path(), 0);
        let wine = wine.to_str().unwrap();
        let prefix = root.path().join("prefix");
        let windows = format!("Z:{}\\", folder.to_str().unwrap().replace('/', "\\"));
        let locale = crate::wine_locale();
        let environment = format!("LANG={locale} LC_ALL={locale} WINEDEBUG=-all");

        assert_eq!(
            ensure(&information(), &program, wine, &prefix, REG_LIMIT),
            Ok(Ensured::Written(2))
        );
        assert_eq!(
            starts(&calls),
            [
                vec![
                    "reg",
                    "add",
                    r"HKCU\Software\SAMPLEMAKER\SAMPLEGAME",
                    "/v",
                    "Install folder",
                    "/t",
                    "REG_SZ",
                    "/d",
                    &windows,
                    "/f",
                    &environment,
                ],
                vec![
                    "reg",
                    "add",
                    r"HKCU\Software\SAMPLEMAKER\SAMPLEGAME",
                    "/v",
                    "Type",
                    "/t",
                    "REG_DWORD",
                    "/d",
                    "0",
                    "/f",
                    &environment,
                ],
            ]
        );

        fs::remove_file(&calls).unwrap();
        fs::create_dir(&prefix).unwrap();
        fs::write(
            prefix.join("user.reg"),
            format!(
                "WINE REGISTRY Version 2\n\n[Software\\\\SAMPLEMAKER\\\\SAMPLEGAME] 1\n\"Install folder\"=\"{}\"\n\"Type\"=dword:00000000\n",
                windows.replace('\\', "\\\\")
            ),
        )
        .unwrap();
        assert_eq!(
            ensure(&information(), &program, wine, &prefix, REG_LIMIT),
            Ok(Ensured::Present)
        );
        assert!(!calls.exists());
    }

    #[test]
    fn stops_at_the_first_value_wine_does_not_take() {
        let root = canonical_tempdir();
        let program = root.path().join("Game.exe");
        let (wine, calls) = fake_wine(root.path(), 1);
        assert_eq!(
            ensure(
                &information(),
                &program,
                wine.to_str().unwrap(),
                &root.path().join("prefix"),
                REG_LIMIT
            ),
            Err("wine_reg_failed exit_code=1".to_owned())
        );
        assert_eq!(starts(&calls).len(), 1);
    }

    #[test]
    fn gives_up_on_a_reg_that_does_not_end() {
        let root = canonical_tempdir();
        let wine = root.path().join("wine");
        write_program(&wine, "#!/bin/sh\nexec sleep 30\n");
        let started = Instant::now();
        assert_eq!(
            ensure(
                &information(),
                &root.path().join("Game.exe"),
                wine.to_str().unwrap(),
                &root.path().join("prefix"),
                Duration::from_millis(200)
            ),
            Err("wine_reg_timed_out".to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[test]
    fn one_time_limit_covers_all_the_values() {
        let root = canonical_tempdir();
        let wine = root.path().join("wine");
        write_program(&wine, "#!/bin/sh\nexec sleep 0.4\n");
        assert_eq!(
            ensure(
                &information(),
                &root.path().join("Game.exe"),
                wine.to_str().unwrap(),
                &root.path().join("prefix"),
                Duration::from_millis(600)
            ),
            Err("wine_reg_timed_out".to_owned())
        );
    }

    #[test]
    fn a_registry_write_wine_refuses_costs_one_reg_and_returns() {
        let root = canonical_tempdir();
        let folder = root.path().join("見本 作品");
        fs::create_dir(&folder).unwrap();
        let program = folder.join("Game.exe");
        fs::write(&program, "MZ").unwrap();
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(INFORMATION);
        fs::write(folder.join("Install.ifo"), bytes).unwrap();
        let (wine, calls) = fake_wine(root.path(), 1);

        crate::install_registry::ensure_in_wine(
            &program,
            wine.to_str().unwrap(),
            Some(&root.path().join("prefix")),
        );

        let starts = starts(&calls);
        assert_eq!(starts.len(), 1, "{starts:?}");
        assert_eq!(starts[0][..2], ["reg", "add"]);
    }
}

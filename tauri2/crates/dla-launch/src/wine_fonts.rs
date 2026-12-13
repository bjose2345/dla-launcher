//! Stand-ins for the Japanese fonts of Windows in the Wine a game runs in.
//!
//! Wine links the Japanese letters of Tahoma, the font of its message boxes,
//! to MS UI Gothic, and Japanese programs ask for MS Gothic, MS Mincho and
//! the others by name. Wine brings none of them, so their text is drawn as
//! empty squares. A value under `HKCU\Software\Wine\Fonts\Replacements`
//! names installed fonts to use in place of a font that is not installed.
//! Before each start the launcher adds the values that are missing. A value
//! already there stays as it is, and a failure costs the values, never the
//! start.

use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use crate::install_registry::{Ensured, same_name, wine};

const KEY: &str = r"Software\Wine\Fonts\Replacements";
/// The first start after Wine was updated also updates the prefix, which
/// takes some seconds.
const LIMIT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Style {
    Gothic,
    FixedGothic,
    Mincho,
    FixedMincho,
}

/// Each font under every name Windows gives it: English, and Japanese where
/// that differs.
const WANTED: [(&str, Style); 14] = [
    ("MS UI Gothic", Style::Gothic),
    ("MS Gothic", Style::FixedGothic),
    ("ＭＳ ゴシック", Style::FixedGothic),
    ("MS PGothic", Style::Gothic),
    ("ＭＳ Ｐゴシック", Style::Gothic),
    ("MS Mincho", Style::FixedMincho),
    ("ＭＳ 明朝", Style::FixedMincho),
    ("MS PMincho", Style::Mincho),
    ("ＭＳ Ｐ明朝", Style::Mincho),
    ("Meiryo", Style::Gothic),
    ("メイリオ", Style::Gothic),
    ("Meiryo UI", Style::Gothic),
    ("Yu Gothic", Style::Gothic),
    ("游ゴシック", Style::Gothic),
];

// Wine takes the first font of a value's list that is installed, and passes
// over a value none of whose fonts is. The lists name the Japanese fonts of
// the common Linux packages, the closest in shape first.
const GOTHIC: [&str; 5] = [
    "IPAPGothic",
    "Noto Sans CJK JP",
    "IPAexGothic",
    "VL PGothic",
    "Droid Sans Fallback",
];
const FIXED_GOTHIC: [&str; 3] = ["IPAGothic", "Noto Sans Mono CJK JP", "VL Gothic"];
const MINCHO: [&str; 3] = ["IPAPMincho", "Noto Serif CJK JP", "IPAexMincho"];
const FIXED_MINCHO: [&str; 3] = ["IPAMincho", "IPAexMincho", "Noto Serif CJK JP"];

impl Style {
    /// Fonts of the same kind first, then gothic ones of the same width,
    /// then any gothic: other letters still beat empty squares.
    fn fonts(self) -> Vec<&'static str> {
        match self {
            Self::Gothic => GOTHIC.to_vec(),
            Self::FixedGothic => [&FIXED_GOTHIC[..], &GOTHIC].concat(),
            Self::Mincho => [&MINCHO[..], &GOTHIC].concat(),
            Self::FixedMincho => [&FIXED_MINCHO[..], &FIXED_GOTHIC, &GOTHIC].concat(),
        }
    }
}

/// Before a Windows game starts through Wine: the values go into `prefix`,
/// the Wine the game runs in, through the loader that starts it.
pub(crate) fn ensure_in_wine(wine: &str, prefix: Option<&Path>) {
    let started = Instant::now();
    let result = if crate::program_found(wine) {
        prefix
            .ok_or_else(|| "no_wine_prefix".to_owned())
            .and_then(|prefix| ensure(wine, prefix, LIMIT))
    } else {
        Err("wine_not_found".to_owned())
    };
    let elapsed_ms = started.elapsed().as_millis();
    match result {
        Ok(Ensured::Present) => log::debug!(
            target: "dla::launch",
            "event=wine_fonts_present elapsed_ms={elapsed_ms}"
        ),
        Ok(Ensured::Written(values)) => log::info!(
            target: "dla::launch",
            "event=wine_fonts_written values={values} elapsed_ms={elapsed_ms}"
        ),
        Err(reason) => log::warn!(
            target: "dla::launch",
            "event=wine_fonts_not_written reason={reason} elapsed_ms={elapsed_ms}"
        ),
    }
}

/// Reads the prefix's registry text first, so a start whose values are all
/// there runs no Wine process. A prefix without that text is left alone:
/// the game's start makes the prefix, and the next start adds the values.
fn ensure(wine: &str, prefix: &Path, limit: Duration) -> Result<Ensured, String> {
    let deadline = Instant::now() + limit;
    let registry = wine::read_registry(&prefix.join("user.reg"))?;
    let found = wine::key_value_names(&registry, KEY);
    let missing: Vec<_> = WANTED
        .into_iter()
        .filter(|(name, _)| !found.iter().any(|there| same_name(there, name)))
        .collect();
    if missing.is_empty() {
        return Ok(Ensured::Present);
    }
    // Wine opens a file only by a name it can give it; every prefix has its
    // own temporary folder on C:.
    let folder = prefix.join("drive_c").join("windows").join("temp");
    let name = format!("dla-launcher-fonts-{}.reg", std::process::id());
    let windows = format!("{}{name}", wine::windows_folder(prefix, &folder)?);
    let file = folder.join(name);
    fs::write(&file, registry_file(&missing))
        .map_err(|error| format!("registry_file_not_written error={error}"))?;
    let mut import = wine::reg(wine);
    import.arg("import").arg(windows);
    let imported = wine::run(import, deadline);
    let _ = fs::remove_file(&file);
    imported.map(|()| Ensured::Written(missing.len()))
}

/// A registry file as `reg import` reads it: UTF-16 after its byte order
/// mark, each value a list of strings (`hex(7)`, `REG_MULTI_SZ`). Names are
/// written as they are: none holds `"` or `\`.
fn registry_file(values: &[(&str, Style)]) -> Vec<u8> {
    let mut text =
        format!("Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\{KEY}]\r\n");
    for (name, style) in values {
        let list: String = style
            .fonts()
            .into_iter()
            .flat_map(|font| [font, "\0"])
            .chain(["\0"])
            .collect();
        let bytes: Vec<String> = utf16(&list).map(|byte| format!("{byte:02x}")).collect();
        text.push_str(&format!("\"{name}\"=hex(7):{}\r\n", bytes.join(",")));
    }
    [0xff, 0xfe].into_iter().chain(utf16(&text)).collect()
}

fn utf16(text: &str) -> impl Iterator<Item = u8> + '_ {
    text.encode_utf16().flat_map(u16::to_le_bytes)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use tempfile::{TempDir, tempdir};

    use super::*;
    use crate::install_registry::wine::tests::{starts, write_program};

    /// A prefix as Wine makes it, as far as the launcher looks: the registry
    /// text, C: on `drive_c` and its temporary folder.
    fn prefix(user_reg: Option<&str>) -> (TempDir, PathBuf) {
        let root = tempdir().unwrap();
        let prefix = root.path().join("prefix");
        fs::create_dir_all(prefix.join("drive_c/windows/temp")).unwrap();
        fs::create_dir(prefix.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
        if let Some(text) = user_reg {
            fs::write(prefix.join("user.reg"), text).unwrap();
        }
        (root, prefix)
    }

    /// A stand-in for Wine's loader that writes down each start, one
    /// argument a line, with the locale it got, keeps a copy of the file it
    /// was given to import and ends with `exit`.
    fn fake_wine(root: &Path, prefix: &Path, exit: i32) -> (PathBuf, PathBuf, PathBuf) {
        let wine = root.join("wine");
        let calls = root.join("calls");
        let imported = root.join("imported.reg");
        let script = format!(
            "#!/bin/sh\nfor argument in \"$@\"; do printf '%s\\n' \"$argument\" >> '{calls}'; done\nprintf 'LANG=%s LC_ALL=%s WINEDEBUG=%s\\n--\\n' \"$LANG\" \"$LC_ALL\" \"$WINEDEBUG\" >> '{calls}'\ncp '{temp}'/*.reg '{imported}'\nexit {exit}\n",
            calls = calls.display(),
            temp = prefix.join("drive_c/windows/temp").display(),
            imported = imported.display(),
        );
        write_program(&wine, &script);
        (wine, calls, imported)
    }

    fn text_of(file: &[u8]) -> String {
        decoded(file.strip_prefix(&[0xff, 0xfe]).expect("byte order mark"))
    }

    fn decoded(bytes: &[u8]) -> String {
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|unit| u16::from_le_bytes(*unit))
            .collect();
        String::from_utf16(&units).unwrap()
    }

    /// The value names of a registry file's value lines, and each one's
    /// list of fonts.
    fn imported_values(file: &[u8]) -> Vec<(String, Vec<String>)> {
        text_of(file)
            .lines()
            .filter_map(|line| {
                let (name, hex) = line.strip_prefix('"')?.split_once("\"=hex(7):")?;
                let bytes: Vec<u8> = hex
                    .split(',')
                    .map(|byte| u8::from_str_radix(byte, 16).unwrap())
                    .collect();
                let fonts = decoded(&bytes)
                    .strip_suffix("\0\0")
                    .expect("a list ends in two NULs")
                    .split('\0')
                    .map(str::to_owned)
                    .collect();
                Some((name.to_owned(), fonts))
            })
            .collect()
    }

    /// Values made by hand, as Wine writes them: six of the fonts, one name
    /// in other letter case, values of four kinds, and a name only in a key
    /// below.
    const BY_HAND: &str = r#"WINE REGISTRY Version 2
;; All keys relative to \\User\\S-1-5-21-0-0-0-1000

#arch=win32

[Software\\Wine\\Fonts\\Replacements] 1794609841
#time=1dd73c07a56792a
"Meiryo"="IPAPGothic"
"ms gothic"="IPAPGothic"
"MS PGothic"=str(2):"IPAPGothic"
"\x30e1\x30a4\x30ea\x30aa"="IPAPGothic"
"\xff2d\xff33 \x30b4\x30b7\x30c3\x30af"=dword:00000001
"\xff2d\xff33 \xff30\x30b4\x30b7\x30c3\x30af"=str(7):"IPAPGothic\0"

[Software\\Wine\\Fonts\\Replacements\\Other] 1794609841
"MS UI Gothic"="IPAPGothic"
"#;

    #[test]
    fn writes_each_font_with_its_stand_ins_as_reg_import_reads_them() {
        let file = registry_file(&[
            ("MS UI Gothic", Style::Gothic),
            ("ＭＳ 明朝", Style::FixedMincho),
        ]);

        assert_eq!(file[..2], [0xff, 0xfe]);
        let text = text_of(&file);
        let lines: Vec<&str> = text.split("\r\n").collect();
        assert_eq!(
            lines[..3],
            [
                "Windows Registry Editor Version 5.00",
                "",
                r"[HKEY_CURRENT_USER\Software\Wine\Fonts\Replacements]",
            ]
        );
        assert!(lines[3].starts_with(r#""MS UI Gothic"=hex(7):49,00,50,00,41,00,50,00,"#));
        assert!(lines[3].ends_with(",63,00,6b,00,00,00,00,00"));
        assert!(lines[4].starts_with(r#""ＭＳ 明朝"=hex(7):"#));
        assert_eq!(lines[5..], [""]);
        assert_eq!(
            imported_values(&file),
            [
                (
                    "MS UI Gothic".to_owned(),
                    texts(&[
                        "IPAPGothic",
                        "Noto Sans CJK JP",
                        "IPAexGothic",
                        "VL PGothic",
                        "Droid Sans Fallback",
                    ])
                ),
                (
                    "ＭＳ 明朝".to_owned(),
                    texts(&[
                        "IPAMincho",
                        "IPAexMincho",
                        "Noto Serif CJK JP",
                        "IPAGothic",
                        "Noto Sans Mono CJK JP",
                        "VL Gothic",
                        "IPAPGothic",
                        "Noto Sans CJK JP",
                        "IPAexGothic",
                        "VL PGothic",
                        "Droid Sans Fallback",
                    ])
                ),
            ]
        );
    }

    fn texts(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn every_name_and_font_can_be_written_as_it_is_and_each_list_names_a_font_once() {
        for (name, style) in WANTED {
            let fonts = style.fonts();
            for text in fonts.iter().chain([&name]) {
                assert!(
                    !text.is_empty()
                        && !text.contains(['"', '\\'])
                        && !text.chars().any(char::is_control),
                    "{text:?}"
                );
            }
            let mut distinct = fonts.clone();
            distinct.sort_unstable();
            distinct.dedup();
            assert_eq!(distinct.len(), fonts.len(), "{name}");
            assert_eq!(
                WANTED
                    .iter()
                    .filter(|(other, _)| same_name(other, name))
                    .count(),
                1,
                "{name}"
            );
        }
    }

    #[test]
    fn adds_only_the_fonts_that_are_missing_and_runs_no_wine_once_all_are_there() {
        let (root, prefix) = prefix(Some(BY_HAND));
        let (wine, calls, imported) = fake_wine(root.path(), &prefix, 0);
        let wine = wine.to_str().unwrap();
        let locale = crate::wine_locale();

        assert_eq!(ensure(wine, &prefix, LIMIT), Ok(Ensured::Written(8)));
        assert_eq!(
            starts(&calls),
            [vec![
                "reg".to_owned(),
                "import".to_owned(),
                format!(
                    r"C:\windows\temp\dla-launcher-fonts-{}.reg",
                    std::process::id()
                ),
                format!("LANG={locale} LC_ALL={locale} WINEDEBUG=-all"),
            ]]
        );
        let names: Vec<String> = imported_values(&fs::read(&imported).unwrap())
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(
            names,
            [
                "MS UI Gothic",
                "MS Mincho",
                "ＭＳ 明朝",
                "MS PMincho",
                "ＭＳ Ｐ明朝",
                "Meiryo UI",
                "Yu Gothic",
                "游ゴシック",
            ]
        );
        assert_eq!(
            fs::read_dir(prefix.join("drive_c/windows/temp"))
                .unwrap()
                .count(),
            0
        );

        fs::remove_file(&calls).unwrap();
        let all = WANTED
            .iter()
            .enumerate()
            .map(|(index, (name, _))| {
                let escaped: String = name
                    .encode_utf16()
                    .map(|unit| match char::from_u32(u32::from(unit)) {
                        Some(letter) if letter.is_ascii() => letter.to_string(),
                        _ => format!(r"\x{unit:04x}"),
                    })
                    .collect();
                format!("\"{escaped}\"=dword:{index:08x}\n")
            })
            .collect::<String>();
        fs::write(
            prefix.join("user.reg"),
            format!(
                "WINE REGISTRY Version 2\n\n[Software\\\\Wine\\\\Fonts\\\\Replacements] 1\n{all}"
            ),
        )
        .unwrap();
        assert_eq!(ensure(wine, &prefix, LIMIT), Ok(Ensured::Present));
        assert!(!calls.exists());
    }

    #[test]
    fn leaves_a_prefix_without_its_registry_text_alone() {
        let (root, prefix) = prefix(None);
        let (wine, calls, _) = fake_wine(root.path(), &prefix, 0);
        assert_eq!(
            ensure(wine.to_str().unwrap(), &prefix, LIMIT),
            Err("registry_file_missing".to_owned())
        );
        assert!(!calls.exists());
    }

    #[test]
    fn an_import_wine_refuses_or_does_not_end_costs_the_fonts_and_leaves_no_file() {
        let (root, prefix) = prefix(Some(BY_HAND));
        let (wine, calls, _) = fake_wine(root.path(), &prefix, 1);
        assert_eq!(
            ensure(wine.to_str().unwrap(), &prefix, LIMIT),
            Err("wine_reg_failed exit_code=1".to_owned())
        );
        assert_eq!(starts(&calls).len(), 1);
        let temp = prefix.join("drive_c/windows/temp");
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 0);

        let endless = root.path().join("endless");
        write_program(&endless, "#!/bin/sh\nexec sleep 30\n");
        let started = Instant::now();
        assert_eq!(
            ensure(
                endless.to_str().unwrap(),
                &prefix,
                Duration::from_millis(200)
            ),
            Err("wine_reg_timed_out".to_owned())
        );
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(fs::read_dir(&temp).unwrap().count(), 0);
    }

    #[test]
    fn a_start_without_wine_or_a_prefix_runs_nothing() {
        let (root, prefix) = prefix(Some(BY_HAND));
        let (wine, calls, _) = fake_wine(root.path(), &prefix, 0);
        ensure_in_wine(wine.to_str().unwrap(), None);
        ensure_in_wine(root.path().join("missing").to_str().unwrap(), Some(&prefix));
        assert!(!calls.exists());
    }
}

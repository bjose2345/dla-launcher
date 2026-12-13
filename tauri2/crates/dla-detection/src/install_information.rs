use dla_domain::{installation::RelativePath, package::PackageLaunchCandidate};
use encoding_rs::SHIFT_JIS;

use crate::package::named_program;

/// The install information file's name, compared without regard to ASCII
/// case.
pub const INSTALL_INFORMATION_FILE: &str = "install.ifo";
/// The samples are 2 and 3 KB; the file list in them is what grows with a
/// game, and this leaves room for thousands of files.
pub const MAX_INSTALL_INFORMATION_BYTES: u64 = 256 * 1024;
const MARKER: &str = "#インストール情報ファイル ver.";
/// The only version seen. Another version may give these settings another
/// meaning, so it is not read.
const VERSION: &str = "1.00";
const MAX_KEY_CHARS: usize = 64;
const MAX_VALUE_NAME_CHARS: usize = 64;
const MAX_INSTALL_TYPE: u32 = 255;
/// Windows' classic path limit.
const MAX_EXECUTE_FILE_CHARS: usize = 260;
/// Roots under `HKCU\Software` that Windows, Wine or other programs read,
/// compared in upper case: shell classes, Microsoft's and Wine's own
/// settings, policies, the 32-bit view, default programs (`Clients`,
/// `RegisteredApplications`), the low-integrity area (`AppDataLow`), ODBC
/// data sources and drivers, and the layers and drivers of the graphics
/// loaders (`Khronos`).
const RESERVED_ROOTS: [&str; 10] = [
    "CLASSES",
    "MICROSOFT",
    "POLICIES",
    "WOW6432NODE",
    "WINE",
    "REGISTEREDAPPLICATIONS",
    "CLIENTS",
    "APPDATALOW",
    "ODBC",
    "KHRONOS",
];

/// What a setup's install information file says: the registry key it
/// writes the installed folder under, an install type when the file names
/// both its value and a small number for it, and the program to start.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallInformation {
    pub root: String,
    pub key: String,
    pub folder_value: String,
    pub install_type: Option<(String, u32)>,
    /// A path below the file's own folder, with `/` between folders.
    pub execute_file: Option<String>,
}

#[derive(Default)]
struct Settings {
    root: Option<String>,
    key: Option<String>,
    folder_value: Option<String>,
    type_value: Option<String>,
    install_type: Option<String>,
    execute_file: Option<String>,
}

impl Settings {
    fn slot(&mut self, name: &str) -> Option<&mut Option<String>> {
        match name.to_ascii_lowercase().as_str() {
            "$registryroot" => Some(&mut self.root),
            "$registrykey" => Some(&mut self.key),
            "$registryinstalldirvalue" => Some(&mut self.folder_value),
            "$registryinstalltypevalue" => Some(&mut self.type_value),
            "$installtype" => Some(&mut self.install_type),
            "$executefile" => Some(&mut self.execute_file),
            _ => None,
        }
    }
}

/// Reads an install information file. It comes from an archive and names a
/// registry key, so only the six settings below are read, each once, and
/// only values of a closed shape are accepted. The file list between
/// `&start` and `&end` and every other setting are ignored. A file whose
/// registry settings are refused is refused whole; an unusable install
/// type or start program is left out.
pub fn parse_install_information(bytes: &[u8]) -> Result<InstallInformation, &'static str> {
    if bytes.len() as u64 > MAX_INSTALL_INFORMATION_BYTES {
        return Err("too_large");
    }
    let (text, had_errors) = SHIFT_JIS.decode_without_bom_handling(bytes);
    if had_errors {
        return Err("not_shift_jis");
    }
    let mut lines = text.lines();
    let version = lines
        .next()
        .and_then(|line| line.strip_prefix(MARKER))
        .ok_or("not_install_information")?;
    if version.trim() != VERSION {
        return Err("unknown_version");
    }
    let mut settings = Settings::default();
    let mut listing = false;
    for line in lines {
        let line = line.trim();
        if line.eq_ignore_ascii_case("&start") {
            listing = true;
        } else if line.eq_ignore_ascii_case("&end") {
            listing = false;
        } else if !listing
            && line.starts_with('$')
            && let Some((name, value)) = line.split_once('=')
            && let Some(slot) = settings.slot(name.trim_end())
            && slot.replace(value.trim().to_owned()).is_some()
        {
            return Err("repeated_setting");
        }
    }
    let root = settings
        .root
        .as_deref()
        .and_then(key_name)
        .ok_or("invalid_root")?;
    let upper = root.to_uppercase();
    if RESERVED_ROOTS.contains(&upper.as_str()) {
        return Err("reserved_root");
    }
    let key = settings
        .key
        .as_deref()
        .and_then(key_name)
        .ok_or("invalid_key")?;
    let folder_value = settings
        .folder_value
        .as_deref()
        .and_then(value_name)
        .ok_or("invalid_folder_value")?;
    let install_type = settings
        .type_value
        .as_deref()
        .and_then(value_name)
        .filter(|name| name.to_uppercase() != folder_value.to_uppercase())
        .zip(settings.install_type.as_deref().and_then(install_type));
    Ok(InstallInformation {
        root: root.to_owned(),
        key: key.to_owned(),
        folder_value: folder_value.to_owned(),
        install_type: install_type.map(|(name, number)| (name.to_owned(), number)),
        execute_file: settings.execute_file.as_deref().and_then(execute_file),
    })
}

/// The start program of a package installed as its files, named by the
/// install information file that lies directly in its content root
/// (`folder`): the file must be accepted whole and name a program that is
/// exactly one of `files`, compared without regard to case, and is a
/// Windows program with no helper's name. Otherwise the reason why not.
pub fn install_information_start<'a>(
    bytes: &[u8],
    folder: Option<&RelativePath>,
    files: impl IntoIterator<Item = &'a RelativePath>,
) -> Result<PackageLaunchCandidate, &'static str> {
    let information = parse_install_information(bytes)?;
    let name = information
        .execute_file
        .as_deref()
        .ok_or("no_start_program_named")?;
    named_program(
        name,
        folder.map(RelativePath::as_str),
        files,
        "install_information_execute_file",
    )
    .ok_or("start_program_not_found")
}

/// One segment of a registry path.
fn key_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_KEY_CHARS
        && !name.chars().all(|letter| letter == '.')
        && !name
            .chars()
            .any(|letter| letter.is_control() || matches!(letter, '\\' | '/' | '"')))
    .then_some(name)
}

/// A value's name. One that starts like an option of Wine's `reg` is
/// refused, so it can never be read as one.
fn value_name(name: &str) -> Option<&str> {
    let name = name.trim();
    (!name.is_empty()
        && name.chars().count() <= MAX_VALUE_NAME_CHARS
        && !name.starts_with(['/', '-'])
        && !name.chars().any(char::is_control))
    .then_some(name)
}

fn install_type(number: &str) -> Option<u32> {
    let number = number.trim();
    if number.is_empty() || number.len() > 3 || !number.bytes().all(|digit| digit.is_ascii_digit())
    {
        return None;
    }
    number
        .parse()
        .ok()
        .filter(|number| *number <= MAX_INSTALL_TYPE)
}

/// A path below the file's own folder: `\` or `/` between folders, no
/// drive, no leading separator, no empty, `.` or `..` folder, and no
/// letter Windows refuses in a name.
fn execute_file(path: &str) -> Option<String> {
    let path = path.trim();
    if path.is_empty()
        || path.chars().count() > MAX_EXECUTE_FILE_CHARS
        || path.chars().any(|letter| {
            letter.is_control() || matches!(letter, ':' | '"' | '*' | '?' | '<' | '>' | '|')
        })
    {
        return None;
    }
    let segments = path.split(['\\', '/']).collect::<Vec<_>>();
    segments
        .iter()
        .all(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
        .then(|| segments.join("/"))
}

#[cfg(test)]
mod tests {
    use dla_domain::installation::{InferenceConfidence, InstallationPlatform, LaunchActionKind};

    use super::*;

    fn shift_jis(text: &str) -> Vec<u8> {
        let (bytes, _, unmappable) = SHIFT_JIS.encode(text);
        assert!(!unmappable, "{text}");
        bytes.into_owned()
    }

    /// The shape of a file beside an Inno Setup program, retyped with other
    /// names.
    const INNO_SHAPE: &str = "#インストール情報ファイル ver. 1.00\r\n# 見本の作品\r\n\r\n#ゲームタイトル\r\n$GameTitle = 見本の作品\r\n\r\n#インストール先フォルダ\r\n$InstallDir = \r\n\r\n$InstallSubDir = SampleGame\r\n$ExecuteFile = SampleGame.exe\r\n$ExecuteCommand = SampleGame.exe\r\n$UninstallCommand =\r\n$StartMenuDir = 見本メーカー\r\n$RegistryKey = SAMPLEGAME\r\n$RegistryRoot = SAMPLEMAKER\r\n$RegistryInstallDirValue = Install folder\r\n$RegistryInstallTypeValue = Type\r\n$InstallTypeCount = 1\r\n$InstallTypeName = 完全\r\n$InstallRequire = 4000\r\n$InstallType = 0\r\n$AllowAllUser = false\r\n&start\r\n#メイン\r\n\tSampleGame.exe\r\n\tinstall.ifo\r\n\tdata\\a.pak\r\n&end\r\n";

    /// The shape of a file beside a maker's own setup program, retyped with
    /// other names: its own install folder, DirectX and an outside command.
    const MAKER_SHAPE: &str = "#インストール情報ファイル ver. 1.00\n# 別の見本\n\n$GameTitle = 別の見本\n$InstallDir = OTHERMAKER\n$InstallSubDir = Other\n$ExecuteFile = Other.exe\n$RegistryKey = OTHER_GAME\n$RegistryRoot = OTHERMAKER\n$RegistryInstallDirValue = Install folder\n$RegistryInstallTypeValue = Type\n$InstallType = 2\n$AllowAllUser = false\n$NumberOfDisc = 1\n$ChangeDiscMessage = 「%s」を入れてください\n#$RedundantFileName = dummy.chk\n$DxSetup = DirectX9\\dxsetup.exe\n$cmd = directx9\\dxsetup.exe,DirectX,false\n&start\n\tOther.exe\n\tdata\\BGM.pak\n&end\n";

    fn with(text: &str, line: &str, replacement: &str) -> Vec<u8> {
        assert!(text.contains(line), "{line}");
        shift_jis(&text.replacen(line, replacement, 1))
    }

    fn parse(bytes: &[u8]) -> Result<InstallInformation, &'static str> {
        parse_install_information(bytes)
    }

    #[test]
    fn reads_the_settings_of_both_known_shapes() {
        assert_eq!(
            parse(&shift_jis(INNO_SHAPE)),
            Ok(InstallInformation {
                root: "SAMPLEMAKER".to_owned(),
                key: "SAMPLEGAME".to_owned(),
                folder_value: "Install folder".to_owned(),
                install_type: Some(("Type".to_owned(), 0)),
                execute_file: Some("SampleGame.exe".to_owned()),
            })
        );
        assert_eq!(
            parse(&shift_jis(MAKER_SHAPE)),
            Ok(InstallInformation {
                root: "OTHERMAKER".to_owned(),
                key: "OTHER_GAME".to_owned(),
                folder_value: "Install folder".to_owned(),
                install_type: Some(("Type".to_owned(), 2)),
                execute_file: Some("Other.exe".to_owned()),
            })
        );
    }

    #[test]
    fn reads_lf_and_crlf_lines_and_spaces_around_the_equals_sign() {
        let lf = INNO_SHAPE.replace("\r\n", "\n");
        assert_eq!(
            parse(&shift_jis(&lf)).map(|information| information.root),
            Ok("SAMPLEMAKER".to_owned())
        );
        for line in [
            "$RegistryRoot=SAMPLEMAKER",
            "$RegistryRoot   =   SAMPLEMAKER   ",
            "$registryroot = SAMPLEMAKER",
            "  $RegistryRoot\t=\tSAMPLEMAKER",
            "$RegistryRoot\u{3000}=\u{3000}SAMPLEMAKER",
        ] {
            assert_eq!(
                parse(&with(INNO_SHAPE, "$RegistryRoot = SAMPLEMAKER", line))
                    .map(|information| information.root),
                Ok("SAMPLEMAKER".to_owned()),
                "{line:?}"
            );
        }
    }

    #[test]
    fn refuses_a_file_without_a_required_setting() {
        for (line, reason) in [
            ("$RegistryRoot = SAMPLEMAKER", "invalid_root"),
            ("$RegistryKey = SAMPLEGAME", "invalid_key"),
            (
                "$RegistryInstallDirValue = Install folder",
                "invalid_folder_value",
            ),
        ] {
            assert_eq!(parse(&with(INNO_SHAPE, line, "")), Err(reason), "{line}");
            let empty = format!("{} =", line.split_once(" =").unwrap().0);
            assert_eq!(
                parse(&with(INNO_SHAPE, line, &empty)),
                Err(reason),
                "{empty}"
            );
        }
    }

    #[test]
    fn refuses_a_reserved_root_in_any_case() {
        for root in [
            "Microsoft",
            "MICROSOFT",
            "classes",
            "Policies",
            "Wow6432Node",
            "wine",
            "RegisteredApplications",
            "Clients",
            "AppDataLow",
            "ODBC",
            "Khronos",
            " Wine ",
        ] {
            assert_eq!(
                parse(&with(
                    INNO_SHAPE,
                    "$RegistryRoot = SAMPLEMAKER",
                    &format!("$RegistryRoot = {root}")
                )),
                Err("reserved_root"),
                "{root:?}"
            );
        }
    }

    #[test]
    fn a_root_or_key_is_one_registry_path_segment() {
        for name in [
            r"Maker\Sub",
            "Maker/Sub",
            r"\Maker",
            "Ma\u{1}ker",
            "Ma\u{7f}ker",
            "Ma\"ker",
            ".",
            "..",
            &"M".repeat(MAX_KEY_CHARS + 1),
        ] {
            assert_eq!(
                parse(&with(
                    INNO_SHAPE,
                    "$RegistryRoot = SAMPLEMAKER",
                    &format!("$RegistryRoot = {name}")
                )),
                Err("invalid_root"),
                "{name:?}"
            );
            assert_eq!(
                parse(&with(
                    INNO_SHAPE,
                    "$RegistryKey = SAMPLEGAME",
                    &format!("$RegistryKey = {name}")
                )),
                Err("invalid_key"),
                "{name:?}"
            );
        }
        let long = "M".repeat(MAX_KEY_CHARS);
        assert_eq!(
            parse(&with(
                INNO_SHAPE,
                "$RegistryRoot = SAMPLEMAKER",
                &format!("$RegistryRoot = {long}")
            ))
            .map(|information| information.root),
            Ok(long)
        );
        assert_eq!(
            parse(&with(
                INNO_SHAPE,
                "$RegistryRoot = SAMPLEMAKER",
                "$RegistryRoot = 見本メーカー"
            ))
            .map(|information| information.root),
            Ok("見本メーカー".to_owned())
        );
    }

    #[test]
    fn refuses_a_folder_value_name_that_is_empty_or_not_plain() {
        for name in [
            "",
            "   ",
            "Install\u{8}folder",
            "/f",
            "-v",
            &"n".repeat(MAX_VALUE_NAME_CHARS + 1),
        ] {
            assert_eq!(
                parse(&with(
                    INNO_SHAPE,
                    "$RegistryInstallDirValue = Install folder",
                    &format!("$RegistryInstallDirValue = {name}")
                )),
                Err("invalid_folder_value"),
                "{name:?}"
            );
        }
    }

    #[test]
    fn refuses_a_file_that_is_not_install_information_of_version_one() {
        let first = "#インストール情報ファイル ver. 1.00";
        for replacement in [
            "#インストール情報ファイル ver. 2.00",
            "#インストール情報ファイル ver. 1.00 beta",
            "#インストール情報ファイル",
            "インストール情報ファイル ver. 1.00",
            "# 見本の作品",
            "",
        ] {
            assert!(
                parse(&with(INNO_SHAPE, first, replacement)).is_err(),
                "{replacement:?}"
            );
        }
        assert_eq!(
            parse(&shift_jis(&format!("\r\n{INNO_SHAPE}"))),
            Err("not_install_information")
        );
        assert_eq!(
            parse(&with(
                INNO_SHAPE,
                first,
                "#インストール情報ファイル ver.1.00"
            ))
            .map(|information| information.key),
            Ok("SAMPLEGAME".to_owned())
        );
        // The same text saved as UTF-8 is not Shift-JIS.
        assert!(parse(INNO_SHAPE.as_bytes()).is_err());
        assert_eq!(parse(&[0x82, 0xa0, 0x82]), Err("not_shift_jis"));
        let mut large = shift_jis(INNO_SHAPE);
        large.resize(MAX_INSTALL_INFORMATION_BYTES as usize + 1, b' ');
        assert_eq!(parse(&large), Err("too_large"));
    }

    #[test]
    fn writes_the_install_type_only_when_it_is_a_small_number_with_a_value_name() {
        let install_type = |line: &str, replacement: &str| {
            parse(&with(INNO_SHAPE, line, replacement))
                .expect("the folder is still written")
                .install_type
        };
        for number in ["-1", "256", "99999999999", "0x1", "1.0", "+1", "", "一"] {
            assert_eq!(
                install_type("$InstallType = 0", &format!("$InstallType = {number}")),
                None,
                "{number:?}"
            );
        }
        assert_eq!(
            install_type("$InstallType = 0", "$InstallType = 255"),
            Some(("Type".to_owned(), 255))
        );
        assert_eq!(install_type("$InstallType = 0", ""), None);
        assert_eq!(install_type("$RegistryInstallTypeValue = Type", ""), None);
        assert_eq!(
            install_type(
                "$RegistryInstallTypeValue = Type",
                "$RegistryInstallTypeValue = install FOLDER"
            ),
            None
        );
        assert_eq!(
            install_type(
                "$RegistryInstallTypeValue = Type",
                "$RegistryInstallTypeValue = /d"
            ),
            None
        );
    }

    #[test]
    fn ignores_the_file_list_and_refuses_a_setting_given_twice() {
        let listed = INNO_SHAPE.replace(
            "\tdata\\a.pak\r\n",
            "\tdata\\a.pak\r\n$RegistryRoot = Microsoft\r\n$ExecuteFile = other.exe\r\n",
        );
        assert_eq!(
            parse(&shift_jis(&listed))
                .map(|information| (information.root, information.execute_file)),
            Ok(("SAMPLEMAKER".to_owned(), Some("SampleGame.exe".to_owned())))
        );
        for (line, again) in [
            ("$RegistryRoot = SAMPLEMAKER", "$RegistryRoot = OTHER"),
            ("$ExecuteFile = SampleGame.exe", "$executefile = Other.exe"),
        ] {
            let twice =
                INNO_SHAPE.replace(&format!("{line}\r\n"), &format!("{line}\r\n{again}\r\n"));
            assert_eq!(
                parse(&shift_jis(&twice)),
                Err("repeated_setting"),
                "{again}"
            );
        }
    }

    #[test]
    fn the_start_program_is_one_path_below_the_files_own_folder() {
        let execute_file = |value: &str| {
            parse(&with(
                INNO_SHAPE,
                "$ExecuteFile = SampleGame.exe",
                &format!("$ExecuteFile = {value}"),
            ))
            .expect("the registry settings are still read")
            .execute_file
        };
        for (value, read) in [
            ("Game.exe", "Game.exe"),
            ("  見本 作品.exe  ", "見本 作品.exe"),
            (r"bin\Game.exe", "bin/Game.exe"),
            ("bin/Game.exe", "bin/Game.exe"),
            (r"a\b/c.exe", "a/b/c.exe"),
            ("..game.exe", "..game.exe"),
        ] {
            assert_eq!(execute_file(value), Some(read.to_owned()), "{value:?}");
        }
        let long = format!("{}.exe", "g".repeat(MAX_EXECUTE_FILE_CHARS - 4));
        assert_eq!(execute_file(&long), Some(long.clone()));
        for value in [
            "",
            r"..\Game.exe",
            "../Game.exe",
            r"bin\..\Game.exe",
            r".\Game.exe",
            r"\Game.exe",
            "/Game.exe",
            r"C:\Game.exe",
            "C:Game.exe",
            r"\\server\share\Game.exe",
            r"bin\\Game.exe",
            r"bin\",
            "Ga\u{1}me.exe",
            "Game.exe:stream",
            "\"Game.exe\"",
            "Game?.exe",
            "Ga*.exe",
            "a<b>.exe",
            "a|b.exe",
            &format!("{long}x"),
        ] {
            assert_eq!(execute_file(value), None, "{value:?}");
        }
        assert_eq!(
            parse(&with(INNO_SHAPE, "$ExecuteFile = SampleGame.exe", ""))
                .map(|information| information.execute_file),
            Ok(None)
        );
    }

    fn files(paths: &[&str]) -> Vec<RelativePath> {
        paths
            .iter()
            .map(|path| RelativePath::parse(*path).expect("path"))
            .collect()
    }

    fn start(
        information: &[u8],
        folder: Option<&str>,
        paths: &[&str],
    ) -> Result<String, &'static str> {
        let folder = folder.map(|folder| RelativePath::parse(folder).expect("folder"));
        install_information_start(information, folder.as_ref(), &files(paths))
            .map(|start| start.relative_path.as_str().to_owned())
    }

    fn naming(program: &str) -> Vec<u8> {
        with(
            INNO_SHAPE,
            "$ExecuteFile = SampleGame.exe",
            &format!("$ExecuteFile = {program}"),
        )
    }

    #[test]
    fn names_the_start_program_in_the_files_own_spelling_and_never_a_copy_elsewhere() {
        let package = [
            "Work/Aview.exe",
            "Work/SAMPLEGAME.EXE",
            "Work/data/SampleGame.exe",
            "Work/Setup.exe",
            "Work/install.ifo",
        ];
        let information = shift_jis(INNO_SHAPE);
        let folder = RelativePath::parse("Work").unwrap();
        let named = install_information_start(&information, Some(&folder), &files(&package))
            .expect("start program");
        assert_eq!(
            named,
            PackageLaunchCandidate {
                action: LaunchActionKind::LaunchExecutable,
                relative_path: RelativePath::parse("Work/SAMPLEGAME.EXE").unwrap(),
                supported_platforms: vec![InstallationPlatform::Windows],
                confidence: InferenceConfidence::High,
                reason_codes: vec!["install_information_execute_file".to_owned()],
                expected_sha256: None,
            }
        );
        assert_eq!(
            start(&naming(r"data\samplegame.exe"), Some("Work"), &package),
            Ok("Work/data/SampleGame.exe".to_owned())
        );
        assert_eq!(
            start(
                &information,
                None,
                &["SampleGame.exe", "Data/SampleGame.exe"]
            ),
            Ok("SampleGame.exe".to_owned())
        );
        assert_eq!(
            start(&information, None, &["Data/SampleGame.exe"]),
            Err("start_program_not_found")
        );
    }

    #[test]
    fn names_no_start_program_without_a_single_game_program_of_that_name() {
        let package = ["Work/Game.exe", "Work/Setup.exe", "Work/notes.txt"];
        for (program, reason) in [
            ("Missing.exe", "start_program_not_found"),
            ("Setup.exe", "start_program_not_found"),
            ("notes.txt", "start_program_not_found"),
            (r"..\Game.exe", "no_start_program_named"),
        ] {
            assert_eq!(
                start(&naming(program), Some("Work"), &package),
                Err(reason),
                "{program}"
            );
        }
        assert_eq!(
            start(
                &naming("Game.exe"),
                Some("Work"),
                &["Work/Game.exe", "Work/GAME.EXE"]
            ),
            Err("start_program_not_found")
        );
        assert_eq!(
            start(
                &with(INNO_SHAPE, "$ExecuteFile = SampleGame.exe", ""),
                Some("Work"),
                &package
            ),
            Err("no_start_program_named")
        );
        assert_eq!(
            start(
                &with(
                    INNO_SHAPE,
                    "$RegistryRoot = SAMPLEMAKER",
                    "$RegistryRoot = Microsoft"
                ),
                Some("Work"),
                &["Work/SampleGame.exe"]
            ),
            Err("reserved_root")
        );
        assert_eq!(
            start(b"not install information", Some("Work"), &package),
            Err("not_install_information")
        );
    }
}

#![cfg(target_os = "linux")]

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};

use dla_application::launch::{LaunchExecutionPlan, LaunchExecutor};
use dla_domain::{
    installation::{InstallationId, InstallationPlatform, LaunchActionKind, RelativePath},
    launch::LaunchAdapter,
};
use dla_launch::DesktopLaunchExecutor;

fn fixture() -> PathBuf {
    PathBuf::from(
        env::var("DLA_WINE32_FIXTURE").expect("DLA_WINE32_FIXTURE must identify the PE32 fixture"),
    )
}

fn plan(root: &Path, target: &str) -> LaunchExecutionPlan {
    LaunchExecutionPlan {
        installation_id: InstallationId("wine32-runtime-gate".to_owned()),
        root_path: root.to_string_lossy().into_owned(),
        action: LaunchActionKind::LaunchExecutable,
        relative_target: RelativePath::parse(target).expect("relative fixture target"),
        supported_platforms: vec![InstallationPlatform::Windows],
        expected_sha256: None,
        japanese_locale: false,
        window_scale: None,
        refresh_rate: None,
        picture_filter: None,
        performance_overlay: false,
        cursor_hide_delay: None,
        hover_bar: false,
        screenshot_name: None,
    }
}

fn start(executor: &DesktopLaunchExecutor, plan: &LaunchExecutionPlan) {
    let mut result = executor
        .execute(plan)
        .expect("PE32 fixture should start through Wine");
    assert_eq!(result.adapter, LaunchAdapter::LinuxWine);
    assert_eq!(
        result
            .process
            .wait()
            .expect("fixture should be reaped")
            .exit_code,
        Some(0)
    );
}

#[test]
#[ignore = "run through scripts/verify-wine32.sh in the Tauri development image"]
fn launches_a_pe32_fixture_through_the_desktop_wine_adapter() {
    let fixture = fixture();
    let root = fixture.parent().expect("fixture parent directory");
    let target = fixture
        .file_name()
        .and_then(|name| name.to_str())
        .expect("fixture filename must be UTF-8");
    start(&DesktopLaunchExecutor::new(), &plan(root, target));
}

static EVENTS: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct LaunchEvents;

impl log::Log for LaunchEvents {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.target() == "dla::launch"
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            EVENTS.lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

static LAUNCH_EVENTS: LaunchEvents = LaunchEvents;

fn events() -> Vec<String> {
    std::mem::take(&mut *EVENTS.lock().unwrap())
}

fn saw(events: &[String], event: &str) -> bool {
    events.iter().any(|line| line.starts_with(event))
}

const INFORMATION: &str = "#インストール情報ファイル ver. 1.00\r\n# 見本の作品\r\n$InstallSubDir = SampleGame\r\n$ExecuteFile = Game.exe\r\n$RegistryKey = SAMPLEGAME\r\n$RegistryRoot = DLATESTMAKER\r\n$RegistryInstallDirValue = Install folder\r\n$RegistryInstallTypeValue = Type\r\n$InstallType = 0\r\n&start\r\n\tGame.exe\r\n\tinstall.ifo\r\n&end\r\n";
const KEY: &str = r"HKCU\Software\DLATESTMAKER\SAMPLEGAME";

fn wine() -> Command {
    let mut command = Command::new(env::var("DLA_WINE_BINARY").unwrap_or_else(|_| "wine".into()));
    command.env("WINEDEBUG", "-all");
    command
}

/// The path Wine itself gives the folder, as setups write it.
fn wine_path(folder: &Path) -> String {
    let output = wine()
        .args(["winepath", "-w"])
        .arg(folder)
        .output()
        .expect("winepath");
    assert!(output.status.success());
    let path = String::from_utf8(output.stdout).expect("UTF-8 path");
    format!("{}\\", path.trim_end().trim_end_matches('\\'))
}

/// The key's values as Wine's `reg export` writes them, in UTF-16, where
/// the console's code page would lose the folder's Japanese name.
fn exported(folder: &Path) -> Vec<(String, String)> {
    let file = folder.join("exported.reg");
    let status = wine()
        .args(["reg", "export", KEY])
        .arg(&file)
        .arg("/y")
        .status()
        .expect("reg export");
    assert!(status.success());
    let bytes = fs::read(&file).expect("exported registry");
    let _ = fs::remove_file(&file);
    let units = bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|unit| u16::from_le_bytes(*unit))
        .collect::<Vec<_>>();
    String::from_utf16(&units)
        .expect("UTF-16")
        .lines()
        .filter_map(|line| {
            let (name, data) = line.strip_prefix('"')?.split_once("\"=")?;
            let data = match data.strip_prefix('"') {
                Some(text) => text
                    .strip_suffix('"')?
                    .replace(r"\\", "\u{0}")
                    .replace(r#"\""#, "\"")
                    .replace('\u{0}', r"\"),
                None => data.to_owned(),
            };
            Some((name.to_owned(), data))
        })
        .collect()
}

fn wait_for_wine_to_write_its_registry() {
    let status = Command::new("wineserver")
        .arg("-w")
        .status()
        .expect("wineserver");
    assert!(status.success());
}

/// The font events of the starts since the last call, shown too: they carry
/// what the step cost.
fn font_events() -> Vec<String> {
    let seen: Vec<String> = events()
        .into_iter()
        .filter(|line| line.starts_with("event=wine_fonts_"))
        .collect();
    eprintln!("{seen:?}");
    seen
}

#[test]
#[ignore = "run through scripts/verify-wine32.sh in the Tauri development image"]
fn gives_wine_stand_ins_for_the_japanese_fonts_of_windows_once() {
    let _ = log::set_logger(&LAUNCH_EVENTS);
    log::set_max_level(log::LevelFilter::Debug);
    let prefix = PathBuf::from(env::var_os("WINEPREFIX").expect("a throwaway WINEPREFIX"));
    let fixture = fixture();
    let root = fixture.parent().expect("fixture parent directory");
    let target = fixture
        .file_name()
        .and_then(|name| name.to_str())
        .expect("fixture filename must be UTF-8");
    let executor = DesktopLaunchExecutor::new();
    let plan = plan(root, target);

    // A start in a prefix not made yet makes it; the next start adds them.
    events();
    start(&executor, &plan);
    wait_for_wine_to_write_its_registry();
    start(&executor, &plan);
    let seen = font_events();
    assert!(
        seen.iter()
            .filter(|line| line.starts_with("event=wine_fonts_not_written"))
            .all(|line| line.contains(" reason=registry_file_missing ")),
        "{seen:?}"
    );
    wait_for_wine_to_write_its_registry();
    let registry = fs::read_to_string(prefix.join("user.reg")).expect("registry text");
    for value in [
        r#""MS UI Gothic"=str(7):"IPAPGothic\0Noto Sans CJK JP\0IPAexGothic\0"#,
        r#""\xff2d\xff33 \x30b4\x30b7\x30c3\x30af"=str(7):"IPAGothic\0"#,
        r#""\xff2d\xff33 \x660e\x671d"=str(7):"IPAMincho\0"#,
    ] {
        assert!(registry.contains(value), "{value}");
    }

    start(&executor, &plan);
    let seen = font_events();
    assert!(saw(&seen, "event=wine_fonts_present"), "{seen:?}");
    assert!(!saw(&seen, "event=wine_fonts_written"), "{seen:?}");
}

#[test]
#[ignore = "run through scripts/verify-wine32.sh in the Tauri development image"]
fn writes_the_values_a_setup_names_into_the_games_wine_before_it_starts() {
    let _ = log::set_logger(&LAUNCH_EVENTS);
    log::set_max_level(log::LevelFilter::Debug);
    let prefix = PathBuf::from(env::var_os("WINEPREFIX").expect("a throwaway WINEPREFIX"));
    let temporary = tempfile::tempdir().expect("temporary folder");
    let root = temporary.path().canonicalize().expect("canonical folder");
    let folder = root.join("見本 作品");
    fs::create_dir(&folder).expect("game folder");
    fs::copy(fixture(), folder.join("Game.exe")).expect("game program");
    let (information, _, _) = encoding_rs::SHIFT_JIS.encode(INFORMATION);
    fs::write(folder.join("Install.ifo"), information).expect("install information");
    let executor = DesktopLaunchExecutor::new();
    let plan = plan(&folder, "Game.exe");

    events();
    start(&executor, &plan);
    let seen = events();
    assert!(saw(&seen, "event=install_registry_written"), "{seen:?}");
    let windows = wine_path(&folder);
    assert!(windows.starts_with(r"Z:\") && windows.ends_with(r"\見本 作品\"));
    assert_eq!(
        exported(&root),
        [
            ("Install folder".to_owned(), windows),
            ("Type".to_owned(), "dword:00000000".to_owned()),
        ]
    );

    // Once Wine has written its registry to disk, a start runs no Wine
    // process for the values.
    wait_for_wine_to_write_its_registry();
    start(&executor, &plan);
    let seen = events();
    assert!(saw(&seen, "event=install_registry_present"), "{seen:?}");
    assert!(!saw(&seen, "event=install_registry_written"), "{seen:?}");

    // A drive Wine has for a folder above the game's is the one it names.
    let drive = prefix.join("dosdevices").join("m:");
    std::os::unix::fs::symlink(&root, &drive).expect("drive letter");
    start(&executor, &plan);
    let windows = wine_path(&folder);
    let values = exported(&root);
    fs::remove_file(&drive).expect("drive letter removed");
    let seen = events();
    assert!(
        seen.iter()
            .any(|line| line.starts_with("event=install_registry_written")
                && line.contains(" values=1 ")),
        "{seen:?}"
    );
    assert_eq!(windows, r"M:\見本 作品\");
    assert_eq!(values[0], ("Install folder".to_owned(), windows));
}

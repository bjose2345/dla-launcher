//! The gamescope that enlarges game windows on Linux (ADR 0057): the build
//! the packages install beside the launcher (ADR 0085), or the system's.

use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{Mutex, OnceLock, PoisonError},
    time::{Duration, Instant},
};

const BUNDLED: &str = "dla-gamescope";
const BUNDLED_REAPER: &str = "dla-gamescopereaper";
const BUNDLED_BAR: &str = "dla-gamebar";
const SYSTEM: &str = "gamescope";

/// Where gamescope can start at all, it has started a program within a second.
const START_LIMIT: Duration = Duration::from_secs(10);

/// A busy computer or a graphics card just back from sleep can fail the test
/// once. It is run again on the next ask after this long, so a gamescope that
/// truly cannot start does not slow every opening of Edit details.
const RETEST_AFTER: Duration = Duration::from_secs(60);

#[cfg(unix)]
const STARTED: &str = "dla-gamescope-started";

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Gamescope {
    pub(crate) program: PathBuf,
    /// gamescope starts every game through a helper it looks up on `PATH` as
    /// `gamescopereaper`. The bundled build's helper has a name of its own,
    /// which that build takes from `GAMESCOPE_REAPER`.
    pub(crate) reaper: Option<PathBuf>,
    /// The hover bar packaged with the bundled build (ADR 0087); it needs that
    /// build's patch 0005.
    pub(crate) bar: Option<PathBuf>,
}

impl Gamescope {
    pub(crate) fn system() -> Self {
        Self {
            program: SYSTEM.into(),
            reaper: None,
            bar: None,
        }
    }

    /// Only the build the packages bring reads effect files from a folder it
    /// is given and lets an effect draw the enlarged picture (ADR 0086). It
    /// is the one that runs with a helper of its own.
    pub(crate) fn draws_looks(&self) -> bool {
        self.reaper.is_some()
    }

    pub(crate) fn hover_bar(&self) -> Option<&Path> {
        self.bar.as_deref().filter(|_| self.draws_looks())
    }

    pub(crate) fn command(&self) -> Command {
        let mut command = Command::new(&self.program);
        if let Some(reaper) = &self.reaper {
            command.env("GAMESCOPE_REAPER", reaper);
        }
        // A launcher that itself runs inside a gamescope (Steam's game mode,
        // or started through one) has this switch for that gamescope's Vulkan
        // layer, which then hooks our gamescope's own window and stops it
        // with an error window. gamescope sets it again for the game it
        // starts, so a Vulkan game inside still presents through the layer;
        // a player's own DISABLE_GAMESCOPE_WSI stays in force.
        command.env_remove("ENABLE_GAMESCOPE_WSI");
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            // gamescope 3.16 aborts while shutting down once its window is
            // closed (a thread left joinable), and where it finds no graphics
            // card it can use; Ubuntu's crash reporter would show either to
            // the player. A core limit of exactly 1 byte makes the kernel
            // skip the piped crash handler, so the crash stays silent.
            // SAFETY: setrlimit is async-signal-safe and touches no Rust
            // state.
            unsafe {
                command.pre_exec(|| {
                    let limit = libc::rlimit {
                        rlim_cur: 1,
                        rlim_max: 1,
                    };
                    libc::setrlimit(libc::RLIMIT_CORE, &limit);
                    Ok(())
                });
            }
        }
        command
    }

    /// Whether this gamescope gets as far as running a program: its libraries
    /// load, it finds a graphics card it can use through Vulkan, its Xwayland
    /// starts and its helper runs the program. The headless backend opens no
    /// window.
    #[cfg(unix)]
    fn starts_within(&self, limit: Duration) -> bool {
        use std::{
            io::{BufRead, BufReader},
            os::unix::process::CommandExt,
            process::Stdio,
            sync::mpsc,
            time::Instant,
        };

        let mut command = self.command();
        command
            .args(["--backend", "headless", "--", "sh", "-c"])
            .arg(format!("echo {STARTED}"))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        let Ok(mut child) = command.spawn() else {
            return false;
        };
        let Some(output) = child.stdout.take() else {
            return false;
        };
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            let started = BufReader::new(output)
                .lines()
                .map_while(Result::ok)
                .any(|line| line.trim() == STARTED);
            let _ = sender.send(started);
        });
        let started = receiver.recv_timeout(limit).unwrap_or(false);
        // gamescope ends by itself once the program has. One that hangs is
        // ended with everything it started, which shares its process group.
        let patience = if started { limit } else { Duration::ZERO };
        let deadline = Instant::now() + patience;
        while matches!(child.try_wait(), Ok(None)) {
            if Instant::now() >= deadline {
                // SAFETY: kill takes no pointers; the group still has its
                // leader, which has not been reaped.
                unsafe {
                    libc::kill(-(child.id() as libc::pid_t), libc::SIGKILL);
                }
                let _ = child.wait();
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        started
    }

    #[cfg(not(unix))]
    fn starts_within(&self, _limit: Duration) -> bool {
        false
    }
}

/// The gamescope games are shown through on this computer, if one starts
/// here. A gamescope that passed the test is kept for the run of the launcher;
/// after a failure the test runs again on an ask at least `RETEST_AFTER`
/// later, because the test starts gamescope.
pub(crate) fn chosen() -> Option<&'static Gamescope> {
    static CHOICE: Choice = Choice::new();
    CHOICE.get(Instant::now, || {
        let configured = std::env::var("DLA_GAMESCOPE_BINARY")
            .ok()
            .filter(|value| !value.trim().is_empty());
        candidates(configured, bundled(&sidecar_folders()))
            .into_iter()
            .find(|gamescope| gamescope.starts_within(START_LIMIT))
    })
}

struct Choice {
    found: OnceLock<Gamescope>,
    /// Held while a test runs, so two asks never start gamescope together.
    failed_at: Mutex<Option<Instant>>,
}

impl Choice {
    const fn new() -> Self {
        Self {
            found: OnceLock::new(),
            failed_at: Mutex::new(None),
        }
    }

    fn get(
        &self,
        now: impl Fn() -> Instant,
        find: impl FnOnce() -> Option<Gamescope>,
    ) -> Option<&Gamescope> {
        if let Some(found) = self.found.get() {
            return Some(found);
        }
        let mut failed_at = self
            .failed_at
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(found) = self.found.get() {
            return Some(found);
        }
        if failed_at.is_some_and(|at| now().duration_since(at) < RETEST_AFTER) {
            return None;
        }
        match find() {
            Some(gamescope) => Some(self.found.get_or_init(|| gamescope)),
            None => {
                *failed_at = Some(now());
                None
            }
        }
    }
}

/// What `DLA_GAMESCOPE_BINARY` names and nothing else; without it the bundled
/// build, then the system's.
fn candidates(configured: Option<String>, bundled: Option<Gamescope>) -> Vec<Gamescope> {
    match configured {
        Some(program) => vec![Gamescope {
            program: program.into(),
            reaper: None,
            bar: None,
        }],
        None => bundled.into_iter().chain([Gamescope::system()]).collect(),
    }
}

/// The bundled build needs its own helper: without one it starts nothing.
/// Without the bar it runs with the desktop's title bar.
fn bundled(folders: &[PathBuf]) -> Option<Gamescope> {
    let find = |name: &str| {
        folders
            .iter()
            .map(|folder| folder.join(name))
            .find(|program| program.is_file())
    };
    Some(Gamescope {
        program: find(BUNDLED)?,
        reaper: Some(find(BUNDLED_REAPER)?),
        bar: find(BUNDLED_BAR),
    })
}

/// Where a package puts the sidecars: beside the launcher, or in /usr/bin
/// when the deb keeps the launcher itself under /usr/share.
fn sidecar_folders() -> Vec<PathBuf> {
    let beside_launcher = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(Path::to_path_buf));
    let path = std::env::var_os("PATH");
    beside_launcher
        .into_iter()
        .chain(path.iter().flat_map(std::env::split_paths))
        .collect()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn prefers_the_bundled_build_to_the_system_one() {
        let launcher = tempdir().expect("launcher folder");
        let path = tempdir().expect("PATH folder");
        fs::write(launcher.path().join(BUNDLED), "").expect("gamescope");
        fs::write(path.path().join(BUNDLED), "").expect("gamescope on PATH");
        fs::write(path.path().join(BUNDLED_REAPER), "").expect("helper on PATH");
        fs::write(launcher.path().join(BUNDLED_BAR), "").expect("bar");
        let folders = [launcher.path().to_path_buf(), path.path().to_path_buf()];

        let found = bundled(&folders).expect("bundled build");
        assert_eq!(found.program, launcher.path().join(BUNDLED));
        assert_eq!(found.reaper, Some(path.path().join(BUNDLED_REAPER)));
        assert_eq!(
            found.hover_bar(),
            Some(launcher.path().join(BUNDLED_BAR).as_path())
        );
        assert_eq!(
            candidates(None, Some(found.clone())),
            [found, Gamescope::system()]
        );
    }

    #[test]
    fn leaves_out_a_bundled_build_without_its_helper() {
        let launcher = tempdir().expect("launcher folder");
        fs::write(launcher.path().join(BUNDLED), "").expect("gamescope");

        let found = bundled(&[launcher.path().to_path_buf()]);
        assert_eq!(found, None);
        assert_eq!(candidates(None, found), [Gamescope::system()]);
    }

    #[test]
    fn runs_the_bundled_build_without_a_bar_where_none_was_packaged() {
        let launcher = tempdir().expect("launcher folder");
        fs::write(launcher.path().join(BUNDLED), "").expect("gamescope");
        fs::write(launcher.path().join(BUNDLED_REAPER), "").expect("helper");

        let found = bundled(&[launcher.path().to_path_buf()]).expect("bundled build");
        assert_eq!(found.hover_bar(), None);
        let system_with_a_bar = Gamescope {
            bar: Some("/usr/bin/dla-gamebar".into()),
            ..Gamescope::system()
        };
        assert_eq!(system_with_a_bar.hover_bar(), None);
    }

    #[test]
    fn tries_only_the_gamescope_the_player_named() {
        let bundled = Gamescope {
            program: "/usr/bin/dla-gamescope".into(),
            reaper: Some("/usr/bin/dla-gamescopereaper".into()),
            bar: Some("/usr/bin/dla-gamebar".into()),
        };
        assert_eq!(
            candidates(
                Some("/opt/gamescope/bin/gamescope".to_owned()),
                Some(bundled)
            ),
            [Gamescope {
                program: "/opt/gamescope/bin/gamescope".into(),
                reaper: None,
                bar: None,
            }]
        );
    }

    #[test]
    fn keeps_a_gamescope_that_passed_for_the_run() {
        let choice = Choice::new();
        let start = Instant::now();
        assert_eq!(
            choice.get(|| start, || Some(Gamescope::system())),
            Some(&Gamescope::system())
        );
        let later = start + RETEST_AFTER * 10;
        assert_eq!(
            choice.get(|| later, || panic!("tested again")),
            Some(&Gamescope::system())
        );
    }

    #[test]
    fn tests_again_after_a_failure_once_the_wait_is_over() {
        let choice = Choice::new();
        let start = Instant::now();
        assert_eq!(choice.get(|| start, || None), None);
        let soon = start + RETEST_AFTER / 2;
        assert_eq!(choice.get(|| soon, || panic!("tested too soon")), None);
        let later = start + RETEST_AFTER;
        assert_eq!(
            choice.get(|| later, || Some(Gamescope::system())),
            Some(&Gamescope::system())
        );
        assert_eq!(
            choice.get(|| later, || panic!("tested again")),
            Some(&Gamescope::system())
        );
    }

    #[test]
    fn keeps_the_outer_gamescope_layer_out_of_ours() {
        for gamescope in [
            Gamescope::system(),
            Gamescope {
                program: "/usr/bin/dla-gamescope".into(),
                reaper: Some("/usr/bin/dla-gamescopereaper".into()),
                bar: None,
            },
        ] {
            let command = gamescope.command();
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == "ENABLE_GAMESCOPE_WSI" && value.is_none())
            );
            assert!(
                command
                    .get_envs()
                    .all(|(key, _)| key != "DISABLE_GAMESCOPE_WSI")
            );
        }
    }

    #[cfg(unix)]
    mod start {
        use std::time::Instant;

        use super::*;

        // Written by a shell: a file this process had open for writing can
        // still be open in a child another test has just forked, and starting
        // it then fails as "text file busy".
        fn stand_in(folder: &Path, script: &str) -> Gamescope {
            let program = folder.join("gamescope");
            let written = Command::new("sh")
                .args(["-c", r#"printf '%s\n' "$1" > "$0" && chmod +x "$0""#])
                .arg(&program)
                .arg(script)
                .status()
                .expect("sh");
            assert!(written.success());
            Gamescope {
                program,
                reaper: None,
                bar: None,
            }
        }

        const RUNS_THE_PROGRAM: &str = r#"#!/bin/sh
while [ "$1" != -- ]; do shift; done
shift
exec "$@""#;

        #[test]
        fn passes_a_gamescope_that_runs_the_program() {
            let folder = tempdir().expect("folder");
            let gamescope = stand_in(folder.path(), RUNS_THE_PROGRAM);
            assert!(gamescope.starts_within(Duration::from_secs(10)));
        }

        #[test]
        fn hands_the_bundled_helper_to_gamescope() {
            let folder = tempdir().expect("folder");
            let script = format!(
                "#!/bin/sh\n[ \"$GAMESCOPE_REAPER\" = /bundle/dla-gamescopereaper ] || exit 1\n{}",
                RUNS_THE_PROGRAM.trim_start_matches("#!/bin/sh\n")
            );
            let system = stand_in(folder.path(), &script);
            let bundled = Gamescope {
                reaper: Some("/bundle/dla-gamescopereaper".into()),
                ..system.clone()
            };
            assert!(bundled.starts_within(Duration::from_secs(10)));
            assert!(!system.starts_within(Duration::from_secs(10)));
        }

        #[test]
        fn fails_a_gamescope_that_ends_without_running_the_program() {
            let folder = tempdir().expect("folder");
            let gamescope = stand_in(
                folder.path(),
                "#!/bin/sh\necho 'no graphics card' >&2\nexit 1",
            );
            assert!(!gamescope.starts_within(Duration::from_secs(10)));
        }

        #[test]
        fn fails_and_ends_a_gamescope_that_hangs() {
            let folder = tempdir().expect("folder");
            let gamescope = stand_in(folder.path(), "#!/bin/sh\nsleep 60");
            let before = Instant::now();
            assert!(!gamescope.starts_within(Duration::from_millis(300)));
            assert!(before.elapsed() < Duration::from_secs(10));
        }

        #[test]
        fn fails_a_gamescope_that_is_not_there() {
            let folder = tempdir().expect("folder");
            let gamescope = Gamescope {
                program: folder.path().join("gamescope"),
                reaper: None,
                bar: None,
            };
            assert!(!gamescope.starts_within(Duration::from_secs(10)));
        }
    }
}

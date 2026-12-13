//! The Picture looks that the launcher's own build of gamescope draws through
//! ReShade effect files (ADR 0086): the files, compiled into the launcher, and
//! what gamescope is told for each look.

use std::{ffi::OsString, path::Path};

use dla_domain::launch::{PictureFilter, Strength};

/// gamescope reads an effect from the `Shaders` folder of the folder it is
/// given, and the files an effect includes from the same place.
#[cfg(any(target_os = "linux", test))]
const SHADERS: &str = "Shaders";

#[cfg(any(target_os = "linux", test))]
const FILES: [(&str, &str); 5] = [
    ("dla-common.fxh", include_str!("../effects/dla-common.fxh")),
    (
        "dla-crt-light.fx",
        include_str!("../effects/dla-crt-light.fx"),
    ),
    (
        "dla-scanlines.fx",
        include_str!("../effects/dla-scanlines.fx"),
    ),
    ("dla-xbr.fx", include_str!("../effects/dla-xbr.fx")),
    ("dla-lines.fx", include_str!("../effects/dla-lines.fx")),
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct Look {
    pub(crate) effect: &'static str,
    /// The effect draws the enlarged picture itself, at the size it has on
    /// the screen. Otherwise it runs at the game's size and gamescope's own
    /// filter enlarges what it drew.
    pub(crate) enlarges: bool,
    strength: Option<Strength>,
}

impl Look {
    pub(crate) fn of(filter: PictureFilter) -> Option<Self> {
        let look = |effect, enlarges, strength| {
            Some(Self {
                effect,
                enlarges,
                strength,
            })
        };
        match filter {
            PictureFilter::OldTv(strength) => look("dla-crt-light.fx", true, Some(strength)),
            PictureFilter::Scanlines(strength) => look("dla-scanlines.fx", true, Some(strength)),
            PictureFilter::RoundedPixels => look("dla-xbr.fx", true, None),
            PictureFilter::ClearLines(strength) => look("dla-lines.fx", false, Some(strength)),
            PictureFilter::EvenPixels
            | PictureFilter::Smooth
            | PictureFilter::Fsr(_)
            | PictureFilter::Nis(_) => None,
        }
    }

    /// What our build of gamescope takes from its environment for the look.
    pub(crate) fn environment(&self, effects: &Path) -> Vec<(&'static str, OsString)> {
        let mut variables = vec![("GAMESCOPE_RESHADE_DIR", effects.as_os_str().to_owned())];
        if self.enlarges {
            variables.push(("GAMESCOPE_RESHADE_OUTPUT_SIZE", "1".into()));
        }
        if let Some(strength) = self.strength {
            let value = match strength {
                Strength::Soft => "0.5",
                Strength::Medium => "1.0",
                Strength::Strong => "1.5",
            };
            variables.push((
                "GAMESCOPE_RESHADE_DEFINES",
                format!("DLA_STRENGTH={value}").into(),
            ));
        }
        variables
    }
}

/// Puts the effect files where gamescope reads them. A file that is already
/// there with the same text is left alone, so a game that is running keeps
/// reading the file it started with. Each write goes through a file of its
/// own, as two games can start together.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn write(effects: &Path) -> std::io::Result<()> {
    use std::{
        fs,
        sync::atomic::{AtomicU64, Ordering},
    };

    static WRITES: AtomicU64 = AtomicU64::new(0);
    let shaders = effects.join(SHADERS);
    fs::create_dir_all(&shaders)?;
    for (name, text) in FILES {
        let file = shaders.join(name);
        if fs::read(&file).is_ok_and(|written| written == text.as_bytes()) {
            continue;
        }
        let write = WRITES.fetch_add(1, Ordering::Relaxed);
        let fresh = shaders.join(format!(".{name}.{}.{write}.new", std::process::id()));
        let written = fs::write(&fresh, text).and_then(|()| fs::rename(&fresh, &file));
        if written.is_err() {
            let _ = fs::remove_file(&fresh);
        }
        written?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;

    #[test]
    fn writes_every_effect_file_and_leaves_an_unchanged_one_alone() {
        let folder = tempdir().expect("folder");
        write(folder.path()).expect("first write");
        let shaders = folder.path().join(SHADERS);
        for (name, text) in FILES {
            assert_eq!(fs::read_to_string(shaders.join(name)).expect(name), text);
        }
        assert_eq!(fs::read_dir(&shaders).expect("folder").count(), FILES.len());

        let common = shaders.join("dla-common.fxh");
        let written = fs::metadata(&common)
            .expect("file")
            .modified()
            .expect("time");
        fs::write(shaders.join("dla-xbr.fx"), "an older launcher's text").expect("older text");
        write(folder.path()).expect("second write");
        assert_eq!(
            fs::metadata(&common)
                .expect("file")
                .modified()
                .expect("time"),
            written
        );
        assert_eq!(
            fs::read_to_string(shaders.join("dla-xbr.fx")).expect("file"),
            FILES[3].1
        );
        assert_eq!(fs::read_dir(&shaders).expect("folder").count(), FILES.len());
    }

    #[test]
    fn games_that_start_together_all_get_the_files() {
        for _ in 0..20 {
            let folder = tempdir().expect("folder");
            let barrier = std::sync::Barrier::new(8);
            std::thread::scope(|scope| {
                let writers: Vec<_> = (0..8)
                    .map(|_| {
                        scope.spawn(|| {
                            barrier.wait();
                            write(folder.path())
                        })
                    })
                    .collect();
                for writer in writers {
                    writer.join().expect("writer").expect("written");
                }
            });
            let shaders = folder.path().join(SHADERS);
            for (name, text) in FILES {
                assert_eq!(fs::read_to_string(shaders.join(name)).expect(name), text);
            }
            assert_eq!(fs::read_dir(&shaders).expect("folder").count(), FILES.len());
        }
    }

    #[test]
    fn every_effect_includes_only_files_that_are_written_with_it() {
        for (name, text) in FILES {
            for line in text.lines().filter(|line| line.starts_with("#include")) {
                let included = line.split('"').nth(1).expect("quoted name");
                assert!(
                    FILES.iter().any(|(file, _)| *file == included),
                    "{name} includes {included}"
                );
            }
        }
    }

    #[test]
    fn the_ported_effects_keep_their_notices() {
        let text = |name: &str| {
            FILES
                .iter()
                .find(|(file, _)| *file == name)
                .expect("file")
                .1
        };
        for (name, holder) in [
            ("dla-xbr.fx", "Copyright (C) 2011-2022 Hyllian"),
            ("dla-lines.fx", "Copyright (c) 2019-2021 bloc97"),
        ] {
            assert!(text(name).contains(holder), "{name}");
            assert!(
                text(name).contains("Permission is hereby granted"),
                "{name}"
            );
        }
    }

    #[test]
    fn tells_gamescope_what_each_look_needs() {
        let effects = Path::new("/data/tools/gamescope");
        let told = |filter| {
            let look = Look::of(filter).expect("look");
            (look.effect, look.environment(effects))
        };
        let folder = ("GAMESCOPE_RESHADE_DIR", OsString::from(effects));
        let enlarges = ("GAMESCOPE_RESHADE_OUTPUT_SIZE", OsString::from("1"));
        let strength = |value: &str| {
            (
                "GAMESCOPE_RESHADE_DEFINES",
                OsString::from(format!("DLA_STRENGTH={value}")),
            )
        };
        assert_eq!(
            told(PictureFilter::OldTv(Strength::Soft)),
            (
                "dla-crt-light.fx",
                vec![folder.clone(), enlarges.clone(), strength("0.5")]
            )
        );
        assert_eq!(
            told(PictureFilter::Scanlines(Strength::Medium)),
            (
                "dla-scanlines.fx",
                vec![folder.clone(), enlarges.clone(), strength("1.0")]
            )
        );
        assert_eq!(
            told(PictureFilter::RoundedPixels),
            ("dla-xbr.fx", vec![folder.clone(), enlarges])
        );
        assert_eq!(
            told(PictureFilter::ClearLines(Strength::Strong)),
            ("dla-lines.fx", vec![folder, strength("1.5")])
        );
        for filter in [
            PictureFilter::EvenPixels,
            PictureFilter::Smooth,
            PictureFilter::Fsr(Strength::Medium),
            PictureFilter::Nis(Strength::Medium),
        ] {
            assert_eq!(Look::of(filter), None, "{filter}");
        }
    }
}

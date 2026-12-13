//! Where a screenshot from the bar goes: the desktop's pictures folder, in a "DLA Launcher"
//! folder, named after the game and the time.

use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::{fs, io, time::SystemTime};

pub const FOLDER: &str = "DLA Launcher";
/// Where gamescope writes a screenshot asked for through the root property.
pub const GAMESCOPE_FILE: &str = "/tmp/gamescope.png";
const LABEL_LIMIT: usize = 80;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// XDG_PICTURES_DIR from user-dirs.dirs, else ~/Pictures. A value of $HOME alone means the
/// folder is turned off, as the XDG user-dirs rules say.
pub fn pictures_dir(home: &Path, user_dirs: Option<&str>) -> PathBuf {
    let fallback = home.join("Pictures");
    let Some(value) = user_dirs.and_then(|text| {
        text.lines()
            .map(str::trim)
            .filter(|line| !line.starts_with('#'))
            .find_map(|line| line.strip_prefix("XDG_PICTURES_DIR="))
    }) else {
        return fallback;
    };
    let value = value.trim().trim_matches('"');
    let path = if let Some(rest) = value.strip_prefix("$HOME") {
        home.join(rest.trim_start_matches('/'))
    } else if value.starts_with('/') {
        PathBuf::from(value)
    } else {
        return fallback;
    };
    if path == home || path.as_os_str().is_empty() {
        fallback
    } else {
        path
    }
}

pub fn user_dirs_file(home: &Path, config_home: Option<&Path>) -> PathBuf {
    config_home
        .filter(|p| p.is_absolute())
        .map(Path::to_path_buf)
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs")
}

/// A file name from the game's title or work code: path separators, control characters and
/// characters other desktops refuse are dropped, and it never starts with a dot.
pub fn clean_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .map(|c| {
            if c.is_control() || "/\\:*?\"<>|".contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<_> = cleaned.split_whitespace().collect();
    let joined = words.join(" ");
    let trimmed = joined.trim_start_matches(['.', ' ']).trim();
    let mut out = String::new();
    for c in trimmed.chars() {
        if out.len() + c.len_utf8() > LABEL_LIMIT {
            break;
        }
        out.push(c);
    }
    let out = out.trim_end().to_owned();
    if out.is_empty() {
        "Screenshot".to_owned()
    } else {
        out
    }
}

pub fn file_name(label: &str, time: LocalTime) -> String {
    format!(
        "{} {:04}-{:02}-{:02} {:02}-{:02}-{:02}.png",
        clean_label(label),
        time.year,
        time.month,
        time.day,
        time.hour,
        time.minute,
        time.second
    )
}

pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let stem = name.strip_suffix(".png").unwrap_or(name);
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}).png")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

#[cfg(unix)]
/// Moves gamescope's file into place. The file must be a plain file of ours written since the
/// request, as /tmp is shared with every user.
pub fn take(source: &Path, target: &Path, requested: SystemTime, owner: u32) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(source)?;
    let fresh = meta.modified().is_ok_and(|m| m >= requested);
    if !meta.file_type().is_file() || meta.uid() != owner || !fresh {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "no new screenshot from gamescope",
        ));
    }
    if let Some(dir) = target.parent() {
        fs::create_dir_all(dir)?;
    }
    if fs::rename(source, target).is_err() {
        fs::copy(source, target)?;
        fs::remove_file(source)?;
    }
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    const HOME: &str = "/home/player";

    #[test]
    fn pictures_folder_comes_from_user_dirs() {
        let home = Path::new(HOME);
        let file =
            "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_PICTURES_DIR=\"$HOME/Bilder\"\n";
        assert_eq!(
            pictures_dir(home, Some(file)),
            PathBuf::from("/home/player/Bilder")
        );
        assert_eq!(
            pictures_dir(home, Some("XDG_PICTURES_DIR=\"/data/pics\"")),
            PathBuf::from("/data/pics")
        );
        assert_eq!(
            pictures_dir(home, Some("XDG_PICTURES_DIR=\"$HOME/\"")),
            PathBuf::from("/home/player/Pictures")
        );
        assert_eq!(
            pictures_dir(home, Some("XDG_PICTURES_DIR=\"relative\"")),
            PathBuf::from("/home/player/Pictures")
        );
        assert_eq!(
            pictures_dir(home, None),
            PathBuf::from("/home/player/Pictures")
        );
        assert_eq!(
            user_dirs_file(home, Some(Path::new("/cfg"))),
            PathBuf::from("/cfg/user-dirs.dirs")
        );
        assert_eq!(
            user_dirs_file(home, Some(Path::new("rel"))),
            PathBuf::from("/home/player/.config/user-dirs.dirs")
        );
    }

    #[test]
    fn names_carry_the_game_and_the_time() {
        let time = LocalTime {
            year: 2026,
            month: 12,
            day: 5,
            hour: 8,
            minute: 4,
            second: 9,
        };
        assert_eq!(
            file_name("RJ01234567", time),
            "RJ01234567 2026-12-05 08-04-09.png"
        );
        assert_eq!(
            file_name("魔女の家: 完全版", time),
            "魔女の家 完全版 2026-12-05 08-04-09.png"
        );
        assert_eq!(
            file_name("../..", time),
            "Screenshot 2026-12-05 08-04-09.png"
        );
        assert_eq!(file_name("  ", time), "Screenshot 2026-12-05 08-04-09.png");
    }

    #[test]
    fn long_labels_are_cut_on_a_character() {
        let label = "あ".repeat(40);
        let cleaned = clean_label(&label);
        assert!(cleaned.len() <= LABEL_LIMIT);
        assert_eq!(cleaned.chars().count(), LABEL_LIMIT / 3);
    }

    #[test]
    fn taking_moves_a_fresh_file_and_numbers_clashes() {
        let dir = std::env::temp_dir().join(format!("dla-gamebar-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let source = dir.join("gamescope.png");
        let before = SystemTime::now() - std::time::Duration::from_secs(5);
        fs::write(&source, b"png").unwrap();
        let owner = std::os::unix::fs::MetadataExt::uid(&fs::metadata(&source).unwrap());
        let target_dir = dir.join("Pictures").join(FOLDER);
        let first = free_path(&target_dir, "Game 2026-12-05 08-04-09.png");
        take(&source, &first, before, owner).unwrap();
        assert_eq!(fs::read(&first).unwrap(), b"png");
        assert!(!source.exists());
        fs::write(&source, b"png2").unwrap();
        let second = free_path(&target_dir, "Game 2026-12-05 08-04-09.png");
        assert_eq!(
            second.file_name().unwrap(),
            "Game 2026-12-05 08-04-09 (2).png"
        );
        assert!(
            take(
                &source,
                &second,
                SystemTime::now() + std::time::Duration::from_secs(60),
                owner
            )
            .is_err()
        );
        assert!(take(&source, &second, before, owner.wrapping_add(1)).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }
}

//! The seller's activation layer on an installed file, for fixes (ADR 0094):
//! on every system, a fix is applied over no file that carries its mark or
//! cannot be read. The file is found as a launch target is: inside the
//! installation's folder, a regular file, with no link on the way.

use dla_application::fixes::FixMarks;
use dla_domain::installation::RelativePath;

use crate::{activation_layer, resolve_launch_target};

#[derive(Default)]
pub struct DesktopFixMarks;

impl DesktopFixMarks {
    pub fn new() -> Self {
        Self
    }
}

impl FixMarks for DesktopFixMarks {
    fn marked(&self, root: &str, path: &RelativePath) -> Result<bool, String> {
        let file = resolve_launch_target(root, path, None).map_err(|error| error.to_string())?;
        activation_layer::carries(&file).map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::tempdir;

    use super::*;
    use crate::activation_layer::tests::wrapped_program;

    fn path(value: &str) -> RelativePath {
        RelativePath::parse(value).unwrap()
    }

    #[test]
    fn reads_the_mark_of_a_file_inside_the_installation() {
        let root = tempdir().unwrap();
        fs::create_dir(root.path().join("Game")).unwrap();
        fs::write(root.path().join("Game/Game.exe"), wrapped_program()).unwrap();
        fs::write(root.path().join("Game/resources.pak"), b"not a program").unwrap();
        let root_path = root.path().to_str().unwrap();
        let marks = DesktopFixMarks::new();

        assert_eq!(marks.marked(root_path, &path("Game/Game.exe")), Ok(true));
        assert_eq!(
            marks.marked(root_path, &path("Game/resources.pak")),
            Ok(false)
        );
        assert!(marks.marked(root_path, &path("Game/missing.exe")).is_err());
        assert!(marks.marked(root_path, &path("Game")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_file_behind_a_link_cannot_be_read() {
        let root = tempdir().unwrap();
        let elsewhere = tempdir().unwrap();
        fs::write(elsewhere.path().join("Game.exe"), b"not a program").unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.path().join("Game")).unwrap();
        std::os::unix::fs::symlink(
            elsewhere.path().join("Game.exe"),
            root.path().join("Game.exe"),
        )
        .unwrap();
        let root_path = root.path().to_str().unwrap();
        let marks = DesktopFixMarks::new();

        assert!(marks.marked(root_path, &path("Game/Game.exe")).is_err());
        assert!(marks.marked(root_path, &path("Game.exe")).is_err());
    }
}

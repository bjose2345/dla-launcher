use std::{
    fs::{self, File},
    io::Read,
    path::Path,
};

use dla_detection::{
    INSTALL_INFORMATION_FILE, InstallInformation, MAX_INSTALL_INFORMATION_BYTES,
    parse_install_information,
};

/// The install information beside `program`: none when there is no such
/// file, a reason when there is one the launcher does not accept.
pub(super) fn beside(program: &Path) -> Result<Option<InstallInformation>, &'static str> {
    let Some(entries) = program
        .parent()
        .and_then(|folder| fs::read_dir(folder).ok())
    else {
        return Ok(None);
    };
    let mut named = entries.filter_map(Result::ok).filter(|entry| {
        entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(INSTALL_INFORMATION_FILE))
    });
    let Some(entry) = named.next() else {
        return Ok(None);
    };
    if named.next().is_some() {
        return Err("several_install_information_files");
    }
    let path = entry.path();
    let metadata = fs::symlink_metadata(&path).map_err(|_| "unreadable")?;
    if !metadata.is_file() {
        return Err("not_a_regular_file");
    }
    if metadata.len() > MAX_INSTALL_INFORMATION_BYTES {
        return Err("too_large");
    }
    let mut bytes = Vec::new();
    File::open(&path)
        .and_then(|file| {
            file.take(MAX_INSTALL_INFORMATION_BYTES + 1)
                .read_to_end(&mut bytes)
        })
        .map_err(|_| "unreadable")?;
    parse_install_information(&bytes).map(Some)
}

#[cfg(test)]
mod tests {
    use tempfile::tempdir;

    use super::*;

    const INFORMATION: &str = "#インストール情報ファイル ver. 1.00\r\n$RegistryRoot = SAMPLEMAKER\r\n$RegistryKey = SAMPLEGAME\r\n$RegistryInstallDirValue = Install folder\r\n";

    fn shift_jis(text: &str) -> Vec<u8> {
        encoding_rs::SHIFT_JIS.encode(text).0.into_owned()
    }

    #[test]
    fn finds_the_file_beside_the_program_and_refuses_one_too_large() {
        let folder = tempdir().unwrap();
        let program = folder.path().join("SampleGame.exe");
        fs::write(&program, "MZ").unwrap();
        assert_eq!(beside(&program), Ok(None));

        fs::write(folder.path().join("install.IFO"), shift_jis(INFORMATION)).unwrap();
        assert_eq!(
            beside(&program).map(|information| information.map(|found| found.root)),
            Ok(Some("SAMPLEMAKER".to_owned()))
        );

        let mut large = shift_jis(INFORMATION);
        large.resize(MAX_INSTALL_INFORMATION_BYTES as usize + 1, b' ');
        fs::write(folder.path().join("install.IFO"), &large).unwrap();
        assert_eq!(beside(&program), Err("too_large"));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_link_or_two_files_of_that_name() {
        let folder = tempdir().unwrap();
        let program = folder.path().join("SampleGame.exe");
        fs::write(&program, "MZ").unwrap();
        let elsewhere = folder.path().join("elsewhere.txt");
        fs::write(&elsewhere, shift_jis(INFORMATION)).unwrap();
        std::os::unix::fs::symlink(&elsewhere, folder.path().join("Install.ifo")).unwrap();
        assert_eq!(beside(&program), Err("not_a_regular_file"));

        fs::remove_file(folder.path().join("Install.ifo")).unwrap();
        fs::write(folder.path().join("Install.ifo"), shift_jis(INFORMATION)).unwrap();
        fs::write(folder.path().join("INSTALL.IFO"), shift_jis(INFORMATION)).unwrap();
        assert_eq!(beside(&program), Err("several_install_information_files"));
    }
}

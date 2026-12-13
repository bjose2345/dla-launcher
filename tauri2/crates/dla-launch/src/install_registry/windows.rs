use std::ptr::{null, null_mut};

use windows_sys::Win32::{
    Foundation::ERROR_SUCCESS,
    System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
        RRF_NOEXPAND, RRF_RT_REG_DWORD, RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegGetValueW,
        RegSetValueExW,
    },
};

use dla_detection::InstallInformation;

use super::{Ensured, RegistryData, RegistryValue, key_path, values, values_to_write};

/// Reads each value first and writes only the ones missing or different.
pub(super) fn ensure(information: &InstallInformation, folder: String) -> Result<Ensured, String> {
    let key = wide(&key_path(information));
    let wanted = values(information, folder);
    let found: Vec<(String, RegistryData)> = wanted
        .iter()
        .filter_map(|value| Some((value.name.clone(), read(&key, value)?)))
        .collect();
    let missing = values_to_write(&wanted, &found);
    if missing.is_empty() {
        return Ok(Ensured::Present);
    }
    write(&key, &missing)?;
    Ok(Ensured::Written(missing.len()))
}

/// The value's data when it is there as the wanted kind. Another kind, as
/// an expandable string, reads as missing.
fn read(key: &[u16], value: &RegistryValue) -> Option<RegistryData> {
    let name = wide(&value.name);
    match value.data {
        RegistryData::Number(_) => {
            let mut number = 0u32;
            let mut size = size_of::<u32>() as u32;
            // SAFETY: the key and the name end in a NUL, and the buffer is
            // the four bytes the size gives.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    RRF_RT_REG_DWORD,
                    null_mut(),
                    (&raw mut number).cast(),
                    &mut size,
                )
            };
            (status == ERROR_SUCCESS).then_some(RegistryData::Number(number))
        }
        RegistryData::Text(_) => {
            let flags = RRF_RT_REG_SZ | RRF_NOEXPAND;
            let mut size = 0u32;
            // SAFETY: the key and the name end in a NUL; without a buffer
            // the call only writes the size.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    flags,
                    null_mut(),
                    null_mut(),
                    &mut size,
                )
            };
            if status != ERROR_SUCCESS {
                return None;
            }
            let mut text = vec![0u16; (size as usize).div_ceil(2)];
            let mut size = (text.len() * 2) as u32;
            // SAFETY: as above, with a buffer as long as the size passed.
            let status = unsafe {
                RegGetValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    flags,
                    null_mut(),
                    text.as_mut_ptr().cast(),
                    &mut size,
                )
            };
            if status != ERROR_SUCCESS {
                return None;
            }
            text.truncate(size as usize / 2);
            while text.last() == Some(&0) {
                text.pop();
            }
            String::from_utf16(&text).ok().map(RegistryData::Text)
        }
    }
}

fn write(key: &[u16], values: &[&RegistryValue]) -> Result<(), String> {
    let mut handle: HKEY = null_mut();
    // SAFETY: the key ends in a NUL, the handle is written before the call
    // returns, and it is closed below.
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            0,
            null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            null(),
            &mut handle,
            null_mut(),
        )
    };
    if status != ERROR_SUCCESS {
        return Err(format!("registry_key_not_opened code={status}"));
    }
    let written = values.iter().try_for_each(|value| set(handle, value));
    // SAFETY: the handle was opened above and is not used after this.
    unsafe { RegCloseKey(handle) };
    written
}

fn set(handle: HKEY, value: &RegistryValue) -> Result<(), String> {
    let name = wide(&value.name);
    let (kind, data): (_, Vec<u8>) = match &value.data {
        RegistryData::Text(text) => (
            REG_SZ,
            wide(text).into_iter().flat_map(u16::to_le_bytes).collect(),
        ),
        RegistryData::Number(number) => (REG_DWORD, number.to_le_bytes().to_vec()),
    };
    // SAFETY: the name ends in a NUL and the data, a string with its NUL or
    // four bytes, is as long as the length passed.
    let status = unsafe {
        RegSetValueExW(
            handle,
            name.as_ptr(),
            0,
            kind,
            data.as_ptr(),
            data.len() as u32,
        )
    };
    if status == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(format!("registry_value_not_set code={status}"))
    }
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[cfg(test)]
mod tests {
    use std::{
        fs, process,
        ptr::{null, null_mut},
        thread,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };

    use windows_sys::Win32::{
        Foundation::{ERROR_SUCCESS, FILETIME},
        System::Registry::{
            HKEY, HKEY_CURRENT_USER, KEY_READ, REG_DWORD, REG_EXPAND_SZ, REG_SZ, RRF_NOEXPAND,
            RRF_RT_ANY, RegCloseKey, RegDeleteKeyW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW,
            RegSetKeyValueW,
        },
    };

    use super::wide;
    use crate::install_registry::ensure_on_windows;

    /// A root no maker uses, so the test never meets a real game's key.
    const ROOT: &str = r"Software\DLATESTMAKER";

    /// Deletes the run's key, and the test root when nothing else is in it,
    /// also when an assertion fails.
    struct Cleanup {
        key: String,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            // SAFETY: the name ends in a NUL. The run's key holds values only,
            // and a key with subkeys is never deleted by this call.
            unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(&self.key).as_ptr()) };
            if key_info(ROOT).is_some_and(|(subkeys, values, _)| subkeys == 0 && values == 0) {
                // SAFETY: as above.
                unsafe { RegDeleteKeyW(HKEY_CURRENT_USER, wide(ROOT).as_ptr()) };
            }
        }
    }

    /// The number of subkeys and values of a key and when it was last
    /// written, when the key is there.
    fn key_info(key: &str) -> Option<(u32, u32, u64)> {
        let mut handle: HKEY = null_mut();
        // SAFETY: the name ends in a NUL, and the handle is written before
        // the call returns and closed below.
        let opened = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                0,
                KEY_READ,
                &mut handle,
            )
        };
        if opened != ERROR_SUCCESS {
            return None;
        }
        let (mut subkeys, mut values) = (0u32, 0u32);
        let mut written = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        // SAFETY: each pointer is null or points at a local of the size the
        // call writes there.
        let status = unsafe {
            RegQueryInfoKeyW(
                handle,
                null_mut(),
                null_mut(),
                null(),
                &mut subkeys,
                null_mut(),
                null_mut(),
                &mut values,
                null_mut(),
                null_mut(),
                null_mut(),
                &mut written,
            )
        };
        // SAFETY: the handle was opened above and is not used after this.
        unsafe { RegCloseKey(handle) };
        (status == ERROR_SUCCESS).then(|| {
            let time = (u64::from(written.dwHighDateTime) << 32) | u64::from(written.dwLowDateTime);
            (subkeys, values, time)
        })
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Stored {
        Text(u32, String),
        Number(u32),
    }

    /// A value's kind and data as stored, read without expanding it.
    fn stored(key: &str, name: &str) -> Option<Stored> {
        let mut kind = 0u32;
        let mut data = vec![0u8; 2048];
        let mut size = data.len() as u32;
        // SAFETY: the key and the name end in a NUL, and the buffer is as
        // long as the size passed.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_ANY | RRF_NOEXPAND,
                &mut kind,
                data.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if status != ERROR_SUCCESS {
            return None;
        }
        data.truncate(size as usize);
        match kind {
            REG_DWORD => Some(Stored::Number(u32::from_le_bytes(data.try_into().ok()?))),
            REG_SZ | REG_EXPAND_SZ => {
                let mut text = data
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|pair| u16::from_le_bytes(*pair))
                    .collect::<Vec<_>>();
                while text.last() == Some(&0) {
                    text.pop();
                }
                Some(Stored::Text(kind, String::from_utf16(&text).ok()?))
            }
            _ => None,
        }
    }

    /// Sets a value as a player or another program might have.
    fn set_by_hand(key: &str, name: &str, kind: u32, data: &[u8]) {
        // SAFETY: the key and the name end in a NUL, and the data is as long
        // as the length passed.
        let status = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                wide(key).as_ptr(),
                wide(name).as_ptr(),
                kind,
                data.as_ptr().cast(),
                data.len() as u32,
            )
        };
        assert_eq!(status, ERROR_SUCCESS, "{name}");
    }

    fn text_bytes(text: &str) -> Vec<u8> {
        wide(text).into_iter().flat_map(u16::to_le_bytes).collect()
    }

    #[test]
    #[ignore = "writes to the registry of the Windows user running it, below the DLATESTMAKER root, and removes it again; run by hand with --ignored"]
    fn writes_the_values_a_setup_names_once_and_corrects_them_at_a_later_start() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let name = format!("RUN{}X{nanos}", process::id());
        let key = format!(r"{ROOT}\{name}");
        assert_eq!(key_info(&key), None, "the run's key is there already");
        let cleanup = Cleanup { key: key.clone() };
        // The files stay inside the checkout the test runs from.
        let directory = tempfile::Builder::new()
            .prefix(".registry-test-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))
            .expect("temporary folder");
        let folder = directory.path().join("見本 作品");
        fs::create_dir(&folder).expect("game folder");
        let information = format!(
            "#インストール情報ファイル ver. 1.00\r\n$ExecuteFile = Game.exe\r\n$RegistryRoot = DLATESTMAKER\r\n$RegistryKey = {name}\r\n$RegistryInstallDirValue = Install folder\r\n$RegistryInstallTypeValue = Type\r\n$InstallType = 2\r\n"
        );
        let (bytes, _, unmappable) = encoding_rs::SHIFT_JIS.encode(&information);
        assert!(!unmappable);
        fs::write(folder.join("Install.ifo"), &bytes).expect("install information");
        fs::write(folder.join("Game.exe"), b"MZ never started").expect("program");
        let program = fs::canonicalize(folder.join("Game.exe")).expect("program path");
        let shown = fs::canonicalize(&folder).expect("folder path");
        let shown = shown.to_str().expect("folder name");
        let expected = format!(r"{}\", shown.strip_prefix(r"\\?\").unwrap_or(shown));
        assert!(expected.ends_with("\\見本 作品\\"), "{expected}");
        let folder_value = || stored(&key, "Install folder");
        let type_value = || stored(&key, "Type");

        ensure_on_windows(&program);
        assert_eq!(folder_value(), Some(Stored::Text(REG_SZ, expected.clone())));
        assert_eq!(type_value(), Some(Stored::Number(2)));
        let (_, values, written) = key_info(&key).expect("the run's key");
        assert_eq!(values, 2);

        // A key's write time moves in coarse ticks; a write in the same tick
        // would not show.
        thread::sleep(Duration::from_millis(100));
        ensure_on_windows(&program);
        assert_eq!(
            key_info(&key),
            Some((0, 2, written)),
            "a start whose values are there writes nothing"
        );

        set_by_hand(
            &key,
            "Install folder",
            REG_SZ,
            &text_bytes(r"C:\Somewhere else\"),
        );
        set_by_hand(&key, "Type", REG_DWORD, &7u32.to_le_bytes());
        ensure_on_windows(&program);
        assert_eq!(folder_value(), Some(Stored::Text(REG_SZ, expected.clone())));
        assert_eq!(type_value(), Some(Stored::Number(2)));

        set_by_hand(
            &key,
            "Install folder",
            REG_EXPAND_SZ,
            &text_bytes(&expected),
        );
        assert_eq!(
            folder_value(),
            Some(Stored::Text(REG_EXPAND_SZ, expected.clone()))
        );
        ensure_on_windows(&program);
        assert_eq!(folder_value(), Some(Stored::Text(REG_SZ, expected.clone())));
        assert_eq!(key_info(&key).map(|(_, values, _)| values), Some(2));

        drop(cleanup);
        assert_eq!(key_info(&key), None, "the run's key is gone");
        assert!(
            key_info(ROOT).is_none_or(|(subkeys, values, _)| subkeys + values > 0),
            "the test root is gone unless something else is in it"
        );
    }
}

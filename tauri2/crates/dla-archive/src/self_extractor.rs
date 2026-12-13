//! Installers made of a small Windows program with an archive behind it.
//! The launcher reads and unpacks the archive as data; the program is never
//! run.

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

use dla_application::package_preparation::{
    PackageInstallExecution, PackagePreparationCancellationToken, PackagePreparationError,
    PackagePreparationProgressSink, SetupUnpack, UnpackedSetup,
};
use dla_domain::{
    installation::RelativePath,
    package::{
        ArchiveFormat, InnerUnpack, InnerUnpackFile, InnerUnpackSetup, PackageManifest,
        PackagePreparationStage, PackageSafety, SelfExtractorFamily,
    },
};
use encoding_rs::SHIFT_JIS;

use crate::{
    MAX_MANIFEST_ENTRIES,
    installer::{
        ToolExtraction, ToolRun, is_reserved_path, rename_directory_noreplace, sha256_file,
        validate_available_space, verify_tree,
    },
    portable_path,
    rar::{
        MAX_LISTING_BYTES, MAX_TOOL_ERROR_BYTES, capture_command_output, collect_records,
        manifest_from_records, parse_record,
    },
    rar_tool::{RarTool, RarToolKind, rar_tool_candidates},
};

/// The private folder of a staging tree an installer is unpacked into
/// before its files take its place.
pub(crate) const SETUP_UNPACK_FOLDER: &str = ".dla-setup-unpack";

const LHA_SFX_MARKER: &[u8] = b"LHA's SFX ";
const LHA_SFX_MARKER_OFFSET: usize = 0x24;
const PE_HEADER_READ_BYTES: u64 = 64 * 1024;
const MAX_PE_SECTIONS: usize = 96;
const MINIMUM_PE32_OPTIONAL_HEADER: usize = 0x60;
const MAX_SETUP_SCRIPT_BYTES: u64 = 64 * 1024;
/// The installer's message and its settings, at the top of its archive.
const SETUP_MESSAGE: &str = "!";
const SETUP_SCRIPT: &str = "$";

pub(crate) struct SetupUnpackOutcome {
    pub installed_file_count: u64,
    pub installed_bytes: u64,
    pub unpacked: UnpackedSetup,
}

/// Unpacks the installer the request names into the staging tree in place
/// of itself. `None` leaves the tree as the package gave it: the request
/// asks for no unpacking, or the program is not an installer the launcher
/// can unpack safely as data.
pub(crate) fn unpack_setup(
    request: &PackageInstallExecution,
    staging: &Path,
    manifest: &PackageManifest,
    cancellation: &PackagePreparationCancellationToken,
    progress: &dyn PackagePreparationProgressSink,
) -> Result<Option<SetupUnpackOutcome>, PackagePreparationError> {
    let (setup_path, redo) = match &request.setup_unpack {
        SetupUnpack::Off => return Ok(None),
        SetupUnpack::WhenRecognized(path) => (path, None),
        SetupUnpack::Redo { record, files } => (
            &record.setup.relative_path,
            Some((record, files.as_slice())),
        ),
    };
    let mut files = manifest.entries.iter().filter(|entry| !entry.is_directory);
    let holds_only_the_setup = files
        .next()
        .is_some_and(|entry| entry.relative_path.as_ref() == Some(setup_path))
        && files.next().is_none();
    if !holds_only_the_setup {
        return Err(PackagePreparationError::adapter(
            "the package no longer holds only the installer it was prepared from",
        ));
    }
    let setup = staging.join(portable_path(setup_path));
    let listed = match recognize(&setup).map_err(PackagePreparationError::adapter)? {
        Some((family, offset)) => {
            list_inner_archive(&setup, offset)?.map(|(tool, inner)| Recognized {
                family,
                tool,
                inner,
            })
        }
        None => Err("not_recognized"),
    };
    let recognized = match listed {
        Ok(recognized) => recognized,
        Err(reason) if redo.is_some() => {
            return Err(PackagePreparationError::adapter(format!(
                "the installer this work was unpacked from could not be unpacked again ({reason})"
            )));
        }
        Err(reason) => {
            log::info!(
                target: "dla::install",
                "event=setup_not_unpacked installation_id={} setup={:?} reason={reason}",
                request.installation_id.0,
                setup_path.as_str()
            );
            return Ok(None);
        }
    };
    unpack(
        request,
        staging,
        setup_path,
        &setup,
        recognized,
        redo,
        cancellation,
        progress,
    )
    .map(Some)
}

struct Recognized {
    family: SelfExtractorFamily,
    tool: RarTool,
    inner: PackageManifest,
}

#[allow(clippy::too_many_arguments)]
fn unpack(
    request: &PackageInstallExecution,
    staging: &Path,
    setup_path: &RelativePath,
    setup: &Path,
    recognized: Recognized,
    redo: Option<(&InnerUnpack, &[InnerUnpackFile])>,
    cancellation: &PackagePreparationCancellationToken,
    progress: &dyn PackagePreparationProgressSink,
) -> Result<SetupUnpackOutcome, PackagePreparationError> {
    let Recognized {
        family,
        tool,
        inner,
    } = recognized;
    let folder = setup_path
        .as_str()
        .rsplit_once('/')
        .map(|(folder, _)| folder);
    let mut planned = Vec::new();
    let mut top_level = BTreeSet::new();
    let mut has_script = false;
    for entry in &inner.entries {
        let path = entry
            .relative_path
            .as_ref()
            .ok_or(PackagePreparationError::UnsafePackage)?;
        let control = !entry.is_directory && matches!(path.as_str(), SETUP_MESSAGE | SETUP_SCRIPT);
        if control {
            has_script |= path.as_str() == SETUP_SCRIPT;
            continue;
        }
        let name = path.as_str().split('/').next().unwrap_or(path.as_str());
        top_level.insert(name.to_owned());
        if entry.is_directory {
            continue;
        }
        let final_path = match folder {
            Some(folder) => format!("{folder}/{}", path.as_str()),
            None => path.as_str().to_owned(),
        };
        planned.push(InnerUnpackFile {
            relative_path: RelativePath::parse(final_path)
                .map_err(|_| PackagePreparationError::UnsafePackage)?,
            size_bytes: entry.uncompressed_size,
        });
    }
    planned.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));

    let size_bytes = fs::metadata(setup)
        .map_err(PackagePreparationError::adapter)?
        .len();
    let record = InnerUnpack {
        family,
        setup: InnerUnpackSetup {
            relative_path: setup_path.clone(),
            size_bytes,
            sha256: sha256_file(setup, cancellation)?,
        },
    };
    if let Some((stored, stored_files)) = redo {
        let mut stored_files = stored_files.to_vec();
        stored_files.sort_by(|left, right| left.relative_path.cmp(&right.relative_path));
        if *stored != record || stored_files != planned {
            return Err(PackagePreparationError::adapter(
                "the installer no longer unpacks into the files this work was installed with",
            ));
        }
    }

    validate_available_space(
        staging.parent().unwrap_or(staging),
        inner.total_uncompressed_bytes,
    )?;
    let unpacked = staging.join(SETUP_UNPACK_FOLDER);
    fs::create_dir(&unpacked).map_err(PackagePreparationError::adapter)?;
    let run = ToolExtraction {
        archive: setup,
        destination: &unpacked,
        total_bytes: inner.total_uncompressed_bytes,
        total_files: inner.file_count,
        stage: PackagePreparationStage::UnpackingSetup,
        detail: "Unpacking the installer's archive as data; the installer is never run",
    };
    run.publish(request, progress, 0, 0)?;
    if let ToolRun::Unavailable = run.run(request, &tool, cancellation, progress)? {
        return Err(PackagePreparationError::adapter(format!(
            "{} is no longer available to unpack the installer",
            tool.program()
        )));
    }
    let listed = inner
        .entries
        .iter()
        .filter(|entry| !entry.is_directory)
        .filter_map(|entry| {
            entry
                .relative_path
                .as_ref()
                .map(|path| (path.as_str().to_owned(), entry.uncompressed_size))
        })
        .collect::<BTreeMap<_, _>>();
    verify_tree(
        &unpacked,
        &listed,
        "unpacked installer files do not match its archive listing",
        cancellation,
        |_, _| Ok(()),
    )?;
    let start_command = if has_script {
        setup_command(&unpacked.join(SETUP_SCRIPT))?
    } else {
        None
    };

    cancellation.check()?;
    fs::remove_file(setup).map_err(PackagePreparationError::adapter)?;
    let target_folder = match folder {
        Some(folder) => staging.join(portable_path(
            &RelativePath::parse(folder).map_err(|_| PackagePreparationError::UnsafePackage)?,
        )),
        None => staging.to_path_buf(),
    };
    let present = fs::read_dir(&target_folder)
        .map_err(PackagePreparationError::adapter)?
        .map(|entry| {
            entry
                .map(|entry| entry.file_name().to_string_lossy().to_lowercase())
                .map_err(PackagePreparationError::adapter)
        })
        .collect::<Result<BTreeSet<_>, _>>()?;
    for name in &top_level {
        if present.contains(&name.to_lowercase()) {
            return Err(collision(name));
        }
        rename_directory_noreplace(&unpacked.join(name), &target_folder.join(name)).map_err(
            |error| match error.kind() {
                io::ErrorKind::AlreadyExists => collision(name),
                _ => PackagePreparationError::adapter(error),
            },
        )?;
    }
    fs::remove_dir_all(&unpacked).map_err(PackagePreparationError::adapter)?;

    let expected = planned
        .iter()
        .map(|file| (file.relative_path.as_str().to_owned(), file.size_bytes))
        .collect::<BTreeMap<_, _>>();
    let (installed_file_count, installed_bytes) = verify_tree(
        staging,
        &expected,
        "the installation does not hold exactly the files the installer gave",
        cancellation,
        |_, _| Ok(()),
    )?;
    Ok(SetupUnpackOutcome {
        installed_file_count,
        installed_bytes,
        unpacked: UnpackedSetup {
            record,
            files: planned,
            start_command,
        },
    })
}

fn collision(path: &str) -> PackagePreparationError {
    PackagePreparationError::adapter(format!(
        "a file the installer holds would take the place of another: {path}"
    ))
}

/// The family of a known installer and where its archive starts, from the
/// program's own bytes.
fn recognize(path: &Path) -> io::Result<Option<(SelfExtractorFamily, u64)>> {
    let mut file = File::open(path)?;
    let length = file.metadata()?.len();
    let mut head = Vec::new();
    (&mut file)
        .take(PE_HEADER_READ_BYTES)
        .read_to_end(&mut head)?;
    let Some(overlay) = pe32_overlay(&head, length) else {
        return Ok(None);
    };
    let marked = head.get(LHA_SFX_MARKER_OFFSET..LHA_SFX_MARKER_OFFSET + LHA_SFX_MARKER.len())
        == Some(LHA_SFX_MARKER);
    if !marked {
        return Ok(None);
    }
    let mut method = [0_u8; 5];
    file.seek(SeekFrom::Start(overlay + 2))?;
    match file.read_exact(&mut method) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => return Err(error),
    }
    let lha_method =
        method[..3] == *b"-lh" && method[3].is_ascii_alphanumeric() && method[4] == b'-';
    Ok(lha_method.then_some((SelfExtractorFamily::LhaSfx, overlay)))
}

/// Where the data after a PE32 program's sections starts, when there is
/// some and every section lies inside the file.
fn pe32_overlay(head: &[u8], length: u64) -> Option<u64> {
    if head.get(..2)? != b"MZ" {
        return None;
    }
    let pe = usize::try_from(read_u32(head, 0x3c)?).ok()?;
    if head.get(pe..pe.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let coff = pe + 4;
    let sections = usize::from(read_u16(head, coff + 2)?);
    let optional_size = usize::from(read_u16(head, coff + 16)?);
    let optional = coff + 20;
    if read_u16(head, optional)? != 0x10b
        || optional_size < MINIMUM_PE32_OPTIONAL_HEADER
        || !(1..=MAX_PE_SECTIONS).contains(&sections)
    {
        return None;
    }
    let table = optional + optional_size;
    let mut end = 0_u64;
    for index in 0..sections {
        let section = table + index * 40;
        let raw_size = u64::from(read_u32(head, section + 16)?);
        let raw_pointer = u64::from(read_u32(head, section + 20)?);
        if raw_size == 0 {
            continue;
        }
        let section_end = raw_pointer.checked_add(raw_size)?;
        if section_end > length {
            return None;
        }
        end = end.max(section_end);
    }
    (end > 0 && end < length).then_some(end)
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

/// The inner archive as 7-Zip lists it, or why it is not unpacked. Only
/// 7-Zip names the type it opened the file as and where that starts.
fn list_inner_archive(
    setup: &Path,
    offset: u64,
) -> Result<Result<(RarTool, PackageManifest), &'static str>, PackagePreparationError> {
    for tool in rar_tool_candidates()
        .into_iter()
        .filter(|tool| tool.kind() == RarToolKind::SevenZip)
    {
        let mut command = tool.typed_listing_command(setup);
        let output =
            match capture_command_output(&mut command, MAX_LISTING_BYTES, MAX_TOOL_ERROR_BYTES) {
                Ok(output) => output,
                Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
                Err(error) => return Err(PackagePreparationError::adapter(error)),
            };
        if output.stdout.truncated || !output.status.success() {
            return Ok(Err("listing_failed"));
        }
        return Ok(parse_inner_listing(&output.stdout.bytes, offset).map(|inner| (tool, inner)));
    }
    Ok(Err("no_7zip"))
}

/// The entries of a typed 7-Zip listing of an LZH archive starting at
/// `offset`. Entry names must be plain ASCII: 7-Zip prints the installer's
/// Shift-JIS names as raw bytes, which no later step could match. A name the
/// launcher keeps for itself at the top of the archive would meet the
/// launcher's own files wherever the archive is unpacked or placed.
fn parse_inner_listing(output: &[u8], offset: u64) -> Result<PackageManifest, &'static str> {
    let separator = find_line(output, b"----------").ok_or("not_recognized")?;
    let head = String::from_utf8_lossy(&output[..separator]).replace("\r\n", "\n");
    let archive = head
        .rsplit_once("\n--\n")
        .map(|(_, block)| parse_record(block))
        .ok_or("not_recognized")?;
    let typed = archive.get("Type").is_some_and(|value| value == "Lzh")
        && archive
            .get("Offset")
            .and_then(|value| value.parse::<u64>().ok())
            == Some(offset);
    if !typed {
        return Err("not_recognized");
    }
    let entries = std::str::from_utf8(&output[separator..])
        .ok()
        .filter(|entries| entries.is_ascii())
        .ok_or("non_ascii_entry")?
        .replace("\r\n", "\n");
    let records = collect_records(
        entries.split("\n\n"),
        parse_record,
        |record| record.contains_key("Path"),
        MAX_MANIFEST_ENTRIES,
    )
    .map_err(|_| "too_many_entries")?;
    let manifest =
        manifest_from_records(records, ArchiveFormat::Lzh).map_err(|_| "listing_failed")?;
    if manifest.safety != PackageSafety::Safe {
        return Err(
            match manifest.issues.first().map(|issue| issue.code.as_str()) {
                Some("encrypted_archive_entry") => "encrypted_entry",
                Some("archive_symlink") => "link_entry",
                _ => "unsafe_entry",
            },
        );
    }
    if manifest.entries.iter().any(|entry| {
        entry
            .relative_path
            .as_ref()
            .is_some_and(|path| is_reserved_path(path.as_str()))
    }) {
        return Err("reserved_entry");
    }
    let holds_files = manifest.entries.iter().any(|entry| {
        !entry.is_directory
            && entry
                .relative_path
                .as_ref()
                .is_some_and(|path| !matches!(path.as_str(), SETUP_MESSAGE | SETUP_SCRIPT))
    });
    if !holds_files {
        return Err("no_files");
    }
    Ok(manifest)
}

/// Where the line that is exactly `line` starts in `output`.
fn find_line(output: &[u8], line: &[u8]) -> Option<usize> {
    let mut start = 0;
    for (index, byte) in output.iter().enumerate() {
        if *byte == b'\n' {
            let text = &output[start..index];
            let text = text.strip_suffix(b"\r").unwrap_or(text);
            if text == line {
                return Some(start);
            }
            start = index + 1;
        }
    }
    None
}

/// The program the installer's settings start, written in Shift-JIS as
/// `$Command=NAME`.
fn setup_command(script: &Path) -> Result<Option<String>, PackagePreparationError> {
    let mut bytes = Vec::new();
    File::open(script)
        .map_err(PackagePreparationError::adapter)?
        .take(MAX_SETUP_SCRIPT_BYTES)
        .read_to_end(&mut bytes)
        .map_err(PackagePreparationError::adapter)?;
    let (text, _, _) = SHIFT_JIS.decode(&bytes);
    Ok(text.lines().find_map(|line| {
        let (key, value) = line.trim_start().split_once('=')?;
        key.trim_end()
            .eq_ignore_ascii_case("$Command")
            .then(|| value.to_owned())
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LISTING: &str = "\n7-Zip 26.02 (x64)\n\nScanning the drive for archives:\n1 file, 1254 bytes (2 KiB)\n\nListing archive: Setup.exe\n\n--\nPath = Setup.exe\nType = Lzh\nOffset = 1024\nPhysical Size = 230\n\n----------\nPath = !\nFolder = -\nSize = 11\nPacked Size = 11\nCRC = 00009C3B\nMethod = -lh0-\n\nPath = $\nFolder = -\nSize = 81\nPacked Size = 81\nCRC = 00008E62\nMethod = -lh0-\n\nPath = GAME.EXE\nFolder = -\nSize = 7\nPacked Size = 7\nCRC = 000028B2\nMethod = -lh0-\n\nPath = DATA/readme.txt\nFolder = -\nSize = 9\nPacked Size = 9\nCRC = 0000B4CB\nMethod = -lh0-\n\n";

    #[test]
    fn reads_an_lzh_listing_at_the_offset_the_program_ends() {
        let manifest = parse_inner_listing(LISTING.as_bytes(), 1024).expect("listing");

        assert_eq!(manifest.format, ArchiveFormat::Lzh);
        assert_eq!(manifest.file_count, 4);
        assert_eq!(manifest.total_uncompressed_bytes, 108);
        assert_eq!(
            manifest
                .entries
                .iter()
                .filter_map(|entry| entry.relative_path.as_ref())
                .map(RelativePath::as_str)
                .collect::<Vec<_>>(),
            ["!", "$", "GAME.EXE", "DATA/readme.txt"]
        );
        let windows = LISTING.replace('\n', "\r\n");
        assert_eq!(
            parse_inner_listing(windows.as_bytes(), 1024).map(|manifest| manifest.file_count),
            Ok(4)
        );
    }

    #[test]
    fn an_archive_of_another_type_or_place_is_not_recognized() {
        let zip = LISTING.replace("Type = Lzh", "Type = zip");
        assert_eq!(
            parse_inner_listing(zip.as_bytes(), 1024).err(),
            Some("not_recognized")
        );
        assert_eq!(
            parse_inner_listing(LISTING.as_bytes(), 2048).err(),
            Some("not_recognized")
        );
        assert_eq!(
            parse_inner_listing(b"Path = Setup.exe\nType = Lzh\n", 1024).err(),
            Some("not_recognized")
        );
    }

    #[test]
    fn names_that_are_not_plain_ascii_or_safe_are_not_unpacked() {
        let mut shift_jis = LISTING.as_bytes().to_vec();
        let at = LISTING.find("GAME.EXE").expect("name");
        shift_jis.splice(at..at + 4, [0x83, 0x51, 0x81, 0x5b]);
        assert_eq!(
            parse_inner_listing(&shift_jis, 1024).err(),
            Some("non_ascii_entry")
        );
        for unsafe_name in ["../readme.txt", "DATA/../../readme.txt"] {
            let listing = LISTING.replace("DATA/readme.txt", unsafe_name);
            assert_eq!(
                parse_inner_listing(listing.as_bytes(), 1024).err(),
                Some("unsafe_entry"),
                "{unsafe_name}"
            );
        }
        // The same names a package's own listing accepts.
        for name in ["DATA/read?me.txt", "DATA./readme.txt"] {
            let listing = LISTING.replace("DATA/readme.txt", name);
            assert!(
                parse_inner_listing(listing.as_bytes(), 1024).is_ok(),
                "{name}"
            );
        }
    }

    #[test]
    fn names_the_launcher_keeps_at_the_top_are_not_unpacked() {
        for reserved in [
            ".dla-stage.json",
            ".DLA-INSTALLATION.json",
            ".dla-replacement.json",
            ".dla-setup-unpack/readme.txt",
        ] {
            let listing = LISTING.replace("DATA/readme.txt", reserved);
            assert_eq!(
                parse_inner_listing(listing.as_bytes(), 1024).err(),
                Some("reserved_entry"),
                "{reserved}"
            );
        }
        let below = LISTING.replace("DATA/readme.txt", "DATA/.dla-stage.json");
        assert!(parse_inner_listing(below.as_bytes(), 1024).is_ok());
    }

    #[test]
    fn an_installer_of_nothing_but_its_message_and_settings_is_not_unpacked() {
        let end = LISTING.find("Path = GAME.EXE").expect("game entry");
        assert_eq!(
            parse_inner_listing(&LISTING.as_bytes()[..end], 1024).err(),
            Some("no_files")
        );
    }

    #[test]
    fn a_pe32_program_ends_after_its_last_section() {
        let mut head = vec![0_u8; 0x200];
        head[..2].copy_from_slice(b"MZ");
        head[0x3c..0x40].copy_from_slice(&0x40_u32.to_le_bytes());
        head[0x40..0x44].copy_from_slice(b"PE\0\0");
        head[0x46..0x48].copy_from_slice(&2_u16.to_le_bytes());
        head[0x54..0x56].copy_from_slice(&0xe0_u16.to_le_bytes());
        head[0x58..0x5a].copy_from_slice(&0x10b_u16.to_le_bytes());
        let table = 0x58 + 0xe0;
        for (index, (size, pointer)) in [(0x200_u32, 0x200_u32), (0x400, 0x400)].iter().enumerate()
        {
            let section = table + index * 40;
            head[section + 16..section + 20].copy_from_slice(&size.to_le_bytes());
            head[section + 20..section + 24].copy_from_slice(&pointer.to_le_bytes());
        }

        assert_eq!(pe32_overlay(&head, 0x1000), Some(0x800));
        assert_eq!(pe32_overlay(&head, 0x800), None);
        assert_eq!(pe32_overlay(&head, 0x700), None);
        let mut pe32_plus = head.clone();
        pe32_plus[0x58..0x5a].copy_from_slice(&0x20b_u16.to_le_bytes());
        assert_eq!(pe32_overlay(&pe32_plus, 0x1000), None);
        let mut not_pe = head;
        not_pe[0x40] = b'X';
        assert_eq!(pe32_overlay(&not_pe, 0x1000), None);
    }

    #[test]
    fn reads_the_start_program_from_the_shift_jis_settings() {
        let folder = tempfile::tempdir().expect("temporary directory");
        let script = folder.path().join(SETUP_SCRIPT);
        let (bytes, _, _) = SHIFT_JIS.encode(
            "$WindowTitle=ゲーム\r\n$InstallDir=%ProgramFiles%\\ゲーム\r\n$command= SGS.EXE\r\n",
        );
        fs::write(&script, &bytes).expect("settings");

        assert_eq!(
            setup_command(&script).expect("settings"),
            Some(" SGS.EXE".to_owned())
        );
        fs::write(&script, b"$WindowTitle=Game\r\n").expect("settings");
        assert_eq!(setup_command(&script).expect("settings"), None);
    }
}

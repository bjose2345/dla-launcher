//! Programs wrapped in the seller's activation layer (ADR 0092). Under Wine
//! the layer stops at its own message before any of the game runs, so such a
//! game runs only on Windows. Its loader is known by three marks, each read
//! from a small, fixed place: one section named `peC`, one imported library
//! `KeRnEl32.dLl` with exactly four functions, and exactly seven data
//! resources numbered 202 to 213. A check reads at most 2 KiB of the file.

#[cfg(target_os = "linux")]
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
    time::SystemTime,
};
use std::{
    fs::File,
    io::{self, Read, Seek, SeekFrom},
    path::Path,
};

const HEADER_BYTES: u64 = 1024;
const TABLE_BYTES: u64 = 512;
const I386: u16 = 0x014c;
const PE32: u16 = 0x010b;
const SECTION: &[u8; 8] = b"peC\0\0\0\0\0";
const LIBRARY: &[u8] = b"KeRnEl32.dLl";
const FUNCTIONS: [&[u8]; 4] = [
    b"LoadLibraryA",
    b"GetProcAddress",
    b"UnhandledExceptionFilter",
    b"SetUnhandledExceptionFilter",
];
const DATA_RESOURCES: [u32; 7] = [202, 205, 206, 207, 210, 212, 213];
const RCDATA: u32 = 10;
const BY_NUMBER: u32 = 0x8000_0000;
const SUBDIRECTORY: u32 = 0x8000_0000;

/// Whether `program` is wrapped in the layer. A file that cannot be read, is
/// not a 32-bit Windows program or is cut short is not.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn wraps(program: &Path) -> bool {
    carries(program).unwrap_or(false)
}

/// The programs read before, until one of them is another file. The answers
/// stay in memory: a list asks for every work each time it opens.
#[cfg(target_os = "linux")]
#[derive(Clone, Default)]
pub(crate) struct KnownPrograms(Arc<Mutex<HashMap<PathBuf, KnownProgram>>>);

#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
struct KnownProgram {
    bytes: u64,
    modified: SystemTime,
    wrapped: bool,
}

#[cfg(target_os = "linux")]
impl KnownPrograms {
    pub(crate) fn wraps(&self, program: &Path) -> bool {
        let Ok((bytes, modified)) = std::fs::metadata(program)
            .and_then(|metadata| Ok((metadata.len(), metadata.modified()?)))
        else {
            return false;
        };
        let known = || self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let before = known().get(program).copied();
        if let Some(before) = before
            && before.bytes == bytes
            && before.modified == modified
        {
            return before.wrapped;
        }
        let wrapped = wraps(program);
        known().insert(
            program.to_owned(),
            KnownProgram {
                bytes,
                modified,
                wrapped,
            },
        );
        wrapped
    }
}

/// Whether `file` is wrapped in the layer, and an error when it cannot be
/// read. A file that is not a 32-bit Windows program or is cut short is not.
pub(crate) fn carries(file: &Path) -> io::Result<bool> {
    File::open(file).and_then(read)
}

fn read(mut file: impl Read + Seek) -> io::Result<bool> {
    let headers = read_at(&mut file, 0, HEADER_BYTES)?;
    let Some((imports, resources)) = tables(&headers) else {
        return Ok(false);
    };
    let import_table = read_at(&mut file, imports.offset, TABLE_BYTES)?;
    if imports_the_layers_functions(&import_table, imports.rva) != Some(true) {
        return Ok(false);
    }
    let resource_table = read_at(&mut file, resources.offset, TABLE_BYTES)?;
    Ok(holds_the_layers_data(&resource_table) == Some(true))
}

fn read_at(file: &mut (impl Read + Seek), offset: u64, limit: u64) -> io::Result<Vec<u8>> {
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    file.take(limit).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Where a table starts: the program's address of it, and the file's.
struct Place {
    rva: u32,
    offset: u64,
}

/// The import and resource tables of a 32-bit program of one section named
/// as the layer names it, both inside that section's bytes in the file.
fn tables(headers: &[u8]) -> Option<(Place, Place)> {
    if headers.get(..2)? != b"MZ" {
        return None;
    }
    let nt = usize::try_from(u32_at(headers, 0x3c)?).ok()?;
    if headers.get(nt..nt.checked_add(4)?)? != b"PE\0\0"
        || u16_at(headers, nt + 4)? != I386
        || u16_at(headers, nt + 6)? != 1
    {
        return None;
    }
    let optional = nt + 24;
    let optional_size = usize::from(u16_at(headers, nt + 20)?);
    if optional_size < 96 + 3 * 8
        || u16_at(headers, optional)? != PE32
        || u32_at(headers, optional + 92)? < 3
    {
        return None;
    }
    let section = optional + optional_size;
    if headers.get(section..section + 8)? != SECTION {
        return None;
    }
    let address = u32_at(headers, section + 12)?;
    let raw_size = u32_at(headers, section + 16)?;
    let raw_offset = u32_at(headers, section + 20)?;
    let place = |directory: usize| {
        let rva = u32_at(headers, optional + 96 + directory * 8)?;
        let into = rva.checked_sub(address).filter(|into| *into < raw_size)?;
        Some(Place {
            rva,
            offset: u64::from(raw_offset) + u64::from(into),
        })
    };
    Some((place(1)?, place(2)?))
}

fn imports_the_layers_functions(table: &[u8], start: u32) -> Option<bool> {
    let (descriptor, next) = table.get(..40)?.split_at(20);
    let library = name(from(table, start, u32_at(descriptor, 12)?)?)?;
    let thunks = match u32_at(descriptor, 0)? {
        0 => u32_at(descriptor, 16)?,
        first => first,
    };
    let thunks = from(table, start, thunks)?;
    let mut functions = Vec::new();
    for index in 0..=FUNCTIONS.len() {
        let thunk = u32_at(thunks, index * 4)?;
        if thunk == 0 {
            break;
        }
        if thunk & BY_NUMBER != 0 {
            return Some(false);
        }
        functions.push(name(from(table, start, thunk.checked_add(2)?)?)?);
    }
    Some(next.iter().all(|byte| *byte == 0) && library == LIBRARY && functions == FUNCTIONS)
}

fn holds_the_layers_data(table: &[u8]) -> Option<bool> {
    let (_, data) = entries(table, 0)?
        .into_iter()
        .find(|(kind, _)| *kind == RCDATA)?;
    if data & SUBDIRECTORY == 0 {
        return Some(false);
    }
    let numbers = entries(table, usize::try_from(data & !SUBDIRECTORY).ok()?)?
        .into_iter()
        .map(|(number, _)| number)
        .collect::<Vec<_>>();
    Some(numbers == DATA_RESOURCES)
}

/// The entries of one resource directory: each a name or number and where
/// its data or subdirectory is.
fn entries(table: &[u8], at: usize) -> Option<Vec<(u32, u32)>> {
    let count = usize::from(u16_at(table, at.checked_add(12)?)?)
        + usize::from(u16_at(table, at.checked_add(14)?)?);
    (0..count)
        .map(|index| {
            let entry = at.checked_add(16 + index * 8)?;
            Some((u32_at(table, entry)?, u32_at(table, entry + 4)?))
        })
        .collect()
}

/// The table's bytes from the program's address `rva` on, for a table read
/// from the file where the program's address `start` is.
fn from(table: &[u8], start: u32, rva: u32) -> Option<&[u8]> {
    table.get(usize::try_from(rva.checked_sub(start)?).ok()?..)
}

fn name(bytes: &[u8]) -> Option<&[u8]> {
    bytes
        .iter()
        .position(|byte| *byte == 0)
        .map(|end| &bytes[..end])
}

fn u16_at(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        bytes.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        bytes.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::{fs, io::Cursor};

    use tempfile::tempdir;

    use super::*;

    const NT: usize = 0x80;
    const OPTIONAL: usize = NT + 24;
    const SECTION_HEADER: usize = OPTIONAL + 0xe0;
    const RESOURCE_OFFSET: usize = 0x400;
    const IMPORT_OFFSET: usize = 0x1400;
    const IMPORT_RVA: u32 = 0x2000;
    const LIBRARY_NAME: usize = IMPORT_OFFSET + 0x28;
    const THUNKS: usize = IMPORT_OFFSET + 0x40;
    const NAMES: usize = IMPORT_OFFSET + 0x60;

    fn put16(bytes: &mut [u8], at: usize, value: u16) {
        bytes[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put32(bytes: &mut [u8], at: usize, value: u32) {
        bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn rva(offset: usize) -> u32 {
        IMPORT_RVA + u32::try_from(offset - IMPORT_OFFSET).unwrap()
    }

    /// A made-up program with the layer's headers, imports and resources:
    /// one section at address 0x1000, from 0x400 in the file, holding the
    /// resource table at its start and the import table at 0x2000.
    fn program(functions: &[&[u8]], data: &[u32]) -> Vec<u8> {
        let mut bytes = vec![0u8; IMPORT_OFFSET + 0x400];
        bytes[..2].copy_from_slice(b"MZ");
        put32(&mut bytes, 0x3c, NT as u32);
        bytes[NT..NT + 4].copy_from_slice(b"PE\0\0");
        put16(&mut bytes, NT + 4, I386);
        put16(&mut bytes, NT + 6, 1);
        put16(&mut bytes, NT + 20, 0xe0);
        put16(&mut bytes, OPTIONAL, PE32);
        put32(&mut bytes, OPTIONAL + 92, 16);
        put32(&mut bytes, OPTIONAL + 104, IMPORT_RVA);
        put32(&mut bytes, OPTIONAL + 112, 0x1000);
        bytes[SECTION_HEADER..SECTION_HEADER + 8].copy_from_slice(SECTION);
        put32(&mut bytes, SECTION_HEADER + 8, 0x1400);
        put32(&mut bytes, SECTION_HEADER + 12, 0x1000);
        put32(&mut bytes, SECTION_HEADER + 16, 0x1400);
        put32(&mut bytes, SECTION_HEADER + 20, RESOURCE_OFFSET as u32);

        put16(&mut bytes, RESOURCE_OFFSET + 14, 2);
        put32(&mut bytes, RESOURCE_OFFSET + 16, 3);
        put32(&mut bytes, RESOURCE_OFFSET + 20, SUBDIRECTORY | 0x100);
        put32(&mut bytes, RESOURCE_OFFSET + 24, RCDATA);
        put32(&mut bytes, RESOURCE_OFFSET + 28, SUBDIRECTORY | 0x40);
        let data_directory = RESOURCE_OFFSET + 0x40;
        put16(&mut bytes, data_directory + 14, data.len() as u16);
        for (index, number) in data.iter().enumerate() {
            put32(&mut bytes, data_directory + 16 + index * 8, *number);
            put32(&mut bytes, data_directory + 20 + index * 8, 0x200);
        }

        put32(&mut bytes, IMPORT_OFFSET + 12, rva(LIBRARY_NAME));
        put32(&mut bytes, IMPORT_OFFSET + 16, rva(THUNKS));
        bytes[LIBRARY_NAME..LIBRARY_NAME + LIBRARY.len()].copy_from_slice(LIBRARY);
        let mut at = NAMES;
        for (index, function) in functions.iter().enumerate() {
            put32(&mut bytes, THUNKS + index * 4, rva(at));
            bytes[at + 2..at + 2 + function.len()].copy_from_slice(function);
            at += 2 + function.len() + 1;
        }
        bytes
    }

    pub(crate) fn wrapped_program() -> Vec<u8> {
        program(&FUNCTIONS, &DATA_RESOURCES)
    }

    fn carries(bytes: &[u8]) -> bool {
        read(Cursor::new(bytes)).unwrap()
    }

    #[test]
    fn knows_the_layer_by_its_section_imports_and_data() {
        let folder = tempdir().unwrap();
        let path = folder.path().join("Game.exe");
        fs::write(&path, wrapped_program()).unwrap();
        assert!(wraps(&path));

        let mut named_twice = wrapped_program();
        put32(&mut named_twice, IMPORT_OFFSET, rva(THUNKS));
        assert!(carries(&named_twice));
    }

    #[test]
    fn a_program_that_differs_in_any_mark_is_not_the_layer() {
        let patched = |patch: &dyn Fn(&mut Vec<u8>)| {
            let mut bytes = wrapped_program();
            patch(&mut bytes);
            bytes
        };
        let mut others = vec![
            patched(&|bytes| {
                bytes[SECTION_HEADER..SECTION_HEADER + 8].copy_from_slice(b".text\0\0\0")
            }),
            patched(&|bytes| {
                bytes[SECTION_HEADER..SECTION_HEADER + 8].copy_from_slice(b"yC\0\0\0\0\0\0")
            }),
            patched(&|bytes| put16(bytes, NT + 6, 2)),
            patched(&|bytes| put16(bytes, NT + 4, 0x8664)),
            patched(&|bytes| put16(bytes, OPTIONAL, 0x020b)),
            patched(&|bytes| put16(bytes, NT + 20, 0x60)),
            patched(&|bytes| put32(bytes, OPTIONAL + 104, 0x9000)),
            patched(&|bytes| {
                bytes[LIBRARY_NAME..LIBRARY_NAME + 12].copy_from_slice(b"KERNEL32.dll")
            }),
            patched(&|bytes| {
                bytes.copy_within(IMPORT_OFFSET..IMPORT_OFFSET + 20, IMPORT_OFFSET + 20)
            }),
            patched(&|bytes| put32(bytes, THUNKS, BY_NUMBER | 1)),
        ];
        others.extend([
            program(&FUNCTIONS[..3], &DATA_RESOURCES),
            program(
                &[FUNCTIONS[1], FUNCTIONS[0], FUNCTIONS[2], FUNCTIONS[3]],
                &DATA_RESOURCES,
            ),
            program(
                &[&FUNCTIONS[..], &[b"ExitProcess".as_slice()]].concat(),
                &DATA_RESOURCES,
            ),
            program(&FUNCTIONS, &DATA_RESOURCES[..6]),
            program(&FUNCTIONS, &[&DATA_RESOURCES[..], &[214]].concat()),
            program(&FUNCTIONS, &[]),
        ]);
        for (index, other) in others.iter().enumerate() {
            assert!(!carries(other), "variant {index}");
        }
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_a_program_or_is_cut_short_is_not_the_layer() {
        let folder = tempdir().unwrap();
        assert!(!wraps(&folder.path().join("missing.exe")));
        assert!(!wraps(folder.path()));
        for content in [
            &b""[..],
            b"MZ",
            b"plain text, not a program",
            b"\x7fELF\x02\x01\x01",
        ] {
            let path = folder.path().join("other.exe");
            fs::write(&path, content).unwrap();
            assert!(!wraps(&path));
        }

        let whole = wrapped_program();
        let needed = NAMES
            + FUNCTIONS
                .iter()
                .map(|function| 2 + function.len() + 1)
                .sum::<usize>();
        for length in 0..needed {
            assert!(!carries(&whole[..length]), "cut at {length}");
        }
        assert!(carries(&whole[..needed]));
    }
}

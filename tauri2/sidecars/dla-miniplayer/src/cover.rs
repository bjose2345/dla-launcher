//! The cover comes only from a file the launcher names. The bytes are read once, here, and handed
//! to GPUI as data: a path or string given to GPUI's `img` would be a URI it may fetch.

use std::fs::File;
use std::io::Read;
use std::path::Path;

pub const MAX_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_SIDE: u32 = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cover {
    pub format: Format,
    pub bytes: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    NotAbsolute,
    Unreadable,
    NotAFile,
    TooLarge,
    UnknownFormat,
    BadSize,
}

pub fn load(path: &Path) -> Result<Cover, Refused> {
    if !path.is_absolute() {
        return Err(Refused::NotAbsolute);
    }
    // Checked before opening: opening a FIFO would wait for a writer.
    let metadata = std::fs::metadata(path).map_err(|_| Refused::Unreadable)?;
    if !metadata.is_file() {
        return Err(Refused::NotAFile);
    }
    if metadata.len() > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    File::open(path)
        .and_then(|file| file.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| Refused::Unreadable)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(Refused::TooLarge);
    }
    let (format, width, height) = inspect(&bytes)?;
    if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        return Err(Refused::BadSize);
    }
    Ok(Cover { format, bytes })
}

/// The format and size from the header alone, so that a small file announcing a huge picture is
/// refused before anything decodes it.
pub fn inspect(bytes: &[u8]) -> Result<(Format, u32, u32), Refused> {
    if let Some((width, height)) = png_size(bytes) {
        return Ok((Format::Png, width, height));
    }
    if let Some((width, height)) = jpeg_size(bytes) {
        return Ok((Format::Jpeg, width, height));
    }
    Err(Refused::UnknownFormat)
}

fn png_size(bytes: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
    if bytes.get(..8)? != SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

fn jpeg_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2)? != [0xFF, 0xD8] {
        return None;
    }
    let mut index = 2;
    loop {
        if *bytes.get(index)? != 0xFF {
            return None;
        }
        while *bytes.get(index)? == 0xFF {
            index += 1;
        }
        let marker = *bytes.get(index)?;
        index += 1;
        match marker {
            0x01 | 0xD0..=0xD8 => continue,
            0xD9 | 0xDA => return None,
            _ => {}
        }
        let length = usize::from(u16::from_be_bytes([
            *bytes.get(index)?,
            *bytes.get(index + 1)?,
        ]));
        if length < 2 {
            return None;
        }
        let is_frame = matches!(marker, 0xC0..=0xCF) && !matches!(marker, 0xC4 | 0xC8 | 0xCC);
        if is_frame {
            let height = u16::from_be_bytes([*bytes.get(index + 3)?, *bytes.get(index + 4)?]);
            let width = u16::from_be_bytes([*bytes.get(index + 5)?, *bytes.get(index + 6)?]);
            return Some((u32::from(width), u32::from(height)));
        }
        index += length;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 0, 0, 0, 13];
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn jpeg(width: u16, height: u16) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xD8];
        bytes.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        bytes.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        bytes.extend_from_slice(&[0xFF, 0xC4, 0x00, 0x03, 0x00]);
        bytes.extend_from_slice(&[0xFF, 0xFF, 0xC2, 0x00, 0x11, 0x08]);
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&[3, 1, 0x22, 0, 2, 0x11, 1, 3, 0x11, 1]);
        bytes
    }

    #[test]
    fn reads_png_and_jpeg_sizes_from_the_header() {
        assert_eq!(inspect(&png(128, 96)), Ok((Format::Png, 128, 96)));
        assert_eq!(inspect(&jpeg(560, 420)), Ok((Format::Jpeg, 560, 420)));
    }

    #[test]
    fn refuses_other_and_broken_files() {
        assert_eq!(inspect(b"GIF89a....."), Err(Refused::UnknownFormat));
        assert_eq!(inspect(&png(1, 1)[..20]), Err(Refused::UnknownFormat));
        assert_eq!(
            inspect(&[0xFF, 0xD8, 0xFF, 0xDA, 0, 2]),
            Err(Refused::UnknownFormat)
        );
        assert_eq!(
            inspect(&[0xFF, 0xD8, 0xFF, 0xE0, 0, 1]),
            Err(Refused::UnknownFormat)
        );
        let mut cut = jpeg(10, 10);
        cut.truncate(cut.len() - 12);
        assert_eq!(inspect(&cut), Err(Refused::UnknownFormat));
        assert_eq!(inspect(&[]), Err(Refused::UnknownFormat));
    }

    #[test]
    fn loads_only_absolute_regular_small_pictures() {
        let folder =
            std::env::temp_dir().join(format!("dla-miniplayer-cover-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let good = folder.join("good.png");
        std::fs::write(&good, png(128, 128)).unwrap();
        let huge = folder.join("huge.png");
        std::fs::write(&huge, png(20_000, 20_000)).unwrap();
        let text = folder.join("cover.txt");
        std::fs::write(&text, b"not a picture").unwrap();

        assert_eq!(load(&good).map(|cover| cover.format), Ok(Format::Png));
        assert_eq!(load(&huge), Err(Refused::BadSize));
        assert_eq!(load(&text), Err(Refused::UnknownFormat));
        assert_eq!(load(&folder), Err(Refused::NotAFile));
        assert_eq!(load(&folder.join("missing.png")), Err(Refused::Unreadable));
        assert_eq!(load(Path::new("good.png")), Err(Refused::NotAbsolute));

        std::fs::remove_dir_all(&folder).unwrap();
    }
}

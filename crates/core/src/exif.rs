//! The small preview a camera puts in a JPEG's EXIF data, found in the start of the file, and the
//! way round it is to be shown. Every offset comes from a file that is not trusted.

use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Where the preview is in the bytes given, and the EXIF orientation, 1 to 8.
    Preview(Range<usize>, u32),
    /// The answer needs at least this many bytes of the file.
    More(usize),
    /// There is no preview in this file.
    Nothing,
}

/// Looks for the preview in `head`, the first bytes of a JPEG.
pub fn preview(head: &[u8]) -> Found {
    if head.len() < 2 {
        return Found::More(2);
    }
    if head[..2] != [0xff, 0xd8] {
        return Found::Nothing;
    }
    let mut at = 2;
    loop {
        let Some(&[mark, kind, high, low]) = head.get(at..at + 4) else {
            return Found::More(at + 4);
        };
        // The picture data starts at 0xda: no EXIF follows it.
        if mark != 0xff || kind == 0xda || kind == 0xd9 {
            return Found::Nothing;
        }
        let length = usize::from(u16::from_be_bytes([high, low]));
        if length < 2 {
            return Found::Nothing;
        }
        let end = at + 2 + length;
        if kind == 0xe1 {
            let start = at + 4;
            match head.get(start..start + 6) {
                None => return Found::More(end),
                Some(b"Exif\0\0") => {
                    let Some(tiff) = head.get(start + 6..end) else {
                        return Found::More(end);
                    };
                    return match read(tiff) {
                        Some((r, turned)) => {
                            Found::Preview(start + 6 + r.start..start + 6 + r.end, turned)
                        }
                        None => Found::Nothing,
                    };
                }
                Some(_) => {}
            }
        }
        at = end;
    }
}

/// The preview and orientation in an EXIF block, which is laid out as a TIFF file.
fn read(tiff: &[u8]) -> Option<(Range<usize>, u32)> {
    let big = match tiff.get(..4)? {
        b"MM\0*" => true,
        b"II*\0" => false,
        _ => return None,
    };
    let short = |at: usize| {
        let b: [u8; 2] = tiff.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    };
    let long = |at: usize| {
        let b: [u8; 4] = tiff.get(at..at.checked_add(4)?)?.try_into().ok()?;
        let v = if big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        };
        usize::try_from(v).ok()
    };
    // A directory is a count, that many 12-byte entries, and the offset of the next one.
    let entries = |dir: usize| {
        let count = usize::from(short(dir)?);
        Some((0..count).map(move |i| dir + 2 + 12 * i))
    };
    let value = |entry: usize| match short(entry + 2)? {
        3 => short(entry + 8).map(usize::from),
        4 => long(entry + 8),
        _ => None,
    };
    let first = long(4)?;
    let mut turned = 1;
    for entry in entries(first)? {
        if short(entry)? == 0x0112 {
            turned = value(entry).filter(|v| (1..=8).contains(v))? as u32;
        }
    }
    let second = long(first.checked_add(2 + 12 * usize::from(short(first)?))?)?;
    if second == 0 {
        return None;
    }
    let (mut at, mut length) = (None, None);
    for entry in entries(second)? {
        match short(entry)? {
            0x0201 => at = value(entry),
            0x0202 => length = value(entry),
            _ => {}
        }
    }
    let range = at?..at?.checked_add(length?)?;
    tiff.get(range.clone())?
        .starts_with(&[0xff, 0xd8])
        .then_some((range, turned))
}

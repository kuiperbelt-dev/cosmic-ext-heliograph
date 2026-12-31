//! Small pictures of the pictures on the phone, asked of the daemon for the rows in view and kept
//! in memory only. The data is the phone's and is not trusted.

use crate::gallery;
use crate::model::PhoneEntry;
use cosmic::widget::image::Handle;
use image::metadata::Orientation;
use std::collections::{HashMap, HashSet, VecDeque};

/// Asked for at once.
const AT_ONCE: usize = 3;
/// What is kept: cut to the shape of a grid cell's picture, at about twice the size it is drawn.
const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;
/// The most the kept pictures may take, unless those in view take more.
const LIMIT: usize = 32 * 1024 * 1024;
/// The most memory decoding one may need.
const DECODE: u64 = 64 * 1024 * 1024;
/// A picture that is not a JPEG has no preview, and only one this small is read whole.
const WHOLE: u64 = 8 * 1024 * 1024;

/// A picture as it was listed: one that changes on the phone is read again.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Key {
    pub device: String,
    pub path: String,
    pub size: u64,
    pub phone_time: u32,
}

/// Whether a preview can be had for an entry.
pub fn possible(e: &PhoneEntry) -> bool {
    let ending = e.name.rsplit_once('.').map(|(_, x)| x.to_ascii_lowercase());
    !e.folder
        && match ending.as_deref() {
            Some("jpg" | "jpeg") => true,
            Some("png" | "webp" | "gif") => e.size <= WHOLE,
            _ => false,
        }
}

#[derive(Debug, Clone)]
pub struct Small {
    pub handle: Handle,
    bytes: usize,
}

/// The preview in `data`, cut to shape and turned by the EXIF orientation given, or by the data's own when that
/// is 0.
pub fn decode(data: &[u8], turned: u32) -> Option<Small> {
    let turned = u8::try_from(turned).ok().and_then(Orientation::from_exif);
    let picture = gallery::decode_bytes(data, DECODE, turned)?;
    let cut = picture.resize_to_fill(WIDTH, HEIGHT, image::imageops::FilterType::Triangle);
    let pixels = cut.into_rgba8().into_raw();
    Some(Small {
        bytes: pixels.len(),
        handle: Handle::from_rgba(WIDTH, HEIGHT, pixels),
    })
}

#[derive(Debug, Default)]
pub struct Previews {
    /// `None` for a file that has none.
    kept: HashMap<Key, Option<Small>>,
    /// The kept pictures, oldest first.
    order: VecDeque<Key>,
    bytes: usize,
    asked: HashSet<Key>,
    /// The pictures in view, which are never dropped.
    in_view: HashSet<Key>,
}

impl Previews {
    pub fn get(&self, key: &Key) -> Option<&Handle> {
        self.kept.get(key)?.as_ref().map(|s| &s.handle)
    }

    /// Of the pictures in view, those to ask for now.
    pub fn next(&mut self, in_view: impl Iterator<Item = Key>) -> Vec<Key> {
        let mut out = Vec::new();
        self.in_view.clear();
        for key in in_view {
            let wanted = self.asked.len() < AT_ONCE && !self.kept.contains_key(&key);
            if wanted && self.asked.insert(key.clone()) {
                out.push(key.clone());
            }
            self.in_view.insert(key);
        }
        out
    }

    pub fn arrived(&mut self, key: Key, picture: Option<Small>) {
        self.asked.remove(&key);
        if let Some(p) = &picture {
            self.bytes += p.bytes;
            self.order.push_back(key.clone());
        }
        let old = self.kept.insert(key, picture);
        self.bytes -= old.flatten().map_or(0, |p| p.bytes);
        while self.bytes > LIMIT {
            let oldest = self.order.iter().position(|k| !self.in_view.contains(k));
            let Some(oldest) = oldest.and_then(|i| self.order.remove(i)) else {
                break;
            };
            let gone = self.kept.remove(&oldest).flatten();
            self.bytes -= gone.map_or(0, |p| p.bytes);
        }
    }

    /// Lets the files without a picture be asked for again.
    pub fn retry(&mut self) {
        self.kept.retain(|_, p| p.is_some());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use heliograph_core::exif::{self, Found};

    /// A picture from the phone may claim any size and stop anywhere.
    #[test]
    fn hostile_pictures_give_none() {
        // A PNG of 100,000 by 100,000 pixels, with next to no data.
        let mut huge = vec![0x89, b'P', b'N', b'G', 13, 10, 26, 10, 0, 0, 0, 13];
        huge.extend(*b"IHDR");
        huge.extend(100_000u32.to_be_bytes());
        huge.extend(100_000u32.to_be_bytes());
        huge.extend([8, 6, 0, 0, 0, 0x8c, 0x0f, 0x2d, 0x9c]);
        huge.extend([0, 0, 0, 0, b'I', b'D', b'A', b'T', 0x35, 0xaf, 0x06, 0x1e]);
        assert!(decode(&huge, 0).is_none());

        // A JPEG that states 65,535 by 65,535 pixels and ends there.
        let start_of_frame = [
            0xff, 0xd8, 0xff, 0xc0, 0, 17, 8, 0xff, 0xff, 0xff, 0xff, 3, 1, 0x22, 0, 2, 0x11, 1, 3,
            0x11, 1, 0xff, 0xda,
        ];
        assert!(decode(&start_of_frame, 6).is_none());

        // EXIF whose offsets point far outside, cut off at every length.
        let mut exif = vec![0xff, 0xd8, 0xff, 0xe1, 0, 64];
        exif.extend(*b"Exif\0\0MM\0*");
        exif.extend([0, 0, 0, 8, 0, 0, 0, 0, 0, 14, 0, 2]);
        exif.extend([2, 1, 0, 4, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xf0]);
        exif.extend([2, 2, 0, 4, 0, 0, 0, 1, 0xff, 0xff, 0xff, 0xf0]);
        exif.resize(68, 0);
        for end in 0..exif.len() {
            assert!(!matches!(exif::preview(&exif[..end]), Found::Preview(..)));
        }
        assert_eq!(exif::preview(&exif), Found::Nothing);
    }
}

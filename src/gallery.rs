//! The latest pictures of a phone's folder on this computer, and small copies of them to show.
//! Everything here reads the disk and belongs off the thread that draws.

use crate::thumbnails;
use futures::channel::mpsc;
use futures::stream::Stream;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::metadata::Orientation;
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader};
use std::io::{BufRead, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// A thumbnail's size in pixels: twice the size it is drawn at.
pub const THUMB_W: u32 = 300;
pub const THUMB_H: u32 = 208;

const PICTURES: [&str; 7] = ["jpg", "jpeg", "png", "webp", "gif", "heic", "heif"];
const VIDEOS: [&str; 6] = ["mp4", "mov", "3gp", "mkv", "webm", "avi"];

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct File {
    pub path: PathBuf,
    pub time_ms: i64,
    pub video: bool,
}

#[derive(Debug, Clone)]
pub struct Thumb {
    pub file: File,
    /// `None` when no small copy can be made.
    pub pixels: Option<cosmic::widget::image::Handle>,
    /// No more is to be done for this file: a video whose thumbnail is still to be made is not.
    pub tried: bool,
}

/// Whether a name is a picture's (`false`) or a video's (`true`).
pub fn kind(name: &str) -> Option<bool> {
    let ending = name.rsplit_once('.')?.1.to_ascii_lowercase();
    if PICTURES.contains(&ending.as_str()) {
        return Some(false);
    }
    VIDEOS.contains(&ending.as_str()).then_some(true)
}

/// The pictures and videos in `dir` and two folders below it (year and month), newest first.
/// Hidden files are left out.
fn walk(dir: &Path, depth: u8, out: &mut Vec<File>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if meta.is_dir() {
            if depth > 0 {
                walk(&entry.path(), depth - 1, out);
            }
        } else if let Some(video) = kind(name) {
            let time_ms = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_millis() as i64);
            out.push(File {
                path: entry.path(),
                time_ms,
                video,
            });
        }
    }
}

pub fn latest(folder: &Path, count: usize) -> Vec<File> {
    let mut all = Vec::new();
    walk(folder, 2, &mut all);
    all.sort_by(|a, b| b.time_ms.cmp(&a.time_ms).then(a.path.cmp(&b.path)));
    all.truncate(count);
    all
}

/// Longest side a picture may state before it is refused unread.
const SIDE: u32 = 20_000;

/// Decodes a picture that needs `most` bytes of memory at the most, turned as `turned` says, else
/// as its own data does. The data is not trusted: its stated size is checked before room is made.
fn decode<R: BufRead + Seek>(
    reader: ImageReader<R>,
    most: u64,
    turned: Option<Orientation>,
) -> Option<DynamicImage> {
    let mut reader = reader.with_guessed_format().ok()?;
    let mut limits = image::Limits::default();
    limits.max_alloc = Some(most);
    limits.max_image_width = Some(SIDE);
    limits.max_image_height = Some(SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let (width, height) = decoder.dimensions();
    if width > SIDE || height > SIDE || decoder.total_bytes() > most {
        return None;
    }
    let turned = turned.or_else(|| decoder.orientation().ok());
    let mut picture = DynamicImage::from_decoder(decoder).ok()?;
    if let Some(turned) = turned {
        picture.apply_orientation(turned);
    }
    Some(picture)
}

pub fn decode_file(path: &Path, most: u64) -> Option<DynamicImage> {
    decode(ImageReader::open(path).ok()?, most, None)
}

/// Whether `as_png` takes a file of this name.
pub fn is_picture(path: &Path) -> bool {
    ImageFormat::from_path(path).is_ok_and(|f| f.reading_enabled())
}

/// The picture as a PNG, the one kind that every program can paste, turned the right way up. `None`
/// for one that is too large to paste.
pub fn as_png(path: &Path) -> Option<Vec<u8>> {
    let png = ImageReader::open(path).ok()?.with_guessed_format().ok()?;
    if png.format() == Some(ImageFormat::Png) {
        let small = std::fs::metadata(path).is_ok_and(|m| m.len() <= 64 * 1024 * 1024);
        return small.then(|| std::fs::read(path).ok()).flatten();
    }
    let mut out = Vec::new();
    let encoder =
        PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Adaptive);
    decode_file(path, 512 * 1024 * 1024)?
        .write_with_encoder(encoder)
        .ok()?;
    Some(out)
}

pub fn decode_bytes(data: &[u8], most: u64, turned: Option<Orientation>) -> Option<DynamicImage> {
    decode(ImageReader::new(Cursor::new(data)), most, turned)
}

/// The picture cut to the thumbnail's shape.
fn small(picture: &DynamicImage) -> cosmic::widget::image::Handle {
    let cut = picture.resize_to_fill(THUMB_W, THUMB_H, image::imageops::FilterType::Triangle);
    let pixels = cut.into_rgba8().into_raw();
    cosmic::widget::image::Handle::from_rgba(THUMB_W, THUMB_H, pixels)
}

/// The latest pictures with their small copies. One that is in `known` unchanged is not read
/// again. A video gets the thumbnail that is there, and is left `tried: false` without one.
fn load(folder: &Path, count: usize, known: &[Thumb]) -> Vec<Thumb> {
    latest(folder, count)
        .into_iter()
        .map(|file| match known.iter().find(|t| t.file == file) {
            Some(t) => t.clone(),
            None => {
                let picture = if file.video {
                    thumbnails::cached(&file.path)
                } else {
                    decode_file(&file.path, 512 * 1024 * 1024)
                };
                Thumb {
                    pixels: picture.as_ref().map(small),
                    tried: !file.video || picture.is_some(),
                    file,
                }
            }
        })
        .collect()
}

/// The latest pictures of `folder`, read off the thread that draws: first what can be shown at
/// once, then once more for each video thumbnail that is made. The flag marks the last.
pub fn load_aside(
    folder: PathBuf,
    count: usize,
    known: Vec<Thumb>,
) -> impl Stream<Item = (Vec<Thumb>, bool)> {
    let (out, results) = mpsc::unbounded();
    tokio::task::spawn_blocking(move || {
        let mut thumbs = load(&folder, count, &known);
        let mut left = thumbs.iter().filter(|t| !t.tried).count();
        let _ = out.unbounded_send((thumbs.clone(), left == 0));
        for i in 0..thumbs.len() {
            if thumbs[i].tried {
                continue;
            }
            thumbs[i].pixels = thumbnails::make(&thumbs[i].file.path).as_ref().map(small);
            thumbs[i].tried = true;
            left -= 1;
            if out.unbounded_send((thumbs.clone(), left == 0)).is_err() {
                return;
            }
        }
    });
    results
}

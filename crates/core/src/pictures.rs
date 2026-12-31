//! Copying one picture from the phone into the folder kept for it, and the names used there.
//!
//! The folder holds a marker file. Nothing is written unless the marker is there, so a drive that
//! is not mounted leaves its empty mount point alone.

use crate::sftp::{Cause, Entry, PhoneFiles};
use chrono::{Local, TimeZone};
use futures_util::stream::{self, Stream, StreamExt};
use russh_sftp::protocol::SftpHandle;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

pub(crate) const MARKER_PREFIX: &str = ".heliograph-";
/// The most the app's server returns for one read.
const CHUNK: u32 = 63 * 1024;
/// Reads under way at once. The server answers each one tens of milliseconds late when it is
/// alone on the wire. Together 3 MB: more gains little on good Wi-Fi, and on very slow Wi-Fi the
/// last answer has to come before the time limit of a request.
const AHEAD: usize = 48;
/// What `pieces` has under way at once.
pub(crate) const BATCH: u64 = CHUNK as u64 * AHEAD as u64;
const CHECK: u64 = 64 * 1024;
/// Left free on the disk the pictures go to.
const RESERVE: u64 = 1 << 30;

const KINDS: &[&str] = &[
    "jpg", "jpeg", "heic", "heif", "png", "dng", "gif", "webp", "mp4", "mov", "mkv", "3gp",
];

/// A picture or video the camera has finished naming, under a plain file name.
pub(crate) fn is_picture(name: &str) -> bool {
    crate::share::plain_file_name(name).is_some()
        && !name.starts_with('.')
        && name
            .rsplit_once('.')
            .is_some_and(|(_, ext)| KINDS.contains(&ext.to_ascii_lowercase().as_str()))
}

/// What a picture is remembered by once it is here.
pub(crate) fn key(e: &Entry) -> String {
    let h = Sha256::digest(format!("{}\0{}\0{}", e.name, e.size, e.mtime));
    hex::encode(&h[..16])
}

/// A phone's name as the name of a folder, on this computer and on a network drive.
pub(crate) fn folder_name(phone: &str) -> String {
    let mut s = String::new();
    for c in phone.chars().filter(|c| !crate::packet::invisible(*c)) {
        let c = if "/\\<>:\"|?*".contains(c) { '_' } else { c };
        // A numbered suffix still fits in a file name's 255 bytes.
        if s.len() + c.len_utf8() > 200 {
            break;
        }
        s.push(c);
    }
    let s = s.trim_matches(|c: char| c == '.' || c.is_whitespace());
    if s.is_empty() {
        "Phone".into()
    } else {
        s.into()
    }
}

/// The destination of one phone's pictures.
pub(crate) struct Dest<'a> {
    pub base: &'a Path,
    /// The marker file's name and content.
    pub marker: &'a str,
    pub token: &'a str,
    /// True once the copy is no longer wanted.
    pub canceled: &'a dyn Fn() -> bool,
}

impl Dest<'_> {
    pub(crate) fn ready(&self) -> Result<(), Cause> {
        if (self.canceled)() {
            return Err("canceled");
        }
        match fs::read_to_string(self.base.join(self.marker)) {
            Ok(t) if t.trim() == self.token => Ok(()),
            _ => Err("folder-missing"),
        }
    }

    /// `<base>/<year>/<month>` for a file time, created one level at a time so a base that has
    /// gone away is not made again.
    fn month_dir(&self, mtime: u32) -> Result<PathBuf, Cause> {
        let t = Local
            .timestamp_opt(i64::from(mtime), 0)
            .earliest()
            .ok_or("bad-time")?;
        let year = self.base.join(t.format("%Y").to_string());
        let month = year.join(t.format("%m").to_string());
        self.ready()?;
        for dir in [&year, &month] {
            match fs::create_dir(dir) {
                Err(e) if !(e.kind() == io::ErrorKind::AlreadyExists && dir.is_dir()) => {
                    return Err(disk(e));
                }
                _ => {}
            }
        }
        Ok(month)
    }
}

/// The bytes a user can still write there; `None` where the filesystem does not say.
fn free_space(dir: &Path) -> Option<u64> {
    let s = rustix::fs::statvfs(dir).ok()?;
    (s.f_blocks > 0).then(|| s.f_bavail.saturating_mul(s.f_frsize))
}

/// Fails when `size` more bytes there would leave less than `RESERVE` free.
pub(crate) fn room_for(dir: &Path, size: u64) -> Result<(), Cause> {
    match free_space(dir) {
        Some(free) if free < size.saturating_add(RESERVE) => Err("disk-full"),
        _ => Ok(()),
    }
}

pub(crate) fn disk(e: io::Error) -> Cause {
    match e.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => "disk-full",
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => "disk-denied",
        _ => "disk",
    }
}

pub(crate) async fn read_exact(
    phone: &PhoneFiles,
    h: &SftpHandle,
    offset: u64,
    len: u64,
) -> Result<Vec<u8>, Cause> {
    let mut out = vec![];
    while (out.len() as u64) < len {
        let want = (len - out.len() as u64).min(u64::from(CHUNK)) as u32;
        let d = phone.read(h, offset + out.len() as u64, want).await?;
        if d.is_empty() {
            return Err("shorter-than-listed");
        }
        out.extend(d);
    }
    Ok(out)
}

/// The bytes `from..size` of an open file, in order and in pieces, with several reads on the way at
/// once.
pub(crate) fn pieces<'a>(
    phone: &'a PhoneFiles,
    h: &'a SftpHandle,
    from: u64,
    size: u64,
) -> impl Stream<Item = Result<Vec<u8>, Cause>> + Unpin + 'a {
    stream::iter((from..size).step_by(CHUNK as usize))
        .map(move |at| Box::pin(read_exact(phone, h, at, (size - at).min(u64::from(CHUNK)))))
        .buffered(AHEAD)
}

fn local_range(f: &mut File, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    f.seek(SeekFrom::Start(offset))?;
    let mut v = vec![0; len as usize];
    f.read_exact(&mut v)?;
    Ok(v)
}

/// Removes this phone's unfinished copies of pictures that are not in `listed`, their keys: ones
/// deleted or changed on the phone before they had arrived. Only the month folders are looked at.
pub(crate) fn remove_stale_parts(dest: &Dest<'_>, tag: &str, listed: &HashSet<String>) {
    if dest.ready().is_err() {
        return;
    }
    let folders = |dir: &Path, digits: usize| {
        fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter(move |e| {
                e.file_type().is_ok_and(|t| t.is_dir())
                    && e.file_name()
                        .to_str()
                        .is_some_and(|n| n.len() == digits && n.bytes().all(|b| b.is_ascii_digit()))
            })
            .map(|e| e.path())
    };
    let prefix = format!(".part-{tag}-");
    for month in folders(dest.base, 4).flat_map(|year| folders(&year, 2)) {
        for e in fs::read_dir(month).into_iter().flatten().flatten() {
            let name = e.file_name();
            let key = name.to_str().and_then(|n| n.strip_prefix(&prefix));
            if key.is_some_and(|k| !listed.contains(k)) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// Copies one picture: into a hidden temporary file (continuing an earlier one), checked against
/// the phone, given the phone's time, then renamed. `tag` keeps phones' temporary files apart.
/// `progress` hears how many bytes of the picture are here. A picture whose content `known` has
/// by its SHA-256 is not placed. Returns that hash, and whether the picture was placed.
pub(crate) async fn copy(
    phone: &PhoneFiles,
    dest: &Dest<'_>,
    dir: &str,
    e: &Entry,
    tag: &str,
    known: &dyn Fn(&str) -> bool,
    progress: &mut dyn FnMut(u64),
) -> Result<(String, bool), Cause> {
    let remote = format!("{dir}/{}", e.name);
    let h = phone.open(&remote).await?;
    let month = dest.month_dir(e.mtime)?;
    let part = month.join(format!(".part-{tag}-{}", key(e)));
    if part.is_symlink() {
        fs::remove_file(&part).map_err(disk)?;
    }
    let begun = fs::metadata(&part).map_or(0, |m| m.len());
    room_for(&month, e.size.saturating_sub(begun))?;
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .map_err(disk)?;
    let mut have = f.metadata().map_err(disk)?.len();
    if have > e.size {
        have = 0;
    }
    if have > 0 {
        let n = have.min(CHECK);
        let there = read_exact(phone, &h, have - n, n).await?;
        if local_range(&mut f, have - n, n).map_err(disk)? != there {
            have = 0;
        }
    }
    f.set_len(have).map_err(disk)?;
    let mut hash = Sha256::new();
    f.seek(SeekFrom::Start(0)).map_err(disk)?;
    io::copy(&mut (&mut f).take(have), &mut hash).map_err(disk)?;
    let mut chunks = 0u32;
    let mut reads = pieces(phone, &h, have, e.size);
    while let Some(data) = reads.next().await {
        let data = data?;
        hash.update(&data);
        f.write_all(&data).map_err(disk)?;
        have = f.stream_position().map_err(disk)?;
        progress(have);
        chunks += 1;
        if chunks.is_multiple_of(256) {
            dest.ready()?;
        } else if (dest.canceled)() {
            return Err("canceled");
        }
    }
    drop(reads);

    // The same size and time after reading as when listed, and both ends read again: a picture
    // still being written, or changed meanwhile, is left for later.
    // All asked for at once, as each answer takes a while.
    let n = e.size.min(CHECK);
    let (now, start, end) = futures_util::join!(
        phone.stat(&remote),
        read_exact(phone, &h, 0, n),
        read_exact(phone, &h, e.size - n, n),
    );
    if now? != (e.size, e.mtime) || have != e.size {
        return Err("changed-while-copying");
    }
    for (offset, there) in [(0, start?), (e.size - n, end?)] {
        if local_range(&mut f, offset, n).map_err(disk)? != there {
            let _ = fs::remove_file(&part);
            return Err("content-differs");
        }
    }
    phone.close(h).await?;
    let hash = hex::encode(hash.finalize());
    if known(&hash) {
        fs::remove_file(&part).map_err(disk)?;
        // Folders made for this picture alone; one with something in it stays.
        let _ = fs::remove_dir(&month).and_then(|()| month.parent().map_or(Ok(()), fs::remove_dir));
        return Ok((hash, false));
    }
    let time = UNIX_EPOCH + Duration::from_secs(u64::from(e.mtime));
    f.set_times(FileTimes::new().set_modified(time))
        .map_err(disk)?;
    f.sync_all().map_err(disk)?;
    dest.ready()?;
    place(&part, &month, &e.name, 0..1000, true).map_err(disk)?;
    Ok((hash, true))
}

fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let meta = fs::symlink_metadata(a)?;
    if !meta.is_file() || meta.len() != fs::metadata(b)?.len() {
        return Ok(false);
    }
    let (mut a, mut b) = (File::open(a)?, File::open(b)?);
    let (mut x, mut y) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

/// Renames the finished file to its name, or the name with the first free of `numbers`, never over
/// a file. With `same_stands`, a file with the same content that is already there stands for it.
/// Returns where the file is.
pub(crate) fn place(
    part: &Path,
    folder: &Path,
    name: &str,
    numbers: impl Iterator<Item = u32>,
    same_stands: bool,
) -> io::Result<PathBuf> {
    for n in numbers {
        let target = folder.join(crate::share::numbered(name, n));
        // Creating the name first makes it ours; the rename then replaces only our empty file.
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)
        {
            Ok(_) => {
                fs::rename(part, &target).inspect_err(|_| {
                    let _ = fs::remove_file(&target);
                })?;
                // The new name reaches the disk before the picture is recorded as here. Not
                // every network drive can do this.
                let _ = File::open(folder).and_then(|d| d.sync_all());
                return Ok(target);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if same_stands && same_content(&target, part)? {
                    fs::remove_file(part)?;
                    return Ok(target);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_never_replaces_a_different_file() {
        let d = tempfile::tempdir().unwrap();
        let part = d.path().join("p");
        fs::write(d.path().join("a.jpg"), "one").unwrap();
        fs::write(&part, "two").unwrap();
        place(&part, d.path(), "a.jpg", 0..1000, true).unwrap();
        assert_eq!(fs::read_to_string(d.path().join("a.jpg")).unwrap(), "one");
        assert_eq!(
            fs::read_to_string(d.path().join("a (1).jpg")).unwrap(),
            "two"
        );
        // The same content again adds no third file.
        fs::write(&part, "two").unwrap();
        place(&part, d.path(), "a.jpg", 0..1000, true).unwrap();
        assert!(!part.exists() && !d.path().join("a (2).jpg").exists());
        // Nor is a link at the name followed.
        std::os::unix::fs::symlink(d.path().join("outside"), d.path().join("b.jpg")).unwrap();
        fs::write(&part, "three").unwrap();
        place(&part, d.path(), "b.jpg", 0..1000, true).unwrap();
        assert!(!d.path().join("outside").exists());
        assert_eq!(
            fs::read_to_string(d.path().join("b (1).jpg")).unwrap(),
            "three"
        );
    }

    #[test]
    fn hostile_names_stay_inside_the_folder() {
        assert_eq!(folder_name("../../etc"), "_.._etc");
        assert_eq!(folder_name(".."), "Phone");
        assert_eq!(folder_name(" .hidden. "), "hidden");
        assert_eq!(folder_name("a\0b\n\u{202e}c:d"), "abc_d");
        assert_eq!(folder_name("/"), "_");
        assert!(folder_name(&"\u{1f4f1}".repeat(100)).len() <= 200);
        for bad in [
            "../a.jpg",
            "a/b.jpg",
            "a\\b.jpg",
            ".pending-1-a.jpg",
            "a\n.jpg",
            "a.sh",
        ] {
            assert!(!is_picture(bad), "{bad:?}");
        }
        assert!(is_picture("a.JPG") && is_picture("v.mp4"));
    }
}

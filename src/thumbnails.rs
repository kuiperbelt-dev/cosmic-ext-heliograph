//! Thumbnails of files of this computer, in the folder every desktop program shares, as the
//! freedesktop thumbnail specification lays it out. One that is missing is made by an installed
//! thumbnailer and saved there. Everything here blocks and belongs off the thread that draws.

use crate::gallery::decode_file;
use image::DynamicImage;
use md5::{Digest, Md5};
use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The folders of the cache from the best size for our cells to the worst.
const SIZES: [&str; 4] = ["x-large", "xx-large", "large", "normal"];
/// The longer side of the thumbnails made here, which is what `x-large` holds.
const SIDE: u32 = 512;
/// How long a thumbnailer may take.
const PATIENCE: Duration = Duration::from_secs(20);
/// The most memory a thumbnail may need.
const MOST: u64 = 16 * 1024 * 1024;

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn xdg(variable: &str, below_home: &str) -> Option<PathBuf> {
    std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home().map(|h| h.join(below_home)))
}

/// The `file:` address of a file, written as the desktop's file managers write it, so that all
/// find the same thumbnail.
fn address(path: &Path) -> Option<String> {
    let url = url::Url::from_file_path(fs::canonicalize(path).ok()?).ok()?;
    Some(url.as_str().replace('[', "%5B").replace(']', "%5D"))
}

/// What a thumbnail of `path` is called, and what it has to say to count.
struct Wanted {
    address: String,
    name: String,
    time_s: u64,
}

fn wanted(path: &Path) -> Option<Wanted> {
    let address = address(path)?;
    let name = format!("{:x}.png", Md5::digest(address.as_bytes()));
    let modified = fs::metadata(path).ok()?.modified().ok()?;
    Some(Wanted {
        address,
        name,
        time_s: modified.duration_since(UNIX_EPOCH).ok()?.as_secs(),
    })
}

/// Whether the thumbnail at `file` was made for the file as it is now.
fn current(file: &Path, time_s: u64) -> Option<bool> {
    let decoder = png::Decoder::new(BufReader::new(File::open(file).ok()?));
    let reader = decoder.read_info().ok()?;
    let text = &reader.info().uncompressed_latin1_text;
    let said = text.iter().find(|t| t.keyword == "Thumb::MTime")?;
    let whole = said.text.split('.').next()?;
    Some(whole.parse() == Ok(time_s))
}

fn look(cache: &Path, wanted: &Wanted) -> Option<DynamicImage> {
    SIZES.iter().find_map(|size| {
        let file = cache.join(size).join(&wanted.name);
        current(&file, wanted.time_s)?
            .then(|| decode_file(&file, MOST))
            .flatten()
    })
}

/// The thumbnail that is there for `path`.
pub fn cached(path: &Path) -> Option<DynamicImage> {
    let cache = xdg("XDG_CACHE_HOME", ".cache")?.join("thumbnails");
    look(&cache, &wanted(path)?)
}

fn mime(path: &Path) -> Option<&'static str> {
    let ending = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ending.as_str() {
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "3gp" => "video/3gpp",
        "mkv" => "video/x-matroska",
        "webm" => "video/webm",
        "avi" => "video/x-msvideo",
        _ => return None,
    })
}

/// The `Exec` line of a `.thumbnailer` file that says it takes `mime`.
fn exec_for(entry: &str, mime: &str) -> Option<String> {
    let mut exec = None;
    let mut takes = false;
    let mut ours = false;
    for line in entry.lines().map(str::trim) {
        if line.starts_with('[') {
            ours = line == "[Thumbnailer Entry]";
        } else if ours && let Some((key, value)) = line.split_once('=') {
            match key.trim() {
                "Exec" => exec = Some(value.trim().to_string()),
                "MimeType" => takes = value.split(';').any(|m| m.trim() == mime),
                _ => {}
            }
        }
    }
    exec.filter(|_| takes)
}

/// The installed thumbnailers for a type, the person's own first.
fn thumbnailers(mime: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for dir in crate::paths::data_dirs() {
        let Ok(entries) = fs::read_dir(dir.join("thumbnailers")) else {
            continue;
        };
        let mut files: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        files.sort();
        for file in files {
            let named = file.extension().is_some_and(|e| e == "thumbnailer");
            // A file of the person's own stands for the system's of the same name.
            if !named || !seen.insert(file.file_name().map(|n| n.to_owned())) {
                continue;
            }
            let exec = fs::read_to_string(&file)
                .ok()
                .and_then(|e| exec_for(&e, mime));
            found.extend(exec);
        }
    }
    found
}

/// The words of an `Exec` line, with its codes filled in; `None` for a code we do not know.
fn command_line(exec: &str, input: &Path, address: &str, output: &Path) -> Option<Vec<String>> {
    let mut words = vec![String::new()];
    let mut quoted = false;
    for c in exec.chars() {
        match c {
            '"' => quoted = !quoted,
            c if c.is_whitespace() && !quoted => words.push(String::new()),
            c => words.last_mut()?.push(c),
        }
    }
    words
        .into_iter()
        .filter(|w| !w.is_empty())
        .map(|w| match w.as_str() {
            "%i" => input.to_str().map(str::to_string),
            // As COSMIC Files does, a program is given the path, which the installed ones take.
            "%u" => input.to_str().map(str::to_string),
            "%U" => Some(address.to_string()),
            "%o" => output.to_str().map(str::to_string),
            "%s" => Some(SIDE.to_string()),
            "%%" => Some("%".to_string()),
            w if w.starts_with('%') => None,
            _ => Some(w),
        })
        .collect()
}

/// Runs a thumbnailer at low priority and stops it when it takes too long.
fn run(words: &[String]) -> bool {
    if words.is_empty() {
        return false;
    }
    let child = Command::new("nice")
        .args(["-n", "19"])
        .args(words)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // The panel hands its applets a socket of their own, which is not another program's.
        .env_remove("WAYLAND_SOCKET")
        .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
        .process_group(0)
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return status.success(),
            Ok(None) if started.elapsed() < PATIENCE => {
                std::thread::sleep(Duration::from_millis(20));
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                cosmic_ext_log::warning!(
                    "thumbnailer-stopped",
                    "A thumbnailer took too long and was stopped"
                );
                return false;
            }
        }
    }
}

/// Writes `picture` as the specification asks: readable by its owner only, saying what it is of,
/// and complete before it has its name.
fn save(dir: &Path, wanted: &Wanted, picture: DynamicImage) -> io::Result<()> {
    let picture = picture.thumbnail(SIDE, SIDE).into_rgba8();
    let part = dir.join(format!(".heliograph-{}.part", std::process::id()));
    let file = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)?;
    let mut encoder = png::Encoder::new(BufWriter::new(file), picture.width(), picture.height());
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let written = encoder
        .add_text_chunk("Thumb::URI".into(), wanted.address.clone())
        .and_then(|()| encoder.add_text_chunk("Thumb::MTime".into(), wanted.time_s.to_string()))
        .and_then(|()| encoder.write_header()?.write_image_data(&picture))
        .map_err(io::Error::other)
        .and_then(|()| fs::rename(&part, dir.join(&wanted.name)));
    if written.is_err() {
        let _ = fs::remove_file(&part);
    }
    written
}

/// The thumbnail of a video: the one that is there, else one made now. One at a time.
pub fn make(path: &Path) -> Option<DynamicImage> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
    let cache = xdg("XDG_CACHE_HOME", ".cache")?.join("thumbnails");
    let wanted = wanted(path)?;
    if let Some(there) = look(&cache, &wanted) {
        return Some(there);
    }
    let dir = cache.join(SIZES[0]);
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&dir)
        .ok()?;
    let output = dir.join(format!(".heliograph-{}.png", std::process::id()));
    let made = thumbnailers(mime(path)?).iter().find_map(|exec| {
        let _ = fs::remove_file(&output);
        let words = command_line(exec, path, &wanted.address, &output)?;
        run(&words).then(|| decode_file(&output, MOST)).flatten()
    });
    let _ = fs::remove_file(&output);
    let picture = made?;
    if let Err(e) = save(&dir, &wanted, picture.clone()) {
        cosmic_ext_log::debug!(
            "thumbnail-unsaved",
            "A thumbnail was not saved: {}",
            e.kind()
        );
    }
    Some(picture)
}

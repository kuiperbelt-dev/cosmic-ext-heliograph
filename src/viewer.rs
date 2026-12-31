//! Which program shows a file fetched from the phone: Previewer when it is installed and takes
//! the file's type, else the desktop's usual program for it. The file is only ever handed to a
//! program to be shown: programs and packages have none here, and scripts and desktop files are
//! shown as text.

use crate::paths;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Previewer's desktop files, the current one first.
const PREVIEWER: [&str; 2] = [
    "dev.kuiperbelt.Previewer.desktop",
    "io.github.prestonbrown.cosmic-ext-previewer.desktop",
];

/// Types under `application/` that a program only shows. The rest may be run or installed.
const SHOWN: [&str; 14] = [
    "application/pdf",
    "application/epub+zip",
    "application/rtf",
    "application/json",
    "application/xml",
    "application/yaml",
    "application/toml",
    "application/msword",
    "application/zip",
    "application/gzip",
    "application/x-tar",
    "application/x-compressed-tar",
    "application/x-7z-compressed",
    "application/vnd.comicbook+zip",
];
/// The office formats, by how their types begin.
const OFFICE: [&str; 3] = [
    "application/vnd.ms-excel",
    "application/vnd.oasis.opendocument.",
    "application/vnd.openxmlformats-officedocument.",
];

/// Whether the usual program for the type might run the file.
fn script(mime: &str) -> bool {
    mime.starts_with("text/x-")
        || matches!(
            mime,
            "text/javascript"
                | "application/javascript"
                | "application/x-shellscript"
                | "application/x-fishscript"
                | "application/x-desktop"
                | "application/x-perl"
                | "application/x-ruby"
                | "application/x-php"
                | "application/x-powershell"
        )
}

/// The type whose usual program shows a file of this one; `None` when nothing may.
fn shown_as(mime: &str) -> Option<&str> {
    if script(mime) {
        return Some("text/plain");
    }
    let kind = mime.split('/').next().unwrap_or_default();
    let shown = matches!(
        kind,
        "image" | "video" | "audio" | "font" | "model" | "text"
    ) || SHOWN.contains(&mime)
        || OFFICE.iter().any(|o| mime.starts_with(o))
        || mime == "application/vnd.ms-powerpoint";
    shown.then_some(mime)
}

/// The type a `globs2` list gives a name: the heaviest pattern that fits, the longest of equals.
/// Only whole names and `*.ending` patterns count.
fn type_in<'a>(globs: &'a str, name: &str) -> Option<(u32, usize, &'a str)> {
    let lower = name.to_lowercase();
    globs
        .lines()
        .filter_map(|line| {
            let mut parts = line.split(':');
            let weight: u32 = parts.next()?.parse().ok()?;
            let (mime, glob) = (parts.next()?, parts.next()?);
            let name = if parts.next() == Some("cs") {
                name
            } else {
                &lower
            };
            let fits = match glob.strip_prefix('*') {
                Some(ending) => !ending.contains(['*', '?', '[']) && name.ends_with(ending),
                None => glob == name,
            };
            fits.then_some((weight, glob.len(), mime))
        })
        .max_by_key(|found| (found.0, found.1))
}

fn type_of(name: &str) -> Option<String> {
    let lists: Vec<String> = paths::data_dirs()
        .iter()
        .filter_map(|d| fs::read_to_string(d.join("mime/globs2")).ok())
        .collect();
    lists
        .iter()
        .filter_map(|l| type_in(l, name))
        .max_by_key(|found| (found.0, found.1))
        .map(|found| found.2.to_string())
}

/// The desktop file of this name, the person's own before the system's.
fn installed(id: &str) -> Option<PathBuf> {
    paths::data_dirs()
        .into_iter()
        .map(|d| d.join("applications").join(id))
        .find(|p| p.is_file())
}

fn takes(desktop: &Path, mime: &str) -> bool {
    fs::read_to_string(desktop).is_ok_and(|text| {
        text.lines()
            .filter_map(|l| l.strip_prefix("MimeType="))
            .any(|types| types.split(';').any(|t| t == mime))
    })
}

fn usual(mime: &str) -> Option<PathBuf> {
    let answer = Command::new("xdg-mime")
        .args(["query", "default", mime])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let id = String::from_utf8(answer.stdout).ok()?;
    let id = id.trim();
    (!id.is_empty()).then(|| installed(id)).flatten()
}

/// The desktop file of the program that shows a file of this name; `None` when there is no
/// preview for it. Reads files and asks the desktop, so it belongs off the thread that draws.
pub fn program_for(name: &str) -> Option<PathBuf> {
    let mime = type_of(name)?;
    previewer_for(&mime).or_else(|| usual(shown_as(&mime)?))
}

/// Previewer's desktop file when it takes this type. It turns photos the right way up,
/// which COSMIC's own viewer does not (pop-os/cosmic-viewer#80).
fn previewer_for(mime: &str) -> Option<PathBuf> {
    PREVIEWER
        .iter()
        .find_map(|id| installed(id))
        .filter(|p| takes(p, mime))
}

/// What opens something on this computer: Previewer for a file it can show, the desktop's usual
/// program for another, for a folder and for an address. A script opens as text. For a file that
/// nothing only shows, such as a program or a package, its folder opens. Reads files.
pub fn opener(what: &OsStr) -> Command {
    let path = Path::new(what);
    let usual_for = |what: &OsStr| {
        let mut command = Command::new("xdg-open");
        command.arg(what);
        command
    };
    if !path.is_file() {
        return usual_for(what);
    }
    let folder = || usual_for(path.parent().unwrap_or(path).as_os_str());
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let Some(mime) = type_of(&name) else {
        return folder();
    };
    let desktop = previewer_for(&mime).or_else(|| script(&mime).then(|| usual("text/plain"))?);
    match (desktop, shown_as(&mime)) {
        (Some(desktop), _) => {
            let mut command = Command::new("gio");
            command.arg("launch").arg(desktop).arg(what);
            command
        }
        (None, Some(shown)) if shown == mime => usual_for(what),
        _ => folder(),
    }
}

/// Opens something on this computer, off the thread that draws.
pub fn open_here(what: impl Into<OsString>) {
    let what = what.into();
    std::thread::spawn(move || run(&mut opener(&what)));
}

/// Starts the program of a desktop file on a file.
pub fn open(desktop: &Path, file: &Path) {
    run(Command::new("gio").arg("launch").arg(desktop).arg(file));
}

fn run(command: &mut Command) {
    let child = command
        // The panel hands its applets a socket of their own, which is not another program's.
        .env_remove("WAYLAND_SOCKET")
        .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
        .stdin(Stdio::null())
        .spawn();
    match child {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => {
            cosmic_ext_log::error!("not-opened", "No program could open the file: {}", e.kind())
        }
    }
}

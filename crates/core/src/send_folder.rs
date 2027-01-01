//! Sending a folder to the phone: a new folder in the open one or in Download, with everything in
//! it. Nothing on the phone is replaced or merged into, links on this computer are not followed,
//! and a file gets its name only when it is complete.

use crate::browse::{self, DEPTH, ITEMS};
use crate::core::Event;
use crate::send::{self, PROGRESS_EVERY, Transfer, free_name};
use crate::sftp::{Cause, PhoneFiles};
use crate::share;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio::sync::watch;

/// A file or folder of this computer to send. A parent comes before what is in it.
struct Local {
    parent: usize,
    path: PathBuf,
    name: String,
    folder: bool,
    size: u64,
    /// A folder that cannot be read: it is not made on the phone.
    unreadable: bool,
}

/// Everything in `root`, which is first, and how many entries are left out: links, pipes, devices,
/// names that the phone cannot have, and what cannot be read.
fn walk(
    root: &Path,
    name: &str,
    cancel: &watch::Receiver<bool>,
) -> Result<(Vec<Local>, u32), Cause> {
    let mut all = vec![Local {
        parent: 0,
        path: root.to_path_buf(),
        name: name.to_string(),
        folder: true,
        size: 0,
        unreadable: false,
    }];
    let mut depth = vec![0];
    let mut left_out = 0;
    let mut at = 0;
    while at < all.len() {
        if *cancel.borrow() {
            return Err("canceled");
        }
        if !all[at].folder {
            at += 1;
            continue;
        }
        let entries = fs::read_dir(&all[at].path).and_then(|e| e.collect::<Result<Vec<_>, _>>());
        let mut entries = match entries {
            Ok(entries) => entries,
            Err(_) if at == 0 => return Err("source"),
            Err(_) => {
                all[at].unreadable = true;
                left_out += 1;
                at += 1;
                continue;
            }
        };
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            // Of the entry itself: a link stays a link.
            let Ok(meta) = entry.metadata() else {
                left_out += 1;
                continue;
            };
            let name = entry.file_name().into_string().ok();
            let name = name.filter(|n| share::plain_file_name(n).is_some());
            let Some(name) = name.filter(|_| meta.is_file() || meta.is_dir()) else {
                left_out += 1;
                continue;
            };
            if all.len() > ITEMS || depth[at] >= DEPTH {
                return Err("too-many");
            }
            depth.push(depth[at] + 1);
            all.push(Local {
                parent: at,
                path: entry.path(),
                name,
                folder: meta.is_dir(),
                size: if meta.is_dir() { 0 } else { meta.len() },
                unreadable: false,
            });
        }
        at += 1;
    }
    Ok((all, left_out))
}

/// Makes a new folder in `dir` and returns its path.
async fn new_folder(files: &PhoneFiles, dir: &str, name: &str) -> Result<String, Cause> {
    for attempt in 0.. {
        let taken = files.names(dir).await?.ok_or("no-folder")?;
        let taken = taken.iter().map(|n| n.to_lowercase()).collect();
        let path = format!("{dir}/{}", free_name(name, &taken)?);
        match files.mkdir(&path).await {
            Ok(()) => return Ok(path),
            // Another took the name meanwhile.
            Err(cause) if attempt == 4 => return Err(cause),
            Err(_) => {}
        }
    }
    Err("server-error")
}

/// A file of the folder, unless a link has taken its place since it was listed.
async fn open_source(path: &Path) -> Result<tokio::fs::File, Cause> {
    use rustix::fs::OFlags;
    let flags = (OFlags::NOFOLLOW | OFlags::NONBLOCK).bits();
    let file = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(flags.cast_signed())
        .open(path)
        .await
        .map_err(|_| "source")?;
    let meta = file.metadata().await.map_err(|_| "source")?;
    meta.is_file().then_some(file).ok_or("source-changed")
}

/// Whether a failure is of the one file of this computer, so that the rest can still be sent.
fn of_the_source(cause: Cause) -> bool {
    matches!(cause, "source" | "source-changed")
}

impl Transfer {
    /// Sends the folder at `path` into `to`, a folder of the phone, or into Download.
    pub(crate) async fn folder_over_sftp(
        &self,
        path: &Path,
        name: &str,
        to: Option<&str>,
    ) -> Result<(), Cause> {
        let (root, name_owned) = (path.to_path_buf(), name.to_string());
        let cancel = self.cancel.clone();
        let (all, left_out) =
            tokio::task::spawn_blocking(move || walk(&root, &name_owned, &cancel))
                .await
                .map_err(|_| "source")??;
        let (_slot, files, roots) = self.files_to_send().await?;
        let (dir, names) = match to {
            Some(to) => {
                let dir = browse::within(&roots, to).ok_or("outside")?;
                let names = files.names(&dir).await?.ok_or("no-folder")?;
                (dir, names)
            }
            None => send::folder(&files, &roots, "Download")
                .await?
                .ok_or("no-download-folder")?,
        };
        self.remove_leftovers(&files, &dir, &names).await;
        // Beside the new folder, where the next send finds what a lost connection left.
        let part = format!("{dir}/{}", self.part);
        let result = self.send_entries(&files, &all, &dir, &part).await;
        if result.is_err() {
            let _ = files.remove(&part).await;
        }
        let left_out = left_out + result?;
        if left_out > 0 {
            cosmic_ext_log::info!("left-out", "Left out of a sent folder: {left_out}");
            self.core.emit(Event::LeftOut {
                id: self.id.clone(),
                count: left_out,
            });
        }
        Ok(())
    }

    /// Returns how many files could not be read and are not on the phone.
    async fn send_entries(
        &self,
        files: &PhoneFiles,
        all: &[Local],
        dir: &str,
        part: &str,
    ) -> Result<u32, Cause> {
        let total: u64 = all.iter().map(|l| l.size).sum();
        let count = u32::try_from(all.iter().filter(|l| !l.folder).count()).unwrap_or(u32::MAX);
        let mut at_file = 0;
        let mut unsent = 0;
        let mut done = 0;
        let mut told = Instant::now();
        self.at_file(1.min(count), count);
        self.progress(0, total);
        // The path on the phone of each folder made, and the names taken in it.
        let mut made: Vec<String> = vec![String::new(); all.len()];
        let mut taken: HashMap<usize, HashSet<String>> = HashMap::new();
        made[0] = new_folder(files, dir, &all[0].name).await?;
        for (at, local) in all.iter().enumerate().skip(1) {
            if self.canceled() {
                return Err("canceled");
            }
            if local.unreadable {
                continue;
            }
            let siblings = taken.entry(local.parent).or_default();
            let name = free_name(&local.name, siblings)?;
            siblings.insert(name.to_lowercase());
            let path = format!("{}/{name}", made[local.parent]);
            if local.folder {
                files.mkdir(&path).await?;
                made[at] = path;
                continue;
            }
            at_file += 1;
            self.at_file(at_file, count);
            if told.elapsed() >= PROGRESS_EVERY {
                told = Instant::now();
                self.progress(done, total);
            }
            let written = match open_source(&local.path).await {
                Ok(source) => {
                    let (name, size) = (&local.name, local.size);
                    self.write_part(files, source, part, name, size, (done, total), &mut told)
                        .await
                        .map(drop)
                }
                Err(cause) => Err(cause),
            };
            if self.canceled() {
                return Err("canceled");
            }
            match written {
                Ok(()) => files.rename(part, &path).await?,
                Err(cause) if of_the_source(cause) => {
                    // Not there when the file could not be opened.
                    let _ = files.remove(part).await;
                    unsent += 1;
                }
                Err(cause) => return Err(cause),
            }
            done += local.size;
        }
        self.progress(total, total);
        Ok(unsent)
    }
}

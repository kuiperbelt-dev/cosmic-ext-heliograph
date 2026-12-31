//! The phone's files, for someone who looks through them: listing a folder, copying chosen files
//! and folders here, and deleting chosen ones on the phone. Deleting cannot be undone, so only the
//! entries named are removed, each only as it was when listed.
//!
//! A path on the phone is only used when it is one of the storage roots the phone offers, or below
//! one. Names from the phone are not trusted: only plain names are used, a copy goes into folders
//! made for it, and no file here is replaced or written through a link.

use crate::core::{Core, CoreError, Event};
use crate::pictures;
use crate::send::{PROGRESS_EVERY, Transfer};
use crate::sftp::{Cause, Item, PhoneFiles};
use crate::share;
use futures_util::stream::StreamExt;
use std::collections::HashMap;
use std::fs::{self, FileTimes, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// The connection kept for looking through the files is closed this long after its last use.
const IDLE: Duration = Duration::from_secs(30);
/// The most folders deep, and the most files and folders, that one copy takes.
const DEPTH: usize = 32;
const ITEMS: usize = 100_000;

#[derive(Debug, Clone, PartialEq)]
pub struct PhoneItem {
    pub name: String,
    pub folder: bool,
    pub size: u64,
    /// Milliseconds since 1970 on this computer's clock.
    pub time_ms: i64,
    /// The same time as the phone has it, in seconds: what deleting compares.
    pub phone_time: u32,
}

/// An entry to delete, as it was listed.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneDelete {
    pub path: String,
    /// 0 for a folder.
    pub size: u64,
    pub phone_time: u32,
}

/// What deleting did, path by path.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Deleted {
    pub deleted: Vec<String>,
    /// What is still there, or was not there, each with one of the codes listed in docs/DESIGN.md.
    pub kept: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PhoneFolder {
    /// The folder's path on the phone.
    pub path: String,
    /// The phone's storage roots, the built-in one first.
    pub roots: Vec<String>,
    /// Folders first, then by name.
    pub items: Vec<PhoneItem>,
}

struct Open {
    /// The link it was asked for on.
    conn: u64,
    files: Arc<PhoneFiles>,
    roots: Vec<String>,
    uses: u64,
}

#[derive(Default)]
pub(crate) struct Browsing(tokio::sync::Mutex<HashMap<String, Open>>);

/// Counts one listing for as long as it lives, also when the caller goes away.
struct Listing<'a>(&'a AtomicUsize);

impl<'a> Listing<'a> {
    fn of(count: &'a AtomicUsize) -> Self {
        count.fetch_add(1, Ordering::SeqCst);
        Listing(count)
    }
}

impl Drop for Listing<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

/// `path` without a trailing slash, if it is a storage root or below one and has no empty, `.` or
/// `..` part.
pub(crate) fn within(roots: &[String], path: &str) -> Option<String> {
    let path = path.strip_suffix('/').unwrap_or(path);
    let parts = path.strip_prefix('/')?;
    if parts
        .split('/')
        .any(|p| matches!(p, "" | "." | "..") || p.chars().any(char::is_control))
    {
        return None;
    }
    roots
        .iter()
        .any(|root| {
            path.strip_prefix(root.trim_end_matches('/'))
                .is_some_and(|below| below.is_empty() || below.starts_with('/'))
        })
        .then(|| path.to_string())
}

/// The folders of a storage that are never deleted themselves.
const STANDARD: &[&str] = &[
    "dcim",
    "dcim/camera",
    "download",
    "pictures",
    "documents",
    "movies",
    "music",
    "android",
];

/// Whether a path within the roots is one that may be deleted: below a root, not a standard folder,
/// and not below `Android`. The phone may not tell names apart by case, or by dots and spaces at
/// their ends.
pub fn deletable(roots: &[String], path: &str) -> bool {
    let plain = |p: &str| {
        let parts: Vec<&str> = p
            .split('/')
            .map(|s| s.trim_end_matches(['.', ' ']))
            .collect();
        parts.join("/").to_lowercase()
    };
    let path = plain(path);
    roots.iter().all(|root| {
        let root = plain(root.trim_end_matches('/'));
        match path.strip_prefix(&root) {
            Some("") => false,
            Some(below) => below
                .strip_prefix('/')
                .is_none_or(|b| !STANDARD.contains(&b) && !b.starts_with("android/")),
            None => true,
        }
    })
}

/// Whether `dir` is a storage's camera folder. The phone does not tell names apart by case.
pub(crate) fn is_camera(roots: &[String], dir: &str) -> bool {
    roots
        .iter()
        .any(|r| dir.eq_ignore_ascii_case(&format!("{}/DCIM/Camera", r.trim_end_matches('/'))))
}

/// A cause as listing and copying name it: one of the codes with a sentence in the i18n files.
pub(crate) fn code(cause: Cause) -> &'static str {
    match cause {
        "phone-refused" | "no-answer" | "wrong-host-key" | "outside" | "denied" | "disk-full"
        | "disk" | "too-many" | "canceled" | "protected" | "changed" | "not-empty" | "bad-name" => {
            cause
        }
        "no-such-file" => "not-found",
        "disk-denied" => "folder-denied",
        "server-error" => "server",
        "timeout" | "connection" | "ssh-connect" | "ssh-auth" | "ssh-channel" | "bad-offer" => {
            "connection"
        }
        _ => "files-failed",
    }
}

/// Nothing more can be copied after these.
fn ends_copy(cause: Cause) -> bool {
    matches!(cause, "canceled" | "disk-full") || code(cause) == "connection"
}

fn shown(name: &str, hidden: bool) -> bool {
    share::plain_file_name(name).is_some() && (hidden || !name.starts_with('.'))
}

/// One file or folder to copy. The first of a plan is the chosen one, and a parent comes before
/// what is in it.
pub(crate) struct Node {
    pub parent: usize,
    pub remote: String,
    pub item: Item,
}

/// What was done, over all the chosen items.
#[derive(Default)]
struct Tally {
    copied: u32,
    failed: u32,
    error: &'static str,
    done: u64,
    total: u64,
}

impl Tally {
    fn fail(&mut self, cause: Cause) {
        self.failed += 1;
        self.error = code(cause);
    }
}

impl Core {
    pub(crate) fn phone_in_reach(&self, id: &str) -> Result<(), CoreError> {
        let fail = |m: &str| Err(CoreError(m.to_string()));
        if self.inner.trust.get(id).is_none() {
            return fail("device is not paired");
        }
        if self.device(id).is_none_or(|d| !d.reachable) {
            return fail("device is not connected");
        }
        Ok(())
    }

    /// The connection to a paired phone's files, the one already open when there is one.
    pub(crate) async fn browsing(&self, id: &str) -> Result<(Arc<PhoneFiles>, Vec<String>), Cause> {
        self.inner.trust.get(id).ok_or("connection")?;
        let conn = {
            let st = self.lock();
            let link = st.devices.get(id).and_then(|d| d.link.as_ref());
            link.ok_or("connection")?.conn
        };
        let kept = {
            let mut open = self.inner.browsing.0.lock().await;
            open.get_mut(id).filter(|o| o.conn == conn).map(|o| {
                o.uses += 1;
                (o.files.clone(), o.roots.clone(), o.uses)
            })
        };
        let (files, roots, uses) = if let Some(kept) = kept {
            kept
        } else {
            let (files, roots) = self.open_phone_files(id).await?;
            let files = Arc::new(files);
            let open = Open {
                conn,
                files: files.clone(),
                roots: roots.clone(),
                uses: 0,
            };
            self.inner
                .browsing
                .0
                .lock()
                .await
                .insert(id.to_string(), open);
            (files, roots, 0)
        };
        let (core, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(IDLE).await;
            let mut open = core.inner.browsing.0.lock().await;
            if open.get(&id).is_some_and(|o| o.uses == uses) {
                open.remove(&id);
            }
        });
        Ok((files, roots))
    }

    /// Gives up the kept connection to a phone's files; the next use makes a new one.
    pub(crate) async fn forget_browsing(&self, id: &str) {
        self.inner.browsing.0.lock().await.remove(id);
    }

    /// The files and folders in a folder of a paired phone's storage, Download when `path` is
    /// empty. Hidden ones are left out unless asked for. An error is one of the codes listed in
    /// docs/DESIGN.md.
    pub async fn list_phone_folder(
        &self,
        id: &str,
        path: &str,
        hidden: bool,
    ) -> Result<PhoneFolder, CoreError> {
        self.phone_in_reach(id)?;
        // Previews wait while a folder is being listed.
        let _listing = Listing::of(&self.inner.previews.listing);
        let listed = match self.list_once(id, path, hidden).await {
            // The kept connection may have died unnoticed: once more on a new one.
            Err(cause) if code(cause) == "connection" => {
                self.forget_browsing(id).await;
                self.list_once(id, path, hidden).await
            }
            other => other,
        };
        listed.map_err(|cause| {
            cosmic_ext_log::error!("list-failed", "Listing the phone's files failed: {cause}");
            CoreError(code(cause).to_string())
        })
    }

    async fn list_once(&self, id: &str, path: &str, hidden: bool) -> Result<PhoneFolder, Cause> {
        let (files, roots) = self.browsing(id).await?;
        let skew_ms = {
            let st = self.lock();
            let link = st.devices.get(id).and_then(|d| d.link.as_ref());
            link.map_or(0, |l| l.skew_ms)
        };
        let wanted: Vec<String> = if path.is_empty() {
            roots
                .iter()
                .map(|r| format!("{}/Download", r.trim_end_matches('/')))
                .collect()
        } else {
            vec![within(&roots, path).ok_or("outside")?]
        };
        for path in wanted {
            let Some(found) = files.items(&path).await? else {
                continue;
            };
            let mut items: Vec<PhoneItem> = found
                .into_iter()
                .filter(|i| shown(&i.name, hidden))
                .map(|i| PhoneItem {
                    time_ms: i64::from(i.mtime) * 1000 - skew_ms,
                    size: if i.folder { 0 } else { i.size },
                    folder: i.folder,
                    name: i.name,
                    phone_time: i.mtime,
                })
                .collect();
            items.sort_by_cached_key(|i| (!i.folder, i.name.to_lowercase(), i.name.clone()));
            return Ok(PhoneFolder { path, roots, items });
        }
        Err("no-such-file")
    }

    /// Deletes the named files and folders on a paired phone, for good. An entry that is not as
    /// it was listed stays, and so do the storage roots, their standard folders and what is in
    /// `Android`. A folder with something in it is deleted only with `contents`. An error, one of
    /// the codes, means nothing was deleted.
    pub async fn delete_from_phone(
        &self,
        id: &str,
        entries: Vec<PhoneDelete>,
        contents: bool,
    ) -> Result<Deleted, CoreError> {
        self.phone_in_reach(id)?;
        let (files, roots) = self.open_phone_files(id).await.map_err(|cause| {
            cosmic_ext_log::error!("delete-failed", "Deleting on the phone failed: {cause}");
            CoreError(code(cause).to_string())
        })?;
        let mut done = Deleted::default();
        // All are compared before any is deleted: deleting changes the time of the folder around.
        let mut checked = vec![];
        for entry in entries {
            match check_delete(&files, &roots, &entry, contents).await {
                Ok(passed) => checked.push(passed),
                Err(cause) => done.kept.push((entry.path, code(cause).to_string())),
            }
        }
        let mut broken = false;
        for (path, folder) in checked {
            broken = broken
                || delete_tree(&files, path.clone(), folder, 0, &mut done)
                    .await
                    .is_err();
            if broken {
                done.kept.push((path, "connection".to_string()));
            }
        }
        cosmic_ext_log::info!(
            "deleted",
            "Deleted on the phone: {}, kept: {}",
            done.deleted.len(),
            done.kept.len()
        );
        Ok(done)
    }

    /// Starts copying files and folders of a paired phone into `folder`, the download folder when
    /// `None`, and returns the transfer's number. `FileProgress` follows, `FileReceived` for each
    /// chosen item that arrived, and `PhoneCopyFinished` at the end. Hidden files inside a chosen
    /// folder are left out unless asked for.
    pub fn copy_from_phone(
        &self,
        id: &str,
        paths: Vec<String>,
        folder: Option<&Path>,
        hidden: bool,
    ) -> Result<u64, CoreError> {
        let fail = |m: &str| CoreError(m.to_string());
        self.phone_in_reach(id)?;
        let dest = match folder {
            Some(f) if f.is_absolute() && f.is_dir() => f.to_path_buf(),
            Some(_) => return Err(fail("folder-missing")),
            None => {
                let f = self.download_dir();
                fs::create_dir_all(&f).map_err(|e| fail(code(pictures::disk(e))))?;
                f
            }
        };
        let first = paths.first().and_then(|p| p.rsplit('/').next());
        let t = self.start_transfer(
            id,
            first.unwrap_or_default().to_string(),
            false,
            String::new(),
        );
        let number = t.number;
        let runtime = tokio::runtime::Handle::current();
        // A thread of its own: the folder may be on a network drive that stalls.
        let spawned = std::thread::Builder::new()
            .name("phone-copy".into())
            .spawn(move || runtime.block_on(t.copy_here(paths, dest, hidden)));
        if let Err(e) = spawned {
            self.cancel_send(number);
            return Err(CoreError(e.to_string()));
        }
        Ok(number)
    }
}

/// An entry that passed the checks: its path and whether it is a folder.
async fn check_delete(
    files: &PhoneFiles,
    roots: &[String],
    entry: &PhoneDelete,
    contents: bool,
) -> Result<(String, bool), Cause> {
    let path = within(roots, &entry.path).ok_or("outside")?;
    if !deletable(roots, &path) {
        return Err("protected");
    }
    // A link among the folders on the way would lead the delete somewhere else.
    let root = roots
        .iter()
        .map(|r| r.trim_end_matches('/'))
        .filter(|r| path.strip_prefix(r).is_some_and(|b| b.starts_with('/')))
        .map(str::len)
        .max()
        .ok_or("outside")?;
    for (end, _) in path.match_indices('/').filter(|(end, _)| *end > root) {
        if !files.lstat(&path[..end]).await?.file_type().is_dir() {
            return Err("outside");
        }
    }
    let now = files.lstat(&path).await?;
    let folder = now.file_type().is_dir();
    let size = if folder { 0 } else { now.size.unwrap_or(0) };
    if size != entry.size || now.mtime != Some(entry.phone_time) {
        return Err("changed");
    }
    if folder && !contents {
        let names = files.names(&path).await?.ok_or("no-such-file")?;
        if names.iter().any(|n| !matches!(n.as_str(), "." | "..")) {
            return Err("not-empty");
        }
    }
    Ok((path, folder))
}

/// Deletes `path`, with what is in it when it is a folder. A link is removed itself and never
/// followed. Says whether `path` is gone, and notes each path in `done`. An error is a broken
/// connection.
async fn delete_tree(
    files: &PhoneFiles,
    path: String,
    folder: bool,
    depth: usize,
    done: &mut Deleted,
) -> Result<bool, Cause> {
    let removed = if folder {
        remove_folder(files, &path, depth, done).await
    } else {
        files.remove(&path).await
    };
    match removed {
        Ok(()) => {
            done.deleted.push(path);
            Ok(true)
        }
        Err(cause) => keep(done, path, cause),
    }
}

async fn remove_folder(
    files: &PhoneFiles,
    path: &str,
    depth: usize,
    done: &mut Deleted,
) -> Result<(), Cause> {
    let mut emptied = true;
    for name in files.names(path).await?.unwrap_or_default() {
        if matches!(name.as_str(), "." | "..") {
            continue;
        }
        let child = format!("{path}/{name}");
        let kind = if share::plain_file_name(&name).is_none() {
            Err("bad-name")
        } else if depth >= DEPTH || done.deleted.len() >= ITEMS {
            Err("too-many")
        } else {
            // Asked for each: a listing may describe a link by what it points at.
            files.lstat(&child).await.map(|a| a.file_type().is_dir())
        };
        emptied &= match kind {
            Ok(folder) => Box::pin(delete_tree(files, child, folder, depth + 1, done)).await?,
            Err(cause) => keep(done, child, cause)?,
        };
    }
    if !emptied {
        return Err("not-empty");
    }
    files.remove_dir(path).await
}

/// Notes that `path` was not deleted. A broken connection ends the deleting instead.
fn keep(done: &mut Deleted, path: String, cause: Cause) -> Result<bool, Cause> {
    if code(cause) == "connection" {
        return Err(cause);
    }
    done.kept.push((path, code(cause).to_string()));
    Ok(false)
}

/// Every file and folder below `chosen`, and it.
async fn plan(
    t: &Transfer,
    files: &PhoneFiles,
    chosen: String,
    hidden: bool,
    tally: &mut Tally,
) -> Result<Vec<Node>, Cause> {
    let item = files.item(&chosen).await?.ok_or("not-a-file")?;
    if share::plain_file_name(&item.name).is_none() {
        return Err("bad-name");
    }
    let mut nodes = vec![Node {
        parent: 0,
        remote: chosen,
        item,
    }];
    let mut depth = vec![0];
    let mut at = 0;
    while at < nodes.len() {
        if t.canceled() {
            return Err("canceled");
        }
        if nodes[at].item.folder {
            let dir = nodes[at].remote.clone();
            match files.items(&dir).await {
                Ok(found) => {
                    for item in found.unwrap_or_default() {
                        // `.` and `..` are in every listing.
                        if matches!(item.name.as_str(), "." | "..") {
                            continue;
                        }
                        if share::plain_file_name(&item.name).is_none() {
                            tally.fail("bad-name");
                            continue;
                        }
                        if !shown(&item.name, hidden) {
                            continue;
                        }
                        if nodes.len() >= ITEMS || depth[at] >= DEPTH {
                            return Err("too-many");
                        }
                        depth.push(depth[at] + 1);
                        nodes.push(Node {
                            parent: at,
                            remote: format!("{dir}/{}", item.name),
                            item,
                        });
                    }
                }
                Err(cause) if ends_copy(cause) => return Err(cause),
                Err(cause) => tally.fail(cause),
            }
        }
        at += 1;
    }
    Ok(nodes)
}

/// A new folder in `dir`: `name`, or "name (2)" and so on. Never one that is there already.
fn new_folder(dir: &Path, name: &str) -> io::Result<PathBuf> {
    for n in share::numbers() {
        let path = dir.join(share::numbered(name, n));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

impl Transfer {
    async fn copy_here(self, paths: Vec<String>, dest: PathBuf, hidden: bool) {
        let mut tally = Tally::default();
        if let Err(cause) = self.copy_all(&paths, &dest, hidden, &mut tally).await {
            tally.error = code(cause);
        }
        self.ended();
        if !tally.error.is_empty() {
            cosmic_ext_log::error!(
                "copy-failed",
                "Copying from the phone: {} copied, {} failed, {}",
                tally.copied,
                tally.failed,
                tally.error
            );
        }
        self.core.emit(Event::PhoneCopyFinished {
            id: self.id.clone(),
            transfer: self.number,
            copied: tally.copied,
            failed: tally.failed,
            error: tally.error.to_string(),
        });
    }

    async fn copy_all(
        &self,
        paths: &[String],
        dest: &Path,
        hidden: bool,
        tally: &mut Tally,
    ) -> Result<(), Cause> {
        let mut stop = self.cancel.clone();
        let (files, roots) = tokio::select! {
            r = self.core.open_phone_files(&self.id) => r?,
            _ = stop.wait_for(|c| *c) => return Err("canceled"),
        };
        let mut plans = vec![];
        for path in paths {
            let planned = match within(&roots, path) {
                Some(path) => plan(self, &files, path, hidden, tally).await,
                None => Err("outside"),
            };
            match planned {
                Ok(nodes) => plans.push(nodes),
                Err(cause) if ends_copy(cause) => return Err(cause),
                Err(cause) => tally.fail(cause),
            }
        }
        tally.total = plans
            .iter()
            .flatten()
            .filter(|n| !n.item.folder)
            .map(|n| n.item.size)
            .sum();
        let files_in_all = plans.iter().flatten().filter(|n| !n.item.folder).count() as u32;
        let mut at_file = 0;
        self.at_file(1.min(files_in_all), files_in_all);
        self.progress(0, tally.total);
        let mut told = Instant::now();
        for nodes in &plans {
            let before = tally.copied;
            let mut here: Vec<Option<PathBuf>> = vec![None; nodes.len()];
            let mut ended = Ok(());
            for (at, node) in nodes.iter().enumerate() {
                let into = match at {
                    0 => Some(dest.to_path_buf()),
                    _ => here[node.parent].clone(),
                };
                // Nothing goes into a folder that could not be made.
                let Some(into) = into else {
                    continue;
                };
                let done = tally.done;
                let result = if node.item.folder {
                    new_folder(&into, &node.item.name).map_err(pictures::disk)
                } else {
                    at_file += 1;
                    self.at_file(at_file, files_in_all);
                    let count = (tally.done, tally.total);
                    self.copy_file(&files, node, &into, count, &mut told).await
                };
                match result {
                    Ok(path) => {
                        tally.copied += u32::from(!node.item.folder);
                        here[at] = Some(path);
                    }
                    Err(cause) if ends_copy(cause) => {
                        ended = Err(cause);
                        break;
                    }
                    Err(cause) => tally.fail(cause),
                }
                if !node.item.folder {
                    tally.done = done + node.item.size;
                }
            }
            if let Some(path) = here.first().cloned().flatten() {
                if ended.is_err() && tally.copied == before {
                    // Only if nothing is in it.
                    let _ = fs::remove_dir(&path);
                } else {
                    self.core
                        .add_history(&self.id, false, "file", &path.to_string_lossy());
                    self.core.emit(Event::FileReceived {
                        id: self.id.clone(),
                        path,
                        shared: 0,
                    });
                }
            }
            ended?;
        }
        self.progress(tally.total, tally.total);
        Ok(())
    }

    /// One file, under a temporary name until all of it is here, then with the phone's time.
    /// Progress is told as `before` bytes and those of this file, of `total`.
    pub(crate) async fn copy_file(
        &self,
        files: &PhoneFiles,
        node: &Node,
        into: &Path,
        (before, total): (u64, u64),
        told: &mut Instant,
    ) -> Result<PathBuf, Cause> {
        let part = into.join(share::part_name());
        let result = async {
            pictures::room_for(into, node.item.size)?;
            let handle = files.open(&node.remote).await?;
            let mut out = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&part)
                .map_err(pictures::disk)?;
            let size = node.item.size;
            let mut have = 0;
            let mut stop = self.cancel.clone();
            let mut pieces = pictures::pieces(files, &handle, 0, size);
            loop {
                let piece = tokio::select! {
                    p = pieces.next() => p,
                    _ = stop.wait_for(|c| *c) => return Err("canceled"),
                };
                let Some(piece) = piece else {
                    break;
                };
                let piece = piece?;
                out.write_all(&piece).map_err(pictures::disk)?;
                have += piece.len() as u64;
                if told.elapsed() >= PROGRESS_EVERY {
                    *told = Instant::now();
                    self.progress(before + have, total);
                }
            }
            drop(pieces);
            if files.stat(&node.remote).await? != (size, node.item.mtime) || have != size {
                return Err("changed-while-copying");
            }
            files.close(handle).await?;
            let time = UNIX_EPOCH + Duration::from_secs(u64::from(node.item.mtime));
            out.set_times(FileTimes::new().set_modified(time))
                .map_err(pictures::disk)?;
            out.sync_all().map_err(pictures::disk)?;
            pictures::place(&part, into, &node.item.name, share::numbers(), false)
                .map_err(pictures::disk)
        }
        .await;
        if result.is_err() {
            let _ = fs::remove_file(&part);
        }
        result
    }
}

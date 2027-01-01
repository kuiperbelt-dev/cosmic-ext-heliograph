//! Sending to the phone: links, text and files. A file is written into the phone's Download folder
//! over SFTP, so this computer opens no port. It gets its name only when it is complete, and no
//! file there is ever replaced.

use crate::browse;
use crate::core::{Core, CoreError, Event};
use crate::packet::{self, Packet};
use crate::pictures;
use crate::sftp::{Cause, Entry, PhoneFiles};
use crate::share;
use futures_util::stream::{self, FuturesUnordered, StreamExt};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};

const CHUNK: usize = 32 * 1024;
/// Writes on the way at once, so the speed does not hang on the round trip.
const IN_FLIGHT: usize = 8;
pub(crate) const PROGRESS_EVERY: Duration = Duration::from_millis(500);

/// A cause as `FileFailed` names it: one of the codes with a sentence in the i18n files.
fn code(cause: Cause) -> &'static str {
    match cause {
        "phone-refused" | "no-answer" | "wrong-host-key" | "no-download-folder" | "denied"
        | "source" | "source-changed" | "too-many-names" | "too-many" | "canceled" | "outside"
        | "no-folder" => cause,
        "server-error" | "no-such-file" => "server",
        _ => "connection",
    }
}

struct Running {
    device: String,
    /// What is being sent or copied, as the window names it: the first name.
    name: String,
    sending: bool,
    done: u64,
    total: u64,
    files: (u32, u32),
    cancel: watch::Sender<bool>,
    /// The name of the partly written file on the phone; empty for a copy from the phone.
    part: String,
    /// The copy is only to look at.
    look: bool,
    /// Deleting on the phone, counted in files and folders.
    delete: bool,
}

#[derive(Default)]
pub(crate) struct Sends {
    next: AtomicU64,
    running: Mutex<HashMap<u64, Running>>,
    /// Per phone, the files that may be on their way to it at once.
    slots: Mutex<HashMap<String, Arc<Semaphore>>>,
}

/// Each file sent has a session of its own on the phone.
const SENDS_AT_ONCE: usize = 2;

impl Sends {
    fn slots(&self, id: &str) -> Arc<Semaphore> {
        let mut m = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        m.entry(id.to_string())
            .or_insert_with(|| Arc::new(Semaphore::new(SENDS_AT_ONCE)))
            .clone()
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<u64, Running>> {
        self.running.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// One transfer under way.
#[derive(Debug, Clone, PartialEq)]
pub struct TransferInfo {
    pub number: u64,
    pub device: String,
    pub sending: bool,
    pub name: String,
    pub done: u64,
    pub total: u64,
    /// The file under way, from 1, and how many there are; 0 where only one is sent or fetched.
    pub files: (u32, u32),
    /// A file fetched only to look at.
    pub look: bool,
    /// Deleting on the phone; `done` and `total` count files and folders.
    pub delete: bool,
}

/// What one transfer, to or from the phone, needs to report and to stop.
pub(crate) struct Transfer {
    pub(crate) core: Core,
    pub(crate) id: String,
    pub(crate) number: u64,
    pub(crate) cancel: watch::Receiver<bool>,
    pub(crate) part: String,
}

/// `name`, or "name (1)" and so on: the first that is not in `taken`, which holds lower case names
/// as the phone's storage does not tell names apart by case.
pub(crate) fn free_name(name: &str, taken: &HashSet<String>) -> Result<String, Cause> {
    share::numbers()
        .map(|n| share::numbered(name, n))
        .find(|n| !taken.contains(&n.to_lowercase()))
        .ok_or("too-many-names")
}

impl Transfer {
    /// The transfer is over and can no longer be canceled.
    pub(crate) fn ended(&self) {
        self.core.inner.sends.lock().remove(&self.number);
    }

    pub(crate) fn canceled(&self) -> bool {
        *self.cancel.borrow()
    }

    pub(crate) fn mark_look(&self) {
        if let Some(r) = self.core.inner.sends.lock().get_mut(&self.number) {
            r.look = true;
        }
    }

    pub(crate) fn mark_delete(&self) {
        if let Some(r) = self.core.inner.sends.lock().get_mut(&self.number) {
            r.delete = true;
        }
    }

    /// The file under way, from 1, and how many there are.
    pub(crate) fn at_file(&self, at: u32, of: u32) {
        if let Some(r) = self.core.inner.sends.lock().get_mut(&self.number) {
            r.files = (at, of);
        }
    }

    pub(crate) fn progress(&self, done: u64, total: u64) {
        let mut files = (0, 0);
        if let Some(r) = self.core.inner.sends.lock().get_mut(&self.number) {
            (r.done, r.total) = (done, total);
            files = r.files;
        }
        self.core.emit(Event::FileProgress {
            id: self.id.clone(),
            transfer: self.number,
            done,
            total,
            files,
        });
    }
}

impl Core {
    /// Sends a link or a text over the connection; the kind sent is returned. A link is one http
    /// or https address, which the phone offers to open; other text lands on its clipboard.
    pub fn send_text(&self, id: &str, text: &str) -> Result<&'static str, CoreError> {
        if text.trim().is_empty() || text.len() > share::MAX_TEXT {
            return Err(CoreError("the text is empty or too long".into()));
        }
        let link = share::is_link(text.trim());
        let (kind, value) = if link {
            ("link", text.trim())
        } else {
            ("text", text)
        };
        let key = if link { "url" } else { "text" };
        self.send_paired(
            id,
            Packet::new(packet::T_SHARE, serde_json::json!({key: value})),
        )?;
        self.add_history(id, true, kind, value);
        Ok(kind)
    }

    /// Gives a transfer its number, by which it can be canceled.
    pub(crate) fn start_transfer(
        &self,
        id: &str,
        name: String,
        sending: bool,
        part: String,
    ) -> Transfer {
        let number = self.inner.sends.next.fetch_add(1, Ordering::SeqCst) + 1;
        let (cancel_tx, cancel) = watch::channel(false);
        self.inner.sends.lock().insert(
            number,
            Running {
                device: id.to_string(),
                name,
                sending,
                done: 0,
                total: 0,
                files: (0, 0),
                cancel: cancel_tx,
                part: part.clone(),
                look: false,
                delete: false,
            },
        );
        Transfer {
            core: self.clone(),
            id: id.to_string(),
            number,
            cancel,
            part,
        }
    }

    /// Starts sending a file or a folder and returns the transfer's number. `FileSent` or
    /// `FileFailed` follows. A folder goes over the phone's file server only, into the given folder
    /// or Download (see `send_folder.rs`). Without a folder on the phone, pictures go to its camera folder and the rest to
    /// Download, and a phone that offers no file server is sent the file the protocol's way, over
    /// a port here, only if it was the one to open the connection.
    pub async fn send_file(&self, id: &str, path: &Path) -> Result<u64, CoreError> {
        self.send_file_to(id, path, None).await
    }

    /// `send_file`, into a folder of the phone's storage when one is given.
    pub async fn send_file_to(
        &self,
        id: &str,
        path: &Path,
        to: Option<&str>,
    ) -> Result<u64, CoreError> {
        let fail = |m: &str| CoreError(m.to_string());
        let (serves_files, incoming) = {
            let st = self.lock();
            let link = st.devices.get(id).and_then(|d| d.link.as_ref());
            let link = link.ok_or_else(|| fail("device is not connected"))?;
            (link.serves_files, link.incoming)
        };
        if self.inner.trust.get(id).is_none() {
            return Err(fail("device is not paired"));
        }
        let meta = tokio::fs::metadata(path).await;
        // The protocol's own way carries no folders.
        if !serves_files && meta.as_ref().is_ok_and(|m| m.is_dir()) {
            return Err(fail("phone-refused"));
        }
        if !serves_files && (!incoming || to.is_some()) {
            return Err(fail("the phone cannot receive files from this computer"));
        }
        let meta = meta.map_err(|e| CoreError(e.to_string()))?;
        let folder = meta.is_dir();
        if !meta.is_file() && !folder {
            return Err(fail("not a file"));
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .and_then(share::plain_file_name)
            .ok_or_else(|| fail("bad file name"))?
            .to_string();

        let part = format!(
            "{}{}.part",
            self.part_prefix(),
            uuid::Uuid::new_v4().simple()
        );
        let t = self.start_transfer(id, name.clone(), true, part);
        let number = t.number;
        let to = to.map(str::to_string);
        let path: PathBuf = path.to_path_buf();
        tokio::spawn(async move {
            let core = t.core.clone();
            let size = meta.len();
            let over_sftp = if folder {
                t.folder_over_sftp(&path, &name, to.as_deref()).await
            } else if serves_files {
                t.over_sftp(&path, &name, size, to.as_deref()).await
            } else {
                Err("unavailable")
            };
            let result = match over_sftp {
                Err(cause) if !folder && incoming && to.is_none() && !t.canceled() => {
                    let mut stop = t.cancel.clone();
                    tokio::select! {
                        r = core.offer_on_port(&t.id, &path, &name, size) => {
                            r.map_err(|_| if serves_files { cause } else { "connection" })
                        }
                        _ = stop.wait_for(|c| *c) => Err("canceled"),
                    }
                }
                other => other,
            };
            t.ended();
            match result {
                Ok(()) => {
                    core.add_history(&t.id, true, "file", &path.to_string_lossy());
                    core.emit(Event::FileSent { id: t.id, name });
                }
                Err(cause) => {
                    cosmic_ext_log::error!("send-failed", "Sending to the phone failed: {cause}");
                    let cause = code(cause);
                    if cause != "canceled" {
                        core.add_unsent(&t.id, &path, to);
                    }
                    core.emit(Event::FileFailed {
                        name: Some(name),
                        id: t.id,
                        reason: cause.to_string(),
                    });
                }
            }
        });
        Ok(number)
    }

    /// The transfers under way, oldest first.
    pub fn transfers(&self) -> Vec<TransferInfo> {
        let mut all: Vec<TransferInfo> = self
            .inner
            .sends
            .lock()
            .iter()
            .map(|(number, r)| TransferInfo {
                number: *number,
                device: r.device.clone(),
                sending: r.sending,
                name: r.name.clone(),
                done: r.done,
                total: r.total,
                files: r.files,
                look: r.look,
                delete: r.delete,
            })
            .collect();
        all.sort_by_key(|t| t.number);
        all
    }

    pub fn cancel_send(&self, number: u64) {
        if let Some(r) = self.inner.sends.lock().get(&number) {
            r.cancel.send_replace(true);
        }
    }

    pub(crate) fn cancel_sends_to(&self, id: &str) {
        for r in self.inner.sends.lock().values().filter(|r| r.device == id) {
            r.cancel.send_replace(true);
        }
    }

    /// Partly sent files of this computer start with this, so they can be told from others.
    fn part_prefix(&self) -> String {
        let id = self.device_id();
        format!(".heliograph-{}-", id.get(..8).unwrap_or(id))
    }
}

/// The first storage's `sub` folder and the names in it.
pub(crate) async fn folder(
    files: &PhoneFiles,
    roots: &[String],
    sub: &str,
) -> Result<Option<(String, Vec<String>)>, Cause> {
    for root in roots {
        let dir = format!("{}/{sub}", root.trim_end_matches('/'));
        if let Some(names) = files.names(&dir).await? {
            return Ok(Some((dir, names)));
        }
    }
    Ok(None)
}

async fn modified_secs(f: &tokio::fs::File) -> Option<u32> {
    let modified = f.metadata().await.ok()?.modified().ok()?;
    let since = modified.duration_since(std::time::UNIX_EPOCH).ok()?;
    u32::try_from(since.as_secs()).ok()
}

/// Whether a file in the phone's camera folder has the content of the one here, whatever its name
/// or date.
async fn already_there(
    files: &PhoneFiles,
    camera: &str,
    path: &Path,
    name: &str,
    size: u64,
) -> Result<bool, Cause> {
    let source = tokio::fs::File::open(path).await.map_err(|_| "source")?;
    let mtime = modified_secs(&source).await;
    let mut alike = files.list(camera).await?.unwrap_or_default();
    alike.retain(|e| e.size == size && pictures::is_picture(&e.name));
    // The likeliest one first: the same name and time.
    alike.sort_by_key(|e| (e.name != name, Some(e.mtime) != mtime));
    for e in alike {
        if same_content(files, &format!("{camera}/{}", e.name), path, size).await? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Reads the phone's file beside the one here, up to the first difference.
async fn same_content(
    files: &PhoneFiles,
    remote: &str,
    path: &Path,
    size: u64,
) -> Result<bool, Cause> {
    let mut source = tokio::fs::File::open(path).await.map_err(|_| "source")?;
    let handle = files.open(remote).await?;
    let mut ours = vec![];
    // Most files of one size differ right at the start: one piece alone before reading ahead.
    let first = size.min(CHUNK as u64);
    let start = stream::once(Box::pin(pictures::read_exact(files, &handle, 0, first)));
    let mut theirs = start.chain(pictures::pieces(files, &handle, first, size));
    let mut same = true;
    while let Some(piece) = theirs.next().await {
        let piece = piece?;
        ours.resize(piece.len(), 0);
        source
            .read_exact(&mut ours)
            .await
            .map_err(|_| "source-changed")?;
        if ours != piece {
            same = false;
            break;
        }
    }
    drop(theirs);
    files.close(handle).await?;
    Ok(same)
}

impl Transfer {
    /// Waits for one of the sends that may go to this phone at once, then connects to its files.
    pub(crate) async fn files_to_send(
        &self,
    ) -> Result<(OwnedSemaphorePermit, PhoneFiles, Vec<String>), Cause> {
        let mut stop = self.cancel.clone();
        let slots = self.core.inner.sends.slots(&self.id);
        let slot = tokio::select! {
            s = slots.acquire_owned() => s.map_err(|_| "connection")?,
            _ = stop.wait_for(|c| *c) => return Err("canceled"),
        };
        let (files, roots) = tokio::select! {
            r = self.core.open_phone_files(&self.id) => r?,
            _ = stop.wait_for(|c| *c) => return Err("canceled"),
        };
        Ok((slot, files, roots))
    }

    async fn over_sftp(
        &self,
        path: &Path,
        name: &str,
        size: u64,
        to: Option<&str>,
    ) -> Result<(), Cause> {
        let mut stop = self.cancel.clone();
        let (_slot, files, roots) = self.files_to_send().await?;
        let picture = pictures::is_picture(name);
        let (dir, names, camera) = if let Some(to) = to {
            let dir = browse::within(&roots, to).ok_or("outside")?;
            let names = files.names(&dir).await?.ok_or("no-folder")?;
            let camera = browse::is_camera(&roots, &dir);
            (dir, names, camera)
        } else {
            let mut camera = None;
            if picture {
                camera = folder(&files, &roots, "DCIM/Camera").await?;
            }
            match camera {
                Some((dir, names)) => (dir, names, true),
                None => {
                    let download = folder(&files, &roots, "Download").await?;
                    let (dir, names) = download.ok_or("no-download-folder")?;
                    (dir, names, false)
                }
            }
        };
        if picture && camera {
            let found = tokio::select! {
                r = already_there(&files, &dir, path, name, size) => r?,
                _ = stop.wait_for(|c| *c) => return Err("canceled"),
            };
            // Nothing is recorded: one that came from the phone is, and any other the check
            // for new pictures still has to bring.
            if found {
                return Ok(());
            }
        }
        self.remove_leftovers(&files, &dir, &names).await;

        let part = format!("{dir}/{}", self.part);
        let result = self
            .write_and_name(&files, path, &dir, &part, name, size)
            .await;
        if result.is_err() {
            // Fails too when the connection is gone; the next send removes it then.
            let _ = files.remove(&part).await;
        }
        result
    }

    /// Partly written files that an earlier send could not remove.
    pub(crate) async fn remove_leftovers(&self, files: &PhoneFiles, dir: &str, names: &[String]) {
        let prefix = self.core.part_prefix();
        let running: HashSet<String> = self
            .core
            .inner
            .sends
            .lock()
            .values()
            .map(|r| r.part.clone())
            .collect();
        for n in names {
            if n.starts_with(&prefix) && n.ends_with(".part") && !running.contains(n) {
                let _ = files.remove(&format!("{dir}/{n}")).await;
            }
        }
    }

    /// Writes `source` into the new file `part` and returns the SHA-256 of what was sent. Progress
    /// is told as `before` bytes and those of this file, of `total`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn write_part(
        &self,
        files: &PhoneFiles,
        mut source: tokio::fs::File,
        part: &str,
        name: &str,
        size: u64,
        (before, total): (u64, u64),
        told: &mut Instant,
    ) -> Result<String, Cause> {
        let handle = files.create(part).await?;
        let mut writes = FuturesUnordered::new();
        let (mut sent, mut done) = (0u64, 0u64);
        let mut hash = Sha256::new();
        loop {
            while sent < size && writes.len() < IN_FLIGHT {
                let want = usize::try_from(size - sent).map_or(CHUNK, |n| n.min(CHUNK));
                let mut chunk = vec![0; want];
                if source.read_exact(&mut chunk).await.is_err() {
                    drop(writes);
                    let _ = files.close(handle).await;
                    return Err("source-changed");
                }
                hash.update(&chunk);
                let (at, handle) = (sent, &handle);
                sent += want as u64;
                writes.push(async move { files.write(handle, at, chunk).await.map(|()| want) });
            }
            let Some(written) = writes.next().await else {
                break;
            };
            done += written? as u64;
            if self.canceled() {
                return Err("canceled");
            }
            if told.elapsed() >= PROGRESS_EVERY {
                *told = Instant::now();
                self.progress(before + done, total);
            }
        }
        drop(writes);
        files.close(handle).await?;
        if source.read(&mut [0]).await.map_err(|_| "source")? != 0
            || files.stat(part).await?.0 != size
        {
            return Err("source-changed");
        }
        if pictures::is_picture(name)
            && let Some(taken) = modified_secs(&source).await
        {
            // The gallery sorts by this when the picture holds no date. A phone that refuses it
            // still has the picture.
            let _ = files.set_mtime(part, taken).await;
        }
        Ok(hex::encode(hash.finalize()))
    }

    async fn write_and_name(
        &self,
        files: &PhoneFiles,
        path: &Path,
        dir: &str,
        part: &str,
        name: &str,
        size: u64,
    ) -> Result<(), Cause> {
        let source = tokio::fs::File::open(path).await.map_err(|_| "source")?;
        let mut told = Instant::now();
        self.progress(0, size);
        let hash = self
            .write_part(files, source, part, name, size, (0, size), &mut told)
            .await?;
        self.progress(size, size);

        // The phone's storage does not tell names apart by case.
        for attempt in 0..5 {
            if self.canceled() {
                return Err("canceled");
            }
            let taken: HashSet<String> = files
                .names(dir)
                .await?
                .ok_or("no-download-folder")?
                .iter()
                .map(|n| n.to_lowercase())
                .collect();
            let free = free_name(name, &taken)?;
            if pictures::is_picture(&free) {
                // Known before it has its name, so no check for new pictures can fetch it back.
                let mtime = files.stat(part).await?.1;
                self.core.remember_picture(
                    &self.id,
                    &Entry {
                        name: free.clone(),
                        size,
                        mtime,
                    },
                    hash.clone(),
                )?;
            }
            match files.rename(part, &format!("{dir}/{free}")).await {
                Ok(()) => return Ok(()),
                // Another file took the name meanwhile.
                Err(cause) if attempt == 4 => return Err(cause),
                Err(_) => {}
            }
        }
        Err("server-error")
    }
}

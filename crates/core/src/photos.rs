//! Picture copying, per paired phone: the switch and folder, the record of what is already here,
//! and the check of the phone's camera folder.
//!
//! Each phone's check runs on a thread of its own, so a destination that stalls (a network drive)
//! does not hold up the rest of the daemon.

use crate::core::{Core, CoreError, Event};
use crate::packet;
use crate::pictures::{self, Dest, MARKER_PREFIX};
use crate::sftp::{Cause, Entry, PhoneFiles};
use crate::store;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::Notify;

/// A picture taken this long before the switch was turned on still counts, to cover the clocks'
/// rounding.
const START_MARGIN_MS: i64 = 5_000;
/// The wait after a check the connection cut short.
const RETRY: Duration = Duration::from_secs(20);
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, Copy)]
pub struct PictureTimes {
    /// Time between checks while connected.
    pub every: Duration,
    /// A check lists the camera folder when the folder's time moved, and at least this often.
    pub full: Duration,
    /// A picture changed within this time is looked at again shortly.
    pub settle: Duration,
}

impl Default for PictureTimes {
    fn default() -> PictureTimes {
        PictureTimes {
            every: Duration::from_secs(180),
            full: Duration::from_secs(30 * 60),
            settle: Duration::from_secs(10),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct PictureSettings {
    pub on: bool,
    /// Pictures go into year and month folders below this one.
    pub folder: PathBuf,
    /// The pictures from before the switch was turned on are being fetched too.
    pub older: bool,
    /// The question whether to copy pictures has not been answered.
    pub offer: bool,
}

/// The check under way, and how the last one ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PictureStatus {
    pub busy: bool,
    pub done: u32,
    pub total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// When the last check ended, in milliseconds since 1970; 0 before the first.
    pub last_ms: i64,
    pub last_copied: u32,
    pub last_failed: u32,
    /// Pictures on the phone from before the switch was turned on that are not here, at the last
    /// listing.
    pub left_out: u32,
    /// Why the last check did not get everything; empty when it did. One of the codes listed in
    /// docs/DESIGN.md.
    pub error: String,
}

/// One phone's settings and record, as stored.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Record {
    on: bool,
    folder: Option<PathBuf>,
    /// The content of the marker file in `folder`.
    token: Option<String>,
    /// When the switch was last turned on, on this computer's clock.
    since_ms: i64,
    older: bool,
    /// Set by a new pairing until the switch is set. A record without it is answered.
    #[serde(default)]
    offer: bool,
    /// Keys of the pictures that have arrived or were sent from here, so one deleted here is not fetched again.
    copied: BTreeSet<String>,
    /// SHA-256 of the content of those pictures, so one renamed or dated anew on the phone is not
    /// placed a second time.
    #[serde(default)]
    hashes: BTreeSet<String>,
}

#[derive(Default)]
struct Phone {
    wake: Notify,
    /// Counts changes of the settings; a copy under way stops when it moves.
    changes: AtomicU64,
    status: Mutex<PictureStatus>,
    /// Pictures and bytes done in the checks before this one, while a long fetch of older ones goes
    /// on over several.
    carried: Mutex<(u32, u64)>,
}

pub(crate) struct Photos {
    dir: PathBuf,
    /// Held while a record is read and written back.
    store: Mutex<()>,
    phones: Mutex<HashMap<String, Arc<Phone>>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Photos {
    pub(crate) fn new(state_dir: &Path) -> io::Result<Photos> {
        let dir = state_dir.join("photos");
        fs::create_dir_all(&dir)?;
        Ok(Photos {
            dir,
            store: Mutex::new(()),
            phones: Mutex::new(HashMap::new()),
        })
    }

    fn path(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    /// A record that cannot be read is an error, never an empty record: that would fetch deleted
    /// pictures again.
    fn read(&self, id: &str) -> io::Result<Record> {
        match fs::read(self.path(id)) {
            Ok(b) => serde_json::from_slice(&b).map_err(io::Error::other),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Record::default()),
            Err(e) => Err(e),
        }
    }

    fn write(&self, id: &str, r: &Record) -> io::Result<()> {
        store::write_json(&self.path(id), r)
    }

    /// The folders of the other phones, lowercase: a network drive may not tell case apart.
    fn other_folders(&self, id: &str) -> Vec<String> {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return vec![];
        };
        rd.filter_map(Result::ok)
            .filter_map(|e| {
                let name = e.file_name().into_string().ok()?;
                let other = name.strip_suffix(".json").filter(|o| *o != id)?;
                let folder = self.read(other).ok()?.folder?;
                Some(folder.to_string_lossy().to_lowercase())
            })
            .collect()
    }
}

fn marker_name(id: &str) -> String {
    format!("{MARKER_PREFIX}{}", hex::encode(&Sha256::digest(id)[..8]))
}

/// Puts a fresh marker into `folder` and returns its content.
fn mark(folder: &Path, id: &str) -> io::Result<String> {
    let token = uuid::Uuid::new_v4().simple().to_string();
    fs::write(folder.join(marker_name(id)), &token)?;
    Ok(token)
}

/// Whether another phone's marker is in the folder.
fn marked_by_another(folder: &Path, id: &str) -> bool {
    let ours = marker_name(id);
    fs::read_dir(folder).is_ok_and(|rd| {
        rd.filter_map(Result::ok).any(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.starts_with(MARKER_PREFIX) && n != ours)
        })
    })
}

/// Whether the folder is there with our marker and has no year folder, so none of the pictures
/// recorded as copied are in it. False when that cannot be read.
fn holds_no_pictures(folder: &Path, id: &str, token: &str) -> bool {
    let marker = marker_name(id);
    let dest = Dest {
        base: folder,
        marker: &marker,
        token,
        canceled: &|| false,
    };
    let year = |n: &str| n.len() == 4 && n.bytes().all(|b| b.is_ascii_digit());
    dest.ready().is_ok()
        && fs::read_dir(folder).is_ok_and(|mut rd| {
            rd.all(|e| e.is_ok_and(|e| !e.file_name().to_str().is_some_and(year)))
        })
}

/// The camera folders of the phone's storages that are there, each with its time.
async fn camera_folders(files: &PhoneFiles, roots: &[String]) -> Result<Vec<(String, u32)>, Cause> {
    let mut folders = vec![];
    for root in roots {
        let dir = format!("{}/DCIM/Camera", root.trim_end_matches('/'));
        match files.stat(&dir).await {
            Ok((_, time)) => folders.push((dir, time)),
            Err("no-such-file") => {}
            Err(cause) => return Err(cause),
        }
    }
    Ok(folders)
}

fn failed<T>(m: &str) -> Result<T, CoreError> {
    Err(CoreError(m.to_string()))
}

/// The status code for why a copy or a check stopped.
fn code(cause: Cause) -> &'static str {
    match cause {
        "folder-missing" => "folder-missing",
        "disk-full" => "disk-full",
        "disk-denied" => "folder-denied",
        "disk" => "disk",
        "record" => "record",
        "phone-refused" => "phone-refused",
        "no-answer" => "no-answer",
        "wrong-host-key" => "wrong-host-key",
        "timeout" | "connection" | "ssh-connect" | "ssh-auth" | "ssh-channel" | "bad-offer" => {
            "connection"
        }
        _ => "files-failed",
    }
}

#[derive(Default)]
struct Outcome {
    copied: u32,
    failed: u32,
    error: &'static str,
    /// The wait before the next check.
    next: Duration,
    /// Something listed waits for a later check.
    later: bool,
}

/// A listing that left nothing to do, and what it was made under.
struct Seen {
    conn: u64,
    changes: u64,
    at: Instant,
    /// Each camera folder and its time on the phone.
    folders: Vec<(String, u32)>,
}

/// A folder time this recent can stay the same when a picture is added.
const FOLDER_TIME_STEP_MS: i64 = 2_000;

impl Core {
    fn phone_photos(&self, id: &str) -> Arc<Phone> {
        let mut phones = lock(&self.inner.photos.phones);
        if let Some(p) = phones.get(id) {
            return p.clone();
        }
        let phone = Arc::new(Phone::default());
        phones.insert(id.to_string(), phone.clone());
        let (core, id, p) = (self.clone(), id.to_string(), phone.clone());
        let runtime = tokio::runtime::Handle::current();
        let spawned = std::thread::Builder::new()
            .name("pictures".into())
            .spawn(move || runtime.block_on(core.picture_loop(id, p)));
        if let Err(e) = spawned {
            cosmic_ext_log::error!(
                "pictures-failed",
                "Copying pictures could not start: {}",
                e.kind()
            );
        }
        phone
    }

    /// Looks at the phone's pictures now, if its switch is on and it is connected.
    pub(crate) fn watch_pictures(&self, id: &str) {
        self.phone_photos(id).wake.notify_one();
    }

    /// `watch_pictures` for a paired phone, as the person asks for it.
    pub fn check_pictures_now(&self, id: &str) -> Result<(), CoreError> {
        self.paired_name(id)?;
        self.watch_pictures(id);
        Ok(())
    }

    /// The phone was unpaired: its switch goes off. What is already here stays recorded.
    pub(crate) fn forget_pictures(&self, id: &str) {
        let photos = &self.inner.photos;
        let _held = lock(&photos.store);
        if let Ok(mut r) = photos.read(id)
            && r.on
        {
            r.on = false;
            r.older = false;
            if let Err(e) = photos.write(id, &r) {
                cosmic_ext_log::error!(
                    "unsaved",
                    "The picture settings could not be saved: {}",
                    e.kind()
                );
            }
            self.phone_photos(id).changes.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The name of a paired device.
    fn paired_name(&self, id: &str) -> Result<String, CoreError> {
        match self.inner.trust.get(id) {
            Some(t) => Ok(self
                .lock()
                .devices
                .get(id)
                .map_or(t.name, |d| d.name.clone())),
            None if self.lock().devices.contains_key(id) => failed("device is not paired"),
            None => failed("unknown device"),
        }
    }

    fn record(&self, id: &str) -> Result<Record, CoreError> {
        self.inner
            .photos
            .read(id)
            .map_err(|_| CoreError("the picture settings cannot be read".into()))
    }

    /// The first folder named after the phone that no other phone uses.
    fn default_folder(&self, id: &str, name: &str) -> PathBuf {
        let name = pictures::folder_name(name);
        let others = self.inner.photos.other_folders(id);
        (1..)
            .map(|n| {
                let name = match n {
                    1 => name.clone(),
                    n => format!("{name} ({n})"),
                };
                self.inner.cfg.pictures_dir.join(name)
            })
            .find(|f| {
                !others.contains(&f.to_string_lossy().to_lowercase())
                    && !marked_by_another(f, id)
                    && (f.is_dir() || f.symlink_metadata().is_err())
            })
            .expect("one of endlessly many names is free")
    }

    fn use_default_folder(&self, id: &str, name: &str, r: &mut Record) -> Result<(), CoreError> {
        let folder = self.default_folder(id, name);
        let token = fs::create_dir_all(&folder)
            .and_then(|()| mark(&folder, id))
            .map_err(|_| CoreError("cannot create the picture folder".into()))?;
        r.folder = Some(folder);
        r.token = Some(token);
        Ok(())
    }

    /// Changes a paired phone's record and tells its copying about it.
    fn change_pictures(
        &self,
        id: &str,
        change: impl FnOnce(&Core, &str, &mut Record) -> Result<(), CoreError>,
    ) -> Result<(), CoreError> {
        let name = self.paired_name(id)?;
        let phone = self.phone_photos(id);
        {
            let _held = lock(&self.inner.photos.store);
            let mut r = self.record(id)?;
            change(self, &name, &mut r)?;
            self.inner
                .photos
                .write(id, &r)
                .map_err(|_| CoreError("the picture settings cannot be saved".into()))?;
        }
        phone.changes.fetch_add(1, Ordering::SeqCst);
        phone.wake.notify_one();
        self.emit(Event::PictureSettingsChanged { id: id.to_string() });
        Ok(())
    }

    pub fn picture_settings(&self, id: &str) -> Result<PictureSettings, CoreError> {
        let name = self.paired_name(id)?;
        let r = self.record(id)?;
        Ok(PictureSettings {
            on: r.on,
            folder: r.folder.unwrap_or_else(|| self.default_folder(id, &name)),
            older: r.older,
            offer: r.offer,
        })
    }

    /// A phone that was just paired is asked once whether its pictures are to be copied.
    pub(crate) fn offer_pictures(&self, id: &str) {
        let offered = self.change_pictures(id, |_, _, r| {
            r.offer = !r.on;
            Ok(())
        });
        if offered.is_err() {
            cosmic_ext_log::error!("unsaved", "The picture settings could not be saved");
        }
    }

    pub fn picture_status(&self, id: &str) -> Result<PictureStatus, CoreError> {
        self.paired_name(id)?;
        Ok(lock(&self.phone_photos(id).status).clone())
    }

    /// Turns copying on or off. Turned on, it takes the pictures made from now on.
    pub fn set_picture_sync(&self, id: &str, on: bool) -> Result<(), CoreError> {
        self.change_pictures(id, |core, name, r| {
            if on && !r.on {
                if r.folder.is_none() {
                    core.use_default_folder(id, name, r)?;
                }
                r.since_ms = packet::now_ms();
            }
            r.on = on;
            r.older &= on;
            r.offer = false;
            Ok(())
        })
    }

    /// Sets the folder, which has to exist; `None` goes back to the default.
    pub fn set_picture_folder(&self, id: &str, folder: Option<&Path>) -> Result<(), CoreError> {
        self.change_pictures(id, |core, name, r| {
            let Some(folder) = folder else {
                (r.folder, r.token) = (None, None);
                if r.on {
                    core.use_default_folder(id, name, r)?;
                }
                return Ok(());
            };
            if !folder.is_absolute() || !folder.is_dir() {
                return failed("that folder is not there");
            }
            r.token = Some(
                mark(folder, id).map_err(|_| CoreError("cannot write to that folder".into()))?,
            );
            r.folder = Some(folder.to_path_buf());
            Ok(())
        })
    }

    /// Also fetches the pictures from before the switch was turned on. A folder that holds no
    /// pictures gets those recorded as copied too.
    pub fn fetch_older_pictures(&self, id: &str) -> Result<(), CoreError> {
        self.change_pictures(id, |_, _, r| {
            if !r.on {
                return failed("picture copying is off");
            }
            if let (Some(folder), Some(token)) = (&r.folder, &r.token)
                && holds_no_pictures(folder, id, token)
            {
                r.copied.clear();
                r.hashes.clear();
            }
            r.older = true;
            Ok(())
        })
    }

    pub fn cancel_older_pictures(&self, id: &str) -> Result<(), CoreError> {
        self.change_pictures(id, |_, _, r| {
            r.older = false;
            Ok(())
        })
    }

    async fn picture_loop(self, id: String, phone: Arc<Phone>) {
        let mut next: Option<Duration> = None;
        let mut seen: Option<Seen> = None;
        loop {
            tokio::select! {
                () = phone.wake.notified() => {}
                () = tokio::time::sleep(next.unwrap_or_default()), if next.is_some() => {}
                () = self.stopped() => return,
            }
            let outcome = tokio::select! {
                o = self.check_pictures(&id, &phone, &mut seen) => o,
                () = self.stopped() => return,
            };
            if outcome.is_none() {
                lock(&phone.status).busy = false;
            }
            next = outcome.map(|o| {
                {
                    let mut s = lock(&phone.status);
                    s.busy = lock(&phone.carried).0 > 0;
                    s.last_ms = packet::now_ms();
                    s.last_copied = o.copied;
                    s.last_failed = o.failed;
                    s.error = o.error.to_string();
                }
                if o.copied > 0 || o.failed > 0 {
                    cosmic_ext_log::info!(
                        "pictures",
                        "Pictures: {} copied, {} failed",
                        o.copied,
                        o.failed
                    );
                }
                self.emit(Event::PicturesChecked {
                    id: id.clone(),
                    copied: o.copied,
                    failed: o.failed,
                    error: o.error.to_string(),
                });
                o.next
            });
        }
    }

    /// One check. `None` when there is nothing to do until something changes: the switch is off
    /// or the phone is away.
    async fn check_pictures(
        &self,
        id: &str,
        phone: &Phone,
        seen: &mut Option<Seen>,
    ) -> Option<Outcome> {
        // Only a check that ends with nothing left to do keeps its listing.
        let last = seen.take();
        let carried = std::mem::take(&mut *lock(&phone.carried));
        self.inner.trust.get(id)?;
        let times = self.inner.cfg.pictures;
        let stopped_by = |error: &'static str| Outcome {
            error,
            next: times.every,
            ..Outcome::default()
        };
        let changes = phone.changes.load(Ordering::SeqCst);
        let Ok(record) = self.inner.photos.read(id) else {
            return Some(stopped_by("record"));
        };
        if !record.on {
            return None;
        }
        self.lock().devices.get(id)?.link.as_ref()?;
        let (Some(base), Some(token)) = (&record.folder, &record.token) else {
            return Some(stopped_by("folder-missing"));
        };
        let marker = marker_name(id);
        let canceled =
            || phone.changes.load(Ordering::SeqCst) != changes || *self.inner.stop.borrow();
        let dest = Dest {
            base,
            marker: &marker,
            token,
            canceled: &canceled,
        };
        if let Err(cause) = dest.ready() {
            return (cause != "canceled").then(|| stopped_by(code(cause)));
        }

        let (files, roots) = match self.open_phone_files(id).await {
            Ok(x) => x,
            Err(cause) => {
                return Some(Outcome {
                    error: code(cause),
                    next: match cause {
                        "no-answer" | "phone-refused" => times.every,
                        _ => times.every.min(RETRY),
                    },
                    ..Outcome::default()
                });
            }
        };
        // Read after the phone's answer, which measures it again.
        let (skew_ms, conn) = {
            let st = self.lock();
            let link = st.devices.get(id)?.link.as_ref()?;
            (link.skew_ms, link.conn)
        };
        let listed_ms = packet::now_ms() + skew_ms;
        let cut_short = |cause: Cause| Outcome {
            error: code(cause),
            next: times.every.min(RETRY),
            ..Outcome::default()
        };
        let folders = match camera_folders(&files, &roots).await {
            Ok(f) => f,
            Err(cause) => return Some(cut_short(cause)),
        };
        if let Some(last) = last
            && (last.conn, last.changes) == (conn, changes)
            && last.at.elapsed() < times.full
            && last.folders == folders
        {
            *seen = Some(last);
            return Some(Outcome {
                next: times.every,
                ..Outcome::default()
            });
        }
        let at = Instant::now();
        let out = self
            .copy_new(
                id, phone, &dest, &record, &files, &folders, skew_ms, carried,
            )
            .await
            .unwrap_or_else(cut_short);
        let settled = folders
            .iter()
            .all(|(_, t)| listed_ms - i64::from(*t) * 1000 > FOLDER_TIME_STEP_MS);
        if out.error.is_empty() && !out.later && settled {
            *seen = Some(Seen {
                conn,
                changes,
                at,
                folders,
            });
        }
        Some(out)
    }

    /// Lists the camera folder over the phone's offer and copies what is wanted.
    #[allow(clippy::too_many_arguments)]
    async fn copy_new(
        &self,
        id: &str,
        phone: &Phone,
        dest: &Dest<'_>,
        record: &Record,
        files: &PhoneFiles,
        folders: &[(String, u32)],
        skew_ms: i64,
        carried: (u32, u64),
    ) -> Result<Outcome, Cause> {
        let times = self.inner.cfg.pictures;
        let started = Instant::now();

        let taken_ms = |e: &Entry| i64::from(e.mtime) * 1000 - skew_ms;
        let is_old = |e: &Entry| taken_ms(e) < record.since_ms - START_MARGIN_MS;
        let mut listed: Vec<(String, Entry)> = vec![];
        for (dir, _) in folders {
            let Some(entries) = files.list(dir).await? else {
                continue;
            };
            listed.extend(entries.into_iter().map(|e| (dir.clone(), e)));
        }
        let tag = &marker_name(id)[MARKER_PREFIX.len()..];
        // Before copying, so that what they take up is free again.
        if !record.older && !folders.is_empty() {
            let keys = listed.iter().map(|(_, e)| pictures::key(e)).collect();
            pictures::remove_stale_parts(dest, tag, &keys);
        }
        // Read after the listing: a picture sent to the phone is in the record before it has its
        // name there.
        let copied = self.inner.photos.read(id).map_err(|_| "record")?.copied;
        let (mut untimed, mut left_out) = (0, 0);
        let mut wanted: Vec<(String, Entry)> = vec![];
        for (dir, e) in listed {
            if !pictures::is_picture(&e.name) || copied.contains(&pictures::key(&e)) {
                continue;
            }
            // Without a time it has no month to go in.
            if e.mtime == 0 {
                untimed += 1;
            } else if !record.older && is_old(&e) {
                left_out += 1;
            } else {
                wanted.push((dir, e));
            }
        }
        // New ones first, smallest first, so one long video does not hold them up; then the
        // older ones, latest first.
        wanted.sort_by_key(|(_, e)| {
            let old = is_old(e);
            (
                old,
                if old {
                    u64::from(u32::MAX - e.mtime)
                } else {
                    e.size
                },
            )
        });

        let mut out = Outcome {
            failed: untimed,
            error: if untimed > 0 { "files-failed" } else { "" },
            next: times.every,
            ..Outcome::default()
        };
        let (done, mut before) = carried;
        {
            let mut s = lock(&phone.status);
            s.busy = !wanted.is_empty();
            s.left_out = left_out;
            (s.done, s.total) = (done, done + wanted.len() as u32);
            s.bytes_done = before;
            s.bytes_total = before + wanted.iter().map(|(_, e)| e.size).sum::<u64>();
        }
        let mut told = Instant::now();
        let mut finished_older = true;
        for (dir, e) in &wanted {
            // Pictures taken during a long fetch of older ones do not wait for its end.
            if is_old(e) && started.elapsed() >= times.every {
                out.next = Duration::ZERO;
                out.later = true;
                finished_older = false;
                *lock(&phone.carried) = (lock(&phone.status).done, before);
                break;
            }
            // A time ahead of the clock does not settle by waiting.
            if (0..times.settle.as_millis() as i64).contains(&(packet::now_ms() - taken_ms(e))) {
                out.next = times.settle;
                out.later = true;
                continue;
            }
            self.picture_progress(id, phone);
            // Read at each picture: one sent from here meanwhile counts.
            let known = |hash: &str| {
                self.inner
                    .photos
                    .read(id)
                    .is_ok_and(|r| r.hashes.contains(hash))
            };
            let result = pictures::copy(files, dest, dir, e, tag, &known, &mut |have| {
                lock(&phone.status).bytes_done = before + have;
                if told.elapsed() >= PROGRESS_EVERY {
                    told = Instant::now();
                    self.picture_progress(id, phone);
                }
            })
            .await;
            match result {
                Ok((hash, placed)) => {
                    self.remember(id, pictures::key(e), hash)?;
                    out.copied += u32::from(placed);
                }
                Err("canceled") => {
                    out.next = Duration::ZERO;
                    out.later = true;
                    return Ok(out);
                }
                Err("changed-while-copying") => {
                    out.later = true;
                    finished_older = false;
                    out.next = times.settle.max(Duration::from_millis(100));
                }
                Err(cause @ ("folder-missing" | "disk-full" | "timeout" | "connection")) => {
                    out.failed += 1;
                    out.error = code(cause);
                    // A full disk is not freed in seconds.
                    out.next = match cause {
                        "disk-full" => times.every,
                        _ => times.every.min(RETRY),
                    };
                    return Ok(out);
                }
                Err(cause) => {
                    out.failed += 1;
                    out.error = code(cause);
                    finished_older = false;
                }
            }
            before += e.size;
            {
                let mut s = lock(&phone.status);
                s.done += 1;
                s.bytes_done = before;
            }
            self.picture_progress(id, phone);
        }
        if record.older && finished_older {
            let photos = &self.inner.photos;
            let _held = lock(&photos.store);
            let mut r = photos.read(id).map_err(|_| "record")?;
            r.older = false;
            photos.write(id, &r).map_err(|_| "record")?;
            self.emit(Event::PictureSettingsChanged { id: id.to_string() });
        }
        Ok(out)
    }

    /// A picture that is on both sides already, so it is not fetched.
    pub(crate) fn remember_picture(&self, id: &str, e: &Entry, hash: String) -> Result<(), Cause> {
        self.remember(id, pictures::key(e), hash)
    }

    fn remember(&self, id: &str, key: String, hash: String) -> Result<(), Cause> {
        let photos = &self.inner.photos;
        let _held = lock(&photos.store);
        let mut r = photos.read(id).map_err(|_| "record")?;
        r.copied.insert(key);
        r.hashes.insert(hash);
        photos.write(id, &r).map_err(|_| "record")
    }

    fn picture_progress(&self, id: &str, phone: &Phone) {
        let s = lock(&phone.status).clone();
        self.emit(Event::PictureProgress {
            id: id.to_string(),
            done: s.done,
            total: s.total,
            bytes_done: s.bytes_done,
            bytes_total: s.bytes_total,
        });
    }
}

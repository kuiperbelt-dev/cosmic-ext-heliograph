//! A paired phone's storage as a read-only folder of this computer, so that a program can be given
//! a file's path before anything is fetched: a small FUSE file system, mounted through
//! `fusermount3`. It shows the phone's paths below its root, so the phone's `/storage/x` is
//! `<folder>/storage/x`, and only what is in a storage root; links are not shown or followed.
//!
//! A program that waits on a file system cannot always be stopped, so every request is answered
//! within `DEADLINE`, with an error when the phone does not answer, and at once when its link is
//! gone. The thread that takes the kernel's requests never waits for the phone itself.

use crate::browse::{code, within};
use crate::core::{Core, CoreError};
use crate::pictures;
use crate::sftp::{Cause, Item, PhoneFiles};
use crate::share;
use fuser::{
    BackgroundSession, Errno, FileAttr, FileHandle, FileType, Filesystem, FopenFlags, Generation,
    INodeNo, KernelConfig, LockOwner, MountOption, OpenFlags, ReplyAttr, ReplyData, ReplyDirectory,
    ReplyEmpty, ReplyEntry, ReplyOpen, ReplyStatfs, Request,
};
use futures_util::stream::StreamExt;
use russh_sftp::protocol::SftpHandle;
use std::collections::HashMap;
use std::ffi::OsStr;
use std::fs;
use std::future::Future;
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::runtime::Handle;

/// No request waits longer than this for the phone.
const DEADLINE: Duration = Duration::from_secs(14);
/// After a request ran out of time, the phone's other requests fail at once for this long, so that
/// a copy of many files does not wait for each.
const QUIET: Duration = Duration::from_secs(10);
/// The kernel gives up the whole mount when a request is older than this, whatever the daemon does.
const KERNEL_DEADLINE: Duration = Duration::from_secs(60);
/// A folder nobody has used for this long, with nothing open, is unmounted.
const IDLE: Duration = Duration::from_secs(600);
/// How long the kernel may keep what it was told about a file.
const TTL: Duration = Duration::from_secs(1);
/// What is fetched at first of an open file: enough for a program that only looks at its start.
const FIRST: u64 = 256 * 1024;
/// A fetch that took longer than this is followed by a smaller one, so that on slow Wi-Fi a fetch
/// still ends within `DEADLINE`.
const SLOW: Duration = Duration::from_secs(4);

/// The mounted folders, by phone.
#[derive(Default)]
pub(crate) struct Folders(tokio::sync::Mutex<HashMap<String, Mounted>>);

struct Mounted {
    path: PathBuf,
    shared: Arc<Shared>,
    session: BackgroundSession,
}

impl Mounted {
    /// Takes the folder down. Programs that have something open in it get errors. Blocks for a
    /// few seconds at most.
    fn end(self) {
        self.shared.dead.store(true, Ordering::SeqCst);
        // Dropping unmounts, lazily when the folder is in use.
        drop(self.session);
        let _ = fs::remove_dir(&self.path);
    }

    /// `end` on a thread that may block. Whoever calls holds the folders' lock, so that no other
    /// mount takes the name before it is free.
    async fn end_aside(self) {
        let _ = tokio::task::spawn_blocking(move || self.end()).await;
    }
}

/// A node the kernel knows: a path on the phone, empty for the top.
struct Node {
    path: String,
    /// The size and time it had when the kernel was last told about it.
    seen: Option<(u64, u32)>,
}

#[derive(Default)]
struct Nodes {
    all: Vec<Node>,
    by_path: HashMap<String, u64>,
}

impl Nodes {
    /// The inode of `path`, the top being 1.
    fn ino(&mut self, path: &str) -> u64 {
        if let Some(ino) = self.by_path.get(path) {
            return *ino;
        }
        self.all.push(Node {
            path: path.to_string(),
            seen: None,
        });
        let ino = self.all.len() as u64;
        self.by_path.insert(path.to_string(), ino);
        ino
    }

    fn get(&mut self, ino: u64) -> Option<&mut Node> {
        self.all.get_mut(usize::try_from(ino).ok()?.checked_sub(1)?)
    }
}

/// A file open for reading, on the connection it was opened on.
struct OpenFile {
    files: Arc<PhoneFiles>,
    handle: SftpHandle,
    path: String,
    size: u64,
    mtime: u32,
    /// The phone's link it was opened over.
    conn: u64,
    read: tokio::sync::Mutex<ReadAhead>,
}

#[derive(Default)]
struct ReadAhead {
    /// Where `data` starts in the file.
    start: u64,
    /// Fetched and checked, not all of it given out yet.
    data: Vec<u8>,
    /// How much the next fetch asks for, when the reading goes on from front to back.
    next: u64,
    /// The file is no longer the one that was opened: nothing more of it is given out.
    changed: bool,
}

enum Opened {
    File(Arc<OpenFile>),
    Folder(Arc<Vec<(u64, FileType, String)>>),
}

/// What a request waits on.
struct Shared {
    core: Core,
    id: String,
    runtime: Handle,
    nodes: Mutex<Nodes>,
    open: Mutex<HashMap<u64, Opened>>,
    next: AtomicU64,
    /// One connection to the phone is made at a time.
    connecting: tokio::sync::Mutex<()>,
    used: Mutex<Instant>,
    quiet_until: Mutex<Option<Instant>>,
    /// Names that start with a dot are left out of folders.
    plain: AtomicBool,
    /// The mount is over or being taken down.
    dead: AtomicBool,
    uid: u32,
    gid: u32,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn errno(cause: Cause) -> Errno {
    match cause {
        "no-such-file" | "outside" => Errno::ENOENT,
        "denied" => Errno::EACCES,
        _ => Errno::EIO,
    }
}

/// Whether `path` is above one of the storage roots, or is one: a folder that is there for the
/// phone's paths to be found below the top.
fn leads(roots: &[String], path: &str) -> bool {
    path.is_empty()
        || roots.iter().any(|r| {
            r.trim_end_matches('/')
                .strip_prefix(path)
                .is_some_and(|below| below.is_empty() || below.starts_with('/'))
        })
}

/// The names that stand in a folder above the storage roots.
fn toward(roots: &[String], path: &str) -> Vec<String> {
    let mut names: Vec<String> = roots
        .iter()
        .filter_map(|r| {
            r.trim_end_matches('/')
                .strip_prefix(path)?
                .strip_prefix('/')
        })
        .filter_map(|below| below.split('/').next())
        .filter(|name| share::plain_file_name(name).is_some())
        .map(str::to_string)
        .collect();
    names.sort();
    names.dedup();
    names
}

impl Shared {
    fn conn(&self) -> Option<u64> {
        let st = self.core.lock();
        let link = st.devices.get(&self.id).and_then(|d| d.link.as_ref());
        link.map(|l| l.conn)
    }

    /// The result of `work`, which asks the phone, unless the link it began on goes or the time
    /// runs out.
    async fn within_time<T>(
        &self,
        work: impl Future<Output = Result<T, Cause>>,
    ) -> Result<T, Errno> {
        *lock(&self.used) = Instant::now();
        let conn = self.conn().ok_or(Errno::EIO)?;
        if self.dead.load(Ordering::SeqCst)
            || lock(&self.quiet_until).is_some_and(|t| t > Instant::now())
        {
            return Err(Errno::EIO);
        }
        let gone = async {
            while self.conn() == Some(conn) && !self.dead.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        };
        let done = tokio::select! {
            done = tokio::time::timeout(DEADLINE, work) => done,
            () = gone => return Err(Errno::EIO),
        };
        match done {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(cause)) => {
                if code(cause) == "connection" {
                    self.forget_connection().await;
                }
                Err(errno(cause))
            }
            Err(_) => {
                cosmic_ext_log::warning!(
                    "no-answer",
                    "The phone did not answer a request for its folder"
                );
                *lock(&self.quiet_until) = Some(Instant::now() + QUIET);
                self.forget_connection().await;
                Err(Errno::EIO)
            }
        }
    }

    async fn forget_connection(&self) {
        self.core.forget_browsing(&self.id).await;
    }

    async fn phone(&self) -> Result<(Arc<PhoneFiles>, Vec<String>), Cause> {
        let _one = self.connecting.lock().await;
        self.core.browsing(&self.id).await
    }

    /// Like `phone`, and then `ask`; once more on a new connection when the kept one has died
    /// unnoticed.
    async fn asked<T, F>(&self, ask: impl Fn(Arc<PhoneFiles>, Vec<String>) -> F) -> Result<T, Cause>
    where
        F: Future<Output = Result<T, Cause>>,
    {
        let (files, roots) = self.phone().await?;
        match ask(files, roots).await {
            Err(cause) if code(cause) == "connection" => {
                self.forget_connection().await;
                let (files, roots) = self.phone().await?;
                ask(files, roots).await
            }
            other => other,
        }
    }

    fn attr(&self, ino: u64, item: Option<&Item>) -> FileAttr {
        let folder = item.is_none_or(|i| i.folder);
        let size = item.filter(|i| !i.folder).map_or(0, |i| i.size);
        let skew_ms = {
            let st = self.core.lock();
            let link = st.devices.get(&self.id).and_then(|d| d.link.as_ref());
            link.map_or(0, |l| l.skew_ms)
        };
        let time = item.map_or(UNIX_EPOCH, |i| {
            let ms = (i64::from(i.mtime) * 1000).saturating_sub(skew_ms);
            UNIX_EPOCH + Duration::from_millis(u64::try_from(ms).unwrap_or(0))
        });
        FileAttr {
            ino: INodeNo(ino),
            size,
            blocks: size.div_ceil(512),
            atime: time,
            mtime: time,
            ctime: time,
            crtime: SystemTime::UNIX_EPOCH,
            kind: if folder {
                FileType::Directory
            } else {
                FileType::RegularFile
            },
            // A copy takes these with it, so they are those of an ordinary file; the mount is
            // read-only whatever they say.
            perm: if folder { 0o755 } else { 0o644 },
            nlink: if folder { 2 } else { 1 },
            uid: self.uid,
            gid: self.gid,
            rdev: 0,
            blksize: 4096,
            flags: 0,
        }
    }

    /// What is at `path` of the phone, which becomes the node's.
    async fn stat(&self, path: &str) -> Result<FileAttr, Errno> {
        let found = self
            .within_time(self.asked(|files, roots| async move {
                if leads(&roots, path) {
                    return Ok(None);
                }
                let path = within(&roots, path).ok_or("outside")?;
                // Anything else than a file or a folder, such as a link, is not there.
                let item = files.item(&path).await?.ok_or("no-such-file")?;
                Ok(Some(item))
            }))
            .await?;
        let mut nodes = lock(&self.nodes);
        let ino = nodes.ino(path);
        if let Some(node) = nodes.get(ino) {
            node.seen = found.as_ref().map(|i| (i.size, i.mtime));
        }
        drop(nodes);
        Ok(self.attr(ino, found.as_ref()))
    }

    async fn folder(&self, path: &str) -> Result<Vec<(u64, FileType, String)>, Errno> {
        let plain = self.plain.load(Ordering::SeqCst);
        let found = self
            .within_time(self.asked(|files, roots| async move {
                // A storage root is listed from the phone, what leads to one is made up here.
                let inside = within(&roots, path);
                let Some(path) = inside else {
                    if !leads(&roots, path) {
                        return Err("outside");
                    }
                    return Ok(toward(&roots, path)
                        .into_iter()
                        .map(|name| (FileType::Directory, name))
                        .collect());
                };
                let items = files.items(&path).await?.ok_or("no-such-file")?;
                Ok(items
                    .into_iter()
                    .filter(|i| share::plain_file_name(&i.name).is_some())
                    .filter(|i| !(plain && i.name.starts_with('.')))
                    .map(|i| {
                        let kind = if i.folder {
                            FileType::Directory
                        } else {
                            FileType::RegularFile
                        };
                        (kind, i.name)
                    })
                    .collect::<Vec<_>>())
            }))
            .await?;
        let mut nodes = lock(&self.nodes);
        Ok(found
            .into_iter()
            .map(|(kind, name)| (nodes.ino(&format!("{path}/{name}")), kind, name))
            .collect())
    }

    async fn open_file(&self, ino: u64) -> Result<OpenFile, Errno> {
        let (path, seen) = {
            let mut nodes = lock(&self.nodes);
            let node = nodes.get(ino).ok_or(Errno::ENOENT)?;
            (node.path.clone(), node.seen)
        };
        let conn = self.conn().ok_or(Errno::EIO)?;
        let at = path.as_str();
        let (files, handle, item) = self
            .within_time(self.asked(|files, roots| async move {
                let path = within(&roots, at).ok_or("outside")?;
                let item = files.item(&path).await?.filter(|i| !i.folder);
                let item = item.ok_or("no-such-file")?;
                let handle = files.open(&path).await?;
                Ok((files, handle, item))
            }))
            .await?;
        if let Some(node) = lock(&self.nodes).get(ino) {
            node.seen = Some((item.size, item.mtime));
        }
        // The program that asks may have been told another size.
        if seen.is_some_and(|s| s != (item.size, item.mtime)) {
            return Err(Errno::EIO);
        }
        Ok(OpenFile {
            files,
            handle,
            path,
            size: item.size,
            mtime: item.mtime,
            conn,
            read: Default::default(),
        })
    }

    /// Up to `len` bytes at `offset`, fewer only at the end.
    async fn read(&self, file: &OpenFile, offset: u64, len: u32) -> Result<Vec<u8>, Errno> {
        if self.conn() != Some(file.conn) {
            return Err(Errno::EIO);
        }
        self.within_time(async {
            let mut read = file.read.lock().await;
            if read.changed {
                return Err("changed-while-copying");
            }
            let end = offset.saturating_add(u64::from(len)).min(file.size);
            let mut out = vec![];
            let mut at = offset;
            while at < end {
                let held = read.start + read.data.len() as u64;
                if at < read.start || at >= held {
                    // Going on where the last fetch ended, or starting, reads ahead; a jump
                    // fetches what was asked for.
                    let size = if at == held {
                        read.next.max(FIRST)
                    } else {
                        end - at
                    };
                    let began = Instant::now();
                    let data = file.fetch(at, size.min(file.size - at)).await;
                    if data == Err("changed-while-copying") {
                        read.changed = true;
                    }
                    read.data = data?;
                    read.start = at;
                    read.next = if began.elapsed() > SLOW {
                        (size / 2).max(FIRST)
                    } else {
                        (size * 4).clamp(FIRST, pictures::BATCH)
                    };
                }
                let from = (at - read.start) as usize;
                let to = ((end - read.start) as usize).min(read.data.len());
                out.extend_from_slice(read.data.get(from..to).ok_or("server-error")?);
                at = read.start + to as u64;
            }
            Ok(out)
        })
        .await
    }
}

impl OpenFile {
    /// `len` bytes from `start`, if the file is still the one opened.
    async fn fetch(&self, start: u64, len: u64) -> Result<Vec<u8>, Cause> {
        let end = start + len;
        let mut data = Vec::with_capacity((end - start) as usize);
        let mut pieces = pictures::pieces(&self.files, &self.handle, start, end);
        let mut failed = None;
        while let Some(piece) = pieces.next().await {
            match piece {
                Ok(piece) => data.extend_from_slice(&piece),
                Err(cause) => {
                    failed = Some(cause);
                    break;
                }
            }
        }
        drop(pieces);
        if failed.is_some_and(|c| code(c) == "connection") {
            return Err("connection");
        }
        // A file that shrank ends early.
        if self.files.stat(&self.path).await? != (self.size, self.mtime) {
            return Err("changed-while-copying");
        }
        match failed {
            Some(cause) => Err(cause),
            None if data.len() as u64 != end - start => Err("changed-while-copying"),
            None => Ok(data),
        }
    }
}

struct PhoneFs(Arc<Shared>);

impl PhoneFs {
    fn spawn<F: Future<Output = ()> + Send + 'static>(&self, work: impl FnOnce(Arc<Shared>) -> F) {
        self.0.runtime.spawn(work(self.0.clone()));
    }
}

impl Filesystem for PhoneFs {
    fn init(&mut self, _req: &Request, config: &mut KernelConfig) -> io::Result<()> {
        // An older kernel has no such limit; the daemon's own holds either way.
        let _ = config.set_request_timeout(KERNEL_DEADLINE);
        Ok(())
    }

    /// The mount is over, also when something else unmounted it or the kernel gave it up.
    fn destroy(&self) {
        self.0.dead.store(true, Ordering::SeqCst);
    }

    fn lookup(&self, _req: &Request, parent: INodeNo, name: &OsStr, reply: ReplyEntry) {
        let parent = lock(&self.0.nodes).get(parent.0).map(|n| n.path.clone());
        let name = name.to_str().and_then(share::plain_file_name);
        let (Some(parent), Some(name)) = (parent, name) else {
            return reply.error(Errno::ENOENT);
        };
        let path = format!("{parent}/{name}");
        self.spawn(|fs| async move {
            match fs.stat(&path).await {
                Ok(attr) => reply.entry(&TTL, &attr, Generation(0)),
                Err(e) => reply.error(e),
            }
        });
    }

    fn getattr(&self, _req: &Request, ino: INodeNo, _fh: Option<FileHandle>, reply: ReplyAttr) {
        let Some(path) = lock(&self.0.nodes).get(ino.0).map(|n| n.path.clone()) else {
            return reply.error(Errno::ENOENT);
        };
        // The top is there without the phone, so that the folder can be looked at and unmounted.
        if path.is_empty() {
            return reply.attr(&TTL, &self.0.attr(ino.0, None));
        }
        self.spawn(|fs| async move {
            match fs.stat(&path).await {
                Ok(attr) => reply.attr(&TTL, &attr),
                Err(e) => reply.error(e),
            }
        });
    }

    fn open(
        &self,
        _req: &Request,
        ino: INodeNo,
        _flags: OpenFlags,
        _kill_suid_gid: bool,
        reply: ReplyOpen,
    ) {
        self.spawn(|fs| async move {
            match fs.open_file(ino.0).await {
                Ok(file) => {
                    let fh = fs.next.fetch_add(1, Ordering::SeqCst);
                    lock(&fs.open).insert(fh, Opened::File(Arc::new(file)));
                    // Every read comes here: the kernel keeps one size and one set of pages for
                    // a path, shared by all programs, which would hide that the file changed.
                    reply.opened(FileHandle(fh), FopenFlags::FOPEN_DIRECT_IO);
                }
                Err(e) => reply.error(e),
            }
        });
    }

    fn read(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        size: u32,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        reply: ReplyData,
    ) {
        let file = match lock(&self.0.open).get(&fh.0) {
            Some(Opened::File(file)) => file.clone(),
            _ => return reply.error(Errno::EBADF),
        };
        self.spawn(|fs| async move {
            match fs.read(&file, offset, size).await {
                Ok(data) => reply.data(&data),
                Err(e) => reply.error(e),
            }
        });
    }

    fn release(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        _lock_owner: Option<LockOwner>,
        _flush: bool,
        reply: ReplyEmpty,
    ) {
        let gone = lock(&self.0.open).remove(&fh.0);
        reply.ok();
        *lock(&self.0.used) = Instant::now();
        if let Some(Opened::File(file)) = gone {
            self.spawn(|_| async move {
                let close = file.files.close(file.handle.clone());
                let _ = tokio::time::timeout(DEADLINE, close).await;
            });
        }
    }

    fn opendir(&self, _req: &Request, ino: INodeNo, _flags: OpenFlags, reply: ReplyOpen) {
        let Some(path) = lock(&self.0.nodes).get(ino.0).map(|n| n.path.clone()) else {
            return reply.error(Errno::ENOENT);
        };
        self.spawn(|fs| async move {
            match fs.folder(&path).await {
                Ok(list) => {
                    let fh = fs.next.fetch_add(1, Ordering::SeqCst);
                    lock(&fs.open).insert(fh, Opened::Folder(Arc::new(list)));
                    reply.opened(FileHandle(fh), FopenFlags::empty());
                }
                Err(e) => reply.error(e),
            }
        });
    }

    fn readdir(
        &self,
        _req: &Request,
        ino: INodeNo,
        fh: FileHandle,
        offset: u64,
        mut reply: ReplyDirectory,
    ) {
        let list = match lock(&self.0.open).get(&fh.0) {
            Some(Opened::Folder(list)) => list.clone(),
            _ => return reply.error(Errno::EBADF),
        };
        let dots = [(ino.0, "."), (ino.0, "..")]
            .into_iter()
            .map(|(ino, name)| (ino, FileType::Directory, name));
        let all = dots.chain(list.iter().map(|(i, k, n)| (*i, *k, n.as_str())));
        for (at, (ino, kind, name)) in all.enumerate().skip(offset as usize) {
            if reply.add(INodeNo(ino), at as u64 + 1, kind, name) {
                break;
            }
        }
        reply.ok();
    }

    fn releasedir(
        &self,
        _req: &Request,
        _ino: INodeNo,
        fh: FileHandle,
        _flags: OpenFlags,
        reply: ReplyEmpty,
    ) {
        lock(&self.0.open).remove(&fh.0);
        *lock(&self.0.used) = Instant::now();
        reply.ok();
    }

    fn statfs(&self, _req: &Request, _ino: INodeNo, reply: ReplyStatfs) {
        reply.statfs(0, 0, 0, 0, 0, 4096, 255, 4096);
    }
}

/// Where `fusermount3` is, when it is installed.
fn fusermount() -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|d| d.join("fusermount3"))
        .find(|p| p.is_file())
}

/// The mount points of this process's view of the file systems.
fn mount_points() -> Vec<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let Ok(info) = fs::read("/proc/self/mountinfo") else {
        return vec![];
    };
    info.split(|b| *b == b'\n')
        .filter_map(|line| line.split(|b| *b == b' ').nth(4))
        .map(|field| {
            // Spaces and such are written as three octal digits.
            let mut path = Vec::with_capacity(field.len());
            let mut i = 0;
            while i < field.len() {
                let octal = field.get(i + 1..i + 4).filter(|_| field[i] == b'\\');
                let byte = octal
                    .and_then(|o| std::str::from_utf8(o).ok())
                    .and_then(|o| u8::from_str_radix(o, 8).ok());
                match byte {
                    Some(byte) => {
                        path.push(byte);
                        i += 4;
                    }
                    None => {
                        path.push(field[i]);
                        i += 1;
                    }
                }
            }
            PathBuf::from(std::ffi::OsString::from_vec(path))
        })
        .collect()
}

/// Unmounts what a daemon that was killed left mounted directly in `dir`: a folder that answers
/// every request with "not connected". Nothing anywhere else is touched.
pub(crate) fn clear_stale(dir: &Path) {
    // The kernel names mount points without links on the way.
    let Ok(dir) = dir.canonicalize() else {
        return;
    };
    let Some(helper) = fusermount() else {
        return;
    };
    for path in mount_points() {
        let gone = |e: io::Error| e.raw_os_error() == Some(Errno::ENOTCONN.code());
        // Asking for the top's attributes does not reach a phone, as listing it would.
        if path.parent() == Some(dir.as_path()) && fs::metadata(&path).err().is_some_and(gone) {
            let done = Command::new(&helper)
                .args(["-u", "-q", "-z", "--"])
                .arg(&path)
                .stdin(Stdio::null())
                .status();
            if done.is_ok_and(|s| s.success()) {
                let _ = fs::remove_dir(&path);
                cosmic_ext_log::info!(
                    "unmounted",
                    "A phone's folder left from last time was unmounted"
                );
            }
        }
    }
}

/// Makes the folder `name` in `dir` and mounts `shared` on it.
fn mount(dir: &Path, name: &str, shared: Arc<Shared>) -> io::Result<(PathBuf, BackgroundSession)> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true).mode(0o700);
    builder.create(dir)?;
    clear_stale(dir);
    let path = dir.join(name);
    match builder.create(&path) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let mut config = fuser::Config::default();
    // Without `allow_other`, so only this user gets in.
    config.mount_options = vec![
        MountOption::FSName("heliograph".into()),
        MountOption::Subtype("heliograph".into()),
        MountOption::RO,
        MountOption::NoSuid,
        MountOption::NoDev,
        MountOption::NoExec,
        MountOption::NoAtime,
        MountOption::DefaultPermissions,
    ];
    let session = fuser::spawn_mount(PhoneFs(shared), &path, &config)?;
    Ok((path, session))
}

impl Core {
    /// The folder of this computer that shows a connected phone's storage, mounted if it is not.
    /// The phone's path `/storage/x` is the folder followed by that. `hidden` shows names that
    /// start with a dot in its folders. Nothing is asked of the phone. An error is "no-fuse" when
    /// this computer cannot mount it, else one of the codes of listing.
    pub async fn phone_folder(&self, id: &str, hidden: bool) -> Result<PathBuf, CoreError> {
        self.phone_in_reach(id)?;
        let fail = |m: &str| CoreError(m.to_string());
        let mut folders = self.inner.folders.0.lock().await;
        if let Some(m) = folders.get(id)
            && !m.shared.dead.load(Ordering::SeqCst)
        {
            m.shared.plain.store(!hidden, Ordering::SeqCst);
            *lock(&m.shared.used) = Instant::now();
            return Ok(m.path.clone());
        }
        if let Some(dead) = folders.remove(id) {
            dead.end_aside().await;
        }
        if fusermount().is_none() || !Path::new("/dev/fuse").exists() {
            return Err(fail("no-fuse"));
        }
        let taken: Vec<PathBuf> = folders.values().map(|m| m.path.clone()).collect();
        let name = self.folder_name(id, &taken);
        let dir = self.inner.cfg.mount_dir.clone();
        let core = self.clone();
        let id_owned = id.to_string();
        let runtime = Handle::current();
        let made = tokio::task::spawn_blocking(move || {
            let owner = fs::metadata("/proc/self")?;
            let shared = Arc::new(Shared {
                core,
                id: id_owned,
                runtime,
                nodes: Default::default(),
                open: Default::default(),
                next: AtomicU64::new(1),
                connecting: Default::default(),
                used: Mutex::new(Instant::now()),
                quiet_until: Default::default(),
                plain: AtomicBool::new(!hidden),
                dead: AtomicBool::new(false),
                uid: owner.uid(),
                gid: owner.gid(),
            });
            lock(&shared.nodes).ino("");
            let (path, session) = mount(&dir, &name, shared.clone())?;
            Ok::<_, io::Error>(Mounted {
                path,
                shared,
                session,
            })
        })
        .await;
        let mounted = match made {
            Ok(Ok(mounted)) => mounted,
            Ok(Err(e)) => {
                cosmic_ext_log::error!(
                    "mount-failed",
                    "A phone's folder could not be mounted: {}",
                    e.kind()
                );
                return Err(fail("mount-failed"));
            }
            Err(e) => return Err(CoreError(e.to_string())),
        };
        let path = mounted.path.clone();
        let shared = Arc::downgrade(&mounted.shared);
        folders.insert(id.to_string(), mounted);
        let (core, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(30)).await;
                let mut folders = core.inner.folders.0.lock().await;
                let Some(m) = folders.get(&id) else {
                    return;
                };
                // Another mount of the same phone has its own watcher.
                if !std::ptr::eq(Arc::as_ptr(&m.shared), shared.as_ptr()) {
                    return;
                }
                let idle =
                    lock(&m.shared.open).is_empty() && lock(&m.shared.used).elapsed() >= IDLE;
                if idle || m.shared.dead.load(Ordering::SeqCst) {
                    if let Some(m) = folders.remove(&id) {
                        m.end_aside().await;
                    }
                    return;
                }
            }
        });
        Ok(path)
    }

    /// The phone's name made safe for a folder, told apart from another phone of the same name,
    /// connected or away, and from the folders in `taken`, which are mounted.
    fn folder_name(&self, id: &str, taken: &[PathBuf]) -> String {
        let devices = self.devices();
        let own = devices.iter().find(|d| d.id == id);
        let name = pictures::folder_name(own.map_or("", |d| d.name.as_str()));
        let shared = devices
            .iter()
            .any(|d| d.id != id && pictures::folder_name(&d.name) == name)
            || taken
                .iter()
                .any(|p| p.file_name() == Some(OsStr::new(&name)));
        if shared {
            format!("{name} ({})", id.chars().take(6).collect::<String>())
        } else {
            name
        }
    }

    /// Takes down the folder of a phone that is no longer paired.
    pub(crate) fn forget_folder(&self, id: &str) {
        let (core, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let mut folders = core.inner.folders.0.lock().await;
            if let Some(m) = folders.remove(&id) {
                m.end_aside().await;
            }
        });
    }

    /// Takes every folder down, when the daemon ends.
    pub(crate) fn end_folders(&self) {
        // Held only while a folder is being mounted, when the process's end takes it down.
        if let Ok(mut folders) = self.inner.folders.0.try_lock() {
            folders.drain().for_each(|(_, m)| m.end());
        }
    }
}

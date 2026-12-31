//! Copies of the phone's files that are only for looking at. Each stands read-only in a private
//! folder of ours, `<device>/<key>/<name>`, where the key follows from the file's path, size and
//! time on the phone, so a file that is unchanged is not fetched twice. Copies are thrown away a
//! day after their last use, and the oldest beyond a size limit.

use crate::browse::{self, Node};
use crate::core::{Core, CoreError};
use crate::pictures;
use crate::send::Transfer;
use crate::sftp::{Item, PhoneFiles};
use crate::share;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

/// A copy not used for this long goes.
const KEEP: Duration = Duration::from_secs(24 * 60 * 60);
/// The most the copies take together.
const MOST: u64 = 2 * 1024 * 1024 * 1024;
/// The length of a copy's folder name, hex digits.
const KEY: usize = 32;

/// The fetch under way for each phone: its transfer number.
#[derive(Default)]
pub(crate) struct Looks(Mutex<HashMap<String, u64>>);

/// The folders in `dir` that are folders themselves, not links to one.
fn folders(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| Some((e.file_name().into_string().ok()?, e.path())))
        .collect()
}

fn is_key(name: &str) -> bool {
    name.len() == KEY && name.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Removes the files in a copy's folder, and it. Links and folders in it are not ours and stay,
/// and then so does the folder.
fn remove_copy(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = fs::remove_file(e.path());
        }
    }
    let _ = fs::remove_dir(dir);
}

/// Throws away the copies unused for a day, then the longest unused until the rest fit in
/// `most` bytes. `keep` stays whatever its age and size.
fn clean(root: &Path, keep: Option<&Path>, now: SystemTime, most: u64) {
    if !fs::symlink_metadata(root).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let mut left = Vec::new();
    let mut total = 0;
    for (_, device) in folders(root) {
        for (key, dir) in folders(&device) {
            if !is_key(&key) {
                continue;
            }
            let size: u64 = fs::read_dir(&dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| e.metadata().ok())
                .filter(fs::Metadata::is_file)
                .map(|m| m.len())
                .sum();
            let used = fs::symlink_metadata(&dir)
                .and_then(|m| m.modified())
                .unwrap_or(now);
            if keep != Some(&dir) && now.duration_since(used).is_ok_and(|a| a > KEEP) {
                remove_copy(&dir);
                continue;
            }
            total += size;
            left.push((used, size, dir));
        }
    }
    left.sort();
    for (_, size, dir) in left {
        if total <= most {
            break;
        }
        if keep != Some(&dir) {
            remove_copy(&dir);
            total -= size;
        }
    }
    for (_, device) in folders(root) {
        // Only an empty one goes.
        let _ = fs::remove_dir(device);
    }
}

fn private_folder(dir: &Path) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

fn key(path: &str, size: u64, mtime: u32) -> String {
    let mut digest = Sha256::new();
    digest.update(path.as_bytes());
    digest.update([0]);
    digest.update(size.to_le_bytes());
    digest.update(mtime.to_le_bytes());
    hex::encode(digest.finalize())[..KEY].to_string()
}

/// Notes that the copy in `dir` was used now.
fn used(dir: &Path) {
    let _ = File::open(dir).and_then(|f| f.set_modified(SystemTime::now()));
}

impl Core {
    /// Throws away the copies that are due, except the one in `keep`.
    pub(crate) fn clean_looks(&self, keep: Option<&Path>) {
        clean(&self.inner.cfg.look_dir, keep, SystemTime::now(), MOST);
    }

    /// Removes every copy of one phone's files.
    pub(crate) fn forget_looks(&self, id: &str) {
        let root = &self.inner.cfg.look_dir;
        if share::plain_file_name(id).is_none() {
            return;
        }
        for (name, device) in folders(root) {
            if name == id {
                for (key, dir) in folders(&device) {
                    if is_key(&key) {
                        remove_copy(&dir);
                    }
                }
                let _ = fs::remove_dir(&device);
            }
        }
    }

    /// Stops the fetch under way for this phone, if there is one.
    pub fn cancel_look(&self, id: &str) {
        let looks = self.inner.looks.0.lock();
        if let Some(number) = looks.unwrap_or_else(PoisonError::into_inner).get(id) {
            self.cancel_send(*number);
        }
    }

    /// A read-only copy of a file of the phone, to look at: the one already here when the file
    /// has not changed, else fetched now. It is listed with the transfers while it is on its
    /// way, and a second call for the same phone stops the first. An error is one of the codes
    /// listed in docs/DESIGN.md.
    pub async fn fetch_to_look(&self, id: &str, path: &str) -> Result<PathBuf, CoreError> {
        self.phone_in_reach(id)?;
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        let t = self.start_transfer(id, name, false, String::new());
        t.mark_look();
        let number = t.number;
        let looks = self.inner.looks.0.lock();
        let before = looks
            .unwrap_or_else(PoisonError::into_inner)
            .insert(id.to_string(), number);
        if let Some(before) = before {
            self.cancel_send(before);
        }
        let path = path.to_string();
        let runtime = tokio::runtime::Handle::current();
        // Writing to disk does not belong on the threads that serve the links.
        let done = tokio::task::spawn_blocking(move || {
            let result = runtime.block_on(t.fetch(&path));
            t.ended();
            result
        })
        .await;
        done.unwrap_or(Err("files-failed")).map_err(|cause| {
            cosmic_ext_log::error!("fetch-failed", "Fetching a file to look at failed: {cause}");
            CoreError(browse::code(cause).to_string())
        })
    }
}

impl Transfer {
    async fn fetch(&self, path: &str) -> Result<PathBuf, &'static str> {
        let mut stop = self.cancel.clone();
        // Connecting can hang for long. The copy itself stops on its own, and removes its part.
        let (files, roots) = tokio::select! {
            r = self.core.browsing(&self.id) => r?,
            _ = stop.wait_for(|c| *c) => return Err("canceled"),
        };
        let path = browse::within(&roots, path).ok_or("outside")?;
        let name = path.rsplit('/').next().and_then(share::plain_file_name);
        let name = name.ok_or("bad-name")?.to_string();
        let now = files.lstat(&path).await?;
        if !now.file_type().is_file() {
            return Err("not-a-file");
        }
        let (size, mtime) = (now.size.unwrap_or(0), now.mtime.unwrap_or(0));
        let root = &self.core.inner.cfg.look_dir;
        let dir = root.join(&self.id).join(key(&path, size, mtime));
        let here = dir.join(&name);
        self.core.clean_looks(Some(&dir));
        if fs::symlink_metadata(&here).is_ok_and(|m| m.is_file() && m.len() == size) {
            used(&dir);
            return Ok(here);
        }
        if self.canceled() {
            return Err("canceled");
        }
        private_folder(&dir).map_err(pictures::disk)?;
        fs::set_permissions(root, fs::Permissions::from_mode(0o700)).map_err(pictures::disk)?;
        let item = Item {
            name,
            folder: false,
            size,
            mtime,
        };
        let copied = self.copy_one(&files, path, item, &dir).await;
        match &copied {
            Ok(file) => {
                fs::set_permissions(file, fs::Permissions::from_mode(0o400))
                    .map_err(pictures::disk)?;
                used(&dir);
            }
            // Only if nothing is in it.
            Err(_) => drop(fs::remove_dir(&dir)),
        }
        copied
    }

    async fn copy_one(
        &self,
        files: &PhoneFiles,
        remote: String,
        item: Item,
        into: &Path,
    ) -> Result<PathBuf, &'static str> {
        let size = item.size;
        self.progress(0, size);
        let node = Node {
            parent: 0,
            remote,
            item,
        };
        let mut told = Instant::now();
        let copied = self
            .copy_file(files, &node, into, (0, size), &mut told)
            .await?;
        self.progress(size, size);
        Ok(copied)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn cleaning_never_reaches_outside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("look");
        let outside = dir.path().join("outside");
        let key = "0123456789abcdef0123456789abcdef";
        let file = |p: PathBuf| {
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(&p, "keep").unwrap();
            p
        };
        let kept = [
            file(outside.join(key).join("a")),
            file(root.join("phone/notes/mine")),
            file(root.join("phone/loose")),
        ];
        // Links where a phone's folder, a copy's folder and a copy would be.
        symlink(&outside, root.join("linked")).unwrap();
        symlink(outside.join(key), root.join("phone").join(key)).unwrap();
        let ours = file(root.join("phone").join("f".repeat(KEY)).join("copy"));
        symlink(&kept[0], ours.with_file_name("link")).unwrap();

        let later = SystemTime::now() + 2 * KEEP;
        clean(&root, None, later, 0);
        assert!(!ours.exists());
        for path in &kept {
            assert_eq!(fs::read_to_string(path).unwrap(), "keep", "{path:?}");
        }
        // A folder that is itself a link is left alone.
        let away = dir.path().join("away");
        symlink(&outside, &away).unwrap();
        clean(&away, None, later, 0);
        assert!(kept[0].exists());
    }
}

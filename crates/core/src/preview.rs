//! A small picture of a picture on the phone, for the window's list and grid: the preview the
//! camera put into a JPEG, or a small file whole. Nothing is decoded here and nothing is written.
//! Previews give way to listing, copying and the check for new pictures.

use crate::browse;
use crate::core::{Core, CoreError};
use crate::exif::{self, Found};
use crate::sftp::{Cause, PhoneFiles};
use russh_sftp::protocol::SftpHandle;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::sync::{Mutex, Semaphore};

/// Previews read at once.
const AT_ONCE: usize = 3;
/// The most of a JPEG that is read while looking for its preview.
const HEAD: usize = 256 * 1024;
/// A picture without a preview is read whole up to this size.
const WHOLE: u64 = 8 * 1024 * 1024;
/// The most the app's server returns for one read.
const CHUNK: usize = 63 * 1024;

pub(crate) struct Previews {
    slots: Semaphore,
    /// Held by the one preview that runs while files are copied.
    alone: Mutex<()>,
    /// Held while the connection is opened, so that several previews open one.
    opening: Mutex<()>,
    /// Listings under way.
    pub(crate) listing: AtomicUsize,
}

impl Default for Previews {
    fn default() -> Self {
        Previews {
            slots: Semaphore::new(AT_ONCE),
            alone: Mutex::default(),
            opening: Mutex::default(),
            listing: AtomicUsize::new(0),
        }
    }
}

/// The bytes of a picture and the EXIF orientation to show it with: 0 where the picture's own
/// data says it. Empty when there is no preview.
pub type Preview = (Vec<u8>, u32);

impl Core {
    pub async fn phone_preview(&self, id: &str, path: &str) -> Result<Preview, CoreError> {
        self.phone_in_reach(id)?;
        let previews = &self.inner.previews;
        let _slot = previews.slots.acquire().await;
        let busy = !self.transfers().is_empty() || self.picture_status(id)?.busy;
        let _alone = match busy {
            true => Some(previews.alone.lock().await),
            false => None,
        };
        self.read_preview(id, path).await.map_err(|cause| {
            cosmic_ext_log::debug!("preview-failed", "Reading a preview failed: {cause}");
            CoreError(browse::code(cause).to_string())
        })
    }

    async fn after_listings(&self) {
        while self.inner.previews.listing.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    async fn read_preview(&self, id: &str, path: &str) -> Result<Preview, Cause> {
        self.after_listings().await;
        let (files, roots) = {
            let _one = self.inner.previews.opening.lock().await;
            self.browsing(id).await?
        };
        let path = browse::within(&roots, path).ok_or("outside")?;
        let kind = path.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
        let jpeg = matches!(kind.as_deref(), Some("jpg" | "jpeg"));
        if !jpeg && !matches!(kind.as_deref(), Some("png" | "webp" | "gif")) {
            return Ok((Vec::new(), 0));
        }
        let found = files.lstat(&path).await?;
        if !found.file_type().is_file() {
            return Ok((Vec::new(), 0));
        }
        let size = found.size.unwrap_or(0);
        if !jpeg && size > WHOLE {
            return Ok((Vec::new(), 0));
        }
        let file = files.open(&path).await?;
        let read = self.read_open(&files, &file, jpeg, size).await;
        let _ = files.close(file).await;
        read
    }

    async fn read_open(
        &self,
        files: &PhoneFiles,
        file: &SftpHandle,
        jpeg: bool,
        size: u64,
    ) -> Result<Preview, Cause> {
        let mut data = Vec::new();
        if jpeg {
            let mut wanted = 2;
            while wanted <= HEAD && self.read_on(files, file, &mut data, HEAD).await? {
                match exif::preview(&data) {
                    Found::Preview(at, turned) => return Ok((data[at].to_vec(), turned)),
                    Found::More(n) => wanted = n,
                    Found::Nothing => break,
                }
            }
        }
        if size > WHOLE {
            return Ok((Vec::new(), 0));
        }
        let limit = WHOLE as usize;
        while self.read_on(files, file, &mut data, limit).await? {}
        Ok((data, 0))
    }

    /// Reads the next piece onto `data`, up to `limit` bytes in all. False when there is no more.
    async fn read_on(
        &self,
        files: &PhoneFiles,
        file: &SftpHandle,
        data: &mut Vec<u8>,
        limit: usize,
    ) -> Result<bool, Cause> {
        let room = limit.saturating_sub(data.len()).min(CHUNK);
        if room == 0 {
            return Ok(false);
        }
        self.after_listings().await;
        let got = files.read(file, data.len() as u64, room as u32).await?;
        let more = !got.is_empty();
        data.extend(got.into_iter().take(room));
        Ok(more)
    }
}

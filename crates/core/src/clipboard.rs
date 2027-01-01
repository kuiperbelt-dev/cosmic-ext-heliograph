//! Copied text, both ways: per phone switches, the rules for what is sent, and the desktop's
//! clipboard over the Wayland data-control protocol. The text is never logged.

use crate::core::{Core, CoreError, Event};
use crate::packet::{self, Packet};
use crate::{share, store};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Debug;
use std::fs;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};
use wl_clipboard_rs::{copy, paste, watch};

/// How long a change made here for a phone is expected to take to come back from the watcher.
const OWN_CHANGE: Duration = Duration::from_secs(5);
const READ_WAIT: Duration = Duration::from_secs(2);
const PASSWORD_HINT: &str = "x-kde-passwordManagerHint";
const TEXT_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// Text that is on the clipboard now.
pub struct Copied {
    pub text: String,
    /// The program it was copied from marked it as a password.
    pub password: bool,
    /// It was there before the watching started.
    pub initial: bool,
}

/// The desktop's clipboard.
pub trait Clipboard: Send + Sync + Debug {
    /// Why it cannot be used, as `no-display` or `no-data-control`.
    fn check(&self) -> Result<(), &'static str>;
    fn set(&self, text: String);
    fn set_picture(&self, png: Vec<u8>);
    /// Reports the text on the clipboard now and after every change, for as long as the process
    /// runs.
    fn watch(&self, changed: Box<dyn Fn(Copied) + Send>);
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ClipboardSwitches {
    /// Text copied here goes to the phone.
    pub send: bool,
    /// Text copied on the phone goes onto this clipboard.
    pub receive: bool,
    /// Passwords are sent too.
    pub passwords: bool,
    /// A picture shared by itself goes onto this clipboard.
    pub pictures: bool,
}

pub(crate) struct ClipState {
    dir: PathBuf,
    watching: bool,
    /// Hash of the text last known to be on the clipboard.
    seen: Option<[u8; 32]>,
    /// Changes made for a phone that the watcher has not reported yet.
    own: Vec<([u8; 32], Instant)>,
    /// When the clipboard last changed, or when the daemon started.
    changed_ms: i64,
}

impl ClipState {
    pub(crate) fn open(state_dir: &Path) -> io::Result<ClipState> {
        let dir = state_dir.join("clipboard");
        fs::create_dir_all(&dir)?;
        Ok(ClipState {
            dir,
            watching: false,
            seen: None,
            own: vec![],
            changed_ms: packet::now_ms(),
        })
    }

    /// Everything off when nothing is stored or it cannot be read.
    fn switches(&self, id: &str) -> ClipboardSwitches {
        fs::read(self.dir.join(format!("{id}.json")))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }
}

fn hash(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

fn fits(text: &str) -> bool {
    !text.is_empty() && text.len() <= share::MAX_TEXT
}

impl Core {
    fn clip(&self) -> MutexGuard<'_, ClipState> {
        self.inner
            .clip
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn paired_only(&self, id: &str) -> Result<(), CoreError> {
        match self.inner.trust.get(id) {
            Some(_) => Ok(()),
            None => Err(CoreError("device is not paired".into())),
        }
    }

    /// A paired phone's switches, and why the clipboard cannot be used (empty when it can).
    pub fn clipboard_settings(
        &self,
        id: &str,
    ) -> Result<(ClipboardSwitches, &'static str), CoreError> {
        self.paired_only(id)?;
        let error = match &self.inner.cfg.clipboard {
            Some(c) => c.check().err().unwrap_or(""),
            None => "no-display",
        };
        Ok((self.clip().switches(id), error))
    }

    pub fn set_clipboard_settings(
        &self,
        id: &str,
        switches: ClipboardSwitches,
    ) -> Result<(), CoreError> {
        self.paired_only(id)?;
        let path = self.clip().dir.join(format!("{id}.json"));
        store::write_json(&path, &switches)
            .map_err(|_| CoreError("the clipboard settings cannot be saved".into()))?;
        self.watch_clipboard(id);
        self.emit(Event::ClipboardSettingsChanged { id: id.to_string() });
        Ok(())
    }

    pub(crate) fn forget_clipboard(&self, id: &str) {
        let path = self.clip().dir.join(format!("{id}.json"));
        let _ = fs::remove_file(path);
    }

    /// Starts watching the clipboard once a switch of this phone is on.
    pub(crate) fn watch_clipboard(&self, id: &str) {
        let Some(backend) = &self.inner.cfg.clipboard else {
            return;
        };
        {
            let mut clip = self.clip();
            let s = clip.switches(id);
            if clip.watching || !(s.send || s.receive) {
                return;
            }
            clip.watching = true;
        }
        let core = self.clone();
        backend.watch(Box::new(move |c| core.clipboard_changed(c)));
    }

    /// The clipboard here changed.
    fn clipboard_changed(&self, copied: Copied) {
        if *self.inner.stop.borrow() {
            return;
        }
        let h = hash(&copied.text);
        {
            let mut clip = self.clip();
            clip.own.retain(|(_, at)| at.elapsed() < OWN_CHANGE);
            if let Some(i) = clip.own.iter().position(|(own, _)| *own == h) {
                clip.own.remove(i);
                return;
            }
            if clip.seen.replace(h) == Some(h) || copied.initial {
                return;
            }
            clip.changed_ms = packet::now_ms();
        }
        if !fits(&copied.text) {
            return;
        }
        for d in self.devices() {
            let s = self.clip().switches(&d.id);
            if d.reachable && s.send && (s.passwords || !copied.password) {
                let p = Packet::new(
                    packet::T_CLIPBOARD,
                    serde_json::json!({"content": copied.text}),
                );
                // A link that just closed is not an error worth telling.
                let _ = self.send_paired(&d.id, p);
            }
        }
    }

    /// A paired phone sent its clipboard. `copied_ms` is set for the one it sends on connecting,
    /// which only counts when it is newer than what is here.
    pub(crate) fn clipboard_from_phone(&self, id: &str, text: &str, copied_ms: Option<i64>) {
        self.emit(Event::ClipboardReceived {
            id: id.to_string(),
            text: text.to_string(),
        });
        let Some(backend) = &self.inner.cfg.clipboard else {
            return;
        };
        let skew_ms = self
            .lock()
            .devices
            .get(id)
            .and_then(|d| d.link.as_ref())
            .map_or(0, |l| l.skew_ms);
        let mut clip = self.clip();
        if !clip.switches(id).receive
            || !fits(text)
            || copied_ms.is_some_and(|t| t.saturating_sub(skew_ms) <= clip.changed_ms)
        {
            return;
        }
        let h = hash(text);
        if clip.seen.replace(h) == Some(h) {
            return;
        }
        clip.own.push((h, Instant::now()));
        clip.changed_ms = packet::now_ms();
        drop(clip);
        backend.set(text.to_string());
    }

    /// Puts the given text on the phone's clipboard, asked for by the user.
    pub fn send_clipboard(&self, id: &str, text: &str) -> Result<(), CoreError> {
        let p = Packet::new(packet::T_CLIPBOARD, serde_json::json!({"content": text}));
        self.send_paired(id, p)?;
        self.add_history(id, true, "text", text);
        Ok(())
    }
}

/// The clipboard of the Wayland session in `WAYLAND_DISPLAY`.
#[derive(Debug)]
pub struct WaylandClipboard {
    to_set: mpsc::Sender<(Vec<u8>, copy::MimeType)>,
}

impl WaylandClipboard {
    #[allow(clippy::new_without_default)]
    pub fn new() -> WaylandClipboard {
        let (to_set, wanted) = mpsc::channel::<(Vec<u8>, copy::MimeType)>();
        // One thread, so that two of them arrive in the order they came.
        std::thread::spawn(move || {
            for (data, mime) in wanted {
                let source = copy::Source::Bytes(data.into());
                if let Err(e) = copy::Options::new().copy(source, mime) {
                    cosmic_ext_log::error!(
                        "clipboard-unset",
                        "The clipboard could not be written: {e}"
                    );
                }
            }
        });
        WaylandClipboard { to_set }
    }
}

fn watcher() -> Result<watch::Watcher, &'static str> {
    watch::Watcher::new(watch::ClipboardType::Regular, paste::Seat::Unspecified).map_err(
        |e| match e {
            paste::Error::MissingProtocol { .. } => "no-data-control",
            _ => "no-display",
        },
    )
}

/// At most one byte over the limit, and `None` when the program that copied does not deliver.
fn read_offer(offer: &mut watch::Offer<'_>, mime: &str) -> Option<Vec<u8>> {
    let pipe = offer.receive(mime).ok()?;
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut v = vec![];
        let read = pipe.take(share::MAX_TEXT as u64 + 1).read_to_end(&mut v);
        let _ = tx.send(read.ok().map(|_| v));
    });
    rx.recv_timeout(READ_WAIT).ok()?
}

fn follow(mut w: watch::Watcher, changed: &dyn Fn(Copied)) {
    let mut initial = true;
    while let Ok(Some(event)) = w.next_event() {
        if let watch::ClipboardEvent::Changed {
            mime_types,
            mut offer,
            ..
        } = event
            && let Some(mime) = TEXT_TYPES
                .iter()
                .find(|t| mime_types.iter().any(|m| m == *t))
        {
            // A hint that cannot be read counts as a password.
            let password = mime_types.iter().any(|m| m == PASSWORD_HINT)
                && read_offer(&mut offer, PASSWORD_HINT).is_none_or(|v| v == b"secret");
            if let Some(Ok(text)) = read_offer(&mut offer, mime).map(String::from_utf8) {
                changed(Copied {
                    text,
                    password,
                    initial,
                });
            }
        }
        initial = false;
    }
}

impl Clipboard for WaylandClipboard {
    fn check(&self) -> Result<(), &'static str> {
        watcher().map(drop)
    }

    fn set(&self, text: String) {
        let _ = self.to_set.send((text.into_bytes(), copy::MimeType::Text));
    }

    fn set_picture(&self, png: Vec<u8>) {
        let mime = copy::MimeType::Specific("image/png".into());
        let _ = self.to_set.send((png, mime));
    }

    fn watch(&self, changed: Box<dyn Fn(Copied) + Send>) {
        std::thread::spawn(move || {
            let mut told = false;
            loop {
                match watcher() {
                    Ok(w) => follow(w, changed.as_ref()),
                    Err(e) if !told => {
                        told = true;
                        cosmic_ext_log::warning!(
                            "clipboard-unwatched",
                            "The clipboard cannot be watched: {e}"
                        );
                    }
                    Err(_) => {}
                }
                std::thread::sleep(Duration::from_secs(30));
            }
        });
    }
}

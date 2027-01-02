//! The phone's notifications: what it shows now, what to do with each app's, and replying to and
//! removing them. Their text is kept in memory only and is never logged. Stored per phone, in
//! `notifications/<id>.json`: two switches, and the apps seen with the choice made for each.

use crate::core::{Core, CoreError, Event};
use crate::packet::{self, Packet};
use crate::store;
use md5::{Digest, Md5};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use tokio::io::AsyncReadExt;
use tokio::sync::Semaphore;

/// Notifications kept per phone, and apps listed per phone.
const KEPT: usize = 100;
const APPS: usize = 200;
/// Cleared notifications kept per phone, and for how long.
const CLEARED: usize = 100;
const CLEARED_FOR: Duration = Duration::from_secs(24 * 60 * 60);
/// Characters of each text.
const NAME_CHARS: usize = 64;
const TITLE_CHARS: usize = 256;
const TEXT_CHARS: usize = 4000;
const MESSAGE_CHARS: usize = 1000;
/// The newest messages kept of a conversation.
const MESSAGES: usize = 20;
/// Bytes of the phone's names for a notification and for its reply.
const KEY_BYTES: usize = 512;
/// Characters of a reply.
const REPLY_CHARS: usize = 4000;
/// An icon's bytes and longest side, and the bytes of icons kept per phone.
const ICON_BYTES: u64 = 256 * 1024;
const ICON_SIDE: u32 = 512;
const ICONS_BYTES: usize = 4 * 1024 * 1024;
const ICON_WAIT: Duration = Duration::from_secs(5);
/// Icons read at once, and how long one waits for its turn. The phone holds a port open for every
/// icon, closes it when nothing has connected for 10 s, and has only 25 of them.
const ICON_FETCHES: usize = 4;
const ICON_QUEUE: Duration = Duration::from_secs(8);
/// Notifications taken from a phone, and popups raised for it, in `RATE_IN`.
const TAKEN: u32 = 300;
const ALERTS: u32 = 6;
const RATE_IN: Duration = Duration::from_secs(10);
/// How long a phone has to send what it shows before the rest of the list is dropped.
const SEND_ALL: Duration = Duration::from_secs(10);
/// How soon a phone that has never sent a notification is asked again: it does not tell when it is
/// allowed to send them.
const ASK_AGAIN: Duration = Duration::from_secs(60);
/// Our own popups, should they come back by way of the phone.
const OWN_APP: &str = "Heliograph";

/// What happens to the notifications of one app.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Choice {
    Popup,
    List,
    Never,
}

impl Choice {
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Popup => "popup",
            Choice::List => "list",
            Choice::Never => "never",
        }
    }

    pub fn parse(s: &str) -> Option<Choice> {
        [Choice::Popup, Choice::List, Choice::Never]
            .into_iter()
            .find(|c| c.as_str() == s)
    }
}

/// One notification the phone shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Notification {
    /// This daemon's number for it, the same as long as the phone shows it.
    pub number: u64,
    pub app: String,
    pub title: String,
    pub text: String,
    /// The group chat's name, or empty.
    pub group: String,
    /// The messages of a conversation as sender and text, oldest first.
    pub conversation: Vec<(String, String)>,
    /// When the phone posted it, in milliseconds since 1970 on this computer's clock.
    pub time_ms: i64,
    pub silent: bool,
    pub clearable: bool,
    pub can_reply: bool,
    /// A reply was sent from here and nothing new has come since.
    pub answered: bool,
    /// The name of its icon, empty when there is none here.
    pub icon: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NotificationSettings {
    pub show: bool,
    /// Popups carry the title and text, not only the app's name.
    pub text: bool,
    /// The apps seen, by name, each with what happens to its notifications.
    pub apps: Vec<(String, Choice)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    show: bool,
    text: bool,
    apps: BTreeMap<String, Option<Choice>>,
}

impl Default for Stored {
    fn default() -> Stored {
        Stored {
            show: true,
            text: true,
            apps: BTreeMap::new(),
        }
    }
}

struct Entry {
    shown: Notification,
    /// The phone's name for it.
    key: String,
    reply_id: Option<String>,
    /// What was sent as the reply that is marked, until the app has shown it back.
    replied: String,
    /// The sender of the newest message when it was sent, who is not the one showing it back.
    replied_to: Option<String>,
    /// Not sent again since the phone was last asked.
    stale: bool,
}

/// Counts what happens within `RATE_IN`.
#[derive(Default)]
struct Rate(Option<(Instant, u32)>);

impl Rate {
    fn allows(&mut self, most: u32) -> bool {
        let (since, count) = self.0.get_or_insert((Instant::now(), 0));
        if since.elapsed() >= RATE_IN {
            (*since, *count) = (Instant::now(), 0);
        }
        *count = count.saturating_add(1);
        *count <= most
    }
}

#[derive(Default)]
struct Phone {
    stored: Stored,
    /// The file lags behind `stored`.
    unsaved: bool,
    entries: Vec<Entry>,
    /// What was cleared here or on the phone and when, newest last. In memory only.
    cleared: Vec<(Instant, Notification)>,
    icons: HashMap<String, Arc<Vec<u8>>>,
    /// Apps whose last new notification was silent on the phone.
    quiet: HashSet<String>,
    /// The phone's clock when it was last asked: what is older was on it already.
    asked_ms: i64,
    asks: u64,
    taken: Rate,
    alerts: Rate,
}

impl Phone {
    fn choice(&self, app: &str) -> Choice {
        self.stored.apps.get(app).copied().flatten().unwrap_or({
            if self.quiet.contains(app) {
                Choice::List
            } else {
                Choice::Popup
            }
        })
    }

    /// Takes out what matches and returns their numbers.
    fn drop_where(&mut self, mut gone: impl FnMut(&Entry) -> bool) -> Vec<u64> {
        let mut numbers = vec![];
        self.entries.retain(|e| {
            let go = gone(e);
            if go {
                numbers.push(e.shown.number);
            }
            !go
        });
        numbers
    }

    /// Takes out what matches as [`drop_where`](Phone::drop_where) does, and keeps it among the
    /// cleared ones. What could not be cleared, such as a running download, only ends.
    fn clear_where(&mut self, mut gone: impl FnMut(&Entry) -> bool) -> Vec<u64> {
        let mut cleared = vec![];
        let numbers = self.drop_where(|e| {
            let go = gone(e);
            if go && e.shown.clearable {
                cleared.push(e.shown.clone());
            }
            go
        });
        for n in cleared {
            // An app that posts and removes the same words again and again is there once.
            self.cleared.retain(|(_, old)| {
                (&old.app, &old.title, &old.text) != (&n.app, &n.title, &n.text)
            });
            self.cleared.push((Instant::now(), n));
        }
        self.forget_old();
        let over = self.cleared.len().saturating_sub(CLEARED);
        self.cleared.drain(..over);
        numbers
    }

    fn forget_old(&mut self) {
        self.cleared.retain(|(at, _)| at.elapsed() < CLEARED_FOR);
    }

    /// Makes room for an icon by dropping those no notification uses. False when there is none.
    fn room_for_icon(&mut self, bytes: usize) -> bool {
        let used = |icons: &HashMap<String, Arc<Vec<u8>>>| -> usize {
            icons.values().map(|i| i.len()).sum()
        };
        if used(&self.icons) + bytes > ICONS_BYTES {
            let entries = &self.entries;
            let cleared = &self.cleared;
            self.icons.retain(|hash, _| {
                entries.iter().any(|e| e.shown.icon == *hash)
                    || cleared.iter().any(|(_, n)| n.icon == *hash)
            });
        }
        used(&self.icons) + bytes <= ICONS_BYTES
    }
}

#[derive(Default)]
struct Inside {
    phones: HashMap<String, Phone>,
    next: u64,
    /// The notification a popup was clicked for, until a window takes it.
    wanted: Option<(String, u64)>,
}

pub(crate) struct Notes {
    dir: PathBuf,
    inside: Mutex<Inside>,
    /// Held over every write and removal of a settings file, so that an older state never lands
    /// last. Taken before `inside`.
    writing: Mutex<()>,
    fetches: Arc<Semaphore>,
}

impl Notes {
    pub(crate) fn open(state_dir: &Path) -> io::Result<Notes> {
        let dir = state_dir.join("notifications");
        fs::create_dir_all(&dir)?;
        Ok(Notes {
            dir,
            inside: Mutex::default(),
            writing: Mutex::default(),
            fetches: Arc::new(Semaphore::new(ICON_FETCHES)),
        })
    }

    fn lock(&self) -> MutexGuard<'_, Inside> {
        self.inside.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn writing(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn file(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.json"))
    }

    fn save(&self, id: &str, stored: &Stored) -> Result<(), CoreError> {
        store::write_json(&self.file(id), stored).map_err(|e| {
            cosmic_ext_log::error!(
                "unsaved",
                "Notification settings could not be saved: {}",
                e.kind()
            );
            CoreError("the notification settings cannot be saved".into())
        })
    }

    /// Writes the settings of each phone whose file lags behind, and waits for a write under way.
    /// It blocks.
    pub(crate) fn flush(&self) {
        let _writing = self.writing();
        let unsaved: Vec<(String, Stored)> = self
            .lock()
            .phones
            .iter_mut()
            .filter_map(|(id, p)| {
                std::mem::take(&mut p.unsaved).then(|| (id.clone(), p.stored.clone()))
            })
            .collect();
        for (id, stored) in unsaved {
            // A failure is logged; the next write tries again.
            if self.save(&id, &stored).is_err()
                && let Some(phone) = self.lock().phones.get_mut(&id)
            {
                phone.unsaved = true;
            }
        }
    }

    fn phone<'a>(&self, inside: &'a mut Inside, id: &str) -> &'a mut Phone {
        inside
            .phones
            .entry(id.to_string())
            .or_insert_with(|| Phone {
                stored: fs::read(self.file(id))
                    .ok()
                    .and_then(|b| serde_json::from_slice(&b).ok())
                    .unwrap_or_default(),
                ..Phone::default()
            })
    }
}

/// Text of the phone's, without characters that hide or turn what is around them.
fn clean(text: &str, most: usize, lines: bool) -> String {
    let kept: String = text
        .chars()
        .map(|c| match c {
            '\n' if lines => '\n',
            '\n' | '\t' => ' ',
            c => c,
        })
        // The joiners stay: emoji and several scripts need them.
        .filter(|c| *c == '\n' || matches!(c, '\u{200c}' | '\u{200d}') || !packet::invisible(*c))
        .take(most)
        .collect();
    kept.trim().to_string()
}

fn field(p: &Packet, name: &str, most: usize, lines: bool) -> String {
    clean(p.str_field(name).unwrap_or(""), most, lines)
}

/// A name the phone gave, to be handed back to it as it is.
fn handle(p: &Packet, name: &str) -> Option<String> {
    let s = p.str_field(name)?;
    (!s.is_empty() && s.len() <= KEY_BYTES).then(|| s.to_string())
}

fn messages(p: &Packet) -> Vec<(String, String)> {
    let Some(all) = p.body.get("conversation").and_then(Value::as_array) else {
        return vec![];
    };
    let part = |m: &Value, name: &str, most, lines| {
        clean(
            m.get(name).and_then(Value::as_str).unwrap_or(""),
            most,
            lines,
        )
    };
    all[all.len().saturating_sub(MESSAGES)..]
        .iter()
        .map(|m| {
            (
                part(m, "sender", NAME_CHARS, false),
                part(m, "content", MESSAGE_CHARS, true),
            )
        })
        .collect()
}

fn newest_first(mut all: Vec<Notification>) -> Vec<Notification> {
    all.sort_by(|a, b| b.time_ms.cmp(&a.time_ms).then(b.number.cmp(&a.number)));
    all
}

/// The text behind the title in the ticker, which is there also for an app whose long text is empty.
fn text_of_ticker(p: &Packet) -> String {
    let title = p.str_field("title").unwrap_or("");
    let text = p
        .str_field("ticker")
        .filter(|_| !title.is_empty())
        .and_then(|t| t.strip_prefix(title)?.strip_prefix(": "));
    clean(text.unwrap_or(""), TEXT_CHARS, true)
}

/// Whether the newest thing a notification says is `reply` from someone else than `to`: the app
/// showing it back.
fn echoes(n: &Notification, reply: &str, to: Option<&str>) -> bool {
    let (sender, newest) = match n.conversation.last() {
        Some((sender, text)) => (Some(sender.as_str()), text.as_str()),
        None => (None, n.text.as_str()),
    };
    !reply.is_empty()
        && newest == clean(reply, MESSAGE_CHARS, true)
        && (sender.is_none() || sender != to)
}

/// The bytes are a PNG of a harmless size and the one the phone named.
fn good_icon(bytes: &[u8], hash: &str) -> bool {
    let side = |at: usize| {
        bytes
            .get(at..at + 4)
            .and_then(|b| b.try_into().ok())
            .map_or(0, u32::from_be_bytes)
    };
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        && bytes.get(12..16) == Some(b"IHDR")
        && (1..=ICON_SIDE).contains(&side(16))
        && (1..=ICON_SIDE).contains(&side(20))
        && hex::encode(Md5::digest(bytes)) == hash
}

impl Core {
    fn notes(&self) -> MutexGuard<'_, Inside> {
        self.inner.notes.lock()
    }

    /// The phone's clock minus this one's, while it is connected.
    fn skew_of(&self, id: &str) -> Option<i64> {
        let st = self.lock();
        Some(st.devices.get(id)?.link.as_ref()?.skew_ms)
    }

    /// Asks a connected phone for what it shows. Its answer takes the place of the list kept here.
    pub(crate) fn ask_notifications(&self, id: &str) {
        let Some(skew) = self.skew_of(id) else {
            return;
        };
        let (asks, silent) = {
            let mut inside = self.notes();
            let phone = self.inner.notes.phone(&mut inside, id);
            if !phone.stored.show {
                return;
            }
            phone.asked_ms = packet::now_ms().saturating_add(skew);
            phone.asks += 1;
            phone.taken = Rate::default();
            for e in &mut phone.entries {
                e.stale = true;
                // The phone names a reply anew each time it sends the notification.
                e.reply_id = None;
                e.shown.can_reply = false;
            }
            (phone.asks, phone.stored.apps.is_empty())
        };
        let request = Packet::new(packet::T_NOTIFICATION_REQUEST, json!({"request": true}));
        if self.send_paired(id, request).is_err() {
            return;
        }
        self.emit(Event::NotificationsChanged { id: id.to_string() });
        let (core, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            tokio::time::sleep(SEND_ALL).await;
            core.drop_stale(&id, asks);
            if silent {
                tokio::time::sleep(ASK_AGAIN).await;
                let newest = core.notes().phones.get(&id).map(|p| p.asks);
                if newest == Some(asks) {
                    core.ask_notifications(&id);
                }
            }
        });
    }

    fn drop_stale(&self, id: &str, asks: u64) {
        if self.skew_of(id).is_none() {
            return;
        }
        let gone = match self.notes().phones.get_mut(id) {
            Some(p) if p.asks == asks => p.clear_where(|e| e.stale),
            _ => return,
        };
        self.notifications_gone(id, gone);
    }

    /// Writes the settings off the network's threads: a slow disk must not hold up the link.
    fn save_notes(&self) {
        let core = self.clone();
        match tokio::runtime::Handle::try_current() {
            Ok(runtime) => drop(runtime.spawn_blocking(move || core.inner.notes.flush())),
            Err(_) => self.inner.notes.flush(),
        }
    }

    fn notifications_gone(&self, id: &str, numbers: Vec<u64>) {
        if numbers.is_empty() {
            return;
        }
        for number in numbers {
            self.emit(Event::NotificationGone {
                id: id.to_string(),
                number,
            });
        }
        self.emit(Event::NotificationsChanged { id: id.to_string() });
    }

    /// A paired phone posted, changed or removed a notification.
    pub(crate) fn on_notification(&self, id: &str, p: &Packet) {
        let Some(key) = handle(p, "id") else {
            return;
        };
        if p.bool_field("isCancel") == Some(true) {
            let gone = match self.notes().phones.get_mut(id) {
                Some(phone) => phone.clear_where(|e| e.key == key),
                None => return,
            };
            self.notifications_gone(id, gone);
            return;
        }
        let Some(skew) = self.skew_of(id) else {
            return;
        };
        let app = field(p, "appName", NAME_CHARS, false);
        let app = if app.is_empty() {
            "Android".to_string()
        } else {
            app
        };
        if app == OWN_APP {
            return;
        }
        // The app sends the time as a string.
        let posted = p
            .body
            .get("time")
            .and_then(|t| t.as_i64().or_else(|| t.as_str()?.parse().ok()))
            .filter(|t| *t > 0);
        let silent = p.bool_field("silent").unwrap_or(false);
        let reply_id = handle(p, "requestReplyId");
        let hash = p
            .str_field("payloadHash")
            .filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        let conversation = messages(p);
        let mut title = field(p, "title", TITLE_CHARS, false);
        let mut text = field(p, "text", TEXT_CHARS, true);
        if text.is_empty() {
            text = text_of_ticker(p);
        }
        if title.is_empty() && text.is_empty() {
            title = field(p, "ticker", TITLE_CHARS, false);
        }
        let mut new = Notification {
            number: 0,
            app: app.clone(),
            title,
            text,
            group: field(p, "groupName", TITLE_CHARS, false),
            conversation,
            time_ms: posted.map_or_else(packet::now_ms, |t| t.saturating_sub(skew)),
            silent,
            clearable: p.bool_field("isClearable").unwrap_or(false),
            can_reply: reply_id.is_some(),
            answered: false,
            icon: String::new(),
        };

        let mut evicted = vec![];
        let mut new_app = false;
        let (number, alert, fetch) = {
            let mut inside = self.notes();
            let next = inside.next + 1;
            let phone = self.inner.notes.phone(&mut inside, id);
            if !phone.stored.show || !phone.taken.allows(TAKEN) {
                return;
            }
            let old = posted.map_or(silent, |t| t <= phone.asked_ms);
            if !old {
                if silent {
                    phone.quiet.insert(app.clone());
                } else {
                    phone.quiet.remove(&app);
                }
            }
            if !phone.stored.apps.contains_key(&app) && phone.stored.apps.len() < APPS {
                phone.stored.apps.insert(app.clone(), None);
                phone.unsaved = true;
                new_app = true;
                self.emit(Event::NotificationSettingsChanged { id: id.to_string() });
            }
            if phone.choice(&app) == Choice::Never {
                drop(inside);
                if new_app {
                    self.save_notes();
                }
                // Read and thrown away, so that the phone's port is free again. No notification
                // has the number 0.
                self.fetch_icon(id, p, 0, hash, None);
                return;
            }
            // The icon that is here now, or none until it has been fetched.
            if phone.icons.contains_key(&hash) {
                new.icon = hash.clone();
            }
            // Also when the icon is here already: the phone holds its port until it is read.
            let fetch = !hash.is_empty() && p.payload_size.is_some();
            let popup = phone.choice(&app) == Choice::Popup;
            let at = phone.entries.iter().position(|e| e.key == key);
            let (number, alert) = match at {
                Some(at) => {
                    let e = &mut phone.entries[at];
                    let was = &e.shown;
                    let same = (
                        &was.app,
                        &was.title,
                        &was.text,
                        &was.group,
                        &was.conversation,
                    ) == (
                        &new.app,
                        &new.title,
                        &new.text,
                        &new.group,
                        &new.conversation,
                    );
                    new.number = was.number;
                    let echo = !same && echoes(&new, &e.replied, e.replied_to.as_deref());
                    new.answered = was.answered && (same || echo);
                    if new.icon.is_empty() && was.icon == hash {
                        new.icon = hash.clone();
                    }
                    // Shown back once: the same words after that are somebody's answer.
                    if echo || !new.answered {
                        e.replied.clear();
                    }
                    e.reply_id = reply_id;
                    e.stale = false;
                    e.shown = new;
                    let alert = (!same && !echo).then_some(popup && !old);
                    (e.shown.number, alert)
                }
                None => {
                    if phone.entries.len() >= KEPT {
                        let oldest = phone
                            .entries
                            .iter()
                            .enumerate()
                            .min_by_key(|(_, e)| e.shown.time_ms)
                            .map(|(i, _)| i);
                        if let Some(i) = oldest {
                            evicted.push(phone.entries.remove(i).shown.number);
                        }
                    }
                    new.number = next;
                    phone.entries.push(Entry {
                        shown: new,
                        key: key.clone(),
                        reply_id,
                        replied: String::new(),
                        replied_to: None,
                        stale: false,
                    });
                    inside.next = next;
                    (next, (popup && !old).then_some(true))
                }
            };
            (number, alert, fetch)
        };
        if new_app {
            self.save_notes();
        }
        self.notifications_gone(id, evicted);
        // A popup waits for an icon that is on its way, so that it is raised once.
        let alert = alert.map(|alert| alert && self.alert_allowed(id));
        if fetch && self.fetch_icon(id, p, number, hash, alert) {
            return;
        }
        self.emit(Event::NotificationsChanged { id: id.to_string() });
        if let Some(alert) = alert {
            self.emit(Event::NotificationPopup {
                id: id.to_string(),
                number,
                alert,
            });
        }
    }

    fn alert_allowed(&self, id: &str) -> bool {
        let mut inside = self.notes();
        self.inner
            .notes
            .phone(&mut inside, id)
            .alerts
            .allows(ALERTS)
    }

    /// Fetches the icon that came with a notification, then tells of the notification. False when
    /// there is nothing to fetch.
    fn fetch_icon(
        &self,
        id: &str,
        p: &Packet,
        number: u64,
        hash: String,
        alert: Option<bool>,
    ) -> bool {
        let port = p
            .payload_transfer_info
            .as_ref()
            .and_then(|i| i.get("port")?.as_u64())
            .and_then(|n| u16::try_from(n).ok());
        let size = p
            .payload_size
            .and_then(|n| u64::try_from(n).ok())
            .filter(|n| (1..=ICON_BYTES).contains(n));
        let (Some(port), Some(size), Some((remote, cert))) = (port, size, self.link_remote(id))
        else {
            return false;
        };
        let queue = self.inner.notes.fetches.clone();
        let (core, id) = (self.clone(), id.to_string());
        tokio::spawn(async move {
            let turn = tokio::time::timeout(ICON_QUEUE, queue.acquire_owned()).await;
            let read = async {
                // The port is gone with the phone, and with the connection it was named on.
                let here = core.link_remote(&id);
                if turn.is_err() || here.as_ref() != Some(&(remote, cert.clone())) {
                    return Err(io::ErrorKind::NotConnected.into());
                }
                let mut tls = core.payload_from(&id, remote, port, cert).await?;
                let mut bytes = vec![0; usize::try_from(size).unwrap_or(0)];
                tls.read_exact(&mut bytes).await?;
                io::Result::Ok(bytes)
            };
            let bytes = tokio::time::timeout(ICON_WAIT, read).await;
            drop(turn);
            let bytes = match bytes {
                Ok(Ok(b)) if good_icon(&b, &hash) => Some(b),
                _ => {
                    cosmic_ext_log::debug!("no-icon", "A notification's icon did not arrive");
                    None
                }
            };
            {
                let mut inside = core.notes();
                let Some(phone) = inside.phones.get_mut(&id) else {
                    return;
                };
                if !phone.entries.iter().any(|e| e.shown.number == number) {
                    return;
                }
                if let Some(bytes) = bytes
                    && phone.room_for_icon(bytes.len())
                {
                    phone.icons.insert(hash.clone(), Arc::new(bytes));
                    for e in &mut phone.entries {
                        if e.shown.number == number {
                            e.shown.icon = hash.clone();
                        }
                    }
                }
            }
            core.emit(Event::NotificationsChanged { id: id.clone() });
            if let Some(alert) = alert {
                core.emit(Event::NotificationPopup { id, number, alert });
            }
        });
        true
    }

    /// What a phone shows, newest first; kept while it is away.
    pub fn notifications(&self, id: &str) -> Vec<Notification> {
        let inside = self.notes();
        let Some(phone) = inside.phones.get(id) else {
            return vec![];
        };
        newest_first(phone.entries.iter().map(|e| e.shown.clone()).collect())
    }

    /// What was cleared in the last day, here or on the phone, newest first.
    pub fn cleared_notifications(&self, id: &str) -> Vec<Notification> {
        let mut inside = self.notes();
        let Some(phone) = inside.phones.get_mut(id) else {
            return vec![];
        };
        phone.forget_old();
        newest_first(phone.cleared.iter().map(|(_, n)| n.clone()).collect())
    }

    /// Empties the list of cleared notifications.
    pub fn forget_cleared(&self, id: &str) {
        if let Some(phone) = self.notes().phones.get_mut(id) {
            phone.cleared.clear();
        }
        self.emit(Event::NotificationsChanged { id: id.to_string() });
    }

    pub fn notification(&self, id: &str, number: u64) -> Option<Notification> {
        let inside = self.notes();
        let entries = &inside.phones.get(id)?.entries;
        let e = entries.iter().find(|e| e.shown.number == number)?;
        Some(e.shown.clone())
    }

    /// The PNG bytes of an icon named by a notification.
    pub fn notification_icon(&self, id: &str, icon: &str) -> Option<Arc<Vec<u8>>> {
        self.notes().phones.get(id)?.icons.get(icon).cloned()
    }

    /// Removes one notification, on the phone too.
    pub fn remove_notification(&self, id: &str, number: u64) -> Result<(), CoreError> {
        {
            let mut inside = self.notes();
            let gone = || CoreError("notification-gone".into());
            let phone = inside.phones.get_mut(id).ok_or_else(gone)?;
            let at = phone.entries.iter().position(|e| e.shown.number == number);
            let at = at.ok_or_else(gone)?;
            if !phone.entries[at].shown.clearable {
                return Err(CoreError("not-clearable".into()));
            }
            self.send_cancel(id, &phone.entries[at].key)?;
            phone.clear_where(|e| e.shown.number == number);
        }
        self.notifications_gone(id, vec![number]);
        Ok(())
    }

    fn send_cancel(&self, id: &str, key: &str) -> Result<(), CoreError> {
        let cancel = Packet::new(packet::T_NOTIFICATION_REQUEST, json!({"cancel": key}));
        self.send_paired(id, cancel)
    }

    /// Removes every notification that can be cleared, on the phone too. Returns how many.
    pub fn clear_notifications(&self, id: &str) -> Result<u32, CoreError> {
        let mut gone = vec![];
        let mut failed = None;
        if let Some(phone) = self.notes().phones.get_mut(id) {
            gone = phone.clear_where(|e| {
                e.shown.clearable
                    && failed.is_none()
                    && match self.send_cancel(id, &e.key) {
                        Ok(()) => true,
                        Err(error) => {
                            failed = Some(error);
                            false
                        }
                    }
            });
        }
        let cleared = u32::try_from(gone.len()).unwrap_or(u32::MAX);
        self.notifications_gone(id, gone);
        failed.map_or(Ok(cleared), Err)
    }

    /// Sends a reply to a notification, once. `title` and `group` are what the reply was written
    /// under: the phone may put another conversation in the same notification. On an error nothing
    /// was sent.
    pub fn reply_notification(
        &self,
        id: &str,
        number: u64,
        title: &str,
        group: &str,
        text: &str,
    ) -> Result<(), CoreError> {
        let error = |code: &str| CoreError(code.into());
        if text.trim().is_empty() {
            return Err(error("reply-empty"));
        }
        if text.chars().count() > REPLY_CHARS {
            return Err(error("reply-too-long"));
        }
        {
            // Held from the check to the mark, so that two calls do not both send.
            let mut inside = self.notes();
            let e = inside
                .phones
                .get_mut(id)
                .and_then(|p| p.entries.iter_mut().find(|e| e.shown.number == number))
                .ok_or_else(|| error("notification-gone"))?;
            if (e.shown.title.as_str(), e.shown.group.as_str()) != (title, group) {
                return Err(error("changed"));
            }
            if e.shown.answered {
                return Err(error("already-answered"));
            }
            if self.skew_of(id).is_none() {
                return Err(error("device is not connected"));
            }
            let reply_id = e.reply_id.as_ref().ok_or_else(|| error("no-reply"))?;
            let reply = Packet::new(
                packet::T_NOTIFICATION_REPLY,
                json!({"requestReplyId": reply_id, "message": text}),
            );
            self.send_paired(id, reply)?;
            e.shown.answered = true;
            e.replied = text.to_string();
            e.replied_to = e.shown.conversation.last().map(|m| m.0.clone());
        }
        self.emit(Event::NotificationsChanged { id: id.to_string() });
        Ok(())
    }

    pub fn notification_settings(&self, id: &str) -> Result<NotificationSettings, CoreError> {
        self.paired_only(id)?;
        let mut inside = self.notes();
        let phone = self.inner.notes.phone(&mut inside, id);
        Ok(NotificationSettings {
            show: phone.stored.show,
            text: phone.stored.text,
            apps: phone
                .stored
                .apps
                .keys()
                .map(|app| (app.clone(), phone.choice(app)))
                .collect(),
        })
    }

    pub fn set_notification_settings(
        &self,
        id: &str,
        show: bool,
        text: bool,
    ) -> Result<(), CoreError> {
        self.paired_only(id)?;
        let (turned_on, gone) = {
            let _writing = self.inner.notes.writing();
            let mut inside = self.notes();
            let phone = self.inner.notes.phone(&mut inside, id);
            let mut stored = phone.stored.clone();
            (stored.show, stored.text) = (show, text);
            self.inner.notes.save(id, &stored)?;
            let turned_on = show && !phone.stored.show;
            // Popups that show text go when text is turned off.
            let hidden = !text && phone.stored.text;
            phone.stored = stored;
            phone.unsaved = false;
            let mut gone = vec![];
            if !show {
                gone = phone.drop_where(|_| true);
                phone.cleared.clear();
                phone.icons.clear();
            } else if hidden {
                for e in &phone.entries {
                    self.emit(Event::NotificationGone {
                        id: id.to_string(),
                        number: e.shown.number,
                    });
                }
            }
            (turned_on, gone)
        };
        self.emit(Event::NotificationSettingsChanged { id: id.to_string() });
        self.notifications_gone(id, gone);
        if turned_on {
            self.ask_notifications(id);
        }
        Ok(())
    }

    /// Chooses what happens to the notifications of an app the phone has sent one of.
    pub fn set_notification_app(
        &self,
        id: &str,
        app: &str,
        choice: Choice,
    ) -> Result<(), CoreError> {
        self.paired_only(id)?;
        let (back, gone) = {
            let _writing = self.inner.notes.writing();
            let mut inside = self.notes();
            let phone = self.inner.notes.phone(&mut inside, id);
            let mut stored = phone.stored.clone();
            let Some(kept) = stored.apps.get_mut(app) else {
                return Err(CoreError("unknown app".into()));
            };
            let back = *kept == Some(Choice::Never) && choice != Choice::Never;
            *kept = Some(choice);
            self.inner.notes.save(id, &stored)?;
            phone.stored = stored;
            phone.unsaved = false;
            let gone = if choice == Choice::Never {
                phone.cleared.retain(|(_, n)| n.app != app);
                phone.drop_where(|e| e.shown.app == app)
            } else {
                vec![]
            };
            (back, gone)
        };
        self.emit(Event::NotificationSettingsChanged { id: id.to_string() });
        self.notifications_gone(id, gone);
        if back {
            self.ask_notifications(id);
        }
        Ok(())
    }

    /// A popup was clicked: an open window shows the notification, a starting one takes it.
    pub fn show_notification(&self, id: &str, number: u64) {
        self.notes().wanted = Some((id.to_string(), number));
        self.emit(Event::ShowNotification {
            id: id.to_string(),
            number,
        });
    }

    /// Has a window show what was cleared lately: number 0, which no notification has.
    pub fn show_cleared(&self, id: &str) {
        self.show_notification(id, 0);
    }

    /// The notification to show, once; an empty id when there is none.
    pub fn take_shown_notification(&self) -> (String, u64) {
        self.notes().wanted.take().unwrap_or_default()
    }

    pub(crate) fn forget_notifications(&self, id: &str) {
        let gone = {
            let _writing = self.inner.notes.writing();
            let mut inside = self.notes();
            let gone = inside.phones.remove(id);
            let _ = fs::remove_file(self.inner.notes.file(id));
            gone
        };
        if let Some(mut phone) = gone {
            self.notifications_gone(id, phone.drop_where(|_| true));
        }
    }
}

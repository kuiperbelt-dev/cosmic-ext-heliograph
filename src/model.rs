//! What the daemon tells the window, free of widgets so it can be tested.

use std::collections::{BTreeSet, HashMap};
use zbus::zvariant::OwnedValue;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pair {
    Unpaired,
    Requested,
    Incoming,
    Paired,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: String,
    pub pair: Pair,
    pub reachable: bool,
    pub battery: Option<u8>,
    pub charging: bool,
    pub code: Option<String>,
    /// The phone has a file server; false while it is away.
    pub serves_files: bool,
}

fn string(m: &HashMap<String, OwnedValue>, k: &str) -> Option<String> {
    String::try_from(m.get(k)?.try_clone().ok()?).ok()
}

fn boolean(m: &HashMap<String, OwnedValue>, k: &str) -> Option<bool> {
    bool::try_from(m.get(k)?.try_clone().ok()?).ok()
}

impl Device {
    /// One entry of the daemon's `ListDevices`; `None` when a field is missing or unknown.
    pub fn from_dict(m: &HashMap<String, OwnedValue>) -> Option<Device> {
        let pair = match string(m, "state")?.as_str() {
            "unpaired" => Pair::Unpaired,
            "requested" => Pair::Requested,
            "incoming" => Pair::Incoming,
            "paired" => Pair::Paired,
            _ => return None,
        };
        let battery = i32::try_from(m.get("battery")?.try_clone().ok()?)
            .ok()
            .and_then(|b| u8::try_from(b).ok())
            .filter(|b| *b <= 100);
        let code = string(m, "code").filter(|c| !c.is_empty());
        Some(Device {
            id: string(m, "id")?,
            name: string(m, "name")?,
            kind: string(m, "type")?,
            pair,
            reachable: boolean(m, "reachable")?,
            battery,
            charging: boolean(m, "charging")?,
            code,
            serves_files: boolean(m, "serves_files").unwrap_or(true),
        })
    }

    /// Whether its files and pictures have a place in the window: a phone that is away keeps
    /// it, one that is connected and has no file server does not.
    pub fn offers_files(&self) -> bool {
        !self.reachable || self.serves_files
    }

    pub fn icon(&self) -> &'static str {
        match self.kind.as_str() {
            "tablet" => "input-tablet-symbolic",
            "desktop" | "laptop" => "computer-symbolic",
            "tv" => "tv-symbolic",
            _ => "smartphone-symbolic",
        }
    }
}

/// How a device is doing, for the sidebar line and the page header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Connected(Option<u8>),
    Away,
    NotPaired,
    Requested,
    Incoming,
}

pub fn status(d: &Device) -> Status {
    match d.pair {
        Pair::Requested => Status::Requested,
        Pair::Incoming => Status::Incoming,
        Pair::Unpaired => Status::NotPaired,
        Pair::Paired if d.reachable => Status::Connected(d.battery),
        Pair::Paired => Status::Away,
    }
}

/// The pairing code as two groups of four, easier to compare: `222C2D68` becomes `222C 2D68`.
pub fn group_code(code: &str) -> String {
    let mut out = String::new();
    for (i, c) in code.chars().enumerate() {
        if i > 0 && i % 4 == 0 {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Phones that can be paired from the Add page: reachable and not paired.
pub fn nearby(devices: &[Device]) -> Vec<&Device> {
    devices
        .iter()
        .filter(|d| d.pair == Pair::Unpaired && d.reachable)
        .collect()
}

pub fn paired(devices: &[Device]) -> Vec<&Device> {
    devices.iter().filter(|d| d.pair == Pair::Paired).collect()
}

/// The device whose pair request is open, if any: `shown` for as long as its request is, so that
/// another one does not take its place under the pointer.
pub fn pending<'a>(devices: &'a [Device], shown: Option<&str>) -> Option<&'a Device> {
    let open = |d: &&Device| matches!(d.pair, Pair::Requested | Pair::Incoming);
    devices
        .iter()
        .filter(open)
        .find(|d| Some(d.id.as_str()) == shown)
        .or_else(|| devices.iter().find(open))
}

/// What a delete did: the paths deleted, and the kept ones with why.
pub type Deletion = (Vec<String>, Vec<(String, String)>);

/// A D-Bus dictionary as the daemon sends it.
pub type Dict = HashMap<String, OwnedValue>;

fn value<T: TryFrom<OwnedValue>>(m: &Dict, k: &str) -> Option<T> {
    T::try_from(m.get(k)?.try_clone().ok()?).ok()
}

/// One line of the daemon's `History`.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub time_ms: i64,
    pub device: String,
    /// From here to the phone.
    pub sent: bool,
    pub kind: String,
    /// The address, the text, or the file's path on this computer.
    pub value: String,
    /// A file that did not reach the phone.
    pub failed: bool,
    /// The folder of the phone it was meant for, if one was chosen.
    pub folder: String,
}

impl Entry {
    pub fn from_dict(m: &Dict) -> Option<Entry> {
        Some(Entry {
            time_ms: value(m, "time")?,
            device: value(m, "device")?,
            sent: value(m, "sent")?,
            kind: value(m, "kind")?,
            value: value(m, "value")?,
            failed: value(m, "failed").unwrap_or(false),
            folder: value(m, "folder").unwrap_or_default(),
        })
    }
}

/// One transfer under way.
#[derive(Debug, Clone, PartialEq)]
pub struct Transfer {
    pub number: u64,
    pub device: String,
    pub sending: bool,
    pub name: String,
    pub done: u64,
    pub total: u64,
    /// The file under way, from 1, and how many there are.
    pub files: (u32, u32),
    /// A file fetched only to look at, which has its own row.
    pub look: bool,
    /// Deleting on the phone; `done` and `total` count files and folders.
    pub delete: bool,
}

impl Transfer {
    pub fn from_dict(m: &Dict) -> Option<Transfer> {
        Some(Transfer {
            number: value(m, "transfer")?,
            device: value(m, "device")?,
            sending: value(m, "sending")?,
            name: value(m, "name")?,
            done: value(m, "done")?,
            total: value(m, "total")?,
            files: (
                value(m, "file").unwrap_or(0),
                value(m, "files").unwrap_or(0),
            ),
            look: value(m, "look").unwrap_or(false),
            delete: value(m, "delete").unwrap_or(false),
        })
    }
}

/// A file or folder of the phone, as listed.
#[derive(Debug, Clone, PartialEq)]
pub struct PhoneEntry {
    pub name: String,
    pub folder: bool,
    pub size: u64,
    pub time_ms: i64,
    /// The phone's own time, which a delete names.
    pub phone_time: u32,
}

impl PhoneEntry {
    pub fn from_dict(m: &Dict) -> Option<PhoneEntry> {
        Some(PhoneEntry {
            name: value(m, "name")?,
            folder: value(m, "folder")?,
            size: value(m, "size")?,
            time_ms: value(m, "time")?,
            phone_time: value(m, "phone_time")?,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct PictureSettings {
    pub on: bool,
    pub folder: String,
    /// The older pictures are being fetched.
    pub older: bool,
    /// Whether to copy pictures has not been answered for this phone.
    pub offer: bool,
}

impl PictureSettings {
    pub fn from_dict(m: &Dict) -> Option<PictureSettings> {
        Some(PictureSettings {
            on: value(m, "on")?,
            folder: value(m, "folder")?,
            older: value(m, "older")?,
            offer: value(m, "offer").unwrap_or(false),
        })
    }
}

/// The check of a phone's pictures that is under way, and how the last one ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PictureStatus {
    pub busy: bool,
    pub done: u32,
    pub total: u32,
    pub bytes_done: u64,
    pub bytes_total: u64,
    /// Older pictures on the phone that are not here.
    pub left_out: u32,
    pub error: String,
}

impl PictureStatus {
    pub fn from_dict(m: &Dict) -> Option<PictureStatus> {
        Some(PictureStatus {
            busy: value(m, "busy")?,
            done: value(m, "done")?,
            total: value(m, "total")?,
            bytes_done: value(m, "bytes_done")?,
            bytes_total: value(m, "bytes_total")?,
            left_out: value(m, "left_out").unwrap_or(0),
            error: value(m, "error")?,
        })
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClipboardSettings {
    pub send: bool,
    pub receive: bool,
    pub passwords: bool,
    /// A picture shared by itself goes onto the clipboard.
    pub pictures: bool,
    /// Why copied text cannot be used, empty when it can.
    pub error: String,
}

impl ClipboardSettings {
    pub fn from_dict(m: &Dict) -> Option<ClipboardSettings> {
        Some(ClipboardSettings {
            send: value(m, "send")?,
            receive: value(m, "receive")?,
            passwords: value(m, "passwords")?,
            pictures: value(m, "pictures")?,
            error: value(m, "error")?,
        })
    }
}

/// One of the phone's notifications, as `Notifications` lists it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Note {
    /// The daemon's number for it.
    pub number: u64,
    pub app: String,
    pub title: String,
    /// The name of a group conversation, empty for none.
    pub group: String,
    pub text: String,
    pub time_ms: i64,
    pub clearable: bool,
    pub can_reply: bool,
    pub answered: bool,
    /// The name of its icon, empty for none.
    pub icon: String,
}

impl Note {
    pub fn from_dict(m: &Dict) -> Option<Note> {
        Some(Note {
            number: value(m, "n")?,
            app: value(m, "app")?,
            title: value(m, "title")?,
            group: value(m, "group")?,
            text: value(m, "text")?,
            time_ms: value(m, "time")?,
            clearable: value(m, "clearable")?,
            can_reply: value(m, "can_reply")?,
            answered: value(m, "answered")?,
            icon: value(m, "icon").unwrap_or_default(),
        })
    }
}

/// What a phone's notifications do, as `NotificationSettings` gives it.
#[derive(Debug, Clone, PartialEq)]
pub struct NoteSettings {
    pub show: bool,
    pub text: bool,
    /// The apps seen, by name, each with `popup`, `list` or `never`.
    pub apps: Vec<(String, String)>,
}

impl NoteSettings {
    pub fn from_dict(m: &Dict) -> Option<NoteSettings> {
        Some(NoteSettings {
            show: value(m, "show")?,
            text: value(m, "text")?,
            apps: value(m, "apps")?,
        })
    }
}

/// The files on their way to one phone, which have one row and one message at the end.
#[derive(Debug, Default)]
pub struct Batch {
    pub total: u32,
    pub sent: u32,
    pub failed: u32,
    /// The names of the files that have not ended.
    names: Vec<String>,
    /// The transfers' numbers.
    pub numbers: BTreeSet<u64>,
    /// The folders of the phone that were named; `None` is where a file's kind belongs.
    pub folders: Vec<Option<String>>,
    pub canceled: bool,
    /// Entries of sent folders that did not go: links and special files.
    pub left_out: u32,
    /// Why the last file failed, as a sentence.
    pub why: String,
    /// Made from the daemon's list of transfers, not from a drop or a choice here.
    pub adopted: bool,
    pub first: String,
}

impl Batch {
    /// A batch for files that are on their way already.
    pub fn adopted() -> Batch {
        Batch {
            adopted: true,
            ..Batch::default()
        }
    }

    pub fn add(&mut self, name: String) {
        if self.total == 0 {
            self.first = name.clone();
        }
        self.total += 1;
        self.names.push(name);
    }

    /// Counts the file of this name as sent; false when it is not one of these.
    pub fn sent(&mut self, name: &str) -> bool {
        let Some(at) = self.names.iter().position(|n| n == name) else {
            return false;
        };
        self.names.remove(at);
        self.sent += 1;
        true
    }

    /// Takes a name off that will not end by a signal.
    pub fn forget(&mut self, name: &str) {
        if let Some(at) = self.names.iter().position(|n| n == name) {
            self.names.remove(at);
        }
    }

    pub fn failed(&mut self, why: String) {
        self.failed += 1;
        self.why = why;
    }

    pub fn done(&self) -> bool {
        self.sent + self.failed >= self.total
    }

    /// The number of the file under way, from 1.
    pub fn at(&self) -> u32 {
        (self.sent + self.failed + 1).min(self.total)
    }

    /// How much of it all is over, from 0 to 1; `None` while nothing is known.
    pub fn progress(&self, transfers: &[Transfer]) -> Option<f32> {
        let under_way: f64 = transfers
            .iter()
            .filter(|t| t.total > 0 && self.numbers.contains(&t.number))
            .map(|t| t.done as f64 / t.total as f64)
            .sum();
        let done = f64::from(self.sent + self.failed) + under_way;
        (done > 0.0).then(|| (done / f64::from(self.total.max(1))).min(1.0) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    fn ov<T: Into<Value<'static>>>(v: T) -> OwnedValue {
        let v: Value<'static> = v.into();
        v.try_to_owned().unwrap()
    }

    fn dict(state: &str, battery: i32, code: &str) -> HashMap<String, OwnedValue> {
        HashMap::from([
            ("id".to_string(), ov("abcd1234")),
            ("name".to_string(), ov("Pixel")),
            ("type".to_string(), ov("phone")),
            ("state".to_string(), ov(state.to_string())),
            ("reachable".to_string(), ov(true)),
            ("battery".to_string(), ov(battery)),
            ("charging".to_string(), ov(true)),
            ("code".to_string(), ov(code.to_string())),
        ])
    }

    #[test]
    fn a_daemon_entry_becomes_a_device() {
        let d = Device::from_dict(&dict("paired", 78, "")).unwrap();
        assert_eq!(
            (d.name.as_str(), d.pair, d.battery, d.code.clone()),
            ("Pixel", Pair::Paired, Some(78), None)
        );
        assert_eq!(status(&d), Status::Connected(Some(78)));
        let d = Device::from_dict(&dict("incoming", -1, "222C2D68")).unwrap();
        assert_eq!((d.battery, d.code.as_deref()), (None, Some("222C2D68")));
        assert_eq!(status(&d), Status::Incoming);
    }

    #[test]
    fn nonsense_from_the_daemon_is_dropped_not_shown() {
        assert!(Device::from_dict(&dict("weird", 5, "")).is_none());
        assert_eq!(
            Device::from_dict(&dict("paired", 250, "")).unwrap().battery,
            None
        );
        let mut m = dict("paired", 5, "");
        m.remove("name");
        assert!(Device::from_dict(&m).is_none());
    }

    #[test]
    fn codes_are_grouped_in_fours() {
        assert_eq!(group_code("222C2D68"), "222C 2D68");
        assert_eq!(group_code("AB"), "AB");
        assert_eq!(group_code(""), "");
    }

    #[test]
    fn lists_pick_the_right_devices() {
        let mk = |state: &str, reach: bool| {
            let mut m = dict(state, 5, "");
            m.insert("reachable".into(), ov(reach));
            Device::from_dict(&m).unwrap()
        };
        let v = vec![
            mk("unpaired", true),
            mk("unpaired", false),
            mk("paired", false),
            mk("requested", true),
        ];
        assert_eq!(nearby(&v).len(), 1);
        assert_eq!(paired(&v).len(), 1);
        assert_eq!(status(&v[2]), Status::Away);
        assert_eq!(pending(&v, None).unwrap().pair, Pair::Requested);
    }
}

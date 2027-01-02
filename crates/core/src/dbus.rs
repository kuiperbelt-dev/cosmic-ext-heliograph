//! The D-Bus API of the daemon, for the window, the applet and Sextant. See docs/DESIGN.md.

use crate::browse::PhoneDelete;
use crate::clipboard::ClipboardSwitches;
use crate::core::{Core, CoreError, Event};
use crate::notifications::Choice;
use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{OwnedValue, Value};
use zbus::{fdo, interface};

pub const BUS_NAME: &str = "dev.kuiperbelt.Heliograph.Daemon";
pub const OBJECT_PATH: &str = "/dev/kuiperbelt/Heliograph/Daemon";
pub const INTERFACE: &str = "dev.kuiperbelt.Heliograph.Daemon1";

pub struct Api {
    core: Core,
}

fn ov<T: Into<Value<'static>>>(v: T) -> OwnedValue {
    let v: Value<'static> = v.into();
    v.try_to_owned().expect("a plain value converts")
}

fn failed<E: std::fmt::Display>(e: E) -> fdo::Error {
    fdo::Error::Failed(e.to_string())
}

/// A user-typed address: `192.168.1.20` or `192.168.1.20:1716`. The default port is 1716.
pub fn parse_host_port(s: &str) -> Option<SocketAddr> {
    let s = s.trim();
    if let Ok(a) = s.parse::<SocketAddr>() {
        return Some(a);
    }
    s.parse::<IpAddr>().ok().map(|ip| SocketAddr::new(ip, 1716))
}

impl Api {
    /// Runs a call that touches the picture folder off the async workers: a network drive can
    /// take its time.
    async fn on_disk<T: Send + 'static>(
        &self,
        f: impl FnOnce(&Core) -> Result<T, CoreError> + Send + 'static,
    ) -> fdo::Result<T> {
        let core = self.core.clone();
        tokio::task::spawn_blocking(move || f(&core))
            .await
            .map_err(failed)?
            .map_err(failed)
    }
}

fn notification(n: crate::notifications::Notification) -> HashMap<String, OwnedValue> {
    HashMap::from([
        ("n".to_string(), ov(n.number)),
        ("app".to_string(), ov(n.app)),
        ("title".to_string(), ov(n.title)),
        ("text".to_string(), ov(n.text)),
        ("group".to_string(), ov(n.group)),
        ("conversation".to_string(), ov(n.conversation)),
        ("time".to_string(), ov(n.time_ms)),
        ("silent".to_string(), ov(n.silent)),
        ("clearable".to_string(), ov(n.clearable)),
        ("can_reply".to_string(), ov(n.can_reply)),
        ("answered".to_string(), ov(n.answered)),
        ("icon".to_string(), ov(n.icon)),
    ])
}

#[interface(name = "dev.kuiperbelt.Heliograph.Daemon1")]
impl Api {
    /// Every known device: paired ones (also when away) and nearby ones. Keys: `id`, `name`,
    /// `type` (phone, tablet, desktop...), `state` (unpaired, requested, incoming, paired),
    /// `reachable` (b), `battery` (i, -1 unknown), `charging` (b), `code` (s, empty unless a pair
    /// request is open), `serves_files` (b, false while the device is away).
    async fn list_devices(&self) -> Vec<HashMap<String, OwnedValue>> {
        self.core
            .devices()
            .into_iter()
            .map(|d| {
                HashMap::from([
                    ("id".to_string(), ov(d.id)),
                    ("name".to_string(), ov(d.name)),
                    ("type".to_string(), ov(d.device_type)),
                    ("state".to_string(), ov(d.state.as_str())),
                    ("reachable".to_string(), ov(d.reachable)),
                    ("battery".to_string(), ov(d.battery.unwrap_or(-1))),
                    ("charging".to_string(), ov(d.charging)),
                    ("code".to_string(), ov(d.code.unwrap_or_default())),
                    ("serves_files".to_string(), ov(d.serves_files)),
                ])
            })
            .collect()
    }

    /// The `kdeconnect://pair?...` link for the QR code.
    async fn pairing_link(&self) -> String {
        self.core.pairing_link(&self.core.advertised_host())
    }

    async fn pair(&self, id: &str) -> fdo::Result<()> {
        self.core.pair(id).map_err(failed)
    }

    async fn accept_pair(&self, id: &str, code: &str) -> fdo::Result<()> {
        self.core.accept_pair(id, code).map_err(failed)
    }

    async fn reject_pair(&self, id: &str) -> fdo::Result<()> {
        self.core.reject_pair(id).map_err(failed)
    }

    async fn unpair(&self, id: &str) -> fdo::Result<()> {
        self.core.unpair(id).map_err(failed)
    }

    async fn ping(&self, id: &str, message: &str) -> fdo::Result<()> {
        self.core.ping(id, message).map_err(failed)
    }

    async fn request_battery(&self, id: &str) -> fdo::Result<()> {
        self.core.request_battery(id).map_err(failed)
    }

    async fn send_clipboard(&self, id: &str, text: &str) -> fdo::Result<()> {
        self.core.send_clipboard(id, text).map_err(failed)
    }

    /// A web address goes as a link, anything else as text. Returns `link` or `text`.
    async fn send_text(&self, id: &str, text: &str) -> fdo::Result<String> {
        let kind = self.core.send_text(id, text).map_err(failed)?;
        Ok(kind.to_string())
    }

    /// Returns the transfer's number. `path` is a file or a folder; `folder` is a folder on the
    /// phone, or empty for the camera folder or Download by the kind of file (Download for a
    /// folder).
    async fn send_file(&self, id: &str, path: &str, folder: &str) -> fdo::Result<u64> {
        let folder = Some(folder).filter(|f| !f.is_empty());
        self.core
            .send_file_to(id, std::path::Path::new(path), folder)
            .await
            .map_err(failed)
    }

    async fn cancel_send(&self, transfer: u64) {
        self.core.cancel_send(transfer);
    }

    /// A folder of the phone's storage, Download for an empty path: its path, the storage roots,
    /// and what is in it: `name` (s), `folder` (b), `size` (t), `time` (x, ms since 1970),
    /// `phone_time` (u, the phone's seconds).
    async fn list_phone_folder(
        &self,
        id: &str,
        path: &str,
        hidden: bool,
    ) -> fdo::Result<(String, Vec<String>, Vec<HashMap<String, OwnedValue>>)> {
        let f = self
            .core
            .list_phone_folder(id, path, hidden)
            .await
            .map_err(failed)?;
        let items = f.items.into_iter().map(|i| {
            HashMap::from([
                ("name".to_string(), ov(i.name)),
                ("folder".to_string(), ov(i.folder)),
                ("size".to_string(), ov(i.size)),
                ("time".to_string(), ov(i.time_ms)),
                ("phone_time".to_string(), ov(i.phone_time)),
            ])
        });
        Ok((f.path, f.roots, items.collect()))
    }

    /// The folder of this computer that shows the phone's storage, read only: the phone's path
    /// `/storage/x` is this folder followed by that. `hidden` shows names that start with a dot.
    /// The error `no-fuse` says that this computer cannot mount it.
    async fn phone_folder(&self, id: &str, hidden: bool) -> fdo::Result<String> {
        let folder = self.core.phone_folder(id, hidden).await.map_err(failed)?;
        Ok(folder.to_string_lossy().into_owned())
    }

    /// A small picture of a picture on the phone: its bytes, and the EXIF orientation to show it
    /// with, 0 where the bytes say it themselves. No bytes when there is none.
    async fn phone_preview(&self, id: &str, path: &str) -> fdo::Result<(Vec<u8>, u32)> {
        self.core.phone_preview(id, path).await.map_err(failed)
    }

    /// Copies files and folders of the phone into `folder`, the download folder when empty.
    /// Returns the transfer's number.
    async fn copy_from_phone(
        &self,
        id: &str,
        paths: Vec<String>,
        folder: &str,
        hidden: bool,
    ) -> fdo::Result<u64> {
        let id = id.to_string();
        let folder = Some(PathBuf::from(folder)).filter(|f| !f.as_os_str().is_empty());
        self.on_disk(move |c| c.copy_from_phone(&id, paths, folder.as_deref(), hidden))
            .await
    }

    /// Deletes files and folders on the phone, for good. Each entry is its path, size (0 for a
    /// folder) and `phone_time` as listed. `contents` allows folders that are not empty. Returns
    /// the deleted paths, and the kept ones with why.
    async fn delete_from_phone(
        &self,
        id: &str,
        entries: Vec<(String, u64, u32)>,
        contents: bool,
    ) -> fdo::Result<(Vec<String>, Vec<(String, String)>)> {
        let entries = entries
            .into_iter()
            .map(|(path, size, phone_time)| PhoneDelete {
                path,
                size,
                phone_time,
            })
            .collect();
        let done = self.core.delete_from_phone(id, entries, contents).await;
        let done = done.map_err(failed)?;
        Ok((done.deleted, done.kept))
    }

    /// Renames a file or folder of the phone within its folder. Never replaces anything.
    async fn rename_on_phone(&self, id: &str, path: &str, name: &str) -> fdo::Result<()> {
        let done = self.core.rename_on_phone(id, path, name).await;
        done.map_err(failed)
    }

    /// Makes a folder named `name` in `folder` of the phone.
    async fn new_phone_folder(&self, id: &str, folder: &str, name: &str) -> fdo::Result<()> {
        let done = self.core.new_phone_folder(id, folder, name).await;
        done.map_err(failed)
    }

    /// The path on this computer of a read-only copy of a file of the phone, to look at.
    /// The call lasts until the copy is here; it is one of `Transfers` meanwhile.
    async fn fetch_to_look(&self, id: &str, path: &str) -> fdo::Result<String> {
        let file = self.core.fetch_to_look(id, path).await.map_err(failed)?;
        Ok(file.to_string_lossy().into_owned())
    }

    async fn cancel_look(&self, id: &str) {
        self.core.cancel_look(id);
    }

    async fn cancel_copy(&self, transfer: u64) {
        self.core.cancel_send(transfer);
    }

    async fn ring_phone(&self, id: &str) -> fdo::Result<()> {
        self.core.ring(id).map_err(failed)
    }

    /// A paired phone's copied text: `send`, `receive`, `passwords`, `pictures` (b), `error` (s, a code,
    /// empty when the clipboard can be used).
    async fn clipboard_settings(&self, id: &str) -> fdo::Result<HashMap<String, OwnedValue>> {
        let id = id.to_string();
        let (s, error) = self.on_disk(move |c| c.clipboard_settings(&id)).await?;
        Ok(HashMap::from([
            ("send".to_string(), ov(s.send)),
            ("receive".to_string(), ov(s.receive)),
            ("passwords".to_string(), ov(s.passwords)),
            ("pictures".to_string(), ov(s.pictures)),
            ("error".to_string(), ov(error)),
        ]))
    }

    async fn set_clipboard_settings(
        &self,
        id: &str,
        send: bool,
        receive: bool,
        passwords: bool,
        pictures: bool,
    ) -> fdo::Result<()> {
        let id = id.to_string();
        let switches = ClipboardSwitches {
            send,
            receive,
            passwords,
            pictures,
        };
        self.on_disk(move |c| c.set_clipboard_settings(&id, switches))
            .await
    }

    /// What a phone shows, newest first, also while it is away: `n` (t), `app`, `title`, `text`,
    /// `group` (s), `conversation` (a(ss), sender and text), `time` (x, ms since 1970), `silent`,
    /// `clearable`, `can_reply`, `answered` (b), `icon` (s, a name for `NotificationIcon`).
    async fn notifications(&self, id: &str) -> Vec<HashMap<String, OwnedValue>> {
        let all = self.core.notifications(id);
        all.into_iter().map(notification).collect()
    }

    /// What was cleared in the last day, here or on the phone, newest first, with the same keys.
    /// Kept in memory only.
    async fn cleared_notifications(&self, id: &str) -> Vec<HashMap<String, OwnedValue>> {
        let all = self.core.cleared_notifications(id);
        all.into_iter().map(notification).collect()
    }

    async fn forget_cleared(&self, id: &str) {
        self.core.forget_cleared(id);
    }

    /// A PNG, empty when there is none by that name.
    async fn notification_icon(&self, id: &str, icon: &str) -> Vec<u8> {
        let icon = self.core.notification_icon(id, icon);
        icon.map(|i| i.to_vec()).unwrap_or_default()
    }

    async fn remove_notification(&self, id: &str, n: u64) -> fdo::Result<()> {
        self.core.remove_notification(id, n).map_err(failed)
    }

    async fn clear_notifications(&self, id: &str) -> fdo::Result<u32> {
        self.core.clear_notifications(id).map_err(failed)
    }

    async fn reply_notification(
        &self,
        id: &str,
        n: u64,
        title: &str,
        group: &str,
        text: &str,
    ) -> fdo::Result<()> {
        self.core
            .reply_notification(id, n, title, group, text)
            .map_err(failed)
    }

    /// A paired phone's: `show`, `text` (b), `apps` (a(ss), name and `popup`, `list` or `never`).
    async fn notification_settings(&self, id: &str) -> fdo::Result<HashMap<String, OwnedValue>> {
        let id = id.to_string();
        let s = self.on_disk(move |c| c.notification_settings(&id)).await?;
        let apps: Vec<(String, String)> = s
            .apps
            .into_iter()
            .map(|(app, choice)| (app, choice.as_str().to_string()))
            .collect();
        Ok(HashMap::from([
            ("show".to_string(), ov(s.show)),
            ("text".to_string(), ov(s.text)),
            ("apps".to_string(), ov(apps)),
        ]))
    }

    async fn set_notification_settings(&self, id: &str, show: bool, text: bool) -> fdo::Result<()> {
        self.core
            .set_notification_settings(id, show, text)
            .map_err(failed)
    }

    async fn set_notification_app(&self, id: &str, app: &str, choice: &str) -> fdo::Result<()> {
        let choice =
            Choice::parse(choice).ok_or_else(|| fdo::Error::InvalidArgs("not a choice".into()))?;
        self.core
            .set_notification_app(id, app, choice)
            .map_err(failed)
    }

    /// Has a window, open or about to start, show the list of cleared notifications.
    async fn show_cleared(&self, id: &str) {
        self.core.show_cleared(id);
    }

    /// The notification whose popup was clicked, once: the phone's id, empty for none, and its
    /// number, or 0 for the list of cleared ones.
    async fn take_shown_notification(&self) -> (String, u64) {
        self.core.take_shown_notification()
    }

    /// Where received files go from now on; an empty path goes back to the default folder.
    async fn set_download_dir(&self, path: &str) -> fdo::Result<()> {
        let path = PathBuf::from(path);
        self.on_disk(move |c| {
            c.set_download_dir(Some(path.as_path()).filter(|p| !p.as_os_str().is_empty()))
        })
        .await
    }

    /// Transfers under way, oldest first: `transfer` (t), `device` (s), `sending` (b), `name` (s),
    /// `done`, `total` (t, 0 until known), `look` (b: fetched only to look at), `delete` (b:
    /// deleting on the phone, counted in files and folders; `CancelCopy` stops it).
    async fn transfers(&self) -> Vec<HashMap<String, OwnedValue>> {
        self.core
            .transfers()
            .into_iter()
            .map(|t| {
                HashMap::from([
                    ("transfer".to_string(), ov(t.number)),
                    ("device".to_string(), ov(t.device)),
                    ("sending".to_string(), ov(t.sending)),
                    ("name".to_string(), ov(t.name)),
                    ("done".to_string(), ov(t.done)),
                    ("total".to_string(), ov(t.total)),
                    ("look".to_string(), ov(t.look)),
                    ("delete".to_string(), ov(t.delete)),
                    ("file".to_string(), ov(t.files.0)),
                    ("files".to_string(), ov(t.files.1)),
                ])
            })
            .collect()
    }

    /// What was sent and received on purpose, newest first: `time` (x, ms since 1970), `device`
    /// (s), `sent` (b), `kind` (s: link, text, file), `value` (s).
    async fn history(&self) -> Vec<HashMap<String, OwnedValue>> {
        self.core
            .history()
            .into_iter()
            .map(|e| {
                HashMap::from([
                    ("time".to_string(), ov(e.time_ms)),
                    ("device".to_string(), ov(e.device)),
                    ("sent".to_string(), ov(e.sent)),
                    ("kind".to_string(), ov(e.kind)),
                    ("value".to_string(), ov(e.value)),
                    ("failed".to_string(), ov(e.failed)),
                    ("folder".to_string(), ov(e.folder)),
                ])
            })
            .collect()
    }

    async fn clear_history(&self) {
        self.core.clear_history();
    }

    /// Announces this computer to an address, "add a device by address".
    async fn connect_address(&self, address: &str) -> fdo::Result<()> {
        let a = parse_host_port(address)
            .ok_or_else(|| fdo::Error::InvalidArgs("not an address".into()))?;
        if !crate::net::local_network(a.ip()) {
            return Err(fdo::Error::InvalidArgs("not on the local network".into()));
        }
        self.core.announce_to(a).await.map_err(failed)
    }

    /// Announces this computer on the network now.
    async fn announce(&self) {
        self.core.announce().await;
    }

    /// A paired phone's picture copying: `on` (b), `folder` (s), `older` (b), `offer` (b, the
    /// question whether to copy is still open; `SetPictureSync` answers it).
    async fn picture_settings(&self, id: &str) -> fdo::Result<HashMap<String, OwnedValue>> {
        let id = id.to_string();
        let s = self.on_disk(move |c| c.picture_settings(&id)).await?;
        Ok(HashMap::from([
            ("on".to_string(), ov(s.on)),
            (
                "folder".to_string(),
                ov(s.folder.to_string_lossy().into_owned()),
            ),
            ("older".to_string(), ov(s.older)),
            ("offer".to_string(), ov(s.offer)),
        ]))
    }

    async fn set_picture_sync(&self, id: &str, on: bool) -> fdo::Result<()> {
        let id = id.to_string();
        self.on_disk(move |c| c.set_picture_sync(&id, on)).await
    }

    /// An empty path goes back to the default folder.
    async fn set_picture_folder(&self, id: &str, path: &str) -> fdo::Result<()> {
        let (id, path) = (id.to_string(), PathBuf::from(path));
        self.on_disk(move |c| {
            c.set_picture_folder(
                &id,
                Some(path.as_path()).filter(|p| !p.as_os_str().is_empty()),
            )
        })
        .await
    }

    async fn fetch_older_pictures(&self, id: &str) -> fdo::Result<()> {
        let id = id.to_string();
        self.on_disk(move |c| c.fetch_older_pictures(&id)).await
    }

    /// Looks for new pictures now, not only at the next regular check.
    async fn check_pictures(&self, id: &str) -> fdo::Result<()> {
        self.core.check_pictures_now(id).map_err(failed)
    }

    async fn cancel_older_pictures(&self, id: &str) -> fdo::Result<()> {
        let id = id.to_string();
        self.on_disk(move |c| c.cancel_older_pictures(&id)).await
    }

    /// The check under way and the last result: `busy` (b), `done`, `total` (u), `bytes_done`,
    /// `bytes_total` (t), `last_time` (x, ms since 1970, 0 for never), `last_copied`,
    /// `last_failed`, `left_out` (u, older pictures on the phone that are not here), `error` (s, a
    /// code, empty when all went well).
    async fn picture_status(&self, id: &str) -> fdo::Result<HashMap<String, OwnedValue>> {
        let s = self.core.picture_status(id).map_err(failed)?;
        Ok(HashMap::from([
            ("busy".to_string(), ov(s.busy)),
            ("done".to_string(), ov(s.done)),
            ("total".to_string(), ov(s.total)),
            ("bytes_done".to_string(), ov(s.bytes_done)),
            ("bytes_total".to_string(), ov(s.bytes_total)),
            ("last_time".to_string(), ov(s.last_ms)),
            ("last_copied".to_string(), ov(s.last_copied)),
            ("last_failed".to_string(), ov(s.last_failed)),
            ("left_out".to_string(), ov(s.left_out)),
            ("error".to_string(), ov(s.error)),
        ]))
    }

    #[zbus(property)]
    async fn device_id(&self) -> String {
        self.core.device_id().to_string()
    }

    #[zbus(property)]
    async fn device_name(&self) -> String {
        self.core.name().to_string()
    }

    #[zbus(property)]
    async fn fingerprint(&self) -> String {
        self.core.fingerprint()
    }

    #[zbus(property)]
    async fn download_dir(&self) -> String {
        let folder = self.on_disk(|c| Ok(c.download_dir())).await;
        folder.map_or_else(|_| String::new(), |f| f.to_string_lossy().into_owned())
    }

    #[zbus(signal)]
    async fn devices_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn pair_requested(emitter: &SignalEmitter<'_>, id: &str, code: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn pinged(emitter: &SignalEmitter<'_>, id: &str, message: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn clipboard_received(
        emitter: &SignalEmitter<'_>,
        id: &str,
        text: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn text_shared(emitter: &SignalEmitter<'_>, id: &str, text: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn url_shared(emitter: &SignalEmitter<'_>, id: &str, url: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn file_received(emitter: &SignalEmitter<'_>, id: &str, path: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn file_sent(emitter: &SignalEmitter<'_>, id: &str, name: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn left_out(emitter: &SignalEmitter<'_>, id: &str, count: u32) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn file_failed(emitter: &SignalEmitter<'_>, id: &str, reason: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn file_progress(
        emitter: &SignalEmitter<'_>,
        id: &str,
        transfer: u64,
        done: u64,
        total: u64,
        file: u32,
        files: u32,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn phone_copy_finished(
        emitter: &SignalEmitter<'_>,
        id: &str,
        transfer: u64,
        copied: u32,
        failed: u32,
        error: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn clipboard_settings_changed(emitter: &SignalEmitter<'_>, id: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn notifications_changed(emitter: &SignalEmitter<'_>, id: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn notification_settings_changed(
        emitter: &SignalEmitter<'_>,
        id: &str,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn show_notification(emitter: &SignalEmitter<'_>, id: &str, n: u64) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn history_changed(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn picture_settings_changed(emitter: &SignalEmitter<'_>, id: &str) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn picture_progress(
        emitter: &SignalEmitter<'_>,
        id: &str,
        done: u32,
        total: u32,
        bytes_done: u64,
        bytes_total: u64,
    ) -> zbus::Result<()>;
    #[zbus(signal)]
    async fn pictures_checked(
        emitter: &SignalEmitter<'_>,
        id: &str,
        copied: u32,
        failed: u32,
        error: &str,
    ) -> zbus::Result<()>;
}

/// Puts the API on the bus at `address` (the session bus when `None`) and forwards core events as
/// signals. The returned connection must be kept alive.
pub async fn serve(core: Core, address: Option<&str>) -> zbus::Result<zbus::Connection> {
    let builder = match address {
        Some(a) => zbus::connection::Builder::address(a)?,
        None => zbus::connection::Builder::session()?,
    };
    let conn = builder
        .serve_at(OBJECT_PATH, Api { core: core.clone() })?
        .build()
        .await?;
    // Another daemon on the bus keeps the name: this one stops instead of queuing behind it.
    conn.request_name_with_flags(BUS_NAME, zbus::fdo::RequestNameFlags::DoNotQueue.into())
        .await?;
    let mut rx = core.subscribe();
    let c = conn.clone();
    tokio::spawn(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(e) => e,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Event::DevicesChanged,
                Err(_) => return,
            };
            let Ok(iface) = c.object_server().interface::<_, Api>(OBJECT_PATH).await else {
                return;
            };
            let em = iface.signal_emitter();
            let _ = match &ev {
                Event::DevicesChanged => Api::devices_changed(em).await,
                Event::PairRequested { id, code } => Api::pair_requested(em, id, code).await,
                Event::Pinged { id, message } => Api::pinged(em, id, message).await,
                Event::ClipboardReceived { id, text } => {
                    Api::clipboard_received(em, id, text).await
                }
                Event::TextShared { id, text } => Api::text_shared(em, id, text).await,
                Event::UrlShared { id, url } => Api::url_shared(em, id, url).await,
                Event::FileReceived { id, path, .. } => {
                    Api::file_received(em, id, &path.to_string_lossy()).await
                }
                Event::FileSent { id, name } => Api::file_sent(em, id, name).await,
                Event::LeftOut { id, count } => Api::left_out(em, id, *count).await,
                Event::FileFailed {
                    id,
                    name: Some(_),
                    reason,
                } => Api::file_failed(em, id, reason).await,
                Event::FileFailed { name: None, .. } => Ok(()),
                Event::FileProgress {
                    id,
                    transfer,
                    done,
                    total,
                    files,
                } => Api::file_progress(em, id, *transfer, *done, *total, files.0, files.1).await,
                Event::PhoneCopyFinished {
                    id,
                    transfer,
                    copied,
                    failed,
                    error,
                } => Api::phone_copy_finished(em, id, *transfer, *copied, *failed, error).await,
                Event::ClipboardSettingsChanged { id } => {
                    Api::clipboard_settings_changed(em, id).await
                }
                Event::HistoryChanged => Api::history_changed(em).await,
                Event::NotificationsChanged { id } => Api::notifications_changed(em, id).await,
                Event::NotificationSettingsChanged { id } => {
                    Api::notification_settings_changed(em, id).await
                }
                Event::ShowNotification { id, number } => {
                    Api::show_notification(em, id, *number).await
                }
                // The popups are the daemon's own.
                Event::NotificationPopup { .. } | Event::NotificationGone { .. } => Ok(()),
                Event::PictureSettingsChanged { id } => Api::picture_settings_changed(em, id).await,
                Event::PictureProgress {
                    id,
                    done,
                    total,
                    bytes_done,
                    bytes_total,
                } => Api::picture_progress(em, id, *done, *total, *bytes_done, *bytes_total).await,
                Event::PicturesChecked {
                    id,
                    copied,
                    failed,
                    error,
                } => Api::pictures_checked(em, id, *copied, *failed, error).await,
            };
        }
    });
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_get_the_default_port() {
        assert_eq!(
            parse_host_port("192.168.1.20"),
            Some("192.168.1.20:1716".parse().unwrap())
        );
        assert_eq!(
            parse_host_port(" 10.0.0.5:1717 "),
            Some("10.0.0.5:1717".parse().unwrap())
        );
        assert_eq!(parse_host_port("phone.local"), None);
        assert_eq!(parse_host_port(""), None);
    }
}

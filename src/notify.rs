//! Desktop notifications for what a phone shares, with buttons to open or copy it.

use crate::{APP_ID, APP_NAME, fl, gallery};
use cosmic::iced::futures::StreamExt;
use heliograph_core::clipboard::Clipboard;
use heliograph_core::{Core, Event, Notification, share};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::broadcast::error::RecvError;

/// Files that arrive this soon after one another share one notification.
const TOGETHER: Duration = Duration::from_secs(10);
/// Notifications whose buttons are remembered.
const KEPT: usize = 20;
/// How much of a text is shown.
const SHOWN: usize = 200;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications",
    gen_blocking = false
)]
trait Notifications {
    #[allow(clippy::too_many_arguments)]
    fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: &[&str],
        hints: HashMap<&str, zbus::zvariant::Value<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;

    fn close_notification(&self, id: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn notification_closed(&self, id: u32, reason: u32) -> zbus::Result<()>;

    #[zbus(signal)]
    fn action_invoked(&self, id: u32, action: String) -> zbus::Result<()>;
}

/// Milliseconds a phone notification's popup asks to stay. COSMIC allows 5 seconds unless its
/// settings say otherwise, and takes 3 when nothing is asked.
const PHONE_POPUP: i32 = 8000;

/// What the buttons of a notification act on.
struct Shared {
    open: Option<Opens>,
    copy: Option<Copied>,
}

enum Opens {
    /// An address, or a path on this computer.
    What(String),
    /// This app's window.
    Window,
}

#[derive(Clone)]
enum Copied {
    Text(String),
    Picture(PathBuf),
}

/// Puts `what` on the clipboard. False when there is none, or the picture cannot be read.
async fn copy(clipboard: Option<&Arc<dyn Clipboard>>, what: Copied) -> bool {
    let Some(clipboard) = clipboard else {
        return false;
    };
    match what {
        Copied::Text(text) => clipboard.set(text),
        Copied::Picture(path) => {
            let png = tokio::task::spawn_blocking(move || gallery::as_png(&path)).await;
            let Ok(Some(png)) = png else {
                return false;
            };
            clipboard.set_picture(png);
        }
    }
    true
}

struct Files {
    phone: String,
    notification: u32,
    count: u32,
    last: Instant,
}

/// The popup of one of the phone's notifications.
struct Popup {
    notification: u32,
    open: bool,
}

/// The longest side of the picture in a popup.
const ICON: u32 = 96;

/// The phone's icon as the pixels a notification carries.
fn pixels(png: &[u8]) -> Option<zbus::zvariant::Value<'static>> {
    let picture = gallery::decode_bytes(png, 4 * 1024 * 1024, None)?;
    let small = picture.thumbnail(ICON, ICON).into_rgba8();
    let (w, h) = small.dimensions();
    let (w, h) = (i32::try_from(w).ok()?, i32::try_from(h).ok()?);
    let data = (w, h, w * 4, true, 8, 4, small.into_raw());
    Some(zbus::zvariant::Value::from(data))
}

/// The title and body of a popup for one of the phone's notifications.
fn phone_text(n: &Notification, phone: &str, text: bool) -> (String, String) {
    if !text {
        return (n.app.clone(), String::new());
    }
    let title = if n.title.is_empty() {
        n.app.clone()
    } else {
        n.title.clone()
    };
    let from = fl!("notification-from", app = n.app.as_str(), phone = phone);
    let mut body = plain(&from);
    if !n.text.is_empty() {
        body = format!("{body}\n{}", plain(&n.text));
    }
    (title, body)
}

/// The body is read as markup.
fn plain(text: &str) -> String {
    let mut short: String = text.chars().take(SHOWN).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

struct Shower<'a> {
    bus: NotificationsProxy<'a>,
    shown: VecDeque<(u32, Shared)>,
    files: Option<Files>,
    unsent: Option<Files>,
    /// By the phone's id and the notification's number.
    popups: HashMap<(String, u64), Popup>,
}

impl Shower<'_> {
    async fn show(&mut self, replaces: u32, title: &str, body: &str, shared: Shared) -> u32 {
        let (open, copy) = (fl!("open"), fl!("copy"));
        let mut actions: Vec<&str> = vec![];
        // A click on the notification itself does what its first button does.
        if shared.open.is_some() {
            actions.extend(["default", &open, "open", &open]);
        } else if shared.copy.is_some() {
            actions.extend(["default", &copy]);
        }
        if shared.copy.is_some() {
            actions.extend(["copy", &copy]);
        }
        let hints = HashMap::from([("desktop-entry", APP_ID.into())]);
        let sent = self
            .bus
            .notify(APP_NAME, replaces, APP_ID, title, body, &actions, hints, -1)
            .await;
        match sent {
            Ok(id) => {
                self.shown.retain(|(shown, _)| *shown != id);
                self.shown.push_back((id, shared));
                if self.shown.len() > KEPT {
                    self.shown.pop_front();
                }
                id
            }
            Err(e) => {
                cosmic_ext_log::warning!(
                    "notification-failed",
                    "A notification could not be shown"
                );
                cosmic_ext_log::debug!("notification-failed", "Its reason: {e}");
                0
            }
        }
    }

    /// Raises or replaces the popup of one of the phone's notifications. Without `alert` only
    /// one that is still open is replaced.
    async fn phone(&mut self, core: &Core, id: &str, number: u64, phone: &str, alert: bool) {
        let key = (id.to_string(), number);
        let before = self.popups.get(&key);
        let open = before.filter(|p| p.open).map(|p| p.notification);
        if open.is_none() && !alert {
            return;
        }
        let (Some(n), Ok(settings)) = (
            core.notification(id, number),
            core.notification_settings(id),
        ) else {
            return;
        };
        if open.is_none() {
            self.close(&key).await;
        }
        let (title, body) = phone_text(&n, phone, settings.text);
        let open_label = fl!("open");
        let actions = ["default", open_label.as_str()];
        let mut hints: HashMap<&str, zbus::zvariant::Value<'_>> = HashMap::from([
            ("desktop-entry", APP_ID.into()),
            ("suppress-sound", true.into()),
            // KDE Connect on this computer does not send a notification with this back to a phone.
            ("x-kdeconnect-source-device", phone.to_string().into()),
        ]);
        // A contact's face says who wrote, so it goes with the text.
        let icon = core
            .notification_icon(id, &n.icon)
            .filter(|_| settings.text);
        if let Some(icon) = icon.and_then(|png| pixels(&png)) {
            hints.insert("image-data", icon);
        }
        let replaces = open.unwrap_or(0);
        let sent = self
            .bus
            .notify(
                APP_NAME,
                replaces,
                APP_ID,
                &title,
                &body,
                &actions,
                hints,
                PHONE_POPUP,
            )
            .await;
        match sent {
            Ok(notification) => {
                let popup = Popup {
                    notification,
                    open: true,
                };
                self.popups.insert(key, popup);
            }
            Err(_) => {
                cosmic_ext_log::warning!(
                    "notification-failed",
                    "A notification could not be shown"
                );
            }
        }
    }

    async fn close(&mut self, key: &(String, u64)) {
        if let Some(popup) = self.popups.remove(key) {
            // One that is gone already is no error worth telling.
            let _ = self.bus.close_notification(popup.notification).await;
        }
    }

    async fn text(&mut self, phone: &str, text: String) {
        let shared = Shared {
            open: share::link_in(&text).map(|l| Opens::What(l.to_string())),
            copy: Some(Copied::Text(text.clone())),
        };
        let mut body = plain(&text);
        // What a click opens is always there to be read.
        if let Some(Opens::What(link)) = &shared.open
            && !body.contains(&plain(link))
        {
            body = format!("{}\n{body}", plain(link));
        }
        self.show(0, &fl!("shared-from", name = phone), &body, shared)
            .await;
    }

    /// A file that did not reach the phone; those that fail together share one notification.
    async fn unsent(&mut self, phone: &str, why: &str) {
        let before = self
            .unsent
            .take()
            .filter(|f| f.phone == phone && f.last.elapsed() < TOGETHER);
        let (replaces, count) = before.map_or((0, 1), |f| (f.notification, f.count + 1));
        let title = fl!("files-not-sent", count = count);
        let body = format!("{}\n{}", plain(phone), plain(&crate::say::send(why)));
        let nothing = Shared {
            open: None,
            copy: None,
        };
        let notification = self.show(replaces, &title, &body, nothing).await;
        self.unsent = Some(Files {
            phone: phone.to_string(),
            notification,
            count,
            last: Instant::now(),
        });
    }

    /// `copied` says that the file, a picture, is on the clipboard already.
    async fn file(&mut self, phone: &str, path: PathBuf, copied: bool) {
        let before = self
            .files
            .take()
            .filter(|f| f.phone == phone && f.last.elapsed() < TOGETHER);
        let (replaces, count) = before.map_or((0, 1), |f| (f.notification, f.count + 1));
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let folder = path.parent().unwrap_or(&path);
        let (body, open) = if count == 1 {
            let name = plain(&name);
            let body = if copied {
                fl!("picture-copied", name = name)
            } else {
                name
            };
            (body, path.to_string_lossy().into_owned())
        } else {
            let folder = folder.to_string_lossy().into_owned();
            (fl!("files-shared", count = count), folder)
        };
        let shared = Shared {
            open: Some(Opens::What(open)),
            copy: (count == 1 && !copied && gallery::is_picture(&path))
                .then(|| Copied::Picture(path.clone())),
        };
        let title = fl!("shared-from", name = phone);
        let notification = self.show(replaces, &title, &body, shared).await;
        self.files = Some(Files {
            phone: phone.to_string(),
            notification,
            count,
            last: Instant::now(),
        });
    }
}

/// One notification without buttons.
pub async fn tell(bus: &zbus::Connection, title: &str, body: &str) {
    let hints = HashMap::from([("desktop-entry", APP_ID.into())]);
    let body = plain(body);
    let sent = match NotificationsProxy::new(bus).await {
        Ok(bus) => {
            bus.notify(APP_NAME, 0, APP_ID, title, &body, &[], hints, -1)
                .await
        }
        Err(e) => Err(e),
    };
    if sent.is_err() {
        cosmic_ext_log::warning!("notification-failed", "A notification could not be shown");
    }
}

/// Starts the window; one that is open already comes forward.
fn open_window() {
    let started = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .arg("gui")
            .stdin(std::process::Stdio::null())
            .spawn()
    });
    match started {
        // Waited for on a thread, so that it leaves nothing behind when it ends.
        Ok(mut window) => drop(std::thread::spawn(move || window.wait())),
        Err(e) => {
            cosmic_ext_log::error!("no-window", "The window could not be started: {}", e.kind());
        }
    }
}

/// Runs for as long as the daemon does.
pub async fn run(core: Core, bus: zbus::Connection, clipboard: Option<Arc<dyn Clipboard>>) {
    let mut events = core.subscribe();
    let names = zbus::fdo::DBusProxy::new(&bus).await.ok();
    // An open window says itself how its files went.
    let window_open = async || match (&names, APP_ID.try_into()) {
        (Some(names), Ok(window)) => names.name_has_owner(window).await.unwrap_or(false),
        _ => false,
    };
    let bus = match NotificationsProxy::new(&bus).await {
        Ok(b) => b,
        Err(e) => {
            cosmic_ext_log::error!("no-notifications", "Notifications cannot be shown: {e}");
            return;
        }
    };
    let Ok(mut pressed) = bus.receive_action_invoked().await else {
        return;
    };
    let Ok(mut closed) = bus.receive_notification_closed().await else {
        return;
    };
    let mut shower = Shower {
        bus,
        shown: VecDeque::new(),
        files: None,
        unsent: None,
        popups: HashMap::new(),
    };
    // The notification about a pair request, which the next one takes the place of.
    let mut asked = 0;
    // Why copying pictures last stopped, by phone.
    let mut troubles: HashMap<String, String> = HashMap::new();
    let name = |id: &str| {
        let devices = core.devices();
        let device = devices.into_iter().find(|d| d.id == id);
        device.map(|d| d.name).unwrap_or_default()
    };
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Ok(Event::TextShared { id, text }) => shower.text(&name(&id), text).await,
                Ok(Event::UrlShared { id, url }) => shower.text(&name(&id), url).await,
                Ok(Event::FileReceived { id, path, shared }) => {
                    let wanted = shared == 1
                        && gallery::is_picture(&path)
                        && core.clipboard_settings(&id).is_ok_and(|(s, _)| s.pictures);
                    let copied =
                        wanted && copy(clipboard.as_ref(), Copied::Picture(path.clone())).await;
                    shower.file(&name(&id), path, copied).await;
                }
                Ok(Event::FileFailed { id, name: Some(_), reason }) => {
                    if reason != "canceled" && !window_open().await {
                        shower.unsent(&name(&id), &reason).await;
                    }
                }
                Ok(Event::NotificationPopup { id, number, alert }) => {
                    shower.phone(&core, &id, number, &name(&id), alert).await;
                }
                Ok(Event::NotificationGone { id, number }) => shower.close(&(id, number)).await,
                Ok(Event::PairRequested { id, .. }) => {
                    if !window_open().await {
                        let title = fl!("wants-to-pair", name = name(&id));
                        let window = Shared { open: Some(Opens::Window), copy: None };
                        asked = shower.show(asked, &title, &fl!("wants-to-pair-hint"), window).await;
                    }
                }
                Ok(Event::PicturesChecked { id, error, .. }) => {
                    // Told once, until copying has worked again or something else is wrong.
                    if crate::say::stops_pictures(&error) {
                        if troubles.insert(id.clone(), error.clone()).as_ref() != Some(&error) {
                            let body = format!("{}\n{}", plain(&name(&id)), crate::say::pictures(&error));
                            let window = Shared { open: Some(Opens::Window), copy: None };
                            shower.show(0, &fl!("pictures-not-copied"), &body, window).await;
                        }
                    } else if error.is_empty() {
                        troubles.remove(&id);
                    }
                }
                Ok(Event::FileFailed { id, name: None, .. }) => {
                    let nothing = Shared { open: None, copy: None };
                    let phone = plain(&name(&id));
                    shower.show(0, &fl!("file-not-received"), &phone, nothing).await;
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            },
            Some(signal) = closed.next() => {
                let Ok(args) = signal.args() else { continue };
                for popup in shower.popups.values_mut().filter(|p| p.notification == args.id) {
                    popup.open = false;
                }
            }
            Some(signal) = pressed.next() => {
                let Ok(args) = signal.args() else { continue };
                let clicked = shower.popups.iter().find(|(_, p)| p.notification == args.id);
                if let Some(((id, number), _)) = clicked {
                    core.show_notification(id, *number);
                    open_window();
                    continue;
                }
                let Some((_, shared)) = shower.shown.iter().find(|(id, _)| *id == args.id) else {
                    continue;
                };
                match (args.action.as_str(), &shared.open, &shared.copy) {
                    ("open" | "default", Some(Opens::What(what)), _) => {
                        crate::viewer::open_here(what);
                    }
                    ("open" | "default", Some(Opens::Window), _) => open_window(),
                    ("copy" | "default", _, Some(what)) => {
                        let copied = copy(clipboard.as_ref(), what.clone()).await;
                        if !copied {
                            cosmic_ext_log::warning!("not-copied", "What the notification offered could not be copied");
                        }
                    }
                    _ => {}
                }
            }
        }
    }
}

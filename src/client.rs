//! The window's connection to the daemon: a subscription that passes on its signals, and the calls.

use crate::model::{Dict, Note, PictureSettings, PictureStatus};
use crate::notes;
use futures::{SinkExt, StreamExt};
use heliograph_core::dbus::{BUS_NAME, INTERFACE, OBJECT_PATH};
use std::time::Duration;
use zbus::Proxy;
use zbus::proxy::CacheProperties;

/// A signal of the daemon that changes what the window shows.
#[derive(Debug, Clone)]
pub enum Signal {
    Devices,
    History,
    /// What a phone shows has changed.
    Notes {
        id: String,
    },
    NoteSettings {
        id: String,
    },
    /// A popup of the phone's was clicked.
    ShowNote,
    Progress {
        transfer: u64,
        done: u64,
        total: u64,
        /// The file under way, from 1, and how many there are.
        files: (u32, u32),
    },
    Sent {
        id: String,
        name: String,
    },
    SendFailed {
        id: String,
        code: String,
    },
    LeftOut {
        id: String,
        count: u32,
    },
    Copied {
        copied: u32,
        failed: u32,
        code: String,
    },
    Clipboard {
        id: String,
    },
    Pictures {
        id: String,
    },
    PictureProgress {
        id: String,
        done: u32,
        total: u32,
        bytes_done: u64,
        bytes_total: u64,
    },
    PicturesChecked {
        id: String,
    },
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Connected to the daemon; calls go through this proxy.
    Ready(Proxy<'static>),
    Signal(Signal),
    Lost,
}

fn signal(message: &zbus::message::Message) -> Option<Signal> {
    let header = message.header();
    let body = message.body();
    Some(match header.member()?.as_str() {
        "DevicesChanged" => Signal::Devices,
        "HistoryChanged" => Signal::History,
        "NotificationsChanged" => Signal::Notes {
            id: body.deserialize().ok()?,
        },
        "NotificationSettingsChanged" => Signal::NoteSettings {
            id: body.deserialize().ok()?,
        },
        "ShowNotification" => Signal::ShowNote,
        "FileProgress" => {
            let (_, transfer, done, total, file, files): (String, u64, u64, u64, u32, u32) =
                body.deserialize().ok()?;
            Signal::Progress {
                transfer,
                done,
                total,
                files: (file, files),
            }
        }
        "FileSent" => {
            let (id, name): (String, String) = body.deserialize().ok()?;
            Signal::Sent { id, name }
        }
        "FileFailed" => {
            let (id, code): (String, String) = body.deserialize().ok()?;
            Signal::SendFailed { id, code }
        }
        "LeftOut" => {
            let (id, count): (String, u32) = body.deserialize().ok()?;
            Signal::LeftOut { id, count }
        }
        "PhoneCopyFinished" => {
            let (_, _, copied, failed, code): (String, u64, u32, u32, String) =
                body.deserialize().ok()?;
            Signal::Copied {
                copied,
                failed,
                code,
            }
        }
        "ClipboardSettingsChanged" => Signal::Clipboard {
            id: body.deserialize().ok()?,
        },
        "PictureSettingsChanged" => Signal::Pictures {
            id: body.deserialize().ok()?,
        },
        "PictureProgress" => {
            let (id, done, total, bytes_done, bytes_total) = body.deserialize().ok()?;
            Signal::PictureProgress {
                id,
                done,
                total,
                bytes_done,
                bytes_total,
            }
        }
        "PicturesChecked" => {
            let (id, _, _, _): (String, u32, u32, String) = body.deserialize().ok()?;
            Signal::PicturesChecked { id }
        }
        _ => return None,
    })
}

async fn owned(conn: &zbus::Connection) -> bool {
    match zbus::fdo::DBusProxy::new(conn).await {
        Ok(d) => d
            .name_has_owner(BUS_NAME.try_into().expect("a valid name"))
            .await
            .unwrap_or(false),
        Err(_) => false,
    }
}

/// The program with the daemon and the window: `exe` itself, or the one beside the panel icon.
pub fn program(exe: std::path::PathBuf) -> std::path::PathBuf {
    let name = exe.file_name().and_then(|n| n.to_str());
    match name.and_then(|n| n.strip_suffix("-applet")) {
        Some(main) => exe.with_file_name(main),
        None => exe,
    }
}

/// Starts `cosmic-ext-heliograph daemon` detached, when nobody owns the daemon's name.
fn spawn_daemon() {
    use std::os::unix::process::CommandExt;
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let r = std::process::Command::new(program(exe))
        .arg("daemon")
        // The panel hands its applets a socket of their own, which is not the daemon's.
        .env_remove("WAYLAND_SOCKET")
        .env_remove("X_PRIVILEGED_WAYLAND_SOCKET")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn();
    match &r {
        Ok(_) => cosmic_ext_log::debug!("daemon-started", "Started the daemon"),
        Err(e) => cosmic_ext_log::error!(
            "daemon-not-started",
            "The daemon did not start: {}",
            e.kind()
        ),
    }
    if let Ok(mut child) = r {
        std::thread::spawn(move || child.wait());
    }
}

/// The reason in a D-Bus error, without its name.
fn reason(e: &zbus::Error) -> String {
    match e {
        zbus::Error::MethodError(_, Some(text), _) => text.clone(),
        other => other.to_string(),
    }
}

/// Calls a method of the daemon; the error is its reason.
pub async fn call<B, R>(p: &Proxy<'static>, method: &'static str, body: &B) -> Result<R, String>
where
    B: serde::Serialize + zbus::zvariant::DynamicType,
    R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
{
    p.call(method, body).await.map_err(|e| reason(&e))
}

/// A list the daemon gives, each entry read by `read`.
pub async fn list<T>(
    p: &Proxy<'static>,
    method: &'static str,
    read: fn(&Dict) -> Option<T>,
) -> Result<Vec<T>, String> {
    let raw: Vec<Dict> = call(p, method, &()).await?;
    Ok(raw.iter().filter_map(read).collect())
}

/// Where a phone's pictures go and how the last check of them ended.
pub async fn pictures(p: &Proxy<'static>, id: &str) -> (Option<PictureSettings>, PictureStatus) {
    let settings = call::<_, Dict>(p, "PictureSettings", &(id,)).await;
    let status = call::<_, Dict>(p, "PictureStatus", &(id,)).await;
    (
        settings.ok().and_then(|m| PictureSettings::from_dict(&m)),
        status
            .ok()
            .and_then(|m| PictureStatus::from_dict(&m))
            .unwrap_or_default(),
    )
}

/// The icons of notifications, by name, as PNG.
pub type Icons = Vec<(String, Vec<u8>)>;

/// What a phone shows, with the icons that are not among `known`; `None` when it could not be
/// asked.
pub async fn notes(p: &Proxy<'static>, id: &str, known: Vec<String>) -> Option<(Vec<Note>, Icons)> {
    listed(p, "Notifications", id, known).await
}

/// The same for what was cleared in the last day.
pub async fn cleared(
    p: &Proxy<'static>,
    id: &str,
    known: Vec<String>,
) -> Option<(Vec<Note>, Icons)> {
    listed(p, "ClearedNotifications", id, known).await
}

async fn listed(
    p: &Proxy<'static>,
    method: &'static str,
    id: &str,
    known: Vec<String>,
) -> Option<(Vec<Note>, Icons)> {
    let raw: Vec<Dict> = call(p, method, &(id,)).await.ok()?;
    let list: Vec<Note> = raw.iter().filter_map(Note::from_dict).collect();
    let mut names: Vec<&String> = list
        .iter()
        .map(|n| &n.icon)
        .filter(|i| !i.is_empty() && !known.contains(i))
        .collect();
    names.sort();
    names.dedup();
    let mut icons = Vec::new();
    for name in names {
        let png = call::<_, Vec<u8>>(p, "NotificationIcon", &(id, name)).await;
        if let Ok(png) = png
            && !png.is_empty()
        {
            icons.push((name.clone(), png));
        }
    }
    Some((list, icons))
}

/// Does what the list of notifications asks; the error is the daemon's reason.
pub async fn note_call(p: &Proxy<'static>, id: &str, what: &notes::Call) -> Result<(), String> {
    match what {
        notes::Call::Reply {
            number,
            title,
            group,
            text,
        } => call(p, "ReplyNotification", &(id, number, title, group, text)).await,
        notes::Call::Remove(n) => call(p, "RemoveNotification", &(id, n)).await,
        // One by one, so that what arrived after the press stays on the phone.
        notes::Call::Clear(numbers) => {
            let mut answer = Ok(());
            let mut kept = 0;
            for n in numbers {
                match call::<_, ()>(p, "RemoveNotification", &(id, *n)).await {
                    Err(e) if e != "notification-gone" => {
                        kept += 1;
                        answer = Err(e);
                    }
                    _ => {}
                }
            }
            cosmic_ext_log::info!(
                "cleared",
                "Asked the phone to clear {} notifications, {kept} could not be",
                numbers.len()
            );
            answer
        }
    }
}

/// Sends a file of this computer, into `folder` of the phone or, when empty, where its kind
/// belongs.
pub async fn send_file(
    p: &Proxy<'static>,
    id: &str,
    path: &std::path::Path,
    folder: &str,
) -> Result<u64, String> {
    let path = path.to_string_lossy();
    let body = (id, &*path, folder);
    call(p, "SendFile", &body).await
}

/// The daemon, which is started when it is not running.
pub async fn connect(conn: &zbus::Connection) -> zbus::Result<Proxy<'static>> {
    if !owned(conn).await {
        spawn_daemon();
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(100)).await;
            if owned(conn).await {
                break;
            }
        }
    }
    if !owned(conn).await {
        return Err(zbus::Error::Failure(
            "the daemon is not running".to_string(),
        ));
    }
    zbus::proxy::Builder::new(conn)
        .destination(BUS_NAME)?
        .path(OBJECT_PATH)?
        .interface(INTERFACE)?
        .cache_properties(CacheProperties::No)
        .build()
        .await
}

async fn session(out: &mut futures::channel::mpsc::Sender<Event>) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let proxy = connect(&conn).await?;
    let mut signals = proxy.receive_all_signals().await?;
    let dbus = zbus::fdo::DBusProxy::new(&conn).await?;
    let mut owners = dbus.receive_name_owner_changed().await?;
    let _ = out.send(Event::Ready(proxy.clone())).await;
    loop {
        tokio::select! {
            s = signals.next() => {
                let Some(s) = s else { return Ok(()) };
                if let Some(s) = signal(&s) {
                    let _ = out.send(Event::Signal(s)).await;
                }
            }
            o = owners.next() => {
                let Some(o) = o else { return Ok(()) };
                if let Ok(args) = o.args() && args.name() == BUS_NAME && args.new_owner().is_none() {
                    return Ok(());
                }
            }
        }
    }
}

pub fn subscription() -> cosmic::iced::Subscription<Event> {
    use cosmic::iced::futures::channel::mpsc::Sender;
    struct Daemon;
    cosmic::iced::Subscription::run_with(std::any::TypeId::of::<Daemon>(), |_| {
        cosmic::iced::stream::channel(64, |mut out: Sender<Event>| async move {
            loop {
                if let Err(e) = session(&mut out).await {
                    cosmic_ext_log::debug!("daemon-lost", "No connection to the daemon: {e}");
                }
                let _ = out.send(Event::Lost).await;
                tokio::time::sleep(Duration::from_secs(2)).await;
            }
        })
    })
}

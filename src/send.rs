//! `cosmic-ext-heliograph send FILE...`, what the entry in the file manager's menu runs: the files go to the one
//! connected phone through the daemon, without a window. With several, the window asks which.

use crate::model::{Device, Pair, Transfer};
use crate::{client, fl, notify, say};
use cosmic::iced::futures::StreamExt;
use cosmic_ext_parts::files_menu::{Action, FilesMenu, Selection};
use heliograph_core::dbus::BUS_NAME;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::{Duration, Instant};
use zbus::Proxy;

/// A send that takes longer than this ends with a notification.
const SLOW: Duration = Duration::from_secs(5);
/// How long a phone has to connect to a daemon that was not running.
const CONNECT: Duration = Duration::from_secs(8);
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// How long a signal may arrive after its transfer has left the list.
const LATE: Duration = Duration::from_millis(500);

/// The app's entry in the right-click menu of COSMIC Files.
pub fn files_menu() -> Option<FilesMenu> {
    FilesMenu::from_env(Action {
        program: "cosmic-ext-heliograph",
        words: "send %F",
        selection: Selection::Any,
    })
}

/// Sends the files. With several phones connected nothing is sent, and the absolute paths come
/// back for the window to ask with.
pub fn run(files: Vec<OsString>) -> Option<Vec<String>> {
    let started = Instant::now();
    crate::fl::init();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build();
    let sent = runtime
        .map_err(zbus::Error::from)
        .and_then(|rt| rt.block_on(send(files, started)));
    sent.unwrap_or_else(|e| {
        cosmic_ext_log::error!("send-failed", "Sending from the command line failed");
        cosmic_ext_log::debug!("send-failed", "Its reason: {e}");
        std::process::exit(1);
    })
}

async fn send(files: Vec<OsString>, started: Instant) -> zbus::Result<Option<Vec<String>>> {
    // The daemon runs elsewhere, and D-Bus carries text only.
    let mut paths = Vec::with_capacity(files.len());
    let mut unnamed = 0;
    for file in files {
        match std::path::absolute(&file).map(PathBuf::into_os_string) {
            Ok(path) => match path.into_string() {
                Ok(path) => paths.push(path),
                Err(_) => unnamed += 1,
            },
            Err(_) => unnamed += 1,
        }
    }
    let bus = zbus::Connection::session().await?;
    let names = zbus::fdo::DBusProxy::new(&bus).await?;
    let fresh = !names.name_has_owner(BUS_NAME.try_into()?).await?;
    if fresh {
        // A bus without the service file leaves it to `connect`.
        let _ = names.start_service_by_name(BUS_NAME.try_into()?, 0).await;
    }
    let daemon = client::connect(&bus).await?;
    let mut phones = connected(&daemon).await?;
    while fresh && phones.is_empty() && started.elapsed() < CONNECT {
        tokio::time::sleep(LOOK_EVERY).await;
        phones = connected(&daemon).await?;
    }
    let phone = match phones.as_slice() {
        [] => {
            notify::tell(&bus, &fl!("send-no-phone"), "").await;
            return Ok(None);
        }
        [phone] => phone,
        _ => {
            // The window gets the others only, so these are told of here.
            if unnamed > 0 {
                tell_failed(&bus, unnamed, None, "").await;
            }
            return Ok((!paths.is_empty()).then_some(paths));
        }
    };

    let mut signals = daemon.receive_signal("FileSent").await?;
    let mut waiting = Vec::with_capacity(paths.len());
    let (mut failed, mut why) = (unnamed, None);
    for path in &paths {
        let path = std::path::Path::new(path);
        match client::send_file(&daemon, &phone.id, path, "").await {
            Ok(number) => {
                let name = path.file_name().unwrap_or_default();
                waiting.push((number, name.to_string_lossy().into_owned()));
            }
            Err(e) => {
                failed += 1;
                why = Some(e);
            }
        }
    }
    if failed > 0 {
        tell_failed(&bus, failed, why.as_deref(), &phone.name).await;
    }

    // A file that fails on the way is told of by the daemon, or by the window when one is open.
    let numbers: Vec<u64> = waiting.iter().map(|w| w.0).collect();
    let mut names: Vec<String> = waiting.into_iter().map(|w| w.1).collect();
    let mut look = tokio::time::interval(LOOK_EVERY);
    let mut over = None;
    while !names.is_empty() && over.is_none_or(|t: Instant| t.elapsed() < LATE) {
        tokio::select! {
            signal = signals.next() => {
                let Some(signal) = signal else { break };
                let Ok((id, name)) = signal.body().deserialize::<(String, String)>() else { continue };
                if id == phone.id && let Some(at) = names.iter().position(|n| *n == name) {
                    names.swap_remove(at);
                }
            }
            _ = look.tick() => {
                let under_way = client::list(&daemon, "Transfers", Transfer::from_dict).await;
                let Ok(under_way) = under_way else { break };
                if over.is_none() && !under_way.iter().any(|t| numbers.contains(&t.number)) {
                    over = Some(Instant::now());
                }
            }
        }
    }
    if failed == 0 && names.is_empty() && started.elapsed() > SLOW {
        notify::tell(&bus, &fl!("sent-to", phone = phone.name.as_str()), "").await;
    }
    Ok(None)
}

/// Notifies that `count` files were not sent: why, and to which phone when one was chosen.
async fn tell_failed(bus: &zbus::Connection, count: u32, why: Option<&str>, phone: &str) {
    let why = say::other(why.unwrap_or("bad file name"));
    let body = if phone.is_empty() {
        why
    } else {
        format!("{phone}\n{why}")
    };
    notify::tell(bus, &fl!("files-not-sent", count = count), &body).await;
}

/// The paired phones that can be sent to now.
async fn connected(daemon: &Proxy<'static>) -> zbus::Result<Vec<Device>> {
    let devices = client::list(daemon, "ListDevices", Device::from_dict).await;
    let mut devices = devices.map_err(zbus::Error::Failure)?;
    devices.retain(|d| d.pair == Pair::Paired && d.reachable);
    Ok(devices)
}

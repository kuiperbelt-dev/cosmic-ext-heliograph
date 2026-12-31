//! Two instances of the daemon on 127.0.0.1, one playing the desktop and one the phone.
#![allow(dead_code)]

use heliograph_core::pairing::PairState;
use heliograph_core::{Config, Core, DeviceInfo, Event, NetConfig};
use std::path::PathBuf;
use std::time::Duration;
use tokio::sync::broadcast::Receiver;

pub struct Peer {
    pub core: Core,
    pub dir: tempfile::TempDir,
    pub downloads: PathBuf,
    pub events: Receiver<Event>,
}

pub fn config(dir: &std::path::Path, name: &str, kind: &str) -> Config {
    let mut cfg = Config::new(
        dir.join("state"),
        dir.join("Downloads"),
        name,
        NetConfig::loopback(),
    );
    cfg.device_type = kind.into();
    cfg
}

pub async fn peer(name: &str, kind: &str) -> Peer {
    let dir = tempfile::tempdir().unwrap();
    start_in(dir, name, kind).await
}

/// Starts a core on an existing state folder (a restart).
pub async fn start_in(dir: tempfile::TempDir, name: &str, kind: &str) -> Peer {
    let core = Core::start(config(dir.path(), name, kind)).await.unwrap();
    let events = core.subscribe();
    let downloads = dir.path().join("Downloads");
    Peer {
        core,
        dir,
        downloads,
        events,
    }
}

/// Polls `f` until it returns Some, for at most 10 seconds.
pub async fn until<T>(what: &str, mut f: impl FnMut() -> Option<T>) -> T {
    for _ in 0..500 {
        if let Some(v) = f() {
            return v;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for: {what}");
}

pub fn dev(c: &Core, id: &str) -> Option<DeviceInfo> {
    c.device(id)
}

pub async fn wait_state(c: &Core, id: &str, state: PairState, reachable: bool) -> DeviceInfo {
    until(&format!("{state:?} reachable={reachable}"), || {
        dev(c, id).filter(|d| d.state == state && d.reachable == reachable)
    })
    .await
}

/// The phone announces itself to the desktop and the desktop connects back.
pub async fn meet(desktop: &Peer, phone: &Peer) {
    phone
        .core
        .announce_to(desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    wait_state(
        &desktop.core,
        phone.core.device_id(),
        PairState::Unpaired,
        true,
    )
    .await;
    wait_state(
        &phone.core,
        desktop.core.device_id(),
        PairState::Unpaired,
        true,
    )
    .await;
}

/// Accepts the request that is open, as a person who has compared the code.
pub fn accept(core: &Core, id: &str) {
    let code = core.device(id).and_then(|d| d.code).unwrap();
    core.accept_pair(id, &code).unwrap();
}

/// Meets, then pairs from the desktop and accepts on the phone.
pub async fn pair(desktop: &Peer, phone: &Peer) {
    meet(desktop, phone).await;
    desktop.core.pair(phone.core.device_id()).unwrap();
    wait_state(
        &phone.core,
        desktop.core.device_id(),
        PairState::Incoming,
        true,
    )
    .await;
    accept(&phone.core, desktop.core.device_id());
    wait_state(
        &desktop.core,
        phone.core.device_id(),
        PairState::Paired,
        true,
    )
    .await;
    wait_state(
        &phone.core,
        desktop.core.device_id(),
        PairState::Paired,
        true,
    )
    .await;
}

/// The next event matching `f`, within 10 seconds.
pub async fn next_event<T>(
    rx: &mut Receiver<Event>,
    what: &str,
    mut f: impl FnMut(&Event) -> Option<T>,
) -> T {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(e)) => {
                if let Some(v) = f(&e) {
                    return v;
                }
            }
            Ok(Err(tokio::sync::broadcast::error::RecvError::Lagged(_))) => {}
            _ => panic!("timed out waiting for event: {what}"),
        }
    }
}

/// True if no event matching `f` arrives within `ms` milliseconds.
pub async fn no_event(rx: &mut Receiver<Event>, ms: u64, f: impl Fn(&Event) -> bool) -> bool {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(ms);
    loop {
        match tokio::time::timeout_at(deadline, rx.recv()).await {
            Ok(Ok(e)) if f(&e) => return false,
            Ok(Ok(_)) | Ok(Err(_)) => {}
            Err(_) => return true,
        }
    }
}

/// A private session bus: its own socket, its own config file, no service folders. The live
/// session bus is never touched.
pub struct PrivateBus {
    pub address: String,
    child: std::process::Child,
    _dir: tempfile::TempDir,
}

impl PrivateBus {
    pub fn start() -> PrivateBus {
        use std::io::{BufRead, BufReader};
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("bus");
        let conf = dir.path().join("bus.conf");
        std::fs::write(
            &conf,
            format!(
                "<busconfig><type>session</type><listen>unix:path={}</listen><auth>EXTERNAL</auth>\
                 <policy context=\"default\"><allow send_destination=\"*\" eavesdrop=\"true\"/>\
                 <allow eavesdrop=\"true\"/><allow own=\"*\"/></policy></busconfig>",
                sock.display()
            ),
        )
        .unwrap();
        let mut child = std::process::Command::new("dbus-daemon")
            .arg(format!("--config-file={}", conf.display()))
            .arg("--nofork")
            .arg("--print-address=1")
            .env_remove("DBUS_SESSION_BUS_ADDRESS")
            .stdout(std::process::Stdio::piped())
            .spawn()
            .expect("dbus-daemon must be installed");
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let address = line.trim().to_string();
        assert!(
            address.starts_with("unix:path=") && address.contains(dir.path().to_str().unwrap()),
            "{address}"
        );
        PrivateBus {
            address,
            child,
            _dir: dir,
        }
    }
}

impl Drop for PrivateBus {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

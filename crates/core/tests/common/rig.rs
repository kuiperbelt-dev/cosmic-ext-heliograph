//! A daemon on 127.0.0.1 with one already paired stand-in phone, which it connects to itself.
#![allow(dead_code)]

use super::standin::Standin;
use heliograph_core::clipboard::Clipboard;
use heliograph_core::{Config, Core, Event, NetConfig, Network, PictureTimes, Reconnect};
use std::fs;
use std::net::{Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};
use tokio::sync::broadcast::Receiver;

pub struct Rig {
    pub dir: tempfile::TempDir,
    pub phone: Standin,
    pub core: Core,
    pub events: Receiver<Event>,
}

/// Writes the trust file of an already paired phone.
pub fn trust(dir: &Path, id: &str, name: &str, cert_der: &[u8], address: Option<SocketAddr>) {
    let trusted = dir.join("state/trusted");
    fs::create_dir_all(&trusted).unwrap();
    let mut entry = serde_json::json!({
        "name": name, "device_type": "phone", "cert_hex": hex::encode(cert_der),
        "networks": ["home-router"],
    });
    if let Some(a) = address {
        entry["address"] = a.to_string().into();
    }
    fs::write(trusted.join(format!("{id}.json")), entry.to_string()).unwrap();
}

pub async fn start(dir: &Path) -> (Core, Receiver<Event>) {
    start_with(dir, "home-router", None).await
}

/// A daemon on a network whose router is `router`.
pub async fn start_with(
    dir: &Path,
    router: &str,
    clipboard: Option<Arc<dyn Clipboard>>,
) -> (Core, Receiver<Event>) {
    let mut net = NetConfig::loopback();
    net.networks = Some(vec![Network {
        router: Some(router.into()),
        address: Ipv4Addr::LOCALHOST,
        prefix: 8,
    }]);
    net.reconnect = Some(Reconnect {
        every: Duration::from_millis(300),
        search: false,
    });
    let mut config = Config::new(dir.join("state"), dir.join("Downloads"), "Desk", net);
    config.clipboard = clipboard;
    config.pictures = PictureTimes {
        every: Duration::from_millis(300),
        full: Duration::from_secs(1800),
        settle: Duration::ZERO,
    };
    let core = Core::start(config).await.unwrap();
    let events = core.subscribe();
    (core, events)
}

impl Rig {
    /// A paired phone that listens, and a daemon that knows where.
    pub async fn new(change: impl FnOnce(&mut Standin)) -> Rig {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("camera")).unwrap();
        let mut phone = Standin::new(dir.path().join("camera"));
        let port = phone.start(SocketAddr::from(([127, 0, 0, 1], 0))).await;
        trust(
            dir.path(),
            &phone.identity.device_id,
            "Stand-in phone",
            &phone.identity.cert_der,
            Some(SocketAddr::from(([127, 0, 0, 1], port))),
        );
        phone.stop();
        fs::create_dir(dir.path().join("phone-download")).unwrap();
        phone.ctl.lock().unwrap().download = dir.path().join("phone-download");
        change(&mut phone);
        phone.start(SocketAddr::from(([127, 0, 0, 1], port))).await;
        let (core, events) = start(dir.path()).await;
        Rig {
            dir,
            phone,
            core,
            events,
        }
    }

    pub fn id(&self) -> &str {
        &self.phone.identity.device_id
    }

    pub fn folder(&self) -> PathBuf {
        self.dir.path().join("Pictures/Stand-in phone")
    }

    pub fn take(&self, name: &str, bytes: &[u8], at: SystemTime) {
        let path = self.dir.path().join("camera").join(name);
        fs::write(&path, bytes).unwrap();
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(at)
            .unwrap();
    }

    /// The next finished check: how many arrived and why not all.
    pub async fn checked(&mut self) -> (u32, String) {
        let wait = async {
            loop {
                match self.events.recv().await {
                    Ok(Event::PicturesChecked { copied, error, .. }) => return (copied, error),
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(e) => panic!("{e}"),
                }
            }
        };
        tokio::time::timeout(Duration::from_secs(60), wait)
            .await
            .expect("no check finished")
    }

    pub async fn until_checked(&mut self, what: &str, mut f: impl FnMut(&Rig, &str) -> bool) {
        for _ in 0..60 {
            let (_, error) = self.checked().await;
            if f(self, &error) {
                return;
            }
        }
        panic!("never: {what}");
    }

    pub async fn turn_on(&mut self) {
        self.core.set_picture_sync(self.id(), true).unwrap();
        self.until_checked("a clean check", |_, e| e.is_empty())
            .await;
    }

    pub fn untouched(&self) {
        assert_eq!(
            self.phone.ctl.lock().unwrap().writes.load(Ordering::SeqCst),
            0
        );
    }
}

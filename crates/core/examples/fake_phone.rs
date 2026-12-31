//! A made-up phone for demos: announces itself to a daemon on 127.0.0.1 and plays along.
//!
//! cargo run -p heliograph-core --example fake_phone -- --state-dir DIR --target 127.0.0.1:PORT
//!     [--name NAME] [--battery N] [--accept-after SECONDS] [--pair] [--udp-port N]
//!     [--share DIR]    (files put into DIR are shared, one at a time)

use heliograph_core::{Config, Core, Event, NetConfig};
use std::net::SocketAddr;

#[tokio::main]
async fn main() {
    let mut a = std::env::args().skip(1);
    let (mut dir, mut target, mut name, mut battery) = (None, None, "Pixel 8".to_string(), 78);
    let (mut accept_after, mut pair, mut udp_port) = (None::<u64>, false, 0u16);
    let mut share = None;
    while let Some(k) = a.next() {
        match k.as_str() {
            "--state-dir" => dir = a.next(),
            "--target" => target = a.next().and_then(|t| t.parse::<SocketAddr>().ok()),
            "--name" => name = a.next().unwrap_or(name),
            "--battery" => battery = a.next().and_then(|b| b.parse().ok()).unwrap_or(battery),
            "--accept-after" => accept_after = a.next().and_then(|n| n.parse().ok()),
            "--pair" => pair = true,
            "--share" => share = a.next(),
            "--udp-port" => udp_port = a.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            _ => panic!("unknown option {k}"),
        }
    }
    let dir = std::path::PathBuf::from(dir.expect("--state-dir"));
    let target = target;
    let net = NetConfig {
        udp_port,
        ..NetConfig::loopback()
    };
    let mut cfg = Config::new(dir.join("state"), dir.join("Downloads"), &name, net);
    cfg.device_type = "phone".into();
    let core = Core::start(cfg).await.expect("start");
    let mut events = core.subscribe();
    if let Some(t) = target {
        let _ = core.announce_to(t).await;
    }
    if let Some(dir) = share {
        let core = core.clone();
        let mut shared = std::collections::HashSet::new();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                let paired = core.devices().into_iter().find(|d| {
                    d.reachable && d.state == heliograph_core::pairing::PairState::Paired
                });
                let Some(d) = paired else { continue };
                for file in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    if shared.insert(file.path()) {
                        let sent = core.send_file(&d.id, &file.path()).await;
                        eprintln!("fake-phone: shared {}", sent.is_ok());
                    }
                }
            }
        });
    }
    let mut asked = false;
    loop {
        // Retry the announcement until the desktop is linked, then follow its events.
        let Ok(Ok(ev)) =
            tokio::time::timeout(std::time::Duration::from_secs(2), events.recv()).await
        else {
            if let Some(t) = target
                && core.devices().iter().all(|d| !d.reachable)
            {
                let _ = core.announce_to(t).await;
            }
            continue;
        };
        if matches!(ev, Event::Pinged { .. }) {
            eprintln!("fake-phone: got a ping");
        }
        if let Event::PairRequested { id, .. } = &ev
            && let Some(secs) = accept_after
        {
            let (core, id) = (core.clone(), id.clone());
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(secs)).await;
                if let Some(code) = core.device(&id).and_then(|d| d.code) {
                    let _ = core.accept_pair(&id, &code);
                }
            });
        }
        for d in core.devices() {
            if d.reachable
                && d.state == heliograph_core::pairing::PairState::Unpaired
                && pair
                && !asked
            {
                asked = true;
                let _ = core.pair(&d.id);
            }
            if d.reachable && d.state == heliograph_core::pairing::PairState::Paired {
                let _ = core.send_battery(&d.id, battery, true);
            }
        }
    }
}

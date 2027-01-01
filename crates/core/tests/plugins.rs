mod common;
use common::*;
use heliograph_core::identity::Identity;
use heliograph_core::packet::{self, Packet};
use heliograph_core::pairing::PairState;
use heliograph_core::tls::{self, Pin, PinVerifier};
use heliograph_core::{Event, NetConfig};
use serde_json::json;
use std::collections::HashSet;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn pattern(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

#[tokio::test]
async fn ping_reaches_the_other_side_with_its_message() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    phone
        .core
        .ping(desktop.core.device_id(), "hello there")
        .unwrap();
    let m = next_event(&mut desktop.events, "ping", |e| match e {
        Event::Pinged { message, .. } => Some(message.clone()),
        _ => None,
    })
    .await;
    assert_eq!(m, "hello there");
}

#[tokio::test]
async fn battery_level_and_charging_show_on_the_device() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let pid = phone.core.device_id();
    phone
        .core
        .send_battery(desktop.core.device_id(), 73, true)
        .unwrap();
    let d = until("battery", || {
        dev(&desktop.core, pid).filter(|d| d.battery == Some(73))
    })
    .await;
    assert!(d.charging);
    phone
        .core
        .send_battery(desktop.core.device_id(), 41, false)
        .unwrap();
    let d = until("battery", || {
        dev(&desktop.core, pid).filter(|d| d.battery == Some(41))
    })
    .await;
    assert!(!d.charging);
    // A level outside 0 to 100 is not shown.
    phone
        .core
        .send_packet(
            desktop.core.device_id(),
            Packet::new(
                packet::T_BATTERY,
                json!({"currentCharge": 250, "isCharging": false}),
            ),
        )
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert_eq!(dev(&desktop.core, pid).unwrap().battery, Some(41));
}

#[tokio::test]
async fn clipboard_goes_both_ways_and_a_megabyte_arrives_whole() {
    let mut desktop = peer("Desk", "desktop").await;
    let mut phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    desktop
        .core
        .send_clipboard(phone.core.device_id(), "from the desktop")
        .unwrap();
    let t = next_event(&mut phone.events, "clipboard", |e| match e {
        Event::ClipboardReceived { text, .. } => Some(text.clone()),
        _ => None,
    })
    .await;
    assert_eq!(t, "from the desktop");
    let big: String = (0..1_000_000)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    phone
        .core
        .send_clipboard(desktop.core.device_id(), &big)
        .unwrap();
    let got = next_event(&mut desktop.events, "big clipboard", |e| match e {
        Event::ClipboardReceived { text, .. } => Some(text.clone()),
        _ => None,
    })
    .await;
    assert_eq!(got.len(), 1_000_000);
    assert!(got == big);
}

#[tokio::test]
async fn clipboard_connect_with_a_timestamp_is_delivered() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    phone
        .core
        .send_packet(
            desktop.core.device_id(),
            Packet::new(
                packet::T_CLIPBOARD_CONNECT,
                json!({"content": "synced", "timestamp": 1700000000000i64}),
            ),
        )
        .unwrap();
    let t = next_event(&mut desktop.events, "clipboard.connect", |e| match e {
        Event::ClipboardReceived { text, .. } => Some(text.clone()),
        _ => None,
    })
    .await;
    assert_eq!(t, "synced");
}

#[tokio::test]
async fn a_file_from_the_phone_lands_in_downloads_and_a_second_one_gets_a_number() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let src = phone.dir.path().join("photo.jpg");
    let data = pattern(3_000_000);
    std::fs::write(&src, &data).unwrap();
    for expected in ["photo.jpg", "photo (1).jpg"] {
        phone
            .core
            .send_file(desktop.core.device_id(), &src)
            .await
            .unwrap();
        let path = next_event(&mut desktop.events, "file", |e| match e {
            Event::FileReceived { path, .. } => Some(path.clone()),
            _ => None,
        })
        .await;
        assert_eq!(path, desktop.downloads.join(expected));
        assert!(std::fs::read(&path).unwrap() == data);
    }
    let names: HashSet<_> = std::fs::read_dir(&desktop.downloads)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(
        names,
        HashSet::from(["photo.jpg".to_string(), "photo (1).jpg".to_string()])
    );
}

/// A phone that offers `bytes` as a file payload on a listener of its own, serving the one
/// connection the desktop makes, and the share packet that points at it.
async fn offer_payload(
    phone: &Peer,
    desktop: &Peer,
    name: &str,
    bytes: Vec<u8>,
    claimed_size: i64,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let ident = Identity::load_or_create(&phone.dir.path().join("state")).unwrap();
    let desk_cert = Identity::load_or_create(&desktop.dir.path().join("state"))
        .unwrap()
        .cert_der;
    tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let v = PinVerifier::new(Pin::Cert(desk_cert), None);
        let acceptor = tokio_rustls::TlsAcceptor::from(tls::server_config(&ident, v).unwrap());
        let mut s = acceptor.accept(tcp).await.unwrap();
        s.write_all(&bytes).await.unwrap();
        s.shutdown().await.unwrap();
    });
    let mut p = Packet::new(packet::T_SHARE, json!({"filename": name}));
    p.payload_size = Some(claimed_size);
    p.payload_transfer_info = Some(json!({"port": port}));
    phone.core.send_packet(desktop.core.device_id(), p).unwrap();
}
#[tokio::test]
async fn a_file_name_that_is_a_path_is_refused_even_when_the_payload_would_arrive() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    for bad in ["../evil.txt", "a/b.txt", ".."] {
        offer_payload(&phone, &desktop, bad, b"data".to_vec(), 4).await;
        next_event(&mut desktop.events, "refusal", |e| {
            matches!(e, Event::FileFailed { .. }).then_some(())
        })
        .await;
    }
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!desktop.dir.path().join("evil.txt").exists());
    assert!(!desktop.downloads.join("b.txt").exists());
    assert!(
        !desktop.downloads.exists()
            || std::fs::read_dir(&desktop.downloads)
                .unwrap()
                .next()
                .is_none()
    );
}

#[tokio::test]
async fn a_transfer_that_ends_early_leaves_no_file() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    offer_payload(&phone, &desktop, "cut.bin", vec![7u8; 10], 100).await;
    next_event(&mut desktop.events, "failure", |e| {
        matches!(e, Event::FileFailed { .. }).then_some(())
    })
    .await;
    let left: Vec<_> = std::fs::read_dir(&desktop.downloads).unwrap().collect();
    assert!(left.is_empty(), "{left:?}");
}

#[tokio::test]
async fn a_payload_larger_than_announced_is_cut_at_the_announced_size() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    offer_payload(&phone, &desktop, "five.bin", vec![1u8; 50], 5).await;
    let path = next_event(&mut desktop.events, "file", |e| match e {
        Event::FileReceived { path, .. } => Some(path.clone()),
        _ => None,
    })
    .await;
    assert_eq!(std::fs::read(path).unwrap(), vec![1u8; 5]);
}

#[tokio::test]
async fn a_device_that_is_not_paired_cannot_push_anything() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let did = desktop.core.device_id();
    for p in [
        Packet::new(packet::T_CLIPBOARD, json!({"content": "x"})),
        Packet::new(packet::T_PING, json!({"message": "x"})),
        Packet::new(packet::T_SHARE, json!({"text": "x"})),
        Packet::new(
            packet::T_BATTERY,
            json!({"currentCharge": 5, "isCharging": false}),
        ),
    ] {
        phone.core.send_unchecked(did, p).unwrap();
    }
    assert!(
        no_event(&mut desktop.events, 400, |e| !matches!(
            e,
            Event::DevicesChanged
        ))
        .await,
        "an unpaired device caused an event"
    );
    assert!(desktop.core.history().is_empty());
    assert_eq!(
        desktop.core.device(phone.core.device_id()).unwrap().battery,
        None
    );
    assert_eq!(
        desktop.core.device(phone.core.device_id()).unwrap().state,
        PairState::Unpaired
    );
}

#[tokio::test]
async fn text_and_links_shared_by_the_phone_become_events() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let did = desktop.core.device_id();
    phone
        .core
        .send_packet(
            did,
            Packet::new(packet::T_SHARE, json!({"text": "some words"})),
        )
        .unwrap();
    phone
        .core
        .send_packet(
            did,
            Packet::new(packet::T_SHARE, json!({"url": "https://example.org/"})),
        )
        .unwrap();
    let t = next_event(&mut desktop.events, "text", |e| match e {
        Event::TextShared { text, .. } => Some(text.clone()),
        _ => None,
    })
    .await;
    let u = next_event(&mut desktop.events, "url", |e| match e {
        Event::UrlShared { url, .. } => Some(url.clone()),
        _ => None,
    })
    .await;
    assert_eq!(
        (t.as_str(), u.as_str()),
        ("some words", "https://example.org/")
    );
}

/// A hand-written phone: raw JSON on UDP and TCP, no code of ours on its side of the wire.
#[tokio::test]
async fn the_desktop_answers_a_raw_identity_by_connecting_with_its_own() {
    let desktop = peer("Desk", "desktop").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let ident = format!(
        "{{\"id\":1,\"type\":\"kdeconnect.identity\",\"body\":{{\"deviceId\":\"rawphone_0001\",\"deviceName\":\"Raw\",\"deviceType\":\"phone\",\"protocolVersion\":8,\"incomingCapabilities\":[],\"outgoingCapabilities\":[],\"tcpPort\":{port}}}}}\n"
    );
    udp.send_to(ident.as_bytes(), desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    let (mut tcp, _) = tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept())
        .await
        .unwrap()
        .unwrap();
    let mut line = Vec::new();
    loop {
        let b = tcp.read_u8().await.unwrap();
        if b == b'\n' {
            break;
        }
        line.push(b);
    }
    let v: serde_json::Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(v["type"], "kdeconnect.identity");
    assert_eq!(v["body"]["deviceId"], desktop.core.device_id());
    assert_eq!(v["body"]["protocolVersion"], 8);
    assert_eq!(v["body"]["deviceName"], "Desk");
    assert_eq!(v["body"]["deviceType"], "desktop");
    assert!(
        v["body"]["incomingCapabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "kdeconnect.clipboard")
    );
    assert!(v["body"]["tcpPort"].is_u64());
    // The desktop started this connection, so it is the TLS server: it waits for our ClientHello.
    let mut b = [0u8; 1];
    let r = tokio::time::timeout(std::time::Duration::from_millis(200), tcp.read(&mut b)).await;
    assert!(
        r.is_err(),
        "the desktop sent data before the TLS handshake started"
    );
}

#[tokio::test]
async fn an_old_protocol_version_and_a_bad_id_are_ignored() {
    let desktop = peer("Desk", "desktop").await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let udp = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
    for (id, v) in [("rawphone_0002", 7), ("../../etc/x", 8)] {
        let ident = format!(
            "{{\"id\":1,\"type\":\"kdeconnect.identity\",\"body\":{{\"deviceId\":\"{id}\",\"deviceName\":\"Raw\",\"deviceType\":\"phone\",\"protocolVersion\":{v},\"tcpPort\":{port}}}}}\n"
        );
        udp.send_to(ident.as_bytes(), desktop.core.udp_addr().unwrap())
            .await
            .unwrap();
    }
    let r = tokio::time::timeout(std::time::Duration::from_millis(500), listener.accept()).await;
    assert!(
        r.is_err(),
        "the desktop connected to a device it should ignore"
    );
}

/// Every socket of this process is on 127.0.0.1.
#[tokio::test]
async fn test_instances_bind_only_to_loopback() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let src = phone.dir.path().join("f.bin");
    std::fs::write(&src, pattern(1000)).unwrap();
    phone
        .core
        .send_file(desktop.core.device_id(), &src)
        .await
        .unwrap();
    let mut inodes = HashSet::new();
    for e in std::fs::read_dir("/proc/self/fd").unwrap().flatten() {
        if let Ok(t) = std::fs::read_link(e.path())
            && let Some(i) = t.to_str().and_then(|s| s.strip_prefix("socket:["))
        {
            inodes.insert(i.trim_end_matches(']').to_string());
        }
    }
    let mut seen = 0;
    for table in ["tcp", "udp", "tcp6", "udp6"] {
        let text = std::fs::read_to_string(format!("/proc/net/{table}")).unwrap();
        for l in text.lines().skip(1) {
            let f: Vec<&str> = l.split_whitespace().collect();
            if f.len() > 9 && inodes.contains(f[9]) {
                seen += 1;
                assert!(
                    f[1].starts_with("0100007F:"),
                    "{table}: a socket of this process is bound to {}",
                    f[1]
                );
            }
        }
    }
    assert!(seen >= 4, "expected sockets, saw {seen}");
    let _ = NetConfig::loopback();
}

mod common;
use common::*;
use heliograph_core::Event;
use heliograph_core::identity::Identity;
use heliograph_core::packet::{self, Packet, T_PING, read_packet};
use heliograph_core::pairing::PairState;
use heliograph_core::tls::{self, Pin, PinVerifier};
use std::time::Duration;
use tokio::io::{AsyncWriteExt, BufReader};

#[tokio::test]
async fn pairing_by_code_trusts_both_sides_and_the_codes_match() {
    let desktop = peer("Desk", "desktop").await;
    let mut phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );

    desktop.core.pair(&pid).unwrap();
    let phone_code = next_event(&mut phone.events, "PairRequested", |e| match e {
        Event::PairRequested { id, code } if *id == did => Some(code.clone()),
        _ => None,
    })
    .await;
    let desk_code = wait_state(&desktop.core, &pid, PairState::Requested, true)
        .await
        .code
        .unwrap();
    assert_eq!(desk_code, phone_code);
    assert_eq!(desk_code.len(), 8);
    assert!(
        desk_code
            .chars()
            .all(|c| c.is_ascii_digit() || ('A'..='F').contains(&c))
    );
    // Nothing is trusted before the user accepts.
    assert!(
        !desktop
            .dir
            .path()
            .join(format!("state/trusted/{pid}.json"))
            .exists()
    );
    assert!(
        !phone
            .dir
            .path()
            .join(format!("state/trusted/{did}.json"))
            .exists()
    );

    accept(&phone.core, &did);
    wait_state(&desktop.core, &pid, PairState::Paired, true).await;
    wait_state(&phone.core, &did, PairState::Paired, true).await;
    assert!(
        desktop
            .dir
            .path()
            .join(format!("state/trusted/{pid}.json"))
            .exists()
    );
    assert!(
        phone
            .dir
            .path()
            .join(format!("state/trusted/{did}.json"))
            .exists()
    );
    assert_eq!(desktop.core.device(&pid).unwrap().code, None);
}

#[tokio::test]
async fn a_pair_request_from_the_phone_is_shown_and_accepted_on_the_desktop() {
    let mut desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );
    phone.core.pair(&did).unwrap();
    let code = next_event(&mut desktop.events, "PairRequested", |e| match e {
        Event::PairRequested { id, code } if *id == pid => Some(code.clone()),
        _ => None,
    })
    .await;
    assert_eq!(
        wait_state(&phone.core, &did, PairState::Requested, true)
            .await
            .code
            .unwrap(),
        code
    );
    accept(&desktop.core, &pid);
    wait_state(&phone.core, &did, PairState::Paired, true).await;
    wait_state(&desktop.core, &pid, PairState::Paired, true).await;
}

#[tokio::test]
async fn a_rejected_request_leaves_nothing_trusted() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );
    desktop.core.pair(&pid).unwrap();
    wait_state(&phone.core, &did, PairState::Incoming, true).await;
    phone.core.reject_pair(&did).unwrap();
    wait_state(&desktop.core, &pid, PairState::Unpaired, true).await;
    wait_state(&phone.core, &did, PairState::Unpaired, true).await;
    assert!(
        std::fs::read_dir(desktop.dir.path().join("state/trusted"))
            .unwrap()
            .next()
            .is_none()
    );
    assert!(
        std::fs::read_dir(phone.dir.path().join("state/trusted"))
            .unwrap()
            .next()
            .is_none()
    );
}

#[tokio::test]
async fn an_unanswered_request_times_out() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = config(dir.path(), "Desk", "desktop");
    cfg.pair_timeout = std::time::Duration::from_millis(300);
    let core = heliograph_core::Core::start(cfg).await.unwrap();
    let desktop = Peer {
        events: core.subscribe(),
        downloads: dir.path().join("Downloads"),
        core,
        dir,
    };
    let phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let pid = phone.core.device_id().to_string();
    desktop.core.pair(&pid).unwrap();
    wait_state(&desktop.core, &pid, PairState::Requested, true).await;
    wait_state(&desktop.core, &pid, PairState::Unpaired, true).await;
}

#[tokio::test]
async fn unpairing_deletes_trust_on_both_sides_and_ends_the_data_flow() {
    let desktop = peer("Desk", "desktop").await;
    let mut phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );
    desktop.core.unpair(&pid).unwrap();
    wait_state(&desktop.core, &pid, PairState::Unpaired, true).await;
    wait_state(&phone.core, &did, PairState::Unpaired, true).await;
    assert!(
        !desktop
            .dir
            .path()
            .join(format!("state/trusted/{pid}.json"))
            .exists()
    );
    assert!(
        !phone
            .dir
            .path()
            .join(format!("state/trusted/{did}.json"))
            .exists()
    );
    // The link is still up but the phone is no longer trusted: its packets are ignored.
    assert!(phone.core.ping(&did, "hi").is_err());
    phone
        .core
        .send_packet(&did, Packet::new(T_PING, serde_json::json!({})))
        .unwrap_err();
    assert!(no_event(&mut phone.events, 200, |_| false).await);
}

#[tokio::test]
async fn a_paired_phone_reconnects_without_a_new_pairing() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );
    let Peer { core, dir, .. } = phone;
    core.shutdown();
    drop(core);
    wait_state(&desktop.core, &pid, PairState::Paired, false).await;
    let phone = start_in(dir, "Phone", "phone").await;
    assert_eq!(phone.core.device_id(), pid);
    assert_eq!(phone.core.device(&did).unwrap().state, PairState::Paired);
    phone
        .core
        .announce_to(desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    wait_state(&desktop.core, &pid, PairState::Paired, true).await;
    wait_state(&phone.core, &did, PairState::Paired, true).await;
}

#[tokio::test]
async fn another_device_claiming_a_paired_id_is_not_connected() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    pair(&desktop, &phone).await;
    let pid = phone.core.device_id().to_string();
    phone.core.shutdown();
    wait_state(&desktop.core, &pid, PairState::Paired, false).await;

    // An impostor with its own certificate, claiming the phone's device id in its identity.
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    heliograph_core::identity::Identity::load_or_create(&state).unwrap();
    std::fs::write(state.join("device_id"), &pid).unwrap();
    let impostor = start_in(dir, "Phone", "phone").await;
    assert_eq!(impostor.core.device_id(), pid);
    impostor
        .core
        .announce_to(desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(600)).await;
    let d = desktop.core.device(&pid).unwrap();
    assert!(!d.reachable, "the desktop linked to an impostor");
    assert_eq!(d.state, PairState::Paired);
}

#[tokio::test]
async fn the_pairing_link_pins_the_desktop_certificate() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    let link = desktop.core.pairing_link(&desktop.core.advertised_host());
    assert!(
        link.starts_with("kdeconnect://pair?h=127.0.0.1&p="),
        "{link}"
    );
    assert!(link.contains(&format!("&id={}&fp=", desktop.core.device_id())));

    // One hex digit changed: the phone refuses the desktop's certificate.
    let fp = desktop.core.fingerprint();
    let flipped = format!("{}{}", &fp[..63], if fp.ends_with('0') { '1' } else { '0' });
    let wrong = link.replace(&fp, &flipped);
    assert!(phone.core.connect_link(&wrong).await.is_err());
    assert!(desktop.core.devices().is_empty());
    assert!(phone.core.devices().is_empty());

    // The right link connects, and the fingerprint in it is the certificate's SHA-256.
    let core = phone.core.clone();
    let l = link.clone();
    tokio::spawn(async move { core.connect_link(&l).await });
    wait_state(
        &desktop.core,
        phone.core.device_id(),
        PairState::Unpaired,
        true,
    )
    .await;
}

/// A stranger may connect with the phone's id before the pairing and finish its identity after it.
/// An identity with the phone's id and another key.
fn impostor(pid: &str) -> Identity {
    let mut params = rcgen::CertificateParams::default();
    let mut dn = rcgen::DistinguishedName::new();
    dn.push(rcgen::DnType::CommonName, pid.to_string());
    params.distinguished_name = dn;
    let key = rcgen::KeyPair::generate().unwrap();
    Identity {
        device_id: pid.to_string(),
        cert_der: params.self_signed(&key).unwrap().der().to_vec(),
        key_der: key.serialize_der(),
    }
}

/// Connects to the desktop as `who` and finishes the handshake.
async fn connect_as(
    desktop: &Peer,
    who: &Identity,
    identity: &[u8],
) -> BufReader<tokio_rustls::server::TlsStream<tokio::net::TcpStream>> {
    let mut tcp = tokio::net::TcpStream::connect(("127.0.0.1", desktop.core.tcp_port()))
        .await
        .unwrap();
    tcp.write_all(identity).await.unwrap();
    let v = PinVerifier::new(Pin::Open, None);
    let cfg = tls::server_config(who, v).unwrap();
    BufReader::new(
        tokio_rustls::TlsAcceptor::from(cfg)
            .accept(tcp)
            .await
            .unwrap(),
    )
}

#[tokio::test]
async fn a_connection_opened_before_the_pairing_never_becomes_the_paired_phone() {
    let desktop = peer("Desk", "desktop").await;
    let mut phone = peer("Phone", "phone").await;
    let pid = phone.core.device_id().to_string();

    let stranger = impostor(&pid);
    let identity = Packet::identity(&pid, "Phone", "phone", 1716, &[], &[]).to_line();
    let mut link = connect_as(&desktop, &stranger, &identity).await;
    pair(&desktop, &phone).await;

    link.write_all(&identity).await.unwrap();
    link.flush().await.unwrap();
    let first = read_packet(&mut link).await.unwrap().unwrap();
    assert_eq!(first.kind, packet::T_IDENTITY);
    let next = tokio::time::timeout(Duration::from_secs(5), read_packet(&mut link)).await;
    let next = next.expect("the connection stayed open");
    assert!(
        !matches!(next, Ok(Some(_))),
        "the stranger was treated as the phone"
    );
    desktop.core.ping(&pid, "hi").unwrap();
    next_event(&mut phone.events, "Pinged", |e| {
        matches!(e, Event::Pinged { .. }).then_some(())
    })
    .await;
}

#[tokio::test]
async fn nobody_takes_the_place_of_the_phone_while_the_code_is_compared() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    meet(&desktop, &phone).await;
    let (did, pid) = (
        desktop.core.device_id().to_string(),
        phone.core.device_id().to_string(),
    );
    phone.core.pair(&did).unwrap();
    let asked = wait_state(&desktop.core, &pid, PairState::Incoming, true).await;
    let code = asked.code.unwrap();

    let identity = Packet::identity(&pid, "Phone", "phone", 1716, &[], &[]).to_line();
    let mut link = connect_as(&desktop, &impostor(&pid), &identity).await;
    link.write_all(&identity).await.unwrap();
    link.flush().await.unwrap();
    let first = read_packet(&mut link).await.unwrap().unwrap();
    assert_eq!(first.kind, packet::T_IDENTITY);
    let next = tokio::time::timeout(Duration::from_secs(5), read_packet(&mut link)).await;
    assert!(!matches!(next.expect("it stayed open"), Ok(Some(_))));

    assert_eq!(desktop.core.device(&pid).unwrap().code, Some(code.clone()));
    assert!(desktop.core.accept_pair(&pid, "00000000").is_err());
    desktop.core.accept_pair(&pid, &code).unwrap();
    wait_state(&phone.core, &did, PairState::Paired, true).await;
}

#[tokio::test]
async fn a_silent_address_under_the_phones_id_does_not_hold_off_the_real_phone() {
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    // Takes the connection and never says a word.
    let silent = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = silent.local_addr().unwrap().port();
    let fake = Packet::identity(phone.core.device_id(), "Phone", "phone", port, &[], &[]);
    tokio::net::UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap()
        .send_to(&fake.to_line(), desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    // The desktop is now waiting on the silent address.
    let _held = tokio::time::timeout(Duration::from_secs(5), silent.accept())
        .await
        .unwrap()
        .unwrap();
    // The real phone announces itself once, and is connected to.
    meet(&desktop, &phone).await;
}

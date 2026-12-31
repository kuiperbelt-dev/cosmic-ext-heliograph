mod common;
use common::*;
use futures_util::StreamExt;
use heliograph_core::dbus::{BUS_NAME, INTERFACE, OBJECT_PATH, serve};
use heliograph_core::pairing::PairState;
use std::collections::HashMap;
use zbus::zvariant::OwnedValue;

async fn client(bus: &PrivateBus) -> zbus::Proxy<'static> {
    let conn = zbus::connection::Builder::address(bus.address.as_str())
        .unwrap()
        .build()
        .await
        .unwrap();
    zbus::Proxy::new(&conn, BUS_NAME, OBJECT_PATH, INTERFACE)
        .await
        .unwrap()
}

async fn devices(p: &zbus::Proxy<'_>) -> Vec<HashMap<String, OwnedValue>> {
    p.call("ListDevices", &()).await.unwrap()
}

fn s(m: &HashMap<String, OwnedValue>, k: &str) -> String {
    String::try_from(m[k].try_clone().unwrap()).unwrap()
}

#[tokio::test]
async fn the_window_can_list_pair_and_unpair_over_the_bus() {
    let bus = PrivateBus::start();
    let desktop = peer("Desk", "desktop").await;
    let mut phone = peer("Phone", "phone").await;
    let _conn = serve(desktop.core.clone(), Some(&bus.address))
        .await
        .unwrap();
    let api = client(&bus).await;

    assert_eq!(
        api.get_property::<String>("DeviceId").await.unwrap(),
        desktop.core.device_id()
    );
    assert_eq!(
        api.get_property::<String>("Fingerprint").await.unwrap(),
        desktop.core.fingerprint()
    );
    let link: String = api.call("PairingLink", &()).await.unwrap();
    assert_eq!(link, desktop.core.pairing_link("127.0.0.1"));
    assert!(devices(&api).await.is_empty());

    let mut changed = api.receive_signal("DevicesChanged").await.unwrap();
    let mut asked = api.receive_signal("PairRequested").await.unwrap();
    phone
        .core
        .announce_to(desktop.core.udp_addr().unwrap())
        .await
        .unwrap();
    let id = phone.core.device_id().to_string();
    wait_state(&desktop.core, &id, PairState::Unpaired, true).await;
    tokio::time::timeout(std::time::Duration::from_secs(5), changed.next())
        .await
        .unwrap()
        .unwrap();
    let list = devices(&api).await;
    assert_eq!(list.len(), 1);
    assert_eq!(
        (s(&list[0], "id"), s(&list[0], "name"), s(&list[0], "state")),
        (id.clone(), "Phone".into(), "unpaired".into())
    );
    assert_eq!(
        i32::try_from(list[0]["battery"].try_clone().unwrap()).unwrap(),
        -1
    );

    // The phone asks; the desktop's signal carries the code that its device list shows too.
    phone.core.pair(desktop.core.device_id()).unwrap();
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), asked.next())
        .await
        .unwrap()
        .unwrap();
    let (sig_id, code): (String, String) = msg.body().deserialize().unwrap();
    assert_eq!(sig_id, id);
    assert_eq!(code.len(), 8);
    assert_eq!(s(&devices(&api).await[0], "code"), code);
    let _: () = api
        .call("AcceptPair", &(id.as_str(), code.as_str()))
        .await
        .unwrap();
    wait_state(
        &phone.core,
        desktop.core.device_id(),
        PairState::Paired,
        true,
    )
    .await;
    phone
        .core
        .send_battery(desktop.core.device_id(), 64, true)
        .unwrap();
    let mut level = -1;
    for _ in 0..250 {
        level = i32::try_from(devices(&api).await[0]["battery"].try_clone().unwrap()).unwrap();
        if level == 64 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(level, 64);

    let _: () = api.call("Ping", &(id.as_str(), "hi")).await.unwrap();
    next_event(&mut phone.events, "ping", |e| {
        matches!(e, heliograph_core::Event::Pinged { message, .. } if message == "hi").then_some(())
    })
    .await;
    let _: () = api.call("Unpair", &(id.as_str(),)).await.unwrap();
    wait_state(
        &phone.core,
        desktop.core.device_id(),
        PairState::Unpaired,
        true,
    )
    .await;
    assert_eq!(s(&devices(&api).await[0], "state"), "unpaired");
}

#[tokio::test]
async fn files_and_clipboard_arrive_as_signals_and_errors_name_the_problem() {
    let bus = PrivateBus::start();
    let desktop = peer("Desk", "desktop").await;
    let phone = peer("Phone", "phone").await;
    let _conn = serve(desktop.core.clone(), Some(&bus.address))
        .await
        .unwrap();
    let api = client(&bus).await;
    pair(&desktop, &phone).await;
    let mut files = api.receive_signal("FileReceived").await.unwrap();
    let mut clips = api.receive_signal("ClipboardReceived").await.unwrap();
    let src = phone.dir.path().join("note.txt");
    std::fs::write(&src, b"hello").unwrap();
    phone
        .core
        .send_file(desktop.core.device_id(), &src)
        .await
        .unwrap();
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), files.next())
        .await
        .unwrap()
        .unwrap();
    let (_, path): (String, String) = msg.body().deserialize().unwrap();
    assert_eq!(std::fs::read(&path).unwrap(), b"hello");
    assert!(path.starts_with(desktop.downloads.to_str().unwrap()));
    phone
        .core
        .send_clipboard(desktop.core.device_id(), "copied")
        .unwrap();
    let msg = tokio::time::timeout(std::time::Duration::from_secs(5), clips.next())
        .await
        .unwrap()
        .unwrap();
    let (_, text): (String, String) = msg.body().deserialize().unwrap();
    assert_eq!(text, "copied");

    let e = api
        .call::<_, _, ()>("Ping", &("nosuchdevice", "x"))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("unknown device"), "{e}");
    let e = api
        .call::<_, _, ()>("ConnectAddress", &("8.8.8.8",))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("local network"), "{e}");
    let e = api
        .call::<_, _, ()>("ConnectAddress", &("phone.example",))
        .await
        .unwrap_err();
    assert!(e.to_string().contains("not an address"), "{e}");
}

#[tokio::test]
async fn a_second_daemon_cannot_take_the_name() {
    let bus = PrivateBus::start();
    let a = peer("A", "desktop").await;
    let b = peer("B", "desktop").await;
    let _first = serve(a.core.clone(), Some(&bus.address)).await.unwrap();
    assert!(serve(b.core.clone(), Some(&bus.address)).await.is_err());
}

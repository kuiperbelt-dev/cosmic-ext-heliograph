//! The phone's notifications, from a made-up phone on 127.0.0.1.

#[path = "common/rig.rs"]
mod rig;
#[path = "common/standin.rs"]
mod standin;

use heliograph_core::packet::{self, Packet};
use rig::Rig;
use serde_json::json;
use std::path::Path;
use std::time::Duration;

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for: {what}");
}

/// A rig whose phone has been asked for its notifications.
async fn asked() -> Rig {
    let rig = Rig::new(|_| {}).await;
    until("the request", || {
        let ctl = rig.phone.ctl.lock().unwrap();
        ctl.received
            .iter()
            .any(|p| p.kind == packet::T_NOTIFICATION_REQUEST)
    })
    .await;
    rig
}

fn message(rig: &Rig, key: &str, sender: &str, text: &str, reply: &str) {
    rig.phone.send(Packet::new(
        packet::T_NOTIFICATION,
        json!({
            "id": key, "appName": "Chat", "title": sender, "text": text,
            "requestReplyId": reply, "isClearable": true,
        }),
    ));
}

#[tokio::test]
async fn a_reply_is_sent_once_and_to_the_right_notification() {
    let rig = asked().await;
    message(&rig, "a", "Ada", "Lunch?", "reply-a");
    message(&rig, "b", "Ben", "Six o'clock?", "reply-b");
    until("both", || rig.core.notifications(rig.id()).len() == 2).await;
    let all = rig.core.notifications(rig.id());
    let ben = all.iter().find(|n| n.title == "Ben").unwrap().number;

    rig.core
        .reply_notification(rig.id(), ben, "Ben", "", "See you there")
        .unwrap();
    assert!(
        rig.core
            .reply_notification(rig.id(), ben, "Ben", "", "See you there")
            .is_err()
    );
    // The app shows it again, unchanged and then with the reply in it, under new names.
    message(&rig, "b", "Ben", "Six o'clock?", "reply-b2");
    message(&rig, "b", "Ben", "See you there", "reply-b3");
    until("the echo", || {
        rig.core
            .notification(rig.id(), ben)
            .is_some_and(|n| n.text == "See you there")
    })
    .await;
    assert!(
        rig.core
            .reply_notification(rig.id(), ben, "Ben", "", "See you there")
            .is_err()
    );
    // The app puts another conversation under Ada's key: what was written to Ada goes nowhere.
    let ada = all.iter().find(|n| n.title == "Ada").unwrap().number;
    message(&rig, "a", "Cy", "Who is in?", "reply-c");
    until("the other conversation", || {
        rig.core
            .notification(rig.id(), ada)
            .is_some_and(|n| n.title == "Cy")
    })
    .await;
    assert!(
        rig.core
            .reply_notification(rig.id(), ada, "Ada", "", "Yes")
            .is_err()
    );
    tokio::time::sleep(Duration::from_millis(200)).await;

    let ctl = rig.phone.ctl.lock().unwrap();
    let replies: Vec<_> = ctl
        .received
        .iter()
        .filter(|p| p.kind == packet::T_NOTIFICATION_REPLY)
        .map(|p| p.body.clone())
        .collect();
    assert_eq!(
        replies,
        [json!({"requestReplyId": "reply-b", "message": "See you there"})]
    );
}

fn holds(dir: &Path, what: &str) -> bool {
    std::fs::read_dir(dir).unwrap().any(|e| {
        let path = e.unwrap().path();
        if path.is_dir() {
            holds(&path, what)
        } else {
            let bytes = std::fs::read(path).unwrap_or_default();
            bytes.windows(what.len()).any(|w| w == what.as_bytes())
        }
    })
}

#[tokio::test]
async fn the_texts_of_notifications_are_not_written_to_disk() {
    let rig = asked().await;
    message(&rig, "key-zebra", "Quokka Sender", "the walrus code", "r-1");
    until("it", || rig.core.notifications(rig.id()).len() == 1).await;
    let number = rig.core.notifications(rig.id())[0].number;
    rig.core
        .reply_notification(rig.id(), number, "Quokka Sender", "", "a narwhal reply")
        .unwrap();
    rig.core
        .set_notification_app(rig.id(), "Chat", heliograph_core::Choice::List)
        .unwrap();
    rig.core.remove_notification(rig.id(), number).unwrap();
    let cleared = rig.core.cleared_notifications(rig.id());
    assert_eq!(cleared[0].text, "the walrus code");
    rig.core.shutdown();

    // The app's name and the choice are kept.
    assert!(holds(rig.dir.path(), "\"Chat\":\"list\""));
    for text in ["zebra", "Quokka", "walrus", "narwhal"] {
        assert!(!holds(rig.dir.path(), text), "{text} is on disk");
    }
}

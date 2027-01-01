//! Sending files and copied text to a made-up phone on 127.0.0.1.

#[path = "common/rig.rs"]
mod rig;
#[path = "common/standin.rs"]
mod standin;

use heliograph_core::clipboard::{Clipboard, ClipboardSwitches, Copied};
use heliograph_core::packet::{self, Packet};
use heliograph_core::{Core, Event, PhoneDelete};
use rig::{Rig, start_with};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;

type Changed = Box<dyn Fn(Copied) + Send>;

/// Stands for the desktop's clipboard: what the daemon puts there comes back as a change, as on
/// Wayland.
#[derive(Default)]
struct FakeClipboard {
    changed: Mutex<Option<Changed>>,
    set: Mutex<Vec<String>>,
}

impl std::fmt::Debug for FakeClipboard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FakeClipboard")
    }
}

impl FakeClipboard {
    fn copy(&self, text: &str, password: bool) {
        let changed = self.changed.lock().unwrap();
        changed.as_ref().expect("watched")(Copied {
            text: text.into(),
            password,
            initial: false,
        });
    }
}

impl Clipboard for FakeClipboard {
    fn check(&self) -> Result<(), &'static str> {
        Ok(())
    }

    fn set(&self, text: String) {
        self.set.lock().unwrap().push(text.clone());
        self.copy(&text, false);
    }

    fn set_picture(&self, _: Vec<u8>) {}

    fn watch(&self, changed: Box<dyn Fn(Copied) + Send>) {
        *self.changed.lock().unwrap() = Some(changed);
    }
}

async fn until(what: &str, mut f: impl FnMut() -> bool) {
    for _ in 0..500 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for: {what}");
}

async fn connected(rig: &Rig) {
    until("the link", || {
        rig.core.device(rig.id()).is_some_and(|d| d.reachable)
            && rig.phone.ctl.lock().unwrap().link.is_some()
    })
    .await;
}

async fn outcome(rig: &mut Rig) -> Result<(), String> {
    let wait = async {
        loop {
            match rig.events.recv().await.unwrap() {
                Event::FileSent { .. } => return Ok(()),
                Event::FileFailed { reason, .. } => return Err(reason),
                _ => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(30), wait)
        .await
        .expect("the transfer ends")
}

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    v.sort();
    v
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_file_on_the_phone_is_never_overwritten_or_left_half() {
    let mut rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    fs::write(download.join("lease.pdf"), b"the old one").unwrap();
    let source = rig.dir.path().join("Lease.pdf");
    let new: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    fs::write(&source, &new).unwrap();

    rig.core.send_file(rig.id(), &source).await.unwrap();
    assert_eq!(outcome(&mut rig).await, Ok(()));
    assert_eq!(names(&download), ["Lease (1).pdf", "lease.pdf"]);
    assert_eq!(
        fs::read(download.join("lease.pdf")).unwrap(),
        b"the old one"
    );
    assert_eq!(fs::read(download.join("Lease (1).pdf")).unwrap(), new);

    // The connection breaks in the middle: nothing gets the file's name.
    {
        let mut c = rig.phone.ctl.lock().unwrap();
        let served = c.served.load(std::sync::atomic::Ordering::SeqCst);
        c.cut_after = Some(served + 100_000);
    }
    rig.core.send_file(rig.id(), &source).await.unwrap();
    assert!(outcome(&mut rig).await.is_err());
    let left = names(&download);
    let visible: Vec<&String> = left.iter().filter(|n| !n.starts_with('.')).collect();
    assert_eq!(visible, ["Lease (1).pdf", "lease.pdf"]);

    // The next send also removes what the broken one could not.
    connected(&rig).await;
    rig.core.send_file(rig.id(), &source).await.unwrap();
    assert_eq!(outcome(&mut rig).await, Ok(()));
    assert_eq!(
        names(&download),
        ["Lease (1).pdf", "Lease (2).pdf", "lease.pdf"]
    );
    assert_eq!(
        rig.phone
            .ctl
            .lock()
            .unwrap()
            .writes
            .load(std::sync::atomic::Ordering::SeqCst),
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_arrives_whole_beside_one_of_the_same_name() {
    let mut rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    fs::create_dir(download.join("trip")).unwrap();
    fs::write(download.join("trip/notes.txt"), b"the phone's").unwrap();
    let source = rig.dir.path().join("Trip");
    fs::create_dir_all(source.join("day one/empty")).unwrap();
    fs::write(source.join("notes.txt"), b"ours").unwrap();
    fs::write(source.join("day one/a.jpg"), b"a picture").unwrap();
    std::os::unix::fs::symlink(rig.dir.path(), source.join("door")).unwrap();

    rig.core.send_file(rig.id(), &source).await.unwrap();
    assert_eq!(outcome(&mut rig).await, Ok(()));
    assert_eq!(names(&download), ["Trip (1)", "trip"]);
    assert_eq!(names(&download.join("trip")), ["notes.txt"]);
    assert_eq!(
        fs::read(download.join("trip/notes.txt")).unwrap(),
        b"the phone's"
    );
    let sent = download.join("Trip (1)");
    assert_eq!(names(&sent), ["day one", "notes.txt"]);
    assert_eq!(names(&sent.join("day one")), ["a.jpg", "empty"]);
    assert_eq!(fs::read(sent.join("notes.txt")).unwrap(), b"ours");
    assert_eq!(fs::read(sent.join("day one/a.jpg")).unwrap(), b"a picture");
    rig.untouched();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_folder_with_an_unreadable_file_arrives_once_without_it() {
    let mut rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    let source = rig.dir.path().join("Trip");
    fs::create_dir(&source).unwrap();
    for name in ["a.txt", "b.txt", "c.txt"] {
        fs::write(source.join(name), name).unwrap();
    }
    fs::set_permissions(source.join("b.txt"), fs::Permissions::from_mode(0o000)).unwrap();

    rig.core.send_file(rig.id(), &source).await.unwrap();
    assert_eq!(outcome(&mut rig).await, Ok(()));
    assert_eq!(names(&download), ["Trip"]);
    assert_eq!(names(&download.join("Trip")), ["a.txt", "c.txt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn on_an_unknown_network_the_phone_is_not_dialed() {
    let rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    rig.core.shutdown();
    let before = rig.phone.ctl.lock().unwrap().connections;

    // The same addresses behind another router.
    let (core, _events) = start_with(rig.dir.path(), "a-strangers-router", None).await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(rig.phone.ctl.lock().unwrap().connections, before);
    core.shutdown();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_copy_from_the_phone_never_overwrites_or_leaves_the_chosen_folder() {
    let mut rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    fs::write(download.join("lease.pdf"), b"the phone's").unwrap();
    fs::create_dir(download.join("album")).unwrap();
    fs::write(download.join("album/a.txt"), b"inside").unwrap();
    // What "album/../escape" would read, if the name were taken as it is: the size and time the
    // listing gives it, so that only the name stands in its way.
    fs::write(download.join("escape"), b"escape").unwrap();
    for name in ["escape", "album/a.txt"] {
        let f = fs::File::options().write(true).open(download.join(name));
        let then = std::time::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        f.unwrap().set_modified(then).unwrap();
    }
    rig.phone.ctl.lock().unwrap().hostile = vec!["../escape".into(), "..".into()];
    // Links at both names lead out of the chosen folder.
    let chosen = rig.dir.path().join("chosen");
    let outside = rig.dir.path().join("outside");
    fs::create_dir(&chosen).unwrap();
    fs::create_dir(&outside).unwrap();
    std::os::unix::fs::symlink(outside.join("target"), chosen.join("lease.pdf")).unwrap();
    std::os::unix::fs::symlink(&outside, chosen.join("album")).unwrap();

    let paths = ["lease.pdf", "album", "../Download/lease.pdf"]
        .map(|p| format!("{}/{p}", standin::DOWNLOAD));
    rig.core
        .copy_from_phone(rig.id(), paths.to_vec(), Some(&chosen), false)
        .unwrap();
    let wait = async {
        loop {
            if let Event::PhoneCopyFinished { copied, failed, .. } =
                rig.events.recv().await.unwrap()
            {
                return (copied, failed);
            }
        }
    };
    let done = tokio::time::timeout(Duration::from_secs(30), wait).await;
    // The hostile name and the path with `..` are what failed.
    assert_eq!(done.expect("the copy ends"), (2, 2));
    assert_eq!(
        names(&chosen),
        ["album", "album (1)", "lease (1).pdf", "lease.pdf"]
    );
    assert_eq!(names(&chosen.join("album (1)")), ["a.txt"]);
    assert_eq!(
        fs::read(chosen.join("lease (1).pdf")).unwrap(),
        b"the phone's"
    );
    assert!(names(&outside).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listing_cannot_leave_the_phones_storage() {
    let rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    fs::write(download.join("a.pdf"), b"a").unwrap();
    fs::write(download.join(".secret"), b"s").unwrap();
    let listed = rig
        .core
        .list_phone_folder(rig.id(), "", false)
        .await
        .unwrap();
    assert_eq!(listed.path, standin::DOWNLOAD);
    let shown: Vec<&str> = listed.items.iter().map(|i| i.name.as_str()).collect();
    assert_eq!(shown, ["a.pdf"]);
    for path in [
        "/",
        "/storage/emulated",
        "/storage/emulated/01",
        "/storage/emulated/0/..",
        "/storage/emulated/0/Download/../../..",
        "storage/emulated/0",
    ] {
        let refused = rig.core.list_phone_folder(rig.id(), path, false).await;
        assert_eq!(refused.unwrap_err().0, "outside", "{path}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renaming_onto_a_taken_name_leaves_both_files() {
    let rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    fs::write(download.join("a.txt"), b"one").unwrap();
    fs::write(download.join("b.txt"), b"two").unwrap();
    let a = format!("{}/a.txt", standin::DOWNLOAD);
    for name in ["b.txt", "B.TXT"] {
        let refused = rig.core.rename_on_phone(rig.id(), &a, name).await;
        assert_eq!(refused.unwrap_err().0, "exists", "{name}");
    }
    assert_eq!(names(&download), ["a.txt", "b.txt"]);
    assert_eq!(fs::read(download.join("a.txt")).unwrap(), b"one");
    assert_eq!(fs::read(download.join("b.txt")).unwrap(), b"two");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn deleting_takes_only_the_named_entries_and_follows_no_link() {
    let rig = Rig::new(|_| {}).await;
    connected(&rig).await;
    let download = rig.dir.path().join("phone-download");
    let outside = rig.dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("precious"), b"stays").unwrap();
    for name in ["gone.txt", "changed.txt", "unnamed.txt"] {
        fs::write(download.join(name), b"old").unwrap();
    }
    fs::create_dir(download.join("folder")).unwrap();
    fs::write(download.join("folder/inside.txt"), b"in").unwrap();
    std::os::unix::fs::symlink(&outside, download.join("folder/link")).unwrap();
    std::os::unix::fs::symlink(&outside, download.join("way")).unwrap();

    let listed = rig.core.list_phone_folder(rig.id(), "", false).await;
    let listed = listed.unwrap();
    let shown = |name: &str| {
        let item = listed.items.iter().find(|i| i.name == name).unwrap();
        PhoneDelete {
            path: format!("{}/{name}", standin::DOWNLOAD),
            size: item.size,
            phone_time: item.phone_time,
        }
    };
    fs::write(download.join("changed.txt"), b"new content").unwrap();

    // Without leave for its content, a folder stays whole.
    let done = rig
        .core
        .delete_from_phone(rig.id(), vec![shown("folder")], false)
        .await
        .unwrap();
    assert!(done.deleted.is_empty());
    assert_eq!(done.kept[0].1, "not-empty");

    let mut entries = vec![shown("gone.txt"), shown("changed.txt"), shown("folder")];
    let refused = [
        ("/storage/emulated/0", "protected"),
        ("/storage/emulated/0/Download", "protected"),
        ("/storage/emulated/0/dcim/camera", "protected"),
        ("/storage/emulated/0/Android/data/x", "protected"),
        ("/storage/emulated/0/Download/..", "outside"),
        ("/storage/emulated", "outside"),
        ("/storage/emulated/0/Download/way/precious", "outside"),
    ];
    entries.extend(refused.iter().map(|(path, _)| PhoneDelete {
        path: path.to_string(),
        ..shown("gone.txt")
    }));
    let done = rig.core.delete_from_phone(rig.id(), entries, true).await;
    let done = done.unwrap();
    let mut deleted = done.deleted.clone();
    deleted.sort();
    assert_eq!(
        deleted,
        ["folder", "folder/inside.txt", "folder/link", "gone.txt"]
            .map(|n| format!("{}/{n}", standin::DOWNLOAD))
    );
    let kept: Vec<(&str, &str)> = done
        .kept
        .iter()
        .map(|(p, why)| (p.as_str(), why.as_str()))
        .collect();
    let changed = format!("{}/changed.txt", standin::DOWNLOAD);
    let mut expected = vec![(changed.as_str(), "changed")];
    expected.extend(refused);
    assert_eq!(kept, expected);
    assert_eq!(names(&download), ["changed.txt", "unnamed.txt", "way"]);
    assert_eq!(names(&outside), ["precious"]);
}

/// The clipboard texts the phone was sent.
fn texts(rig: &Rig) -> Vec<String> {
    let c = rig.phone.ctl.lock().unwrap();
    c.received
        .iter()
        .filter(|p| p.kind == packet::T_CLIPBOARD)
        .map(|p| p.str_field("content").unwrap().to_string())
        .collect()
}

fn switches(core: &Core, id: &str, passwords: bool) {
    let s = ClipboardSwitches {
        send: true,
        receive: true,
        passwords,
        pictures: false,
    };
    core.set_clipboard_settings(id, s).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn copied_text_does_not_echo_and_passwords_stay() {
    let mut rig = Rig::new(|_| {}).await;
    rig.core.shutdown();
    let clipboard = Arc::new(FakeClipboard::default());
    (rig.core, rig.events) =
        start_with(rig.dir.path(), "home-router", Some(clipboard.clone())).await;
    // The first daemon's link is gone from the stand-in once the new one has said hello.
    rig.phone.ctl.lock().unwrap().link = None;
    connected(&rig).await;
    switches(&rig.core, rig.id(), false);

    rig.phone.send(Packet::new(
        packet::T_CLIPBOARD,
        serde_json::json!({"content": "from the phone"}),
    ));
    until("the clipboard here", || {
        *clipboard.set.lock().unwrap() == ["from the phone"]
    })
    .await;

    clipboard.copy("hunter2", true);
    clipboard.copy("from here", false);
    until("the copied text", || !texts(&rig).is_empty()).await;
    // Neither what came from the phone nor the password.
    assert_eq!(texts(&rig), ["from here"]);
    assert!(rig.core.history().is_empty());

    switches(&rig.core, rig.id(), true);
    clipboard.copy("correct horse", true);
    until("the allowed password", || texts(&rig).len() == 2).await;
    assert_eq!(texts(&rig)[1], "correct horse");
}

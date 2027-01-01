//! Picture copying against a made-up phone on 127.0.0.1, which the daemon connects to itself.

#[path = "common/standin.rs"]
mod standin;

#[path = "common/rig.rs"]
mod rig;

use heliograph_core::Event;
use rig::{Rig, start, trust};
use std::fs;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

/// 2024-03-15 12:00 UTC.
const MARCH_2024: u64 = 1_710_504_000;

/// Every file below `dir` but the hidden ones, as paths from it.
fn files(dir: &Path) -> Vec<String> {
    let mut found = vec![];
    let mut left = vec![dir.to_path_buf()];
    while let Some(d) = left.pop() {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            if e.path().is_dir() {
                left.push(e.path());
            } else if !e.file_name().to_string_lossy().starts_with('.') {
                let path = e.path();
                found.push(path.strip_prefix(dir).unwrap().display().to_string());
            }
        }
    }
    found.sort();
    found
}

fn names(dir: &Path) -> Vec<String> {
    files(dir)
        .iter()
        .map(|p| p.rsplit('/').next().unwrap().to_string())
        .collect()
}

fn bytes(len: usize, seed: u8) -> Vec<u8> {
    (0..len).map(|i| (i / 7 % 251) as u8 ^ seed).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn only_new_pictures_come_and_a_deleted_one_stays_deleted() {
    let mut rig = Rig::new(|_| {}).await;
    let march = SystemTime::UNIX_EPOCH + Duration::from_secs(MARCH_2024);
    rig.take("old.jpg", &bytes(1000, 1), march);
    assert!(!rig.core.picture_settings(rig.id()).unwrap().on);
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(files(rig.dir.path().join("Pictures").as_path()).is_empty());

    rig.turn_on().await;
    let taken = SystemTime::now();
    rig.take("new.jpg", &bytes(300_000, 2), taken);
    rig.until_checked("the new picture", |r, _| !files(&r.folder()).is_empty())
        .await;
    assert_eq!(names(&rig.folder()), ["new.jpg"]);
    let got = rig.folder().join(&files(&rig.folder())[0]);
    assert_eq!(fs::read(&got).unwrap(), bytes(300_000, 2));
    let secs = |t: SystemTime| t.duration_since(SystemTime::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(
        secs(fs::metadata(&got).unwrap().modified().unwrap()),
        secs(taken)
    );

    fs::remove_file(got).unwrap();
    rig.core.fetch_older_pictures(rig.id()).unwrap();
    rig.until_checked("the old picture", |r, _| {
        !r.core.picture_settings(r.id()).unwrap().older
    })
    .await;
    assert_eq!(files(&rig.folder()), ["2024/03/old.jpg"]);

    // Nor after a restart of the daemon.
    rig.core.shutdown();
    tokio::time::sleep(Duration::from_millis(500)).await;
    (rig.core, rig.events) = start(rig.dir.path()).await;
    rig.until_checked("a check", |_, e| e.is_empty()).await;
    rig.checked().await;
    assert_eq!(files(&rig.folder()), ["2024/03/old.jpg"]);
    rig.untouched();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_video_cut_halfway_resumes_and_arrives_equal() {
    const LEN: usize = 20 * 1024 * 1024;
    let mut rig = Rig::new(|_| {}).await;
    rig.turn_on().await;
    rig.phone.ctl.lock().unwrap().cut_after = Some(8 * 1024 * 1024);
    rig.take("v.mp4", &bytes(LEN, 3), SystemTime::now());
    rig.until_checked("the video", |r, _| names(&r.folder()) == ["v.mp4"])
        .await;
    let got = rig.folder().join(&files(&rig.folder())[0]);
    assert!(fs::read(got).unwrap() == bytes(LEN, 3), "content differs");
    let served = rig.phone.ctl.lock().unwrap().served.load(Ordering::SeqCst);
    assert!(served < (LEN + 4 * 1024 * 1024) as u64, "served {served}");
    rig.untouched();
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_written_while_the_folder_is_gone() {
    let mut rig = Rig::new(|_| {}).await;
    rig.turn_on().await;
    let away = rig.dir.path().join("unmounted");
    fs::rename(rig.folder(), &away).unwrap();
    // The empty mount point a drive leaves behind.
    fs::create_dir(rig.folder()).unwrap();
    rig.take("a.jpg", &bytes(5000, 4), SystemTime::now());
    rig.until_checked("the report", |_, e| e == "folder-missing")
        .await;
    rig.checked().await;
    assert_eq!(fs::read_dir(rig.folder()).unwrap().count(), 0);

    let nowhere = rig.dir.path().join("nowhere");
    assert!(
        rig.core
            .set_picture_folder(rig.id(), Some(&nowhere))
            .is_err()
    );
    assert!(!nowhere.exists());

    fs::remove_dir(rig.folder()).unwrap();
    fs::rename(&away, rig.folder()).unwrap();
    rig.until_checked("the picture", |r, _| names(&r.folder()) == ["a.jpg"])
        .await;
    rig.untouched();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_server_with_another_key_gets_no_password() {
    let mut rig = Rig::new(|p| p.sftp_key_pem = standin::new_identity().1).await;
    rig.take("a.jpg", &bytes(5000, 5), SystemTime::now());
    rig.core.set_picture_sync(rig.id(), true).unwrap();
    rig.until_checked("the refusal", |_, e| e == "wrong-host-key")
        .await;
    assert_eq!(
        rig.phone.ctl.lock().unwrap().logins.load(Ordering::SeqCst),
        0
    );
    assert!(files(&rig.folder()).is_empty());
}

#[tokio::test]
async fn two_phones_with_one_hostile_name_get_two_folders_inside_pictures() {
    let dir = tempfile::tempdir().unwrap();
    let ids = [standin::new_identity().0, standin::new_identity().0];
    for i in &ids {
        trust(dir.path(), &i.device_id, "../Pixel/..", &i.cert_der, None);
    }
    let (core, _events) = start(dir.path()).await;
    let folders = ids.map(|i| {
        core.set_picture_sync(&i.device_id, true).unwrap();
        core.picture_settings(&i.device_id).unwrap().folder
    });
    assert_eq!(folders[0], dir.path().join("Pictures/_Pixel_"));
    assert_eq!(folders[1], dir.path().join("Pictures/_Pixel_ (2)"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_on_both_sides_is_not_copied_again_either_way() {
    let mut rig = Rig::new(|p| p.ctl.lock().unwrap().camera_takes = true).await;
    let camera = rig.dir.path().join("camera");
    rig.turn_on().await;

    // From here to the phone, where another picture has the name.
    rig.take("trip.jpg", &bytes(1000, 1), SystemTime::now());
    rig.until_checked("the phone's own", |r, _| !files(&r.folder()).is_empty())
        .await;
    let sent = rig.dir.path().join("trip.jpg");
    fs::write(&sent, bytes(200_000, 2)).unwrap();
    rig.core.send_file(rig.id(), &sent).await.unwrap();
    rig.until_checked("the picture on the phone", |_, _| {
        camera.join("trip (1).jpg").exists()
    })
    .await;
    assert_eq!(
        fs::read(camera.join("trip (1).jpg")).unwrap(),
        bytes(200_000, 2)
    );
    for _ in 0..3 {
        rig.checked().await;
    }
    assert_eq!(names(&rig.folder()), ["trip.jpg"]);

    // A picture that came from the phone, dropped back on it.
    let ours = rig.folder().join(&files(&rig.folder())[0]);
    rig.core.send_file(rig.id(), &ours).await.unwrap();
    for _ in 0..3 {
        rig.checked().await;
    }
    assert_eq!(names(&camera), ["trip (1).jpg", "trip.jpg"]);

    // Renamed and dated anew here, it is still the one on the phone.
    let march = SystemTime::UNIX_EPOCH + Duration::from_secs(MARCH_2024);
    let renamed = rig.dir.path().join("lake.jpg");
    fs::write(&renamed, bytes(1000, 1)).unwrap();
    let date = |path: &Path| {
        let f = fs::File::options().write(true).open(path).unwrap();
        f.set_modified(march).unwrap();
    };
    date(&renamed);
    rig.core.send_file(rig.id(), &renamed).await.unwrap();
    for _ in 0..3 {
        rig.checked().await;
    }
    assert_eq!(names(&camera), ["trip (1).jpg", "trip.jpg"]);

    // Renamed and dated anew on the phone, it does not arrive again.
    fs::rename(camera.join("trip.jpg"), camera.join("holiday.jpg")).unwrap();
    date(&camera.join("holiday.jpg"));
    rig.core.fetch_older_pictures(rig.id()).unwrap();
    rig.until_checked("the renamed one", |r, _| {
        !r.core.picture_settings(r.id()).unwrap().older
    })
    .await;
    assert_eq!(files(&rig.folder()).len(), 1);
    assert_eq!(names(&rig.folder()), ["trip.jpg"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn older_pictures_come_again_into_a_folder_that_holds_none() {
    let mut rig = Rig::new(|_| {}).await;
    rig.turn_on().await;
    rig.take("a.jpg", &bytes(5000, 6), SystemTime::now());
    rig.until_checked("the picture", |r, _| !files(&r.folder()).is_empty())
        .await;

    let other = rig.dir.path().join("other");
    fs::create_dir(&other).unwrap();
    rig.core.set_picture_folder(rig.id(), Some(&other)).unwrap();
    rig.core.fetch_older_pictures(rig.id()).unwrap();
    rig.until_checked("the end of the fetch", |r, _| {
        !r.core.picture_settings(r.id()).unwrap().older
    })
    .await;
    assert_eq!(names(&other), ["a.jpg"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picture_sent_to_a_phone_that_has_it_still_arrives_here() {
    let mut rig = Rig::new(|p| p.ctl.lock().unwrap().camera_takes = true).await;
    let march = SystemTime::UNIX_EPOCH + Duration::from_secs(MARCH_2024);
    rig.take("old.jpg", &bytes(1000, 7), march);
    rig.turn_on().await;

    let copy = rig.dir.path().join("copy.jpg");
    fs::write(&copy, bytes(1000, 7)).unwrap();
    rig.core.send_file(rig.id(), &copy).await.unwrap();
    let sent = async { while !matches!(rig.events.recv().await, Ok(Event::FileSent { .. })) {} };
    tokio::time::timeout(Duration::from_secs(30), sent)
        .await
        .expect("never sent");

    rig.core.fetch_older_pictures(rig.id()).unwrap();
    rig.until_checked("the end of the fetch", |r, _| {
        !r.core.picture_settings(r.id()).unwrap().older
    })
    .await;
    assert_eq!(names(&rig.folder()), ["old.jpg"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_looked_at_is_fetched_again_once_it_changes() {
    let mut rig = Rig::new(|_| {}).await;
    // The phone connects, and the check says so.
    rig.turn_on().await;
    let remote = rig.dir.path().join("phone-download/note.txt");
    fs::write(&remote, "first").unwrap();
    let path = format!("{}/note.txt", standin::DOWNLOAD);

    let copy = rig.core.fetch_to_look(rig.id(), &path).await.unwrap();
    assert_eq!(fs::read_to_string(&copy).unwrap(), "first");
    assert!(fs::metadata(&copy).unwrap().permissions().readonly());
    assert_eq!(rig.core.fetch_to_look(rig.id(), &path).await.unwrap(), copy);
    assert_eq!(
        rig.phone.ctl.lock().unwrap().served.load(Ordering::SeqCst),
        5
    );

    fs::write(&remote, "second take").unwrap();
    let anew = rig.core.fetch_to_look(rig.id(), &path).await.unwrap();
    assert_eq!(fs::read_to_string(&anew).unwrap(), "second take");
    rig.untouched();
}

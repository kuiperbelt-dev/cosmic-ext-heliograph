//! The folder that shows a phone's storage, through a real mount: these need `/dev/fuse` and
//! `fusermount3`, and fail without them.

mod common;
#[path = "common/rig.rs"]
mod rig;
#[path = "common/standin.rs"]
mod standin;

use rig::Rig;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};
use tokio::process::Command;

const PHONE: &str = "storage/emulated/0";

/// A paired phone with `files` in its storage, connected, and its folder mounted.
async fn mounted(files: &[(&str, &[u8])]) -> (Rig, PathBuf) {
    let storage = tempfile::tempdir().unwrap().keep();
    for (name, bytes) in files {
        fs::write(storage.join(name), bytes).unwrap();
    }
    let rig = Rig::new(|phone| phone.ctl.lock().unwrap().storage = storage).await;
    common::wait_state(
        &rig.core,
        rig.id(),
        heliograph_core::pairing::PairState::Paired,
        true,
    )
    .await;
    let folder = rig.core.phone_folder(rig.id(), false).await.unwrap();
    assert!(is_mounted(&folder));
    (rig, folder)
}

fn is_mounted(folder: &Path) -> bool {
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
    // A space is written as its octal number.
    let folder = folder.to_str().unwrap().replace(' ', "\\040");
    mounts.contains(&format!(" {folder} "))
}

/// Copies with `cp`, and says how long it took to fail from `since`.
async fn copy_fails(from: PathBuf, to: PathBuf, since: Instant) -> Duration {
    let mut cp = Command::new("cp")
        .arg(from)
        .arg(to)
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let status = tokio::time::timeout(Duration::from_secs(30), cp.wait())
        .await
        .expect("the copying program hangs")
        .unwrap();
    assert!(!status.success(), "a part of the file passed for all of it");
    since.elapsed()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_phone_that_goes_or_falls_silent_ends_a_copy_with_an_error() {
    let big = vec![7; 6 << 20];
    // Gone in the middle: the link closes.
    let (rig, folder) = mounted(&[("big.bin", &big)]).await;
    rig.phone.ctl.lock().unwrap().read_delay = Duration::from_millis(200);
    let from = folder.join(PHONE).join("big.bin");
    let copy = tokio::spawn(copy_fails(from, rig.dir.path().join("one"), Instant::now()));
    common::until("the copy is under way", || {
        (rig.phone.ctl.lock().unwrap().served.load(Ordering::SeqCst) > 1 << 20).then_some(())
    })
    .await;
    let gone = Instant::now();
    rig.phone.stop();
    copy.await.unwrap();
    assert!(
        gone.elapsed() < Duration::from_secs(5),
        "{:?}",
        gone.elapsed()
    );
    rig.core.shutdown();
    assert!(!is_mounted(&folder));

    // Silent: the link stays, and nothing answers.
    let (rig, folder) = mounted(&[("big.bin", &big)]).await;
    rig.phone.ctl.lock().unwrap().read_delay = Duration::from_secs(600);
    let from = folder.join(PHONE).join("big.bin");
    let took = copy_fails(from, rig.dir.path().join("two"), Instant::now()).await;
    assert!(took < Duration::from_secs(20), "{took:?}");
    rig.core.shutdown();
    assert!(!is_mounted(&folder));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_folder_shows_only_the_storage_and_follows_no_link() {
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("secret"), b"not the phone's to give").unwrap();
    let (rig, folder) = mounted(&[("a.txt", b"hello")]).await;
    let storage = rig.phone.ctl.lock().unwrap().storage.clone();
    std::os::unix::fs::symlink(outside.path().join("secret"), storage.join("link")).unwrap();
    std::os::unix::fs::symlink(outside.path(), storage.join("door")).unwrap();

    let at = folder.clone();
    tokio::task::spawn_blocking(move || {
        let names = |dir: &str| {
            let mut names: Vec<String> = fs::read_dir(at.join(dir))
                .unwrap()
                .map(|e| e.unwrap().file_name().into_string().unwrap())
                .collect();
            names.sort();
            names
        };
        assert_eq!(fs::read(at.join(PHONE).join("a.txt")).unwrap(), b"hello");
        assert_eq!(names(""), ["storage"]);
        assert_eq!(names("storage"), ["emulated"]);
        assert_eq!(names(PHONE), ["a.txt"]);
        for no in ["link", "door", "door/secret"] {
            assert!(fs::read(at.join(PHONE).join(no)).is_err(), "{no}");
            assert!(
                fs::symlink_metadata(at.join(PHONE).join(no)).is_err(),
                "{no}"
            );
        }
        for no in ["etc", "storage/emulated/1", "storage/self"] {
            assert!(fs::symlink_metadata(at.join(no)).is_err(), "{no}");
        }
        assert!(fs::write(at.join(PHONE).join("new"), b"x").is_err());
    })
    .await
    .unwrap();
    rig.untouched();
    rig.core.shutdown();
    assert!(!is_mounted(&folder));
}

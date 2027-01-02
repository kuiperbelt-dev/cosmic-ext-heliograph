//! A made-up, already paired Android phone with pictures and files, for the window's demos. It
//! listens on 127.0.0.1, writes its own trust entry into the daemon's state folder before the
//! daemon starts, and announces itself to the daemon's UDP port.
//!
//! demo_phone --state-dir DIR --dir DIR --target 127.0.0.1:PORT [--name NAME] [--away NAME]
//!     [--refuse] [--big MB] [--slow] [--slow-changes] [--unposted]

// The stand-in is the tests' phone; the demo uses a part of it.
#[allow(dead_code)]
#[path = "../tests/common/standin.rs"]
mod standin;

use heliograph_core::packet::{self, Packet};
use md5::Digest;
use serde_json::json;
use standin::Standin;
use std::fs;
use std::io::Cursor;
use std::net::{SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The sky, the far ground and the near ground of each made-up view.
const SCENES: [[[u8; 3]; 4]; 6] = [
    [
        [143, 193, 221],
        [217, 232, 238],
        [93, 127, 86],
        [63, 94, 60],
    ],
    [
        [240, 168, 103],
        [247, 217, 168],
        [106, 74, 99],
        [60, 45, 70],
    ],
    [
        [169, 184, 196],
        [223, 229, 232],
        [123, 139, 147],
        [75, 89, 97],
    ],
    [
        [125, 180, 216],
        [243, 239, 224],
        [216, 192, 138],
        [184, 154, 94],
    ],
    [[38, 53, 79], [77, 95, 134], [28, 42, 51], [16, 26, 32]],
    [
        [183, 214, 163],
        [238, 245, 220],
        [111, 154, 79],
        [70, 107, 51],
    ],
];

fn picture(path: &Path, n: u32) {
    let [top, bottom, far, near] = SCENES[n as usize % SCENES.len()];
    // Pictures of every shape: upright, wide and square among the usual ones.
    let (w, h) = match n % 6 {
        2 => (600u32, 800u32),
        3 => (1200, 500),
        4 => (700, 700),
        _ => (800, 600),
    };
    let peak = 200.0 + f32::from((n * 97 % 300) as u16);
    let image = image::RgbImage::from_fn(w, h, |x, y| {
        let (fx, fy) = (x as f32, y as f32);
        let t = fy / h as f32;
        let at = (
            (peak + 160.0).min(w as f32 - 90.0),
            (h as f32 / 3.0).clamp(150.0, 270.0),
        );
        let sun = (fx - at.0).powi(2) + (fy - at.1).powi(2) < 55.0f32.powi(2);
        let ridge = 230.0 + (fx - peak).abs() * 0.7;
        let hill = 470.0 + (fx / 130.0 + n as f32).sin() * 45.0;
        image::Rgb(if fy > hill {
            near
        } else if fy > ridge.min(520.0) {
            far
        } else if sun {
            [250, 250, 245]
        } else {
            std::array::from_fn(|i| {
                (f32::from(top[i]) * (1.0 - t) + f32::from(bottom[i]) * t) as u8
            })
        })
    });
    // As a camera does, with a preview in the EXIF data. Every fifth picture is stored on its
    // side and says so.
    let turned = n % 5 == 1;
    let stored = if turned {
        image::imageops::rotate270(&image)
    } else {
        image
    };
    let (sw, sh) = stored.dimensions();
    let small = image::imageops::thumbnail(&stored, sw * 2 / 5, sh * 2 / 5);
    let jpeg = |image: &image::RgbImage| {
        let mut out = Cursor::new(Vec::new());
        image
            .write_to(&mut out, image::ImageFormat::Jpeg)
            .expect("a picture");
        out.into_inner()
    };
    let (whole, small) = (jpeg(&stored), jpeg(&small));
    let exif = exif_block(if turned { 6 } else { 1 }, &small);
    let mut file = vec![0xff, 0xd8, 0xff, 0xe1];
    file.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    file.extend(exif);
    file.extend(&whole[2..]);
    fs::write(path, file).expect("a picture");
}

/// An EXIF block with an orientation and a preview, as a camera writes it.
fn exif_block(orientation: u32, preview: &[u8]) -> Vec<u8> {
    let mut out = b"Exif\0\0MM\0*".to_vec();
    let long = |out: &mut Vec<u8>, v: u32| out.extend(v.to_be_bytes());
    // A tag, the type of its value (3 short, 4 long), a count of 1 and the value, which a short
    // one has at the left of its four bytes.
    let entry = |out: &mut Vec<u8>, tag: u16, kind: u16, value: u32| {
        out.extend(tag.to_be_bytes());
        out.extend(kind.to_be_bytes());
        long(out, 1);
        long(out, if kind == 3 { value << 16 } else { value });
    };
    long(&mut out, 8);
    // The first directory, at 8: the orientation.
    out.extend(1u16.to_be_bytes());
    entry(&mut out, 0x0112, 3, orientation);
    long(&mut out, 26);
    // The second, at 26: where the preview is, which follows it at 56.
    out.extend(2u16.to_be_bytes());
    entry(&mut out, 0x0201, 4, 56);
    entry(&mut out, 0x0202, 4, u32::try_from(preview.len()).unwrap());
    long(&mut out, 0);
    out.extend(preview);
    out
}

fn aged(path: &Path, minutes: u64) {
    let at = SystemTime::now() - Duration::from_secs(minutes * 60);
    fs::File::options()
        .write(true)
        .open(path)
        .and_then(|f| f.set_modified(at))
        .expect("a time");
}

fn sized(path: &Path, bytes: u64, minutes: u64) {
    fs::File::create(path)
        .and_then(|f| f.set_len(bytes))
        .expect("a file");
    aged(path, minutes);
}

/// The phone's storage: a camera folder with pictures and a video, and a Download folder.
fn fill(dir: &Path, big: u64) -> (PathBuf, PathBuf, PathBuf) {
    let storage = dir.join("storage");
    let (camera, download) = (storage.join("DCIM/Camera"), storage.join("Download"));
    fs::create_dir_all(&camera).unwrap();
    fs::create_dir_all(&download).unwrap();
    for folder in ["Documents", "Music", "Pictures"] {
        fs::create_dir_all(storage.join(folder)).unwrap();
    }
    for n in 0..12 {
        let path = camera.join(format!("IMG_{:04}.jpg", 1200 - n));
        picture(&path, n);
        aged(&path, 3 + u64::from(n) * 47);
    }
    sized(&camera.join("VID_1199.mp4"), 90_000, 100);

    let day = 24 * 60;
    sized(&download.join("Boarding pass.pdf"), 212_000, 30);
    sized(&download.join("Recipe scan.pdf"), 1_400_000, day);
    sized(&download.join("trail-map.gpx"), 88_000, 3 * day);
    sized(&download.join("Warranty dishwasher.pdf"), 640_000, 8 * day);
    sized(&download.join("podcast-114.mp3"), 41_200_000, 10 * day);
    sized(&download.join("Floor plan.png"), 2_100_000, 15 * day);
    sized(
        &download.join(
            "A very long file name that has to end in an ellipsis somewhere, version 3 final.txt",
        ),
        900,
        20 * day,
    );
    if big > 0 {
        sized(
            &download.join("Holiday video.mp4"),
            big * 1_000_000,
            16 * day,
        );
    }
    let share = download.join("Quick Share");
    fs::create_dir_all(&share).unwrap();
    sized(&share.join("Tickets.pdf"), 120_000, 2 * day);
    // The newest folder stands first in the list.
    let older = SystemTime::now() - Duration::from_secs(3600);
    for folder in ["Documents", "Music", "Pictures", "Download"] {
        fs::File::open(storage.join(folder))
            .and_then(|f| f.set_modified(older))
            .expect("a time");
    }
    (storage, camera, download)
}

/// A round badge, as an app's icon.
fn badge() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(96, 96, |x, y| {
        let (dx, dy) = (x as f32 - 48.0, y as f32 - 48.0);
        match (dx * dx + dy * dy).sqrt() {
            r if r < 14.0 => image::Rgba([255, 255, 255, 255]),
            r if r < 46.0 => image::Rgba([214, 122, 66, 255]),
            _ => image::Rgba([0, 0, 0, 0]),
        }
    });
    let mut png = Cursor::new(vec![]);
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("a picture");
    png.into_inner()
}

/// An envelope in white only, as most apps' icons are.
fn envelope() -> Vec<u8> {
    let image = image::RgbaImage::from_fn(96, 96, |x, y| {
        let inside = (8..88).contains(&x) && (20..76).contains(&y);
        let fold = 20 + 32 - (48 - x as i32).abs() * 32 / 40;
        let white = inside && (y as i32 - fold).abs() > 4;
        image::Rgba([255, 255, 255, if white { 255 } else { 0 }])
    });
    let mut png = Cursor::new(vec![]);
    image
        .write_to(&mut png, image::ImageFormat::Png)
        .expect("a picture");
    png.into_inner()
}

/// What the made-up phone shows: a message to reply to, one with an icon, a group and a silent one.
fn notifications() -> Vec<(serde_json::Value, Option<Vec<u8>>)> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a clock")
        .as_millis() as u64;
    let body = |id: &str, app: &str, title: &str, text: &str, minutes: u64| {
        json!({
            "id": id, "appName": app, "title": title, "text": text, "isClearable": true,
            "silent": true, "time": (now - minutes * 60_000).to_string(),
        })
    };
    let mut sam = body(
        "demo-1",
        "Messages",
        "Sam Rivera",
        "Are we still on for six?",
        4,
    );
    sam["requestReplyId"] = "reply-1".into();
    sam["conversation"] = json!([{"sender": "Sam Rivera", "content": "Are we still on for six?"}]);
    let mut door = body(
        "demo-2",
        "Doorbell",
        "Front door",
        "Somebody is at the door and has put down a parcel on the bench beside the gate",
        23,
    );
    let icon = badge();
    // The MD5 of the badge, which is how the app names an icon.
    door["payloadHash"] = format!("{:x}", md5::Md5::digest(&icon)).into();
    let mut crew = body(
        "demo-3",
        "Messages",
        "Trail crew",
        "Alex: bring the long saw",
        55,
    );
    crew["groupName"] = "Trail crew".into();
    crew["requestReplyId"] = "reply-3".into();
    // An app that leaves its long text empty: the ticker still has it.
    let mut mail = body("demo-4", "Mail", "Trail association", "", 90);
    mail["ticker"] = "Trail association: Minutes of June".into();
    let letter = envelope();
    mail["payloadHash"] = format!("{:x}", md5::Md5::digest(&letter)).into();
    let mail2 = body("demo-5", "Mail", "Alex Kim", "Photos from Sunday", 130);
    let mail3 = body(
        "demo-6",
        "Mail",
        "Library",
        "Two books are due on Friday",
        200,
    );
    let plan = body("demo-7", "Calendar", "Dentist", "Tomorrow at 9:30", 240);
    let plain = [mail2, mail3, plan].map(|n| (n, None));
    [
        (sam, None),
        (door, Some(icon)),
        (crew, None),
        (mail, Some(letter)),
    ]
    .into_iter()
    .chain(plain)
    .collect()
}

/// A new message that can be answered.
fn message(text: &str) -> serde_json::Value {
    let (title, text) = text.split_once('|').unwrap_or(("Alex Kim", text));
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .expect("a clock")
        .as_millis() as u64;
    json!({
        "id": format!("demo-{now}"), "appName": "Messages", "title": title, "text": text,
        "isClearable": true, "silent": false, "time": now.to_string(), "requestReplyId": "reply-9",
    })
}

/// The trust entry of a paired phone, as the daemon stores it.
fn trust(state: &Path, id: &str, name: &str, cert_der: &[u8], address: Option<SocketAddr>) {
    let trusted = state.join("trusted");
    fs::create_dir_all(&trusted).unwrap();
    let cert: String = cert_der.iter().map(|b| format!("{b:02x}")).collect();
    let mut entry = json!({"name": name, "device_type": "phone", "cert_hex": cert});
    if let Some(a) = address {
        entry["address"] = a.to_string().into();
    }
    fs::write(trusted.join(format!("{id}.json")), entry.to_string()).unwrap();
}

#[tokio::main]
async fn main() {
    let mut a = std::env::args().skip(1);
    let (mut state, mut dir, mut target) = (None, None, None);
    let (mut name, mut away) = ("Galaxy Z Flip".to_string(), None);
    let (mut refuse, mut slow, mut big) = (false, false, 0u64);
    let mut slow_changes = false;
    let mut unposted = false;
    let mut many = 0;
    while let Some(k) = a.next() {
        match k.as_str() {
            "--state-dir" => state = a.next().map(PathBuf::from),
            "--dir" => dir = a.next().map(PathBuf::from),
            "--target" => target = a.next().and_then(|t| t.parse::<SocketAddr>().ok()),
            "--name" => name = a.next().unwrap_or(name),
            "--away" => away = a.next(),
            "--refuse" => refuse = true,
            "--unposted" => unposted = true,
            "--many" => many = a.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            "--slow" => slow = true,
            "--slow-changes" => slow_changes = true,
            "--big" => big = a.next().and_then(|n| n.parse().ok()).unwrap_or(0),
            _ => panic!("unknown option {k}"),
        }
    }
    let state = state.expect("--state-dir");
    let dir = dir.expect("--dir");
    let target = target.expect("--target");
    assert!(
        target.ip().is_loopback(),
        "the demo phone stays on this computer"
    );

    let (storage, camera, download) = fill(&dir, big);
    let phone = Standin::new(camera);
    {
        let mut ctl = phone.ctl.lock().unwrap();
        ctl.name = name.clone();
        ctl.storage = storage;
        ctl.download = download;
        ctl.camera_takes = true;
        if !unposted {
            ctl.notifications = notifications();
            for n in 0..many {
                let text = format!("Message {n}|Number {n} of many");
                let mut more = message(&text);
                more["id"] = format!("many-{n}").into();
                more["appName"] = format!("App {}", n % 9).into();
                ctl.notifications.push((more, None));
            }
        }
        ctl.refuse = refuse;
        if slow {
            ctl.read_delay = Duration::from_millis(30);
        }
        if slow_changes {
            ctl.change_delay = Duration::from_millis(30);
        }
    }
    let port = phone.start(SocketAddr::from(([127, 0, 0, 1], 0))).await;
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let id = phone.identity.device_id.clone();
    trust(&state, &id, &name, &phone.identity.cert_der, Some(address));
    if let Some(away) = away {
        let (other, _) = standin::new_identity();
        trust(&state, &other.device_id, &away, &other.cert_der, None);
    }
    eprintln!("demo-phone: ready");

    let identity = Packet::identity(&id, &name, "phone", port, &[], &[]).to_line();
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    let mut greeted = 0;
    loop {
        let linked = phone
            .ctl
            .lock()
            .unwrap()
            .link
            .as_ref()
            .is_some_and(|l| !l.is_closed());
        if !linked {
            greeted = 0;
            let _ = udp.send_to(&identity, target);
        } else if greeted < 2 {
            greeted += 1;
            if greeted == 2 {
                phone.send(Packet::new(
                    packet::T_BATTERY,
                    json!({"currentCharge": 77, "isCharging": false, "thresholdEvent": 0}),
                ));
                phone.send(Packet::new(
                    "kdeconnect.share.request",
                    json!({"text": "Gate code for Saturday: 4071"}),
                ));
                phone.send(Packet::new(
                    "kdeconnect.share.request",
                    json!({"url": "https://example.org/trail-map"}),
                ));
            }
        }
        // A file named `allow` in the phone's folder gives it the permission to send notifications.
        let allow = dir.join("allow");
        if allow.exists() {
            let _ = fs::remove_file(&allow);
            phone.ctl.lock().unwrap().notifications = notifications();
        }
        // A file named `post` in the phone's folder is a message that arrives now.
        let post = dir.join("post");
        if let Ok(text) = fs::read_to_string(&post) {
            let _ = fs::remove_file(&post);
            phone.send(Packet::new("kdeconnect.notification", message(text.trim())));
        }
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
}

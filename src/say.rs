//! The sentences for the codes the daemon reports.

use crate::fl;
use crate::model::{self, Batch, Device, Status};

/// How a phone is doing, in the line under its name.
pub fn status(d: &Device) -> String {
    match model::status(d) {
        Status::Connected(Some(p)) => fl!("status-connected-battery", percent = p.to_string()),
        Status::Connected(None) => fl!("status-connected"),
        Status::Away => fl!("status-away"),
        Status::NotPaired => fl!("status-not-paired"),
        Status::Requested => fl!("status-requested"),
        Status::Incoming => fl!("status-incoming"),
    }
}

/// The phone does not share its files.
pub const REFUSED: &str = "phone-refused";

pub fn send(code: &str) -> String {
    match code {
        REFUSED => fl!("phone-refused"),
        "no-answer" => fl!("send-error-no-answer"),
        "wrong-host-key" => fl!("send-error-wrong-host-key"),
        "no-download-folder" => fl!("send-error-no-download-folder"),
        "denied" => fl!("send-error-denied"),
        "server" => fl!("send-error-server"),
        "source" => fl!("send-error-source"),
        "source-changed" => fl!("send-error-source-changed"),
        "too-many-names" => fl!("send-error-too-many-names"),
        "too-many" => fl!("send-error-too-many"),
        "canceled" => fl!("send-error-canceled"),
        "outside" => fl!("send-error-outside"),
        "no-folder" => fl!("send-error-no-folder"),
        _ => fl!("send-error-connection"),
    }
}

/// How a batch of files ended.
pub fn batch(b: &Batch) -> String {
    if b.canceled {
        fl!("send-error-canceled")
    } else if b.failed == 0 {
        match b.total {
            1 => fl!("sent", name = b.first.clone()),
            count => fl!("files-sent", count = count),
        }
    } else if b.sent == 0 {
        b.why.clone()
    } else {
        fl!("send-partly", sent = b.sent, failed = b.failed)
    }
}

pub fn phone_files(code: &str) -> String {
    phone_code(code).unwrap_or_else(|| other(code))
}

fn phone_code(code: &str) -> Option<String> {
    Some(match code {
        REFUSED => fl!("phone-refused"),
        "no-answer" => fl!("phone-files-error-no-answer"),
        "wrong-host-key" => fl!("phone-files-error-wrong-host-key"),
        "connection" => fl!("phone-files-error-connection"),
        "outside" => fl!("phone-files-error-outside"),
        "not-found" => fl!("phone-files-error-not-found"),
        "denied" => fl!("phone-files-error-denied"),
        "server" => fl!("phone-files-error-server"),
        "folder-missing" => fl!("phone-files-error-folder-missing"),
        "folder-denied" => fl!("phone-files-error-folder-denied"),
        "disk-full" => fl!("phone-files-error-disk-full"),
        "disk" => fl!("phone-files-error-disk"),
        "too-many" => fl!("phone-files-error-too-many"),
        "files-failed" => fl!("phone-files-error-files-failed"),
        "no-fuse" => fl!("phone-files-error-no-fuse"),
        "mount-failed" => fl!("phone-files-error-mount-failed"),
        "canceled" => fl!("phone-files-error-canceled"),
        "protected" => fl!("phone-files-error-protected"),
        "changed" => fl!("phone-files-error-changed"),
        "not-empty" => fl!("phone-files-error-not-empty"),
        "bad-name" => fl!("phone-files-error-bad-name"),
        "exists" => fl!("phone-files-error-exists"),
        _ => return None,
    })
}

/// What the daemon refuses in words of its own.
pub fn other(reason: &str) -> String {
    if let Some(sentence) = phone_code(reason) {
        return sentence;
    }
    match reason {
        "device is not connected" | "link closed" => fl!("not-connected"),
        "not a file" => fl!("send-error-not-a-file"),
        "bad file name" => fl!("phone-files-error-bad-name"),
        "the phone cannot receive files from this computer" => fl!("send-error-cannot-receive"),
        "pairing changed" => fl!("pairing-changed"),
        "not an address" => fl!("address-bad"),
        "not on the local network" | "address is not on the local network" => {
            fl!("address-outside")
        }
        "cannot write to that folder" => fl!("phone-files-error-folder-denied"),
        _ => {
            cosmic_ext_log::error!("call-failed", "The daemon could not do what was asked");
            cosmic_ext_log::debug!("call-failed", "Its reason: {reason}");
            fl!("call-failed")
        }
    }
}

/// Why a notification could not be answered or cleared.
pub fn note(reason: &str) -> String {
    match reason {
        "notification-gone" => fl!("notification-error-gone"),
        "not-clearable" => fl!("notification-error-not-clearable"),
        "no-reply" => fl!("notification-error-no-reply"),
        "already-answered" => fl!("notification-error-answered"),
        "changed" => fl!("reply-other-conversation"),
        "reply-empty" => fl!("notification-error-empty"),
        "reply-too-long" => fl!("notification-error-long"),
        _ => other(reason),
    }
}

/// Whether a picture check's error lasts until the person does something. The rest ends by itself
/// when the phone is back.
pub fn stops_pictures(code: &str) -> bool {
    matches!(
        code,
        "folder-missing" | "folder-denied" | "disk-full" | "disk" | "record" | REFUSED
    )
}

pub fn pictures(code: &str) -> String {
    match code {
        "folder-missing" => fl!("pictures-error-folder-missing"),
        "folder-denied" => fl!("pictures-error-folder-denied"),
        "disk-full" => fl!("pictures-error-disk-full"),
        "disk" => fl!("pictures-error-disk"),
        "record" => fl!("pictures-error-record"),
        REFUSED => fl!("phone-refused"),
        "no-answer" => fl!("pictures-error-no-answer"),
        "wrong-host-key" => fl!("pictures-error-wrong-host-key"),
        "connection" => fl!("pictures-error-connection"),
        _ => fl!("pictures-error-files-failed"),
    }
}

pub fn clipboard(code: &str) -> String {
    match code {
        "no-display" => fl!("clipboard-error-no-display"),
        _ => fl!("clipboard-error-no-data-control"),
    }
}

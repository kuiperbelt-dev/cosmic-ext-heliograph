//! Heliograph core: the KDE Connect protocol, pairing and the daemon's state, without a UI.

mod browse;
pub use browse::deletable;
pub mod clipboard;
mod core;
pub mod dbus;
mod dial;
pub mod exif;
mod find;
mod history;
pub mod identity;
mod link;
mod look;
mod net;
mod notifications;
pub mod packet;
pub mod pairing;
pub mod pairlink;
mod phonefs;
mod photos;
mod pictures;
mod preview;
mod send;
mod send_folder;
mod sftp;
pub mod share;
mod store;
pub mod tls;
mod transfer;
pub mod trust;

pub use crate::browse::{Deleted, PhoneDelete, PhoneFolder, PhoneItem};
pub use crate::core::{Config, Core, CoreError, DeviceInfo, Event, NetConfig, Reconnect};
pub use crate::find::Network;
pub use crate::history::HistoryEntry;
pub use crate::notifications::{Choice, Notification, NotificationSettings};
pub use crate::photos::{PictureSettings, PictureStatus, PictureTimes};
pub use crate::send::TransferInfo;

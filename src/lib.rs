//! Heliograph: a phone connection app for the COSMIC desktop, over the KDE Connect protocol.

pub mod actions;
pub mod app;
pub mod applet;
pub mod client;
pub mod daemon;
pub mod files;
pub mod fl;
pub mod format;
pub mod gallery;
pub mod keys;
pub mod model;
pub mod notes;
pub mod notify;
pub mod panel;
pub mod paths;
pub mod prefs;
pub mod previews;
pub mod say;
pub mod send;
pub mod thumbnails;
pub mod ui;
pub mod viewer;

/// The name shown to people. It also appears in the .desktop and metainfo files in `res/`.
pub const APP_NAME: &str = "Heliograph";

/// The application id, also the D-Bus name of the single running window. libcosmic turns the id
/// into an object path by replacing dots with slashes and does not replace hyphens, so the id
/// uses underscores.
pub const APP_ID: &str = "dev.kuiperbelt.Heliograph";

/// The panel icon's own id: the name of its desktop file and in the panel's lists.
pub const APPLET_ID: &str = "dev.kuiperbelt.Heliograph.Applet";

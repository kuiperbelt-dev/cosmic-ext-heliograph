//! What the window reopens with: the page that was open and its size. Everything else comes from
//! the daemon.

use crate::files::Sort;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Prefs {
    /// The phone whose page was open; empty for the Add page.
    pub phone: String,
    /// The Files view was open.
    pub files: bool,
    /// The folder last shown of each phone.
    pub folders: std::collections::HashMap<String, String>,
    /// The order of the phone's files.
    pub sort: Sort,
    /// What was chosen for folders that hold mostly pictures, which start as a grid.
    pub pictures_as_list: bool,
    /// What was chosen for the other folders, which start as a list.
    pub others_as_grid: bool,
    pub width: f32,
    pub height: f32,
}

fn file() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| home.map(|h| h.join(".local/state")))
        .map(|d| d.join("cosmic-ext-heliograph/window.json"))
}

impl Prefs {
    /// Whether a folder of this kind is shown as a grid.
    pub fn grid(&self, pictures: bool) -> bool {
        if pictures {
            !self.pictures_as_list
        } else {
            self.others_as_grid
        }
    }

    pub fn set_grid(&mut self, pictures: bool, grid: bool) {
        if pictures {
            self.pictures_as_list = !grid;
        } else {
            self.others_as_grid = grid;
        }
    }

    pub fn load() -> Prefs {
        file()
            .and_then(|f| std::fs::read(f).ok())
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(file) = file() else { return };
        let result = file
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&file, serde_json::to_vec(self)?));
        if let Err(e) = result {
            cosmic_ext_log::warning!(
                "state-unsaved",
                "The window's size and page could not be saved: {}",
                e.kind()
            );
        }
    }
}

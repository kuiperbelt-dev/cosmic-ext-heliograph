//! Sizes and times as the window writes them.

use chrono::{DateTime, Datelike, Local, NaiveDate, TimeZone};
use std::path::Path;

use crate::fl;

/// "180 KB", "2.4 MB", "11 MB": three figures at most.
pub fn size(bytes: u64) -> String {
    let units = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < units.len() {
        value /= 1000.0;
        unit += 1;
    }
    if unit > 0 && value < 9.95 {
        format!("{value:.1} {}", units[unit])
    } else {
        let value = if bytes == 0 {
            0.0
        } else {
            value.round().max(1.0)
        };
        format!("{value} {}", units[unit])
    }
}

/// Whether the desktop's panel clock counts to 24.
pub fn military_time() -> bool {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| Path::new(&h).join(".config")));
    config.is_some_and(|c| {
        let file = c.join("cosmic/com.system76.CosmicAppletTime/v1/military_time");
        std::fs::read_to_string(file).is_ok_and(|s| s.trim() == "true")
    })
}

/// A moment in this computer's time zone.
#[derive(Debug, Clone, Copy)]
pub struct When {
    date: NaiveDate,
    at: DateTime<Local>,
    days: i32,
    this_year: bool,
}

pub fn when(ms: i64) -> Option<When> {
    let at = Local.timestamp_millis_opt(ms).single()?;
    let now = Local::now();
    Some(When {
        date: at.date_naive(),
        at,
        days: now.date_naive().num_days_from_ce() - at.date_naive().num_days_from_ce(),
        this_year: at.year() == now.year(),
    })
}

impl When {
    pub fn days_ago(&self) -> i32 {
        self.days
    }

    pub fn clock(&self, military: bool) -> String {
        let form = if military { "%H:%M" } else { "%-I:%M %p" };
        self.at.format(form).to_string()
    }

    /// "Dec 14", with the year when it is not this one.
    pub fn date(&self) -> String {
        let form = if self.this_year {
            "%b %-d"
        } else {
            "%b %-d, %Y"
        };
        self.date.format(form).to_string()
    }

    /// The date column of a list: "Today, 09:12", "Yesterday", "Dec 14".
    pub fn column(&self, military: bool) -> String {
        match self.days {
            ..=0 => fl!("when-today", time = self.clock(military)),
            1 => fl!("when-yesterday"),
            _ => self.date(),
        }
    }

    /// The time in "From the phone, 14:20": the time today, else the day.
    pub fn short(&self, military: bool) -> String {
        match self.days {
            ..=0 => self.clock(military),
            1 => fl!("when-yesterday"),
            _ => self.date(),
        }
    }
}

/// A folder as a person reads it: below the home folder without the way there.
pub fn folder(path: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match path.strip_prefix(&home).and_then(|p| p.strip_prefix('/')) {
        Some(rest) if !home.is_empty() => rest.to_string(),
        _ => path.to_string(),
    }
}

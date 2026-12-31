//! The applet's place in COSMIC's panel: whether it is in the lists, and adding or taking out its own name. COSMIC
//! Settings writes the same lists, so they are read right before writing and checked afterwards.

use std::io;

use cosmic::cosmic_config::{Config, ConfigGet, ConfigSet};

use crate::APPLET_ID;

const BARS: [&str; 2] = [
    "com.system76.CosmicPanel.Panel",
    "com.system76.CosmicPanel.Dock",
];

/// The two sides of a bar, then its middle, as the panel stores them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lists {
    pub wings: Option<(Vec<String>, Vec<String>)>,
    pub center: Option<Vec<String>>,
}

impl Lists {
    pub fn has(&self) -> bool {
        let wings = self.wings.iter().flat_map(|(a, b)| a.iter().chain(b));
        wings
            .chain(self.center.iter().flatten())
            .any(|n| n == APPLET_ID)
    }

    /// With the applet at the start of the right side, where status icons are. A bar without sides gets it in the
    /// middle. `None` when there is nothing to change.
    pub fn with(&self) -> Option<Lists> {
        if self.has() {
            return None;
        }
        let mut new = self.clone();
        match &mut new.wings {
            Some((_, end)) => end.insert(0, APPLET_ID.to_owned()),
            None => new.center.as_mut()?.push(APPLET_ID.to_owned()),
        }
        Some(new)
    }

    /// Without the applet. `None` when it is not there.
    pub fn without(&self) -> Option<Lists> {
        if !self.has() {
            return None;
        }
        let ours = |n: &String| n != APPLET_ID;
        let mut new = self.clone();
        if let Some((start, end)) = &mut new.wings {
            start.retain(ours);
            end.retain(ours);
        }
        if let Some(center) = &mut new.center {
            center.retain(ours);
        }
        Some(new)
    }
}

fn config(bar: &str) -> io::Result<Config> {
    Config::new(bar, 1).map_err(io::Error::other)
}

fn read(config: &Config) -> io::Result<Lists> {
    let lists = Lists {
        wings: config
            .get::<Option<(Vec<String>, Vec<String>)>>("plugins_wings")
            .map_err(io::Error::other)?,
        center: config
            .get::<Option<Vec<String>>>("plugins_center")
            .map_err(io::Error::other)?,
    };
    Ok(lists)
}

fn write(config: &Config, old: &Lists, new: &Lists) -> io::Result<()> {
    if old.wings != new.wings {
        config
            .set("plugins_wings", new.wings.clone())
            .map_err(io::Error::other)?;
    }
    if old.center != new.center {
        config
            .set("plugins_center", new.center.clone())
            .map_err(io::Error::other)?;
    }
    Ok(())
}

/// Whether the applet is on the panel or the dock. `None` when their lists cannot be read; nothing is written then.
pub fn shown() -> Option<bool> {
    let panel = read(&config(BARS[0]).ok()?).ok()?;
    let dock = config(BARS[1]).and_then(|c| read(&c)).unwrap_or_default();
    Some(panel.has() || dock.has())
}

/// Adds the applet to the panel, or takes it out of panel and dock. Changes nothing else.
pub fn show(on: bool) -> io::Result<()> {
    let bars: &[&str] = if on { &BARS[..1] } else { &BARS[..] };
    if on && shown() == Some(true) {
        return Ok(());
    }
    for (n, bar) in bars.iter().enumerate() {
        let config = config(bar)?;
        let old = match read(&config) {
            Ok(lists) => lists,
            // Without a dock there is nothing to take out.
            Err(_) if n > 0 => continue,
            Err(e) => return Err(e),
        };
        let Some(new) = (if on { old.with() } else { old.without() }) else {
            continue;
        };
        write(&config, &old, &new)?;
        if read(&config)? != new {
            return Err(io::Error::other("the panel's list changed while writing"));
        }
    }
    if shown() == Some(on) {
        Ok(())
    } else {
        Err(io::Error::other("the panel's list cannot take the applet"))
    }
}

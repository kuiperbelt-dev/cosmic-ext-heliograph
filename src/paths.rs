//! Where the daemon keeps its files and which folder it downloads into.

use std::path::PathBuf;

fn home() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// `$XDG_CONFIG_HOME/cosmic-ext-heliograph`, else `~/.config/cosmic-ext-heliograph`. Never a
/// folder of another program.
pub fn state_dir() -> PathBuf {
    config_dir().join("cosmic-ext-heliograph")
}

fn config_dir() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".config"))
}

/// `$XDG_CACHE_HOME/cosmic-ext-heliograph/preview`, else below `~/.cache`: the copies of a
/// phone's files that are only to look at.
pub fn preview_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".cache"))
        .join("cosmic-ext-heliograph/preview")
}

/// `$XDG_RUNTIME_DIR/cosmic-ext-heliograph`, when there is one: where the folders that show a
/// phone's storage are mounted.
pub fn mount_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .map(|p| p.join("cosmic-ext-heliograph"))
}

/// The folders of installed programs' data, the person's own first.
pub fn data_dirs() -> Vec<PathBuf> {
    let own = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .unwrap_or_else(|| home().join(".local/share"));
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    std::iter::once(own)
        .chain(std::env::split_paths(&system))
        .collect()
}

pub fn download_dir() -> PathBuf {
    own_folder("XDG_DOWNLOAD_DIR", "Downloads")
}

pub fn pictures_dir() -> PathBuf {
    own_folder("XDG_PICTURES_DIR", "Pictures")
}

/// The person's folder that `user-dirs.dirs` names, else the one with this name in the home.
fn own_folder(key: &str, name: &str) -> PathBuf {
    std::fs::read_to_string(config_dir().join("user-dirs.dirs"))
        .ok()
        .and_then(|s| user_dir(&s, key, &home()))
        .unwrap_or_else(|| home().join(name))
}

/// One entry of `user-dirs.dirs`: an absolute path, or one below `$HOME`. The home folder itself
/// stands for "none".
fn user_dir(file: &str, key: &str, home: &std::path::Path) -> Option<PathBuf> {
    let value = file.lines().rev().find_map(|l| {
        let v = l.trim().strip_prefix(key)?.trim_start().strip_prefix('=')?;
        v.trim().strip_prefix('"')?.strip_suffix('"')
    })?;
    let path = match value.strip_prefix("$HOME/") {
        Some(rest) => home.join(rest),
        None => PathBuf::from(value),
    };
    (path.is_absolute() && path != home).then_some(path)
}

/// This computer's name for other devices to show.
pub fn computer_name() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "COSMIC computer".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_follow_the_environment_of_the_process() {
        // Only this test touches these variables.
        let d = tempfile::tempdir().unwrap();
        unsafe {
            std::env::set_var("HOME", d.path());
            std::env::set_var("XDG_CONFIG_HOME", d.path().join("cfg"));
        }
        assert_eq!(state_dir(), d.path().join("cfg/cosmic-ext-heliograph"));
        assert_eq!(download_dir(), d.path().join("Downloads"));
        unsafe { std::env::set_var("XDG_CONFIG_HOME", "relative") };
        assert_eq!(state_dir(), d.path().join(".config/cosmic-ext-heliograph"));
    }
}

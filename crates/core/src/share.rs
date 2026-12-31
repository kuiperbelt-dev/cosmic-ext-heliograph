//! Files and texts from a phone: name checks, unfinished files, links.

use std::fs;
use std::path::Path;
use std::time::Duration;

/// The longest text or link sent either way, in bytes. Android's clipboard cannot carry much more.
pub const MAX_TEXT: usize = 256 * 1024;

/// Whether `s` is one web address and nothing else. Only http and https count.
pub fn is_link(s: &str) -> bool {
    let rest = ["http://", "https://"].iter().find_map(|scheme| {
        s.get(..scheme.len())
            .filter(|head| head.eq_ignore_ascii_case(scheme))
            .map(|_| &s[scheme.len()..])
    });
    rest.is_some_and(|r| !r.is_empty() && !r.chars().any(|c| c.is_whitespace() || c.is_control()))
}

/// The web address in a shared text, such as "Look at this https://…": the only one there is, without
/// the punctuation after it.
pub fn link_in(s: &str) -> Option<&str> {
    let mut links = s
        .split_whitespace()
        .map(|w| w.trim_end_matches(['.', ',', ';', ')', '!', '"']))
        .filter(|w| is_link(w));
    links.next().filter(|_| links.next().is_none())
}

/// The file name a phone sent, or `None` if it is not a plain name: empty, `.` or `..`, a path
/// separator, a NUL or other control character, or over 255 bytes.
pub fn plain_file_name(name: &str) -> Option<&str> {
    let bad = name.is_empty()
        || name == "."
        || name == ".."
        || name.len() > 255
        || name
            .chars()
            .any(|c| c == '/' || c == '\\' || c.is_control());
    (!bad).then_some(name)
}

/// `name`, or for `n` above 0 "name (n).ext".
pub(crate) fn numbered(name: &str, n: u32) -> String {
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name, ""),
    };
    if n == 0 {
        name.to_string()
    } else {
        format!("{stem} ({n}){ext}")
    }
}

/// The numbers a name is tried with where the second of its kind is "name (2).ext".
pub(crate) fn numbers() -> impl Iterator<Item = u32> {
    std::iter::once(0).chain(2..1000)
}

/// The hidden name a file has while it arrives.
pub(crate) fn part_name() -> String {
    format!(".heliograph-{}.part", uuid::Uuid::new_v4().simple())
}

/// Deletes the unfinished files that a stopped daemon left in `dir`: names as `part_name` makes them,
/// untouched for a day.
pub(crate) fn clear_parts(dir: &Path) {
    let ours = |name: &str| {
        name.strip_prefix(".heliograph-")
            .and_then(|n| n.strip_suffix(".part"))
            .is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let old = entry.metadata().is_ok_and(|m| {
            m.is_file()
                && m.modified()
                    .is_ok_and(|t| t.elapsed().is_ok_and(|e| e > Duration::from_secs(86400)))
        });
        if old && entry.file_name().to_str().is_some_and(ours) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_that_are_paths_are_refused() {
        for bad in [
            "",
            ".",
            "..",
            "a/b",
            "../x",
            "/etc/passwd",
            "a\\b",
            "a\0b",
            "a\nb",
        ] {
            assert!(plain_file_name(bad).is_none(), "{bad:?}");
        }
        assert!(plain_file_name(&"x".repeat(256)).is_none());
        assert_eq!(plain_file_name("photo 1.jpg"), Some("photo 1.jpg"));
        assert_eq!(plain_file_name(".bashrc"), Some(".bashrc"));
    }

    #[test]
    fn only_our_own_old_unfinished_files_are_cleared() {
        let d = tempfile::tempdir().unwrap();
        let file = |name: &str, days: u64| {
            let f = fs::File::create(d.path().join(name)).unwrap();
            f.set_modified(std::time::SystemTime::now() - Duration::from_secs(days * 86400))
                .unwrap();
        };
        let id = "0123456789abcdef0123456789abcdef";
        file(&format!(".heliograph-{id}.part"), 2);
        file(&format!(".heliograph-{}.part", id.replace('0', "9")), 0);
        file(".heliograph-notes.part", 2);
        file("holiday.mp4", 2);
        clear_parts(d.path());
        let mut left: Vec<_> = fs::read_dir(d.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        left.sort();
        assert_eq!(
            left,
            [
                ".heliograph-9123456789abcdef9123456789abcdef.part",
                ".heliograph-notes.part",
                "holiday.mp4"
            ]
        );
    }
}

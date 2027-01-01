//! The phone's files as the window holds them: the folder shown, what is selected, and where the
//! keyboard is.

use crate::model::PhoneEntry;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::{BTreeSet, HashSet};
use std::time::{Duration, Instant};
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Column {
    Name,
    Size,
    #[default]
    Changed,
}

/// How the list is ordered. A column starts with A to Z, the largest or the newest; `reverse`
/// turns that around. Folders always stand before files.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sort {
    pub column: Column,
    pub reverse: bool,
}

impl Sort {
    /// What a click on `column`'s title makes of this order.
    pub fn clicked(self, column: Column) -> Sort {
        Sort {
            column,
            reverse: self.column == column && !self.reverse,
        }
    }

    /// Whether the values grow down the list.
    pub fn ascending(self) -> bool {
        (self.column == Column::Name) != self.reverse
    }

    fn compare(self, a: &PhoneEntry, b: &PhoneEntry) -> Ordering {
        let name = || by_name(&a.name, &b.name);
        let order = match self.column {
            Column::Name => name(),
            // A folder has no size of its own.
            Column::Size if a.folder => name(),
            Column::Size => b.size.cmp(&a.size).then_with(name),
            Column::Changed => b.time_ms.cmp(&a.time_ms).then_with(name),
        };
        let turned = if self.reverse { order.reverse() } else { order };
        b.folder.cmp(&a.folder).then(turned)
    }
}

/// Names in the order a person counts them: "2" before "10".
fn by_name(a: &str, b: &str) -> Ordering {
    let (la, lb) = (a.to_lowercase(), b.to_lowercase());
    let (mut x, mut y) = (la.as_str(), lb.as_str());
    let digits = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
    while let (Some(p), Some(q)) = (x.chars().next(), y.chars().next()) {
        let (n, m) = (digits(x), digits(y));
        let order = if n > 0 && m > 0 {
            let (i, j) = (
                x[..n].trim_start_matches('0'),
                y[..m].trim_start_matches('0'),
            );
            (x, y) = (&x[n..], &y[m..]);
            i.len().cmp(&j.len()).then_with(|| i.cmp(j))
        } else {
            (x, y) = (&x[p.len_utf8()..], &y[q.len_utf8()..]);
            p.cmp(&q)
        };
        if order.is_ne() {
            return order;
        }
    }
    x.len().cmp(&y.len()).then_with(|| a.cmp(b))
}

/// `text` as searching compares it: without accents and capitals.
fn fold(text: &str) -> String {
    text.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Why `name` cannot be the new name of a file or folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameProblem {
    Blank,
    Slash,
    Dots,
    Long,
    Taken,
}

/// The height of a line of body text.
const LINE_H: f32 = 21.0;
/// The height of a caption's line.
const CAPTION_H: f32 = 17.0;

/// The height of a row, which the rows out of view are counted by: a line and the theme's padding,
/// which follows the desktop's density.
pub fn row_h() -> f32 {
    // Room for the date under the name, where the list is narrow.
    (LINE_H + 2.0 * f32::from(cosmic::theme::spacing().space_xs)).max(LINE_H + CAPTION_H)
}

/// A grid cell: at least this wide, with a picture this high over the name.
pub const CELL_MIN: f32 = 120.0;
pub const CELL_PICTURE: f32 = 96.0;

pub fn cell_h() -> f32 {
    CELL_PICTURE + LINE_H + 3.0 * f32::from(cosmic::theme::spacing().space_xxs)
}

/// How many cells stand side by side in `width`.
pub fn columns_in(width: f32) -> usize {
    let gap = f32::from(cosmic::theme::spacing().space_xxs);
    (((width + gap) / (CELL_MIN + gap)) as usize).max(1)
}

const SPARE: usize = 3;

/// The time within which a second press belongs to a double click.
pub const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// How many files the Overview's card of downloads shows.
pub const DOWNLOADS: usize = 5;

/// The newest files of a folder, without its folders.
pub fn newest_files(mut entries: Vec<PhoneEntry>) -> Vec<PhoneEntry> {
    entries.retain(|e| !e.folder);
    entries.sort_by_key(|e| std::cmp::Reverse(e.time_ms));
    entries.truncate(DOWNLOADS);
    entries
}

#[derive(Debug, Default)]
pub struct Files {
    /// This listing is the Overview's: the newest files of the phone's Download folder.
    pub downloads: bool,
    /// The phone whose files these are.
    pub device: String,
    /// The folder shown; empty before the first listing.
    pub path: String,
    /// The folder asked for, while it is on its way.
    pub loading: Option<String>,
    /// Counts the listings asked for, so that a late answer to an earlier one is dropped.
    pub asked: u64,
    pub roots: Vec<String>,
    /// Everything in the folder, in order.
    pub(crate) all: Vec<PhoneEntry>,
    /// What the names are narrowed to; empty for all.
    pub query: String,
    /// The search box was asked for.
    pub searching: bool,
    /// The name to select when the next listing arrives.
    pub select_next: Option<String>,
    /// What of the folder is shown: the rows, which selecting, copying and deleting act on.
    pub entries: Vec<PhoneEntry>,
    pub sort: Sort,
    /// The folder is shown as a grid, of this many columns.
    pub grid: bool,
    pub columns: usize,
    pub selected: BTreeSet<usize>,
    /// The row the keyboard is on.
    pub cursor: Option<usize>,
    pub anchor: usize,
    pub hover: Option<usize>,
    /// Why the folder could not be listed.
    pub error: Option<String>,
    /// What a delete left on the phone, as name and reason code.
    pub kept: Vec<(String, String)>,
    /// How far the list is scrolled and how much of it is in view.
    pub scroll_y: f32,
    pub view_h: f32,
    /// When the folder shown was opened.
    pub opened: Option<Instant>,
}

impl Files {
    pub fn show(&mut self, path: String, roots: Vec<String>, entries: Vec<PhoneEntry>) {
        let same = self.path == path;
        let names = self.selected_names();
        let cursor = self.cursor.and_then(|c| self.entries.get(c));
        let cursor = cursor.map(|e| e.name.clone());
        let anchor = self.entries.get(self.anchor).map(|e| e.name.clone());
        let mut entries = entries;
        entries.sort_by(|a, b| self.sort.compare(a, b));
        if !same {
            self.query.clear();
            self.searching = false;
        }
        self.path = path;
        self.roots = roots;
        self.all = entries;
        self.narrow_down();
        self.loading = None;
        self.error = None;
        self.hover = None;
        self.selected.clear();
        if same {
            self.select_names(&names);
            let last = self.entries.len().checked_sub(1);
            // An entry that is gone leaves the keyboard where it was. The downloads go by
            // their time, so there the same place is another file's, and there is no cursor.
            self.cursor = cursor.and_then(|n| self.position(&n)).or_else(|| {
                let place = self.cursor.filter(|_| !self.downloads);
                Some(place?.min(last?))
            });
            self.anchor = anchor
                .and_then(|n| self.position(&n))
                .unwrap_or(self.cursor.unwrap_or(0));
        } else {
            self.opened = Some(Instant::now());
            self.cursor = None;
            self.anchor = 0;
            self.scroll_y = 0.0;
        }
        if let Some(i) = self.select_next.take().and_then(|n| self.position(&n)) {
            self.selected.clear();
            self.click(i, false, false);
        }
    }

    /// The entries that match the query.
    fn narrow_down(&mut self) {
        let query = fold(&self.query);
        let all = self.all.iter();
        self.entries = all
            .filter(|e| query.is_empty() || fold(&e.name).contains(&query))
            .cloned()
            .collect();
    }

    /// Narrows the folder to the names that hold `query`. What goes out of view is no longer
    /// selected.
    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.rearrange();
        self.scroll_y = 0.0;
    }

    /// Makes the rows anew; what is selected and the keyboard's row go with their entries.
    fn rearrange(&mut self) {
        let names = self.selected_names();
        let on = self
            .cursor
            .and_then(|c| self.entries.get(c))
            .map(|e| e.name.clone());
        self.narrow_down();
        self.selected.clear();
        self.select_names(&names);
        self.cursor = on.and_then(|n| self.position(&n));
        self.anchor = self.cursor.unwrap_or(0);
        self.hover = None;
    }

    /// The folder itself has nothing in it, whatever is searched for.
    pub fn folder_empty(&self) -> bool {
        self.all.is_empty()
    }

    /// Forgets the listing, when the folder could not be read.
    pub fn clear(&mut self) {
        self.all.clear();
        self.entries.clear();
        self.query.clear();
        self.searching = false;
        self.select_next = None;
        self.selected.clear();
        self.cursor = None;
        self.scroll_y = 0.0;
    }

    /// The one entry that is selected and may be renamed, as its path and name.
    pub fn renamable(&self) -> Option<(String, String)> {
        let mut chosen = self.selected.iter();
        let (i, None) = (*chosen.next()?, chosen.next()) else {
            return None;
        };
        let path = self.child(i)?;
        let name = self.entries.get(i)?.name.clone();
        heliograph_core::deletable(&self.roots, &path).then_some((path, name))
    }

    /// Why `name` cannot be given to a new folder, or to the entry called `own`.
    pub fn name_problem(&self, name: &str, own: Option<&str>) -> Option<NameProblem> {
        let lower = name.to_lowercase();
        let taken = |e: &PhoneEntry| Some(e.name.as_str()) != own && e.name.to_lowercase() == lower;
        if name.trim().is_empty() {
            Some(NameProblem::Blank)
        } else if name.contains(['/', '\\']) {
            Some(NameProblem::Slash)
        } else if name == "." || name == ".." {
            Some(NameProblem::Dots)
        } else if name.len() > 255 {
            Some(NameProblem::Long)
        } else if self.all.iter().any(taken) {
            Some(NameProblem::Taken)
        } else {
            None
        }
    }

    /// Whether the folder is where the camera puts pictures, or one below it.
    pub fn in_camera(&self) -> bool {
        let path = self.path.to_lowercase();
        self.roots.iter().any(|r| {
            let dcim = format!("{}/dcim", r.trim_end_matches('/').to_lowercase());
            path.strip_prefix(&dcim)
                .is_some_and(|below| below.is_empty() || below.starts_with('/'))
        })
    }

    /// Something is selected, and none of it is a folder that the phone needs.
    pub fn can_delete(&self) -> bool {
        let folder = |i: &usize| self.entries.get(*i).is_some_and(|e| e.folder);
        // What holds for one file holds for the others beside it.
        let file = self.selected.iter().find(|i| !folder(i));
        let mut asked = self.selected.iter().filter(|i| folder(i)).chain(file);
        !self.selected.is_empty()
            && asked.all(|i| {
                self.child(*i)
                    .is_some_and(|p| heliograph_core::deletable(&self.roots, &p))
            })
    }

    /// Orders the list anew; what is selected and the keyboard's row go with their entries.
    pub fn set_sort(&mut self, sort: Sort) {
        self.sort = sort;
        self.all.sort_by(|a, b| sort.compare(a, b));
        self.rearrange();
    }

    /// Whether most of the files are pictures and videos.
    pub fn mostly_pictures(&self) -> bool {
        let files = self.all.iter().filter(|e| !e.folder);
        let (mut all, mut pictures) = (0, 0);
        for e in files {
            all += 1;
            pictures += usize::from(crate::gallery::kind(&e.name).is_some());
        }
        2 * pictures > all
    }

    /// The entries in one line: one in the list, a row of cells in the grid.
    fn across(&self) -> usize {
        if self.grid { self.columns.max(1) } else { 1 }
    }

    /// How far apart the lines are.
    pub fn stride(&self) -> f32 {
        if self.grid {
            cell_h() + f32::from(cosmic::theme::spacing().space_xxs)
        } else {
            row_h()
        }
    }

    /// How many entries a page down passes.
    pub fn page(&self) -> isize {
        ((self.view_h / self.stride()) as usize * self.across()) as isize
    }

    /// Moves the keyboard a line up (`-1`) or down. In the grid it stays on the first and the
    /// last line, and goes to the last entry when the line below is short.
    pub fn walk_line(&mut self, down: isize, extend: bool) {
        let across = self.across();
        match (self.cursor, self.entries.len().checked_sub(1)) {
            (Some(c), Some(last)) if across > 1 => {
                let to = if down < 0 {
                    c.checked_sub(across)
                } else if c / across < last / across {
                    Some((c + across).min(last))
                } else {
                    None
                };
                if let Some(to) = to {
                    self.click(to, false, extend);
                }
            }
            _ => self.walk(down, extend),
        }
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.name == name)
    }

    /// Whether the folder shown has been open for less than a double click takes.
    pub fn just_opened(&self) -> bool {
        self.opened.is_some_and(|t| t.elapsed() < DOUBLE_CLICK)
    }

    fn selected_names(&self) -> Vec<String> {
        self.chosen().map(|e| e.name.clone()).collect()
    }

    fn select_names(&mut self, names: &[String]) {
        let names: HashSet<&str> = names.iter().map(String::as_str).collect();
        let entries = self.entries.iter().enumerate();
        self.selected.extend(
            entries
                .filter(|(_, e)| names.contains(e.name.as_str()))
                .map(|(i, _)| i),
        );
    }

    pub fn child(&self, index: usize) -> Option<String> {
        let entry = self.entries.get(index)?;
        Some(format!(
            "{}/{}",
            self.path.trim_end_matches('/'),
            entry.name
        ))
    }

    pub fn chosen(&self) -> impl Iterator<Item = &PhoneEntry> {
        self.selected.iter().filter_map(|i| self.entries.get(*i))
    }

    pub fn chosen_paths(&self) -> Vec<String> {
        self.selected
            .iter()
            .filter_map(|i| self.child(*i))
            .collect()
    }

    /// A click on a row, with Ctrl adding or taking away, and with Shift from the last one picked.
    pub fn click(&mut self, index: usize, ctrl: bool, shift: bool) {
        if index >= self.entries.len() {
            return;
        }
        if shift {
            let from = self.anchor.min(index);
            let to = self.anchor.max(index).min(self.entries.len() - 1);
            if !ctrl {
                self.selected.clear();
            }
            self.selected.extend(from..=to);
        } else {
            if !ctrl {
                self.selected.clear();
                self.selected.insert(index);
            } else if !self.selected.remove(&index) {
                self.selected.insert(index);
            }
            self.anchor = index;
        }
        self.cursor = Some(index);
    }

    /// The right button selects the row it is on, unless that is part of the selection already.
    /// The keyboard's row is the one pressed either way.
    pub fn right_click(&mut self, index: usize) {
        if !self.selected.contains(&index) {
            self.click(index, false, false);
        }
        self.cursor = (index < self.entries.len()).then_some(index);
    }

    pub fn select_all(&mut self) {
        self.selected = (0..self.entries.len()).collect();
    }

    /// Moves the keyboard by `step` rows, stopping at the ends. With `extend` the rows passed are
    /// selected, else only the one it lands on.
    pub fn walk(&mut self, step: isize, extend: bool) {
        let Some(last) = self.entries.len().checked_sub(1) else {
            return;
        };
        let to = match self.cursor {
            Some(c) => c.saturating_add_signed(step).min(last),
            // With no row chosen yet, one step enters the list from the end it points away
            // from; a jump (Home, End, a page) goes to the end it points to.
            None if (step < 0) == (step.unsigned_abs() == 1) => last,
            None => 0,
        };
        self.click(to, false, extend);
    }

    /// How far to scroll so that the keyboard's row is in view; `None` when it is.
    pub fn reveal(&self) -> Option<f32> {
        let stride = self.stride();
        let top = (self.cursor? / self.across()) as f32 * stride;
        if top < self.scroll_y {
            Some(top)
        } else if top + stride > self.scroll_y + self.view_h {
            Some(top + stride - self.view_h)
        } else {
            None
        }
    }

    /// The entries of the lines from `spare` above the view to `spare` below it.
    fn lines(&self, spare: usize) -> std::ops::Range<usize> {
        let (stride, across) = (self.stride(), self.across());
        let first = ((self.scroll_y / stride) as usize).saturating_sub(spare);
        let count = (self.view_h / stride) as usize + 2 * spare + 1;
        let len = self.entries.len();
        (first * across).min(len)..((first + count) * across).min(len)
    }

    /// The entries to draw: whole lines.
    pub fn visible(&self) -> std::ops::Range<usize> {
        self.lines(SPARE)
    }

    /// The entries that can be seen.
    pub fn in_view(&self) -> std::ops::Range<usize> {
        self.lines(0)
    }

    /// The folders from a storage's root to the one shown: each as its label and path. The first
    /// label is the root's and is empty.
    pub fn crumbs(&self) -> Vec<(String, String)> {
        let root = self
            .roots
            .iter()
            .map(|r| r.trim_end_matches('/'))
            .filter(|r| {
                self.path == *r
                    || self
                        .path
                        .strip_prefix(r)
                        .is_some_and(|p| p.starts_with('/'))
            })
            .max_by_key(|r| r.len());
        let Some(root) = root else { return Vec::new() };
        let mut out = vec![(String::new(), root.to_string())];
        let mut path = root.to_string();
        for part in self.path[root.len()..].split('/').filter(|p| !p.is_empty()) {
            path = format!("{path}/{part}");
            out.push((part.to_string(), path.clone()));
        }
        out
    }

    /// The folder above the one shown, inside its storage.
    pub fn parent(&self) -> Option<String> {
        let crumbs = self.crumbs();
        crumbs.iter().rev().nth(1).map(|c| c.1.clone())
    }
}

impl Files {
    /// The files of this computer that a dropped `text/uri-list` names.
    pub fn dropped(data: &[u8]) -> Vec<std::path::PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        data.split(|&b| b == b'\n')
            .filter_map(|line| line.trim_ascii().strip_prefix(b"file://"))
            .map(|p| p.strip_prefix(b"localhost").unwrap_or(p))
            .filter(|p| p.starts_with(b"/"))
            .map(|p| std::ffi::OsString::from_vec(percent_decode(p)).into())
            .collect()
    }
}

fn percent_decode(text: &[u8]) -> Vec<u8> {
    let hex = |at: usize| text.get(at).and_then(|&c| (c as char).to_digit(16));
    let mut out = Vec::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        match (text[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push((high * 16 + low) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

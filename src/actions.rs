//! What the window asks of the daemon, and what its commands do.

use crate::app::{
    App, CANCEL, Copy, DIAL, Dialog, Drag, Drawer, FILE_LIST, Looking, Message, NAME_FIELD, Page,
    Pressed, SEARCH_FIELD, View, thumbnails,
};
use crate::client;
use crate::files::{Column, columns_in};
use crate::fl;
use crate::keys::Command;
use crate::model::{
    ClipboardSettings, Deletion, Device, Entry, NoteSettings, PhoneEntry, Transfer,
};
use crate::notes;
use crate::previews::{self, Key};
use cosmic::app::Task;
use cosmic::iced::widget::operation;
use cosmic::iced::widget::scrollable::AbsoluteOffset;
use cosmic::widget;
use cosmic_ext_parts::search;
use cosmic_ext_parts::transfer::{Load, portal_key};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use zbus::Proxy;
use zbus::zvariant::OwnedValue;

type Dict = HashMap<String, OwnedValue>;

/// How long a button that started something stays gray at the least: a double click is one press.
const SETTLE: Duration = Duration::from_millis(600);

/// How long a file to look at is on the way before it has a row.
const SLOW: Duration = Duration::from_millis(500);
/// The answer for a file that no program here shows.
const NO_PREVIEW: &str = "no-preview";
/// How long a drag waits for the portal before it goes without its key.
const PORTAL_WAIT: Duration = Duration::from_secs(1);

/// A move of the keyboard: up or down by lines, or back and forth by entries.
#[derive(Clone, Copy)]
enum Walk {
    Lines(isize),
    Entries(isize),
}

/// How long phones on the network usually need at most to be found.
const LOOK: std::time::Duration = std::time::Duration::from_secs(20);

impl App {
    /// Runs `ask` with the daemon's proxy; nothing happens while there is none.
    fn ask<F, R>(&self, ask: impl FnOnce(Proxy<'static>) -> F + Send + 'static) -> Task<Message>
    where
        F: Future<Output = R> + Send + 'static,
        R: Into<Message>,
    {
        match self.proxy.clone() {
            Some(p) => cosmic::task::future(async move { ask(p).await.into() }),
            None => Task::none(),
        }
    }

    /// A call that answers nothing but whether it worked.
    pub fn call<B>(&self, method: &'static str, body: B) -> Task<Message>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType + Send + Sync + 'static,
    {
        self.ask(
            move |p| async move { Message::Called(client::call::<B, ()>(&p, method, &body).await) },
        )
    }

    pub fn announce(&self) -> Task<Message> {
        self.call("Announce", ())
    }

    pub fn act(&self, method: &'static str, id: String) -> Task<Message> {
        self.call(method, (id,))
    }

    pub fn fetch_devices(&self) -> Task<Message> {
        self.ask(|p| async move {
            // A list that did not arrive leaves the one there is.
            match client::list(&p, "ListDevices", Device::from_dict).await {
                Ok(devices) => Message::Devices(devices),
                Err(e) => Message::Called(Err(e)),
            }
        })
    }

    pub fn fetch_history(&self) -> Task<Message> {
        self.ask(|p| async move {
            let history = client::list(&p, "History", Entry::from_dict).await;
            Message::History(history.unwrap_or_default())
        })
    }

    pub fn fetch_transfers(&self) -> Task<Message> {
        self.ask(|p| async move {
            let transfers = client::list(&p, "Transfers", Transfer::from_dict).await;
            Message::Transfers(transfers.unwrap_or_default())
        })
    }

    pub fn fetch_download_dir(&self) -> Task<Message> {
        self.ask(|p| async move {
            let dir = p.get_property::<String>("DownloadDir").await;
            Message::DownloadDir(dir.unwrap_or_default())
        })
    }

    pub fn fetch_computer_name(&self) -> Task<Message> {
        self.ask(|p| async move {
            let name = p.get_property::<String>("DeviceName").await;
            Message::ComputerName(name.unwrap_or_default())
        })
    }

    /// Announces this computer, and says what to look at when no phone turns up.
    pub fn look_for_phones(&mut self) -> Task<Message> {
        self.looked_long = false;
        self.searches += 1;
        let look = self.searches;
        let long = cosmic::task::future(async move {
            tokio::time::sleep(LOOK).await;
            Message::LookedLong(look)
        });
        Task::batch([self.announce(), long])
    }

    pub fn fetch_pictures(&self) -> Task<Message> {
        let id = self.phone.id.clone();
        if id.is_empty() {
            return Task::none();
        }
        self.ask(|p| async move {
            let (settings, status) = client::pictures(&p, &id).await;
            Message::Pictures(id, settings, status)
        })
    }

    pub fn fetch_clipboard(&self) -> Task<Message> {
        let id = self.phone.id.clone();
        if id.is_empty() {
            return Task::none();
        }
        self.ask(|p| async move {
            let answer = client::call::<_, Dict>(&p, "ClipboardSettings", &(id.as_str(),)).await;
            let settings = answer.ok().and_then(|m| ClipboardSettings::from_dict(&m));
            Message::Clipboard(id, settings)
        })
    }

    pub fn load_phone(&self) -> Task<Message> {
        Task::batch([
            self.fetch_pictures(),
            self.fetch_clipboard(),
            self.fetch_notes(self.phone.id.clone()),
            self.fetch_note_settings(),
        ])
    }

    fn known_pictures(&self) -> Vec<String> {
        self.note_pictures.keys().cloned().collect()
    }

    pub fn fetch_notes(&self, id: String) -> Task<Message> {
        if id.is_empty() {
            return Task::none();
        }
        let (shown, known) = (id == self.phone.id, self.known_pictures());
        let notes = self.ask(|p| async move {
            let answer = client::notes(&p, &id, known).await;
            Message::Notes(id, answer)
        });
        if !shown {
            return notes;
        }
        let (id, known) = (self.phone.id.clone(), self.known_pictures());
        let cleared = self.ask(|p| async move {
            let answer = client::cleared(&p, &id, known).await;
            Message::Cleared(id, answer.unwrap_or_default())
        });
        Task::batch([notes, cleared])
    }

    pub fn fetch_note_settings(&self) -> Task<Message> {
        let id = self.phone.id.clone();
        if id.is_empty() {
            return Task::none();
        }
        self.ask(|p| async move {
            let answer = client::call::<_, Dict>(&p, "NotificationSettings", &(id.as_str(),)).await;
            let settings = answer.ok().and_then(|m| NoteSettings::from_dict(&m));
            Message::NoteSettings(id, settings)
        })
    }

    /// The notification whose popup was clicked, if one was.
    pub fn take_clicked(&self) -> Task<Message> {
        self.ask(|p| async move {
            match client::call::<_, (String, u64)>(&p, "TakeShownNotification", &()).await {
                Ok((id, number)) if !id.is_empty() => Message::PopupClicked(id, number),
                _ => Message::Shown,
            }
        })
    }

    pub fn note_act(&mut self, act: notes::Act) -> Task<Message> {
        let id = self.phone.id.clone();
        let Some(list) = self.notes.get_mut(&id) else {
            return Task::none();
        };
        let opens = matches!(act, notes::Act::Reply(_));
        let call = list.act(act);
        if opens {
            return widget::text_input::focus(crate::ui::notes::REPLY_FIELD.clone());
        }
        let Some(call) = call else {
            return Task::none();
        };
        self.ask(|p| async move {
            let answer = client::note_call(&p, &id, &call).await;
            match call {
                notes::Call::Reply { number, .. } => Message::Replied(id, number, answer),
                _ => Message::NoteCalled(id, answer),
            }
        })
    }

    pub fn set_notes(&self, show: bool, text: bool) -> Task<Message> {
        self.call(
            "SetNotificationSettings",
            (self.phone.id.clone(), show, text),
        )
    }

    pub fn set_note_app(&self, app: String, choice: &'static str) -> Task<Message> {
        self.call("SetNotificationApp", (self.phone.id.clone(), app, choice))
    }

    /// Reads what the view that is open shows.
    pub fn load_view(&mut self) -> Task<Message> {
        self.sync_files();
        match self.view_open() {
            View::Overview if self.downloads_shown() => {
                let list = self.list_folder(self.files.path.clone());
                Task::batch([list, self.read_pictures()])
            }
            View::Overview => self.read_pictures(),
            View::Files => self.list_folder(self.start_folder()),
        }
    }

    /// The Overview has the card of the phone's downloads: a phone with files whose pictures are
    /// not copied and that has nothing left to answer about them.
    pub fn downloads_shown(&self) -> bool {
        self.view_open() == View::Overview
            && self.device().is_some_and(Device::offers_files)
            && self
                .phone
                .pictures
                .as_ref()
                .is_some_and(|p| !p.on && !p.offer)
    }

    /// Entries of the phone are on screen, to select and act on.
    pub fn listing_shown(&self) -> bool {
        self.page != Page::Add && (self.view_open() == View::Files || self.downloads_shown())
    }

    pub fn show(&mut self, view: View) -> Task<Message> {
        if self.page == Page::Add || (view == View::Files && !self.files_offered()) {
            return Task::none();
        }
        self.view = view;
        self.remember();
        self.load_view()
    }

    /// Reads the thumbnails of the phone's picture folder, one reading at a time.
    pub fn read_pictures(&mut self) -> Task<Message> {
        let Some(settings) = self.phone.pictures.as_ref().filter(|p| p.on) else {
            return Task::none();
        };
        if self.phone.reading {
            self.phone.stale = true;
            return Task::none();
        }
        self.phone.reading = true;
        self.phone.read_at = Some(Instant::now());
        thumbnails(
            self.phone.id.clone(),
            settings.folder.clone(),
            self.phone.thumbs.clone(),
        )
    }

    pub fn list_folder(&mut self, path: String) -> Task<Message> {
        let Some(device) = self.device().filter(|d| d.reachable && d.serves_files) else {
            // Nothing is on its way to a phone that cannot be asked.
            self.files.loading = None;
            return Task::none();
        };
        let id = device.id.clone();
        self.files.device = id.clone();
        self.listings += 1;
        self.files.asked = self.listings;
        self.files.loading = Some(path.clone());
        if path != self.files.path {
            self.files.select_next = None;
            self.files.kept.clear();
        }
        self.files.error = None;
        let asked = self.files.asked;
        if self.files.downloads {
            self.downloads_listed = Some(Instant::now());
        }
        self.ask(move |p| async move {
            let body = (id.as_str(), path.as_str(), false);
            let answer =
                client::call::<_, (String, Vec<String>, Vec<Dict>)>(&p, "ListPhoneFolder", &body)
                    .await;
            let listing = answer.map(|(path, roots, entries)| {
                let entries = entries.iter().filter_map(PhoneEntry::from_dict).collect();
                (path, roots, entries)
            });
            Message::Listing(asked, listing)
        })
    }

    /// Puts the listing of the view that is open in front, and keeps its measures with the
    /// window's.
    pub fn sync_files(&mut self) {
        if self.files.downloads != (self.view_open() == View::Overview) {
            std::mem::swap(&mut self.files, &mut self.aside);
            self.files.view_h = self.height;
            (self.pressed, self.drag) = (None, None);
        }
        let sp = cosmic::theme::spacing();
        self.files.columns =
            columns_in(crate::ui::width_of_page(self) - 2.0 * f32::from(sp.space_s));
    }

    /// Asks for the previews of the pictures in view that are not here yet.
    pub fn fetch_previews(&mut self) -> Task<Message> {
        if self.view_open() != View::Files
            || self.files.path.is_empty()
            || self.files.loading.is_some()
        {
            return Task::none();
        }
        let Some(id) = self.connected().filter(|id| *id == self.files.device) else {
            return Task::none();
        };
        if self.proxy.is_none() {
            return Task::none();
        }
        let files = &self.files;
        let in_view = files.in_view().filter_map(|i| {
            let e = files.entries.get(i).filter(|e| previews::possible(e))?;
            Some(Key {
                device: id.clone(),
                path: files.child(i)?,
                size: e.size,
                phone_time: e.phone_time,
            })
        });
        let next = self.previews.next(in_view);
        Task::batch(next.into_iter().map(|key| {
            self.ask(move |p| async move {
                let body = (key.device.as_str(), key.path.as_str());
                let answer = client::call::<_, (Vec<u8>, u32)>(&p, "PhonePreview", &body).await;
                let picture = match answer {
                    Ok((data, turned)) if !data.is_empty() => {
                        tokio::task::spawn_blocking(move || previews::decode(&data, turned))
                            .await
                            .ok()
                            .flatten()
                    }
                    _ => None,
                };
                Message::Preview(key, picture)
            })
        }))
    }

    /// Scrolls to the keyboard's row when it is out of view.
    pub fn reveal(&mut self) -> Task<Message> {
        match self.files.reveal() {
            Some(y) => {
                self.files.scroll_y = y;
                scroll_files(y)
            }
            None => Task::none(),
        }
    }

    /// Shows this kind of folder as a list or a grid from now on.
    fn set_grid(&mut self, grid: bool) -> Task<Message> {
        if self.files.grid == grid {
            return Task::none();
        }
        self.prefs.set_grid(self.files.mostly_pictures(), grid);
        self.prefs.save();
        self.files.grid = grid;
        self.files.hover = None;
        self.files.scroll_y = 0.0;
        let top = scroll_files(0.0);
        self.sync_files();
        Task::batch([top, self.reveal()])
    }

    pub fn sort_by(&mut self, column: Column) {
        self.prefs.sort = self.files.sort.clicked(column);
        self.files.set_sort(self.prefs.sort);
        self.prefs.save();
    }

    /// Answers when the address is refused, else once a phone has had its time to connect.
    pub fn connect_address(&self, serial: u32, address: String) -> Task<Message> {
        self.ask(move |p| async move {
            let answer = client::call::<_, ()>(&p, "ConnectAddress", &(address,)).await;
            if answer.is_ok() {
                tokio::time::sleep(DIAL).await;
            }
            Message::Dialed(serial, answer)
        })
    }

    pub fn connected(&self) -> Option<String> {
        self.device().filter(|d| d.reachable).map(|d| d.id.clone())
    }

    pub fn send_text(&self) -> Task<Message> {
        let text = self.phone.text.clone();
        let Some(id) = self.connected().filter(|_| !text.trim().is_empty()) else {
            return Task::none();
        };
        self.ask(move |p| async move {
            let body = (id.as_str(), text.as_str());
            let result = client::call::<_, String>(&p, "SendText", &body).await;
            Message::TextSent(text, result)
        })
    }

    /// Sends files of this computer to the phone with this id, into `folder` of the phone or
    /// where their kind belongs.
    pub fn send_files(
        &mut self,
        id: String,
        paths: Vec<PathBuf>,
        folder: Option<String>,
    ) -> Task<Message> {
        if paths.is_empty() {
            return Task::none();
        }
        if !self.devices.iter().any(|d| d.id == id && d.reachable) {
            return self.toast(fl!("not-connected"));
        }
        let batch = self.sending.entry(id.clone()).or_default();
        batch.adopted = false;
        batch.folders.push(folder.clone());
        let folder = folder.unwrap_or_default();
        let files: Vec<(PathBuf, String)> = paths
            .into_iter()
            .map(|path| {
                let name = path.file_name().unwrap_or_default();
                let name = name.to_string_lossy().into_owned();
                batch.add(name.clone());
                (path, name)
            })
            .collect();
        Task::batch(files.into_iter().map(|(path, name)| {
            let (id, folder) = (id.clone(), folder.clone());
            self.ask(move |p| async move {
                let answer = client::send_file(&p, &id, &path, &folder).await;
                Message::Started(id, name, answer)
            })
        }))
    }

    pub fn started(
        &mut self,
        id: String,
        name: String,
        result: Result<u64, String>,
    ) -> Task<Message> {
        let Some(batch) = self.sending.get_mut(&id) else {
            return Task::none();
        };
        match result {
            Ok(number) => {
                batch.numbers.insert(number);
                if batch.canceled {
                    return self.call("CancelSend", (number,));
                }
                self.fetch_transfers()
            }
            Err(e) => {
                batch.forget(&name);
                batch.failed(crate::say::other(&e));
                self.batch_ended(&id)
            }
        }
    }

    pub fn cancel_sends(&mut self, id: &str) -> Task<Message> {
        let Some(batch) = self.sending.get_mut(id) else {
            return Task::none();
        };
        batch.canceled = true;
        let numbers: Vec<u64> = batch.numbers.iter().copied().collect();
        let calls: Vec<_> = numbers
            .into_iter()
            .map(|n| self.call("CancelSend", (n,)))
            .collect();
        Task::batch(calls)
    }

    /// Asks for folders to send to the phone whose page is open now.
    pub fn choose_folders(&self, folder: Option<String>) -> Task<Message> {
        let id = self.phone.id.clone();
        cosmic::task::future(async move { Message::Dropped(id, chosen_folders().await, folder) })
    }

    /// Asks for files for the phone whose page is open now.
    pub fn choose_files(&self, folder: Option<String>) -> Task<Message> {
        let id = self.phone.id.clone();
        cosmic::task::future(async move { Message::Dropped(id, chosen_files().await, folder) })
    }

    pub fn choose_folder(
        &self,
        then: impl FnOnce(Option<PathBuf>) -> Message + Send + 'static,
    ) -> Task<Message> {
        cosmic::task::future(async move {
            use cosmic::dialog::file_chooser;
            let chosen = file_chooser::open::Dialog::new()
                .title(fl!("choose-folder-title"))
                .open_folder()
                .await;
            then(chosen.ok().and_then(|r| r.url().to_file_path().ok()))
        })
    }

    pub fn cancel_copy(&self, transfer: u64) -> Task<Message> {
        self.call("CancelCopy", (transfer,))
    }

    pub fn copy_pictures(&self, on: bool) -> Task<Message> {
        self.call("SetPictureSync", (self.phone.id.clone(), on))
    }

    pub fn older_pictures(&self, fetch: bool) -> Task<Message> {
        let method = if fetch {
            "FetchOlderPictures"
        } else {
            "CancelOlderPictures"
        };
        self.call(method, (self.phone.id.clone(),))
    }

    pub fn set_picture_folder(&mut self, id: String, folder: PathBuf) -> Task<Message> {
        if id == self.phone.id {
            self.phone.thumbs.clear();
        }
        let path = folder.to_string_lossy().into_owned();
        self.call("SetPictureFolder", (id, path))
    }

    pub fn set_download_dir(&self, folder: PathBuf) -> Task<Message> {
        let path = folder.to_string_lossy().into_owned();
        self.ask(|p| async move {
            let body = (path.as_str(),);
            match client::call::<_, ()>(&p, "SetDownloadDir", &body).await {
                Ok(()) => {
                    let dir = p.get_property::<String>("DownloadDir").await;
                    Message::DownloadDir(dir.unwrap_or_default())
                }
                Err(e) => Message::Called(Err(e)),
            }
        })
    }

    pub fn set_clipboard(&mut self, s: ClipboardSettings) -> Task<Message> {
        let id = self.phone.id.clone();
        let body = (id, s.send, s.receive, s.passwords, s.pictures);
        // The switch turns at once; the daemon's signal confirms it.
        self.phone.clipboard = Some(s);
        self.call("SetClipboardSettings", body)
    }

    /// A press selects at once, except where that would open a folder or give up a selection
    /// that may be about to be dragged: those wait for the release.
    pub fn row_press(&mut self, index: usize) -> Task<Message> {
        let plain = !self.modifiers.control() && !self.modifiers.shift();
        let folder = self.files.entries.get(index).is_some_and(|e| e.folder);
        let many = self.files.selected.len() > 1 && self.files.selected.contains(&index);
        let waits = plain && (folder || many);
        self.drag = None;
        let path = self.files.child(index);
        self.last_row.clone_from(&path);
        self.pressed = path.map(|path| Pressed { path, waits });
        if waits {
            Task::none()
        } else {
            self.row_click(index)
        }
    }

    pub fn row_release(&mut self, index: usize) -> Task<Message> {
        match self.pressed.take() {
            Some(p) if p.waits && self.files.child(index).as_ref() == Some(&p.path) => {
                self.row_click(index)
            }
            _ => Task::none(),
        }
    }

    /// Gets the folder that the dragged files are in: the whole selection when the press was on
    /// a selected entry, else that entry alone.
    pub fn drag_begin(&mut self) -> Task<Message> {
        let Some(Pressed { path, .. }) = &self.pressed else {
            return Task::none();
        };
        let at = |i: &usize| self.files.child(*i).as_ref() == Some(path);
        let Some(index) = (0..self.files.entries.len()).find(at) else {
            return Task::none();
        };
        let Some(id) = self.connected().filter(|id| *id == self.files.device) else {
            return Task::none();
        };
        let (paths, label) = if self.files.selected.contains(&index) {
            let paths = self.files.chosen_paths();
            let label = match paths.len() {
                1 => self.files.entries.get(index).map(|e| e.name.clone()),
                count => Some(fl!("drag-items", count = count)),
            };
            (paths, label)
        } else {
            let path = self.files.child(index);
            let name = self.files.entries.get(index).map(|e| e.name.clone());
            (path.into_iter().collect(), name)
        };
        let Some(label) = label.filter(|_| !paths.is_empty()) else {
            return Task::none();
        };
        let entry = self.files.entries.get(index).filter(|_| paths.len() == 1);
        let looks = entry.and_then(|e| crate::ui::files::preview(self, index, e).cloned());
        self.drags += 1;
        let serial = self.drags;
        self.drag = Some(Drag {
            serial,
            paths,
            label,
            looks,
            load: None,
        });
        self.ask(move |p| async move {
            let body = (id.as_str(), false);
            let folder = client::call::<_, String>(&p, "PhoneFolder", &body).await;
            Message::DragReady(serial, folder)
        })
    }

    pub fn drag_ready(&mut self, serial: u64, folder: Result<String, String>) -> Task<Message> {
        let Some(drag) = self.drag.as_ref().filter(|d| d.serial == serial) else {
            return Task::none();
        };
        let folder = match folder {
            Ok(folder) => PathBuf::from(folder),
            Err(code) => {
                self.drag = None;
                return self.toast(crate::say::phone_files(&code));
            }
        };
        let files: Vec<PathBuf> = drag
            .paths
            .iter()
            .map(|p| folder.join(p.trim_start_matches('/')))
            .collect();
        self.mounts = folder.parent().map(PathBuf::from);
        // A portal that does not answer holds the drag up for a moment only.
        let without = files.clone();
        Task::batch([
            portal_key(files.clone())
                .map(move |key| cosmic::Action::App(Message::DragLoad(serial, files.clone(), key))),
            cosmic::task::future(async move {
                tokio::time::sleep(PORTAL_WAIT).await;
                Message::DragLoad(serial, without, None)
            }),
        ])
    }

    /// The files are ready to be put on the pointer. The first answer for a drag counts.
    pub fn drag_load(&mut self, serial: u64, files: &[PathBuf], key: Option<String>) {
        let Some(drag) = self
            .drag
            .as_mut()
            .filter(|d| d.serial == serial && d.load.is_none())
        else {
            return;
        };
        let names: Vec<_> = files
            .iter()
            .filter_map(|f| f.file_name())
            .map(|n| n.to_string_lossy())
            .collect();
        let load = Load::new(drag.label.clone())
            .files(files)
            .portal(key)
            .text(names.join("\n"));
        drag.load = Some(match drag.looks.take() {
            Some(picture) => load.looks(picture),
            None => load,
        });
    }

    pub fn copy_picture(&mut self, path: PathBuf) -> Task<Message> {
        if !path.exists() {
            return self.toast(fl!("open-gone"));
        }
        cosmic::task::future(async move {
            let png = tokio::task::spawn_blocking(move || crate::gallery::as_png(&path)).await;
            Message::PictureReady(png.ok().flatten())
        })
    }

    pub fn row_click(&mut self, index: usize) -> Task<Message> {
        let (ctrl, shift) = (self.modifiers.control(), self.modifiers.shift());
        // The second press of a double click that opened this folder.
        if self.files.just_opened() {
            return Task::none();
        }
        let folder = self.files.entries.get(index).is_some_and(|e| e.folder);
        match self.files.child(index) {
            Some(path) if folder && !ctrl && !shift => self.list_folder(path),
            _ => {
                self.files.click(index, ctrl, shift);
                Task::none()
            }
        }
    }

    /// Whether what is selected is being copied already.
    pub fn copying(&self) -> bool {
        if self.copies.is_empty() {
            return false;
        }
        let paths = self.files.chosen_paths();
        self.copies.iter().any(|c| {
            c.device == self.files.device
                && c.paths == paths
                && (c.settling
                    || c.number
                        .is_none_or(|n| self.transfers.iter().any(|t| t.number == n)))
        })
    }

    pub fn copy_to_computer(&mut self) -> Task<Message> {
        let paths = self.files.chosen_paths();
        let Some(id) = self.connected().filter(|_| !paths.is_empty()) else {
            return Task::none();
        };
        if self.copying() {
            return Task::none();
        }
        let pressed = Instant::now();
        self.copies.push(Copy {
            pressed,
            device: id.clone(),
            paths: paths.clone(),
            number: None,
            settling: true,
        });
        let call = self.ask(move |p| async move {
            let body = (id.as_str(), paths, "", false);
            let copy = client::call::<_, u64>(&p, "CopyFromPhone", &body).await;
            Message::CopyStarted(pressed, copy)
        });
        let settle = cosmic::task::future(async move {
            tokio::time::sleep(SETTLE).await;
            Message::CopySettled(pressed)
        });
        Task::batch([call, settle])
    }

    pub fn copy_started(&mut self, pressed: Instant, result: Result<u64, String>) -> Task<Message> {
        match result {
            Ok(number) => {
                for c in self.copies.iter_mut().filter(|c| c.pressed == pressed) {
                    c.number = Some(number);
                }
                self.fetch_transfers()
            }
            Err(e) => {
                self.copies.retain(|c| c.pressed != pressed);
                self.toast(crate::say::other(&e))
            }
        }
    }

    /// The entry the keyboard or the last press is on, when it is a file that can be asked for.
    pub fn preview_target(&self) -> Option<usize> {
        self.connected()?;
        let at = self.files.cursor?;
        let file = self.files.entries.get(at).is_some_and(|e| !e.folder);
        file.then_some(at)
    }

    pub fn row_double(&mut self, index: usize) -> Task<Message> {
        // Also the second press of a double click that opened this folder.
        if self.modifiers.control() || self.modifiers.shift() || self.files.just_opened() {
            return Task::none();
        }
        // The first press was on another file that has stood in this place.
        if self.last_row != self.files.child(index) {
            return Task::none();
        }
        self.look(index)
    }

    /// Fetches the file at `index` and shows it. The daemon gives up the one asked for before.
    fn look(&mut self, index: usize) -> Task<Message> {
        let Some(device) = self.connected().filter(|id| *id == self.files.device) else {
            return Task::none();
        };
        let entry = self.files.entries.get(index).filter(|e| !e.folder);
        let (Some(name), Some(path)) = (entry.map(|e| e.name.clone()), self.files.child(index))
        else {
            return Task::none();
        };
        if self
            .looking
            .as_ref()
            .is_some_and(|l| l.device == device && l.path == path)
        {
            return Task::none();
        }
        self.looks += 1;
        let serial = self.looks;
        self.looking = Some(Looking {
            serial,
            device: device.clone(),
            folder: self.files.path.clone(),
            path: path.clone(),
            name: name.clone(),
            slow: false,
        });
        let fetch = self.ask(move |p| async move {
            let program = tokio::task::spawn_blocking(move || crate::viewer::program_for(&name));
            let Ok(Some(program)) = program.await else {
                return Message::Looked(serial, Err(NO_PREVIEW.to_string()));
            };
            let body = (device.as_str(), path.as_str());
            let file = client::call::<_, String>(&p, "FetchToLook", &body).await;
            Message::Looked(serial, file.map(|f| (program, PathBuf::from(f))))
        });
        let wait = cosmic::task::future(async move {
            tokio::time::sleep(SLOW).await;
            Message::LookSlow(serial)
        });
        Task::batch([fetch, wait])
    }

    pub fn look_slow(&mut self, serial: u32) -> Task<Message> {
        match &mut self.looking {
            Some(l) if l.serial == serial => {
                l.slow = true;
                self.fetch_transfers()
            }
            _ => Task::none(),
        }
    }

    pub fn looked(
        &mut self,
        serial: u32,
        result: Result<(PathBuf, PathBuf), String>,
    ) -> Task<Message> {
        let Some(looking) = self.looking.take_if(|l| l.serial == serial) else {
            return Task::none();
        };
        match result {
            Ok((program, file)) => {
                crate::viewer::open(&program, &file);
                Task::none()
            }
            // Nothing was asked of the daemon, so the fetch before this one is still going.
            Err(e) if e == NO_PREVIEW => {
                let stop = self.call("CancelLook", (looking.device,));
                Task::batch([stop, self.toast(fl!("no-preview"))])
            }
            Err(e) if e == "canceled" => Task::none(),
            Err(e) => self.toast(crate::say::phone_files(&e)),
        }
    }

    pub fn cancel_look(&mut self) -> Task<Message> {
        match self.looking.take() {
            Some(l) => self.call("CancelLook", (l.device,)),
            None => Task::none(),
        }
    }

    /// Gives up the file on its way once its folder is no longer what is shown.
    pub fn leave_look(&mut self) -> Task<Message> {
        let Some(l) = &self.looking else {
            return Task::none();
        };
        let shown = self.listing_shown()
            && self.page == Page::Phone(l.device.clone())
            && self.device().is_some_and(|d| d.reachable)
            && self.files.path == l.folder
            && self.files.loading.as_ref().is_none_or(|p| *p == l.folder);
        if shown {
            Task::none()
        } else {
            self.cancel_look()
        }
    }

    pub fn copy_ended(&mut self, copied: u32, failed: u32, code: &str) -> Task<Message> {
        let text = if code.is_empty() {
            let folder = crate::format::folder(&self.download_dir);
            fl!("copy-done", count = copied, folder = folder)
        } else if failed > 0 && copied > 0 {
            fl!("copy-partly", copied = copied, failed = failed)
        } else if copied > 0 {
            let why = crate::say::phone_files(code);
            fl!("copy-broke", count = copied, reason = why)
        } else {
            crate::say::phone_files(code)
        };
        let mut toast =
            widget::toaster::Toast::new(text).duration(std::time::Duration::from_secs(5));
        if copied > 0 {
            let folder = PathBuf::from(&self.download_dir);
            toast = toast.action(fl!("show-in-files"), move |_| {
                Message::OpenPath(folder.clone())
            });
        }
        self.toasts.push(toast).map(cosmic::Action::App)
    }

    /// What is selected may be deleted, and the phone is there to do it.
    pub fn can_delete(&self) -> bool {
        self.connected().is_some() && self.files.can_delete()
    }

    /// Asks before what is selected is deleted: the phone has no trash.
    fn ask_delete(&mut self) -> Task<Message> {
        let paths = self.files.chosen_paths();
        let Some(device) = self.connected().filter(|_| self.files.can_delete()) else {
            return Task::none();
        };
        self.dialog = Some(Dialog::Delete {
            device,
            paths,
            entries: self.files.chosen().cloned().collect(),
        });
        widget::button::focus(CANCEL.clone())
    }

    /// Whether there is a folder to search on screen.
    pub fn searchable(&self) -> bool {
        self.view_open() == View::Files
            && matches!(self.page, Page::Phone(_))
            && !self.files.path.is_empty()
            && self.files.error.is_none()
    }

    pub fn search_form(&self) -> search::Form {
        search::form(
            self.width,
            self.files.searching || !self.files.query.is_empty(),
        )
    }

    /// Shows the search box and gives it the keyboard.
    pub fn open_search(&mut self) -> Task<Message> {
        if !self.searchable() {
            return Task::none();
        }
        self.files.searching = true;
        // A box that was not there has to be drawn before it can take the keyboard.
        cosmic::iced::Task::future(tokio::time::sleep(Duration::from_millis(30)))
            .discard()
            .chain(widget::text_input::focus(SEARCH_FIELD.clone()))
            .chain(widget::text_input::move_cursor_to_end(SEARCH_FIELD.clone()))
            // Nothing else would draw the box with the keyboard in it.
            .chain(cosmic::task::message(Message::Called(Ok(()))))
    }

    pub fn search(&mut self, query: String) -> Task<Message> {
        self.files.set_query(query);
        match self.files.reveal() {
            Some(_) if self.files.query.is_empty() => self.reveal(),
            _ => scroll_files(0.0),
        }
    }

    /// Opens what the keyboard is on, else the first that was found.
    pub fn search_submit(&mut self) -> Task<Message> {
        if self.files.query.is_empty() || self.files.entries.is_empty() {
            return Task::none();
        }
        if self.files.cursor.is_none() {
            self.files.click(0, false, false);
        }
        // Then the keys are for the list.
        Task::batch([crate::app::unfocus(), self.command(Command::Open)])
    }

    /// Asks for the new name of what is selected.
    fn ask_rename(&mut self) -> Task<Message> {
        let Some((device, own)) = self.connected().zip(self.files.renamable()) else {
            return Task::none();
        };
        let folder = self.files.chosen().any(|e| e.folder);
        let name = own.1.clone();
        // A file's ending stays when the name is typed over.
        let stem = match name.rfind('.') {
            Some(dot) if dot > 0 && !folder => name[..dot].chars().count(),
            _ => name.chars().count(),
        };
        self.dialog = Some(Dialog::Name {
            device,
            folder: self.files.path.clone(),
            own: Some(own),
            name,
            refused: None,
        });
        widget::text_input::focus(NAME_FIELD.clone()).chain(widget::text_input::select_range(
            NAME_FIELD.clone(),
            0,
            stem,
        ))
    }

    fn ask_new_folder(&mut self) -> Task<Message> {
        let Some(device) = self.connected().filter(|_| self.searchable()) else {
            return Task::none();
        };
        self.dialog = Some(Dialog::Name {
            device,
            folder: self.files.path.clone(),
            own: None,
            name: String::new(),
            refused: None,
        });
        widget::text_input::focus(NAME_FIELD.clone())
    }

    fn send_name(&mut self, asked: Dialog) -> Task<Message> {
        let Dialog::Name {
            device,
            folder,
            own,
            name,
            ..
        } = &asked
        else {
            return Task::none();
        };
        let old = own.as_ref().map(|o| o.1.as_str());
        if old == Some(name.as_str()) {
            return Task::none();
        }
        if self.files.name_problem(name, old).is_some() {
            self.dialog = Some(asked);
            return Task::none();
        }
        let (device, folder, name) = (device.clone(), folder.clone(), name.clone());
        let path = own.as_ref().map(|o| o.0.clone());
        self.ask(move |p| async move {
            let answer = match &path {
                Some(path) => {
                    let body = (device.as_str(), path.as_str(), name.as_str());
                    client::call::<_, ()>(&p, "RenameOnPhone", &body).await
                }
                None => {
                    let body = (device.as_str(), folder.as_str(), name.as_str());
                    client::call::<_, ()>(&p, "NewPhoneFolder", &body).await
                }
            };
            Message::Named(Box::new(asked), answer)
        })
    }

    /// Shows the folder with the new name selected, or says why the phone did not take it.
    pub fn named(&mut self, mut asked: Dialog, result: Result<(), String>) -> Task<Message> {
        let Dialog::Name {
            device,
            folder,
            name,
            refused,
            ..
        } = &mut asked
        else {
            return Task::none();
        };
        let open = self.files.device == *device && self.files.path == *folder;
        let (folder, name) = (folder.clone(), name.clone());
        match result {
            Ok(()) if open => {
                if !self.files.query.is_empty() {
                    self.files.set_query(String::new());
                }
                let listing = self.list_folder(folder);
                self.files.select_next = Some(name);
                listing
            }
            Ok(()) => Task::none(),
            Err(code) => {
                let why = crate::say::phone_files(&code);
                if open && self.dialog.is_none() {
                    *refused = Some(why);
                    self.dialog = Some(asked);
                    widget::text_input::focus(NAME_FIELD.clone())
                } else {
                    self.toast(why)
                }
            }
        }
    }

    pub fn confirm(&mut self) -> Task<Message> {
        match self.dialog.take() {
            Some(Dialog::Unpair { id, .. }) => self.act("Unpair", id),
            Some(Dialog::NotRinging | Dialog::SendTo { .. }) => Task::none(),
            Some(asked @ Dialog::Name { .. }) => self.send_name(asked),
            Some(Dialog::Delete {
                device,
                paths,
                entries,
            }) => {
                let contents = entries.iter().any(|e| e.folder);
                let folder = self.files.path.clone();
                self.deleting.push(device.clone());
                let named: Vec<(String, u64, u32)> = paths
                    .into_iter()
                    .zip(&entries)
                    .map(|(path, e)| (path, if e.folder { 0 } else { e.size }, e.phone_time))
                    .collect();
                let call = self.ask(move |p| async move {
                    let body = (device.as_str(), named, contents);
                    let answer = client::call::<_, Deletion>(&p, "DeleteFromPhone", &body).await;
                    Message::Deleted(device, folder, answer)
                });
                let wait = cosmic::task::future(async {
                    tokio::time::sleep(SLOW).await;
                    Message::DeleteSlow
                });
                Task::batch([call, wait])
            }
            None => Task::none(),
        }
    }

    pub fn deleted(
        &mut self,
        device: String,
        folder: String,
        result: Result<Deletion, String>,
    ) -> Task<Message> {
        if let Some(i) = self.deleting.iter().position(|d| *d == device) {
            self.deleting.remove(i);
        }
        let open = self.files.device == device && self.files.path == folder;
        let note = match result {
            Ok((deleted, kept)) => {
                // What a cancel left is not news to the one who pressed it.
                let stopped = kept.iter().any(|(_, code)| code == "canceled");
                let kept: Vec<(String, String)> = kept
                    .into_iter()
                    .filter(|(_, code)| code != "canceled")
                    .map(|(path, code)| {
                        let name = path.rsplit('/').next().unwrap_or_default().to_string();
                        (name, code)
                    })
                    .collect();
                let gone = match deleted.len() {
                    n if stopped => self.toast(fl!("delete-stopped", count = n)),
                    0 => Task::none(),
                    n => self.toast(fl!("deleted", count = n)),
                };
                let stayed = if open {
                    self.files.kept = kept;
                    Task::none()
                } else if let Some((name, code)) = kept.into_iter().next() {
                    let reason = crate::say::phone_files(&code);
                    self.toast(fl!("kept-line", name = name, reason = reason))
                } else {
                    Task::none()
                };
                Task::batch([gone, stayed])
            }
            Err(e) => self.toast(crate::say::phone_files(&e)),
        };
        let again = if open && self.files.loading.is_none() {
            self.list_folder(folder)
        } else {
            Task::none()
        };
        Task::batch([note, again, self.fetch_transfers()])
    }

    fn walk(&mut self, by: Walk, extend: bool) -> Task<Message> {
        if !self.listing_shown() {
            return Task::none();
        }
        match by {
            Walk::Lines(down) => self.files.walk_line(down, extend),
            Walk::Entries(step) => self.files.walk(step, extend),
        }
        self.reveal()
    }

    pub fn command(&mut self, command: Command) -> Task<Message> {
        let files = self.view_open() == View::Files && self.page != Page::Add;
        let listed = self.listing_shown();
        let grid = files && self.files.grid;
        match command {
            Command::AddPhone => self.go(Page::Add),
            Command::OpenFile | Command::CopyFile | Command::ShowFile => {
                match self.pressed_file.clone() {
                    Some(path) if !path.exists() => self.toast(fl!("open-gone")),
                    Some(path) if command == Command::OpenFile => {
                        crate::viewer::open_here(path);
                        Task::none()
                    }
                    Some(path) if command == Command::CopyFile => self.copy_picture(path),
                    Some(path) => cosmic::task::future(async move {
                        show_in_files(&path).await;
                        Message::Shown
                    }),
                    None => Task::none(),
                }
            }
            Command::SendFiles => self.choose_files(None),
            Command::ListApp | Command::NeverApp => {
                let notes = self.notes.get(&self.phone.id);
                let app = notes.and_then(|n| {
                    let at = |e: &&notes::Entry| Some(e.note.number) == self.pressed_note;
                    n.shown.iter().find(at).map(|e| e.note.app.clone())
                });
                let choice = if command == Command::ListApp {
                    "list"
                } else {
                    "never"
                };
                let Some(app) = app else {
                    return Task::none();
                };
                // Nothing on screen changes, so say what did.
                let said = match command {
                    Command::ListApp => self.toast(fl!("app-list-only", app = app.clone())),
                    _ => Task::none(),
                };
                Task::batch([said, self.set_note_app(app, choice)])
            }
            Command::SendFolder => self.choose_folders(None),
            Command::CopyFolderFromComputer if self.searchable() => {
                self.choose_folders(Some(self.files.path.clone()))
            }
            Command::FindPhone => match self.connected() {
                Some(id) => {
                    let name = self.device().map(|d| d.name.clone()).unwrap_or_default();
                    self.ask(|p| async move {
                        let answer = client::call::<_, ()>(&p, "RingPhone", &(id,)).await;
                        Message::Ringing(name, answer)
                    })
                }
                None => Task::none(),
            },
            Command::Quit => cosmic::task::message(Message::Quit),
            Command::CopyToComputer if listed => self.copy_to_computer(),
            Command::Preview if listed => match self.preview_target() {
                Some(i) => self.look(i),
                None => Task::none(),
            },
            Command::SelectAll if listed => {
                self.files.select_all();
                Task::none()
            }
            Command::Delete if listed => self.ask_delete(),
            Command::Search => self.open_search(),
            Command::Rename if listed => self.ask_rename(),
            Command::NewFolder if files => self.ask_new_folder(),
            Command::Sidebar => {
                self.sidebar_open = !self.sidebar_open;
                Task::none()
            }
            Command::Overview => self.show(View::Overview),
            Command::Files => self.show(View::Files),
            Command::Refresh => {
                self.previews.retry();
                let copies = self.phone.pictures.as_ref().is_some_and(|p| p.on);
                let check = if copies && self.connected().is_some() {
                    self.act("CheckPictures", self.phone.id.clone())
                } else {
                    Task::none()
                };
                Task::batch([self.fetch_devices(), self.load_view(), check])
            }
            Command::Cleared if !self.phone.id.is_empty() => self.toggle(Drawer::Cleared),
            Command::ForgetCleared => self.act("ForgetCleared", self.phone.id.clone()),
            Command::Settings => self.toggle(Drawer::Settings),
            Command::Shortcuts => self.toggle(Drawer::Shortcuts),
            Command::About => self.toggle(Drawer::About),
            Command::Open if listed => match self.files.cursor {
                Some(i) if self.files.entries.get(i).is_some_and(|e| e.folder) => {
                    match self.files.child(i) {
                        Some(path) => self.list_folder(path),
                        None => Task::none(),
                    }
                }
                Some(i) => self.look(i),
                None => Task::none(),
            },
            Command::Up if files => match self.files.parent() {
                Some(path) => self.list_folder(path),
                None => Task::none(),
            },
            Command::Previous => self.walk(Walk::Lines(-1), false),
            Command::Next => self.walk(Walk::Lines(1), false),
            Command::First => self.walk(Walk::Entries(isize::MIN / 2), false),
            Command::Last => self.walk(Walk::Entries(isize::MAX / 2), false),
            Command::PageUp => self.walk(Walk::Entries(-self.files.page()), false),
            Command::PageDown => self.walk(Walk::Entries(self.files.page()), false),
            Command::ExtendPrevious => self.walk(Walk::Lines(-1), true),
            Command::ExtendNext => self.walk(Walk::Lines(1), true),
            Command::Left if grid => self.walk(Walk::Entries(-1), false),
            Command::Right if grid => self.walk(Walk::Entries(1), false),
            Command::ExtendLeft if grid => self.walk(Walk::Entries(-1), true),
            Command::ExtendRight if grid => self.walk(Walk::Entries(1), true),
            Command::AsList if files => self.set_grid(false),
            Command::AsGrid if files => self.set_grid(true),
            Command::SortName | Command::SortSize | Command::SortChanged if files => {
                self.sort_by(match command {
                    Command::SortName => Column::Name,
                    Command::SortSize => Column::Size,
                    _ => Column::Changed,
                });
                Task::none()
            }
            Command::Pick if listed => {
                if let Some(i) = self.files.cursor {
                    self.files.click(i, true, false);
                }
                Task::none()
            }
            _ => Task::none(),
        }
    }

    fn toggle(&mut self, drawer: Drawer) -> Task<Message> {
        self.drawer = (self.drawer != Some(drawer)).then_some(drawer);
        if self.drawer == Some(Drawer::Settings) {
            self.in_panel = crate::panel::shown();
            self.in_files = crate::send::files_menu().map(|menu| menu.state());
            return Task::batch([self.fetch_download_dir(), self.load_phone()]);
        }
        Task::none()
    }
}

/// Has a running file manager pick out the file; with none running, or one that cannot, opens the
/// folder it is in.
async fn show_in_files(file: &Path) {
    async fn ask(file: &Path) -> Option<()> {
        const FILES: &str = "org.freedesktop.FileManager1";
        let address = url::Url::from_file_path(file).ok()?;
        let conn = zbus::Connection::session().await.ok()?;
        let bus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        // None is started for it: that could bring up one the person does not use.
        bus.name_has_owner(FILES.try_into().ok()?)
            .await
            .ok()?
            .then_some(())?;
        let path = "/org/freedesktop/FileManager1";
        let body = (vec![address.as_str()], "");
        conn.call_method(Some(FILES), path, Some(FILES), "ShowItems", &body)
            .await
            .ok()
            .map(drop)
    }
    if ask(file).await.is_none() {
        crate::viewer::open_here(file.parent().unwrap_or(file));
    }
}

pub fn scroll_overview_top() -> Task<Message> {
    let top = AbsoluteOffset {
        x: Some(0.0),
        y: Some(0.0),
    };
    operation::scroll_to(crate::app::OVERVIEW.clone(), top)
}

/// Scrolls the list of files to `y`.
pub fn scroll_files(y: f32) -> Task<Message> {
    operation::scroll_to(
        FILE_LIST.clone(),
        AbsoluteOffset {
            x: None,
            y: Some(y),
        },
    )
}

/// The folders the person picks to send; none when the chooser is closed.
async fn chosen_folders() -> Vec<PathBuf> {
    use cosmic::dialog::file_chooser;
    let chosen = file_chooser::open::Dialog::new()
        .title(fl!("choose-files-title"))
        .open_folders()
        .await;
    match chosen {
        Ok(chosen) => chosen
            .urls()
            .iter()
            .filter_map(|u| u.to_file_path().ok())
            .collect(),
        Err(e) => {
            cosmic_ext_log::debug!("none-chosen", "No folders were chosen: {e}");
            Vec::new()
        }
    }
}

/// The files the person picks to send; none when the chooser is closed.
pub async fn chosen_files() -> Vec<PathBuf> {
    use cosmic::dialog::file_chooser;
    let chosen = file_chooser::open::Dialog::new()
        .title(fl!("choose-files-title"))
        .open_files()
        .await;
    match chosen {
        Ok(chosen) => chosen
            .urls()
            .iter()
            .filter_map(|u| u.to_file_path().ok())
            .collect(),
        Err(e) => {
            cosmic_ext_log::debug!("none-chosen", "No files were chosen: {e}");
            Vec::new()
        }
    }
}

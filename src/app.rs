//! The window: its state, the messages and the loop that answers them. What a message does with
//! the daemon is in `actions.rs`, the widgets are under `ui/`.

use crate::client::{self, Event, Signal};
use crate::files::{Column, Files};
use crate::gallery::{self, Thumb};
use crate::keys::{self, Command};
use crate::model::{
    self, Batch, ClipboardSettings, Deletion, Device, Entry, Pair, PhoneEntry, PictureSettings,
    PictureStatus, Transfer,
};
use crate::prefs::Prefs;
use crate::previews::{Key as PreviewKey, Previews, Small};
use crate::{APP_ID, APP_NAME, fl, ui};
use cosmic::app::{Core, Task};
use cosmic::iced::clipboard::mime::AsMimeTypes;
use cosmic::iced::keyboard::{self, Key, key::Named};
use cosmic::iced::{Subscription, event, window};
use cosmic::widget::menu::KeyBind;
use cosmic::widget::{
    self,
    toaster::{Toast, ToastId, Toasts},
};
use cosmic::{Application, Element};
use cosmic_ext_parts::menus::Menus;
use futures::StreamExt;
use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use zbus::Proxy;

/// The start-up flags in the form the single-instance hand-over wants. A second start has no
/// command: it only raises the window that is open.
#[derive(Clone, Debug, Default)]
pub struct Cli;

#[derive(Clone, Debug)]
pub struct NoCommand;

impl std::fmt::Display for NoCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("none")
    }
}

impl cosmic::app::CosmicFlags for Cli {
    type SubCommand = NoCommand;
    type Args = Vec<String>;

    fn action(&self) -> Option<&NoCommand> {
        None
    }

    fn args(&self) -> Vec<&str> {
        Vec::new()
    }
}

pub const DEFAULT_SIZE: (f32, f32) = (1100.0, 720.0);
pub const MIN_SIZE: (f32, f32) = (360.0, 480.0);
/// Below this width the sidebar folds away and opens over the content.
pub const NARROW: f32 = 650.0;
pub const SIDEBAR_W: f32 = 250.0;
/// The most thumbnails a page draws.
pub const THUMBS: usize = 20;

/// The text fields, which keep the keyboard when what stands above them comes and goes.
pub static SEND_FIELD: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("send-text"));
pub static ADDRESS_FIELD: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("address"));
pub static FILE_LIST: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("phone-files"));
/// Where the keyboard starts in a dialog that deletes.
pub static CANCEL: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("dialog-cancel"));
/// How often this computer says that it is here while the Add page is shown.
const ANNOUNCE_EVERY: Duration = Duration::from_secs(5);
/// How long a phone has to answer at a typed address.
pub const DIAL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    Add,
    Phone(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Overview,
    Files,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Drawer {
    Settings,
    Shortcuts,
    About,
}

#[derive(Debug, Clone)]
pub enum Dialog {
    Delete {
        device: String,
        paths: Vec<String>,
        entries: Vec<PhoneEntry>,
    },
    Unpair {
        id: String,
        name: String,
    },
    /// What to do when the phone stays silent.
    NotRinging,
}

/// How the daemon is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Daemon {
    Starting,
    Ready,
    Gone,
}

/// A copy from the phone that was asked for, so that it is not asked for twice.
#[derive(Debug, Clone)]
pub struct Copy {
    pub pressed: Instant,
    pub device: String,
    pub paths: Vec<String>,
    /// The transfer's number, once the daemon has answered.
    pub number: Option<u64>,
    /// A second press would still belong to a double click.
    pub settling: bool,
}

/// A file asked for to look at, while it is on the way.
#[derive(Debug, Clone)]
pub struct Looking {
    pub serial: u32,
    pub device: String,
    /// The folder it was asked for in; leaving that gives it up.
    pub folder: String,
    pub path: String,
    pub name: String,
    /// It has taken long enough to have a row.
    pub slow: bool,
}

/// A typed address that no phone has answered yet.
#[derive(Debug, Clone)]
pub struct Dialing {
    serial: u32,
    pub address: String,
    /// The phones that were connected when it was asked.
    connected: Vec<String>,
}

/// How often the picture folder is read while pictures are arriving.
const READ_EVERY: Duration = Duration::from_secs(3);

/// What is loaded for the phone whose page is open.
#[derive(Debug, Default)]
pub struct Phone {
    pub id: String,
    pub pictures: Option<PictureSettings>,
    pub status: PictureStatus,
    pub clipboard: Option<ClipboardSettings>,
    pub thumbs: Vec<Thumb>,
    /// The picture folder is being read; again afterwards when `stale`.
    pub reading: bool,
    pub stale: bool,
    pub read_at: Option<Instant>,
    /// The link or text typed to be sent.
    pub text: String,
}

/// A picture on the clipboard.
struct Png(Vec<u8>);

impl AsMimeTypes for Png {
    fn available(&self) -> Cow<'static, [String]> {
        Cow::Owned(vec!["image/png".to_string()])
    }

    fn as_bytes(&self, mime_type: &str) -> Option<Cow<'static, [u8]>> {
        (mime_type == "image/png").then(|| Cow::Owned(self.0.clone()))
    }
}

/// How far files dragged from another program are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DropStep {
    Over,
    Left,
    LetGo,
}

#[derive(Debug, Clone)]
pub enum Message {
    Daemon(Event),
    Go(Page),
    Show(View),
    Command(Command),
    Key {
        key: Key,
        physical: keyboard::key::Physical,
        modifiers: keyboard::Modifiers,
        /// A widget took the key press.
        captured: bool,
        repeat: bool,
    },
    Modifiers(keyboard::Modifiers),
    Surface(cosmic::surface::Action<Message>),
    ToggleSidebar,
    CloseDrawer,

    Devices(Vec<Device>),
    History(Vec<Entry>),
    Transfers(Vec<Transfer>),
    DownloadDir(String),
    /// The name phones see this computer under.
    ComputerName(String),
    Pictures(String, Option<PictureSettings>, PictureStatus),
    Clipboard(String, Option<ClipboardSettings>),
    Thumbs(String, String, Vec<Thumb>, bool),
    Listing(u64, Result<(String, Vec<String>, Vec<PhoneEntry>), String>),
    Preview(PreviewKey, Option<Small>),

    Pair(String),
    /// The phone and the code that was shown.
    Accept(String, String),
    Reject(String),
    AddressInput(String),
    AddressSubmit,
    Retry,
    /// The time to find a phone is over, for the look with this number.
    LookedLong(u32),
    /// Shows all of the recent list, or its first lines.
    RecentAll(bool),
    /// The phone with this name was asked to ring.
    Ringing(String, Result<(), String>),
    NotRinging,
    CheckPictures,

    TextInput(String),
    SendText,
    TextSent(String, Result<String, String>),
    ChooseFiles,
    ChooseFilesInto,
    /// Files for the phone with this id, into the folder given or where their kind belongs.
    Dropped(String, Vec<PathBuf>, Option<String>),
    DropStep(DropStep),
    Cancel(u64),
    CancelSend(String),
    /// The daemon's answer for one file of a phone's batch.
    Started(String, String, Result<u64, String>),
    CopyStarted(Instant, Result<u64, String>),
    CopySettled(Instant),
    /// A file asked for to look at has taken a while.
    LookSlow(u32),
    /// The program to show it with, and the copy to show.
    Looked(u32, Result<(PathBuf, PathBuf), String>),
    CancelLook,
    /// An address was refused, or had its time to answer.
    Dialed(u32, Result<(), String>),
    Announce,

    CopyPictures(bool),
    OlderPictures(bool),
    ChoosePictureFolder,
    PictureFolder(String, Option<PathBuf>),
    ChooseDownloadDir,
    DownloadDirChosen(Option<PathBuf>),
    Clipboards(ClipboardSettings),
    OpenPath(PathBuf),
    /// The right button on a picture or a received file.
    FileRight(PathBuf),
    /// The file manager was asked; nothing more to do.
    Shown,
    OpenLink(String),
    Copy(String),
    CopyPicture(PathBuf),
    /// The picture as a PNG, if it could be read.
    PictureReady(Option<Vec<u8>>),

    SortBy(Column),
    ShowInPanel(bool),
    /// The left button went down on an entry, and up on it.
    RowPress(usize),
    RowRelease(usize),
    /// The press has moved far enough to drag.
    DragBegin,
    /// The folder that shows the phone's storage, for the drag of this number.
    DragReady(u64, Result<String, String>),
    /// The files are on the pointer.
    DragOut,
    /// The button went up without a drag.
    DragEnd,
    RowCheck(usize),
    /// A press on the list beside its entries.
    RowNone,
    RowRight(usize),
    RowDouble(usize),
    RowHover(usize, bool),
    Scrolled(f32, f32),
    Folder(String),
    DismissKept,

    AskUnpair(String),
    Confirm,
    Dismiss,
    /// What a delete in this folder of the phone with this id came to.
    Deleted(String, String, Result<Deletion, String>),

    Called(Result<(), String>),
    CloseToast(ToastId),
    Quit,
}

pub struct App {
    pub core: Core,
    pub page: Page,
    pub view: View,
    pub devices: Vec<Device>,
    pub daemon: Daemon,
    pub proxy: Option<Proxy<'static>>,
    /// The daemon's list of devices has arrived at least once.
    pub listed: bool,
    /// Whether the panel icon is in the panel; `None` when the panel's lists cannot be read.
    pub in_panel: Option<bool>,
    pub download_dir: String,
    pub computer: String,
    /// The Add page has looked for phones this long without one.
    pub looked_long: bool,
    pub searches: u32,
    /// What was wrong with the address typed last.
    pub address_note: Option<String>,
    /// The whole of the recent list is shown.
    pub recent_all: bool,
    pub history: Vec<Entry>,
    pub transfers: Vec<Transfer>,
    pub phone: Phone,
    pub files: Files,
    /// Small pictures of the phone's pictures.
    pub previews: Previews,
    pub address: String,
    pub drawer: Option<Drawer>,
    pub dialog: Option<Dialog>,
    pub width: f32,
    pub height: f32,
    pub sidebar_open: bool,
    pub modifiers: keyboard::Modifiers,
    pub military: bool,
    pub about: widget::about::About,
    pub menus: Menus<Message>,
    pub keys: HashMap<KeyBind, Command>,
    pub menu_keys: HashMap<KeyBind, Command>,
    /// The entry the button is down on.
    pub pressed: Option<Pressed>,
    pub drag: Option<Drag>,
    /// Files of another program are held over the drop area.
    pub dropping: bool,
    pub drags: u64,
    /// Where the daemon mounts the phones' folders, once it has said.
    pub mounts: Option<PathBuf>,
    /// The file the context menu is about.
    pub pressed_file: Option<PathBuf>,
    pub prefs: Prefs,
    pub toasts: Toasts<Message>,
    /// The phones that are deleting something.
    pub deleting: Vec<String>,
    /// The files on their way, by phone.
    pub sending: HashMap<String, Batch>,
    pub copies: Vec<Copy>,
    pub dialing: Option<Dialing>,
    dials: u32,
    pub looking: Option<Looking>,
    pub looks: u32,
    /// The link or text typed for a phone whose page is not open.
    drafts: HashMap<String, String>,
    /// The device whose pair request is shown.
    pub asking: Option<String>,
    /// The pair request answered or withdrawn here.
    answered: Option<String>,
}

/// The entry the button is down on.
#[derive(Debug, Clone, Copy)]
pub struct Pressed {
    pub index: usize,
    /// The click waits for the release, as the press may be the start of a drag.
    pub waits: bool,
}

/// A drag that has begun and whose files are not on the pointer yet, or have just got there.
#[derive(Debug)]
pub struct Drag {
    pub serial: u64,
    /// The paths on the phone.
    pub paths: Vec<String>,
    pub label: String,
    pub load: Option<ui::drag::Load>,
}

/// Whether a closed surface ends the app. libcosmic reports every surface that closes, popup
/// menus included, so only the main window counts. With no main window known, any close does.
pub fn closing_ends_app(closed: window::Id, main: Option<window::Id>) -> bool {
    main.is_none_or(|m| m == closed)
}

impl App {
    pub fn toast(&mut self, text: String) -> Task<Message> {
        self.toasts
            .push(Toast::new(text).duration(Duration::from_secs(5)))
            .map(cosmic::Action::App)
    }

    /// The device whose page is open.
    pub fn device(&self) -> Option<&Device> {
        let Page::Phone(id) = &self.page else {
            return None;
        };
        self.devices.iter().find(|d| &d.id == id)
    }

    pub fn files_offered(&self) -> bool {
        self.device().is_none_or(Device::offers_files)
    }

    /// The view on screen. A phone without files shows the overview, whatever was chosen.
    pub fn view_open(&self) -> View {
        if self.files_offered() {
            self.view
        } else {
            View::Overview
        }
    }

    /// The folder to list: the one shown, else the one this phone showed last.
    pub fn start_folder(&self) -> String {
        if !self.files.path.is_empty() {
            return self.files.path.clone();
        }
        let id = self.device().map_or("", |d| d.id.as_str());
        self.prefs.folders.get(id).cloned().unwrap_or_default()
    }

    pub fn narrow(&self) -> bool {
        self.width < NARROW
    }

    /// Opens a phone's page or the Add page, and reads what it shows.
    pub fn go(&mut self, page: Page) -> Task<Message> {
        if self.narrow() {
            self.sidebar_open = false;
        }
        self.dialog = None;
        if self.page == page {
            return Task::none();
        }
        self.page = page;
        self.remember();
        match &self.page {
            Page::Add => self.look_for_phones(),
            Page::Phone(id) => {
                if self.phone.id != *id {
                    let text = std::mem::take(&mut self.phone.text);
                    self.drafts.insert(self.phone.id.clone(), text);
                    self.phone = Phone {
                        id: id.clone(),
                        text: self.drafts.remove(id).unwrap_or_default(),
                        ..Phone::default()
                    };
                    self.files = Files {
                        view_h: self.height,
                        sort: self.prefs.sort,
                        // A listing still on its way is another phone's.
                        asked: self.files.asked + 1,
                        ..Files::default()
                    };
                }
                Task::batch([self.load_phone(), self.load_view()])
            }
        }
    }

    pub fn remember(&mut self) {
        self.prefs.phone = match &self.page {
            Page::Add => String::new(),
            Page::Phone(id) => id.clone(),
        };
        self.prefs.files = self.view == View::Files;
        (self.prefs.width, self.prefs.height) = (self.width, self.height);
        self.prefs.save();
    }

    /// The daemon's list of devices arrived: says how a pair request ended, sees to a new one,
    /// and keeps the page on a phone that is still paired.
    fn devices(&mut self, devices: Vec<Device>) -> Task<Message> {
        let first_list = self.devices.is_empty();
        let shown = |app: &App| {
            model::pending(&app.devices, app.asking.as_deref()).map(|d| (d.id.clone(), d.pair))
        };
        let pending = shown(self);
        self.devices = devices;
        let now = shown(self);
        self.asking = now.as_ref().map(|(id, _)| id.clone());
        self.dial_answered();

        let mut note = Task::none();
        if let Some((id, pair)) = &pending {
            let now = self.devices.iter().find(|d| d.id == *id).map(|d| d.pair);
            if matches!(now, None | Some(Pair::Unpaired)) && self.answered.as_ref() != Some(id) {
                note = self.toast(match pair {
                    Pair::Requested => fl!("pairing-no-answer"),
                    _ => fl!("pairing-ended"),
                });
            }
        }
        let asking = now.filter(|(_, pair)| *pair == Pair::Incoming).map(|p| p.0);
        let asked_now = asking.filter(|id| pending.as_ref().is_none_or(|p| p.0 != *id));

        let paired = model::paired(&self.devices);
        let is_paired = |id: &str| paired.iter().any(|d| d.id == id);
        // The phone that was just paired gets the window.
        let new = pending.map(|p| p.0).filter(|id| is_paired(id));
        let page = match (&self.page, new) {
            _ if asked_now.is_some() => Page::Add,
            (_, Some(id)) => Page::Phone(id),
            (Page::Phone(id), _) if is_paired(id) => Page::Phone(id.clone()),
            (Page::Phone(_), _) => {
                let next = paired.first().map(|d| Page::Phone(d.id.clone()));
                next.unwrap_or(Page::Add)
            }
            (Page::Add, _) if first_list && !paired.is_empty() => {
                let wanted = paired.iter().find(|d| d.id == self.prefs.phone);
                let open = wanted
                    .or_else(|| paired.iter().find(|d| d.reachable))
                    .or(paired.first());
                open.map_or(Page::Add, |d| Page::Phone(d.id.clone()))
            }
            (Page::Add, _) => Page::Add,
        };
        if page != self.page {
            return Task::batch([note, self.go(page)]);
        }
        // A phone that came back shows its files again.
        let back = self.device().is_some_and(|d| d.reachable)
            && self.view_open() == View::Files
            && (self.files.path.is_empty() || self.files.error.is_some())
            && self.files.loading.is_none();
        if back {
            return Task::batch([note, self.list_folder(self.start_folder())]);
        }
        note
    }

    /// A phone that has connected since an address was typed is the answer to it.
    fn dial_answered(&mut self) {
        let Some(dialing) = &self.dialing else {
            return;
        };
        let new = |d: &Device| d.reachable && !dialing.connected.contains(&d.id);
        if self.devices.iter().any(new) {
            if self.address == dialing.address {
                self.address.clear();
            }
            self.dialing = None;
        }
    }

    pub fn dial(&mut self) -> Task<Message> {
        let address = self.address.clone();
        let waiting = self.dialing.as_ref().is_some_and(|d| d.address == address);
        if address.trim().is_empty() || waiting {
            return Task::none();
        }
        self.dials += 1;
        let connected = self.devices.iter().filter(|d| d.reachable);
        self.dialing = Some(Dialing {
            serial: self.dials,
            address: address.clone(),
            connected: connected.map(|d| d.id.clone()).collect(),
        });
        self.connect_address(self.dials, address)
    }

    /// A batch ends with one message, and the folder it went into is listed again.
    pub fn batch_ended(&mut self, id: &str) -> Task<Message> {
        if !self.sending.get(id).is_some_and(Batch::done) {
            return Task::none();
        }
        let Some(batch) = self.sending.remove(id) else {
            return Task::none();
        };
        let note = self.toast(crate::say::batch(&batch));
        let path = &self.files.path;
        let shown = self.view_open() == View::Files
            && self.files.device == id
            && self.files.loading.is_none()
            && batch.sent > 0
            && batch.folders.iter().any(|f| match f {
                Some(folder) => folder == path,
                None => path.ends_with("/Download") || path.ends_with("/DCIM/Camera"),
            });
        if shown {
            return Task::batch([note, self.list_folder(path.clone())]);
        }
        note
    }

    /// The daemon's transfers arrived. Files on their way that no drop or choice here started,
    /// as after a start of the window, get a row as well.
    fn transfers(&mut self, transfers: Vec<Transfer>) {
        for t in transfers.iter().filter(|t| t.sending) {
            let batch = self
                .sending
                .entry(t.device.clone())
                .or_insert_with(Batch::adopted);
            if batch.adopted && !batch.numbers.contains(&t.number) {
                batch.add(t.name.clone());
                batch.numbers.insert(t.number);
            }
        }
        self.sending
            .retain(|_, b| !b.adopted || transfers.iter().any(|t| b.numbers.contains(&t.number)));
        self.transfers = transfers;
        // A copy that is over holds no button gray.
        let running = &self.transfers;
        self.copies.retain(|c| {
            c.settling
                || c.number
                    .is_none_or(|n| running.iter().any(|t| t.number == n))
        });
    }

    fn on_signal(&mut self, signal: Signal) -> Task<Message> {
        match signal {
            Signal::Devices => self.fetch_devices(),
            Signal::History => self.fetch_history(),
            Signal::Progress {
                transfer,
                done,
                total,
                files,
            } => match self.transfers.iter_mut().find(|t| t.number == transfer) {
                Some(t) => {
                    (t.done, t.total, t.files) = (done, total, files);
                    Task::none()
                }
                None => self.fetch_transfers(),
            },
            Signal::Sent { id, name } => {
                if let Some(batch) = self.sending.get_mut(&id) {
                    batch.sent(&name);
                }
                // It is counted as sent, so it is no longer part of what is under way.
                let over = |t: &Transfer| {
                    t.sending && t.device == id && t.name == name && t.done == t.total
                };
                if let Some(i) = self.transfers.iter().position(over) {
                    self.transfers.remove(i);
                }
                Task::batch([self.batch_ended(&id), self.fetch_transfers()])
            }
            Signal::SendFailed { id, code } => {
                if let Some(batch) = self.sending.get_mut(&id) {
                    batch.failed(crate::say::send(&code));
                }
                Task::batch([self.batch_ended(&id), self.fetch_transfers()])
            }
            Signal::Copied {
                copied,
                failed,
                code,
            } => {
                let note = self.copy_ended(copied, failed, &code);
                Task::batch([note, self.fetch_transfers()])
            }
            Signal::Clipboard { id } if id == self.phone.id => self.fetch_clipboard(),
            Signal::Pictures { id } if id == self.phone.id => self.fetch_pictures(),
            Signal::PicturesChecked { id } if id == self.phone.id => {
                Task::batch([self.fetch_pictures(), self.read_pictures()])
            }
            Signal::PictureProgress {
                id,
                done,
                total,
                bytes_done,
                bytes_total,
            } if id == self.phone.id => {
                let status = &mut self.phone.status;
                (status.busy, status.done, status.total) = (done < total, done, total);
                (status.bytes_done, status.bytes_total) = (bytes_done, bytes_total);
                // The pictures that have arrived show while the rest are on the way, the folder
                // being read every few seconds at most.
                let read = self.phone.read_at.is_some_and(|t| t.elapsed() < READ_EVERY);
                if read && done < total {
                    return Task::none();
                }
                self.read_pictures()
            }
            _ => Task::none(),
        }
    }

    /// Escape closes the top thing only.
    fn escape(&mut self, captured: bool) -> Task<Message> {
        if self.menus.escape(captured) {
            return Task::none();
        }
        if self.dialog.is_some() {
            self.dialog = None;
        } else if self.drawer.is_some() {
            self.drawer = None;
        } else if self.narrow() && self.sidebar_open {
            self.sidebar_open = false;
        } else if !captured {
            self.files.selected.clear();
        }
        Task::none()
    }

    fn key(
        &mut self,
        key: Key,
        physical: keyboard::key::Physical,
        modifiers: keyboard::Modifiers,
        captured: bool,
        repeat: bool,
    ) -> Task<Message> {
        self.modifiers = modifiers;
        if key == Key::Named(Named::Escape) {
            return self.escape(captured);
        }
        // What a text field or a button took is not the window's.
        if captured || self.dialog.is_some() {
            return Task::none();
        }
        let found = self
            .keys
            .iter()
            .find(|(bind, _)| bind.matches(modifiers, &key, Some(&physical)));
        match found.map(|(_, c)| *c) {
            Some(c) if !repeat || c.repeats() => self.command(c),
            _ => Task::none(),
        }
    }
}

impl Drop for App {
    /// The runtime is gone when the last window closes, and the bus proxy needs one to end. The
    /// process ends with it.
    fn drop(&mut self) {
        std::mem::forget(self.proxy.take());
    }
}

impl Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = Cli;
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(mut core: Core, _flags: Cli) -> (Self, Task<Message>) {
        crate::fl::init();
        core.set_header_title(APP_NAME.to_string());
        core.set_keyboard_nav(true);
        // The sidebar is the app's own. libcosmic keeps room for its navigation bar otherwise.
        core.nav_bar_set_toggled(false);
        let prefs = Prefs::load();
        let (menus, menu_actions) = Menus::new("heliograph-menu");
        let width = if prefs.width > 0.0 {
            prefs.width
        } else {
            DEFAULT_SIZE.0
        };
        let height = if prefs.height > 0.0 {
            prefs.height
        } else {
            DEFAULT_SIZE.1
        };
        let app = App {
            core,
            page: Page::Add,
            view: if prefs.files {
                View::Files
            } else {
                View::Overview
            },
            devices: vec![],
            daemon: Daemon::Starting,
            proxy: None,
            listed: false,
            in_panel: None,
            download_dir: String::new(),
            computer: String::new(),
            looked_long: false,
            searches: 0,
            address_note: None,
            recent_all: false,
            history: vec![],
            transfers: vec![],
            phone: Phone::default(),
            files: Files {
                view_h: height,
                sort: prefs.sort,
                ..Files::default()
            },
            previews: Previews::default(),
            address: String::new(),
            drawer: None,
            dialog: None,
            width,
            height,
            sidebar_open: width >= NARROW,
            modifiers: keyboard::Modifiers::empty(),
            military: crate::format::military_time(),
            about: ui::help::about(),
            menus,
            keys: keys::binds(),
            menu_keys: keys::menu_keys(),
            pressed: None,
            drag: None,
            dropping: false,
            drags: 0,
            mounts: None,
            pressed_file: None,
            prefs,
            toasts: Toasts::new(Message::CloseToast),
            deleting: vec![],
            sending: HashMap::new(),
            copies: vec![],
            dialing: None,
            dials: 0,
            looking: None,
            looks: 0,
            drafts: HashMap::new(),
            asking: None,
            answered: None,
        };
        cosmic_ext_log::debug!("window-open", "The window has started");
        (app, menu_actions)
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        self.menus.closed(id);
        closing_ends_app(id, self.core.main_window_id()).then_some(Message::Quit)
    }

    fn on_window_resize(&mut self, id: window::Id, width: f32, height: f32) {
        if self.core.main_window_id() != Some(id) {
            return;
        }
        let narrow = self.narrow();
        (self.width, self.height) = (width, height);
        // A list that fits reports no height of its own. The window's is never less than the
        // list's, and a list that scrolls reports the true one.
        self.files.view_h = height;
        if narrow != self.narrow() {
            self.sidebar_open = !self.narrow();
        }
    }

    fn header_start(&self) -> Vec<Element<'_, Message>> {
        ui::header_start(self)
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        ui::dialog::view(self)
    }

    fn subscription(&self) -> Subscription<Message> {
        let keys = event::listen_with(|event, status, _| match event {
            cosmic::iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key,
                physical_key,
                modifiers,
                repeat,
                ..
            }) => Some(Message::Key {
                key,
                physical: physical_key,
                modifiers,
                captured: status == event::Status::Captured,
                repeat,
            }),
            cosmic::iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
                Some(Message::Modifiers(m))
            }
            // The keys let go while another window has the keyboard are not reported to this one.
            cosmic::iced::Event::Window(window::Event::Unfocused) => {
                Some(Message::Modifiers(keyboard::Modifiers::empty()))
            }
            _ => None,
        });
        let mut all = vec![client::subscription().map(Message::Daemon), keys];
        // A phone that looks for this computer finds it while the page that pairs one is shown.
        if self.page == Page::Add && self.proxy.is_some() {
            all.push(cosmic::iced::time::every(ANNOUNCE_EVERY).map(|_| Message::Announce));
        }
        Subscription::batch(all)
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        self.sync_files();
        let task = self.handle(message);
        self.sync_files();
        Task::batch([task, self.leave_look(), self.fetch_previews()])
    }

    fn view(&self) -> Element<'_, Message> {
        widget::toaster(&self.toasts, ui::content(self))
    }
}

impl App {
    fn handle(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Daemon(Event::Ready(p)) => {
                self.proxy = Some(p);
                self.daemon = Daemon::Ready;
                self.devices.clear();
                return Task::batch([
                    self.fetch_devices(),
                    self.fetch_history(),
                    self.fetch_transfers(),
                    self.fetch_download_dir(),
                    self.fetch_computer_name(),
                    self.load_phone(),
                    if self.page == Page::Add {
                        self.look_for_phones()
                    } else {
                        Task::none()
                    },
                ]);
            }
            Message::Daemon(Event::Signal(s)) => return self.on_signal(s),
            Message::Daemon(Event::Lost) => {
                self.daemon = Daemon::Gone;
                self.proxy = None;
                self.transfers.clear();
                self.sending.clear();
                self.copies.clear();
                self.deleting.clear();
                self.dialing = None;
                self.looking = None;
                self.dialog = None;
                for d in &mut self.devices {
                    d.reachable = false;
                }
            }
            Message::Go(p) => return self.go(p),
            Message::Show(v) => return self.show(v),
            Message::Command(c) => return self.command(c),
            Message::Key {
                key,
                physical,
                modifiers,
                captured,
                repeat,
            } => return self.key(key, physical, modifiers, captured, repeat),
            Message::Modifiers(m) => self.modifiers = m,
            Message::Surface(a) => self.menus.send(a),
            Message::ToggleSidebar => self.sidebar_open = !self.sidebar_open,
            Message::CloseDrawer => self.drawer = None,
            Message::Devices(d) => {
                self.listed = true;
                return self.devices(d);
            }
            Message::History(h) => self.history = h,
            Message::Transfers(t) => self.transfers(t),
            Message::DownloadDir(d) => self.download_dir = d,
            Message::ComputerName(name) => self.computer = name,
            Message::LookedLong(look) => self.looked_long |= look == self.searches,
            Message::RecentAll(all) => self.recent_all = all,
            Message::Ringing(name, Ok(())) => {
                let toast = Toast::new(fl!("ringing", name = name))
                    .duration(Duration::from_secs(10))
                    .action(fl!("not-ringing"), |_| Message::NotRinging);
                return self.toasts.push(toast).map(cosmic::Action::App);
            }
            Message::Ringing(_, Err(e)) => return self.toast(crate::say::other(&e)),
            Message::NotRinging => self.dialog = Some(Dialog::NotRinging),
            Message::CheckPictures => {
                return self.act("CheckPictures", self.phone.id.clone());
            }
            Message::Pictures(id, settings, status) if id == self.phone.id => {
                self.phone.pictures = settings;
                self.phone.status = status;
                return self.read_pictures();
            }
            Message::Clipboard(id, c) if id == self.phone.id => self.phone.clipboard = c,
            Message::Thumbs(id, folder, thumbs, last) if id == self.phone.id => {
                self.phone.reading = !last;
                if self.phone.pictures.as_ref().map(|p| &p.folder) == Some(&folder) {
                    self.phone.thumbs = thumbs;
                }
                if last && std::mem::take(&mut self.phone.stale) {
                    return self.read_pictures();
                }
            }
            Message::Pictures(..) | Message::Clipboard(..) | Message::Thumbs(..) => {}
            Message::Listing(asked, result) if asked == self.files.asked => match result {
                Ok((path, roots, entries)) => {
                    let other = path != self.files.path;
                    if other {
                        self.previews.retry();
                    }
                    self.files.show(path, roots, entries);
                    self.files.grid = self.prefs.grid(self.files.mostly_pictures());
                    let path = self.files.path.clone();
                    let device = self.files.device.clone();
                    if self.prefs.folders.get(&device) != Some(&path) {
                        self.prefs.folders.insert(device, path);
                        self.prefs.save();
                    }
                    if other {
                        return crate::actions::scroll_files(0.0);
                    }
                }
                Err(code) => {
                    // A remembered folder that is gone gives way to the usual first one.
                    let gone = matches!(code.as_str(), "not-found" | "outside");
                    if gone
                        && self.files.roots.is_empty()
                        && self.prefs.folders.remove(&self.files.device).is_some()
                    {
                        return self.list_folder(String::new());
                    }
                    // The folder asked for stays, so that the way up and another try work.
                    if let Some(path) = self.files.loading.take().filter(|p| !p.is_empty()) {
                        self.files.path = path;
                    }
                    self.files.entries.clear();
                    self.files.selected.clear();
                    self.files.cursor = None;
                    self.files.scroll_y = 0.0;
                    self.files.error = Some(code);
                }
            },
            Message::Listing(..) => {}
            Message::Preview(key, picture) => self.previews.arrived(key, picture),
            Message::Pair(id) => {
                self.answered = None;
                return self.act("Pair", id);
            }
            Message::Accept(id, code) => return self.call("AcceptPair", (id, code)),
            Message::Reject(id) => {
                self.answered = Some(id.clone());
                return self.act("RejectPair", id);
            }
            Message::AddressInput(s) => {
                self.address = s;
                self.address_note = None;
            }
            Message::AddressSubmit => return self.dial(),
            Message::Announce => return self.announce(),
            Message::Dialed(serial, result) => {
                let Some(dialing) = self.dialing.take_if(|d| d.serial == serial) else {
                    return Task::none();
                };
                self.address_note = Some(match result {
                    Ok(()) => fl!("address-no-answer", address = dialing.address),
                    Err(e) => crate::say::other(&e),
                });
            }
            Message::Retry => {
                self.previews.retry();
                return self.load_view();
            }
            Message::TextInput(s) => self.phone.text = s,
            Message::SendText => return self.send_text(),
            Message::TextSent(text, result) => match result {
                Ok(kind) => {
                    if self.phone.text == text {
                        self.phone.text.clear();
                    }
                    let note = if kind == "link" {
                        fl!("link-sent")
                    } else {
                        fl!("text-sent")
                    };
                    return self.toast(note);
                }
                Err(e) => return self.toast(crate::say::other(&e)),
            },
            Message::ChooseFiles => return self.choose_files(None),
            Message::ChooseFilesInto => {
                return self.choose_files(Some(self.files.path.clone()));
            }
            Message::DropStep(step) => {
                cosmic_ext_log::debug!("drop", "Files over the drop area: {step:?}");
                self.dropping = step == DropStep::Over;
            }
            Message::Dropped(id, mut paths, folder) => {
                // The phone's own files, dragged out and let go here, stay where they are.
                if let Some(mounts) = &self.mounts {
                    paths.retain(|p| !p.starts_with(mounts));
                }
                return self.send_files(id, paths, folder);
            }
            Message::Cancel(transfer) => return self.cancel_copy(transfer),
            Message::CancelSend(id) => return self.cancel_sends(&id),
            Message::Started(id, name, result) => return self.started(id, name, result),
            Message::CopyStarted(pressed, result) => return self.copy_started(pressed, result),
            Message::CopySettled(pressed) => {
                for c in self.copies.iter_mut().filter(|c| c.pressed == pressed) {
                    c.settling = false;
                }
            }
            Message::LookSlow(serial) => return self.look_slow(serial),
            Message::Looked(serial, result) => return self.looked(serial, result),
            Message::CancelLook => return self.cancel_look(),
            Message::CopyPictures(on) => return self.copy_pictures(on),
            Message::OlderPictures(on) => return self.older_pictures(on),
            Message::ChoosePictureFolder => {
                let id = self.phone.id.clone();
                return self.choose_folder(move |f| Message::PictureFolder(id, f));
            }
            Message::PictureFolder(id, Some(folder)) => {
                return self.set_picture_folder(id, folder);
            }
            Message::ChooseDownloadDir => {
                return self.choose_folder(Message::DownloadDirChosen);
            }
            Message::DownloadDirChosen(Some(folder)) => return self.set_download_dir(folder),
            Message::PictureFolder(_, None) | Message::DownloadDirChosen(None) => {}
            Message::Clipboards(settings) => return self.set_clipboard(settings),
            Message::Shown => {}
            Message::FileRight(p) => self.pressed_file = Some(p),
            Message::OpenPath(p) if p.exists() => crate::viewer::open_here(p),
            Message::OpenPath(_) => return self.toast(fl!("open-gone")),
            Message::OpenLink(l) => {
                if heliograph_core::share::is_link(&l) || l.starts_with("https://") {
                    crate::viewer::open_here(l);
                }
            }
            Message::Copy(text) => {
                let note = self.toast(fl!("copied"));
                return Task::batch([cosmic::iced::clipboard::write(text), note]);
            }
            Message::CopyPicture(path) => return self.copy_picture(path),
            Message::PictureReady(Some(png)) => {
                let note = self.toast(fl!("copied"));
                return Task::batch([cosmic::iced::clipboard::write_data(Png(png)), note]);
            }
            Message::PictureReady(None) => return self.toast(fl!("picture-not-copied")),
            Message::ShowInPanel(on) => {
                let changed = crate::panel::show(on);
                self.in_panel = crate::panel::shown();
                if let Err(e) = changed {
                    cosmic_ext_log::error!(
                        "panel-unchanged",
                        "The panel was not changed: {}",
                        e.kind()
                    );
                    return self.toast(fl!("panel-failed"));
                }
            }
            Message::SortBy(column) => self.sort_by(column),
            Message::RowPress(i) => return self.row_press(i),
            Message::RowRelease(i) => return self.row_release(i),
            Message::DragBegin => return self.drag_begin(),
            Message::DragReady(serial, folder) => return self.drag_ready(serial, folder),
            Message::DragOut | Message::DragEnd => (self.pressed, self.drag) = (None, None),
            Message::RowCheck(i) => {
                // A box that is checked always unchecks.
                let range = self.modifiers.shift() && !self.files.selected.contains(&i);
                self.files.click(i, true, range);
            }
            Message::RowNone => self.files.selected.clear(),
            Message::RowRight(i) => self.files.right_click(i),
            Message::RowDouble(i) => return self.row_double(i),
            Message::RowHover(i, over) => {
                if over {
                    self.files.hover = Some(i);
                } else if self.files.hover == Some(i) {
                    self.files.hover = None;
                }
            }
            Message::Scrolled(y, height) => {
                self.files.scroll_y = y;
                self.files.view_h = height;
            }
            Message::Folder(path) => return self.list_folder(path),
            Message::DismissKept => self.files.kept.clear(),
            Message::AskUnpair(id) => {
                let name = self.devices.iter().find(|d| d.id == id);
                if let Some(name) = name.map(|d| d.name.clone()) {
                    self.dialog = Some(Dialog::Unpair { id, name });
                    return widget::button::focus(CANCEL.clone());
                }
            }
            Message::Confirm => return self.confirm(),
            Message::Dismiss => self.dialog = None,
            Message::Deleted(device, folder, result) => {
                return self.deleted(device, folder, result);
            }
            Message::Called(Ok(())) => {}
            Message::Called(Err(e)) => return self.toast(crate::say::other(&e)),
            Message::CloseToast(id) => self.toasts.remove(id),
            Message::Quit => {
                self.remember();
                return cosmic::iced::exit();
            }
        }
        Task::none()
    }
}

/// The latest thumbnails of `folder`, read off the thread that draws.
pub fn thumbnails(id: String, folder: String, known: Vec<Thumb>) -> Task<Message> {
    cosmic::task::stream(
        gallery::load_aside(PathBuf::from(&folder), THUMBS, known).map(move |(thumbs, last)| {
            cosmic::Action::App(Message::Thumbs(id.clone(), folder.clone(), thumbs, last))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::iced::window::Id;

    #[test]
    fn only_the_main_window_closing_ends_the_app() {
        let main = Id::unique();
        let popup = Id::unique();
        assert!(closing_ends_app(main, Some(main)));
        assert!(
            !closing_ends_app(popup, Some(main)),
            "a popup closing must not end the app"
        );
        assert!(closing_ends_app(popup, None));
    }
}

//! The panel icon: a popup with one phone, its latest pictures and what is done with it most.
//! It asks the daemon through the same client as the window.

mod view;

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use cosmic::app::{Core, Task};
use cosmic::applet::token::subscription::{
    TokenRequest, TokenUpdate, activation_token_subscription,
};
use cosmic::cctk::sctk::reexports::calloop;
use cosmic::iced::core::keyboard::{Key, key::Named};
use cosmic::iced::core::window;
use cosmic::iced::{Rectangle, Subscription, event, keyboard, mouse};
use cosmic::surface::action::destroy_popup;
use cosmic::{Element, widget};
use futures::StreamExt;
use zbus::Proxy;

use crate::client::{self, Event, Signal};
use crate::gallery::{self, Thumb};
use crate::model::{self, Batch, Device, Note, PictureSettings};
use crate::notes::{self, Notes};
use crate::{APPLET_ID, fl, say, ui};

/// The pictures the popup shows.
const PICTURES: usize = 4;
/// The popup has the keyboard, and with it the clipboard, a moment after it opens.
const FOCUS: Duration = Duration::from_millis(200);

/// Runs the icon in the panel.
pub fn run() -> cosmic::iced::Result {
    fl::init();
    cosmic::applet::run::<Applet>(())
}

#[derive(Clone, Debug)]
pub enum Message {
    Daemon(Event),
    Devices(Vec<Device>),
    /// The settings, and why the last check did not get every picture.
    Pictures(String, Option<PictureSettings>, String),
    Thumbs(String, String, Vec<Thumb>, bool),
    /// The panel icon was pressed, at this place.
    Open(Rectangle),
    PopupClosed(window::Id),
    Surface(cosmic::surface::Action<Message>),
    Escape,
    /// What the phone with this id shows now.
    Notes(String, Option<(Vec<Note>, client::Icons)>),
    /// Whether something was cleared lately on the phone with this id.
    HasCleared(String, bool),
    Note(notes::Act),
    Replied(String, u64, Result<(), String>),
    NoteCalled(String, Result<(), String>),
    /// The pointer left the popup, or came back.
    PointerAway(bool),
    ReadClipboard,
    Clipboard(Option<String>),
    /// Another paired phone was chosen.
    Pick(String),
    Find,
    SendFiles,
    Chosen(String, Vec<PathBuf>),
    /// The daemon's answer for one file.
    Started(String, String, Result<u64, String>),
    SendCopied,
    TextSent(Result<String, String>),
    Called(Result<(), String>),
    OpenPicture(PathBuf),
    ShowPictures,
    OpenWindow,
    /// The window with the list of cleared notifications.
    OpenCleared,
    Token(TokenUpdate),
}

pub struct Applet {
    core: Core,
    popup_id: Option<window::Id>,
    proxy: Option<Proxy<'static>>,
    /// The daemon's list of devices has arrived.
    listed: bool,
    lost: bool,
    devices: Vec<Device>,
    /// The phone chosen in the open popup.
    picked: Option<String>,
    /// The settings of the pictures of the phone with this id.
    pictures: Option<(String, PictureSettings)>,
    /// Why the last check of that phone did not get every picture.
    trouble: String,
    thumbs: Vec<Thumb>,
    /// What each phone shows, by its id.
    notes: HashMap<String, Notes>,
    note_pictures: ui::notes::Pictures,
    /// The phone that something was cleared on lately.
    cleared: Option<String>,
    /// The picture folder is being read; again afterwards when `stale`.
    reading: bool,
    stale: bool,
    /// The text on the clipboard when the popup opened.
    copied: Option<String>,
    /// What became of the last thing sent from the popup.
    note: Option<String>,
    /// The files sent from here and on their way, by phone.
    sending: HashMap<String, Batch>,
    tokens: Option<calloop::channel::Sender<TokenRequest>>,
    /// What waits for its token to be started: a program and its argument.
    starting: Option<(OsString, Option<OsString>)>,
}

/// The phone the popup is about: the chosen one, else a connected one, else the first.
fn shown<'a>(devices: &'a [Device], picked: Option<&str>) -> Option<&'a Device> {
    let paired = model::paired(devices);
    picked
        .and_then(|id| paired.iter().find(|d| d.id == id))
        .or_else(|| paired.iter().find(|d| d.reachable))
        .or_else(|| paired.first())
        .copied()
}

async fn notification(words: &str, device: &str) -> zbus::Result<()> {
    let conn = zbus::Connection::session().await?;
    let hints: HashMap<&str, zbus::zvariant::Value<'_>> =
        HashMap::from([("desktop-entry", crate::APP_ID.into())]);
    let body = (
        crate::APP_NAME,
        0u32,
        crate::APP_ID,
        words,
        device,
        Vec::<&str>::new(),
        hints,
        -1i32,
    );
    conn.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &body,
    )
    .await
    .map(|_| ())
}

/// Starts `program`; `token` lets its window come forward.
fn launch((program, argument): (OsString, Option<OsString>), token: Option<String>) {
    let mut command = match argument {
        Some(what) if program == "xdg-open" => crate::viewer::opener(&what),
        argument => {
            let mut command = std::process::Command::new(program);
            command.args(argument);
            command
        }
    };
    command
        .stdin(std::process::Stdio::null())
        // The panel's sockets for this applet are not the other program's.
        .env_remove("WAYLAND_SOCKET")
        .env_remove("X_PRIVILEGED_WAYLAND_SOCKET");
    if let Some(token) = token {
        command
            .env("XDG_ACTIVATION_TOKEN", &token)
            .env("DESKTOP_STARTUP_ID", token);
    }
    match command.spawn() {
        Ok(mut child) => {
            std::thread::spawn(move || child.wait());
        }
        Err(e) => cosmic_ext_log::error!("not-started", "Heliograph did not start: {}", e.kind()),
    }
}

impl Applet {
    fn phone(&self) -> Option<&Device> {
        shown(&self.devices, self.picked.as_deref())
    }

    /// The settings of the shown phone's pictures.
    fn settings(&self) -> Option<&PictureSettings> {
        let id = &self.phone()?.id;
        self.pictures.as_ref().filter(|p| p.0 == *id).map(|p| &p.1)
    }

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

    fn fetch_devices(&self) -> Task<Message> {
        self.ask(|p| async move {
            match client::list(&p, "ListDevices", Device::from_dict).await {
                Ok(devices) => Message::Devices(devices),
                Err(e) => Message::Called(Err(e)),
            }
        })
    }

    fn fetch_pictures(&self) -> Task<Message> {
        let Some(id) = self.phone().map(|d| d.id.clone()) else {
            return Task::none();
        };
        self.ask(|p| async move {
            let (settings, status) = client::pictures(&p, &id).await;
            Message::Pictures(id, settings, status.error)
        })
    }

    fn fetch_notes(&self) -> Task<Message> {
        let Some(id) = self.phone().map(|d| d.id.clone()) else {
            return Task::none();
        };
        let known = self.note_pictures.keys().cloned().collect();
        let phone = id.clone();
        let cleared = self.ask(|p| async move {
            let list: Vec<model::Dict> = client::call(&p, "ClearedNotifications", &(&*phone,))
                .await
                .unwrap_or_default();
            Message::HasCleared(phone, !list.is_empty())
        });
        let notes = self.ask(|p| async move {
            let answer = client::notes(&p, &id, known).await;
            Message::Notes(id, answer)
        });
        Task::batch([notes, cleared])
    }

    fn note_act(&mut self, act: notes::Act) -> Task<Message> {
        let Some(id) = self.phone().map(|d| d.id.clone()) else {
            return Task::none();
        };
        let Some(list) = self.notes.get_mut(&id) else {
            return Task::none();
        };
        let opens = matches!(act, notes::Act::Reply(_));
        let call = list.act(act);
        if opens {
            return cosmic::widget::text_input::focus(ui::notes::REPLY_FIELD.clone());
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

    /// Reads the latest thumbnails for the open popup, one reading at a time.
    fn read_pictures(&mut self) -> Task<Message> {
        let Some(folder) = self.settings().filter(|s| s.on).map(|s| s.folder.clone()) else {
            self.thumbs.clear();
            return Task::none();
        };
        if self.popup_id.is_none() {
            return Task::none();
        }
        if self.reading {
            self.stale = true;
            return Task::none();
        }
        self.reading = true;
        let id = self.phone().map(|d| d.id.clone()).unwrap_or_default();
        let known = self.thumbs.clone();
        cosmic::task::stream(
            gallery::load_aside(PathBuf::from(&folder), PICTURES, known).map(
                move |(thumbs, last)| {
                    let thumbs = Message::Thumbs(id.clone(), folder.clone(), thumbs, last);
                    cosmic::Action::App(thumbs)
                },
            ),
        )
    }

    /// The popup is long closed by the time files arrive, so a notification says how it went.
    fn batch_ended(&mut self, id: &str) -> Task<Message> {
        if !self.sending.get(id).is_some_and(Batch::done) {
            return Task::none();
        }
        match self.sending.remove(id) {
            // The daemon tells of the ones that failed.
            Some(batch) if batch.failed == 0 || batch.canceled => {
                self.notify(say::batch(&batch), id)
            }
            Some(_) => Task::none(),
            None => Task::none(),
        }
    }

    /// Shows a desktop notification about the phone with this id.
    fn notify(&self, words: String, id: &str) -> Task<Message> {
        let device = self.devices.iter().find(|d| d.id == id);
        let device = device.map(|d| d.name.clone()).unwrap_or_default();
        cosmic::task::future(async move {
            if let Err(e) = notification(&words, &device).await {
                cosmic_ext_log::warning!(
                    "notification-failed",
                    "A notification could not be shown: {e}"
                );
            }
            Message::Called(Ok(()))
        })
    }

    fn close_popup(&mut self) -> Task<Message> {
        match self.popup_id {
            Some(id) => cosmic::task::message(cosmic::Action::Surface(destroy_popup(id))),
            None => Task::none(),
        }
    }

    fn open(&mut self, at: Rectangle) -> Task<Message> {
        if self.popup_id.is_some() {
            return self.close_popup();
        }
        let id = window::Id::unique();
        self.popup_id = Some(id);
        self.copied = None;
        self.note = None;
        // The popup stays with the phone it opened with.
        self.picked = self.phone().map(|d| d.id.clone());
        cosmic_ext_log::debug!("popup", "The popup has opened");
        Task::batch([
            view::open_popup(id, at),
            self.fetch_devices(),
            cosmic::task::future(async {
                tokio::time::sleep(FOCUS).await;
                Message::ReadClipboard
            }),
        ])
    }

    /// Starts a program once the panel has given a token for it, and closes the popup.
    fn start(&mut self, program: OsString, argument: Option<OsString>) -> Task<Message> {
        let what = (program, argument);
        match &self.tokens {
            Some(tokens) => {
                self.starting = Some(what);
                let _ = tokens.send(TokenRequest {
                    app_id: APPLET_ID.into(),
                    exec: String::new(),
                });
            }
            None => launch(what, None),
        }
        self.close_popup()
    }

    fn on_signal(&mut self, signal: Signal) -> Task<Message> {
        let ours = |id: &str| self.phone().is_some_and(|d| d.id == id);
        match signal {
            Signal::Devices => self.fetch_devices(),
            Signal::Notes { id } if ours(&id) => self.fetch_notes(),
            Signal::Pictures { id } | Signal::PicturesChecked { id } if ours(&id) => {
                self.fetch_pictures()
            }
            Signal::PictureProgress { id, .. } if ours(&id) => self.read_pictures(),
            Signal::Sent { id, name } => {
                if let Some(batch) = self.sending.get_mut(&id) {
                    batch.sent(&name);
                }
                self.batch_ended(&id)
            }
            Signal::SendFailed { id, code } => {
                if let Some(batch) = self.sending.get_mut(&id) {
                    batch.failed(say::send(&code));
                }
                self.batch_ended(&id)
            }
            _ => Task::none(),
        }
    }
}

impl Drop for Applet {
    /// The runtime is gone when the last window closes, and the bus proxy needs one to end. The
    /// process ends with it.
    fn drop(&mut self) {
        std::mem::forget(self.proxy.take());
    }
}

impl cosmic::Application for Applet {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = APPLET_ID;

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, _flags: ()) -> (Self, Task<Message>) {
        let applet = Applet {
            core,
            popup_id: None,
            proxy: None,
            listed: false,
            lost: false,
            devices: vec![],
            picked: None,
            pictures: None,
            trouble: String::new(),
            thumbs: vec![],
            notes: HashMap::new(),
            note_pictures: HashMap::new(),
            cleared: None,
            reading: false,
            stale: false,
            copied: None,
            note: None,
            sending: HashMap::new(),
            tokens: None,
            starting: None,
        };
        cosmic_ext_log::debug!("applet-ready", "The panel icon has started");
        (applet, Task::none())
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> {
        Some(Message::PopupClosed(id))
    }

    fn subscription(&self) -> Subscription<Message> {
        let tokens = activation_token_subscription(0).map(Message::Token);
        let escape = event::listen_with(|event, _, _| match event {
            cosmic::iced::Event::Mouse(mouse::Event::CursorLeft) => {
                Some(Message::PointerAway(true))
            }
            cosmic::iced::Event::Mouse(mouse::Event::CursorEntered) => {
                Some(Message::PointerAway(false))
            }
            cosmic::iced::Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                ..
            }) => Some(Message::Escape),
            _ => None,
        });
        Subscription::batch([client::subscription().map(Message::Daemon), tokens, escape])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Daemon(Event::Ready(p)) => {
                self.proxy = Some(p);
                self.lost = false;
                return self.fetch_devices();
            }
            Message::Daemon(Event::Signal(s)) => return self.on_signal(s),
            Message::Daemon(Event::Lost) => {
                self.proxy = None;
                self.sending.clear();
                self.lost = true;
                self.notes.values_mut().for_each(Notes::daemon_lost);
                for d in &mut self.devices {
                    d.reachable = false;
                }
            }
            Message::Devices(devices) => {
                self.listed = true;
                self.devices = devices;
                return Task::batch([self.fetch_pictures(), self.fetch_notes()]);
            }
            Message::Notes(id, Some((list, icons))) => {
                for (name, png) in icons {
                    self.note_pictures
                        .insert(name, ui::notes::Picture::new(png));
                }
                self.notes.entry(id).or_default().arrived(list);
            }
            Message::Notes(_, None) => {}
            Message::HasCleared(id, any) => self.cleared = any.then_some(id),
            Message::Note(act) => return self.note_act(act),
            Message::Replied(id, number, result) => {
                let why = result.err().map(|e| say::note(&e));
                let notes = self.notes.get_mut(&id);
                if let Some(why) = notes.and_then(|n| n.replied(number, why)) {
                    return self.notify(fl!("reply-not-sent", reason = why), &id);
                }
            }
            Message::PointerAway(away) => {
                self.notes.values_mut().for_each(|n| n.set_away(away));
            }
            Message::NoteCalled(_, Ok(())) => {}
            Message::NoteCalled(id, Err(e)) => {
                if let Some(notes) = self.notes.get_mut(&id) {
                    notes.refused();
                }
                self.note = Some(say::note(&e));
                return self.fetch_notes();
            }
            Message::Pictures(id, settings, trouble) => {
                if self.phone().is_some_and(|d| d.id == id) {
                    self.pictures = settings.map(|s| (id, s));
                    self.trouble = trouble;
                    return self.read_pictures();
                }
            }
            Message::Thumbs(id, folder, thumbs, last) => {
                self.reading = !last;
                let asked = self.phone().is_some_and(|d| d.id == id)
                    && self.settings().is_some_and(|s| s.folder == folder);
                if asked {
                    self.thumbs = thumbs;
                }
                if last && (std::mem::take(&mut self.stale) || !asked) {
                    return self.read_pictures();
                }
            }
            Message::Open(at) => return self.open(at),
            Message::PopupClosed(id) => {
                if self.popup_id == Some(id) {
                    self.popup_id = None;
                    self.picked = None;
                    self.note = None;
                    self.copied = None;
                    self.notes.values_mut().for_each(Notes::left);
                    // The next opening shows the connected phone again.
                    return Task::batch([self.fetch_pictures(), self.fetch_notes()]);
                }
            }
            Message::Surface(action) => {
                return cosmic::task::message(cosmic::Action::Surface(action));
            }
            Message::Escape => {
                let phone = self.phone().map(|d| d.id.clone());
                let notes = phone.and_then(|id| self.notes.get_mut(&id));
                if !notes.is_some_and(Notes::close_reply) {
                    return self.close_popup();
                }
            }
            Message::ReadClipboard => {
                return cosmic::iced::clipboard::read()
                    .map(|text| cosmic::Action::App(Message::Clipboard(text)));
            }
            Message::Clipboard(text) => self.copied = text.filter(|t| !t.trim().is_empty()),
            Message::Pick(id) => {
                self.picked = Some(id);
                self.thumbs.clear();
                self.note = None;
                self.notes.values_mut().for_each(Notes::left);
                return Task::batch([self.fetch_pictures(), self.fetch_notes()]);
            }
            Message::Find => {
                if let Some(id) = self.phone().map(|d| d.id.clone()) {
                    let name = self.phone().map(|d| d.name.clone()).unwrap_or_default();
                    self.note = Some(fl!("ringing", name = name));
                    return self.ask(|p| async move {
                        Message::Called(client::call::<_, ()>(&p, "RingPhone", &(id,)).await)
                    });
                }
            }
            Message::SendFiles => {
                let Some(id) = self.phone().map(|d| d.id.clone()) else {
                    return Task::none();
                };
                let choose = cosmic::task::future(async move {
                    Message::Chosen(id, crate::actions::chosen_files().await)
                });
                return Task::batch([self.close_popup(), choose]);
            }
            Message::Chosen(id, paths) => {
                if paths.is_empty() {
                    return Task::none();
                }
                if !self.devices.iter().any(|d| d.id == id && d.reachable) {
                    return self.notify(fl!("not-connected"), &id);
                }
                let batch = self.sending.entry(id.clone()).or_default();
                let files: Vec<(PathBuf, String)> = paths
                    .into_iter()
                    .map(|path| {
                        let name = path.file_name().unwrap_or_default();
                        let name = name.to_string_lossy().into_owned();
                        batch.add(name.clone());
                        (path, name)
                    })
                    .collect();
                return Task::batch(files.into_iter().map(|(path, name)| {
                    let id = id.clone();
                    self.ask(move |p| async move {
                        let answer = client::send_file(&p, &id, &path, "").await;
                        Message::Started(id, name, answer)
                    })
                }));
            }
            Message::Started(id, name, result) => {
                if let (Some(batch), Err(e)) = (self.sending.get_mut(&id), result) {
                    batch.forget(&name);
                    batch.failed(say::other(&e));
                    return self.batch_ended(&id);
                }
            }
            Message::SendCopied => {
                let phone = self.phone().map(|d| d.id.clone());
                if let (Some(id), Some(text)) = (phone, self.copied.clone()) {
                    return self.ask(|p| async move {
                        let body = (id.as_str(), text.as_str());
                        Message::TextSent(client::call(&p, "SendText", &body).await)
                    });
                }
            }
            Message::TextSent(result) => {
                self.note = Some(match result {
                    Ok(kind) if kind == "link" => fl!("link-sent"),
                    Ok(_) => fl!("text-sent"),
                    Err(e) => say::other(&e),
                });
            }
            Message::Called(Ok(())) => {}
            Message::Called(Err(e)) => self.note = Some(say::other(&e)),
            Message::OpenPicture(path) => {
                return self.start("xdg-open".into(), Some(path.into()));
            }
            Message::ShowPictures => {
                if let Some(folder) = self.settings().map(|s| s.folder.clone()) {
                    return self.start("xdg-open".into(), Some(folder.into()));
                }
            }
            Message::OpenCleared => {
                if let Some(id) = self.phone().map(|d| d.id.clone()) {
                    return self.ask(|p| async move {
                        // Without an answer the window opens as usual.
                        let _ = client::call::<_, ()>(&p, "ShowCleared", &(&*id,)).await;
                        Message::OpenWindow
                    });
                }
            }
            Message::OpenWindow => {
                let program = match std::env::current_exe() {
                    Ok(exe) => client::program(exe).into(),
                    Err(_) => "cosmic-ext-heliograph".into(),
                };
                return self.start(program, None);
            }
            Message::Token(update) => match update {
                TokenUpdate::Init(tokens) => self.tokens = Some(tokens),
                TokenUpdate::Finished => self.tokens = None,
                TokenUpdate::ActivationToken { token, .. } => {
                    if let Some(what) = self.starting.take() {
                        launch(what, token);
                    }
                }
            },
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        view::panel(self)
    }

    fn view_window(&self, _id: window::Id) -> Element<'_, Message> {
        widget::space::horizontal().into()
    }

    fn style(&self) -> Option<cosmic::iced::theme::Style> {
        Some(cosmic::applet::style())
    }
}

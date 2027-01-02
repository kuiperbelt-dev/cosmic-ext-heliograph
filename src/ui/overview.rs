//! The latest pictures, what to send, and what was sent and received.

use crate::app::{App, DropStep, Message, OVERVIEW, SEND_FIELD};
use crate::files::{DOWNLOADS, Files, row_h};
use crate::format;
use crate::gallery::{THUMB_H, THUMB_W, Thumb, is_picture};
use crate::keys::Command;
use crate::model::{ClipboardSettings, Device, Entry};
use crate::notes::{Act, Notes};
use crate::ui::settings::{line, switch};
use crate::{fl, say, ui};
use cosmic::iced::clipboard::dnd::DndAction;
use cosmic::iced::{Alignment, Background, Color, ContentFit, Length};
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Element, Theme, theme};
use cosmic_ext_parts::named;
use std::path::Path;

/// From this width on sending and the recent list stand side by side.
const TWO: f32 = 640.0;
const THUMB_MIN: f32 = 125.0;
const THUMB_DRAWN: f32 = 104.0;
const RECENT: usize = 3;
/// What stands in for the files of a drop when the window reads them.
const URI_LIST: &str = "text/uri-list";
/// The drop area, of which a view has one. Dropped files arrive a moment after the button goes up,
/// for the area with the id it had then, so the id stays the same from one view to the next. The
/// toolkit counts its own ids up from 0.
const DROP_AREA: u64 = u64::MAX;

fn badge<'a, M: 'a>(content: Element<'a, M>) -> Element<'a, M> {
    let sp = theme::spacing();
    let solid = container(content)
        .padding([0, sp.space_xxs])
        .class(theme::Container::custom(|_| container::Style {
            background: Some(Background::Color(Color::from_rgba(0.0, 0.0, 0.0, 0.65))),
            icon_color: Some(Color::WHITE),
            text_color: Some(Color::WHITE),
            border: cosmic::iced::Border {
                radius: theme::active().cosmic().radius_xs().into(),
                ..Default::default()
            },
            ..Default::default()
        }));
    container(solid)
        .align_x(Alignment::End)
        .align_y(Alignment::End)
        .width(Length::Fill)
        .height(Length::Fill)
        .padding(sp.space_xxs)
        .into()
}

/// One thumbnail, `height` high; its place has the picture's own shape.
pub fn thumb<'a, M: Clone + 'static>(t: &Thumb, height: f32, open: M) -> Element<'a, M> {
    let radius = theme::active().cosmic().radius_s();
    let inner: Element<'a, M> = match &t.pixels {
        Some(handle) => widget::image(handle.clone())
            // The pixels have the box's shape already; this never stretches or runs over.
            .content_fit(ContentFit::Contain)
            .border_radius(radius)
            .width(Length::Fill)
            .height(Length::Fixed(height))
            .into(),
        None => {
            let name = if t.file.video {
                "video-x-generic-symbolic"
            } else {
                "image-x-generic-symbolic"
            };
            container(icon::from_name(name).size(32))
                .center_x(Length::Fill)
                .center_y(Length::Fixed(height))
                .class(theme::Container::custom(move |t: &Theme| {
                    let part = &t.current_container().component;
                    container::Style {
                        background: Some(Background::Color(part.base.into())),
                        icon_color: Some(part.on.into()),
                        border: cosmic::iced::Border {
                            radius: radius.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }
                }))
                .into()
        }
    };
    let mut layers = cosmic::iced::widget::stack![inner];
    if t.file.video && t.pixels.is_some() {
        layers = layers.push(badge(
            icon::from_name("media-playback-start-symbolic")
                .size(16)
                .into(),
        ));
    }
    button::custom(layers)
        .padding(0)
        .width(Length::Fill)
        .class(theme::Button::Image)
        .on_press(open)
        .into()
}

/// `inside`, which stands for the file at `path`, with a context menu.
fn file_menu<'a>(app: &'a App, inside: Element<'a, Message>, path: &Path) -> Element<'a, Message> {
    let items = [Command::OpenFile, Command::CopyFile, Command::ShowFile]
        .into_iter()
        .filter(|c| *c != Command::CopyFile || is_picture(path))
        .map(|c| widget::menu::Item::Button(c.words(), None, c))
        .collect();
    let inside = widget::mouse_area(inside).on_right_press(Message::FileRight(path.to_path_buf()));
    widget::context_menu(inside, Some(widget::menu::items(&app.menu_keys, items)))
        .on_surface_action(Message::Surface)
        .into()
}

fn grid<'a>(app: &'a App, thumbs: &[Thumb], width: f32, most_rows: usize) -> Element<'a, Message> {
    let sp = theme::spacing();
    let gap = f32::from(sp.space_xxs);
    let columns = (((width + gap) / (THUMB_MIN + gap)) as usize).clamp(2, 7);
    let cell = (width - gap * (columns - 1) as f32) / columns as f32;
    let height = (cell * THUMB_H as f32 / THUMB_W as f32).round();
    let mut rows = column::with_capacity(2).spacing(sp.space_xxs);
    for line in thumbs.chunks(columns).take(most_rows) {
        let mut cells = row::with_capacity(columns).spacing(sp.space_xxs);
        for t in line {
            let path = &t.file.path;
            let picture = thumb(t, height, Message::OpenPath(path.clone()));
            cells = cells.push(file_menu(app, picture, path));
        }
        for _ in line.len()..columns {
            cells = cells.push(widget::space::horizontal().width(Length::Fill));
        }
        rows = rows.push(cells);
    }
    rows.into()
}

fn pictures<'a>(app: &'a App, d: &'a Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    if !d.offers_files() {
        let body = column::with_capacity(2)
            .spacing(sp.space_xxs)
            .push(text::heading(fl!("pictures")))
            .push(text::body(fl!("not-with-this-phone")));
        return ui::card(body).padding(sp.space_s).into();
    }
    let Some(settings) = &app.phone.pictures else {
        return ui::card(widget::space::vertical().height(THUMB_DRAWN))
            .padding(sp.space_s)
            .into();
    };
    if !settings.on && !settings.offer {
        return downloads(app, d, width);
    }
    if !settings.on {
        let folder = format::folder(&settings.folder);
        let turn_on =
            button::suggested(fl!("copy-new-pictures")).on_press(Message::CopyPictures(true));
        let not_now = button::standard(fl!("not-now")).on_press(Message::CopyPictures(false));
        let answers = row::with_capacity(2)
            .spacing(sp.space_xs)
            .push(turn_on)
            .push(not_now)
            .wrap();
        let body = column::with_capacity(3)
            .spacing(sp.space_xs)
            .align_x(Alignment::Center)
            .push(text::title4(fl!("pictures")))
            .push(text::caption(fl!("pictures-go-to", folder = folder)).center())
            .push(answers);
        return ui::card(
            container(body)
                .center_x(Length::Fill)
                .center_y(Length::Fixed(2.0 * THUMB_DRAWN + 36.0)),
        )
        .padding(sp.space_s)
        .into();
    }
    let status = &app.phone.status;
    let note = if status.busy && status.total > 0 {
        fl!(
            "pictures-copying",
            done = (status.done + 1).min(status.total),
            total = status.total,
            size = format::size(status.bytes_done),
            all = format::size(status.bytes_total)
        )
    } else {
        match app
            .phone
            .thumbs
            .first()
            .and_then(|t| format::when(t.file.time_ms))
        {
            Some(w) => match w.days_ago() {
                ..=0 => fl!("last-today", time = w.clock(app.military)),
                1 => fl!("last-yesterday", time = w.clock(app.military)),
                _ => fl!("last-date", date = w.date()),
            },
            None => String::new(),
        }
    };
    let show = button::standard(fl!("show-in-files"))
        .leading_icon(icon::from_name("folder-symbolic").size(16))
        .on_press(Message::OpenPath(settings.folder.clone().into()));
    let title = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(text::heading(fl!("pictures")))
        .push(text::caption(note))
        .wrap();
    let head = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(container(title).width(Length::Fill))
        .push(show);
    let mut body = column::with_capacity(5).spacing(sp.space_xs).push(head);
    if status.busy && status.total > 0 {
        let done = (status.bytes_done as f64 / status.bytes_total.max(1) as f64) as f32;
        let bar = cosmic::iced::widget::progress_bar(0.0..=1.0, done).girth(4.0);
        let mut line = row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(bar);
        // New pictures always come; only the fetch of the older ones ends for good.
        if settings.older {
            line =
                line.push(button::standard(fl!("cancel")).on_press(Message::OlderPictures(false)));
        }
        body = body.push(line);
    }
    if !status.error.is_empty() && !status.busy {
        let mut problem = row::with_capacity(4)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(icon::from_name("dialog-warning-symbolic").size(16))
            .push(text::body(say::pictures(&status.error)).width(Length::Fill));
        if status.error.starts_with("folder") {
            problem = problem
                .push(button::standard(fl!("change")).on_press(Message::ChoosePictureFolder));
        }
        if d.reachable {
            problem =
                problem.push(button::standard(fl!("try-again")).on_press(Message::CheckPictures));
        }
        body = body.push(problem);
    }
    if app.phone.thumbs.is_empty() && !status.error.is_empty() && !status.busy {
        // The line above says why there are none.
    } else if app.phone.thumbs.is_empty() {
        let words = if d.reachable {
            fl!("pictures-none")
        } else {
            fl!("pictures-none-away")
        };
        body = body.push(
            container(text::body(words))
                .center_x(Length::Fill)
                .center_y(Length::Fixed(THUMB_DRAWN)),
        );
    } else {
        body = body.push(grid(
            app,
            &app.phone.thumbs,
            width - 2.0 * f32::from(sp.space_s),
            if notified(app, d).is_some() { 1 } else { 2 },
        ));
    }
    if status.left_out > 0 && !settings.older {
        let line = row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(text::body(fl!("only-on-phone", count = status.left_out)).width(Length::Fill))
            .push(button::standard(fl!("copy-all")).on_press(Message::OlderPictures(true)));
        body = body.push(line);
    }
    ui::card(body).padding(sp.space_s).into()
}

/// The newest files of the phone's Download folder, while its pictures are not copied. The rows
/// are those of the Files tab. The card keeps its height with any number of files, or none.
fn downloads<'a>(app: &'a App, d: &'a Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    let all = button::standard(fl!("all-files")).on_press(Message::AllFiles);
    let head = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .padding([0, sp.space_s])
        .push(container(ui::line(text::heading(fl!("downloads-title")))).width(Length::Fill))
        .push(all);
    let files = &app.files;
    let note = if !d.reachable {
        Some(fl!("files-away"))
    } else if let Some(code) = files.error.as_deref().filter(|c| *c != "not-found") {
        Some(say::phone_files(code))
    } else if files.path.is_empty() && files.error.is_none() {
        Some(fl!("loading"))
    } else if files.entries.is_empty() {
        Some(fl!("folder-empty"))
    } else {
        None
    };
    let list: Element<'a, Message> = match note {
        Some(words) => container(text::body(words).center())
            .padding([0, sp.space_s])
            .center(Length::Fill)
            .into(),
        None => {
            let wide = width >= ui::files::WIDE;
            let rows = files
                .entries
                .iter()
                .enumerate()
                .map(|(i, e)| ui::files::entry_row(app, i, e, wide));
            let rows = container(column::with_children(rows.collect::<Vec<_>>()))
                .width(Length::Fill)
                .height(Length::Fill);
            ui::files::working(app, rows.into())
        }
    };
    let mut body = column::with_capacity(4)
        .spacing(sp.space_xxs)
        .push(head)
        .push(container(list).height(DOWNLOADS as f32 * row_h()));
    if !files.kept.is_empty() {
        body = body.push(ui::files::kept(app));
    }
    for row in ui::files::under_way(app, d) {
        body = body.push(container(row).padding([0, sp.space_s]));
    }
    ui::card(body).padding([sp.space_s, 0]).into()
}

fn drop_zone<'a>(on: bool, id: String) -> Element<'a, Message> {
    let sp = theme::spacing();
    let inner = row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(icon::from_name("document-send-symbolic").size(24))
        .push(text::body(fl!("drop-files")).width(Length::Fill))
        .push(
            button::standard(fl!("choose-files"))
                .on_press_maybe(on.then_some(Message::ChooseFiles)),
        );
    let zone = container(inner)
        .padding(sp.space_s)
        .width(Length::Fill)
        .class(theme::Container::custom(move |t: &Theme| {
            let c = t.cosmic();
            let mut color: Color = if on {
                c.accent.base.into()
            } else {
                c.palette.neutral_5.into()
            };
            let edge = color;
            color.a = 0.12;
            container::Style {
                background: Some(Background::Color(color)),
                border: cosmic::iced::Border {
                    radius: c.corner_radii.radius_s.into(),
                    width: 1.0,
                    color: edge,
                },
                ..Default::default()
            }
        }));
    if on {
        dropping(zone.into(), id, None)
    } else {
        zone.into()
    }
}

/// A drop area without a look of its own, which shows itself while files are held over it.
pub fn drop_look<'a>(held: bool) -> theme::Container<'a> {
    theme::Container::custom(move |t: &Theme| {
        let c = t.cosmic();
        let accent: Color = c.accent.base.into();
        container::Style {
            background: held.then_some(Background::Color(Color { a: 0.12, ..accent })),
            border: cosmic::iced::Border {
                radius: c.corner_radii.radius_s.into(),
                width: if held { 2.0 } else { 0.0 },
                color: accent,
            },
            ..Default::default()
        }
    })
}

/// `inside` taking files that are dropped on it, for `folder` of the phone with this id or where
/// they belong.
pub fn dropping<'a>(
    inside: Element<'a, Message>,
    id: String,
    folder: Option<String>,
) -> Element<'a, Message> {
    // Files are only ever copied: a file manager told "move" removes the originals.
    widget::dnd_destination(inside, vec![URI_LIST.into()])
        .drag_id(DROP_AREA)
        .action(DndAction::Copy)
        .preferred_action(DndAction::Copy)
        .on_enter(|_, _, _| Message::DropStep(DropStep::Over))
        .on_leave(|| Message::DropStep(DropStep::Left))
        .on_drop(|_, _| Message::DropStep(DropStep::LetGo))
        .on_finish(move |_, data, _, _, _| {
            let files = Files::dropped(&data);
            cosmic_ext_log::debug!(
                "drop",
                "{} files dropped, {} bytes",
                files.len(),
                data.len()
            );
            Message::Dropped(id.clone(), files, folder.clone())
        })
        .into()
}

/// One switch for copied text in both directions; Settings has them apart. It is on when either is,
/// so switching it off stops all of it.
fn share_copied<'a>(app: &'a App, d: &'a Device) -> Option<Element<'a, Message>> {
    let c = app.phone.clipboard.as_ref()?;
    let on = c.send || c.receive;
    let second = if !c.error.is_empty() {
        say::clipboard(&c.error)
    } else if d.offers_files() {
        fl!("share-copied-from-phone")
    } else {
        fl!("share-copied-hint")
    };
    let settings = c.clone();
    let set = c.error.is_empty().then_some(move |v| {
        Message::Clipboards(ClipboardSettings {
            send: v,
            receive: v,
            ..settings.clone()
        })
    });
    Some(line(fl!("share-copied"), Some(second), switch(on, set)))
}

fn send<'a>(app: &'a App, d: &'a Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let on = d.reachable;
    let field = widget::text_input(fl!("link-or-text"), &app.phone.text)
        .id(SEND_FIELD.clone())
        .on_input(Message::TextInput)
        .on_submit(|_| Message::SendText)
        .width(Length::Fill);
    let can = on && !app.phone.text.trim().is_empty();
    let mut body = column::with_capacity(5)
        .spacing(sp.space_xs)
        .push(text::heading(fl!("send-to-phone")))
        .push(
            row::with_capacity(2)
                .spacing(sp.space_xxs)
                .align_y(Alignment::Center)
                .push(named::alone(field))
                .push(
                    button::standard(fl!("send")).on_press_maybe(can.then_some(Message::SendText)),
                ),
        )
        .push(drop_zone(on, d.id.clone()));
    if let Some(row) = ui::send_row(app, &d.id) {
        body = body.push(row);
    }
    if let Some(row) = share_copied(app, d) {
        body = body.push(row);
    }
    ui::card(body).padding(sp.space_s).into()
}

/// What a line of the recent list shows, and the button it offers.
fn entry<'a>(app: &'a App, e: &Entry) -> Element<'a, Message> {
    let sp = theme::spacing();
    let (glyph, shown) = match e.kind.as_str() {
        "link" => (
            "link-symbolic",
            e.value
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .to_string(),
        ),
        "file" => (
            "text-x-generic-symbolic",
            e.value.rsplit('/').next().unwrap_or_default().to_string(),
        ),
        _ => (
            "format-justify-left-symbolic",
            e.value.lines().next().unwrap_or_default().to_string(),
        ),
    };
    let when = format::when(e.time_ms)
        .map(|w| w.short(app.military))
        .unwrap_or_default();
    let from = if e.failed {
        fl!("not-sent", when = when)
    } else if e.sent {
        fl!("to-the-phone", when = when)
    } else {
        fl!("from-the-phone", when = when)
    };
    let link = heliograph_core::share::link_in(&e.value);
    let action = match e.kind.as_str() {
        "link" | "text" if !e.sent && link.is_some() => {
            link.map(|l| (fl!("open"), Message::OpenLink(l.to_string())))
        }
        "text" if !e.sent => Some((fl!("copy"), Message::Copy(e.value.clone()))),
        "file" if e.failed => {
            let folder = Some(e.folder.clone()).filter(|f| !f.is_empty());
            Some((
                fl!("send-again"),
                Message::Dropped(e.device.clone(), vec![e.value.clone().into()], folder),
            ))
        }
        "file" if !e.sent => Some((fl!("open"), Message::OpenPath(e.value.clone().into()))),
        _ => None,
    };
    let lines = column::with_capacity(2)
        .width(Length::Fill)
        .push(ui::line(text::body(shown)))
        .push(ui::line(text::caption(from)));
    let mut line = row::with_capacity(4)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .height(Length::Fixed(48.0))
        .push(ui::tile(glyph, 30.0, 16, false, false))
        .push(lines);
    // A text that is more than its link can be copied too.
    if e.kind == "text" && !e.sent && link.is_some() {
        line = line.push(button::standard(fl!("copy")).on_press(Message::Copy(e.value.clone())));
    }
    if e.kind == "file" && !e.sent && is_picture(Path::new(&e.value)) {
        let copy = Message::CopyPicture(e.value.clone().into());
        line = line.push(button::standard(fl!("copy")).on_press(copy));
    }
    if let Some((label, message)) = action {
        // Sending needs the phone.
        let there = |d: &Device| d.id == e.device && d.reachable;
        let can = !e.failed || app.devices.iter().any(there);
        line = line.push(button::standard(label).on_press_maybe(can.then_some(message)));
    }
    if e.kind == "file" && !e.sent {
        return file_menu(app, line.into(), Path::new(&e.value));
    }
    line.into()
}

fn recent<'a>(app: &'a App, d: &'a Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let all = app.history.iter().filter(|e| e.device == d.id);
    let mut title = row::with_capacity(2)
        .align_y(Alignment::Center)
        .push(text::heading(fl!("recent")).width(Length::Fill));
    if all.clone().count() > RECENT {
        let words = if app.recent_all {
            fl!("show-fewer")
        } else {
            fl!("show-all")
        };
        title = title.push(button::text(words).on_press(Message::RecentAll(!app.recent_all)));
    }
    let mut body = column::with_capacity(2 * RECENT + 1)
        .spacing(sp.space_xxxs)
        .push(title);
    let most = if app.recent_all { usize::MAX } else { RECENT };
    let mut shown = 0;
    for e in all.take(most) {
        if shown > 0 {
            body = body.push(widget::divider::horizontal::default());
        }
        body = body.push(entry(app, e));
        shown += 1;
    }
    if shown == 0 {
        body = body.push(text::body(fl!("recent-none")));
    }
    ui::card(body).padding(sp.space_s).into()
}

/// The phone's notifications, when there are some to show.
fn notified<'a>(app: &'a App, d: &Device) -> Option<&'a Notes> {
    // Also with every entry waiting for the typing below to end: the title says that there are.
    let notes = app.notes.get(&d.id);
    notes.filter(|n| !n.shown.is_empty() || n.more())
}

fn notifications<'a>(app: &'a App, d: &'a Device, notes: &'a Notes) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut head = row::with_capacity(4)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(text::heading(fl!("notifications")).width(Length::Fill));
    if !app.cleared().is_empty() {
        let cleared =
            button::icon(widget::icon::from_name("document-open-recent-symbolic").size(16))
                .name(fl!("menu-cleared"))
                .on_press(Message::Command(Command::Cleared));
        let tip = text::body(fl!("menu-cleared"));
        head = head.push(widget::tooltip(
            cleared,
            tip,
            widget::tooltip::Position::Bottom,
        ));
    }
    if notes.all || notes.more() {
        let words = if notes.all {
            fl!("show-fewer")
        } else {
            fl!("show-all")
        };
        head = head.push(button::text(words).on_press(Message::Note(Act::All(!notes.all))));
    }
    let can = d.reachable && notes.clearable();
    let clear = button::standard(fl!("clear-all"));
    head = head.push(clear.on_press_maybe(can.then_some(Message::Note(Act::Clear))));
    let look = ui::notes::Look {
        pictures: &app.note_pictures,
        reachable: d.reachable,
        time: true,
        military: app.military,
        popup: false,
    };
    let entries = ui::notes::entries(&look, notes, Message::Note, |number, inside| {
        let items = [Command::ListApp, Command::NeverApp]
            .into_iter()
            .map(|c| widget::menu::Item::Button(c.words(), None, c))
            .collect();
        let inside = widget::mouse_area(inside).on_right_press(Message::NoteRight(number));
        widget::context_menu(inside, Some(widget::menu::items(&app.menu_keys, items)))
            .on_surface_action(Message::Surface)
            .into()
    });
    let mut body = column::with_capacity(7).spacing(sp.space_xxs).push(head);
    for (i, entry) in entries.into_iter().enumerate() {
        if i > 0 {
            body = body.push(widget::divider::horizontal::default());
        }
        body = body.push(entry);
    }
    ui::card(body).padding(sp.space_s).into()
}

pub fn view<'a>(app: &'a App, d: &'a Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    // Roomier spacing needs a wider window before the two cards stand side by side.
    let two_from = TWO + 10.0 * (f32::from(sp.space_l) - 32.0).max(0.0);
    let two: Element<'a, Message> = if width >= two_from {
        row::with_capacity(2)
            .spacing(sp.space_xs)
            .push(send(app, d))
            .push(recent(app, d))
            .into()
    } else {
        column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(send(app, d))
            .push(recent(app, d))
            .into()
    };
    let below = column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(pictures(app, d, width))
        .push(two);
    // The card's place is there also without it, so that what stands below keeps its state.
    let card: Element<'a, Message> = match notified(app, d) {
        Some(notes) => {
            let card = notifications(app, d, notes);
            let over = |on| Message::Note(Act::OverList(on));
            container(ui::notes::watch(card, over))
                .padding([0, 0, sp.space_xs, 0])
                .into()
        }
        None => widget::column::with_capacity(0).into(),
    };
    let over = |on| Message::Note(Act::OverRest(on));
    let parts = column::with_capacity(2)
        .push(card)
        .push(ui::notes::watch(below, over));
    // The room at the right is the scrollbar's.
    widget::scrollable(container(parts).padding([0, sp.space_xs, 0, 0]))
        .id(OVERVIEW.clone())
        .height(Length::Fill)
        .into()
}

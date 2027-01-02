//! The icon on the panel and the popup.

use cosmic::app::Task;
use cosmic::iced::core::window;
use cosmic::iced::{Alignment, Color, Length, Rectangle};
use cosmic::surface::action::app_popup;
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Element, Theme, theme};

use super::{Applet, Message};
use crate::keys::Command;
use crate::model::{self, Device};
use crate::notes::{Act, Notes};
use crate::{APP_NAME, fl, say, ui};

/// The height of a picture in the popup: four stand side by side, each in the thumbnails' shape.
const THUMB: f32 = 50.0;
/// How strong the icon is drawn while no phone is connected.
const DIM: f32 = 0.4;

fn glyph() -> icon::Handle {
    let mut handle = icon::from_svg_bytes(
        include_bytes!("../../res/dev.kuiperbelt.Heliograph-symbolic.svg").as_slice(),
    );
    handle.symbolic = true;
    handle
}

pub fn panel(app: &Applet) -> Element<'_, Message> {
    let applet = &app.core.applet;
    let (size, _) = applet.suggested_size(true);
    let (major, minor) = applet.suggested_padding(true);
    let (major, minor) = (f32::from(major), f32::from(minor));
    let connected = app.devices.iter().any(|d| d.reachable && is_paired(d));
    let picture = container(icon::icon(glyph()).size(size)).style(move |t: &Theme| {
        let mut color: Color = t.cosmic().on_bg_color().into();
        if !connected {
            color.a = DIM;
        }
        container::Style {
            icon_color: Some(color),
            ..Default::default()
        }
    });
    let side = f32::from(size) + 2.0 * minor;
    let long = f32::from(size) + 2.0 * major;
    let (width, height) = if applet.is_horizontal() {
        (long, side)
    } else {
        (side, long)
    };
    let pressable = button::custom(container(picture).center(Length::Fill))
        .class(theme::Button::AppletIcon)
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .padding(0)
        .name(APP_NAME)
        .selected(app.popup_id.is_some())
        .on_press_with_rectangle(|offset, bounds| {
            Message::Open(Rectangle {
                x: bounds.x - offset.x,
                y: bounds.y - offset.y,
                ..bounds
            })
        });
    applet.autosize_window(pressable).into()
}

/// Opens the popup under the icon at `at`.
pub fn open_popup(id: window::Id, at: Rectangle) -> Task<Message> {
    let popup = app_popup::<Applet>(
        |_| Default::default(),
        move |app: &mut Applet| {
            let main = app.core.main_window_id();
            let mut settings = app.core.applet.get_popup_settings(
                main.unwrap_or(window::Id::RESERVED),
                id,
                None,
                None,
                None,
            );
            settings.positioner.anchor_rect = Rectangle {
                x: at.x as i32,
                y: at.y as i32,
                width: at.width as i32,
                height: at.height as i32,
            };
            settings
        },
        Some(Box::new(|app: &Applet| {
            Element::from(app.core.applet.popup_container(popup(app))).map(cosmic::Action::App)
        })),
    );
    cosmic::task::message(cosmic::Action::Surface(popup))
}

fn is_paired(d: &Device) -> bool {
    d.pair == model::Pair::Paired
}

fn divider<'a>() -> Element<'a, Message> {
    let sp = theme::spacing();
    container(widget::divider::horizontal::default())
        .padding([sp.space_xxs, sp.space_m])
        .into()
}

fn grayed(t: &Theme) -> Color {
    let mut color: Color = t.current_container().on.into();
    color.a = 0.5;
    color
}

/// The words of an entry that cannot be used now.
fn gray(t: &Theme) -> cosmic::iced::widget::text::Style {
    cosmic::iced::widget::text::Style {
        color: Some(grayed(t)),
        ..Default::default()
    }
}

/// A line of the popup that does something when pressed; gray without a message.
fn entry<'a>(
    glyph: Option<&'static str>,
    words: String,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut line = row::with_capacity(2)
        .spacing(sp.space_s)
        .align_y(Alignment::Center);
    let can = on_press.is_some();
    if let Some(glyph) = glyph {
        let picture = container(icon::from_name(glyph).size(16));
        line = line.push(picture.class(theme::Container::custom(move |t: &Theme| {
            container::Style {
                icon_color: (!can).then(|| grayed(t)),
                ..Default::default()
            }
        })));
    }
    let class = if can {
        theme::Text::Default
    } else {
        theme::Text::Custom(gray)
    };
    let label = text::body(words.clone()).class(class);
    let line = line.push(label);
    cosmic::applet::menu_button(line)
        .name(words)
        .on_press_maybe(on_press)
        .into()
}

fn header<'a>(d: &Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let names = column::with_capacity(2)
        .width(Length::Fill)
        .push(ui::line(text::heading(d.name.clone())))
        .push(ui::line(text::caption(say::status(d))));
    let find = button::standard(fl!("find"))
        .leading_icon(ui::bell())
        .on_press_maybe(d.reachable.then_some(Message::Find));
    row::with_capacity(3)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .padding([0, sp.space_m])
        .push(ui::tile(d.icon(), 36.0, 20, d.reachable, false))
        .push(names)
        .push(find)
        .into()
}

/// The other paired phones, to change to.
fn others<'a>(app: &Applet, shown: &Device) -> Vec<Element<'a, Message>> {
    let sp = theme::spacing();
    model::paired(&app.devices)
        .into_iter()
        .filter(|d| d.id != shown.id)
        .map(|d| {
            let names = column::with_capacity(2)
                .width(Length::Fill)
                .push(ui::line(text::body(d.name.clone())))
                .push(ui::line(text::caption(say::status(d))));
            let line = row::with_capacity(3)
                .spacing(sp.space_s)
                .align_y(Alignment::Center)
                .push(icon::from_name(d.icon()).size(16))
                .push(names)
                .push(icon::from_name("go-next-symbolic").size(16));
            cosmic::applet::menu_button(line)
                .name(d.name.clone())
                .on_press(Message::Pick(d.id.clone()))
                .into()
        })
        .collect()
}

fn pictures<'a>(app: &Applet) -> Option<Element<'a, Message>> {
    let sp = theme::spacing();
    if app.thumbs.is_empty() {
        return None;
    }
    let mut line = row::with_capacity(super::PICTURES).spacing(sp.space_xxs);
    for t in &app.thumbs {
        let open = Message::OpenPicture(t.file.path.clone());
        line = line.push(ui::overview::thumb(t, THUMB, open));
    }
    for _ in app.thumbs.len()..super::PICTURES {
        line = line.push(widget::space::horizontal().width(Length::Fill));
    }
    Some(container(line).padding([0, sp.space_m]).into())
}

/// One line where there is no phone to show.
fn words<'a>(line: String) -> Element<'a, Message> {
    let sp = theme::spacing();
    container(text::body(line))
        .padding([sp.space_xxs, sp.space_m])
        .into()
}

/// The most height of the notifications, which scroll beyond it.
const LIST: f32 = 360.0;

/// The newest of the phone's notifications, as the window shows them.
fn notifications<'a>(app: &'a Applet, d: &Device) -> Option<Element<'a, Message>> {
    let sp = theme::spacing();
    let notes: &'a Notes = app.notes.get(&d.id).filter(|n| !n.shown.is_empty())?;
    let look = ui::notes::Look {
        pictures: &app.note_pictures,
        reachable: d.reachable,
        time: false,
        military: false,
        popup: true,
    };
    let entries = ui::notes::entries(&look, notes, Message::Note, |_, inside| inside);
    let list = column::with_children(entries)
        .spacing(sp.space_xs)
        .padding([0, sp.space_m]);
    // An open stack can be taller than the screen.
    let list = container(cosmic::widget::scrollable(list)).max_height(LIST);
    Some(list.into())
}

fn popup(app: &Applet) -> Element<'_, Message> {
    let sp = theme::spacing();
    let open = || {
        entry(
            None,
            fl!("open-app", name = APP_NAME),
            Some(Message::OpenWindow),
        )
    };
    let mut all: Vec<Element<'_, Message>> = Vec::new();
    match app.phone() {
        _ if app.lost => {
            all.extend([words(fl!("service-lost")), divider(), open()]);
        }
        None if !app.listed => all.push(words(fl!("starting"))),
        None => all.extend([
            words(fl!("no-phone")),
            divider(),
            entry(None, Command::AddPhone.words(), Some(Message::OpenWindow)),
        ]),
        Some(d) => {
            all.push(header(d));
            all.extend(others(app, d));
            // Its place is there also without it, so that what stands below stays in its own.
            let pictured = d.offers_files() && !app.thumbs.is_empty();
            let mut list = column::with_capacity(3).spacing(sp.space_xxxs);
            if let Some(notes) = notifications(app, d) {
                list = list.push(divider()).push(notes);
                if pictured {
                    list = list.push(divider());
                }
            }
            let top = all.len();
            all.push(list.into());
            if let Some(line) = pictures(app).filter(|_| d.offers_files()) {
                all.push(line);
            }
            if d.offers_files()
                && app.settings().is_some_and(|s| s.on)
                && say::stops_pictures(&app.trouble)
            {
                all.push(words(fl!("pictures-not-copied")));
                all.push(words(say::pictures(&app.trouble)));
            }
            all.push(divider());
            let on = d.reachable;
            let folder = app.settings().filter(|s| s.on);
            all.push(entry(
                Some("document-send-symbolic"),
                Command::SendFiles.words(),
                on.then_some(Message::SendFiles),
            ));
            // What cannot do anything is not there.
            if on && app.copied.is_some() {
                all.push(entry(
                    Some("format-justify-left-symbolic"),
                    fl!("send-what-copied"),
                    Some(Message::SendCopied),
                ));
            }
            if d.offers_files() && folder.is_some() {
                all.push(entry(
                    Some("folder-symbolic"),
                    fl!("show-pictures"),
                    Some(Message::ShowPictures),
                ));
            }
            if let Some(note) = &app.note {
                all.push(words(note.clone()));
            }
            all.push(divider());
            if app.cleared.as_ref() == Some(&d.id) {
                all.push(entry(None, fl!("menu-cleared"), Some(Message::OpenCleared)));
            }
            all.push(open());
            let below = column::with_children(all.split_off(top))
                .spacing(sp.space_xxxs)
                .width(Length::Fill);
            // An entry can be of one line or two, so new ones wait also while the pointer is
            // below them.
            all.push(ui::notes::watch(below, |on| {
                Message::Note(Act::OverList(on))
            }));
        }
    }
    column::with_children(all)
        .spacing(sp.space_xxxs)
        .padding([sp.space_xs, 0])
        .width(Length::Fill)
        .into()
}

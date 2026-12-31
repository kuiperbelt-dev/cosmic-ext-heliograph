//! The page that pairs a phone.

use crate::app::{ADDRESS_FIELD, App, Message};
use crate::model::{self, Device, Pair};
use crate::{fl, ui};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::named;

/// The part of the manual on phones that are not found.
const HELP: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/blob/main/docs/MANUAL.md#when-something-does-not-work"
);

/// The open pair request, with the code and the buttons that answer it.
fn banner<'a>(d: &Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let code = d.code.as_deref().map(model::group_code).unwrap_or_default();
    let (note, buttons): (String, Element<'a, Message>) = match d.pair {
        Pair::Incoming => (
            fl!("pairing-incoming"),
            row::with_capacity(2)
                .spacing(sp.space_xs)
                .push(button::standard(fl!("reject")).on_press(Message::Reject(d.id.clone())))
                .push(button::suggested(fl!("accept")).on_press(Message::Accept(
                    d.id.clone(),
                    d.code.clone().unwrap_or_default(),
                )))
                .into(),
        ),
        _ => (
            fl!("pairing-requested"),
            button::standard(fl!("cancel"))
                .on_press(Message::Reject(d.id.clone()))
                .into(),
        ),
    };
    ui::card(
        column::with_capacity(4)
            .spacing(sp.space_xxs)
            .push(text::heading(fl!("pairing-title", name = d.name.clone())))
            .push(text::title2(code))
            .push(text::body(note))
            .push(
                container(buttons)
                    .width(Length::Fill)
                    .align_x(Alignment::End),
            ),
    )
    .padding(sp.space_s)
    .into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let pending = model::pending(&app.devices, app.asking.as_deref());
    let steps = column::with_capacity(2)
        .spacing(sp.space_xxs)
        .width(Length::Fill)
        .push(text::body(fl!("connect-step-1")))
        .push(text::body(if app.computer.is_empty() {
            fl!("connect-step-2")
        } else {
            fl!("connect-step-2-named", computer = app.computer.clone())
        }));
    let mut page = column::with_capacity(4)
        .spacing(sp.space_s)
        .push(text::title2(fl!("add-title")))
        .push(steps);
    // While a request is open, nothing else is to be done here.
    if let Some(d) = pending {
        page = page.push(banner(d));
    }

    let phones = model::nearby(&app.devices);
    let mut near = column::with_capacity(8)
        .spacing(sp.space_xs)
        .push(text::heading(fl!("nearby-title")));
    if phones.is_empty() {
        near = near.push(text::body(fl!("nearby-none")));
        if app.looked_long {
            near = near
                .push(text::body(fl!("nearby-none-long")))
                .push(button::link(fl!("more-help")).on_press(Message::OpenLink(HELP.into())));
        }
    }
    // One accent button: the only phone's, when nothing else is being answered.
    let only = phones.len() == 1 && pending.is_none();
    for d in &phones {
        let message = pending.is_none().then(|| Message::Pair(d.id.clone()));
        let pair = if only {
            button::suggested(fl!("pair")).on_press_maybe(message)
        } else {
            button::standard(fl!("pair")).on_press_maybe(message)
        };
        near = near.push(
            row::with_capacity(3)
                .spacing(sp.space_xs)
                .align_y(Alignment::Center)
                .push(icon::from_name(d.icon()).size(24))
                .push(ui::line(text::body(d.name.clone())))
                .push(pair),
        );
    }
    let field = widget::text_input(fl!("address-hint"), &app.address)
        .id(ADDRESS_FIELD.clone())
        .label(fl!("address-title"))
        .on_input(Message::AddressInput)
        .on_submit(|_| Message::AddressSubmit)
        .width(Length::Fill);
    let field = match &app.address_note {
        Some(note) => field.helper_text(note.clone()),
        None => field,
    };
    near = near.push(widget::divider::horizontal::default()).push(
        row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::End)
            .push(named::alone(field))
            .push(button::standard(fl!("address-enter")).on_press_maybe({
                let dialing = app.dialing.as_ref();
                let waiting = dialing.is_some_and(|d| d.address == app.address);
                (!waiting && !app.address.trim().is_empty()).then_some(Message::AddressSubmit)
            })),
    );

    if pending.is_none() {
        page = page.push(ui::card(near).padding(sp.space_s));
    }
    let page = page.max_width(800);
    widget::scrollable(
        container(page)
            .center_x(Length::Fill)
            .padding([0, sp.space_m, sp.space_s, sp.space_m]),
    )
    .height(Length::Fill)
    .into()
}

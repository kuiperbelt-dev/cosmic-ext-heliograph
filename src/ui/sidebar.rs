//! The phones, with their state and battery.

use crate::app::{App, Message, Page, SIDEBAR_W};
use crate::model::{self, Device};
use crate::{fl, say, ui};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::{column, container, row, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::{list_head, sidebar};

fn phone<'a>(app: &'a App, d: &'a Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let open = app.page == Page::Phone(d.id.clone());
    let lines = column::with_capacity(2)
        .width(Length::Fill)
        .push(ui::line(text::body(d.name.clone())))
        .push(ui::line(text::caption(say::status(d))));
    let inner = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(1000))
        .push(ui::tile(d.icon(), 32.0, 16, open, false))
        .push(lines);
    let inner = container(inner)
        .padding([sp.space_xxs, 0])
        .width(Length::FillPortion(1000));
    // The row's own name stays empty: two lines and a picture stand in its place.
    sidebar::row(String::new(), Message::Go(Page::Phone(d.id.clone())))
        .lead(inner)
        .wraps()
        .open(open)
        .into()
}

pub fn view(app: &App, over: bool) -> Element<'_, Message> {
    let sp = theme::spacing();
    let add = list_head::new_button(fl!("add"), Some(Message::Go(Page::Add)));
    let head = list_head::view(fl!("phones"), Some(add));
    let rows = model::paired(&app.devices)
        .into_iter()
        .map(|d| phone(app, d))
        .collect();
    let panel = sidebar::panel_under(Some(head), rows, None, Length::Fill, over);
    container(panel)
        .width(SIDEBAR_W)
        .height(Length::Fill)
        .padding([0, 0, sp.space_xs, sp.space_xs])
        .into()
}

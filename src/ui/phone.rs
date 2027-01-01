//! A phone's page: who it is, and the view that is open.

use crate::app::{App, Message, View};
use crate::keys::Command;
use crate::model::Device;
use crate::{fl, ui};
use cosmic::iced::{Alignment, Background, Color, Length};
use cosmic::widget::{self, button, column, container, row, text};
use cosmic::{Element, Theme, theme};

/// Below this width the button of the header moves under the name.
const WIDE_HEAD: f32 = 440.0;

fn dot<'a>(on: bool) -> Element<'a, Message> {
    container(cosmic::widget::space::horizontal().width(8).height(8))
        .class(theme::Container::custom(move |t: &Theme| {
            let c = t.cosmic();
            let color: Color = if on {
                c.success.base.into()
            } else {
                c.palette.neutral_5.into()
            };
            container::Style {
                background: Some(Background::Color(color)),
                border: cosmic::iced::Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }
        }))
        .into()
}

/// A view's button: the open one is a tinted pill with accent text, the others plain.
fn tab<'a>(view: View, label: String, open: View) -> Element<'a, Message> {
    let sp = theme::spacing();
    let selected = view == open;
    let look = move |t: &Theme, focused: bool, hover: bool| {
        let c = t.cosmic();
        let accent: Color = c.accent_text_color().into();
        let mut style = cosmic::widget::button::Style::new();
        let text: Color = if selected {
            accent
        } else {
            t.current_container().on.into()
        };
        style.text_color = Some(text);
        style.background = (selected || hover).then(|| {
            let mut pill: Color = c.palette.neutral_5.into();
            pill.a = if selected { 0.2 } else { 0.1 };
            Background::Color(pill)
        });
        style.border_radius = c.corner_radii.radius_xl.into();
        if focused {
            style.border_width = 1.0;
            style.border_color = accent;
        }
        style
    };
    button::custom(text::body(label))
        .padding([sp.space_xxs, sp.space_s])
        .class(theme::Button::Custom {
            active: Box::new(move |f, t| look(t, f, false)),
            disabled: Box::new(move |t| look(t, false, false)),
            hovered: Box::new(move |f, t| look(t, f, true)),
            pressed: Box::new(move |f, t| look(t, f, true)),
        })
        .on_press(Message::Show(view))
        .into()
}

fn head<'a>(d: &Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    let state = match d.battery {
        Some(p) if d.reachable => fl!("head-connected-battery", percent = p.to_string()),
        _ if d.reachable => fl!("status-connected"),
        _ => fl!("head-away"),
    };
    let mut status = row::with_capacity(3)
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center)
        .push(dot(d.reachable));
    // What to do about a phone that is away stands on the line that says so, and the rest of it
    // in the tooltip, so that nothing below moves when the phone goes or comes.
    status = if d.reachable {
        status.push(text::caption(state))
    } else {
        status.push(widget::tooltip(
            ui::line(text::caption(state)),
            container(text::body(fl!("away-hint"))).max_width(320.0),
            widget::tooltip::Position::Bottom,
        ))
    };
    let who = column::with_capacity(2)
        .width(Length::Fill)
        .push(ui::line(text::title2(d.name.clone())))
        .push(status);
    let find = button::standard(Command::FindPhone.words())
        .leading_icon(ui::bell())
        .on_press_maybe(d.reachable.then_some(Message::Command(Command::FindPhone)));
    let line = row::with_capacity(3)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .push(ui::tile(d.icon(), 56.0, 32, true, true))
        .push(who);
    if width >= WIDE_HEAD {
        line.push(find).into()
    } else {
        column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(line)
            .push(find)
            .into()
    }
}

pub fn view<'a>(app: &'a App, d: &'a Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    let open = app.view_open();
    let mut tabs = row::with_capacity(2).spacing(sp.space_xxxs).push(tab(
        View::Overview,
        fl!("overview"),
        open,
    ));
    if d.offers_files() {
        tabs = tabs.push(tab(View::Files, fl!("files"), open));
    }
    let body = match open {
        View::Overview => ui::overview::view(app, d, width),
        View::Files => ui::files::view(app, d, width),
    };
    // The overview keeps room for its own scrollbar.
    let right = match open {
        View::Overview => sp.space_m - sp.space_xs,
        View::Files => sp.space_m,
    };
    let top = column::with_capacity(3)
        .spacing(sp.space_s)
        .padding([0, sp.space_m])
        .push(head(d, width))
        .push(tabs);
    column::with_capacity(2)
        .spacing(sp.space_xs)
        .push(top)
        .push(
            container(body)
                .padding([0, right, sp.space_s, sp.space_m])
                .height(Length::Fill),
        )
        .height(Length::Fill)
        .into()
}

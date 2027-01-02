//! The drawer: settings, the keyboard shortcuts and the About page.

use crate::app::{App, Drawer, Message};
use crate::keys::Command;
use crate::{APP_NAME, fl, keys, ui};
use cosmic::iced::{Alignment, Length};
use cosmic::widget::about::About;
use cosmic::widget::{self, button, column, row, settings, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::drawer;
use cosmic_ext_parts::feedback::feedback_link;

const AUTHOR: &str = "Preston Brown";

pub fn about() -> About {
    About::default()
        .name(APP_NAME)
        .icon(widget::icon::from_name(crate::APP_ID))
        .version(env!("CARGO_PKG_VERSION"))
        .author(AUTHOR)
        .comments(fl!("about-comments"))
        .license("AGPL-3.0-or-later")
        .license_url("https://spdx.org/licenses/AGPL-3.0-or-later.html")
        .links([
            (fl!("source-code"), env!("CARGO_PKG_REPOSITORY").to_string()),
            (
                fl!("send-feedback"),
                feedback_link("heliograph", env!("CARGO_PKG_VERSION")),
            ),
        ])
}

fn shortcuts<'a>() -> Element<'a, Message> {
    let sections = keys::sections()
        .into_iter()
        .map(|(title, rows)| {
            rows.into_iter()
                .fold(settings::section().title(title), |section, (label, key)| {
                    section.add(settings::item_row(vec![
                        text::body(label).width(Length::Fill).into(),
                        text::body(key).into(),
                    ]))
                })
                .into()
        })
        .collect();
    settings::view_column(sections).into()
}

/// The phone's notifications that were cleared lately, to read again.
fn cleared(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let list = app.cleared();
    if list.is_empty() {
        return text::body(fl!("cleared-none")).into();
    }
    let look = ui::notes::Look {
        pictures: &app.note_pictures,
        reachable: false,
        time: true,
        military: app.military,
        popup: false,
    };
    let forget =
        button::standard(fl!("cleared-forget")).on_press(Message::Command(Command::ForgetCleared));
    let head = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(text::caption(fl!("cleared-kept")).width(Length::Fill))
        .push(forget);
    let entries = list.iter().fold(settings::section(), |section, n| {
        section.add(ui::notes::whole(&look, n).map(Message::Note))
    });
    column::with_capacity(2)
        .spacing(sp.space_s)
        .push(head)
        .push(entries)
        .into()
}

pub fn drawer(app: &App, which: Drawer) -> drawer::Drawer<'_, Message> {
    let with = |content| drawer::drawer(content, fl!("close"), Message::CloseDrawer);
    match which {
        Drawer::Cleared => with(cleared(app)).title(fl!("menu-cleared")),
        Drawer::Settings => with(ui::settings::view(app)).title(fl!("settings-title")),
        Drawer::Shortcuts => with(shortcuts()).title(fl!("shortcuts-title")),
        Drawer::About => with(widget::about(&app.about, |url| {
            Message::OpenLink(url.to_string())
        })),
    }
}

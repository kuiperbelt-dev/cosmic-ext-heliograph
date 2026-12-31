//! The drawer: settings, the keyboard shortcuts and the About page.

use crate::app::{App, Drawer, Message};
use crate::{APP_NAME, fl, keys, ui};
use cosmic::Element;
use cosmic::iced::Length;
use cosmic::widget::about::About;
use cosmic::widget::{self, settings, text};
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

pub fn drawer(app: &App, which: Drawer) -> drawer::Drawer<'_, Message> {
    let with = |content| drawer::drawer(content, fl!("close"), Message::CloseDrawer);
    match which {
        Drawer::Settings => with(ui::settings::view(app)).title(fl!("settings-title")),
        Drawer::Shortcuts => with(shortcuts()).title(fl!("shortcuts-title")),
        Drawer::About => with(widget::about(&app.about, |url| {
            Message::OpenLink(url.to_string())
        })),
    }
}

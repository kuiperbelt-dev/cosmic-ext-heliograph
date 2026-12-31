//! The widgets: the header's menus, the window's layout, and what several views share.

pub mod add;
pub mod dialog;
pub mod drag;
pub mod files;
pub mod help;
pub mod overview;
pub mod phone;
pub mod settings;
pub mod sidebar;

use crate::app::{App, Daemon, Message, NARROW, Page, SIDEBAR_W, View};
use crate::files::Column;
use crate::fl;
use crate::keys::Command;
use cosmic::iced::{Alignment, Background, Color, Length};
use cosmic::widget::menu::{Item, ItemHeight, ItemWidth};
use cosmic::widget::{self, column, container, icon, row, text};
use cosmic::{Element, Theme, theme};
use cosmic_ext_parts::{drawer, empty, named};

const MENU_W: u16 = 280;
/// The width the sidebar and the page need beside an open drawer.
const NEEDS: f32 = 740.0;

pub fn header_start(app: &App) -> Vec<Element<'_, Message>> {
    let mut v: Vec<Element<'_, Message>> = vec![
        widget::nav_bar_toggle()
            .active(app.sidebar_open)
            .on_toggle(Message::ToggleSidebar)
            .into(),
    ];
    let item = |command: Command, can: bool| {
        if can {
            Item::Button(command.words(), None, command)
        } else {
            Item::ButtonDisabled(command.words(), None, command)
        }
    };
    let check = |command: Command, on: bool| Item::CheckBox(command.words(), None, on, command);
    let phone = app.device();
    let reachable = phone.is_some_and(|d| d.reachable);
    let files = phone.is_some() && app.view_open() == View::Files;
    let chosen = files && reachable && !app.files.selected.is_empty();
    let file = vec![
        item(Command::AddPhone, true),
        item(Command::SendFiles, reachable),
        item(Command::FindPhone, reachable),
        Item::Divider,
        item(Command::Quit, true),
    ];
    let edit = vec![
        item(Command::SelectAll, files && !app.files.entries.is_empty()),
        Item::Divider,
        item(Command::Preview, files && app.preview_target().is_some()),
        item(Command::CopyToComputer, chosen && !app.copying()),
        item(Command::Delete, app.files.can_delete()),
    ];
    let layout = |command: Command, on: bool| {
        if files {
            check(command, on)
        } else {
            item(command, false)
        }
    };
    let by = |command: Command, column: Column| layout(command, app.files.sort.column == column);
    let sort = vec![
        by(Command::SortName, Column::Name),
        by(Command::SortSize, Column::Size),
        by(Command::SortChanged, Column::Changed),
    ];
    let view = vec![
        check(Command::Sidebar, app.sidebar_open),
        Item::Divider,
        if phone.is_some() {
            check(Command::Overview, app.view_open() == View::Overview)
        } else {
            item(Command::Overview, false)
        },
        if phone.is_some() && app.files_offered() {
            check(Command::Files, app.view_open() == View::Files)
        } else {
            item(Command::Files, false)
        },
        Item::Divider,
        layout(Command::AsList, !app.files.grid),
        layout(Command::AsGrid, app.files.grid),
        Item::Folder(fl!("menu-sort"), sort),
        Item::Divider,
        item(Command::Refresh, true),
        Item::Divider,
        item(Command::Settings, true),
        item(Command::Shortcuts, true),
        Item::Divider,
        item(Command::About, true),
    ];
    v.push(named::alone(
        widget::responsive_menu_bar()
            .item_height(ItemHeight::Dynamic(40))
            .item_width(ItemWidth::Uniform(MENU_W))
            .into_element(
                &app.core,
                &app.menu_keys,
                app.menus.id(),
                Message::Surface,
                vec![
                    (fl!("menu-file"), file),
                    (fl!("menu-edit"), edit),
                    (fl!("menu-view"), view),
                ],
            ),
    ));
    v
}

pub fn content(app: &App) -> Element<'_, Message> {
    let needs = needs(app);
    let open = app.drawer.map(|d| help::drawer(app, d));
    let place = drawer::place(app.width, needs);
    drawer::with(body(app, needs), open, place)
}

/// The width the page has beside the sidebar and the drawer.
pub fn page_width(app: &App, needs: f32) -> f32 {
    let room = drawer::content_room(app.width, needs, app.drawer.is_some());
    let beside = if app.sidebar_open && !app.narrow() {
        SIDEBAR_W
    } else {
        0.0
    };
    (room - beside - 2.0 * f32::from(theme::spacing().space_m)).max(0.0)
}

/// The width the page has as the window stands.
pub fn width_of_page(app: &App) -> f32 {
    page_width(app, needs(app))
}

/// The width the sidebar and the page ask for.
fn needs(app: &App) -> f32 {
    if app.width < NARROW { 360.0 } else { NEEDS }
}

fn body(app: &App, needs: f32) -> Element<'_, Message> {
    if app.devices.is_empty() && !app.listed {
        return match app.daemon {
            Daemon::Gone => empty::page("dialog-error-symbolic", fl!("service-lost"))
                .line(fl!("service-retrying"))
                .view(),
            _ => empty::page("content-loading-symbolic", fl!("starting")).view(),
        };
    }
    let width = page_width(app, needs);
    let page: Element<'_, Message> = match (&app.page, app.device()) {
        (Page::Phone(_), Some(d)) => phone::view(app, d, width),
        _ => add::view(app),
    };
    let sp = theme::spacing();
    let mut page_column = column::with_capacity(2).spacing(sp.space_xs);
    if app.daemon == Daemon::Gone {
        page_column = page_column
            .push(container(text::body(fl!("service-lost"))).padding([sp.space_xxs, sp.space_m]));
    }
    let page = page_column
        .push(page)
        .width(Length::Fill)
        .height(Length::Fill);
    if !app.sidebar_open {
        return page.into();
    }
    if app.narrow() {
        // Over the page; a click beside it closes it.
        let shade = widget::mouse_area(
            container(widget::space::horizontal())
                .width(Length::Fill)
                .height(Length::Fill),
        )
        .on_press(Message::ToggleSidebar);
        let over = row::with_capacity(2)
            .push(sidebar::view(app, true))
            .push(shade);
        return cosmic::iced::widget::stack![page, cosmic::iced::widget::opaque(over)].into();
    }
    row::with_capacity(2)
        .push(sidebar::view(app, false))
        .push(page)
        .into()
}

/// The box the parts of a page stand in.
pub fn card<'a>(inner: impl Into<Element<'a, Message>>) -> widget::Container<'a, Message, Theme> {
    container(inner)
        .width(Length::Fill)
        .class(theme::Container::Card)
}

fn round(radius: f32, accent: bool) -> theme::Container<'static> {
    theme::Container::custom(move |t: &Theme| {
        let c = t.cosmic();
        let (background, on): (Color, Color) = if accent {
            (c.accent.base.into(), c.accent.on.into())
        } else {
            let mut plain: Color = c.palette.neutral_5.into();
            plain.a = 0.15;
            (plain, t.current_container().component.on.into())
        };
        container::Style {
            background: Some(Background::Color(background)),
            icon_color: Some(on),
            text_color: Some(on),
            border: cosmic::iced::Border {
                radius: radius.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    })
}

/// An icon on a round or rounded tile.
pub fn tile<'a, M: 'static>(
    name: &'static str,
    size: f32,
    glyph: u16,
    accent: bool,
    soft: bool,
) -> Element<'a, M> {
    let radius = if soft {
        theme::active().cosmic().radius_m()[0]
    } else {
        theme::active().cosmic().radius_xl()[0].min(size / 2.0)
    };
    container(icon::from_name(name).size(glyph))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .class(round(radius, accent))
        .into()
}

/// The desktop's icons have no bell.
pub fn bell() -> icon::Handle {
    let mut handle = icon::from_svg_bytes(include_bytes!("../../res/bell-symbolic.svg").as_slice());
    handle.symbolic = true;
    handle
}

/// The desktop's icons have the arrow for copying down, but not the one for up.
pub fn upload() -> icon::Handle {
    let mut handle =
        icon::from_svg_bytes(include_bytes!("../../res/upload-symbolic.svg").as_slice());
    handle.symbolic = true;
    handle
}

/// A line of text that ends in an ellipsis where it does not fit.
pub fn line<'a>(t: widget::Text<'a, Theme>) -> widget::Text<'a, Theme> {
    use cosmic::iced::advanced::text::{Ellipsize, EllipsizeHeightLimit};
    t.wrapping(cosmic::iced::core::text::Wrapping::None)
        .ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
        .width(Length::Fill)
}

/// What is under way, with a bar once its size is known and a way to stop it.
pub fn copy_row<'a>(t: &crate::model::Transfer) -> Element<'a, Message> {
    let done = (t.total > 0).then(|| (t.done as f64 / t.total as f64) as f32);
    let words = match t.files {
        (at, total) if total > 1 => fl!("copying-count", at = at, total = total),
        _ => fl!("copying-from-phone", name = t.name.clone()),
    };
    under_way(words, done, Message::Cancel(t.number))
}

/// The one row of the files on their way to the phone with this id.
pub fn send_row<'a>(app: &App, id: &str) -> Option<Element<'a, Message>> {
    let batch = app.sending.get(id).filter(|b| !b.canceled)?;
    let words = match batch.total {
        1 => fl!("sending", name = batch.first.clone()),
        total => fl!("sending-count", at = batch.at(), total = total),
    };
    let done = batch.progress(&app.transfers);
    Some(under_way(words, done, Message::CancelSend(id.to_string())))
}

fn under_way<'a>(words: String, done: Option<f32>, cancel: Message) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut col = column::with_capacity(2)
        .spacing(sp.space_xxxs)
        .width(Length::Fill)
        .push(line(text::body(words)));
    if let Some(done) = done {
        col = col.push(cosmic::iced::widget::progress_bar(0.0..=1.0, done).girth(4.0));
    }
    row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(col)
        .push(widget::button::standard(fl!("cancel")).on_press(cancel))
        .into()
}

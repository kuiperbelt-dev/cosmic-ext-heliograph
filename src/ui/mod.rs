//! The widgets: the header's menus, the window's layout, and what several views share.

pub mod add;
pub mod dialog;
pub mod files;
pub mod help;
pub mod notes;
pub mod overview;
pub mod phone;
pub mod settings;
pub mod sidebar;

use crate::app::{App, Daemon, Message, NARROW, Page, SEARCH_FIELD, SIDEBAR_W, View};
use crate::files::Column;
use crate::fl;
use crate::keys::Command;
use cosmic::iced::{Alignment, Background, Color, Length};
use cosmic::widget::menu::{Item, ItemHeight, ItemWidth};
use cosmic::widget::{self, column, container, icon, row, text};
use cosmic::{Element, Theme, theme};
use cosmic_ext_parts::{drawer, empty, named, search};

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
    // Folders go over the phone's file server only.
    let takes_folders = reachable && phone.is_some_and(|d| d.serves_files);
    let files = phone.is_some() && app.view_open() == View::Files;
    let listed = app.listing_shown();
    let chosen = listed && reachable && !app.files.selected.is_empty();
    let file = vec![
        item(Command::AddPhone, true),
        item(Command::NewFolder, reachable && app.searchable()),
        item(Command::SendFiles, reachable),
        item(Command::SendFolder, takes_folders),
        item(
            Command::CopyFolderFromComputer,
            takes_folders && app.searchable(),
        ),
        item(Command::FindPhone, reachable),
        Item::Divider,
        item(Command::Quit, true),
    ];
    let edit = vec![
        item(Command::SelectAll, listed && !app.files.entries.is_empty()),
        item(Command::Search, app.searchable()),
        Item::Divider,
        item(Command::Preview, listed && app.preview_target().is_some()),
        item(Command::CopyToComputer, chosen && !app.copying()),
        item(
            Command::Rename,
            listed && reachable && app.files.renamable().is_some(),
        ),
        item(Command::Delete, listed && app.can_delete()),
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
        item(Command::Cleared, phone.is_some()),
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

/// The search box, which stands in the middle of the header where there is room.
pub fn search_field<'a>(app: &'a App) -> Element<'a, Message> {
    let form = app.search_form();
    let query = app.files.query.as_str();
    // Built here as the shared box takes no Enter.
    let field = widget::search_input(fl!("search-placeholder"), query)
        .id(SEARCH_FIELD.clone())
        .on_input(Message::Search)
        .on_submit(|_| Message::SearchSubmit)
        .width(match form {
            search::Form::Header(w) => Length::Fixed(w),
            _ => Length::Fill,
        });
    named::alone(if query.is_empty() && form != search::Form::Line {
        field
    } else {
        field.on_clear(Message::SearchClear)
    })
}

pub fn header_center(app: &App) -> Vec<Element<'_, Message>> {
    match app.search_form() {
        search::Form::Header(_) if app.searchable() => vec![search_field(app)],
        _ => Vec::new(),
    }
}

/// The magnifier of a narrow window.
pub fn header_end(app: &App) -> Vec<Element<'_, Message>> {
    if !app.searchable() || matches!(app.search_form(), search::Form::Header(_)) {
        return Vec::new();
    }
    let tip = fl!("search-tooltip");
    vec![search::magnifier(tip, Message::OpenSearch)]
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

/// A tile as [`tile`] draws it, for an icon that is not the desktop's.
pub fn tile_of<'a, M: 'static>(handle: icon::Handle, size: f32, glyph: u16) -> Element<'a, M> {
    let radius = theme::active().cosmic().radius_xl()[0].min(size / 2.0);
    container(icon::icon(handle).size(glyph))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .class(round(radius, false))
        .into()
}

/// A white icon on a round tile that is dark in both themes.
pub fn dark_tile<'a, M: 'static>(white: widget::image::Handle, size: f32) -> Element<'a, M> {
    let class = theme::Container::custom(move |t: &Theme| {
        let c = t.cosmic();
        let background: Color = if c.is_dark {
            c.palette.neutral_3.into()
        } else {
            c.palette.neutral_8.into()
        };
        container::Style {
            background: Some(Background::Color(background)),
            border: cosmic::iced::Border {
                radius: c.radius_xl()[0].min(size / 2.0).into(),
                ..Default::default()
            },
            ..Default::default()
        }
    });
    let inside = Length::Fixed(size * 0.6);
    container(widget::image(white).width(inside).height(inside))
        .center_x(Length::Fixed(size))
        .center_y(Length::Fixed(size))
        .class(class)
        .into()
}

/// The desktop's icons have no bell.
pub fn bell() -> icon::Handle {
    let mut handle = icon::from_svg_bytes(include_bytes!("../../res/bell-symbolic.svg").as_slice());
    handle.symbolic = true;
    handle
}

/// The desktop's icons have an arrow for replying to all, but not to one.
pub fn reply() -> icon::Handle {
    let mut handle =
        icon::from_svg_bytes(include_bytes!("../../res/reply-symbolic.svg").as_slice());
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
        _ if t.delete && t.total == 0 => fl!("deleting"),
        _ if t.delete => fl!("deleting-count", at = t.done, total = t.total),
        (at, total) if total > 1 => fl!("copying-count", at = at, total = total),
        _ => fl!("copying-from-phone", name = t.name.clone()),
    };
    under_way(words, done, Message::Cancel(t.number))
}

/// The one row of the files on their way to the phone with this id.
pub fn send_row<'a>(app: &App, id: &str) -> Option<Element<'a, Message>> {
    let batch = app.sending.get(id).filter(|b| !b.canceled)?;
    // A folder on its own counts the files in it.
    let inside = app
        .transfers
        .iter()
        .find(|t| batch.numbers.contains(&t.number) && t.files.1 > 1);
    let words = match batch.total {
        1 => match inside {
            Some(t) => fl!("sending-count", at = t.files.0, total = t.files.1),
            None => fl!("sending", name = batch.first.clone()),
        },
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

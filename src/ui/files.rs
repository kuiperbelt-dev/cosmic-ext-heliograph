//! The phone's files: where one is, what is there, as a list or a grid, and what to do with what
//! is selected.

use crate::app::{App, FILE_LIST, Message};
use crate::files::{CELL_PICTURE, Column, cell_h, row_h};
use crate::format;
use crate::keys::Command;
use crate::model::{Device, PhoneEntry};
use crate::previews::Key;
use crate::{fl, say, ui};
use cosmic::iced::{Alignment, Background, Color, ContentFit, Length};
use cosmic::widget::{self, button, column, container, icon, row, text};
use cosmic::{Element, Theme, theme};
use cosmic_ext_parts::{empty, named};

/// Below this width the date column goes.
const WIDE: f32 = 620.0;
/// From this width the path and the buttons share a line, with room for a path of a few folders;
/// at a roomier density a little later.
const ONE_LINE: f32 = 900.0;
const SIZE_W: f32 = 80.0;
const WHEN_W: f32 = 130.0;
const LEAD: f32 = 30.0;

fn path_line<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let crumbs = app.files.crumbs();
    let mut line = row::with_capacity(2 * crumbs.len() + 2)
        .spacing(sp.space_xxxs)
        .align_y(Alignment::Center);
    let last = crumbs.len().saturating_sub(1);
    for (i, (name, path)) in crumbs.into_iter().enumerate() {
        let label = if i == 0 { fl!("phone-storage") } else { name };
        if i > 0 {
            line = line.push(text::body("/"));
        }
        line = if i == last {
            line.push(container(text::heading(label)).padding([sp.space_xxs, sp.space_xxs]))
        } else {
            line.push(
                button::custom(text::body(label))
                    .padding([sp.space_xxs, sp.space_xxs])
                    .class(theme::Button::Link)
                    .on_press(Message::Folder(path)),
            )
        };
    }
    if app.files.loading.is_some() && !app.files.entries.is_empty() {
        line = line.push(text::caption(fl!("loading")));
    }
    line.wrap().into()
}

fn actions<'a>(app: &'a App, d: &'a Device) -> Element<'a, Message> {
    let sp = theme::spacing();
    let count = app.files.selected.len();
    let chosen = d.reachable && count > 0;
    let send = button::standard(fl!("copy-from-computer"))
        .leading_icon(ui::upload())
        .on_press_maybe(
            (d.reachable && !app.files.path.is_empty()).then_some(Message::ChooseFilesInto),
        );
    let delete = button::standard(Command::Delete.words().replace('…', ""))
        .leading_icon(icon::from_name("edit-delete-symbolic").size(16))
        .on_press_maybe(
            app.files
                .can_delete()
                .then_some(Message::Command(Command::Delete)),
        );
    let delete: Element<'_, Message> = if chosen && !app.files.can_delete() {
        widget::tooltip(
            delete,
            text::body(fl!("delete-needed")),
            widget::tooltip::Position::Bottom,
        )
        .into()
    } else {
        delete.into()
    };
    let label = if count > 1 {
        fl!("copy-count-to-computer", count = count)
    } else {
        fl!("menu-copy-to-computer")
    };
    let can_copy = chosen && !app.copying();
    let copy = if chosen {
        button::suggested(label)
    } else {
        button::standard(label)
    }
    .leading_icon(icon::from_name("folder-download-symbolic").size(16))
    .on_press_maybe(can_copy.then_some(Message::Command(Command::CopyToComputer)));
    row::with_capacity(3)
        .spacing(sp.space_xxs)
        .push(delete)
        .push(send)
        .push(copy)
        .wrap()
        .into()
}

/// The sizes and dates, and the names before them.
fn columns<'a>(
    lead: Element<'a, Message>,
    name: Element<'a, Message>,
    size: Element<'a, Message>,
    when: Option<Element<'a, Message>>,
) -> widget::Row<'a, Message, Theme> {
    let sp = theme::spacing();
    let mut line = row::with_capacity(4)
        .spacing(sp.space_s)
        .align_y(Alignment::Center)
        .padding([0, sp.space_s])
        .push(container(lead).center_x(Length::Fixed(LEAD)))
        .push(container(name).width(Length::Fill))
        .push(container(size).width(SIZE_W).align_x(Alignment::End));
    if let Some(when) = when {
        line = line.push(container(when).width(WHEN_W).align_x(Alignment::End));
    }
    line
}

/// A column's title, which sorts by it; the sorted one has an arrow.
fn title<'a>(app: &App, column: Column, words: String) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut line = row::with_capacity(2)
        .spacing(sp.space_xxxs)
        .align_y(Alignment::Center)
        .push(text::caption_heading(words.clone()));
    if app.files.sort.column == column {
        let arrow = if app.files.sort.ascending() {
            "pan-up-symbolic"
        } else {
            "pan-down-symbolic"
        };
        line = line.push(icon::from_name(arrow).size(16));
    }
    button::custom(line)
        .padding([sp.space_xxs, 0])
        .class(theme::Button::Icon)
        .name(words)
        .on_press(Message::SortBy(column))
        .into()
}

/// The preview of the entry at `i`, when it is here.
fn preview<'a>(app: &'a App, i: usize, e: &PhoneEntry) -> Option<&'a widget::image::Handle> {
    app.previews.get(&Key {
        device: app.files.device.clone(),
        path: app.files.child(i)?,
        size: e.size,
        phone_time: e.phone_time,
    })
}

fn picture<'a>(handle: &widget::image::Handle, side: Length, height: f32) -> Element<'a, Message> {
    widget::image(handle.clone())
        .content_fit(ContentFit::Contain)
        .border_radius(theme::active().cosmic().radius_xs())
        .width(side)
        .height(Length::Fixed(height))
        .into()
}

fn glyph(e: &PhoneEntry) -> &'static str {
    if e.folder {
        return "folder-symbolic";
    }
    match crate::gallery::kind(&e.name) {
        Some(true) => "video-x-generic-symbolic",
        Some(false) => "image-x-generic-symbolic",
        None => "text-x-generic-symbolic",
    }
}

/// An entry's place with its tint and the keyboard's frame, taking the pointer.
fn chosen<'a>(app: &App, i: usize, inner: Element<'a, Message>) -> Element<'a, Message> {
    let selected = app.files.selected.contains(&i);
    let hover = app.files.hover == Some(i);
    let cursor = app.files.cursor == Some(i);
    let body = container(inner)
        .width(Length::Fill)
        .class(theme::Container::custom(move |t: &Theme| {
            let c = t.cosmic();
            let part = &t.current_container().component;
            let background = if selected {
                let mut tint: Color = c.accent.base.into();
                tint.a = 0.22;
                Some(tint)
            } else if hover {
                Some(part.hover.into())
            } else {
                None
            };
            container::Style {
                background: background.map(Background::Color),
                border: cosmic::iced::Border {
                    width: if cursor { 1.0 } else { 0.0 },
                    color: c.accent.base.into(),
                    radius: c.corner_radii.radius_xs.into(),
                },
                ..Default::default()
            }
        }));
    let area = widget::mouse_area(body)
        .on_press(Message::RowPress(i))
        .on_release(Message::RowRelease(i))
        .on_double_press(Message::RowDouble(i))
        .on_right_press(Message::RowRight(i))
        .on_enter(Message::RowHover(i, true))
        .on_exit(Message::RowHover(i, false));
    if hover {
        return area.into();
    }
    // The area keeps its state by place, so it reports no entering when another entry comes to
    // stand under a pointer that is already there. Moving does it then.
    area.on_move(move |_| Message::RowHover(i, true)).into()
}

/// The check box that stands for an entry while the pointer is on it or anything is selected.
fn check<'a>(app: &App, i: usize) -> Option<Element<'a, Message>> {
    let selected = app.files.selected.contains(&i);
    (app.files.hover == Some(i) || selected || !app.files.selected.is_empty()).then(|| {
        widget::checkbox(selected)
            .on_toggle(move |_| Message::RowCheck(i))
            .into()
    })
}

fn entry_row<'a>(app: &'a App, i: usize, e: &'a PhoneEntry, wide: bool) -> Element<'a, Message> {
    // A small picture stays while others are selected, so that the next one can be picked by it.
    let shown = preview(app, i, e);
    let checked = app.files.hover == Some(i) || app.files.selected.contains(&i);
    let lead: Element<'a, Message> = match (check(app, i), shown) {
        (Some(check), None) => check,
        (Some(check), Some(_)) if checked => check,
        (_, Some(handle)) => picture(handle, Length::Fixed(LEAD), LEAD),
        (None, None) => ui::tile(glyph(e), LEAD, 16, false, false),
    };
    let size = if e.folder {
        String::new()
    } else {
        format::size(e.size)
    };
    let when = format::when(e.time_ms)
        .map(|w| w.column(app.military))
        .unwrap_or_default();
    let line = columns(
        lead,
        ui::line(text::body(&e.name)).into(),
        text::caption(size).into(),
        wide.then(|| text::caption(when).into()),
    )
    .height(Length::Fixed(row_h()));
    chosen(app, i, line.into())
}

fn cell<'a>(app: &'a App, i: usize, e: &'a PhoneEntry) -> Element<'a, Message> {
    let sp = theme::spacing();
    let face: Element<'a, Message> = match preview(app, i, e) {
        Some(handle) => picture(handle, Length::Fill, CELL_PICTURE),
        None => container(icon::from_name(glyph(e)).size(48))
            .center_x(Length::Fill)
            .center_y(Length::Fixed(CELL_PICTURE))
            .into(),
    };
    let mut layers = cosmic::iced::widget::stack![face];
    if let Some(check) = check(app, i) {
        // A solid backing, so the box is seen on any picture.
        let backed = container(check)
            .padding(sp.space_xxxs)
            .class(theme::Container::Card);
        layers = layers.push(container(backed).width(Length::Fill));
    }
    let name = ui::line(text::body(&e.name)).align_x(cosmic::iced::alignment::Horizontal::Center);
    let inner = column::with_capacity(2)
        .spacing(sp.space_xxs)
        .padding(sp.space_xxs)
        .height(Length::Fixed(cell_h()))
        .push(layers)
        .push(name);
    chosen(app, i, inner.into())
}

/// Only the lines in view are built, with room for the others above and below.
fn list<'a>(app: &'a App, wide: bool) -> Element<'a, Message> {
    let sp = theme::spacing();
    let files = &app.files;
    let visible = files.visible();
    let (stride, across) = if files.grid {
        (files.stride(), files.columns.max(1))
    } else {
        (row_h(), 1)
    };
    let lines = |entries: usize| entries.div_ceil(across) as f32 * stride;
    let above = lines(visible.start);
    let below = lines(files.entries.len()) - lines(visible.end);
    let mut rows =
        column::with_capacity(visible.len() + 2).push(widget::space::vertical().height(above));
    if files.grid {
        for start in visible.clone().step_by(across) {
            let mut line = row::with_capacity(across)
                .spacing(sp.space_xxs)
                .padding([0, sp.space_s])
                .height(Length::Fixed(stride));
            for i in start..start + across {
                line = match files.entries.get(i) {
                    Some(e) => line.push(cell(app, i, e)),
                    None => line.push(widget::space::horizontal().width(Length::Fill)),
                };
            }
            rows = rows.push(line);
        }
    } else {
        for i in visible {
            rows = rows.push(entry_row(app, i, &files.entries[i], wide));
        }
    }
    rows = rows.push(widget::space::vertical().height(below));
    let list = widget::scrollable(rows)
        .id(FILE_LIST.clone())
        .on_scroll(|v| Message::Scrolled(v.absolute_offset().y, v.bounds().height))
        .height(Length::Fill);
    let load = app.drag.as_ref().and_then(|d| d.load.clone());
    let list = widget::mouse_area(list).on_press(Message::RowNone);
    let list = ui::drag::source(list, load);
    let folder = app.files.cursor.and_then(|i| app.files.entries.get(i));
    let items = vec![
        if app.preview_target().is_some() {
            widget::menu::Item::Button(Command::Preview.words(), None, Command::Preview)
        } else {
            widget::menu::Item::ButtonDisabled(Command::Preview.words(), None, Command::Preview)
        },
        if folder.is_some_and(|e| e.folder) {
            widget::menu::Item::Button(Command::Open.words(), None, Command::Open)
        } else {
            widget::menu::Item::ButtonDisabled(Command::Open.words(), None, Command::Open)
        },
        widget::menu::Item::Button(
            Command::CopyToComputer.words(),
            None,
            Command::CopyToComputer,
        ),
        widget::menu::Item::Divider,
        if app.files.can_delete() {
            widget::menu::Item::Button(Command::Delete.words(), None, Command::Delete)
        } else {
            widget::menu::Item::ButtonDisabled(Command::Delete.words(), None, Command::Delete)
        },
    ];
    widget::context_menu(list, Some(widget::menu::items(&app.menu_keys, items)))
        .on_surface_action(Message::Surface)
        .into()
}

/// The button beside the path that changes between list and grid.
fn layout_button<'a>(app: &App) -> Element<'a, Message> {
    let (glyph, command) = if app.files.grid {
        ("view-list-symbolic", Command::AsList)
    } else {
        ("view-grid-symbolic", Command::AsGrid)
    };
    button::icon(icon::from_name(glyph).size(16))
        .tooltip(command.words())
        .name(command.words())
        .on_press(Message::Command(command))
        .into()
}

fn kept<'a>(app: &'a App) -> Element<'a, Message> {
    let sp = theme::spacing();
    let mut col = column::with_capacity(app.files.kept.len() + 1)
        .spacing(sp.space_xxxs)
        .push(
            row::with_capacity(2)
                .align_y(Alignment::Center)
                .push(text::heading(fl!("kept-title")).width(Length::Fill))
                .push(
                    button::icon(icon::from_name("window-close-symbolic"))
                        .tooltip(fl!("close"))
                        .on_press(Message::DismissKept),
                ),
        );
    for (name, code) in app.files.kept.iter().take(5) {
        col = col.push(text::body(fl!(
            "kept-line",
            name = name.clone(),
            reason = say::phone_files(code)
        )));
    }
    if app.files.kept.len() > 5 {
        let count = app.files.kept.len() - 5;
        col = col.push(text::caption(fl!("and-more", count = count)));
    }
    container(col).padding([0, sp.space_s]).into()
}

pub fn view<'a>(app: &'a App, d: &'a Device, width: f32) -> Element<'a, Message> {
    let sp = theme::spacing();
    if let Some(code) = &app.files.error {
        // A phone that keeps its files closed says what to turn on; the rest is one sentence.
        let page = if code == say::REFUSED {
            empty::page("dialog-warning-symbolic", fl!("refused-title"))
                .line(say::phone_files(code))
        } else {
            empty::page("dialog-warning-symbolic", say::phone_files(code))
        };
        let page = if d.reachable {
            page.buttons([(fl!("try-again"), Message::Retry)])
        } else {
            page
        };
        let body = column::with_capacity(2)
            .push(container(path_line(app)).padding([sp.space_xs, sp.space_s]))
            .push(page.view());
        return ui::card(body).height(Length::Fill).into();
    }
    if app.files.path.is_empty() {
        let page = if !d.reachable {
            empty::page("smartphone-symbolic", fl!("files-away"))
        } else {
            empty::page("content-loading-symbolic", fl!("loading"))
        };
        return ui::card(page.view()).height(Length::Fill).into();
    }
    let wide = width >= WIDE;
    let path = row::with_capacity(2)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(container(path_line(app)).width(Length::Fill))
        .push(layout_button(app));
    let room = ONE_LINE + 32.0 * f32::from(sp.space_s.saturating_sub(16));
    let head: Element<'a, Message> = if width >= room {
        row::with_capacity(2)
            .spacing(sp.space_xs)
            .align_y(Alignment::Center)
            .push(path)
            .push(actions(app, d))
            .into()
    } else {
        column::with_capacity(2)
            .spacing(sp.space_xs)
            .push(path)
            .push(actions(app, d))
            .into()
    };
    let mut body = column::with_capacity(5)
        .spacing(sp.space_xxs)
        .push(container(head).padding([0, sp.space_s]));
    if !app.files.kept.is_empty() {
        body = body.push(kept(app));
    }
    let titles = columns(
        widget::space::horizontal().width(1).into(),
        title(app, Column::Name, fl!("column-name")),
        title(app, Column::Size, fl!("column-size")),
        wide.then(|| title(app, Column::Changed, fl!("column-changed"))),
    );
    if !app.files.grid {
        body = body.push(titles);
    }
    let rows: Element<'a, Message> = if app.files.entries.is_empty() {
        container(text::body(fl!("folder-empty")))
            .center(Length::Fill)
            .into()
    } else {
        list(app, wide)
    };
    let folder = Some(app.files.path.clone());
    body = body.push(named::alone(
        container(if d.reachable {
            ui::overview::dropping(rows, d.id.clone(), folder)
        } else {
            rows
        })
        .height(Length::Fill)
        .class(ui::overview::drop_look(app.dropping)),
    ));
    if app.deleting.contains(&d.id) {
        body = body.push(container(text::caption(fl!("deleting"))).padding([0, sp.space_s]));
    }
    let copies = app
        .transfers
        .iter()
        .filter(|t| !t.sending && !t.look && t.device == d.id);
    for row in copies.map(ui::copy_row).chain(ui::send_row(app, &d.id)) {
        body = body.push(container(row).padding([0, sp.space_s]));
    }
    if let Some(looking) = app.looking.as_ref().filter(|l| l.slow) {
        let done = app
            .transfers
            .iter()
            .find(|t| t.look && t.device == d.id && t.total > 0)
            .map(|t| (t.done as f64 / t.total as f64) as f32);
        let words = fl!("preview-coming", name = looking.name.clone());
        let row = ui::under_way(words, done, Message::CancelLook);
        body = body.push(container(row).padding([0, sp.space_s]));
    }
    ui::card(body.height(Length::Fill))
        .padding([sp.space_xs, 0])
        .height(Length::Fill)
        .into()
}

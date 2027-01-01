//! The entries of the phone's notifications, the same in the window and the panel popup.

use crate::fl;
use crate::format;
use crate::notes::{Act, Entry, Notes, Reply};
use crate::ui;
use cosmic::iced::{Alignment, ContentFit, Length};
use cosmic::widget::{self, button, column, container, icon, image, row, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::named;
use std::collections::HashMap;
use std::sync::LazyLock;

/// The reply line, of which a window or a popup has one.
pub static REPLY_FIELD: LazyLock<widget::Id> = LazyLock::new(|| widget::Id::new("note-reply"));

/// The most characters of a message that stand above its reply line.
const OPENED: usize = 600;
const TILE: f32 = 30.0;
/// Characters of a message that fit its line also in a narrow popup.
const FITS: usize = 24;

/// The notifications' own icons, by name.
pub type Pictures = HashMap<String, image::Handle>;

/// Where the entries stand, and what that changes about them.
pub struct Look<'a> {
    pub pictures: &'a Pictures,
    /// The phone can be told to clear and to send.
    pub reachable: bool,
    /// The time beside the app's name; the popup has no room for it.
    pub time: bool,
    pub military: bool,
    /// Every message has its whole text in a tooltip: the popup is too narrow to tell which
    /// are cut.
    pub popup: bool,
}

fn cut(text: &str, most: usize) -> String {
    let mut short: String = text.chars().take(most).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

fn picture<'a>(look: &Look<'a>, e: &Entry) -> Element<'a, Act> {
    match look.pictures.get(&e.note.icon) {
        Some(handle) => image(handle.clone())
            .width(Length::Fixed(TILE))
            .height(Length::Fixed(TILE))
            .content_fit(ContentFit::Contain)
            .border_radius(theme::active().cosmic().radius_s())
            .into(),
        None if e.note.can_reply || e.note.answered => {
            ui::tile("format-justify-left-symbolic", TILE, 16, false, false)
        }
        None => ui::tile_of(ui::bell(), TILE, 16),
    }
}

fn reply_line<'a>(
    look: &Look<'a>,
    r: &'a Reply,
    newer: Option<String>,
    changed: bool,
) -> Element<'a, Act> {
    let sp = theme::spacing();
    let field = widget::text_input(fl!("reply"), &r.text)
        .id(REPLY_FIELD.clone())
        .on_input(Act::Text)
        .on_submit(|_| Act::Send)
        .width(Length::Fill);
    // A number of 0 is from a daemon that is gone, and the notification with it.
    let can = look.reachable && r.number != 0 && !changed;
    let can = can && !r.sending && !r.text.trim().is_empty();
    let line = row::with_capacity(2)
        .spacing(sp.space_xxs)
        .align_y(Alignment::Center)
        .push(named::alone(field))
        .push(button::suggested(fl!("send")).on_press_maybe(can.then_some(Act::Send)));
    let mut all = column::with_capacity(4).spacing(sp.space_xxxs).push(line);
    if r.number == 0 {
        all = all.push(text::caption(fl!("notification-error-gone")));
    } else if changed {
        all = all.push(text::caption(fl!("reply-other-conversation")));
    }
    if let Some(why) = &r.error {
        all = all.push(text::caption(why.clone()));
    }
    if let Some(newer) = newer {
        all = all.push(text::body(fl!("newer-message", text = newer)));
    }
    all.into()
}

/// One entry, with its reply line when that is open.
fn entry<'a>(look: &Look<'a>, notes: &'a Notes, e: &'a Entry, first: bool) -> Element<'a, Act> {
    let sp = theme::spacing();
    let n = &e.note;
    let reply = notes.reply.as_ref().filter(|r| r.number == n.number);
    let changed = reply.is_some_and(|r| notes.changed(r));
    // With the reply open, the heading and the message are those it was opened on.
    let title = reply.map_or(&n.title, |r| &r.title);
    let title = if title.is_empty() { &n.app } else { title };
    let when = format::when(n.time_ms)
        .filter(|_| look.time)
        .map(|w| w.short(look.military));
    // Further down in a stack the app is known.
    let named = n.title.is_empty() || !first;
    let second = match (when, named) {
        (Some(time), false) => fl!("note-app-time", app = n.app.clone(), time = time),
        (Some(time), true) => time,
        (None, false) => n.app.clone(),
        (None, true) => String::new(),
    };
    let head = row::with_capacity(2)
        .spacing(sp.space_xxs)
        .align_y(Alignment::End)
        // A long title takes the line and ends in an ellipsis; what is left is the app's.
        .push(ui::line(text::heading(title.clone())).width(Length::Shrink))
        .push(ui::line(text::caption(second)));
    let mut words = column::with_capacity(2).width(Length::Fill).push(head);
    // With the reply open the message is there in full, as it was, so that the line stays put.
    let body: Element<'a, Act> = match reply {
        Some(r) => text::body(cut(&r.opened, OPENED)).into(),
        None => {
            let first = n.text.replace('\n', " ");
            let body = ui::line(text::body(first.clone()));
            // Only a message that may not fit its line has the whole of it in a tooltip.
            if !look.popup && first.chars().count() <= FITS && first == n.text {
                body.into()
            } else {
                widget::tooltip(
                    body,
                    container(text::body(cut(&n.text, OPENED))).max_width(320.0),
                    widget::tooltip::Position::Bottom,
                )
                .into()
            }
        }
    };
    words = words.push(body);
    let mut top = row::with_capacity(4)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(picture(look, e))
        .push(words);
    let can = look.reachable && !e.gone;
    let can_clear = can || e.gone;
    if n.answered {
        top = top.push(text::caption(fl!("answered")));
    } else if n.can_reply && (reply.is_none() || changed) {
        let open = button::standard(fl!("reply"));
        top = top.push(open.on_press_maybe(can.then_some(Act::Reply(n.number))));
    }
    // The room of the cross is kept, so that the buttons of all entries line up.
    let cross: Element<'a, Act> = if n.clearable {
        let cross = button::icon(icon::from_name("window-close-symbolic").size(16))
            .name(fl!("clear"))
            .on_press_maybe(can_clear.then_some(Act::Remove(n.number)));
        widget::tooltip(
            cross,
            text::body(fl!("clear")),
            widget::tooltip::Position::Bottom,
        )
        .into()
    } else {
        widget::space::horizontal()
            .width(Length::Fixed(32.0))
            .into()
    };
    top = top.push(cross);
    let mut all = column::with_capacity(2).spacing(sp.space_xxs).push(top);
    if let Some(r) = reply {
        let newer = (!changed && n.text != r.opened).then(|| cut(&n.text, OPENED));
        let indent = TILE + f32::from(sp.space_xs);
        all = all.push(container(reply_line(look, r, newer, changed)).padding([
            0,
            0,
            0,
            indent as u16,
        ]));
    }
    all.into()
}

/// The line under an app's first entry: what else the app has.
fn stack_line<'a>(look: &Look<'a>, notes: &Notes, e: &Entry) -> Element<'a, Act> {
    let app = &e.note.app;
    let open = notes.is_open(app);
    let (words, arrow) = if open {
        (fl!("show-fewer"), "pan-up-symbolic")
    } else {
        (
            fl!("more-of-app", count = (e.rest as i64)),
            "pan-down-symbolic",
        )
    };
    let mut line = row::with_capacity(3)
        .align_y(Alignment::Center)
        .push(
            button::text(words)
                .trailing_icon(icon::from_name(arrow).size(16))
                .on_press(Act::Stack(app.clone())),
        )
        .push(widget::space::horizontal());
    if open {
        let can = look.reachable && notes.app_clearable(app);
        let clear = button::text(fl!("clear-these"));
        line = line.push(clear.on_press_maybe(can.then(|| Act::ClearApp(app.clone()))));
    }
    // The button's own padding stands left of its words.
    container(line).padding([0, 0, 0, TILE as u16]).into()
}

/// The entries on screen, one element for each app; `wrap` puts each entry into what the caller
/// has around it.
pub fn entries<'a, M: Clone + 'static>(
    look: &Look<'a>,
    notes: &'a Notes,
    map: fn(Act) -> M,
    wrap: impl Fn(u64, Element<'a, M>) -> Element<'a, M>,
) -> Vec<Element<'a, M>> {
    let gap = theme::spacing().space_xxs;
    let stack = |stack: &'a [Entry]| {
        let mut all = column::with_capacity(stack.len() + 1).spacing(gap);
        for (i, e) in stack.iter().enumerate() {
            all = all.push(wrap(e.note.number, entry(look, notes, e, i == 0).map(map)));
            if e.rest > 0 {
                all = all.push(stack_line(look, notes, e).map(map));
            }
        }
        all.into()
    };
    let stacks = notes.shown.chunk_by(|a, b| a.note.app == b.note.app);
    stacks.map(stack).collect()
}

/// `inside`, which says when the pointer comes onto it and leaves.
pub fn watch<'a, M: Clone + 'a>(
    inside: impl Into<Element<'a, M>>,
    on: fn(bool) -> M,
) -> Element<'a, M> {
    widget::mouse_area(inside)
        .on_enter(on(true))
        .on_exit(on(false))
        .into()
}

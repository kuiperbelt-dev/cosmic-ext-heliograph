//! The entries of the phone's notifications, the same in the window and the panel popup.

use crate::fl;
use crate::format;
use crate::gallery;
use crate::model::Note;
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
pub type Pictures = HashMap<String, Picture>;

pub struct Picture {
    handle: image::Handle,
    /// Only a white shape, which needs something dark behind it.
    white: bool,
}

impl Picture {
    pub fn new(png: Vec<u8>) -> Picture {
        Picture {
            white: is_white(&png),
            handle: image::Handle::from_bytes(png),
        }
    }
}

/// Whether what is seen of a picture is white, with nothing around it.
fn is_white(png: &[u8]) -> bool {
    let Some(picture) = gallery::decode_bytes(png, 4 * 1024 * 1024, None) else {
        return false;
    };
    let pixels = picture.into_rgba8();
    let all = pixels.pixels().len();
    let seen = pixels.pixels().filter(|p| p[3] > 127);
    let (mut count, mut white) = (0, 0);
    for p in seen {
        count += 1;
        white += usize::from(p.0[..3].iter().all(|c| *c > 225));
    }
    count > 0 && count * 10 < all * 9 && white * 20 > count * 19
}

/// Where the entries stand, and what that changes about them.
pub struct Look<'a> {
    pub pictures: &'a Pictures,
    /// The phone can be told to clear and to send.
    pub reachable: bool,
    /// The time beside the app's name; the popup has no room for it.
    pub time: bool,
    pub military: bool,
    /// A message has two lines, and its whole text in a tooltip: the popup is too narrow to tell
    /// which are cut.
    pub popup: bool,
}

fn cut(text: &str, most: usize) -> String {
    let mut short: String = text.chars().take(most).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

fn picture<'a>(look: &Look<'a>, n: &Note) -> Element<'a, Act> {
    match look.pictures.get(&n.icon) {
        Some(p) if p.white => ui::dark_tile(p.handle.clone(), TILE),
        Some(p) => image(p.handle.clone())
            .width(Length::Fixed(TILE))
            .height(Length::Fixed(TILE))
            .content_fit(ContentFit::Contain)
            .border_radius(theme::active().cosmic().radius_s())
            .into(),
        None if n.can_reply || n.answered => {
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

/// The start of a message on two lines of the popup, which are narrower beside a reply button.
/// Cut by its length: text that is given two lines and an ellipsis starts the second one with a
/// space. What is wider than usual loses its end without an ellipsis.
fn two_lines<'a>(message: &str, narrow: bool) -> Element<'a, Act> {
    let words = text::body(cut(message, if narrow { 46 } else { 58 })).width(Length::Fill);
    container(words).max_height(40.0).clip(true).into()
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
    let mut heading = row::with_capacity(2)
        .align_y(Alignment::Center)
        .push(container(head).width(Length::Fill));
    if e.rest > 0 {
        heading = heading.push(count(e, notes.is_open(&n.app)));
    }
    let mut words = column::with_capacity(2).width(Length::Fill).push(heading);
    // With the reply open the message is there in full, as it was, so that the line stays put.
    let body: Element<'a, Act> = match reply {
        Some(r) => text::body(cut(&r.opened, OPENED)).into(),
        None => {
            let first = n.text.replace('\n', " ");
            let body: Element<'a, Act> = if look.popup {
                two_lines(&first, n.can_reply)
            } else {
                ui::line(text::body(first.clone())).into()
            };
            // Only a message that may not fit its line has the whole of it in a tooltip.
            if !look.popup && first.chars().count() <= FITS && first == n.text {
                body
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
    if reply.is_some() || !n.text.is_empty() {
        words = words.push(body);
    }
    // All of the words open the stack too, a larger target than the number.
    let words: Element<'a, Act> = if e.rest > 0 && reply.is_none() {
        widget::mouse_area(words)
            .on_press(Act::Stack(n.app.clone()))
            .into()
    } else {
        words.into()
    };
    let mut top = row::with_capacity(4)
        .spacing(sp.space_xs)
        .align_y(Alignment::Center)
        .push(picture(look, n))
        .push(words);
    let can = look.reachable && !e.gone;
    let can_clear = can || e.gone;
    if n.answered {
        top = top.push(text::caption(fl!("answered")));
    } else if n.can_reply && (reply.is_none() || changed) {
        let act = can.then_some(Act::Reply(n.number));
        // The popup has no room for the word.
        top = top.push(if look.popup {
            let open = button::icon(ui::reply())
                .name(fl!("reply"))
                .on_press_maybe(act);
            widget::tooltip(
                open,
                text::body(fl!("reply")),
                widget::tooltip::Position::Bottom,
            )
            .into()
        } else {
            Element::from(button::standard(fl!("reply")).on_press_maybe(act))
        });
    }
    // The room of the cross is kept, so that the buttons of all entries line up.
    // The cross of a closed stack is for all of it.
    let stacked = e.rest > 0 && !notes.is_open(&n.app);
    let (clearable, tip, act) = if stacked {
        (
            n.clearable || notes.app_clearable(&n.app),
            fl!("clear-count", count = (e.rest as i64 + 1)),
            Act::ClearApp(n.app.clone()),
        )
    } else {
        (n.clearable, fl!("clear"), Act::Remove(n.number))
    };
    let cross: Element<'a, Act> = if clearable {
        let cross = button::icon(icon::from_name("window-close-symbolic").size(16))
            .name(tip.clone())
            .on_press_maybe(can_clear.then_some(act));
        widget::tooltip(cross, text::body(tip), widget::tooltip::Position::Bottom).into()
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

/// One notification to read only, with its text in full.
pub fn whole<'a>(look: &Look<'a>, n: &'a Note) -> Element<'a, Act> {
    let sp = theme::spacing();
    let title = if n.title.is_empty() { &n.app } else { &n.title };
    let when = format::when(n.time_ms).map(|w| w.short(look.military));
    let from = match when {
        Some(time) => fl!("note-app-time", app = n.app.clone(), time = time),
        None => n.app.clone(),
    };
    let mut words = column::with_capacity(3)
        .width(Length::Fill)
        .push(text::heading(title.clone()))
        .push(text::caption(from));
    if !n.text.is_empty() {
        words = words.push(text::body(n.text.clone()));
    }
    row::with_capacity(2)
        .spacing(sp.space_xs)
        .push(picture(look, n))
        .push(words)
        .into()
}

/// How many an app has, which opens and closes its stack.
fn count<'a>(e: &Entry, open: bool) -> Element<'a, Act> {
    let sp = theme::spacing();
    let (tip, arrow) = if open {
        (fl!("show-fewer"), "pan-up-symbolic")
    } else {
        (
            fl!("more-of-app", count = (e.rest as i64)),
            "pan-down-symbolic",
        )
    };
    let inside = row::with_capacity(2)
        .align_y(Alignment::Center)
        .push(text::caption_heading((e.rest + 1).to_string()))
        .push(icon::from_name(arrow).size(16));
    let button = button::custom(inside)
        .padding([0, sp.space_xxxs, 0, sp.space_xxs])
        .class(theme::Button::Text)
        .name(tip.clone())
        .on_press(Act::Stack(e.note.app.clone()));
    widget::tooltip(button, text::body(tip), widget::tooltip::Position::Bottom).into()
}

/// The line under the first entry of an open stack.
fn clear_line<'a>(look: &Look<'a>, notes: &Notes, app: &str) -> Element<'a, Act> {
    let can = look.reachable && notes.app_clearable(app);
    let clear = button::text(fl!("clear-these"));
    row::with_capacity(2)
        .push(widget::space::horizontal())
        .push(clear.on_press_maybe(can.then(|| Act::ClearApp(app.to_string()))))
        .into()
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
            if e.rest > 0 && notes.is_open(&e.note.app) {
                all = all.push(clear_line(look, notes, &e.note.app).map(map));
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

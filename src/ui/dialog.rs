//! The questions asked before something that cannot be taken back.

use crate::app::{App, CANCEL, Dialog, FIRST_PHONE, Message, NAME_FIELD};
use crate::files::NameProblem;
use crate::model::{Pair, PhoneEntry};
use crate::{fl, say};
use cosmic::iced::Length;
use cosmic::widget::{self, button, column, container, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::named;

/// How many names the question spells out.
const NAMED: usize = 3;

/// The names, as one reads them: "A and B", "A, B, C and 4 more".
fn names(entries: &[PhoneEntry]) -> String {
    let shown: Vec<&str> = entries
        .iter()
        .take(NAMED)
        .map(|e| e.name.as_str())
        .collect();
    if entries.len() > NAMED {
        let (names, count) = (shown.join(", "), entries.len() - NAMED);
        return fl!("names-and-more", names = names, count = count);
    }
    match shown.split_last() {
        Some((last, [])) => last.to_string(),
        Some((last, rest)) => {
            let (names, last) = (rest.join(", "), last.to_string());
            fl!("names-and", names = names, last = last)
        }
        None => String::new(),
    }
}

pub fn view(app: &App) -> Option<Element<'_, Message>> {
    let cancel = |label: String| {
        named::alone(
            button::standard(label)
                .on_press(Message::Dismiss)
                .id(CANCEL.clone()),
        )
    };
    let dialog = match app.dialog.as_ref()? {
        Dialog::Delete { entries, .. } => {
            let folders = entries.iter().filter(|e| e.folder).count();
            let count = entries.len();
            let title = if folders == 0 {
                fl!("delete-files-title", count = count)
            } else if folders == count {
                fl!("delete-folders-title", count = count)
            } else {
                fl!("delete-items-title", count = count)
            };
            let body = if folders > 0 {
                let names = names(entries);
                fl!("delete-body-folders", names = names, count = folders)
            } else {
                fl!("delete-body", names = names(entries))
            };
            widget::dialog()
                .title(title)
                .body(body)
                .primary_action(button::destructive(fl!("delete")).on_press(Message::Confirm))
                .secondary_action(cancel(fl!("cancel")))
        }
        Dialog::Name {
            own, name, refused, ..
        } => {
            let old = own.as_ref().map(|o| o.1.as_str());
            let problem = app.files.name_problem(name, old);
            // The name it has already is no clash and no change.
            let why = match problem {
                _ if old == Some(name.as_str()) => None,
                None | Some(NameProblem::Blank) => refused.clone(),
                Some(NameProblem::Slash) => Some(fl!("name-slash")),
                Some(NameProblem::Dots) => Some(fl!("name-dots")),
                Some(NameProblem::Long) => Some(fl!("name-long")),
                Some(NameProblem::Taken) => Some(say::phone_files("exists")),
            };
            let (title, verb) = match own {
                Some(_) => (fl!("rename-title"), fl!("rename")),
                None => (fl!("new-folder-title"), fl!("create")),
            };
            let field = widget::text_input("", name.as_str())
                .id(NAME_FIELD.clone())
                .label(fl!("name-label"))
                .on_input(Message::NameInput)
                .on_submit(|_| Message::Confirm);
            // The line below keeps its room, so the dialog does not grow as one types.
            let note = container(text::caption(why.unwrap_or_default()))
                .height(Length::Fixed(f32::from(theme::spacing().space_l)));
            let body = column::with_capacity(2)
                .spacing(theme::spacing().space_xxs)
                .push(named::alone(field))
                .push(note);
            widget::dialog()
                .title(title)
                .control(body)
                .primary_action(
                    button::suggested(verb)
                        .on_press_maybe(problem.is_none().then_some(Message::Confirm)),
                )
                .secondary_action(cancel(fl!("cancel")))
        }
        Dialog::NotRinging => widget::dialog()
            .title(fl!("not-ringing-title"))
            .body(fl!("not-ringing-body"))
            .primary_action(cancel(fl!("close"))),
        Dialog::SendTo { .. } => {
            let phones = app.devices.iter();
            let phones = phones.filter(|d| d.pair == Pair::Paired && d.reachable);
            let buttons: Vec<Element<'_, Message>> = phones
                .enumerate()
                .map(|(i, d)| {
                    let phone = button::standard(d.name.clone())
                        .on_press(Message::SendTo(d.id.clone()))
                        .width(Length::Fill);
                    if i == 0 {
                        named::alone(phone.id(FIRST_PHONE.clone()))
                    } else {
                        phone.into()
                    }
                })
                .collect();
            let none = app.listed && buttons.is_empty();
            let question = widget::dialog()
                .title(fl!("send-to-which"))
                .control(column::with_children(buttons).spacing(theme::spacing().space_xxs))
                .secondary_action(cancel(fl!("cancel")));
            if none {
                question.body(fl!("send-no-phone"))
            } else {
                question
            }
        }
        Dialog::Unpair { name, .. } => widget::dialog()
            .title(fl!("unpair-title", name = name.clone()))
            .body(fl!("unpair-body"))
            .primary_action(button::standard(fl!("unpair")).on_press(Message::Confirm))
            .secondary_action(cancel(fl!("cancel"))),
    };
    Some(dialog.into())
}

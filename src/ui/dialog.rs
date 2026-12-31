//! The questions asked before something that cannot be taken back.

use crate::app::{App, CANCEL, Dialog, Message};
use crate::fl;
use crate::model::PhoneEntry;
use cosmic::Element;
use cosmic::widget::{self, button};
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
            let mut body = fl!("delete-body", names = names(entries));
            if folders > 0 {
                body = format!("{body} {}", fl!("delete-contents", count = folders));
            }
            widget::dialog()
                .title(title)
                .body(body)
                .primary_action(button::destructive(fl!("delete")).on_press(Message::Confirm))
                .secondary_action(cancel(fl!("cancel")))
        }
        Dialog::NotRinging => widget::dialog()
            .title(fl!("not-ringing-title"))
            .body(fl!("not-ringing-body"))
            .primary_action(cancel(fl!("close"))),
        Dialog::Unpair { name, .. } => widget::dialog()
            .title(fl!("unpair-title", name = name.clone()))
            .body(fl!("unpair-body"))
            .primary_action(button::standard(fl!("unpair")).on_press(Message::Confirm))
            .secondary_action(cancel(fl!("cancel"))),
    };
    Some(dialog.into())
}

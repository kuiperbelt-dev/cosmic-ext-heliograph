//! The settings drawer. Every change goes to the daemon at once.

use crate::app::{App, Message};
use crate::format;
use crate::model::{ClipboardSettings, NoteSettings};
use crate::{fl, say};
use cosmic::iced::Length;
use cosmic::widget::{self, button, column, settings, text};
use cosmic::{Element, theme};
use cosmic_ext_parts::files_menu::State;

/// A name with an optional second line, and the control at the right.
pub(super) fn line<'a>(
    name: String,
    second: Option<String>,
    control: impl Into<Element<'a, Message>>,
) -> Element<'a, Message> {
    let mut words = column::with_capacity(2)
        .width(Length::Fill)
        .push(text::body(name));
    if let Some(second) = second {
        words = words.push(text::caption(second));
    }
    settings::item_row(vec![words.into(), control.into()])
        .align_y(cosmic::iced::Alignment::Center)
        .into()
}

pub(super) fn switch<'a>(
    on: bool,
    set: Option<impl Fn(bool) -> Message + 'a>,
) -> Element<'a, Message> {
    widget::toggler(on).on_toggle_maybe(set).into()
}

/// The choices for an app's notifications, as the daemon names them.
const CHOICES: [&str; 3] = ["popup", "list", "never"];

fn notifications<'a>(sections: &mut Vec<Element<'a, Message>>, n: &'a NoteSettings) {
    let (show, texts) = (n.show, n.text);
    sections.push(
        settings::section()
            .title(fl!("notifications"))
            .add(line(
                fl!("notifications-show"),
                None,
                switch(show, Some(move |v| Message::SetNotes(v, texts))),
            ))
            .add(line(
                fl!("notifications-text"),
                Some(fl!("notifications-text-off")),
                switch(texts, show.then_some(move |v| Message::SetNotes(show, v))),
            ))
            .into(),
    );
    if !n.apps.is_empty() {
        let rows = n.apps.iter().fold(
            settings::section().title(fl!("notifications-apps")),
            |section, (app, choice)| {
                let words = vec![
                    fl!("notifications-popup"),
                    fl!("notifications-list"),
                    fl!("notifications-never"),
                ];
                let chosen = CHOICES.iter().position(|c| c == choice);
                let name = app.clone();
                let pick = widget::dropdown(words, chosen, move |i| {
                    Message::SetNoteApp(name.clone(), CHOICES[i.min(2)])
                });
                section.add(line(app.clone(), None, pick))
            },
        );
        sections.push(rows.into());
        sections.push(text::caption(fl!("notifications-appears")).into());
    } else if show {
        // The computer cannot see that the phone has not been allowed to send them.
        sections.push(text::caption(fl!("notifications-allow")).into());
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let sp = theme::spacing();
    let mut sections: Vec<Element<'_, Message>> = Vec::with_capacity(5);
    let phone = app.device().filter(|d| d.id == app.phone.id);
    if let Some(d) = phone {
        sections.push(text::caption(d.name.clone()).into());
    }
    if phone.is_some_and(|d| !d.offers_files()) {
        sections.push(
            settings::section()
                .add(line(
                    fl!("pictures"),
                    Some(fl!("not-with-this-phone")),
                    widget::space::horizontal().width(0),
                ))
                .into(),
        );
    } else if let (Some(_), Some(p)) = (phone, &app.phone.pictures) {
        let older = if p.older {
            button::standard(fl!("cancel")).on_press(Message::OlderPictures(false))
        } else {
            button::standard(fl!("copy-all"))
                .on_press_maybe(p.on.then_some(Message::OlderPictures(true)))
        };
        sections.push(
            settings::section()
                .add(line(
                    fl!("copy-new-pictures"),
                    None,
                    switch(p.on, Some(Message::CopyPictures)),
                ))
                .add(line(
                    fl!("folder"),
                    Some(format::folder(&p.folder)),
                    button::standard(fl!("change")).on_press(Message::ChoosePictureFolder),
                ))
                .add(line(
                    fl!("older-pictures"),
                    (app.phone.status.left_out > 0)
                        .then(|| fl!("only-on-phone", count = app.phone.status.left_out)),
                    older,
                ))
                .into(),
        );
    }
    let notes = app
        .note_settings
        .as_ref()
        .filter(|n| phone.is_some_and(|d| d.id == n.0));
    let clipboard = (phone, &app.phone.clipboard);
    if let (Some(_), Some(c)) = clipboard {
        let usable = c.error.is_empty();
        let set = |on: bool, change: fn(&mut ClipboardSettings, bool)| {
            let settings = c.clone();
            on.then_some(move |v: bool| {
                let mut settings = settings.clone();
                change(&mut settings, v);
                Message::Clipboards(settings)
            })
        };
        let mut section = settings::section()
            .add(line(
                fl!("send-copied"),
                Some(fl!("send-copied-hint")),
                switch(c.send, set(usable, |c, v| c.send = v)),
            ))
            .add(line(
                fl!("receive-copied"),
                None,
                switch(c.receive, set(usable, |c, v| c.receive = v)),
            ))
            .add(line(
                fl!("leave-out-passwords"),
                None,
                // The daemon's switch says that marked passwords are sent too.
                switch(!c.passwords, set(usable && c.send, |c, v| c.passwords = !v)),
            ))
            .add(line(
                fl!("copy-shared-pictures"),
                Some(fl!("copy-shared-pictures-hint")),
                switch(c.pictures, set(usable, |c, v| c.pictures = v)),
            ));
        if !usable {
            section = section.add(text::body(say::clipboard(&c.error)));
        }
        sections.push(section.into());
    }
    if let Some((_, n)) = notes {
        notifications(&mut sections, n);
    }
    let mut computer = settings::section().add(line(
        fl!("received-files"),
        Some(format::folder(&app.download_dir)),
        button::standard(fl!("change"))
            .on_press_maybe(app.proxy.as_ref().map(|_| Message::ChooseDownloadDir)),
    ));
    if let Some(shown) = app.in_panel {
        computer = computer.add(line(
            fl!("show-in-panel"),
            None,
            switch(shown, Some(Message::ShowInPanel)),
        ));
    }
    if let Some(state) = app.in_files {
        let unreadable = state == State::Unreadable;
        computer = computer.add(line(
            fl!("files-menu"),
            unreadable.then(|| fl!("files-menu-unreadable")),
            switch(
                state == State::On,
                (!unreadable).then_some(Message::ShowInFiles),
            ),
        ));
    }
    sections.push(computer.into());
    if let Some(d) = phone {
        sections.push(
            settings::section()
                .add(line(
                    d.name.clone(),
                    None,
                    button::standard(fl!("unpair")).on_press(Message::AskUnpair(d.id.clone())),
                ))
                .into(),
        );
    }
    column::with_children(sections)
        .spacing(sp.space_s)
        .width(Length::Fill)
        .into()
}

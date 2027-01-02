//! Every key the window handles, each also reachable from a menu or named on the shortcuts page.

use cosmic::iced::core::keyboard::{Key, key::Named};
use cosmic::widget::menu::key_bind::Modifier::{self, Alt, Ctrl, Shift};
use cosmic::widget::menu::{self, KeyBind};
use std::collections::HashMap;

use crate::app::Message;
use crate::fl;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Command {
    AddPhone,
    SendFiles,
    SendFolder,
    CopyFolderFromComputer,
    FindPhone,
    Quit,
    CopyToComputer,
    Preview,
    SelectAll,
    Delete,
    Search,
    Rename,
    NewFolder,
    Sidebar,
    Overview,
    Files,
    Refresh,
    Cleared,
    ForgetCleared,
    Settings,
    Shortcuts,
    About,
    Open,
    /// The file last pressed with the right button.
    OpenFile,
    CopyFile,
    ShowFile,
    /// The app of the notification last pressed with the right button.
    ListApp,
    NeverApp,
    Up,
    Previous,
    Next,
    First,
    Last,
    PageUp,
    PageDown,
    ExtendPrevious,
    ExtendNext,
    Pick,
    Left,
    Right,
    ExtendLeft,
    ExtendRight,
    AsList,
    AsGrid,
    SortName,
    SortSize,
    SortChanged,
}

impl menu::Action for Command {
    type Message = Message;

    fn message(&self) -> Message {
        Message::Command(*self)
    }
}

impl Command {
    /// Whether holding its key does it again and again: only what moves the keyboard.
    /// Whether it moves through the list by rows.
    pub fn walks(self) -> bool {
        use Command::*;
        matches!(
            self,
            Previous | Next | ExtendPrevious | ExtendNext | PageUp | PageDown
        )
    }

    pub fn repeats(self) -> bool {
        use Command::*;
        matches!(
            self,
            Previous
                | Next
                | First
                | Last
                | PageUp
                | PageDown
                | ExtendPrevious
                | ExtendNext
                | Left
                | Right
                | ExtendLeft
                | ExtendRight
        )
    }

    /// The words of its menu entry and of its line on the shortcuts page.
    pub fn words(self) -> String {
        match self {
            Command::AddPhone => fl!("menu-add-phone"),
            Command::SendFiles => fl!("menu-send-files"),
            Command::SendFolder => fl!("menu-send-folder"),
            Command::CopyFolderFromComputer => fl!("menu-copy-folder-from-computer"),
            Command::FindPhone => fl!("find-phone"),
            Command::Quit => fl!("menu-quit"),
            Command::CopyToComputer => fl!("menu-copy-to-computer"),
            Command::Preview => fl!("menu-preview"),
            Command::SelectAll => fl!("menu-select-all"),
            Command::Delete => fl!("menu-delete"),
            Command::Search => fl!("menu-search"),
            Command::Rename => fl!("menu-rename"),
            Command::NewFolder => fl!("menu-new-folder"),
            Command::Sidebar => fl!("menu-sidebar"),
            Command::Overview => fl!("overview"),
            Command::Files => fl!("files"),
            Command::Refresh => fl!("menu-refresh"),
            Command::Cleared => fl!("menu-cleared"),
            Command::ForgetCleared => fl!("cleared-forget"),
            Command::Settings => fl!("menu-settings"),
            Command::Shortcuts => fl!("menu-shortcuts"),
            Command::About => fl!("menu-about", name = crate::APP_NAME),
            Command::Open => fl!("key-open"),
            Command::OpenFile => fl!("open"),
            Command::CopyFile => fl!("copy"),
            Command::ShowFile => fl!("show-in-files"),
            Command::ListApp => fl!("notification-list-app"),
            Command::NeverApp => fl!("notification-never-app"),
            Command::Up => fl!("key-up"),
            Command::Previous => fl!("key-previous"),
            Command::Next => fl!("key-next"),
            Command::First => fl!("key-first"),
            Command::Last => fl!("key-last"),
            Command::PageUp => fl!("key-page-up"),
            Command::PageDown => fl!("key-page-down"),
            Command::ExtendPrevious => fl!("key-extend-previous"),
            Command::ExtendNext => fl!("key-extend-next"),
            Command::Pick => fl!("key-pick"),
            Command::Left => fl!("key-left"),
            Command::Right => fl!("key-right"),
            Command::ExtendLeft => fl!("key-extend-left"),
            Command::ExtendRight => fl!("key-extend-right"),
            Command::AsList => fl!("view-list"),
            Command::AsGrid => fl!("view-grid"),
            Command::SortName => fl!("column-name"),
            Command::SortSize => fl!("column-size"),
            Command::SortChanged => fl!("column-changed"),
        }
    }
}

/// The groups of the shortcuts page, in the order of the menus, each with its keys as written.
pub fn sections() -> Vec<(String, Vec<(String, &'static str)>)> {
    use Command::*;
    let rows = |list: &[(Command, &'static str)]| {
        list.iter()
            .map(|(c, k)| (c.words(), *k))
            .collect::<Vec<_>>()
    };
    let mut window = rows(&[
        (Sidebar, "F9"),
        (Overview, "Ctrl+1"),
        (Files, "Ctrl+2"),
        (Refresh, "F5"),
        (Cleared, "Ctrl+H"),
        (Settings, "Ctrl+,"),
        (Shortcuts, "Ctrl+?"),
    ]);
    window.push((fl!("key-escape"), "Esc"));
    vec![
        (
            fl!("menu-file"),
            rows(&[
                (AddPhone, "Ctrl+N"),
                (NewFolder, "Ctrl+Shift+N"),
                (Quit, "Ctrl+Q"),
            ]),
        ),
        (
            fl!("menu-edit"),
            rows(&[
                (Preview, "Space, Enter"),
                (CopyToComputer, "Ctrl+S"),
                (SelectAll, "Ctrl+A"),
                (Search, "Ctrl+F"),
                (Rename, "F2"),
                (Delete, "Delete"),
            ]),
        ),
        (
            fl!("files"),
            rows(&[
                (Open, "Enter"),
                (Up, "Alt+↑, Backspace"),
                (Previous, "↑"),
                (Next, "↓"),
                (First, "Home"),
                (Last, "End"),
                (PageUp, "Page Up"),
                (PageDown, "Page Down"),
                (ExtendPrevious, "Shift+↑"),
                (ExtendNext, "Shift+↓"),
                (Pick, "Ctrl+Space"),
                (Left, "←"),
                (Right, "→"),
                (ExtendLeft, "Shift+←"),
                (ExtendRight, "Shift+→"),
            ]),
        ),
        (fl!("menu-view"), window),
    ]
}

/// The key of each command. `Ctrl+?` is also answered as `Ctrl+Shift+/` and `Ctrl+/`.
pub fn binds() -> HashMap<KeyBind, Command> {
    use Command::*;
    let ch = |c: &str| Key::Character(c.into());
    let named = Key::Named;
    let table: [(&[Modifier], Key, Command); 34] = [
        (&[Ctrl], ch("n"), AddPhone),
        (&[Ctrl], ch("q"), Quit),
        (&[Ctrl], ch("s"), CopyToComputer),
        (&[Ctrl], ch("a"), SelectAll),
        (&[], named(Named::Delete), Delete),
        (&[Ctrl], ch("f"), Search),
        (&[], named(Named::F2), Rename),
        (&[Ctrl, Shift], ch("n"), NewFolder),
        (&[], named(Named::F9), Sidebar),
        (&[Ctrl], ch("1"), Overview),
        (&[Ctrl], ch("2"), Files),
        (&[], named(Named::F5), Refresh),
        (&[Ctrl], ch("h"), Cleared),
        (&[Ctrl], ch(","), Settings),
        (&[Ctrl], ch("?"), Shortcuts),
        (&[], named(Named::Enter), Open),
        (&[Alt], named(Named::ArrowUp), Up),
        (&[], named(Named::Backspace), Up),
        (&[], named(Named::ArrowUp), Previous),
        (&[], named(Named::ArrowDown), Next),
        (&[], named(Named::Home), First),
        (&[], named(Named::End), Last),
        (&[], named(Named::PageUp), PageUp),
        (&[], named(Named::PageDown), PageDown),
        (&[Shift], named(Named::ArrowUp), ExtendPrevious),
        (&[Shift], named(Named::ArrowDown), ExtendNext),
        (&[], ch(" "), Preview),
        (&[Ctrl], ch(" "), Pick),
        (&[], named(Named::ArrowLeft), Left),
        (&[], named(Named::ArrowRight), Right),
        (&[Shift], named(Named::ArrowLeft), ExtendLeft),
        (&[Shift], named(Named::ArrowRight), ExtendRight),
        (&[Ctrl, Shift], ch("/"), Shortcuts),
        (&[Ctrl], ch("/"), Shortcuts),
    ];
    table
        .into_iter()
        .map(|(modifiers, key, command)| {
            (
                KeyBind {
                    modifiers: modifiers.to_vec(),
                    key,
                },
                command,
            )
        })
        .collect()
}

/// The key map as the menus print it: one key for each entry.
pub fn menu_keys() -> HashMap<KeyBind, Command> {
    binds()
        .into_iter()
        .filter(|(bind, command)| match command {
            Command::Shortcuts => bind.key == Key::Character("?".into()),
            Command::Up => bind.key != Key::Named(Named::Backspace),
            _ => true,
        })
        .collect()
}

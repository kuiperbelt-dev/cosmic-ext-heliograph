//! Entries of the phone's files dragged into another program, as files of this computer: the
//! folder in which the daemon shows the phone's storage has them, and nothing is fetched until
//! the program that takes them reads them.

use crate::app::Message;
use crate::ui;
use cosmic::iced::clipboard::dnd::DndAction;
use cosmic::iced::clipboard::mime::AsMimeTypes;
use cosmic::iced::core::clipboard::{DndSource, IconSurface, start_dnd};
use cosmic::iced::core::widget::{Operation, Tree, tree};
use cosmic::iced::core::{
    Clipboard, Event, Layout, Length, Point, Rectangle, Shell, Size, Vector, Widget, layout, mouse,
    renderer,
};
use cosmic::iced::window;
use cosmic::widget::{container, row, text};
use cosmic::{Element, theme};
use std::borrow::Cow;
use std::path::PathBuf;

/// A press that moves this far is a drag.
const THRESHOLD: f32 = 8.0;
/// The width of what hangs on the pointer.
const WIDTH: f32 = 240.0;
const URI_LIST: &str = "text/uri-list";

/// What is dragged: the files, what hangs on the pointer, and the window left.
#[derive(Debug, Clone)]
pub struct Load {
    pub files: Vec<PathBuf>,
    pub label: String,
    pub window: window::Id,
}

/// The files as a `text/uri-list`.
struct Uris(Vec<u8>);

impl Uris {
    fn of(files: &[PathBuf]) -> Uris {
        let lines: String = files
            .iter()
            .filter_map(|f| url::Url::from_file_path(f).ok())
            .map(|u| format!("{u}\r\n"))
            .collect();
        Uris(lines.into_bytes())
    }
}

impl AsMimeTypes for Uris {
    fn available(&self) -> Cow<'static, [String]> {
        Cow::Owned(vec![URI_LIST.to_string()])
    }

    fn as_bytes(&self, mime_type: &str) -> Option<Cow<'static, [u8]>> {
        (mime_type == URI_LIST).then(|| Cow::Owned(self.0.clone()))
    }
}

/// `content`, whose presses become drags: `Message::DragBegin` says that one has moved, and once
/// `load` is there the files are on the pointer.
pub fn source<'a>(
    content: impl Into<Element<'a, Message>>,
    load: Option<Load>,
) -> Element<'a, Message> {
    Element::new(Source {
        load,
        content: content.into(),
    })
}

struct Source<'a> {
    load: Option<Load>,
    content: Element<'a, Message>,
}

#[derive(Default)]
struct Press {
    at: Option<Point>,
    moved: bool,
}

fn on_the_pointer(label: String) -> Element<'static, ()> {
    let label = ui::line(text::body(label));
    // A row keeps no state, which the state given with the icon has to match.
    row![
        container(label)
            .padding(theme::spacing().space_xs)
            .width(Length::Fixed(WIDTH))
            .class(cosmic::style::Container::Tooltip)
    ]
    .into()
}

impl Widget<Message, cosmic::Theme, cosmic::Renderer> for Source<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<Press>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(Press::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &cosmic::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        self.content
            .as_widget_mut()
            .layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &cosmic::Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &cosmic::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        let press = tree.state.downcast_mut::<Press>();
        let start = press.moved && self.load.is_some();
        // The window hears nothing of the release once another program may get the files: the
        // pressed entry is let go here, with the pointer nowhere, so that it does not count as a
        // click.
        let release = Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        let (passed, passed_cursor) = if start {
            (&release, mouse::Cursor::Unavailable)
        } else {
            (event, cursor)
        };
        self.content.as_widget_mut().update(
            &mut tree.children[0],
            passed,
            layout,
            passed_cursor,
            renderer,
            clipboard,
            shell,
            viewport,
        );
        if start {
            *press = Press::default();
            if let Some(load) = self.load.take() {
                shell.publish(Message::DragOut);
                start_dnd(
                    clipboard,
                    false,
                    Some(DndSource::Surface(load.window)),
                    Some(IconSurface::new(
                        on_the_pointer(load.label),
                        tree::State::None,
                        Vector::new(12.0, 8.0),
                    )),
                    Box::new(Uris::of(&load.files)),
                    // Never a move: nothing is taken off the phone by dragging.
                    DndAction::Copy,
                );
            }
            return;
        }
        match event {
            Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) => {
                *press = Press {
                    at: cursor.position_over(layout.bounds()),
                    moved: false,
                };
            }
            Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left)) => {
                if press.at.is_some() {
                    shell.publish(Message::DragEnd);
                }
                *press = Press::default();
            }
            Event::Mouse(mouse::Event::CursorMoved { position }) => {
                if let Some(at) = press.at
                    && !press.moved
                    && at.distance(*position) > THRESHOLD
                {
                    press.moved = true;
                    shell.publish(Message::DragBegin);
                }
            }
            _ => {}
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &cosmic::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            layout,
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut cosmic::Renderer,
        theme: &cosmic::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(
            &tree.children[0],
            renderer,
            theme,
            style,
            layout,
            cursor,
            viewport,
        );
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &cosmic::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<cosmic::iced::core::overlay::Element<'b, Message, cosmic::Theme, cosmic::Renderer>>
    {
        self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

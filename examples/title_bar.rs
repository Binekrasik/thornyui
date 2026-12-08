//! A window that switches between title bar styles: the built-in bar, a customized one with a
//! search field, one built from parts, a frameless window and the compositor's decorations.
//!
//! ```sh
//! cargo run --example title_bar
//! ```
use thornyui_app::{
    App, AppContext, Decorations, Element, Size, ToplevelSettings, WindowAction, WindowId,
    WindowState, hstack,
    thornyui::rgba,
    vstack,
    widgets::{
        TitleAlign, WindowControl, WindowControls, button, drag_area, heading, spacer, text,
        text_input, title_bar, window_button,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Standard,
    Search,
    Centered,
    Parts,
    Frameless,
    Compositor,
}

impl Style {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Standard, "Standard"),
        (Self::Search, "Search"),
        (Self::Centered, "Centered"),
        (Self::Parts, "From parts"),
        (Self::Frameless, "Frameless"),
        (Self::Compositor, "Compositor"),
    ];
}

#[derive(Default)]
struct Gallery {
    style: Style,
    query: String,
    fullscreen: bool,
}

#[derive(Clone, Debug)]
enum Message {
    Style(Style),
    Query(String),
    Fullscreen,
    Window(WindowAction),
}

impl App for Gallery {
    type Message = Message;

    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
        match message {
            Message::Style(style) => self.style = style,
            Message::Query(query) => self.query = query,
            Message::Fullscreen => {
                self.fullscreen = !self.fullscreen;
                cx.window_action(WindowId::MAIN, WindowAction::Fullscreen(self.fullscreen));
            }
            Message::Window(action) => cx.window_action(WindowId::MAIN, action),
        }
    }

    fn view(&self, _window: WindowId) -> Element<Message> {
        let styles = Style::ALL.into_iter().map(|(style, label)| {
            let choice = button(label).on_press(Message::Style(style));
            if style == self.style {
                choice.primary().into()
            } else {
                choice.into()
            }
        });
        let mut content = vstack![
            heading(3, "Title bar style"),
            thornyui_app::widgets::hstack(styles).spacing(8.0),
            button("Toggle fullscreen").on_press(Message::Fullscreen),
        ]
        .padding(24.0)
        .spacing(14.0);
        if self.style == Style::Frameless {
            // A frameless window keeps its own way to move and close.
            content = content.push(
                hstack![
                    drag_area(text("Drag here to move the window").muted()),
                    spacer(),
                    button("Close")
                        .destructive()
                        .on_press(Message::Window(WindowAction::Close)),
                ]
                .spacing(12.0),
            );
        }
        content.into()
    }

    fn title(&self, _window: WindowId) -> String {
        String::from("Title bars")
    }

    fn decorations(&self, _window: WindowId, window: &WindowState) -> Decorations<Message> {
        match self.style {
            Style::Standard => Decorations::adaptive(window, title_bar()),
            Style::Search => Decorations::adaptive(
                window,
                title_bar()
                    .height(44.0)
                    .leading(button("Menu").on_press(Message::Style(Style::Standard)))
                    .center(text_input("Search", self.query.clone()).on_input(Message::Query)),
            ),
            Style::Centered => Decorations::adaptive(
                window,
                title_bar()
                    .align(TitleAlign::Center)
                    .controls(WindowControls::CLOSE.at_start())
                    .background(rgba(0x2a33_5cff)),
            ),
            Style::Parts => Decorations::adaptive(
                window,
                hstack![
                    window_button(WindowControl::Close),
                    window_button(WindowControl::Maximize),
                    drag_area(hstack![spacer(), text("Built from parts"), spacer()]),
                    button("Minimize").on_press(Message::Window(WindowAction::Minimize)),
                ]
                .spacing(0.0),
            ),
            Style::Frameless => Decorations::frameless(),
            Style::Compositor => Decorations::compositor(),
        }
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    thornyui_app::run(
        Gallery::default(),
        ToplevelSettings {
            size: Size::new(760.0, 360.0),
            min_size: Some(Size::new(420.0, 240.0)),
            app_id: Some(String::from("dev.thornyos.TitleBars")),
            ..ToplevelSettings::default()
        },
    )
}

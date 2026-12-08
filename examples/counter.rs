//! A window with a counter and a text field.
//!
//! ```sh
//! cargo run --example counter
//! ```
use thornyui_app::{
    App, AppContext, AppEvent, Element, Key, Size, ToplevelSettings, WindowId, hstack, vstack,
    widgets::{button, heading, spacer, text, text_input},
};

#[derive(Default)]
struct Counter {
    count: i32,
    name: String,
}

#[derive(Clone, Debug)]
enum Message {
    Increment,
    Decrement,
    Reset,
    NameChanged(String),
    Quit,
}

impl App for Counter {
    type Message = Message;

    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
        match message {
            Message::Increment => self.count += 1,
            Message::Decrement => self.count -= 1,
            Message::Reset => self.count = 0,
            Message::NameChanged(name) => self.name = name,
            Message::Quit => cx.exit(),
        }
    }

    fn view(&self, _window: WindowId) -> Element<Message> {
        let greeting = if self.name.is_empty() {
            String::from("Hello!")
        } else {
            format!("Hello, {}!", self.name)
        };
        vstack![
            heading(2, greeting),
            text(format!("Count: {}", self.count)).muted(),
            hstack![
                button("-").on_press(Message::Decrement),
                button("+").primary().on_press(Message::Increment),
                spacer(),
                button("Reset").on_press(Message::Reset),
            ]
            .spacing(10.0),
            text_input("Your name", self.name.clone()).on_input(Message::NameChanged),
            text("Tab moves focus, Enter or Space presses, Escape quits.").muted(),
        ]
        .padding(24.0)
        .spacing(14.0)
        .into()
    }

    fn event(&self, _window: WindowId, event: &AppEvent) -> Option<Message> {
        match event {
            AppEvent::Key(key) if key.key == Key::Escape => Some(Message::Quit),
            _ => None,
        }
    }

    fn title(&self, _window: WindowId) -> String {
        format!("Counter: {}", self.count)
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    thornyui_app::run(
        Counter::default(),
        ToplevelSettings {
            size: Size::new(480.0, 320.0),
            min_size: Some(Size::new(320.0, 240.0)),
            app_id: Some(String::from("dev.thornyos.Counter")),
            ..ToplevelSettings::default()
        },
    )
}

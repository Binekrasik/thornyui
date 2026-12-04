//! One app with several windows: documents with their own titles, icons and state, a popup
//! menu, an about dialog and a panel on the layer shell.
//!
//! ```sh
//! cargo run -p thornyui-app --example windows
//! ```
//!
//! The panel needs a compositor with the wlr layer shell, such as Sway, Hyprland or KDE Plasma.
//! Elsewhere it closes as soon as it opens.
use std::{collections::BTreeMap, sync::Arc};
use thornyui_app::{
    Anchor, App, AppContext, AppEvent, Element, Icon, LayerSettings, PopupPlacement, PopupSettings,
    Size, ToplevelSettings, WidgetExt, WindowId, hstack,
    thornyui::{Accent, Image, Theme, ThemeOptions, Transparency},
    vstack,
    widgets::{button, spacer, text},
};

/// Accents and icon colors the documents take in turn.
const COLORS: [[u8; 3]; 4] = [
    [0xe1, 0xa0, 0x42],
    [0x3a, 0x8e, 0xe6],
    [0x4c, 0xb0, 0x6a],
    [0xc0, 0x5c, 0xd6],
];

struct Document {
    number: usize,
    count: i32,
    icon: Icon,
}

#[derive(Default)]
struct Windows {
    documents: BTreeMap<WindowId, Document>,
    opened: usize,
    menu: Option<WindowId>,
    about: Option<WindowId>,
    panel: Option<WindowId>,
}

#[derive(Clone, Debug)]
enum Message {
    NewDocument,
    Add(WindowId),
    OpenMenu,
    About,
    CloseAbout,
    TogglePanel,
    Quit,
    Closed(WindowId),
}

fn color(number: usize) -> [u8; 3] {
    COLORS[number % COLORS.len()]
}

/// A square icon filled with `rgb`.
fn square(rgb: [u8; 3]) -> Icon {
    let pixel = [rgb[0], rgb[1], rgb[2], 0xff];
    let image = Image::from_rgba(32, 32, pixel.repeat(32 * 32)).expect("32x32 RGBA pixels");
    Icon::image(Arc::new(image))
}

impl Windows {
    fn main_view(&self) -> Element<Message> {
        let panel = if self.panel.is_some() {
            "Hide panel"
        } else {
            "Show panel"
        };
        vstack![
            text("Windows").size(20.0),
            text(format!("{} documents open", self.documents.len())),
            hstack![
                button("New document")
                    .primary()
                    .on_press(Message::NewDocument),
                button(panel).on_press(Message::TogglePanel),
                spacer(),
                button("Menu").on_press(Message::OpenMenu).name("menu"),
            ],
        ]
        .padding(24.0)
        .spacing(12.0)
        .into()
    }

    fn document_view(id: WindowId, document: &Document) -> Element<Message> {
        vstack![
            text(format!("Document {}", document.number)).size(20.0),
            text(format!("Clicked {} times", document.count)),
            button("Click").primary().on_press(Message::Add(id)),
        ]
        .padding(24.0)
        .spacing(12.0)
        .into()
    }
}

impl App for Windows {
    type Message = Message;

    fn update(&mut self, message: Message, cx: &mut AppContext) {
        match message {
            Message::NewDocument => {
                self.opened += 1;
                let id = cx.open(ToplevelSettings {
                    size: Size::new(420.0, 260.0),
                    app_id: Some(String::from("dev.thornyos.ThornyUIWindows.Document")),
                    ..ToplevelSettings::default()
                });
                self.documents.insert(
                    id,
                    Document {
                        number: self.opened,
                        count: 0,
                        icon: square(color(self.opened)),
                    },
                );
            }
            Message::Add(id) => {
                if let Some(document) = self.documents.get_mut(&id) {
                    document.count += 1;
                }
            }
            Message::OpenMenu => {
                if let Some(button) = cx.bounds(WindowId::MAIN, "menu") {
                    let placement = PopupPlacement::below(button, Size::new(160.0, 96.0));
                    self.menu = Some(cx.open(PopupSettings::new(WindowId::MAIN, placement)));
                }
            }
            Message::About => {
                if let Some(menu) = self.menu {
                    cx.close(menu);
                }
                if self.about.is_none() {
                    self.about = Some(cx.open(ToplevelSettings {
                        size: Size::new(320.0, 160.0),
                        parent: Some(WindowId::MAIN),
                        resizable: false,
                        ..ToplevelSettings::default()
                    }));
                }
            }
            Message::CloseAbout => {
                if let Some(about) = self.about {
                    cx.close(about);
                }
            }
            Message::TogglePanel => match self.panel {
                Some(panel) => cx.close(panel),
                None => self.panel = Some(cx.open(LayerSettings::bar(Anchor::TOP, 36.0))),
            },
            Message::Quit => cx.exit(),
            Message::Closed(id) => {
                self.documents.remove(&id);
                for slot in [&mut self.menu, &mut self.about, &mut self.panel] {
                    if *slot == Some(id) {
                        *slot = None;
                    }
                }
            }
        }
    }

    fn view(&self, window: WindowId) -> Element<Message> {
        if let Some(document) = self.documents.get(&window) {
            Self::document_view(window, document)
        } else if Some(window) == self.menu {
            vstack![
                button("About").on_press(Message::About),
                button("Quit").on_press(Message::Quit),
            ]
            .padding(8.0)
            .into()
        } else if Some(window) == self.about {
            vstack![
                text("ThornyUI windows example"),
                button("Close").on_press(Message::CloseAbout),
            ]
            .padding(16.0)
            .spacing(12.0)
            .into()
        } else if Some(window) == self.panel {
            hstack![
                text("ThornyUI panel"),
                spacer(),
                button("New document").on_press(Message::NewDocument),
            ]
            .padding(4.0)
            .spacing(8.0)
            .into()
        } else {
            self.main_view()
        }
    }

    fn event(&self, window: WindowId, event: &AppEvent) -> Option<Message> {
        (*event == AppEvent::Closed).then_some(Message::Closed(window))
    }

    fn title(&self, window: WindowId) -> String {
        if let Some(document) = self.documents.get(&window) {
            format!("Document {} ({} clicks)", document.number, document.count)
        } else if Some(window) == self.about {
            String::from("About")
        } else {
            String::from("Windows")
        }
    }

    fn icon(&self, window: WindowId) -> Option<Icon> {
        self.documents
            .get(&window)
            .map(|document| document.icon.clone())
    }

    fn theme(&self, window: WindowId) -> Theme {
        let mut options = ThemeOptions {
            transparency: Transparency::Opaque,
            ..ThemeOptions::default()
        };
        if let Some(document) = self.documents.get(&window) {
            let [r, g, b] = color(document.number);
            options.accent = Accent(u32::from_be_bytes([0, r, g, b]));
        }
        Theme::new(options)
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    let settings = ToplevelSettings {
        size: Size::new(520.0, 200.0),
        app_id: Some(String::from("dev.thornyos.ThornyUIWindows")),
        ..ToplevelSettings::default()
    };
    thornyui_app::run(Windows::default(), settings)
}

//! A gallery of the built-in controls in each of their states: text and password fields, text
//! areas, buttons with labels and icons, headings, checkboxes, radios, switches, progress bars,
//! a spinner, sliders and a dialog with a section that folds away.
//!
//! ```sh
//! cargo run --example gallery
//! ```
use std::time::Duration;
use thornyui_app::{
    App, AppContext, AppEvent, Decorations, Element, Key, Overflow, Size, ToplevelSettings,
    WidgetExt, WindowId, WindowState, hstack,
    thornyui::{
        ColorScheme, FontWeight, Icon, TextAlign, Theme, ThemeOptions, Transparency,
        anim::{Easing, Spring, Transition},
        images::fallback_icon,
        theme::TEXT_CAPTION,
    },
    vstack,
    widgets::{
        Align, Enter, Insets, Layer, Placement, Pose, button, checkbox, container, disclosure,
        grid, heading, icon_button, image, layers, motion, multiline_text, progress_bar, radio,
        slider, spinner, switch, text, text_area, text_input, title_bar,
    },
};

const LOGIN: Icon = Icon::new("login", include_bytes!("assets/login.svg"));
const LOGOUT: Icon = Icon::new("logout", include_bytes!("assets/logout.svg"));
const LOREM: &str = "Lorem ipsum dolor sit amet, consectetur adipiscing elit, sed do eiusmod \
                     tempor incididunt ut labore et dolore magna aliqua.";
/// The width of each column of cards.
const COLUMN: f32 = 410.0;
/// The space inside a card and between its rows.
const CARD_PADDING: f32 = 15.0;

/// The permission request the dialog shows.
#[derive(Default)]
struct Request {
    advanced: bool,
    password: String,
}

#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is the state of one control in the gallery"
)]
struct Gallery {
    username: String,
    password: String,
    saved: String,
    shown: String,
    revealed: bool,
    paragraph: String,
    notes: String,
    news: bool,
    more_news: bool,
    option: usize,
    updates: bool,
    defer: bool,
    progress: f32,
    volume: f32,
    light: bool,
    request: Option<Request>,
    status: String,
}

impl Default for Gallery {
    fn default() -> Self {
        Self {
            username: String::new(),
            password: String::new(),
            saved: String::from("correct horse battery"),
            shown: String::from("WiaQT%P0Tcy4fzM#nv65"),
            revealed: true,
            paragraph: String::new(),
            notes: String::from(LOREM),
            news: true,
            more_news: false,
            option: 0,
            updates: true,
            defer: false,
            progress: 0.39,
            volume: 0.6,
            light: false,
            request: None,
            status: String::new(),
        }
    }
}

#[derive(Clone, Debug)]
enum Message {
    Username(String),
    Password(String),
    Saved(String),
    Shown(String),
    Reveal(bool),
    Paragraph(String),
    Notes(String),
    News(bool),
    MoreNews(bool),
    Option(usize),
    Updates(bool),
    Defer(bool),
    Tick,
    Volume(f32),
    Light(bool),
    Request,
    Advanced(bool),
    RequestPassword(String),
    Approve,
    Reject,
    LogIn,
    LogOut,
    Quit,
}

/// A card that groups a column's controls.
fn card(content: impl Into<Element<Message>>) -> Element<Message> {
    container(content)
        .card()
        .padding(CARD_PADDING)
        .width(COLUMN)
        .into()
}

impl Gallery {
    fn text_inputs(&self) -> Element<Message> {
        card(
            vstack![
                text_input("Enter username", self.username.clone()).on_input(Message::Username),
                text_input("Enter your password", self.password.clone())
                    .password()
                    .on_input(Message::Password),
                text_input("Enter your password", self.saved.clone())
                    .password()
                    .on_input(Message::Saved),
                text_input("Enter your password", self.shown.clone())
                    .password()
                    .on_reveal(self.revealed, Message::Reveal)
                    .on_input(Message::Shown),
                text_area("Write a paragraph...", self.paragraph.clone())
                    .on_input(Message::Paragraph)
                    .height(144.0),
                text_area("Write a paragraph...", self.notes.clone())
                    .on_input(Message::Notes)
                    .height(144.0),
            ]
            .spacing(CARD_PADDING),
        )
    }

    fn buttons() -> Element<Message> {
        card(
            vstack![
                grid(
                    2,
                    [
                        button("Approve").into(),
                        button("Reject").on_press(Message::Reject).into(),
                    ],
                )
                .spacing(CARD_PADDING),
                hstack![
                    container(button("Log in").icon(LOGIN).on_press(Message::LogIn)).width(183.0),
                    icon_button(LOGOUT)
                        .on_press(Message::LogOut)
                        .name("log-out"),
                ]
                .spacing(CARD_PADDING),
                button("Request permission")
                    .primary()
                    .on_press(Message::Request)
                    .name("request"),
            ]
            .spacing(CARD_PADDING),
        )
    }

    fn headings() -> Element<Message> {
        container(
            vstack![
                heading(1, "First heading"),
                heading(2, "Second heading"),
                heading(3, "Third heading"),
                multiline_text(LOREM),
            ]
            .spacing(8.0),
        )
        .card()
        .padding(Insets::symmetric(24.0, 30.0))
        .width(COLUMN)
        .into()
    }

    fn toggles(&self) -> Element<Message> {
        let options = ["Option A", "Option B"]
            .into_iter()
            .enumerate()
            .map(|(index, label)| {
                radio(label, self.option == index)
                    .on_select(Message::Option(index))
                    .into()
            })
            .chain([radio::<Message>("Option C", self.option == 2).into()]);
        card(
            vstack![
                hstack![
                    container(
                        vstack![
                            checkbox("Receive news", self.news).on_toggle(Message::News),
                            checkbox("Receive more news", self.more_news)
                                .on_toggle(Message::MoreNews),
                            checkbox::<Message>("Receive anything else", false),
                        ]
                        .spacing(2.0),
                    )
                    .width(196.0),
                    thornyui_app::widgets::vstack(options).spacing(2.0),
                ],
                vstack![
                    switch("Enable updates", self.updates).on_toggle(Message::Updates),
                    switch("Defer installation", self.defer).on_toggle(Message::Defer),
                    switch::<Message>("Crack open a fortune cookie", false),
                ]
                .spacing(2.0),
            ]
            .spacing(10.0),
        )
    }

    fn indicators(&self) -> Element<Message> {
        card(
            vstack![
                vstack![text("Loading packages"), progress_bar(Some(self.progress))].spacing(10.0),
                vstack![text("Waiting for the network").muted(), progress_bar(None),].spacing(10.0),
                hstack![spinner(20.0), text("Checking for updates").muted(),]
                    .spacing(10.0)
                    .align(Align::Center),
                hstack![
                    text("Volume"),
                    slider(0.0..=1.0, self.volume)
                        .previous(Some(0.25))
                        .on_change(Message::Volume),
                    container(text(format!("{:.0} %", self.volume * 100.0))).width(44.0),
                ]
                .spacing(12.0)
                .align(Align::Center),
                hstack![
                    text("Muted"),
                    slider(0.0..=1.0, self.volume)
                        .muted(true)
                        .compact()
                        .on_change(Message::Volume),
                    text("Unavailable").muted(),
                    slider(0.0..=1.0, 0.4),
                ]
                .spacing(12.0)
                .align(Align::Center),
            ]
            .spacing(18.0),
        )
    }

    /// The ports behind the dialog's "Advanced info", folding away while it is closed.
    fn advanced(request: &Request) -> Element<Message> {
        motion(
            container(
                hstack![
                    vstack![
                        text("Allow ports").size(TEXT_CAPTION),
                        text("incoming → 25565/TCP").size(TEXT_CAPTION),
                        text("outgoing ← 25565/TCP").size(TEXT_CAPTION),
                    ]
                    .spacing(4.0),
                    vstack![
                        text("Deny ports").size(TEXT_CAPTION),
                        text("outgoing ← 25570/TCP").size(TEXT_CAPTION),
                    ]
                    .spacing(4.0),
                ]
                .spacing(24.0),
            )
            .align_x(Align::Center)
            .padding(Insets {
                top: 12.0,
                ..Insets::default()
            }),
        )
        .enter(Enter::new(
            Pose {
                x: 0.0,
                y: -8.0,
                opacity: 0.0,
            },
            Transition::timed(Duration::from_millis(220), Easing::DECELERATE),
        ))
        .hidden(!request.advanced)
        .exit(Pose {
            x: 0.0,
            y: -8.0,
            opacity: 0.0,
        })
        .collapse()
        .layout(Transition::spring(Spring::SNAPPY))
        .into()
    }

    /// The permission dialog from the sketch, as a modal layer over the gallery.
    fn dialog(request: &Request) -> Element<Message> {
        let approve = button("Approve");
        let approve = if request.password.is_empty() {
            approve
        } else {
            approve.primary().on_press(Message::Approve)
        };
        let content = vstack![
            container(heading(3, "Firewall changes requested")).align_x(Align::Center),
            container(
                hstack![
                    image(fallback_icon()).size(64.0, 64.0).rounded(32.0),
                    vstack![
                        text("Prism Launcher")
                            .size(17.0)
                            .weight(FontWeight::SEMIBOLD),
                        text("/usr/bin/prismlauncher").size(13.0),
                    ]
                    .spacing(5.0),
                ]
                .spacing(20.0)
                .align(Align::Center),
            )
            .align_x(Align::Center),
            multiline_text("The application wants to allow 2 connections and deny 1 connection.")
                .size(13.0)
                .align(TextAlign::Center),
            vstack![
                container(
                    disclosure("Advanced info", request.advanced).on_toggle(Message::Advanced)
                )
                .align_x(Align::Center),
                Self::advanced(request),
            ]
            .align(Align::Stretch),
            text_input("Enter your password", request.password.clone())
                .password()
                .on_input(Message::RequestPassword)
                .on_submit(Message::Approve),
            grid(
                2,
                [
                    approve.into(),
                    button("Reject").on_press(Message::Reject).into(),
                ],
            )
            .spacing(10.0),
        ]
        .spacing(16.0)
        .align(Align::Stretch);
        let dialog = container(content)
            .dialog()
            .padding(Insets {
                top: 24.0,
                right: 10.0,
                bottom: 10.0,
                left: 10.0,
            })
            .width(400.0);
        // The dialog rises into place as it opens, and grows with its folding section at
        // once rather than trailing it.
        motion(dialog)
            .enter(Enter::new(
                Pose {
                    x: 0.0,
                    y: 16.0,
                    opacity: 0.0,
                },
                Transition::spring(Spring::from_response(0.35, 0.8)),
            ))
            .layout(Transition::Instant)
            .into()
    }
}

impl App for Gallery {
    type Message = Message;

    fn start(&mut self, cx: &mut AppContext<'_, Message>) {
        cx.every(Duration::from_millis(1400), || Message::Tick);
    }

    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
        match message {
            Message::Username(value) => self.username = value,
            Message::Password(value) => self.password = value,
            Message::Saved(value) => self.saved = value,
            Message::Shown(value) => self.shown = value,
            Message::Reveal(shown) => self.revealed = shown,
            Message::Paragraph(value) => self.paragraph = value,
            Message::Notes(value) => self.notes = value,
            Message::News(on) => self.news = on,
            Message::MoreNews(on) => self.more_news = on,
            Message::Option(index) => self.option = index,
            Message::Updates(on) => self.updates = on,
            Message::Defer(on) => self.defer = on,
            Message::Tick => {
                self.progress = if self.progress >= 1.0 {
                    0.0
                } else {
                    (self.progress + 0.12).min(1.0)
                };
            }
            Message::Volume(value) => self.volume = value,
            Message::Light(on) => self.light = on,
            Message::Request => self.request = Some(Request::default()),
            Message::Advanced(open) => {
                if let Some(request) = &mut self.request {
                    request.advanced = open;
                }
            }
            Message::RequestPassword(value) => {
                if let Some(request) = &mut self.request {
                    request.password = value;
                }
            }
            Message::Approve => {
                if self
                    .request
                    .as_ref()
                    .is_some_and(|request| !request.password.is_empty())
                {
                    self.request = None;
                    self.status = String::from("Approved");
                }
            }
            Message::Reject => {
                self.request = None;
                self.status = String::from("Rejected");
            }
            Message::LogIn => self.status = String::from("Logged in"),
            Message::LogOut => self.status = String::from("Logged out"),
            Message::Quit => cx.exit(),
        }
    }

    fn view(&self, _window: WindowId) -> Element<Message> {
        let page = hstack![
            vstack![self.text_inputs(), self.toggles()].spacing(20.0),
            vstack![Self::buttons(), Self::headings(), self.indicators()].spacing(20.0),
        ]
        .spacing(20.0)
        .padding(20.0)
        .align(Align::Start);
        let mut view = layers(page);
        if let Some(request) = &self.request {
            view = view.layer(
                Layer::new(Self::dialog(request), Placement::Center)
                    .modal()
                    .on_dismiss(Message::Reject),
            );
        }
        view.into()
    }

    fn event(&self, _window: WindowId, event: &AppEvent) -> Option<Message> {
        match event {
            AppEvent::Key(key) if key.key == Key::Escape && self.request.is_none() => {
                Some(Message::Quit)
            }
            _ => None,
        }
    }

    fn title(&self, _window: WindowId) -> String {
        if self.status.is_empty() {
            String::from("Gallery")
        } else {
            format!("Gallery: {}", self.status)
        }
    }

    fn theme(&self, _window: WindowId) -> Theme {
        Theme::new(ThemeOptions {
            scheme: if self.light {
                ColorScheme::Light
            } else {
                ColorScheme::Dark
            },
            transparency: Transparency::Opaque,
            ..ThemeOptions::default()
        })
    }

    fn decorations(&self, _window: WindowId, window: &WindowState) -> Decorations<Message> {
        Decorations::adaptive(
            window,
            title_bar().trailing(
                switch("Light", self.light)
                    .on_toggle(Message::Light)
                    .name("appearance"),
            ),
        )
        .overflow(Overflow::Auto)
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    thornyui_app::run(
        Gallery::default(),
        ToplevelSettings {
            size: Size::new(880.0, 890.0),
            min_size: Some(Size::new(480.0, 360.0)),
            app_id: Some(String::from("dev.thornyos.Gallery")),
            ..ToplevelSettings::default()
        },
    )
}

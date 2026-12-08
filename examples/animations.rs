//! A tour of the animation system: easing curves and springs, layout animations, a card you
//! drag while the framework resizes it and moves it on its own, list items that enter, reorder
//! and leave, scroll-driven effects and animated scrolling, and the built-in controls'
//! transitions.
//!
//! ```sh
//! cargo run --example animations
//! ```
use std::time::Duration;
use thornyui_app::{
    App, AppContext, AppEvent, Axis, Element, Key, LayoutCx, PaintCx, ScrollAlign, Size,
    ToplevelSettings, Widget, WidgetExt, WindowId, hstack,
    thornyui::{
        Bounds, Quad, Rgba, Shadow,
        anim::{Curve, Direction, Easing, Iterations, Keyframes, Spring, StepPosition, Transition},
        rgba,
    },
    vstack,
    widgets::{
        Align, DragPhase, DragUpdate, Enter, Insets, Pose, button, checkbox, container, heading,
        motion, multiline_text, progress_bar, radio, scroll_view, slider, spacer, switch, text,
        text_input,
    },
};

const BOARD_HEIGHT: f32 = 300.0;
const TRACK_WIDTH: f32 = 380.0;
const NOTE_WIDTHS: [f32; 2] = [190.0, 290.0];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
enum Page {
    #[default]
    Curves,
    Drag,
    Lists,
    Scrolling,
    Controls,
}

impl Page {
    const ALL: [(Self, &'static str); 5] = [
        (Self::Curves, "Curves"),
        (Self::Drag, "Drag & resize"),
        (Self::Lists, "Lists"),
        (Self::Scrolling, "Scrolling"),
        (Self::Controls, "Controls"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Drop {
    SpringHome,
    StayPut,
}

struct Row {
    id: u32,
    removing: bool,
}

/// The curve gallery.
struct Gallery {
    /// Whether the dots sit at the end of their tracks.
    at_end: bool,
    autoplay: bool,
}

/// The note on the drag board.
struct Note {
    at: (f32, f32),
    wide: bool,
    lifted: bool,
    auto_resize: bool,
    drop: Drop,
    nudges: u64,
}

/// The settings on the controls page.
struct Settings {
    progress: f32,
    volume: f32,
    wifi: bool,
    sync: bool,
    theme: usize,
    code: String,
    shakes: u64,
}

struct Tour {
    page: Page,
    gallery: Gallery,
    note: Note,
    rows: Vec<Row>,
    next_row: u32,
    seed: u32,
    settings: Settings,
    status: String,
}

impl Default for Tour {
    fn default() -> Self {
        Self {
            page: Page::Curves,
            gallery: Gallery {
                at_end: false,
                autoplay: true,
            },
            note: Note {
                at: (24.0, 24.0),
                wide: false,
                lifted: false,
                auto_resize: true,
                drop: Drop::SpringHome,
                nudges: 0,
            },
            rows: (1..=5)
                .map(|id| Row {
                    id,
                    removing: false,
                })
                .collect(),
            next_row: 6,
            seed: 0x2545_f491,
            settings: Settings {
                progress: 0.35,
                volume: 0.6,
                wifi: true,
                sync: false,
                theme: 0,
                code: String::new(),
                shakes: 0,
            },
            status: String::from("Escape quits"),
        }
    }
}

#[derive(Clone, Debug)]
enum Message {
    Page(Page),
    Tick,
    Play,
    Autoplay(bool),
    Drag(DragUpdate),
    Resize,
    AutoResize(bool),
    Drop(Drop),
    Nudge,
    Shuffle,
    Sort,
    Add,
    Remove(u32),
    Removed(u32),
    ScrollTop,
    ScrollBottom,
    ScrollToCard(u32),
    Progress(f32),
    Volume(f32),
    Wifi(bool),
    Sync(bool),
    Theme(usize),
    Code(String),
    Submit,
    Quit,
}

/// A rounded panel that lifts with a deeper shadow while `lifted`, animating its elevation
/// with [`PaintCx::animate`], as any custom widget can.
struct Card<M> {
    child: [Element<M>; 1],
    fill: Rgba,
    lifted: bool,
}

fn card<M>(child: impl Into<Element<M>>, fill: Rgba, lifted: bool) -> Card<M> {
    Card {
        child: [child.into()],
        fill,
        lifted,
    }
}

const CARD_PADDING: f32 = 16.0;

impl<M: 'static> Widget<M> for Card<M> {
    fn children(&self) -> &[Element<M>] {
        &self.child
    }

    fn children_mut(&mut self) -> &mut [Element<M>] {
        &mut self.child
    }

    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        let inner = Size::new(
            (available.width - 2.0 * CARD_PADDING).max(0.0),
            (available.height - 2.0 * CARD_PADDING).max(0.0),
        );
        let size = self.child[0].measure(cx, inner);
        Size::new(
            size.width + 2.0 * CARD_PADDING,
            size.height + 2.0 * CARD_PADDING,
        )
    }

    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.child[0].arrange(cx, bounds.inset(CARD_PADDING, CARD_PADDING));
    }

    fn paint(&self, cx: &mut PaintCx<'_>) {
        let bounds = cx.bounds();
        let lift = Transition::spring(Spring::SNAPPY);
        let blur = cx.animate("blur", if self.lifted { 28.0_f32 } else { 10.0 }, &lift);
        let drop = cx.animate("drop", if self.lifted { 10.0_f32 } else { 3.0 }, &lift);
        let shade = cx.animate(
            "shade",
            rgba(if self.lifted {
                0x0000_0070
            } else {
                0x0000_0040
            }),
            &Transition::millis(180),
        );
        cx.scene().shadow(Shadow {
            bounds: Bounds::new(bounds.x, bounds.y + drop, bounds.width, bounds.height),
            corner_radius: 15.0,
            blur,
            color: shade,
            hollow: false,
        });
        // A glassy face: lit a little from above, with a hairline edge.
        cx.scene().quad(
            Quad::filled(bounds, self.fill)
                .gradient(darker(self.fill), 90.0)
                .border(1.0, rgba(0xffff_ff14))
                .rounded(15.0),
        );
        self.child[0].paint(cx);
    }
}

impl<M: 'static> From<Card<M>> for Element<M> {
    fn from(card: Card<M>) -> Self {
        Element::new(card)
    }
}

/// `color` a shade darker, for the bottom of a card's gradient.
fn darker(color: Rgba) -> Rgba {
    Rgba {
        red: color.red * 0.88,
        green: color.green * 0.88,
        blue: color.blue * 0.88,
        alpha: color.alpha,
    }
}

/// A row color from its id, so a row keeps its color as it moves.
fn row_color(id: u32) -> Rgba {
    const COLORS: [u32; 6] = [
        0x415a_d9ff,
        0x2f9e_7aff,
        0xc070_2fff,
        0x9b5d_e5ff,
        0xd149_5bff,
        0x2b9f_b8ff,
    ];
    rgba(COLORS[id as usize % COLORS.len()])
}

impl Tour {
    /// A small deterministic shuffle source.
    fn random(&mut self) -> u32 {
        self.seed ^= self.seed << 13;
        self.seed ^= self.seed >> 17;
        self.seed ^= self.seed << 5;
        self.seed
    }

    fn page_bar(&self) -> Element<Message> {
        let tabs = Page::ALL.into_iter().map(|(page, label)| {
            let tab = button(label).on_press(Message::Page(page));
            if page == self.page {
                tab.primary().into()
            } else {
                tab.into()
            }
        });
        thornyui_app::widgets::hstack(tabs).spacing(8.0).into()
    }

    fn curves(&self) -> Element<Message> {
        let timed = |easing: Easing| Transition::timed(Duration::from_millis(1100), easing);
        let curves: Vec<(&str, Transition)> = vec![
            ("linear", timed(Easing::Identity)),
            ("ease", timed(Easing::EASE)),
            ("ease-in-out", timed(Easing::EASE_IN_OUT)),
            ("standard", timed(Easing::STANDARD)),
            (
                "cubic-bezier(.7,-.4,.3,1.4)",
                timed(Easing::cubic_bezier(0.7, -0.4, 0.3, 1.4)),
            ),
            ("in-out sine", timed(Easing::InOut(Curve::Sine))),
            ("out expo", timed(Easing::Out(Curve::Expo))),
            ("out back", timed(Easing::Out(Curve::Back))),
            ("out elastic", timed(Easing::Out(Curve::Elastic))),
            ("out bounce", timed(Easing::Out(Curve::Bounce))),
            ("steps(6)", timed(Easing::steps(6, StepPosition::JumpEnd))),
            (
                "linear() stops",
                timed(Easing::linear([
                    (0.0, 0.0),
                    (0.55, 1.12),
                    (0.8, 0.96),
                    (1.0, 1.0),
                ])),
            ),
            ("spring smooth", Transition::spring(Spring::SMOOTH)),
            ("spring snappy", Transition::spring(Spring::SNAPPY)),
            ("spring bouncy", Transition::spring(Spring::BOUNCY)),
        ];
        let align = if self.gallery.at_end {
            Align::End
        } else {
            Align::Start
        };
        let rows = curves
            .into_iter()
            .enumerate()
            .map(|(index, (name, transition))| {
                let dot = container(text(""))
                    .width(18.0)
                    .height(18.0)
                    .background(row_color(u32::try_from(index).unwrap_or(0)))
                    .radius(9.0);
                // The dot's container aligns it to one end; flipping the alignment is a layout
                // change, and the motion animates it.
                let track = container(motion(dot).layout(transition))
                    .align_x(align)
                    .align_y(Align::Center)
                    .height(22.0)
                    .padding(Insets::symmetric(0.0, 4.0))
                    .background(rgba(0x8080_8018))
                    .radius(11.0)
                    .width(TRACK_WIDTH);
                // Room on the right for the curves that overshoot.
                hstack![container(text(name)).width(210.0), track, spacer()]
                    .spacing(12.0)
                    .align(Align::Center)
                    .into()
            });
        vstack![
            hstack![
                button("Play").primary().on_press(Message::Play),
                switch("Repeat", self.gallery.autoplay).on_toggle(Message::Autoplay),
                spacer(),
                text("Each dot moves when its container flips alignment.").muted(),
            ]
            .spacing(12.0)
            .align(Align::Center),
            scroll_view(thornyui_app::widgets::vstack(rows).spacing(8.0)),
        ]
        .spacing(12.0)
        .into()
    }

    fn drag(&self) -> Element<Message> {
        let width = NOTE_WIDTHS[usize::from(self.note.wide)];
        let note = card(
            container(
                vstack![
                    text("Drag me").size(18.0),
                    multiline_text(
                        "I keep growing and shrinking and floating on my own while you hold me. \
                     Let go with a flick and I keep the speed.",
                    ),
                ]
                .spacing(6.0),
            )
            .width(width - 2.0 * CARD_PADDING),
            rgba(0x3232_36ff),
            self.note.lifted,
        );
        // Floating on its own: an endless bob that adds to whatever else moves the note.
        let bob = Keyframes::new(Duration::from_millis(2600))
            .at(0.0, Pose::offset(0.0, 0.0))
            .at(1.0, Pose::offset(0.0, -8.0))
            .easing(Easing::InOut(Curve::Sine))
            .iterations(Iterations::Infinite)
            .direction(Direction::Alternate);
        let wiggle = Keyframes::new(Duration::from_millis(520))
            .at(0.0, Pose::REST)
            .at(0.15, Pose::offset(-14.0, 0.0))
            .at(0.35, Pose::offset(12.0, 0.0))
            .at(0.55, Pose::offset(-8.0, 0.0))
            .at(0.75, Pose::offset(4.0, 0.0))
            .at(1.0, Pose::REST)
            .easing(Easing::InOut(Curve::Quad));
        let floating = motion(motion(note).play(bob, 0))
            .play(wiggle, self.note.nudges)
            .offset(self.note.at.0, self.note.at.1)
            .layout(Transition::spring(Spring::from_response(0.55, 0.72)))
            .draggable()
            .on_drag(Message::Drag);
        let board = thornyui_app::widgets::zstack([
            container(text("The board. Drop the note anywhere when \"Stay put\" is on.").muted())
                .align_x(Align::Center)
                .align_y(Align::End)
                .padding(12.0)
                .background(rgba(0x8080_8014))
                .radius(16.0)
                .into(),
            container(floating)
                .align_x(Align::Start)
                .align_y(Align::Start)
                .into(),
        ]);
        let drop = [
            (Drop::SpringHome, "Spring home"),
            (Drop::StayPut, "Stay put"),
        ]
        .into_iter()
        .map(|(drop, label)| {
            radio(label, self.note.drop == drop)
                .on_select(Message::Drop(drop))
                .into()
        });
        vstack![
            hstack![
                button("Resize now").on_press(Message::Resize),
                switch("Resize every 1.5 s", self.note.auto_resize).on_toggle(Message::AutoResize),
                button("Nudge").on_press(Message::Nudge),
                spacer(),
                thornyui_app::widgets::hstack(drop).spacing(12.0),
            ]
            .spacing(12.0)
            .align(Align::Center),
            container(board).height(BOARD_HEIGHT).flex(1.0),
        ]
        .spacing(12.0)
        .into()
    }

    fn lists(&self) -> Element<Message> {
        let rows = self.rows.iter().enumerate().map(|(index, row)| {
            let id = row.id;
            let body = container(
                hstack![
                    text(format!("Item {id}")).color(rgba(0xffff_ffff)),
                    spacer(),
                    button("Remove").on_press(Message::Remove(id)),
                ]
                .align(Align::Center),
            )
            .padding(Insets::symmetric(8.0, 14.0))
            .background(row_color(id))
            .radius(10.0);
            // Rows slide in one after another, glide when reordered, and collapse when removed.
            let stagger = Duration::from_millis(40 * u64::try_from(index).unwrap_or(0));
            motion(container(body).padding(Insets {
                bottom: 8.0,
                ..Insets::default()
            }))
            .layout(Transition::spring(Spring::SNAPPY))
            .enter(Enter::new(
                Pose {
                    x: -40.0,
                    y: 0.0,
                    opacity: 0.0,
                },
                Transition::millis(320).delay(stagger),
            ))
            .hidden(row.removing)
            .exit(Pose {
                x: 60.0,
                y: 0.0,
                opacity: 0.0,
            })
            .collapse()
            .on_hidden(move || Message::Removed(id))
            .key(id)
        });
        vstack![
            hstack![
                button("Add").primary().on_press(Message::Add),
                button("Shuffle").on_press(Message::Shuffle),
                button("Sort").on_press(Message::Sort),
                spacer(),
                text("Rows keep their identity by key, so the list animates every change.").muted(),
            ]
            .spacing(12.0)
            .align(Align::Center),
            scroll_view(thornyui_app::widgets::vstack(rows)),
        ]
        .spacing(12.0)
        .into()
    }

    fn scrolling() -> Element<Message> {
        // Cards rise and fade in as they scroll into view and drift away as they leave.
        let reveal = Keyframes::new(Duration::from_secs(1))
            .at_eased(
                0.0,
                Pose {
                    x: 0.0,
                    y: 48.0,
                    opacity: 0.0,
                },
                Easing::Out(Curve::Cubic),
            )
            .at(0.22, Pose::REST)
            .at(0.84, Pose::REST)
            .at(
                1.0,
                Pose {
                    x: 0.0,
                    y: -24.0,
                    opacity: 0.0,
                },
            );
        let cards = (1..=30).map(|id| {
            motion(card(
                vstack![
                    text(format!("Card {id}")).size(18.0),
                    text("Its pose follows its place in the viewport.").color(rgba(0xffff_ffcc)),
                ]
                .spacing(4.0),
                row_color(id),
                false,
            ))
            .scroll_effect(reveal.clone(), Axis::Vertical)
            .name(format!("card-{id}"))
        });
        vstack![
            hstack![
                button("Top").on_press(Message::ScrollTop),
                button("Bottom").on_press(Message::ScrollBottom),
                button("Center card 17")
                    .primary()
                    .on_press(Message::ScrollToCard(17)),
                button("Center card 3").on_press(Message::ScrollToCard(3)),
                spacer(),
                text("Scrolling by hand takes over at any moment.").muted(),
            ]
            .spacing(12.0)
            .align(Align::Center),
            scroll_view(
                thornyui_app::widgets::vstack(cards)
                    .spacing(14.0)
                    .padding(12.0),
            )
            .name("feed"),
        ]
        .spacing(12.0)
        .into()
    }

    fn controls(&self) -> Element<Message> {
        let shake = Keyframes::new(Duration::from_millis(420))
            .at(0.0, Pose::REST)
            .at(0.2, Pose::offset(-10.0, 0.0))
            .at(0.4, Pose::offset(9.0, 0.0))
            .at(0.6, Pose::offset(-6.0, 0.0))
            .at(0.8, Pose::offset(3.0, 0.0))
            .at(1.0, Pose::REST);
        let themes = ["Light", "Dark", "Auto"]
            .into_iter()
            .enumerate()
            .map(|(index, name)| {
                radio(name, self.settings.theme == index)
                    .on_select(Message::Theme(index))
                    .into()
            });
        vstack![
            text("Hover, press and toggle: the built-in controls animate their state.").muted(),
            hstack![
                switch("Wi-Fi", self.settings.wifi).on_toggle(Message::Wifi),
                switch("Sync", self.settings.sync).on_toggle(Message::Sync),
                checkbox("Notifications", self.settings.sync).on_toggle(Message::Sync),
            ]
            .spacing(24.0),
            thornyui_app::widgets::hstack(themes).spacing(24.0),
            hstack![
                text("Progress"),
                progress_bar(Some(self.settings.progress)),
                button("0 %").on_press(Message::Progress(0.0)),
                button("35 %").on_press(Message::Progress(0.35)),
                button("100 %").on_press(Message::Progress(1.0)),
            ]
            .spacing(12.0)
            .align(Align::Center),
            hstack![
                text("Volume"),
                slider(0.0..=1.0, self.settings.volume).on_change(Message::Volume),
                motion(
                    container(text(format!("{:.0} %", self.settings.volume * 100.0))).width(56.0)
                )
                .opacity(0.4 + 0.6 * self.settings.volume),
            ]
            .spacing(12.0)
            .align(Align::Center),
            hstack![
                motion(
                    text_input("Type \"open\" and press Enter", self.settings.code.clone())
                        .on_input(Message::Code)
                        .on_submit(Message::Submit),
                )
                .play(shake, self.settings.shakes),
                button("Submit").primary().on_press(Message::Submit),
            ]
            .spacing(12.0),
        ]
        .spacing(18.0)
        .into()
    }
}

impl App for Tour {
    type Message = Message;

    fn start(&mut self, cx: &mut AppContext<'_, Message>) {
        cx.every(Duration::from_millis(1500), || Message::Tick);
    }

    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
        match message {
            Message::Page(page) => self.page = page,
            Message::Tick => {
                if self.gallery.autoplay && self.page == Page::Curves {
                    self.gallery.at_end = !self.gallery.at_end;
                } else if self.note.auto_resize && self.page == Page::Drag {
                    self.note.wide = !self.note.wide;
                } else {
                    cx.skip_rebuild();
                }
            }
            Message::Play => self.gallery.at_end = !self.gallery.at_end,
            Message::Autoplay(on) => self.gallery.autoplay = on,
            Message::Drag(update) => match update.phase {
                DragPhase::Start => self.note.lifted = true,
                DragPhase::Move => cx.skip_rebuild(),
                DragPhase::End => {
                    self.note.lifted = false;
                    if self.note.drop == Drop::StayPut {
                        self.note.at.0 = (self.note.at.0 + update.offset.0).max(0.0);
                        self.note.at.1 =
                            (self.note.at.1 + update.offset.1).clamp(0.0, BOARD_HEIGHT - 80.0);
                    }
                    let (vx, vy) = update.velocity;
                    self.status = format!("Let go at {:.0} px/s", vx.hypot(vy));
                }
            },
            Message::Resize => self.note.wide = !self.note.wide,
            Message::AutoResize(on) => self.note.auto_resize = on,
            Message::Drop(drop) => {
                self.note.drop = drop;
                if drop == Drop::SpringHome {
                    self.note.at = (24.0, 24.0);
                }
            }
            Message::Nudge => self.note.nudges += 1,
            Message::Shuffle => {
                for index in (1..self.rows.len()).rev() {
                    let other = self.random() as usize % (index + 1);
                    self.rows.swap(index, other);
                }
            }
            Message::Sort => self.rows.sort_by_key(|row| row.id),
            Message::Add => {
                let at = self.random() as usize % (self.rows.len() + 1);
                self.rows.insert(
                    at,
                    Row {
                        id: self.next_row,
                        removing: false,
                    },
                );
                self.next_row += 1;
            }
            Message::Remove(id) => {
                if let Some(row) = self.rows.iter_mut().find(|row| row.id == id) {
                    row.removing = true;
                }
            }
            Message::Removed(id) => self.rows.retain(|row| row.id != id),
            Message::ScrollTop => cx.scroll_to(
                WindowId::MAIN,
                "feed",
                (None, Some(0.0)),
                Transition::spring(Spring::SMOOTH),
            ),
            Message::ScrollBottom => cx.scroll_to(
                WindowId::MAIN,
                "feed",
                (None, Some(f32::MAX)),
                Transition::timed(Duration::from_millis(900), Easing::InOut(Curve::Cubic)),
            ),
            Message::ScrollToCard(id) => cx.scroll_into_view(
                WindowId::MAIN,
                format!("card-{id}"),
                ScrollAlign::Center,
                Transition::spring(Spring::from_response(0.7, 0.8)),
            ),
            Message::Progress(value) => self.settings.progress = value,
            Message::Volume(value) => self.settings.volume = value,
            Message::Wifi(on) => self.settings.wifi = on,
            Message::Sync(on) => self.settings.sync = on,
            Message::Theme(index) => self.settings.theme = index,
            Message::Code(code) => self.settings.code = code,
            Message::Submit => {
                if self.settings.code.trim() == "open" {
                    self.status = String::from("Opened");
                    self.settings.code.clear();
                } else {
                    self.settings.shakes += 1;
                    self.status = String::from("Wrong word, try \"open\"");
                }
            }
            Message::Quit => cx.exit(),
        }
    }

    fn view(&self, _window: WindowId) -> Element<Message> {
        let body = match self.page {
            Page::Curves => self.curves(),
            Page::Drag => self.drag(),
            Page::Lists => self.lists(),
            Page::Scrolling => Self::scrolling(),
            Page::Controls => self.controls(),
        };
        // Each page is a new element, so it plays its entrance when it opens.
        let page = motion(body)
            .enter(Enter::new(
                Pose {
                    x: 0.0,
                    y: 14.0,
                    opacity: 0.0,
                },
                Transition::timed(Duration::from_millis(280), Easing::DECELERATE),
            ))
            .key(self.page);
        vstack![
            hstack![
                heading(2, "Animations"),
                spacer(),
                text(self.status.clone()).muted(),
            ]
            .spacing(12.0)
            .align(Align::Center),
            self.page_bar(),
            page,
        ]
        .padding(20.0)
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
        String::from("Animations")
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    thornyui_app::run(
        Tour::default(),
        ToplevelSettings {
            size: Size::new(920.0, 640.0),
            min_size: Some(Size::new(640.0, 460.0)),
            app_id: Some(String::from("dev.thornyos.Animations")),
            ..ToplevelSettings::default()
        },
    )
}

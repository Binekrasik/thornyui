//! Interactive showcase of text manipulation, multi-line labels, input boxes, physics-based
//! scrolling, overscroll bounce, overlay scrollbars, and surface vs list scrolling defaults.
//!
//! ```sh
//! cargo run --example text_and_scroll
//! ```
use thornyui_app::{
    App, AppContext, AppEvent, Decorations, Element, Key, Overflow, ScrollAxes, ScrollPolicy,
    ScrollbarVisibility, Size, ToplevelSettings, WindowId, WindowState, hstack,
    thornyui::TextAlign,
    vstack,
    widgets::{
        button, carousel, heading, list_view, multiline_text, scroll_view, spacer, text, text_area,
        text_input, title_bar,
    },
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Text,
    Lists,
    Surface,
    ScrollView2D,
}

impl Tab {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Text, "Text & Inputs"),
        (Self::Lists, "Lists & Carousel"),
        (Self::Surface, "Surface Overflow"),
        (Self::ScrollView2D, "2D ScrollView"),
    ];
}

struct Showcase {
    tab: Tab,
    single_line: String,
    multi_line: String,
    align: TextAlign,
    clamp_lines: bool,
    scrollbars: ScrollbarVisibility,
    carousel_snap: bool,
    surface_rows: usize,
    surface_overflow: Overflow,
    grid_policy: ScrollPolicy,
    status: String,
}

impl Default for Showcase {
    fn default() -> Self {
        Self {
            tab: Tab::Text,
            single_line: String::from("Try double-click, Shift+Arrow, Ctrl+C/V, Ctrl+Z/Y"),
            multi_line: String::from(
                "Multi-line TextArea with editing, selection, undo/redo, and internal scrolling.\n\
                 \n\
                 - Press Enter to insert a new line.\n\
                 - Press Ctrl+Enter to submit.\n\
                 - Drag, double-click a word, or triple-click a paragraph to select.\n\
                 - Use mouse wheel, trackpad, or touch to scroll smoothly.\n\
                 - Pull past the top or bottom on a trackpad or touchscreen to bounce.\n\
                 - Drag the overlay scrollbar thumb on the right edge.\n\
                 - Try PageUp, PageDown, Home, End, and ArrowUp/ArrowDown.\n\
                 - Undo with Ctrl+Z and redo with Ctrl+Shift+Z or Ctrl+Y.",
            ),
            align: TextAlign::Start,
            clamp_lines: false,
            scrollbars: ScrollbarVisibility::Auto,
            carousel_snap: true,
            surface_rows: 4,
            surface_overflow: Overflow::Auto,
            grid_policy: ScrollPolicy::OverflowOnly,
            status: String::from("Ready — Escape quits"),
        }
    }
}

#[derive(Clone, Debug)]
enum Message {
    Tab(Tab),
    SingleChanged(String),
    SingleSubmit,
    MultiChanged(String),
    MultiSubmit,
    Align(TextAlign),
    ToggleClampLines,
    Scrollbars(ScrollbarVisibility),
    ToggleCarouselSnap,
    SurfaceRows(usize),
    SurfaceOverflow(Overflow),
    GridPolicy(ScrollPolicy),
    Pressed(String),
    Quit,
}

impl Showcase {
    fn tab_bar(&self) -> Element<Message> {
        let tabs = Tab::ALL.into_iter().map(|(tab, label)| {
            let btn = button(label).on_press(Message::Tab(tab));
            if tab == self.tab {
                btn.primary().into()
            } else {
                btn.into()
            }
        });
        thornyui_app::widgets::hstack(tabs).spacing(8.0).into()
    }

    fn text_tab(&self) -> Element<Message> {
        let align_buttons = [
            (TextAlign::Start, "Start"),
            (TextAlign::Center, "Center"),
            (TextAlign::End, "End"),
        ]
        .into_iter()
        .map(|(align, label)| {
            let btn = button(label).on_press(Message::Align(align));
            if align == self.align {
                btn.primary().into()
            } else {
                btn.into()
            }
        });

        let mut selectable = multiline_text(
            "This multi-line label opts into `.selectable(true)`. Drag across words, \
             double-click a word, triple-click the paragraph, or press Ctrl+A then Ctrl+C \
             to copy via the Wayland clipboard and paste into either input box below.",
        )
        .selectable(true)
        .align(self.align);
        if self.clamp_lines {
            selectable = selectable.max_lines(2);
        }

        let clamp_label = if self.clamp_lines {
            "Max lines: 2"
        } else {
            "Max lines: All"
        };

        vstack![
            heading(3, "Multi-line labels"),
            multiline_text(
                "Selection is OFF by default on labels: dragging or pressing Ctrl+A/C on this \
                 paragraph does nothing unless the app enables `.selectable(true)`.",
            ),
            hstack![
                thornyui_app::widgets::hstack(align_buttons).spacing(6.0),
                button(clamp_label).on_press(Message::ToggleClampLines),
            ]
            .spacing(12.0),
            selectable,
            heading(3, "Single-line input box"),
            text_input("Type or paste text...", self.single_line.clone())
                .on_input(Message::SingleChanged)
                .on_submit(Message::SingleSubmit),
            heading(3, "Multi-line input box (TextArea)"),
            text_area("Write notes here...", self.multi_line.clone())
                .on_input(Message::MultiChanged)
                .on_submit(Message::MultiSubmit)
                .height(148.0)
                .scrollbars(self.scrollbars),
        ]
        .spacing(10.0)
        .into()
    }

    fn lists_tab(&self) -> Element<Message> {
        let bar_buttons = [
            (ScrollbarVisibility::Auto, "Bars: Auto"),
            (ScrollbarVisibility::Always, "Bars: Always"),
            (ScrollbarVisibility::Never, "Bars: Never"),
        ]
        .into_iter()
        .map(|(vis, label)| {
            let btn = button(label).on_press(Message::Scrollbars(vis));
            if vis == self.scrollbars {
                btn.primary().into()
            } else {
                btn.into()
            }
        });

        let snap_label = if self.carousel_snap {
            "Carousel snap: On"
        } else {
            "Carousel snap: Off"
        };

        let mut strip = carousel([])
            .height(60.0)
            .spacing(10.0)
            .padding(8.0)
            .snap(self.carousel_snap)
            .scrollbars(self.scrollbars);
        for index in 1..=12 {
            strip = strip.push(
                button(format!("Card {index}"))
                    .on_press(Message::Pressed(format!("Pressed Card {index}"))),
            );
        }

        let mut tall = list_view([])
            .width(420.0)
            .height(280.0)
            .spacing(6.0)
            .padding(8.0)
            .scrollbars(self.scrollbars);
        for index in 1..=40 {
            tall = tall.push(
                button(format!("List item {index}"))
                    .on_press(Message::Pressed(format!("Pressed List item {index}"))),
            );
        }

        let short = list_view([])
            .width(340.0)
            .height(280.0)
            .spacing(6.0)
            .padding(8.0)
            .scrollbars(self.scrollbars)
            .push(
                button("Short list item 1")
                    .on_press(Message::Pressed(String::from("Pressed Short list item 1"))),
            )
            .push(
                button("Short list item 2")
                    .on_press(Message::Pressed(String::from("Pressed Short list item 2"))),
            );

        vstack![
            hstack![
                thornyui_app::widgets::hstack(bar_buttons).spacing(6.0),
                button(snap_label).on_press(Message::ToggleCarouselSnap),
            ]
            .spacing(12.0),
            text("Carousel (horizontal scrolling ON by default; vertical wheel scrolls sideways)")
                .muted(),
            strip,
            hstack![
                vstack![
                    text("Long ListView (wheel, fling, scrollbar drag, touch)").muted(),
                    tall,
                ]
                .spacing(6.0),
                vstack![
                    text("Short ListView (bounces on trackpad/touch even without overflow)")
                        .muted(),
                    short,
                ]
                .spacing(6.0),
            ]
            .spacing(16.0),
        ]
        .spacing(10.0)
        .into()
    }

    fn surface_tab(&self) -> Element<Message> {
        let overflow_buttons = [
            (Overflow::Auto, "Surface: Auto"),
            (Overflow::Clip, "Surface: Clip"),
        ]
        .into_iter()
        .map(|(mode, label)| {
            let btn = button(label).on_press(Message::SurfaceOverflow(mode));
            if mode == self.surface_overflow {
                btn.primary().into()
            } else {
                btn.into()
            }
        });

        let mut rows = vstack![
            multiline_text(
                "This view uses NO explicit ScrollView. Window surfaces keep scrolling OFF by \
                 default when content fits, and automatically enable scrolling and overscroll \
                 only when content overflows beyond the window bounds.",
            ),
            hstack![
                button("Fit (4 rows)").on_press(Message::SurfaceRows(4)),
                button("Overflow (40 rows)")
                    .primary()
                    .on_press(Message::SurfaceRows(40)),
                button("-5").on_press(Message::SurfaceRows(
                    self.surface_rows.saturating_sub(5).max(1)
                )),
                button("+5").on_press(Message::SurfaceRows(self.surface_rows + 5)),
                spacer(),
                thornyui_app::widgets::hstack(overflow_buttons).spacing(6.0),
            ]
            .spacing(8.0),
            text(format!(
                "Showing {} rows directly on the surface:",
                self.surface_rows
            )),
        ]
        .spacing(8.0);

        for index in 1..=self.surface_rows {
            rows = rows.push(
                button(format!("Surface row {index}"))
                    .on_press(Message::Pressed(format!("Pressed Surface row {index}"))),
            );
        }
        rows.into()
    }

    fn scroll_view_2d_tab(&self) -> Element<Message> {
        let policy_buttons = [
            (ScrollPolicy::OverflowOnly, "Policy: OverflowOnly"),
            (ScrollPolicy::Always, "Policy: Always"),
        ]
        .into_iter()
        .map(|(policy, label)| {
            let btn = button(label).on_press(Message::GridPolicy(policy));
            if policy == self.grid_policy {
                btn.primary().into()
            } else {
                btn.into()
            }
        });

        let mut grid_rows: Vec<Element<Message>> = Vec::with_capacity(14);
        for row in 1..=14 {
            let mut cells: Vec<Element<Message>> = Vec::with_capacity(10);
            for col in 1..=10 {
                let label = format!("Cell {row},{col}");
                cells.push(
                    button(label.clone())
                        .on_press(Message::Pressed(format!("Pressed {label}")))
                        .into(),
                );
            }
            grid_rows.push(thornyui_app::widgets::hstack(cells).spacing(8.0).into());
        }
        let grid = thornyui_app::widgets::vstack(grid_rows)
            .padding(12.0)
            .spacing(8.0);

        vstack![
            hstack![
                text(
                    "2D ScrollView with horizontal + vertical physics and dual overlay scrollbars"
                ),
                spacer(),
                thornyui_app::widgets::hstack(policy_buttons).spacing(6.0),
            ]
            .spacing(12.0),
            scroll_view(grid)
                .axes(ScrollAxes::Both)
                .policy(self.grid_policy)
                .scrollbars(self.scrollbars)
                .height(360.0),
        ]
        .spacing(10.0)
        .into()
    }
}

impl App for Showcase {
    type Message = Message;

    fn update(&mut self, message: Message, cx: &mut AppContext<'_, Message>) {
        match message {
            Message::Tab(tab) => self.tab = tab,
            Message::SingleChanged(value) => self.single_line = value,
            Message::SingleSubmit => {
                self.status = format!("Submitted input: {:?}", self.single_line);
            }
            Message::MultiChanged(value) => self.multi_line = value,
            Message::MultiSubmit => {
                let lines = self.multi_line.lines().count();
                self.status = format!(
                    "Submitted TextArea ({lines} lines, {} bytes)",
                    self.multi_line.len()
                );
            }
            Message::Align(align) => self.align = align,
            Message::ToggleClampLines => self.clamp_lines = !self.clamp_lines,
            Message::Scrollbars(visibility) => self.scrollbars = visibility,
            Message::ToggleCarouselSnap => self.carousel_snap = !self.carousel_snap,
            Message::SurfaceRows(rows) => {
                self.surface_rows = rows;
                self.status = format!("Surface now has {rows} rows");
            }
            Message::SurfaceOverflow(overflow) => self.surface_overflow = overflow,
            Message::GridPolicy(policy) => self.grid_policy = policy,
            Message::Pressed(label) => self.status = label,
            Message::Quit => cx.exit(),
        }
    }

    fn view(&self, _window: WindowId) -> Element<Message> {
        let body = match self.tab {
            Tab::Text => self.text_tab(),
            Tab::Lists => self.lists_tab(),
            Tab::Surface => self.surface_tab(),
            Tab::ScrollView2D => self.scroll_view_2d_tab(),
        };
        vstack![
            hstack![
                heading(2, "Text & Scrolling Showcase"),
                spacer(),
                text(self.status.clone()).muted(),
            ]
            .spacing(12.0)
            .align(thornyui_app::widgets::Align::Center),
            self.tab_bar(),
            body,
        ]
        .padding(20.0)
        .spacing(12.0)
        .into()
    }

    fn event(&self, _window: WindowId, event: &AppEvent) -> Option<Message> {
        match event {
            AppEvent::Key(key) if key.key == Key::Escape => Some(Message::Quit),
            _ => None,
        }
    }

    fn title(&self, _window: WindowId) -> String {
        String::from("Text & Scrolling Showcase")
    }

    fn decorations(&self, _window: WindowId, state: &WindowState) -> Decorations<Message> {
        let overflow = if self.tab == Tab::Surface {
            self.surface_overflow
        } else {
            Overflow::Auto
        };
        Decorations::adaptive(state, title_bar()).overflow(overflow)
    }
}

fn main() -> Result<(), thornyui_app::Error> {
    thornyui_app::run(
        Showcase::default(),
        ToplevelSettings {
            size: Size::new(860.0, 560.0),
            min_size: Some(Size::new(560.0, 380.0)),
            app_id: Some(String::from("dev.thornyos.TextAndScroll")),
            ..ToplevelSettings::default()
        },
    )
}

//! Window decorations without a window: the frame, title bars, window buttons, drag areas and
//! resize borders, driven through a [`Ui`] the way the runtime drives it.
use crate::{
    Decorations, Element, Input, Key, KeyEvent, PointerButton, ResizeEdge, Size, Ui, WidgetExt,
    WindowRequest, WindowState, decorate,
    event::Cursor,
    hstack, vstack,
    widgets::{
        TitleAlign, WindowControl, WindowControls, button, drag_area, spacer, text, text_input,
        title_bar, window_button,
    },
};
use std::time::{Duration, Instant};
use thornyui::{Bounds, Direction, Headless, Scene, TextSystem, Theme, ThemeOptions};

type DecorationsFn<S, M> = fn(&S, &WindowState) -> Decorations<M>;

/// Drives a decorated [`Ui`] like the runtime: input, update, then a fresh view inside fresh
/// decorations. Time only moves when a test says so, so double clicks are deterministic.
struct Decorated<S, M> {
    state: S,
    view: fn(&S) -> Element<M>,
    decorations: DecorationsFn<S, M>,
    update: fn(&mut S, M),
    window: WindowState,
    ui: Ui<M>,
    text: TextSystem,
    now: Instant,
    requests: Vec<WindowRequest>,
}

impl<S, M: 'static> Decorated<S, M> {
    fn new(
        state: S,
        view: fn(&S) -> Element<M>,
        decorations: DecorationsFn<S, M>,
        update: fn(&mut S, M),
    ) -> Self {
        let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
        ui.resize(Size::new(400.0, 300.0), 1.0);
        let mut window = Self {
            state,
            view,
            decorations,
            update,
            window: WindowState {
                title: "Decorated".to_owned(),
                focused: true,
                ..WindowState::default()
            },
            ui,
            text: TextSystem::bundled_only(),
            now: Instant::now(),
            requests: Vec::new(),
        };
        window.rebuild();
        window
    }

    fn rebuild(&mut self) {
        let window = &self.window;
        let decorations = (self.decorations)(&self.state, window);
        self.ui.set_window_state(window.clone());
        self.ui
            .set_root(decorate(decorations, (self.view)(&self.state), window));
        self.ui.layout(&mut self.text);
    }

    fn set_window(&mut self, change: impl FnOnce(&mut WindowState)) {
        change(&mut self.window);
        self.rebuild();
    }

    fn input(&mut self, input: Input) {
        self.ui.input_at(input, self.now, &mut self.text);
        self.requests.extend(self.ui.take_window_requests());
        let messages = self.ui.take_messages();
        if !messages.is_empty() {
            for message in messages {
                (self.update)(&mut self.state, message);
            }
            self.rebuild();
        }
        self.ui.layout(&mut self.text);
    }

    fn wait(&mut self, duration: Duration) {
        self.now += duration;
    }

    fn take_requests(&mut self) -> Vec<WindowRequest> {
        std::mem::take(&mut self.requests)
    }

    fn find(&mut self, name: &str) -> Option<Bounds> {
        self.ui.layout(&mut self.text);
        self.ui.find_named(name).map(|(_, bounds)| bounds)
    }

    fn bounds(&mut self, name: &str) -> Bounds {
        self.find(name)
            .unwrap_or_else(|| panic!("no element named {name}"))
    }

    fn center(&mut self, name: &str) -> (f32, f32) {
        let bounds = self.bounds(name);
        (
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        )
    }

    fn move_to(&mut self, x: f32, y: f32) {
        self.input(Input::PointerMoved { x, y });
    }

    fn button(&mut self, button: PointerButton, pressed: bool) {
        self.input(Input::PointerButton { button, pressed });
    }

    fn click_at(&mut self, x: f32, y: f32) {
        self.move_to(x, y);
        self.button(PointerButton::Left, true);
        self.button(PointerButton::Left, false);
    }

    fn click(&mut self, name: &str) {
        let (x, y) = self.center(name);
        self.click_at(x, y);
    }

    fn type_text(&mut self, typed: &str) {
        for character in typed.chars() {
            let text = character.to_string();
            let mut event = KeyEvent::press(Key::Character(text.clone()), Some(&text));
            self.input(Input::Key(event.clone()));
            event.pressed = false;
            self.input(Input::Key(event));
        }
    }

    fn focused_name(&mut self) -> Option<String> {
        let focus = self.ui.focus()?;
        self.ui
            .named()
            .into_iter()
            .map(|(name, _)| name)
            .find(|name| self.ui.find_named(name).map(|(id, _)| id) == Some(focus))
    }

    fn paint(&mut self) -> Scene {
        let mut scene = Scene::new(1.0);
        self.ui.paint(&mut scene, &mut self.text);
        scene
    }
}

#[derive(Default)]
struct Notes {
    count: i32,
    value: String,
    style: Style,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Style {
    #[default]
    Standard,
    Compositor,
    Frameless,
    Custom,
    Parts,
}

#[derive(Clone, Debug)]
enum Message {
    Increment,
    Edited(String),
    Back,
    Style(Style),
}

fn notes_view(notes: &Notes) -> Element<Message> {
    vstack![
        text(format!("Count: {}", notes.count)).name("count"),
        button("Increment")
            .on_press(Message::Increment)
            .name("increment"),
        text_input("Type here", notes.value.clone())
            .on_input(Message::Edited)
            .name("input"),
    ]
    .padding(10.0)
    .into()
}

fn notes_decorations(notes: &Notes, window: &WindowState) -> Decorations<Message> {
    match notes.style {
        Style::Standard => Decorations::adaptive(window, title_bar()),
        Style::Compositor => Decorations::compositor(),
        Style::Frameless => Decorations::frameless(),
        Style::Custom => Decorations::client(
            title_bar()
                .height(48.0)
                .title("Custom title")
                .leading(button("Back").on_press(Message::Back).name("back"))
                .center(text_input("Search", "").name("search"))
                .trailing(button("+").on_press(Message::Increment).name("add"))
                .controls(WindowControls::CLOSE.at_start()),
        ),
        Style::Parts => Decorations::client(
            hstack![
                window_button(WindowControl::Close).name("x"),
                drag_area(text("Grab here")).name("grab"),
                spacer(),
                button("Back").on_press(Message::Back).name("back"),
            ]
            .name("parts"),
        ),
    }
}

fn notes_update(notes: &mut Notes, message: Message) {
    match message {
        Message::Increment | Message::Back => notes.count += 1,
        Message::Edited(value) => notes.value = value,
        Message::Style(style) => notes.style = style,
    }
}

fn notes() -> Decorated<Notes, Message> {
    Decorated::new(
        Notes::default(),
        notes_view,
        notes_decorations,
        notes_update,
    )
}

fn notes_with(style: Style) -> Decorated<Notes, Message> {
    let mut window = notes();
    window.state.style = style;
    window.rebuild();
    window
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// How far a floating window's title bar and content sit inside its edge, inside the outline.
const EDGE: f32 = 1.0;

#[test]
fn the_default_title_bar_sits_above_the_content() {
    let mut window = notes();
    let bar = window.bounds("title-bar");
    assert_eq!(bar, Bounds::new(EDGE, EDGE, 400.0 - 2.0 * EDGE, 44.0));
    let close_button = window.bounds("title-bar.close");
    let maximize = window.bounds("title-bar.maximize");
    let minimize = window.bounds("title-bar.minimize");
    // The buttons stop above the bar's bottom hairline.
    assert_eq!(close_button, Bounds::new(353.0, EDGE, 46.0, 43.0));
    assert!(close(maximize.right(), close_button.x), "{maximize:?}");
    assert!(close(minimize.right(), maximize.x), "{minimize:?}");
    let title = window.bounds("title-bar.title");
    assert!(
        close(title.x, EDGE + 12.0) && title.width > 20.0,
        "{title:?}"
    );
    assert!(title.y > EDGE && title.bottom() < EDGE + 44.0, "{title:?}");
    let count = window.bounds("count");
    assert!(
        close(count.y, EDGE + 44.0 + 10.0),
        "the content starts below the bar: {count:?}"
    );
}

#[test]
fn window_buttons_send_their_requests() {
    let mut window = notes();
    window.click("title-bar.minimize");
    window.click("title-bar.maximize");
    window.click("title-bar.close");
    assert_eq!(
        window.take_requests(),
        [
            WindowRequest::Minimize,
            WindowRequest::ToggleMaximize,
            WindowRequest::Close
        ]
    );
    let (x, y) = window.center("title-bar.close");
    window.move_to(x, y);
    window.button(PointerButton::Left, true);
    window.move_to(200.0, 200.0);
    window.button(PointerButton::Left, false);
    assert_eq!(
        window.take_requests(),
        [],
        "releasing away from a window button cancels it"
    );
}

#[test]
fn the_title_bar_moves_the_window_only_after_a_drag() {
    let mut window = notes();
    window.click_at(200.0, 16.0);
    assert_eq!(
        window.take_requests(),
        [],
        "a click does not move the window"
    );

    window.wait(Duration::from_secs(1));
    window.move_to(200.0, 16.0);
    window.button(PointerButton::Left, true);
    window.move_to(202.0, 17.0);
    assert_eq!(window.take_requests(), [], "a small wobble stays a click");
    window.move_to(210.0, 18.0);
    window.move_to(260.0, 18.0);
    window.button(PointerButton::Left, false);
    assert_eq!(window.take_requests(), [WindowRequest::Drag]);

    window.wait(Duration::from_secs(1));
    let (x, y) = window.center("title-bar.title");
    window.move_to(x, y);
    window.button(PointerButton::Left, true);
    window.move_to(x + 20.0, y);
    window.input(Input::PointerLeft);
    assert_eq!(
        window.take_requests(),
        [WindowRequest::Drag],
        "the title text moves the window too"
    );
}

#[test]
fn double_clicks_maximize_and_secondary_clicks_open_the_window_menu() {
    let mut window = notes();
    window.click_at(200.0, 16.0);
    window.wait(Duration::from_millis(150));
    window.click_at(201.0, 16.0);
    assert_eq!(window.take_requests(), [WindowRequest::ToggleMaximize]);

    window.wait(Duration::from_secs(2));
    window.click_at(200.0, 16.0);
    window.wait(Duration::from_secs(1));
    window.click_at(200.0, 16.0);
    assert_eq!(
        window.take_requests(),
        [],
        "slow clicks are two single clicks"
    );

    window.wait(Duration::from_secs(1));
    window.click_at(150.0, 16.0);
    window.wait(Duration::from_millis(100));
    window.click_at(250.0, 16.0);
    assert_eq!(
        window.take_requests(),
        [],
        "distant clicks are two single clicks"
    );

    window.move_to(120.0, 10.0);
    window.button(PointerButton::Right, true);
    window.button(PointerButton::Right, false);
    assert_eq!(
        window.take_requests(),
        [WindowRequest::ShowMenu { x: 120.0, y: 10.0 }]
    );

    window.set_window(|state| state.resizable = false);
    window.wait(Duration::from_secs(1));
    window.click_at(200.0, 16.0);
    window.click_at(200.0, 16.0);
    assert_eq!(
        window.take_requests(),
        [],
        "a window that cannot be resized does not maximize"
    );
}

#[test]
fn pressing_the_title_bar_keeps_keyboard_focus() {
    let mut window = notes();
    window.click("input");
    window.type_text("ab");
    window.click_at(200.0, 16.0);
    window.click("title-bar.minimize");
    assert_eq!(window.focused_name().as_deref(), Some("input"));
    window.type_text("c");
    assert_eq!(window.state.value, "abc");
    window.click("count");
    assert_eq!(
        window.focused_name(),
        None,
        "the content still clears focus"
    );
}

#[test]
fn resize_borders_follow_the_window_state() {
    let mut window = notes();
    let cursor_at = |window: &mut Decorated<Notes, Message>, x: f32, y: f32| {
        window.move_to(x, y);
        window.ui.cursor()
    };
    let resize = |edge| Cursor::Resize(edge);
    assert_eq!(cursor_at(&mut window, 1.0, 150.0), resize(ResizeEdge::Left));
    assert_eq!(
        cursor_at(&mut window, 398.0, 150.0),
        resize(ResizeEdge::Right)
    );
    assert_eq!(cursor_at(&mut window, 200.0, 1.0), resize(ResizeEdge::Top));
    assert_eq!(
        cursor_at(&mut window, 200.0, 298.0),
        resize(ResizeEdge::Bottom)
    );
    assert_eq!(
        cursor_at(&mut window, 0.0, 0.0),
        resize(ResizeEdge::TopLeft)
    );
    assert_eq!(
        cursor_at(&mut window, 399.0, 0.0),
        resize(ResizeEdge::TopRight)
    );
    assert_eq!(
        cursor_at(&mut window, 2.0, 298.0),
        resize(ResizeEdge::BottomLeft)
    );
    assert_eq!(
        cursor_at(&mut window, 399.0, 299.0),
        resize(ResizeEdge::BottomRight)
    );
    assert_eq!(cursor_at(&mut window, 200.0, 220.0), Cursor::Default);

    window.click_at(200.0, 1.0);
    window.click_at(399.0, 299.0);
    assert_eq!(
        window.take_requests(),
        [
            WindowRequest::Resize(ResizeEdge::Top),
            WindowRequest::Resize(ResizeEdge::BottomRight)
        ]
    );

    window.set_window(|state| state.maximized = true);
    assert_eq!(cursor_at(&mut window, 1.0, 150.0), Cursor::Default);
    window.click_at(399.0, 1.0);
    assert_eq!(
        window.take_requests(),
        [WindowRequest::Close],
        "a maximized window's corner belongs to the close button"
    );

    window.set_window(|state| {
        state.maximized = false;
        state.resizable = false;
    });
    assert_eq!(cursor_at(&mut window, 1.0, 150.0), Cursor::Default);
    assert!(
        window.bounds("title-bar.maximize").width <= 0.0,
        "the maximize button hides in a window that cannot be resized"
    );
    assert!(close(
        window.bounds("title-bar.minimize").right(),
        window.bounds("title-bar.close").x
    ));
}

#[test]
fn the_content_keeps_its_state_when_the_decorations_change() {
    let mut window = notes();
    window.click("input");
    window.type_text("keep");
    for style in [
        Style::Compositor,
        Style::Frameless,
        Style::Custom,
        Style::Parts,
        Style::Standard,
    ] {
        window.input(Input::Key(KeyEvent::press(Key::End, None)));
        notes_update(&mut window.state, Message::Style(style));
        window.rebuild();
        assert_eq!(
            window.focused_name().as_deref(),
            Some("input"),
            "{style:?} keeps the focus"
        );
        window.type_text("!");
    }
    assert_eq!(window.state.value, "keep!!!!!");
}

#[test]
fn only_floating_client_frames_round_their_corners() {
    let state = WindowState::default();
    let client = Decorations::<()>::client(title_bar());
    assert!(close(client.window_corner_radius(&state), 10.0));
    assert!(close(
        Decorations::<()>::frameless().window_corner_radius(&state),
        10.0
    ));
    assert!(close(
        Decorations::<()>::client(title_bar())
            .corner_radius(0.0)
            .window_corner_radius(&state),
        0.0
    ));
    assert!(close(
        Decorations::<()>::compositor().window_corner_radius(&state),
        0.0
    ));
    for change in [
        |state: &mut WindowState| state.maximized = true,
        |state: &mut WindowState| state.fullscreen = true,
        |state: &mut WindowState| state.tiled = true,
    ] {
        let mut changed = state.clone();
        change(&mut changed);
        assert!(
            close(client.window_corner_radius(&changed), 0.0),
            "{changed:?}"
        );
    }
    let mut window = notes();
    window.set_window(|window| window.maximized = true);
    assert_eq!(
        window.bounds("title-bar"),
        Bounds::new(0.0, 0.0, 400.0, 44.0),
        "a maximized window has no outline to sit inside"
    );
    assert_eq!(
        window.bounds("title-bar.close"),
        Bounds::new(354.0, 0.0, 46.0, 43.0)
    );
}

#[test]
fn compositor_and_frameless_windows_have_no_title_bar() {
    let mut window = notes_with(Style::Compositor);
    assert_eq!(window.find("title-bar"), None);
    assert!(close(window.bounds("count").y, 10.0));
    window.move_to(1.0, 150.0);
    assert_eq!(
        window.ui.cursor(),
        Cursor::Default,
        "the compositor draws the borders"
    );

    let mut window = notes_with(Style::Frameless);
    assert_eq!(window.find("title-bar"), None);
    assert!(close(window.bounds("count").y, EDGE + 10.0));
    window.move_to(1.0, 150.0);
    assert_eq!(window.ui.cursor(), Cursor::Resize(ResizeEdge::Left));
}

#[test]
fn the_adaptive_policy_follows_fullscreen_and_the_compositor() {
    let mut window = notes();
    assert!(window.find("title-bar").is_some());
    window.set_window(|state| state.fullscreen = true);
    assert_eq!(window.find("title-bar"), None, "fullscreen hides the bar");
    window.move_to(1.0, 150.0);
    assert_eq!(window.ui.cursor(), Cursor::Default, "and the borders");
    window.set_window(|state| {
        state.fullscreen = false;
        state.compositor_decorations = true;
    });
    assert_eq!(
        window.find("title-bar"),
        None,
        "a compositor that insists on decorating gets its way"
    );
    window.set_window(|state| state.compositor_decorations = false);
    assert!(window.find("title-bar").is_some());
}

#[test]
fn custom_title_bars_hold_any_widget() {
    let mut window = notes_with(Style::Custom);
    let bar = window.bounds("title-bar");
    assert!(close(bar.height, 48.0), "{bar:?}");
    assert!(close(window.bounds("count").y, EDGE + 48.0 + 10.0));
    assert_eq!(window.find("title-bar.minimize"), None);
    assert_eq!(window.find("title-bar.maximize"), None);
    assert_eq!(
        window.find("title-bar.title"),
        None,
        "the center replaces it"
    );
    let close_button = window.bounds("title-bar.close");
    assert_eq!(close_button, Bounds::new(EDGE, EDGE, 46.0, 47.0));

    let back = window.bounds("back");
    let search = window.bounds("search");
    let add = window.bounds("add");
    assert!(close(back.x, EDGE + 46.0 + 12.0), "{back:?}");
    assert!(
        back.y > EDGE && back.bottom() < EDGE + 48.0,
        "items center: {back:?}"
    );
    assert!(close(add.right(), 400.0 - EDGE - 12.0), "{add:?}");
    assert!(
        close(search.x, back.right() + 8.0) && close(search.right(), add.x - 8.0),
        "a stretching center fills the gap: {search:?}"
    );

    window.click("back");
    window.click("add");
    assert_eq!(window.state.count, 2);
    window.click("search");
    assert_eq!(window.focused_name().as_deref(), Some("search"));
    window.click("title-bar.close");
    assert_eq!(window.take_requests(), [WindowRequest::Close]);
}

#[test]
fn title_bars_can_be_built_from_parts() {
    let mut window = notes_with(Style::Parts);
    let parts = window.bounds("parts");
    assert!(
        close(parts.y, EDGE) && close(parts.width, 400.0 - 2.0 * EDGE),
        "{parts:?}"
    );
    let (x, y) = window.center("grab");
    window.move_to(x, y);
    window.button(PointerButton::Left, true);
    window.move_to(x + 30.0, y);
    window.button(PointerButton::Left, false);
    window.wait(Duration::from_secs(1));
    window.click("x");
    window.click("back");
    assert_eq!(
        window.take_requests(),
        [WindowRequest::Drag, WindowRequest::Close]
    );
    assert_eq!(window.state.count, 1);
}

#[test]
fn centered_titles_stay_clear_of_the_items_around_them() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &u8) -> Element<()> {
        text("content").into()
    }
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "decorations take the state by reference"
    )]
    fn centered(wide: &u8, _: &WindowState) -> Decorations<()> {
        let mut bar = title_bar().align(TitleAlign::Center);
        if *wide > 0 {
            bar = bar.leading(button("A very wide leading button").name("wide"));
        }
        Decorations::client(bar)
    }
    let mut window = Decorated::new(0_u8, view, centered, |_, ()| {});
    let title = window.bounds("title-bar.title");
    assert!(
        close(title.x + title.width / 2.0, 200.0),
        "the title centers on the bar: {title:?}"
    );
    window.state = 1;
    window.rebuild();
    let wide = window.bounds("wide");
    let title = window.bounds("title-bar.title");
    assert!(
        title.x >= wide.right() + 8.0 - 0.01,
        "{title:?} after {wide:?}"
    );
    assert!(title.right() <= window.bounds("title-bar.minimize").x);
}

#[test]
fn the_title_follows_the_window_title() {
    let mut window = notes();
    let short = window.bounds("title-bar.title").width;
    window.set_window(|state| state.title = "A much longer window title".to_owned());
    let long = window.bounds("title-bar.title").width;
    assert!(long > short + 40.0, "{short} then {long}");
}

#[test]
fn right_to_left_languages_mirror_the_title_bar() {
    let mut window = notes();
    window.ui.set_theme(Theme::new(ThemeOptions {
        direction: Direction::RightToLeft,
        ..ThemeOptions::default()
    }));
    window.ui.layout(&mut window.text);
    assert_eq!(
        window.bounds("title-bar.close"),
        Bounds::new(EDGE, EDGE, 46.0, 43.0)
    );
    let title = window.bounds("title-bar.title");
    assert!(close(title.right(), 400.0 - EDGE - 12.0), "{title:?}");
}

#[test]
fn multiple_clicks_count_up_on_one_widget() {
    use crate::{
        event::Event,
        ui::{EventCx, LayoutCx, PaintCx, Status, Widget},
    };
    struct Counter;
    impl Widget<u32> for Counter {
        fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
            available
        }
        fn paint(&self, _: &mut PaintCx<'_>) {}
        fn event(&mut self, cx: &mut EventCx<'_, u32>, event: &Event) -> Status {
            if let Event::PointerPressed { clicks, .. } = event {
                cx.emit(*clicks);
            }
            Status::Handled
        }
        fn interactive(&self) -> bool {
            true
        }
    }
    let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
    let mut text = TextSystem::bundled_only();
    ui.resize(Size::new(100.0, 100.0), 1.0);
    ui.set_root(Element::new(Counter));
    let start = Instant::now();
    let mut press = |at: u64, x: f32, button: PointerButton| {
        let now = start + Duration::from_millis(at);
        ui.input_at(Input::PointerMoved { x, y: 10.0 }, now, &mut text);
        ui.input_at(
            Input::PointerButton {
                button,
                pressed: true,
            },
            now,
            &mut text,
        );
        ui.input_at(
            Input::PointerButton {
                button,
                pressed: false,
            },
            now,
            &mut text,
        );
        ui.take_messages()
    };
    assert_eq!(press(0, 10.0, PointerButton::Left), [1]);
    assert_eq!(press(200, 11.0, PointerButton::Left), [2]);
    assert_eq!(press(400, 11.0, PointerButton::Left), [3]);
    assert_eq!(
        press(450, 11.0, PointerButton::Right),
        [1],
        "another button"
    );
    assert_eq!(press(2000, 11.0, PointerButton::Left), [1], "too late");
    assert_eq!(press(2100, 40.0, PointerButton::Left), [1], "too far");
}

/// Renders the window and reads back pixels. Needs a graphics adapter, like the library's
/// rendering tests.
fn render(window: &mut Decorated<Notes, Message>) -> thornyui::Image {
    let scene = window.paint();
    let background = window.ui.theme().panel_fill;
    Headless::new()
        .expect("a graphics adapter for headless rendering")
        .render(&scene, 400, 300, background)
        .expect("a frame")
}

fn brightness(pixel: [u8; 4]) -> u32 {
    pixel[..3].iter().map(|&channel| u32::from(channel)).sum()
}

/// The brightest pixel in `bounds`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test bounds are small positive whole numbers"
)]
fn brightest(image: &thornyui::Image, bounds: Bounds) -> u32 {
    let mut best = 0;
    for y in bounds.y as u32..bounds.bottom() as u32 {
        for x in bounds.x as u32..bounds.right() as u32 {
            best = best.max(brightness(image.pixel(x, y).expect("inside")));
        }
    }
    best
}

#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test positions are small positive whole numbers"
)]
fn pixel_at(image: &thornyui::Image, x: f32, y: f32) -> [u8; 4] {
    image.pixel(x as u32, y as u32).expect("inside")
}

/// Whether the pixels of `a` and `b` differ anywhere inside `bounds`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "test bounds are small positive whole numbers"
)]
fn differ(a: &thornyui::Image, b: &thornyui::Image, bounds: Bounds) -> bool {
    (bounds.y as u32..bounds.bottom() as u32)
        .any(|y| (bounds.x as u32..bounds.right() as u32).any(|x| a.pixel(x, y) != b.pixel(x, y)))
}

#[test]
fn the_title_bar_draws_its_state() {
    let mut window = notes();
    // Hover fades settle at once, so each frame shows the state it was rendered in.
    window.ui.set_reduce_motion(true);
    let idle = render(&mut window);
    let bar = window.bounds("title-bar");
    let close_button = window.bounds("title-bar.close");
    let maximize = window.bounds("title-bar.maximize");
    let title = window.bounds("title-bar.title");

    let fill = pixel_at(&idle, 150.0, 2.0);
    let content = pixel_at(&idle, 200.0, 290.0);
    assert!(
        brightness(fill) > brightness(content) + 20,
        "the bar is lighter than the window: {fill:?} over {content:?}"
    );
    assert!(
        brightest(&idle, title) > 600,
        "the title is drawn in light text"
    );
    for control in [
        "title-bar.minimize",
        "title-bar.maximize",
        "title-bar.close",
    ] {
        let bounds = window.bounds(control);
        assert!(brightest(&idle, bounds) > 600, "{control} draws its glyph");
    }
    assert!(close(bar.height, 44.0));

    let (x, y) = window.center("title-bar.close");
    window.move_to(x, y);
    let hovered = render(&mut window);
    // The lit square is 32 pixels wide, 4 pixels in from the window's edge.
    let corner = pixel_at(&hovered, close_button.right() - 33.0, y - 13.0);
    assert!(
        corner[0] > 150 && corner[1] < 80 && corner[2] < 60,
        "hovering close warns in red: {corner:?}"
    );
    window.input(Input::PointerLeft);

    window.set_window(|state| state.maximized = true);
    let maximized = render(&mut window);
    assert!(
        differ(&idle, &maximized, maximize),
        "a maximized window shows the restore glyph"
    );

    window.set_window(|state| {
        state.maximized = false;
        state.focused = false;
    });
    window.input(Input::WindowFocused(false));
    let inactive = render(&mut window);
    assert!(
        brightest(&inactive, title) + 100 < brightest(&idle, title),
        "an inactive window dims its title"
    );
    assert!(
        brightest(&inactive, close_button) + 100 < brightest(&idle, close_button),
        "and its buttons"
    );
    let edge = pixel_at(&idle, 200.0, 299.0);
    assert!(
        brightness(edge) > brightness(content),
        "a floating window has an outline: {edge:?} over {content:?}"
    );
}

#[test]
fn a_hidden_maximize_button_draws_nothing() {
    let mut window = notes();
    window.set_window(|state| state.resizable = false);
    let frame = render(&mut window);
    let minimize = window.bounds("title-bar.minimize");
    let close_button = window.bounds("title-bar.close");
    assert!(close(minimize.right(), close_button.x));
    // The minimize and close glyphs sit in the middle of their buttons, well clear of the seam
    // where the hidden maximize button collapsed. The window's outline runs along the top.
    let seam = Bounds::new(
        minimize.right() - 8.0,
        minimize.y + 4.0,
        16.0,
        minimize.height - 8.0,
    );
    let fill = brightness(pixel_at(&frame, minimize.right(), minimize.y + 6.0));
    assert!(
        brightest(&frame, seam) <= fill + 10,
        "no glyph between minimize and close: {} over a fill of {fill}",
        brightest(&frame, seam)
    );
}

#[test]
fn a_click_right_after_a_drag_is_not_a_double_click() {
    let mut window = notes();
    window.move_to(200.0, 16.0);
    window.button(PointerButton::Left, true);
    window.move_to(240.0, 16.0);
    window.button(PointerButton::Left, false);
    window.wait(Duration::from_millis(100));
    window.click_at(200.0, 16.0);
    assert_eq!(
        window.take_requests(),
        [WindowRequest::Drag],
        "the window moved with the pointer, so this is a new click"
    );
}

#[test]
fn tiny_windows_lay_out_every_title_bar_without_panicking() {
    for style in [
        Style::Standard,
        Style::Custom,
        Style::Parts,
        Style::Frameless,
    ] {
        let mut window = notes_with(style);
        for (width, height) in [
            (0.0, 0.0),
            (1.0, 1.0),
            (30.0, 10.0),
            (90.0, 300.0),
            (157.3, 31.9),
        ] {
            window.ui.resize(Size::new(width, height), 1.0);
            window.ui.layout(&mut window.text);
            window.paint();
            window.move_to(width / 2.0, height / 2.0);
            window.click_at(width / 2.0, 2.0);
        }
    }
    let mut window = Decorated::new(
        0_u8,
        |_| text("x").into(),
        |_, _| {
            Decorations::client(
                title_bar()
                    .align(TitleAlign::Center)
                    .leading(button("Leading item").name("lead"))
                    .trailing(button("Trailing item").name("trail")),
            )
        },
        |_, ()| {},
    );
    for width in [0.0, 13.7, 100.1, 233.3, 250.9, 401.7] {
        window.ui.resize(Size::new(width, 300.0), 1.0);
        window.ui.layout(&mut window.text);
        window.paint();
    }
}

#[test]
fn the_adaptive_policy_hides_a_title_bar_built_from_parts() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        text("content").name("content")
    }
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "decorations take the state by reference"
    )]
    fn parts(_: &(), window: &WindowState) -> Decorations<()> {
        Decorations::adaptive(
            window,
            hstack![
                window_button(WindowControl::Close).name("x"),
                drag_area(spacer()),
            ]
            .name("parts"),
        )
    }
    let mut window = Decorated::new((), view, parts, |(), ()| {});
    assert!(window.find("parts").is_some());
    window.set_window(|state| state.fullscreen = true);
    assert_eq!(window.find("parts"), None, "fullscreen hides it");
    assert_eq!(window.find("x"), None);
    assert!(close(window.bounds("content").y, 0.0));
    window.set_window(|state| state.fullscreen = false);
    assert!(
        window.find("parts").is_some(),
        "leaving fullscreen brings it back"
    );
}

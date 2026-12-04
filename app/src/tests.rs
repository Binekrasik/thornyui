//! Behavior of the widget tree without a window: layout, input routing and widget state.
use crate::{
    Element, Input, Key, KeyEvent, Modifiers, PointerButton, Size, Ui, Unhandled, WidgetExt,
    event::Cursor,
    hstack, vstack,
    widgets::{button, spacer, text, text_input},
};
use thornyui::{Bounds, Scene, TextSystem, Theme, ThemeOptions};

/// Drives a [`Ui`] the way the runtime does: input, then update, then a fresh view.
struct Harness<S, M> {
    state: S,
    view: fn(&S) -> Element<M>,
    update: fn(&mut S, M),
    ui: Ui<M>,
    text: TextSystem,
}

impl<S, M> Harness<S, M> {
    fn new(state: S, view: fn(&S) -> Element<M>, update: fn(&mut S, M)) -> Self {
        let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
        ui.resize(Size::new(400.0, 300.0), 1.0);
        ui.set_root(view(&state));
        let mut harness = Self {
            state,
            view,
            update,
            ui,
            text: TextSystem::bundled_only(),
        };
        harness.input(Input::WindowFocused(true));
        harness
    }

    fn input(&mut self, input: Input) -> Option<Unhandled> {
        let unhandled = self.ui.input(input, &mut self.text);
        let messages = self.ui.take_messages();
        if !messages.is_empty() {
            for message in messages {
                (self.update)(&mut self.state, message);
            }
            self.ui.set_root((self.view)(&self.state));
        }
        self.ui.layout(&mut self.text);
        unhandled
    }

    fn bounds(&mut self, name: &str) -> Bounds {
        self.ui.layout(&mut self.text);
        self.ui
            .find_named(name)
            .unwrap_or_else(|| panic!("no element named {name}"))
            .1
    }

    fn move_to(&mut self, x: f32, y: f32) {
        self.input(Input::PointerMoved { x, y });
    }

    fn move_to_named(&mut self, name: &str) {
        let bounds = self.bounds(name);
        self.move_to(
            bounds.x + bounds.width / 2.0,
            bounds.y + bounds.height / 2.0,
        );
    }

    fn button(&mut self, pressed: bool) {
        self.input(Input::PointerButton {
            button: PointerButton::Left,
            pressed,
        });
    }

    fn click(&mut self, name: &str) {
        self.move_to_named(name);
        self.button(true);
        self.button(false);
    }

    fn press(&mut self, key: Key, text: Option<&str>) -> Option<Unhandled> {
        self.press_with(key, text, Modifiers::default())
    }

    fn press_with(
        &mut self,
        key: Key,
        text: Option<&str>,
        modifiers: Modifiers,
    ) -> Option<Unhandled> {
        let mut event = KeyEvent::press(key, text);
        event.modifiers = modifiers;
        let unhandled = self.input(Input::Key(event.clone()));
        event.pressed = false;
        self.input(Input::Key(event));
        unhandled
    }

    fn type_text(&mut self, typed: &str) {
        for character in typed.chars() {
            let text = character.to_string();
            let key = if character == ' ' {
                Key::Space
            } else {
                Key::Character(text.clone())
            };
            self.press(key, Some(&text));
        }
    }

    fn focused_name(&mut self) -> Option<String> {
        let focus = self.ui.focus()?;
        self.ui
            .named()
            .into_iter()
            .find(|(name, _)| self.ui.find_named(name).map(|(id, _)| id) == Some(focus))
            .map(|(name, _)| name)
    }
}

#[derive(Default)]
struct Form {
    count: i32,
    value: String,
    submitted: Vec<String>,
}

#[derive(Clone, Debug)]
enum Message {
    Increment,
    Reset,
    Edited(String),
    Submit,
}

fn form_view(form: &Form) -> Element<Message> {
    vstack![
        text(format!("Count: {}", form.count)).name("count"),
        hstack![
            button("Increment")
                .on_press(Message::Increment)
                .name("increment"),
            button("Disabled").name("disabled"),
            button("Reset").on_press(Message::Reset).name("reset"),
        ],
        text_input("Type here", form.value.clone())
            .on_input(Message::Edited)
            .on_submit(Message::Submit)
            .name("input"),
    ]
    .padding(10.0)
    .into()
}

fn form_update(form: &mut Form, message: Message) {
    match message {
        Message::Increment => form.count += 1,
        Message::Reset => form.count = 0,
        Message::Edited(value) => form.value = value,
        Message::Submit => form.submitted.push(form.value.clone()),
    }
}

fn form() -> Harness<Form, Message> {
    Harness::new(Form::default(), form_view, form_update)
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

#[test]
fn stacks_place_children_in_order_with_padding_and_spacing() {
    let mut harness = form();
    let count = harness.bounds("count");
    let increment = harness.bounds("increment");
    let reset = harness.bounds("reset");
    let input = harness.bounds("input");
    assert!(close(count.x, 10.0) && close(count.y, 10.0), "{count:?}");
    assert!(close(increment.x, 10.0), "{increment:?}");
    assert!(close(increment.y, count.bottom() + 8.0), "{increment:?}");
    assert!(reset.x > increment.right() + 8.0, "{reset:?}");
    assert!(close(input.y, increment.bottom() + 8.0), "{input:?}");
    assert!(
        close(input.x, 10.0) && close(input.width, 380.0),
        "text inputs stretch across a vertical stack: {input:?}"
    );
}

#[test]
fn spacers_and_flexible_widgets_share_leftover_space() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        vstack![
            hstack![
                button("A").on_press(()).name("a"),
                spacer(),
                button("B").on_press(()).name("b"),
            ]
            .name("row"),
            hstack![
                button("C").on_press(()).name("c"),
                text_input("", "").name("field")
            ],
        ]
        .into()
    }
    let mut harness = Harness::new((), view, |(), ()| {});
    let row = harness.bounds("row");
    assert!(close(harness.bounds("a").x, 0.0));
    assert!(close(harness.bounds("b").right(), 400.0));
    assert!(
        row.height < 50.0,
        "a spacer must not make its row grow vertically: {row:?}"
    );
    let c = harness.bounds("c");
    let field = harness.bounds("field");
    assert!(
        close(field.x, c.right() + 8.0) && close(field.right(), 400.0),
        "{field:?}"
    );
}

#[test]
fn a_click_activates_a_button_once() {
    let mut harness = form();
    harness.click("increment");
    assert_eq!(harness.state.count, 1);
    harness.click("increment");
    harness.click("increment");
    assert_eq!(harness.state.count, 3);
    harness.click("reset");
    assert_eq!(harness.state.count, 0);
}

#[test]
fn releasing_outside_the_pressed_button_cancels_the_click() {
    let mut harness = form();
    harness.move_to_named("increment");
    harness.button(true);
    harness.move_to(395.0, 295.0);
    harness.button(false);
    assert_eq!(harness.state.count, 0);

    harness.move_to_named("increment");
    harness.button(true);
    harness.input(Input::PointerLeft);
    harness.move_to_named("increment");
    harness.button(false);
    assert_eq!(
        harness.state.count, 0,
        "leaving the window cancels the press"
    );

    harness.move_to_named("increment");
    harness.button(true);
    harness.input(Input::WindowFocused(false));
    harness.button(false);
    assert_eq!(harness.state.count, 0, "losing focus cancels the press");
}

#[test]
fn a_press_belongs_to_the_widget_it_started_on() {
    let mut harness = form();
    harness.move_to_named("reset");
    harness.button(true);
    harness.move_to_named("increment");
    assert_ne!(
        harness.ui.cursor(),
        Cursor::Text,
        "the held button keeps the pointer"
    );
    harness.button(false);
    assert_eq!(harness.state.count, 0, "neither button activates");
}

#[test]
fn disabled_buttons_ignore_clicks_and_focus() {
    let mut harness = form();
    harness.click("disabled");
    assert_eq!(harness.state.count, 0);
    assert_eq!(harness.ui.focus(), None);
}

#[test]
fn tab_walks_focusable_widgets_in_order_and_wraps() {
    let mut harness = form();
    let mut order = Vec::new();
    for _ in 0..4 {
        assert_eq!(harness.press(Key::Tab, Some("\t")), None);
        order.push(harness.focused_name().unwrap_or_default());
    }
    assert_eq!(order, ["increment", "reset", "input", "increment"]);
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    harness.press_with(Key::Tab, None, shift);
    assert_eq!(harness.focused_name().as_deref(), Some("input"));
}

#[test]
fn enter_and_space_activate_the_focused_button() {
    let mut harness = form();
    harness.press(Key::Tab, None);
    harness.press(Key::Enter, Some("\r"));
    harness.press(Key::Space, Some(" "));
    assert_eq!(harness.state.count, 2);
    assert_eq!(harness.state.value, "", "a button does not type its space");
}

#[test]
fn keys_nobody_handles_reach_the_application() {
    let mut harness = form();
    assert_eq!(
        harness.press(Key::Escape, None),
        Some(Unhandled::Key(KeyEvent::press(Key::Escape, None)))
    );
    harness.press(Key::Tab, None);
    assert!(matches!(
        harness.press(Key::Character("q".into()), Some("q")),
        Some(Unhandled::Key(_))
    ));
    assert_eq!(
        harness.input(Input::Commit("日本".into())),
        Some(Unhandled::Text("日本".into()))
    );
}

#[test]
fn typing_edits_the_focused_field() {
    let mut harness = form();
    harness.click("input");
    assert_eq!(harness.focused_name().as_deref(), Some("input"));
    harness.type_text("Hello Wayland");
    assert_eq!(harness.state.value, "Hello Wayland");
    for _ in 0.."Wayland".len() {
        harness.press(Key::Backspace, None);
    }
    harness.type_text("cage");
    assert_eq!(harness.state.value, "Hello cage");
    harness.press(Key::Home, None);
    harness.type_text(">");
    harness.press(Key::End, None);
    for _ in 0..4 {
        harness.press(Key::ArrowLeft, None);
    }
    harness.press(Key::Delete, None);
    assert_eq!(harness.state.value, ">Hello age");
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    harness.press_with(Key::Backspace, None, control);
    assert_eq!(
        harness.state.value, "age",
        "Control+Backspace erases a word"
    );
    harness.input(Input::Commit("ñ".into()));
    assert_eq!(
        harness.state.value, "ñage",
        "input method commits insert at the caret"
    );
    harness.press(Key::Enter, Some("\r"));
    assert_eq!(harness.state.submitted, ["ñage"]);
}

#[test]
fn shortcuts_do_not_type() {
    let mut harness = form();
    harness.click("input");
    let control = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let unhandled = harness.press_with(Key::Character("a".into()), Some("a"), control);
    assert_eq!(harness.state.value, "");
    assert!(matches!(unhandled, Some(Unhandled::Key(_))));
}

#[test]
fn clicking_places_the_caret_and_state_survives_rebuilds() {
    let mut harness = form();
    harness.click("input");
    harness.type_text("abcdef");
    let input = harness.bounds("input");
    harness.move_to(input.x + 12.5, input.y + input.height / 2.0);
    harness.button(true);
    harness.button(false);
    harness.type_text("X");
    assert_eq!(harness.state.value, "Xabcdef");
    harness.click("increment");
    harness.click("input");
    harness.press(Key::End, None);
    harness.type_text("!");
    assert_eq!(harness.state.value, "Xabcdef!");
}

#[test]
fn hover_and_cursor_follow_the_pointer() {
    let mut harness = form();
    harness.move_to_named("input");
    assert_eq!(harness.ui.cursor(), Cursor::Text);
    harness.move_to_named("increment");
    assert_eq!(harness.ui.cursor(), Cursor::Default);
    assert!(harness.ui.hover().is_some());
    harness.input(Input::PointerLeft);
    assert_eq!(harness.ui.hover(), None);
}

#[test]
fn the_input_method_follows_text_focus() {
    let mut harness = form();
    assert_eq!(harness.ui.ime_area(), None);
    harness.click("input");
    assert_eq!(harness.ui.ime_area(), Some(harness.bounds("input")));
    harness.click("increment");
    assert_eq!(harness.ui.ime_area(), None);
}

#[test]
fn focus_rings_appear_only_after_keyboard_navigation() {
    let mut harness = form();
    let ring = |harness: &mut Harness<Form, Message>| {
        let mut scene = Scene::new(1.0);
        harness.ui.paint(&mut scene, &mut harness.text);
        scene.len()
    };
    harness.click("increment");
    let clicked = ring(&mut harness);
    harness.press(Key::Tab, None);
    harness.press_with(
        Key::Tab,
        None,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    );
    let tabbed = ring(&mut harness);
    assert_eq!(
        tabbed,
        clicked + 1,
        "keyboard focus adds exactly the focus ring"
    );
}

#[test]
fn removed_elements_lose_focus_and_state() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(show: &bool) -> Element<bool> {
        if *show {
            vstack![
                text_input("", "abc").on_input(|_| true).name("field"),
                button("Hide").on_press(false).name("hide"),
            ]
            .into()
        } else {
            vstack![button("Show").on_press(true).name("show")].into()
        }
    }
    let mut harness = Harness::new(true, view, |show, value| *show = value);
    harness.click("field");
    assert!(harness.ui.focus().is_some());
    harness.press(Key::Tab, None);
    harness.press(Key::Space, Some(" "));
    assert!(!harness.state);
    assert_eq!(
        harness.ui.focus(),
        None,
        "focus does not stick to a vanished widget"
    );
    harness.click("show");
    assert!(harness.state);
}

#[test]
fn layout_follows_the_window_size() {
    let mut harness = form();
    harness.ui.resize(Size::new(200.0, 100.0), 2.0);
    let input = harness.bounds("input");
    assert!(close(input.width, 180.0), "{input:?}");
    assert!(close(harness.ui.scale(), 2.0));
}

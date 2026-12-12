//! Behavior of the widget tree without a window: layout, input routing and widget state.
use crate::{
    ClipboardRequest, CursorBlink, Decorations, Element, Input, Key, KeyEvent, Modifiers, Overflow,
    PointerButton, ScrollAxes, ScrollSource, ScrollUnit, ScrollbarVisibility, Size, Stylus,
    StylusTool, Ui, Unhandled, WidgetExt, WindowState, decorate,
    event::Cursor,
    hstack,
    scroll::ScrollState,
    vstack,
    widgets::{
        button, carousel, list_view, multiline_text, scroll_view, spacer, text, text_area,
        text_input,
    },
};
use std::time::{Duration, Instant};
use thornyui::{Bounds, Scene, TextSystem, Theme, ThemeOptions};

/// Drives a [`Ui`] the way the runtime does: input, then update, then a fresh view.
struct Harness<S, M> {
    state: S,
    view: fn(&S) -> Element<M>,
    update: fn(&mut S, M),
    ui: Ui<M>,
    text: TextSystem,
}

impl<S, M: 'static> Harness<S, M> {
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

    /// Presses `key`, repeats it `repeats` times as if held, then releases it. Returns what each
    /// press and repeat left unhandled.
    fn hold_with(
        &mut self,
        key: Key,
        text: Option<&str>,
        modifiers: Modifiers,
        repeats: usize,
    ) -> Vec<Option<Unhandled>> {
        let mut event = KeyEvent::press(key, text);
        event.modifiers = modifiers;
        let mut unhandled = vec![self.input(Input::Key(event.clone()))];
        event.repeat = true;
        for _ in 0..repeats {
            unhandled.push(self.input(Input::Key(event.clone())));
        }
        event.pressed = false;
        event.repeat = false;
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
    let unhandled = harness.press_with(Key::Character("k".into()), Some("k"), control);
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
fn focus_highlights_appear_only_after_keyboard_navigation() {
    let mut harness = form();
    harness.ui.set_reduce_motion(true);
    let ring = |harness: &mut Harness<Form, Message>| {
        let mut scene = Scene::new(1.0);
        harness.ui.paint(&mut scene, &mut harness.text);
        scene.len()
    };
    harness.click("increment");
    harness.input(Input::PointerLeft);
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
        "keyboard focus adds exactly the hover highlight"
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

#[test]
fn text_selection_is_off_by_default_and_enabled_when_specified() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        vstack![
            text("Plain label").name("plain"),
            multiline_text("Plain line 1\nPlain line 2").name("plain-multi"),
            text("Copyable label").selectable(true).name("selectable"),
            multiline_text("First line\nSecond line")
                .selectable(true)
                .name("selectable-multi"),
            button("Btn").on_press(()).name("btn"),
        ]
        .padding(10.0)
        .into()
    }
    let mut harness = Harness::new((), view, |(), ()| {});

    // Non-selectable labels have default cursor, cannot be focused, and do not copy.
    harness.move_to_named("plain");
    assert_eq!(harness.ui.cursor(), Cursor::Default);
    harness.click("plain");
    assert_eq!(harness.ui.focus(), None);
    harness.click("plain-multi");
    assert_eq!(harness.ui.focus(), None);

    // Multi-line label is taller than a single-line label.
    assert!(
        harness.bounds("plain-multi").height > harness.bounds("plain").height * 1.5,
        "multiline text should span two lines"
    );

    // Selectable labels have I-beam cursor, take focus on click, and copy on Ctrl+A / Ctrl+C,
    // without becoming Tab stops.
    harness.move_to_named("selectable");
    assert_eq!(harness.ui.cursor(), Cursor::Text);
    harness.click("selectable");
    assert_eq!(harness.focused_name().as_deref(), Some("selectable"));

    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    harness.press_with(Key::Character("a".into()), Some("a"), ctrl);
    harness.press_with(Key::Character("c".into()), Some("c"), ctrl);
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("Copyable label".to_owned())]
    );

    // Tab skips selectable labels and only visits the button.
    harness.press(Key::Tab, Some("\t"));
    assert_eq!(harness.focused_name().as_deref(), Some("btn"));
    harness.press(Key::Tab, Some("\t"));
    assert_eq!(harness.focused_name().as_deref(), Some("btn"));

    // Selectable multi-line label supports Ctrl+A / Ctrl+C preserving newlines.
    harness.click("selectable-multi");
    harness.press_with(Key::Character("a".into()), Some("a"), ctrl);
    harness.press_with(Key::Character("c".into()), Some("c"), ctrl);
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("First line\nSecond line".to_owned())]
    );
}

#[test]
fn text_input_selection_clipboard_and_undo_redo() {
    let mut harness = form();
    harness.click("input");
    harness.type_text("hello world");
    assert_eq!(harness.state.value, "hello world");

    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };

    // Select last 5 characters ("world") with Shift+Left and copy.
    for _ in 0..5 {
        harness.press_with(Key::ArrowLeft, None, shift);
    }
    harness.press_with(Key::Character("c".into()), Some("c"), ctrl);
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("world".to_owned())]
    );

    // Typing replaces the selection.
    harness.type_text("rust");
    assert_eq!(harness.state.value, "hello rust");

    // Ctrl+X cuts selection after Ctrl+A.
    harness.press_with(Key::Character("a".into()), Some("a"), ctrl);
    harness.press_with(Key::Character("x".into()), Some("x"), ctrl);
    assert_eq!(harness.state.value, "");
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("hello rust".to_owned())]
    );

    // Ctrl+V requests paste; feeding Input::Paste inserts it.
    harness.press_with(Key::Character("v".into()), Some("v"), ctrl);
    let reqs = harness.ui.take_clipboard_requests();
    assert!(matches!(reqs.as_slice(), [ClipboardRequest::Paste(_)]));
    let ClipboardRequest::Paste(target) = reqs[0] else {
        panic!("expected paste request");
    };
    harness.input(Input::Paste {
        target: Some(target),
        text: "pasted\ntext".to_owned(),
    });
    assert_eq!(harness.state.value, "pasted text");

    // Undo and redo.
    harness.press_with(Key::Character("z".into()), Some("z"), ctrl);
    assert_eq!(harness.state.value, "");
    harness.press_with(Key::Character("y".into()), Some("y"), ctrl);
    assert_eq!(harness.state.value, "pasted text");
}

#[test]
fn held_keys_repeat_editing_but_not_one_shot_commands() {
    let mut harness = form();
    harness.click("input");
    let none = Modifiers::default();
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };

    harness.hold_with(Key::Character("x".into()), Some("x"), none, 2);
    assert_eq!(harness.state.value, "xxx");
    harness.hold_with(Key::Backspace, None, none, 1);
    assert_eq!(harness.state.value, "x");

    // Three undo groups, split by caret moves; a held Ctrl+Z undoes all of them.
    harness.press(Key::ArrowLeft, None);
    harness.press(Key::ArrowRight, None);
    harness.type_text("y");
    harness.press(Key::ArrowLeft, None);
    harness.press(Key::ArrowRight, None);
    harness.type_text("z");
    assert_eq!(harness.state.value, "xyz");
    harness.hold_with(Key::Character("z".into()), Some("z"), ctrl, 2);
    assert_eq!(harness.state.value, "xxx");
    harness.hold_with(Key::Character("y".into()), Some("y"), ctrl, 1);
    assert_eq!(harness.state.value, "xy");

    // A held Ctrl+V asks for the clipboard on every repeat.
    harness.hold_with(Key::Character("v".into()), Some("v"), ctrl, 2);
    assert_eq!(harness.ui.take_clipboard_requests().len(), 3);

    // Select all, copy, cut and submit run once per press, and their repeats stay handled.
    harness.press_with(Key::Character("a".into()), Some("a"), ctrl);
    let unhandled = harness.hold_with(Key::Character("c".into()), Some("c"), ctrl, 2);
    assert!(unhandled.iter().all(Option::is_none), "{unhandled:?}");
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("xy".to_owned())]
    );
    let unhandled = harness.hold_with(Key::Enter, Some("\r"), none, 2);
    assert!(unhandled.iter().all(Option::is_none), "{unhandled:?}");
    assert_eq!(harness.state.submitted, ["xy"]);
    harness.hold_with(Key::Character("x".into()), Some("x"), ctrl, 2);
    assert_eq!(harness.state.value, "");
    assert_eq!(
        harness.ui.take_clipboard_requests(),
        [ClipboardRequest::Copy("xy".to_owned())]
    );
}

#[test]
fn text_area_edits_multiline_navigates_and_scrolls() {
    #[derive(Default)]
    struct Doc {
        text: String,
        submitted: u32,
    }
    #[derive(Clone)]
    enum Msg {
        Changed(String),
        Submit,
    }
    fn view(doc: &Doc) -> Element<Msg> {
        vstack![
            text_area("Write notes...", doc.text.clone())
                .lines(3)
                .scrollbars(ScrollbarVisibility::Always)
                .on_input(Msg::Changed)
                .on_submit(Msg::Submit)
                .name("notes"),
        ]
        .padding(10.0)
        .into()
    }
    fn update(doc: &mut Doc, msg: Msg) {
        match msg {
            Msg::Changed(value) => doc.text = value,
            Msg::Submit => doc.submitted += 1,
        }
    }

    let mut harness = Harness::new(Doc::default(), view, update);
    harness.click("notes");
    assert!(harness.ui.ime_multiline());
    assert!(harness.ui.ime_area().is_some());

    harness.type_text("alpha");
    harness.press(Key::Enter, Some("\r"));
    harness.type_text("beta");
    harness.press(Key::Enter, Some("\r"));
    harness.type_text("gamma");
    assert_eq!(harness.state.text, "alpha\nbeta\ngamma");

    // ArrowUp moves to line 2 ("beta") and typing inserts there.
    harness.press(Key::ArrowUp, None);
    harness.type_text("!");
    assert_eq!(harness.state.text, "alpha\nbeta!\ngamma");

    // Ctrl+Enter submits.
    let ctrl = Modifiers {
        control: true,
        ..Modifiers::default()
    };
    harness.press_with(Key::Enter, None, ctrl);
    assert_eq!(harness.state.submitted, 1);

    // Paint succeeds cleanly even with many overflowing lines.
    for i in 0..15 {
        harness.press(Key::Enter, Some("\r"));
        harness.type_text(&format!("line {i}"));
    }
    let mut scene = Scene::new(1.0);
    harness.ui.paint(&mut scene, &mut harness.text);
    assert!(!scene.is_empty());
}

#[test]
fn surface_scrolling_is_opt_in_and_activates_only_on_overflow() {
    fn short_view() -> Element<()> {
        vstack![text("Short content").name("item")]
            .padding(10.0)
            .into()
    }
    fn tall_view() -> Element<()> {
        let mut stack = vstack![].padding(10.0).spacing(8.0);
        for i in 0..30 {
            stack = stack.push(
                button(format!("Row {i}"))
                    .on_press(())
                    .name(format!("row-{i}")),
            );
        }
        stack.into()
    }

    let mut text_sys = TextSystem::bundled_only();
    let window = WindowState {
        focused: true,
        ..WindowState::default()
    };

    let auto = |view| {
        decorate(
            Decorations::frameless().overflow(Overflow::Auto),
            view,
            &window,
        )
    };
    // Short surface: scrolling stays off (even trackpad finger pull does NOT move or bounce).
    let mut short_ui = Ui::new(Theme::new(ThemeOptions::default()));
    short_ui.resize(Size::new(300.0, 200.0), 1.0);
    short_ui.set_root(auto(short_view()));
    short_ui.layout(&mut text_sys);
    let before = short_ui.find_named("item").expect("item").1;
    let t0 = Instant::now();
    short_ui.input_at(
        Input::PointerMoved { x: 100.0, y: 100.0 },
        t0,
        &mut text_sys,
    );
    short_ui.input_at(
        Input::Scroll {
            delta_x: 0.0,
            delta_y: -40.0,
            unit: ScrollUnit::Pixels,
            source: ScrollSource::Finger,
            stop_x: false,
            stop_y: false,
            time_ms: 10,
        },
        t0,
        &mut text_sys,
    );
    short_ui.layout(&mut text_sys);
    let after = short_ui.find_named("item").expect("item").1;
    assert!(
        close(before.y, after.y),
        "short surface must not scroll: {before:?} -> {after:?}"
    );
    assert!(!short_ui.is_animating());

    // Tall surface: overflows viewport -> wheel & trackpad scrolling activate automatically!
    let mut tall_ui = Ui::new(Theme::new(ThemeOptions::default()));
    tall_ui.resize(Size::new(300.0, 200.0), 1.0);
    tall_ui.set_root(auto(tall_view()));
    tall_ui.layout(&mut text_sys);
    let row0_start = tall_ui.find_named("row-0").expect("row-0").1;
    tall_ui.input_at(
        Input::PointerMoved { x: 100.0, y: 100.0 },
        t0,
        &mut text_sys,
    );
    tall_ui.input_at(
        Input::Scroll {
            delta_x: 0.0,
            delta_y: 2.0,
            unit: ScrollUnit::Lines,
            source: ScrollSource::Wheel,
            stop_x: false,
            stop_y: false,
            time_ms: 10,
        },
        t0,
        &mut text_sys,
    );
    assert!(tall_ui.is_animating(), "wheel scroll animates smoothly");
    let mut t = t0;
    for _ in 0..40 {
        t += Duration::from_millis(16);
        tall_ui.animate_at(t, &mut text_sys);
    }
    let row0_scrolled = tall_ui.find_named("row-0").expect("row-0").1;
    assert!(
        row0_scrolled.y < row0_start.y - 50.0,
        "overflowing surface scrolled up: {} -> {}",
        row0_start.y,
        row0_scrolled.y
    );
}

#[test]
fn growing_the_window_pulls_a_scrolled_view_back_inside_its_content() {
    let mut text_sys = TextSystem::bundled_only();
    let window = WindowState {
        focused: true,
        ..WindowState::default()
    };
    let mut stack = vstack![].padding(10.0).spacing(8.0);
    for i in 0..30 {
        stack = stack.push(button(format!("Row {i}")).name(format!("row-{i}")));
    }
    let root: Element<()> = stack.into();
    let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
    ui.resize(Size::new(300.0, 200.0), 1.0);
    ui.set_root(decorate(
        Decorations::frameless().overflow(Overflow::Auto),
        root,
        &window,
    ));
    ui.layout(&mut text_sys);
    let t0 = Instant::now();
    ui.input_at(
        Input::PointerMoved { x: 100.0, y: 100.0 },
        t0,
        &mut text_sys,
    );
    ui.input_at(
        Input::Scroll {
            delta_x: 0.0,
            delta_y: 1000.0,
            unit: ScrollUnit::Lines,
            source: ScrollSource::Wheel,
            stop_x: false,
            stop_y: false,
            time_ms: 10,
        },
        t0,
        &mut text_sys,
    );
    let mut t = t0;
    for _ in 0..40 {
        t += Duration::from_millis(16);
        ui.animate_at(t, &mut text_sys);
    }
    let bottom = |ui: &Ui<()>| {
        let row = ui.find_named("row-29").expect("row-29").1;
        row.y + row.height
    };
    let gap = 200.0 - bottom(&ui);
    assert!(gap > 0.0 && gap < 20.0, "scrolled to the end: {gap}");

    // Growing the window shrinks the scroll range; the next layout must use the new end
    // without waiting for another scroll event.
    ui.resize(Size::new(300.0, 600.0), 1.0);
    ui.layout(&mut text_sys);
    assert!(
        close(bottom(&ui), 600.0 - gap),
        "the last row sits at the new bottom edge, not past it: {}",
        bottom(&ui)
    );
}

#[test]
fn surfaces_fill_the_window_without_scrolling_by_default() {
    let mut text_sys = TextSystem::bundled_only();
    let window = WindowState {
        focused: true,
        ..WindowState::default()
    };
    let mut stack = vstack![].padding(10.0).spacing(8.0);
    for i in 0..30 {
        stack = stack.push(
            button(format!("Row {i}"))
                .on_press(())
                .name(format!("row-{i}")),
        );
    }
    let t0 = Instant::now();
    let mut clipped = Ui::new(Theme::new(ThemeOptions::default()));
    clipped.resize(Size::new(300.0, 200.0), 1.0);
    clipped.set_root(decorate(Decorations::frameless(), stack.into(), &window));
    clipped.layout(&mut text_sys);
    let start = clipped.find_named("row-0").expect("row-0").1;
    clipped.input_at(
        Input::Scroll {
            delta_x: 0.0,
            delta_y: 2.0,
            unit: ScrollUnit::Lines,
            source: ScrollSource::Wheel,
            stop_x: false,
            stop_y: false,
            time_ms: 10,
        },
        t0,
        &mut text_sys,
    );
    assert!(!clipped.is_animating(), "a clipped surface does not scroll");
    clipped.layout(&mut text_sys);
    assert!(close(
        start.y,
        clipped.find_named("row-0").expect("row-0").1.y
    ));
}

#[test]
fn list_view_and_carousel_scroll_and_bounce_by_default() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &u32) -> Element<u32> {
        let short_list = list_view([])
            .height(120.0)
            .padding(8.0)
            .push(button("Only item").on_press(1).name("only"));
        let mut strip = carousel([])
            .height(60.0)
            .snap(true)
            .spacing(8.0)
            .padding(8.0);
        for i in 0..8 {
            strip = strip.push(
                button(format!("Card {i}"))
                    .on_press(10 + i)
                    .name(format!("card-{i}")),
            );
        }
        vstack![short_list.name("list"), strip.name("carousel")]
            .padding(8.0)
            .into()
    }

    let mut harness = Harness::new(0_u32, view, |count, msg| *count += msg);
    let t0 = Instant::now();

    // Even a short ListView bounces on trackpad pull past top edge and springs back.
    let list = harness.bounds("list");
    let only_before = harness.bounds("only");
    let mv = |x, y| Input::PointerMoved { x, y };
    let scroll = |dy, unit, source, stop_y, time_ms| Input::Scroll {
        delta_x: 0.0,
        delta_y: dy,
        unit,
        source,
        stop_x: false,
        stop_y,
        time_ms,
    };
    harness
        .ui
        .input_at(mv(list.x + 20.0, list.y + 20.0), t0, &mut harness.text);
    harness.ui.input_at(
        scroll(-60.0, ScrollUnit::Pixels, ScrollSource::Finger, false, 10),
        t0,
        &mut harness.text,
    );
    let only_pulled = harness.bounds("only");
    assert!(only_pulled.y > only_before.y + 10.0);
    let mut t = t0 + Duration::from_millis(10);
    harness.ui.input_at(
        scroll(0.0, ScrollUnit::Pixels, ScrollSource::Finger, true, 20),
        t,
        &mut harness.text,
    );
    for _ in 0..80 {
        t += Duration::from_millis(16);
        harness.ui.animate_at(t, &mut harness.text);
    }
    assert!((harness.bounds("only").y - only_before.y).abs() < 1.0);

    // Carousel maps vertical wheel ticks to horizontal scroll and snaps cleanly.
    let car = harness.bounds("carousel");
    let card0_before = harness.bounds("card-0");
    harness
        .ui
        .input_at(mv(car.x + 30.0, car.y + 30.0), t, &mut harness.text);
    harness.ui.input_at(
        scroll(1.0, ScrollUnit::Lines, ScrollSource::Wheel, false, 100),
        t,
        &mut harness.text,
    );
    for _ in 0..60 {
        t += Duration::from_millis(16);
        harness.ui.animate_at(t, &mut harness.text);
    }
    assert!(harness.bounds("card-0").x < card0_before.x - 20.0);
}

#[test]
fn touch_drag_scrolls_cancels_child_press_and_tap_activates() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &u32) -> Element<u32> {
        let mut lv = list_view([]).height(180.0).spacing(8.0).padding(8.0);
        for i in 0..20 {
            lv = lv.push(
                button(format!("Item {i}"))
                    .on_press(1)
                    .name(format!("item-{i}")),
            );
        }
        lv.name("lv")
    }

    let mut harness = Harness::new(0_u32, view, |count, delta| *count += delta);
    let item0 = harness.bounds("item-0");
    let cx = item0.x + item0.width * 0.5;
    let cy = item0.y + item0.height * 0.5;
    let t0 = Instant::now();

    // Short tap activates the button.
    harness.ui.input_at(
        Input::TouchDown {
            id: 0,
            x: cx,
            y: cy,
            time_ms: 1,
        },
        t0,
        &mut harness.text,
    );
    harness.ui.input_at(
        Input::TouchUp { id: 0, time_ms: 20 },
        t0 + Duration::from_millis(19),
        &mut harness.text,
    );
    for m in harness.ui.take_messages() {
        harness.state += m;
    }
    assert_eq!(harness.state, 1, "touch tap activates button");

    // Touch drag past slop cancels button press, scrolls the list, and flings!
    let t1 = t0 + Duration::from_millis(600);
    harness.ui.input_at(
        Input::TouchDown {
            id: 1,
            x: cx,
            y: cy + 80.0,
            time_ms: 600,
        },
        t1,
        &mut harness.text,
    );
    for step in 1_u16..=6 {
        harness.ui.input_at(
            Input::TouchMotion {
                id: 1,
                x: cx,
                y: cy + 80.0 - f32::from(step) * 14.0,
                time_ms: 600 + u32::from(step) * 10,
            },
            t1 + Duration::from_millis(u64::from(step) * 10),
            &mut harness.text,
        );
    }
    harness.ui.input_at(
        Input::TouchUp {
            id: 1,
            time_ms: 665,
        },
        t1 + Duration::from_millis(65),
        &mut harness.text,
    );
    assert!(
        harness.ui.take_messages().is_empty(),
        "touch scroll drag must not activate child button"
    );
    let after_drag = harness.bounds("item-0").y;
    assert!(
        after_drag < item0.y - 50.0,
        "list moved during touch drag: {} -> {}",
        item0.y,
        after_drag
    );
    // Kinetic coasting continues moving further!
    let mut t = t1 + Duration::from_millis(65);
    for _ in 0..20 {
        t += Duration::from_millis(16);
        harness.ui.animate_at(t, &mut harness.text);
    }
    let after_coast = harness.bounds("item-0").y;
    assert!(
        after_coast < after_drag - 20.0,
        "touch fling coasted further: {after_drag} -> {after_coast}"
    );
}

#[test]
fn scrollbar_thumb_drag_scrolls_and_double_click_selects_word() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        let mut lv = list_view([])
            .height(140.0)
            .spacing(6.0)
            .padding(8.0)
            .scrollbars(ScrollbarVisibility::Always);
        for i in 0..24 {
            lv = lv.push(text(format!("Row {i}")).name(format!("row-{i}")));
        }
        vstack![
            text("alpha beta gamma").selectable(true).name("sel"),
            lv.name("lv")
        ]
        .padding(8.0)
        .spacing(8.0)
        .into()
    }

    let mut harness = Harness::new((), view, |(), ()| {});
    let t0 = Instant::now();
    let mv = |x, y| Input::PointerMoved { x, y };
    let btn = |pressed| Input::PointerButton {
        button: PointerButton::Left,
        pressed,
    };

    // Double-click the middle of "alpha beta gamma" to select "beta", then Ctrl+C.
    let sel = harness.bounds("sel");
    harness.ui.input_at(
        mv(sel.x + sel.width * 0.45, sel.y + sel.height * 0.5),
        t0,
        &mut harness.text,
    );
    for idx in 0_u64..2 {
        let t = t0 + Duration::from_millis(idx * 80);
        harness.ui.input_at(btn(true), t, &mut harness.text);
        harness
            .ui
            .input_at(btn(false), t + Duration::from_millis(20), &mut harness.text);
    }
    let _ = harness.ui.input(
        Input::Key(KeyEvent {
            key: Key::Character("c".into()),
            modifiers: Modifiers {
                control: true,
                ..Modifiers::default()
            },
            pressed: true,
            repeat: false,
            text: None,
            code: None,
        }),
        &mut harness.text,
    );
    assert_eq!(harness.ui.local_clipboard(), Some("beta"));

    // Drag the visible overlay scrollbar thumb down on the right edge of the ListView.
    let lv = harness.bounds("lv");
    let row0_before = harness.bounds("row-0").y;
    let bar_x = lv.x + lv.width - 5.0;
    let thumb_y = lv.y + 12.0;
    harness.ui.input_at(
        mv(bar_x, thumb_y),
        t0 + Duration::from_millis(300),
        &mut harness.text,
    );
    harness.ui.input_at(
        btn(true),
        t0 + Duration::from_millis(310),
        &mut harness.text,
    );
    harness.ui.input_at(
        mv(bar_x, thumb_y + 70.0),
        t0 + Duration::from_millis(330),
        &mut harness.text,
    );
    harness.ui.input_at(
        btn(false),
        t0 + Duration::from_millis(340),
        &mut harness.text,
    );
    assert!(harness.bounds("row-0").y < row0_before - 100.0);
}

#[test]
fn text_cursor_blinks_at_configured_rate_and_resets_on_input() {
    #[expect(clippy::ptr_arg, reason = "views take the state by reference")]
    fn view(value: &String) -> Element<String> {
        text_input("Type", value.clone())
            .on_input(|s| s)
            .name("input")
    }

    let mut harness = Harness::new(String::from("abc"), view, |state, next| *state = next);
    harness.ui.set_cursor_blink(
        CursorBlink::new(Duration::from_millis(600)).with_timeout(Some(Duration::from_secs(2))),
    );
    let t0 = Instant::now();
    let input = harness.bounds("input");
    harness.ui.input_at(
        Input::PointerMoved {
            x: input.x + 8.0,
            y: input.y + input.height * 0.5,
        },
        t0,
        &mut harness.text,
    );
    harness.ui.input_at(
        Input::PointerButton {
            button: PointerButton::Left,
            pressed: true,
        },
        t0,
        &mut harness.text,
    );
    harness.ui.input_at(
        Input::PointerButton {
            button: PointerButton::Left,
            pressed: false,
        },
        t0 + Duration::from_millis(10),
        &mut harness.text,
    );

    let count_quads = |h: &mut Harness<String, String>| {
        let mut scene = Scene::new(1.0);
        h.ui.paint(&mut scene, &mut h.text);
        scene.len()
    };

    let quads_on = count_quads(&mut harness);
    assert_eq!(
        harness.ui.next_wake_at(t0 + Duration::from_millis(10)),
        Some(t0 + Duration::from_millis(300))
    );

    assert!(harness.ui.tick_wake_at(t0 + Duration::from_millis(300)));
    let quads_off = count_quads(&mut harness);
    assert_eq!(quads_off + 1, quads_on, "caret quad hides during off half");

    assert!(harness.ui.tick_wake_at(t0 + Duration::from_millis(600)));
    assert_eq!(count_quads(&mut harness), quads_on);

    assert!(harness.ui.tick_wake_at(t0 + Duration::from_millis(900)));
    assert_eq!(count_quads(&mut harness), quads_off);
    harness.ui.input_at(
        Input::Commit(String::from("!")),
        t0 + Duration::from_millis(950),
        &mut harness.text,
    );
    assert_eq!(count_quads(&mut harness), quads_on);

    let past_timeout = t0 + Duration::from_millis(3100);
    assert!(harness.ui.tick_wake_at(past_timeout));
    assert_eq!(count_quads(&mut harness), quads_on);
    assert_eq!(harness.ui.next_wake_at(past_timeout), None);
}

/// A list of buttons, for drag-scrolling tests.
#[expect(
    clippy::trivially_copy_pass_by_ref,
    reason = "views take the state by reference"
)]
fn button_list(_: &u32) -> Element<u32> {
    let mut lv = list_view([])
        .height(180.0)
        .spacing(8.0)
        .padding(8.0)
        .scrollbars(ScrollbarVisibility::Always);
    for i in 0..20 {
        lv = lv.push(
            button(format!("Item {i}"))
                .on_press(1)
                .name(format!("item-{i}")),
        );
    }
    lv.name("lv")
}

fn pen(x: f32, y: f32, time_ms: u32) -> Input {
    Input::StylusMoved {
        x,
        y,
        stylus: Stylus {
            tool: StylusTool::Pen,
            pressure: 0.5,
            tilt_x: 0.0,
            tilt_y: 0.0,
        },
        time_ms,
    }
}

#[test]
fn stylus_hovers_taps_and_drags_content_like_a_finger() {
    let mut harness = Harness::new(0_u32, button_list, |count, delta| *count += delta);
    let item0 = harness.bounds("item-0");
    let (cx, cy) = (item0.x + item0.width * 0.5, item0.y + item0.height * 0.5);
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);

    // Hovering moves the hover without pressing anything.
    harness
        .ui
        .input_at(pen(cx, cy, 0), at(0), &mut harness.text);
    assert_eq!(
        harness.ui.hover(),
        harness.ui.find_named("item-0").map(|(id, _)| id)
    );
    assert_eq!(harness.ui.take_messages(), Vec::<u32>::new());

    // A tap with a little jitter presses the button.
    let down = |ms| Input::StylusDown { time_ms: ms };
    let up = |ms| Input::StylusUp { time_ms: ms };
    harness.ui.input_at(down(10), at(10), &mut harness.text);
    harness
        .ui
        .input_at(pen(cx + 2.0, cy + 1.0, 20), at(20), &mut harness.text);
    harness.ui.input_at(up(30), at(30), &mut harness.text);
    assert_eq!(harness.ui.take_messages(), vec![1], "a stylus tap clicks");

    // Dragging the tip past the slop scrolls the list instead of clicking, and it coasts on.
    let (sx, sy) = (cx, cy + 90.0);
    harness
        .ui
        .input_at(pen(sx, sy, 600), at(600), &mut harness.text);
    harness.ui.input_at(down(600), at(600), &mut harness.text);
    for step in 1_u16..=6 {
        let ms = 600 + u64::from(step) * 10;
        harness.ui.input_at(
            pen(
                sx,
                sy - f32::from(step) * 14.0,
                u32::try_from(ms).unwrap_or(0),
            ),
            at(ms),
            &mut harness.text,
        );
    }
    harness.ui.input_at(up(665), at(665), &mut harness.text);
    assert!(
        harness.ui.take_messages().is_empty(),
        "a stylus drag must not click the button it started on"
    );
    let after_drag = harness.bounds("item-0").y;
    assert!(
        after_drag < item0.y - 50.0,
        "the list follows the tip: {} -> {after_drag}",
        item0.y
    );
    let mut t = at(665);
    for _ in 0..20 {
        t += Duration::from_millis(16);
        harness.ui.animate_at(t, &mut harness.text);
    }
    let after_coast = harness.bounds("item-0").y;
    assert!(
        after_coast < after_drag - 20.0,
        "a stylus fling coasts: {after_drag} -> {after_coast}"
    );

    // Leaving range clears the hover.
    harness.ui.input_at(Input::StylusLeft, t, &mut harness.text);
    assert_eq!(harness.ui.hover(), None);
}

#[test]
fn a_mouse_drag_over_content_does_not_scroll_it() {
    let mut harness = Harness::new(0_u32, button_list, |count, delta| *count += delta);
    let item1 = harness.bounds("item-1");
    let (cx, cy) = (item1.x + item1.width * 0.5, item1.y + item1.height * 0.5);
    harness.move_to(cx, cy);
    harness.button(true);
    for step in 1_u16..=6 {
        harness.move_to(cx, cy - f32::from(step) * 14.0);
    }
    harness.button(false);
    assert!(close(harness.bounds("item-1").y, item1.y), "the list stays");
    assert_eq!(harness.state, 0, "the release lands outside the button");
}

#[test]
fn a_stylus_drags_the_scrollbar_thumb_instead_of_the_content() {
    let mut harness = Harness::new(0_u32, button_list, |count, delta| *count += delta);
    let lv = harness.bounds("lv");
    let row0 = harness.bounds("item-0").y;
    let (bar_x, thumb_y) = (lv.x + lv.width - 5.0, lv.y + 12.0);
    let t0 = Instant::now();
    let at = |ms: u64| t0 + Duration::from_millis(ms);
    harness
        .ui
        .input_at(pen(bar_x, thumb_y, 0), at(0), &mut harness.text);
    harness
        .ui
        .input_at(Input::StylusDown { time_ms: 0 }, at(0), &mut harness.text);
    for step in 1_u16..=7 {
        let ms = u64::from(step) * 10;
        harness.ui.input_at(
            pen(bar_x, thumb_y + f32::from(step) * 10.0, 0),
            at(ms),
            &mut harness.text,
        );
    }
    harness
        .ui
        .input_at(Input::StylusUp { time_ms: 80 }, at(80), &mut harness.text);
    // Moving the thumb down scrolls the content up, by more than the thumb travelled; dragging
    // the content itself would have moved it down into overscroll.
    let after = harness.bounds("item-0").y;
    assert!(
        after < row0 - 100.0,
        "thumb drag scrolls: {row0} -> {after}"
    );
}

#[test]
fn a_stylus_in_range_rejects_the_palm_on_the_touchscreen() {
    let mut harness = Harness::new(0_u32, button_list, |count, delta| *count += delta);
    let item0 = harness.bounds("item-0");
    let (cx, cy) = (item0.x + item0.width * 0.5, item0.y + item0.height * 0.5);
    let touch_down = Input::TouchDown {
        id: 3,
        x: cx,
        y: cy,
        time_ms: 0,
    };
    let touch_up = Input::TouchUp { id: 3, time_ms: 10 };

    // A palm already on the screen when the pen comes into range is cancelled.
    harness.input(touch_down.clone());
    assert!(harness.ui.pressed().is_some());
    harness.input(pen(300.0, 250.0, 5));
    assert_eq!(harness.ui.pressed(), None, "the palm's press is cancelled");
    harness.input(touch_up.clone());

    // While the pen stays in range, touches do nothing.
    harness.input(touch_down.clone());
    harness.input(touch_up.clone());
    assert_eq!(harness.state, 0);

    // Once it leaves, touch works again.
    harness.input(Input::StylusLeft);
    harness.input(touch_down);
    harness.input(touch_up);
    assert_eq!(harness.state, 1);
}

#[test]
fn stylus_and_mouse_presses_stay_apart() {
    let mut harness = Harness::new(0_u32, button_list, |count, delta| *count += delta);
    let item0 = harness.bounds("item-0");
    let (cx, cy) = (item0.x + item0.width * 0.5, item0.y + item0.height * 0.5);

    // A mouse release does not end the stylus's press, and the mouse cannot press meanwhile.
    harness.input(pen(cx, cy, 0));
    harness.input(Input::StylusDown { time_ms: 0 });
    harness.move_to(cx, cy);
    harness.button(true);
    harness.button(false);
    assert_eq!(harness.state, 0, "the mouse release belongs to no press");
    assert!(harness.ui.pressed().is_some(), "the stylus press holds");
    harness.input(Input::StylusUp { time_ms: 20 });
    assert_eq!(harness.state, 1, "the stylus lift clicks");

    // The barrel button presses the secondary button where the pen hovers; buttons ignore it.
    harness.input(Input::StylusButton {
        button: PointerButton::Right,
        pressed: true,
    });
    assert!(harness.ui.pressed().is_some());
    harness.input(Input::StylusButton {
        button: PointerButton::Right,
        pressed: false,
    });
    assert_eq!(harness.ui.pressed(), None);
    assert_eq!(harness.state, 1);

    // Leaving range mid-press cancels the press.
    harness.input(Input::StylusDown { time_ms: 40 });
    harness.input(Input::StylusLeft);
    assert_eq!(harness.ui.pressed(), None);
    harness.input(Input::StylusUp { time_ms: 50 });
    assert_eq!(harness.state, 1);
}

#[test]
fn shift_turns_wheel_scrolling_sideways() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        let mut rows = vstack![].spacing(4.0);
        for row in 0..20 {
            let mut cells = hstack![].spacing(4.0);
            for col in 0..12 {
                cells =
                    cells.push(button(format!("Cell {row}:{col}")).name(format!("{row}:{col}")));
            }
            rows = rows.push(cells);
        }
        scroll_view(rows).axes(ScrollAxes::Both).name("view")
    }

    let mut harness = Harness::new((), view, |(), ()| {});
    let view_bounds = harness.bounds("view");
    harness.move_to(view_bounds.x + 50.0, view_bounds.y + 50.0);
    let start = harness.bounds("0:0");
    let wheel = |dy| Input::Scroll {
        delta_x: 0.0,
        delta_y: dy,
        unit: ScrollUnit::Lines,
        source: ScrollSource::Wheel,
        stop_x: false,
        stop_y: false,
        time_ms: 0,
    };
    let mut t = Instant::now();
    let settle = |harness: &mut Harness<(), ()>, t: &mut Instant| {
        for _ in 0..30 {
            *t += Duration::from_millis(16);
            harness.ui.animate_at(*t, &mut harness.text);
        }
        harness.bounds("0:0")
    };

    harness.input(Input::Modifiers(Modifiers {
        shift: true,
        ..Modifiers::default()
    }));
    harness.ui.input_at(wheel(1.0), t, &mut harness.text);
    let sideways = settle(&mut harness, &mut t);
    assert!(
        sideways.x < start.x - 20.0 && close(sideways.y, start.y),
        "shift+wheel scrolls horizontally: {start:?} -> {sideways:?}"
    );

    harness.input(Input::Modifiers(Modifiers::default()));
    harness.ui.input_at(wheel(1.0), t, &mut harness.text);
    let down = settle(&mut harness, &mut t);
    assert!(
        down.y < sideways.y - 20.0 && close(down.x, sideways.x),
        "plain wheel scrolls vertically: {sideways:?} -> {down:?}"
    );
}

#[test]
fn tab_jumps_scroll_containers_to_the_focused_widget() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        let mut rows = vstack![].spacing(4.0);
        for row in 0..12 {
            let cells = (0..10).map(|col| {
                button(format!("Cell {row}:{col}"))
                    .on_press(())
                    .name(format!("{row}:{col}"))
            });
            rows = rows.push(carousel(cells).name(format!("row {row}")));
        }
        scroll_view(rows).name("view")
    }

    let inside = |outer: Bounds, inner: Bounds| {
        inner.x >= outer.x - 0.01
            && inner.y >= outer.y - 0.01
            && inner.x + inner.width <= outer.x + outer.width + 0.01
            && inner.y + inner.height <= outer.y + outer.height + 0.01
    };
    let mut harness = Harness::new((), view, |(), ()| {});
    let view_bounds = harness.bounds("view");
    let backward = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let mut seen = Vec::new();
    for modifiers in [Modifiers::default(), backward] {
        for _ in 0..121 {
            harness.press_with(Key::Tab, None, modifiers);
            let name = harness
                .focused_name()
                .unwrap_or_else(|| panic!("Tab focuses a cell after {seen:?}"));
            let row = name.split(':').next().unwrap_or_default().to_owned();
            let cell = harness.bounds(&name);
            let row_bounds = harness.bounds(&format!("row {row}"));
            assert!(
                inside(row_bounds, cell) && inside(view_bounds, cell),
                "{name} at {cell:?} shows in its row at {row_bounds:?} and the view at \
                 {view_bounds:?} right after Tab"
            );
            seen.push(name);
        }
    }
    assert!(seen.contains(&"11:9".to_owned()) && seen.contains(&"0:0".to_owned()));
}

#[test]
fn scrollbars_stop_animating_once_scrolling_settles() {
    #[expect(
        clippy::trivially_copy_pass_by_ref,
        reason = "views take the state by reference"
    )]
    fn view(_: &()) -> Element<()> {
        let mut list = list_view([]).height(200.0).padding(8.0).spacing(4.0);
        for i in 0..30 {
            list = list.push(
                button(format!("Row {i}"))
                    .on_press(())
                    .name(format!("row-{i}")),
            );
        }
        vstack![list.name("list")].padding(8.0).into()
    }
    let wheel = Input::Scroll {
        delta_x: 0.0,
        delta_y: 1.0,
        unit: ScrollUnit::Lines,
        source: ScrollSource::Wheel,
        stop_x: false,
        stop_y: false,
        time_ms: 0,
    };
    // Runs 16 ms frames and timed wakes the way the runtime does, and returns how many it ran
    // before the window stopped asking for both, or `None` if it still asks after five seconds.
    let settles = |harness: &mut Harness<(), ()>, t: &mut Instant| {
        for frames in 0..300 {
            if harness.ui.is_animating() {
                *t += Duration::from_millis(16);
            } else if let Some(wake) = harness.ui.next_wake_at(*t) {
                *t = wake.max(*t);
            } else {
                return Some(frames);
            }
            harness.ui.tick_wake_at(*t);
            harness.ui.animate_at(*t, &mut harness.text);
        }
        None
    };
    let mut harness = Harness::new((), view, |(), ()| {});
    let (list_id, list) = harness.ui.find_named("list").expect("list");
    let opacity = |harness: &Harness<(), ()>| {
        harness
            .ui
            .widget_state::<ScrollState>(list_id)
            .map_or(0.0, |state| state.bar_opacity)
    };
    let row = harness.bounds("row-2");
    let on_bar = Input::PointerMoved {
        x: list.x + list.width - 3.0,
        y: list.y + list.height / 2.0,
    };
    let on_row = Input::PointerMoved {
        x: row.x + row.width / 2.0,
        y: row.y + row.height / 2.0,
    };
    let mut t = Instant::now();

    // The pointer rests on the scrollbar while the wheel scrolls: the scrollbar keeps showing
    // without frames.
    harness.ui.input_at(on_bar, t, &mut harness.text);
    harness.ui.input_at(wheel.clone(), t, &mut harness.text);
    assert!(
        settles(&mut harness, &mut t).is_some(),
        "a hovered scrollbar keeps asking for frames"
    );
    assert!(
        (opacity(&harness) - 1.0).abs() < f32::EPSILON,
        "a hovered scrollbar shows"
    );

    // The pointer moves off the scrollbar onto a row in the list, so the list is no longer the
    // widget under it, and the wheel scrolls again: the scrollbar fades.
    // The 180 ms wheel step and the 300 ms fade take about 30 frames; the 800 ms pause between
    // them draws none.
    harness.ui.input_at(on_row, t, &mut harness.text);
    harness.ui.input_at(wheel, t, &mut harness.text);
    let frames = settles(&mut harness, &mut t);
    assert!(
        frames.is_some_and(|frames| frames < 40),
        "a scrollbar the pointer left asks for {frames:?} frames"
    );
    assert!(
        opacity(&harness) == 0.0,
        "a scrollbar the pointer left fades"
    );
}

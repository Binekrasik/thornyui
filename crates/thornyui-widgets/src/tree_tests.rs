//! The widget tree's architecture: mapped messages, capture and bubble, identity, typed state,
//! multi-touch, layers and focus commands.
use crate::{
    Element, Input, Key, KeyEvent, PointerButton, Size, Ui, Unhandled, WidgetExt,
    event::{Event, TouchPhase},
    hstack,
    ui::{EventCx, LayoutCx, PaintCx, Status, Widget},
    vstack,
    widgets::{Layer, Placement, Side, button, layers, scroll_view, text, text_input},
};
use std::time::Instant;
use thornyui::{Bounds, TextSystem, Theme, ThemeOptions};

fn ui<M: 'static>(root: Element<M>) -> (Ui<M>, TextSystem) {
    let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
    let mut text = TextSystem::bundled_only();
    ui.resize(Size::new(400.0, 300.0), 1.0);
    ui.set_root(root);
    ui.input(Input::WindowFocused(true), &mut text);
    ui.layout(&mut text);
    (ui, text)
}

fn center(ui: &Ui<impl Sized + 'static>, name: &str) -> (f32, f32) {
    let (_, bounds) = ui
        .find_named(name)
        .unwrap_or_else(|| panic!("no element named {name}"));
    (
        bounds.x + bounds.width / 2.0,
        bounds.y + bounds.height / 2.0,
    )
}

fn click<M: 'static>(ui: &mut Ui<M>, text: &mut TextSystem, (x, y): (f32, f32)) {
    ui.input(Input::PointerMoved { x, y }, text);
    for pressed in [true, false] {
        ui.input(
            Input::PointerButton {
                button: PointerButton::Left,
                pressed,
            },
            text,
        );
    }
}

fn press_key<M: 'static>(ui: &mut Ui<M>, text: &mut TextSystem, key: Key) -> Option<Unhandled> {
    ui.input(Input::Key(KeyEvent::press(key, None)), text)
}

#[test]
fn mapped_subtrees_send_their_parents_messages() {
    #[derive(Clone, Debug, PartialEq)]
    enum Counter {
        Increment,
    }
    #[derive(Debug, PartialEq)]
    enum Message {
        Left(Counter),
        Right(Counter),
    }
    let counter =
        |name: &str| -> Element<Counter> { button("+").on_press(Counter::Increment).name(name) };
    let root: Element<Message> = hstack![
        counter("left").map(Message::Left),
        counter("right").map(Message::Right),
    ]
    .into();
    let (mut ui, mut text) = ui(root);
    let right = center(&ui, "right");
    click(&mut ui, &mut text, right);
    let left = center(&ui, "left");
    click(&mut ui, &mut text, left);
    assert_eq!(
        ui.take_messages(),
        [
            Message::Right(Counter::Increment),
            Message::Left(Counter::Increment)
        ]
    );
}

#[test]
fn maps_compose_from_the_inside_out() {
    let inner: Element<u8> = button("x").on_press(1_u8).name("x");
    let root: Element<String> = inner
        .map(|n: u8| u16::from(n) * 10)
        .map(|n: u16| format!("got {n}"));
    let (mut ui, mut text) = ui(root);
    let x = center(&ui, "x");
    click(&mut ui, &mut text, x);
    assert_eq!(ui.take_messages(), ["got 10"]);
}

/// A container that records which of its handlers saw which events, and can take them.
struct Spy {
    child: Vec<Element<String>>,
    capture_keys: bool,
    bubble_keys: bool,
    capture_presses: bool,
}

impl Widget<String> for Spy {
    fn children(&self) -> &[Element<String>] {
        &self.child
    }
    fn children_mut(&mut self) -> &mut [Element<String>] {
        &mut self.child
    }
    fn measure(&mut self, cx: &mut LayoutCx<'_>, available: Size) -> Size {
        self.child[0].measure(cx, available)
    }
    fn arrange(&mut self, cx: &mut LayoutCx<'_>, bounds: Bounds) {
        self.child[0].arrange(cx, bounds);
    }
    fn paint(&self, cx: &mut PaintCx<'_>) {
        self.child[0].paint(cx);
    }
    fn capture(&mut self, cx: &mut EventCx<'_, String>, event: &Event) -> Status {
        match event {
            Event::Key(key) if self.capture_keys && key.pressed => {
                cx.emit(format!("captured {:?}", key.key));
                Status::Handled
            }
            Event::PointerPressed { .. } if self.capture_presses => {
                assert_ne!(cx.target(), cx.id(), "capture sees descendants' events");
                cx.emit("captured press".to_owned());
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }
    fn bubble(&mut self, cx: &mut EventCx<'_, String>, event: &Event) -> Status {
        match event {
            Event::Key(key) if self.bubble_keys && key.pressed => {
                cx.emit(format!("bubbled {:?}", key.key));
                Status::Handled
            }
            _ => Status::Ignored,
        }
    }
}

fn spy(capture_keys: bool, bubble_keys: bool, capture_presses: bool) -> Element<String> {
    Element::new(Spy {
        child: vec![
            vstack![
                button("Go").on_press("pressed".to_owned()).name("go"),
                text_input("", "")
                    .on_input(|value: String| value)
                    .name("field"),
            ]
            .into(),
        ],
        capture_keys,
        bubble_keys,
        capture_presses,
    })
}

#[test]
fn ancestors_capture_events_before_their_targets() {
    let (mut ui, mut text) = ui(spy(true, false, false));
    let field = center(&ui, "field");
    click(&mut ui, &mut text, field);
    press_key(&mut ui, &mut text, Key::Character("a".into()));
    assert_eq!(ui.take_messages(), [r#"captured Character("a")"#]);

    let (mut ui, mut text) = ui_with(spy(false, false, true));
    let go = center(&ui, "go");
    click(&mut ui, &mut text, go);
    assert_eq!(
        ui.take_messages(),
        ["captured press"],
        "the button never sees it"
    );
}

fn ui_with<M: 'static>(root: Element<M>) -> (Ui<M>, TextSystem) {
    ui(root)
}

#[test]
fn unhandled_key_events_bubble_through_ancestors_before_the_host() {
    let (mut ui, mut text) = ui(spy(false, true, false));
    let go = center(&ui, "go");
    click(&mut ui, &mut text, go);
    ui.take_messages();
    assert_eq!(press_key(&mut ui, &mut text, Key::F(5)), None);
    assert_eq!(ui.take_messages(), ["bubbled F(5)"]);

    let (mut ui, mut text) = ui_with(spy(false, false, false));
    let go = center(&ui, "go");
    click(&mut ui, &mut text, go);
    assert!(matches!(
        press_key(&mut ui, &mut text, Key::F(5)),
        Some(Unhandled::Key(_))
    ));
}

/// Counts presses in retained state of two types, to show they live side by side.
struct Tally;

#[derive(Default)]
struct Presses(u32);

#[derive(Default)]
struct Labels(Vec<String>);

impl Widget<u32> for Tally {
    fn measure(&mut self, _: &mut LayoutCx<'_>, _: Size) -> Size {
        Size::new(40.0, 40.0)
    }
    fn paint(&self, _: &mut PaintCx<'_>) {}
    fn event(&mut self, cx: &mut EventCx<'_, u32>, event: &Event) -> Status {
        if let Event::PointerPressed { .. } = event {
            cx.state_mut::<Labels>().0.push("press".to_owned());
            let presses = cx.state_mut::<Presses>();
            presses.0 += 1;
            let count = presses.0;
            assert_eq!(
                cx.state::<Labels>().map(|l| l.0.len()),
                Some(count as usize)
            );
            cx.emit(count);
            return Status::Handled;
        }
        Status::Ignored
    }
    fn interactive(&self) -> bool {
        true
    }
}

#[test]
fn widgets_keep_state_of_several_types() {
    let (mut ui, mut text) = ui(Tally.name("tally"));
    let tally = center(&ui, "tally");
    click(&mut ui, &mut text, tally);
    click(&mut ui, &mut text, tally);
    assert_eq!(ui.take_messages(), [1, 2]);
}

#[test]
fn siblings_with_the_same_key_keep_their_own_state() {
    let row = || -> Element<u32> {
        hstack![Tally.key("same").name("a"), Tally.key("same").name("b")].into()
    };
    let (mut ui, mut text) = ui(row());
    let a = center(&ui, "a");
    let b = center(&ui, "b");
    assert_ne!(
        ui.find_named("a").map(|(id, _)| id),
        ui.find_named("b").map(|(id, _)| id)
    );
    click(&mut ui, &mut text, a);
    click(&mut ui, &mut text, a);
    click(&mut ui, &mut text, b);
    assert_eq!(ui.take_messages(), [1, 2, 1]);
    ui.set_root(row());
    ui.layout(&mut text);
    click(&mut ui, &mut text, b);
    assert_eq!(
        ui.take_messages(),
        [2],
        "identities are stable across rebuilds"
    );
}

/// Takes every finger that touches it and reports what each does.
struct Pinch;

impl Widget<(i32, TouchPhase)> for Pinch {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        available
    }
    fn paint(&self, _: &mut PaintCx<'_>) {}
    fn event(&mut self, cx: &mut EventCx<'_, (i32, TouchPhase)>, event: &Event) -> Status {
        match event {
            Event::Touch(touch) => {
                cx.emit((touch.id, touch.phase));
                Status::Handled
            }
            Event::PointerPressed { .. } => panic!("a taken finger presses nothing"),
            _ => Status::Ignored,
        }
    }
    fn interactive(&self) -> bool {
        true
    }
}

#[test]
fn widgets_can_take_every_finger_for_multi_touch_gestures() {
    let (mut ui, mut text) = ui(Element::new(Pinch));
    let down = |id, x| Input::TouchDown {
        id,
        x,
        y: 50.0,
        time_ms: 0,
    };
    ui.input(down(1, 50.0), &mut text);
    ui.input(down(2, 150.0), &mut text);
    ui.input(
        Input::TouchMotion {
            id: 2,
            x: 170.0,
            y: 50.0,
            time_ms: 10,
        },
        &mut text,
    );
    ui.input(Input::TouchUp { id: 1, time_ms: 20 }, &mut text);
    ui.input(Input::TouchCancel, &mut text);
    assert_eq!(
        ui.take_messages(),
        [
            (1, TouchPhase::Down),
            (2, TouchPhase::Down),
            (2, TouchPhase::Move),
            (1, TouchPhase::Up),
            (2, TouchPhase::Cancel),
        ]
    );
    assert_eq!(ui.pressed(), None);
}

#[test]
fn a_second_finger_does_not_disturb_the_first_fingers_tap() {
    let (mut ui, mut text) = ui::<&str>(
        vstack![
            button("One").on_press("one").name("one"),
            button("Two").on_press("two").name("two"),
        ]
        .into(),
    );
    let (x, y) = center(&ui, "one");
    let (x2, y2) = center(&ui, "two");
    ui.input(
        Input::TouchDown {
            id: 1,
            x,
            y,
            time_ms: 0,
        },
        &mut text,
    );
    ui.input(
        Input::TouchDown {
            id: 2,
            x: x2,
            y: y2,
            time_ms: 5,
        },
        &mut text,
    );
    ui.input(Input::TouchUp { id: 2, time_ms: 10 }, &mut text);
    ui.input(Input::TouchUp { id: 1, time_ms: 20 }, &mut text);
    assert_eq!(ui.take_messages(), ["one"]);
}

#[derive(Clone, Debug, PartialEq)]
enum Dialog {
    Base,
    Ok,
    Close,
}

fn dialog(open: bool) -> Element<Dialog> {
    let base = vstack![
        button("Base").on_press(Dialog::Base).name("base"),
        text_input("", "")
            .on_input(|_| Dialog::Base)
            .name("base-field"),
    ];
    let mut view = layers(base);
    if open {
        view = view.layer(
            Layer::new(
                vstack![
                    text_input("", "")
                        .on_input(|_| Dialog::Ok)
                        .name("dialog-field"),
                    button("OK").on_press(Dialog::Ok).name("ok"),
                ]
                .padding(16.0)
                .name("dialog"),
                Placement::Center,
            )
            .modal()
            .on_dismiss(Dialog::Close),
        );
    }
    view.into()
}

#[test]
fn modal_layers_trap_focus_and_block_what_is_under_them() {
    let (mut ui, mut text) = ui(dialog(false));
    let field = center(&ui, "base-field");
    click(&mut ui, &mut text, field);
    let base_field = ui.find_named("base-field").map(|(id, _)| id);
    assert_eq!(ui.focus(), base_field);

    ui.set_root(dialog(true));
    ui.layout(&mut text);
    let dialog_field = ui.find_named("dialog-field").map(|(id, _)| id);
    let ok = ui.find_named("ok").map(|(id, _)| id);
    assert_eq!(ui.focus(), dialog_field, "focus moved into the dialog");
    for expected in [ok, dialog_field, ok] {
        press_key(&mut ui, &mut text, Key::Tab);
        assert_eq!(ui.focus(), expected, "Tab stays in the dialog");
    }
    assert!(
        !ui.focus_named("base-field", &mut text),
        "the base cannot take focus"
    );

    let base = center(&ui, "base");
    click(&mut ui, &mut text, base);
    assert_eq!(
        ui.take_messages(),
        [Dialog::Close],
        "a click outside dismisses instead of pressing the base"
    );
    let dialog = ui
        .find_named("dialog")
        .map(|(_, bounds)| bounds)
        .expect("the dialog");
    click(&mut ui, &mut text, (dialog.x + 4.0, dialog.y + 4.0));
    assert_eq!(
        ui.take_messages(),
        [],
        "a click on the dialog's own padding stays inside it"
    );
    let ok_center = center(&ui, "ok");
    click(&mut ui, &mut text, ok_center);
    assert_eq!(ui.take_messages(), [Dialog::Ok]);
    press_key(&mut ui, &mut text, Key::Escape);
    assert_eq!(ui.take_messages(), [Dialog::Close]);
}

#[test]
fn anchored_layers_sit_next_to_named_elements() {
    let view: Element<()> =
        layers(vstack![text("Header"), button("Menu").on_press(()).name("menu")].padding(20.0))
            .layer(Layer::new(
                text("Item").name("item"),
                Placement::Anchored {
                    to: "menu".to_owned(),
                    side: Side::Below,
                    gap: 2.0,
                },
            ))
            .into();
    let (ui, _text) = ui(view);
    let (_, menu) = ui.find_named("menu").expect("menu");
    let (_, item) = ui.find_named("item").expect("item");
    assert!(
        (item.y - (menu.bottom() + 2.0)).abs() < 0.01,
        "{menu:?} {item:?}"
    );
    assert!((item.x - menu.x).abs() < 0.01);
}

#[test]
fn hosts_can_focus_clear_and_reveal_named_elements() {
    let rows: Vec<Element<()>> = (0..40)
        .map(|index| {
            button(format!("Row {index}"))
                .on_press(())
                .name(format!("row-{index}"))
        })
        .collect();
    let (mut ui, mut text) = ui(scroll_view(crate::widgets::vstack(rows)).name("list"));
    let (_, before) = ui.find_named("row-39").expect("row");
    assert!(before.y > 300.0, "starts out of view");
    assert!(ui.focus_named("row-39", &mut text));
    assert_eq!(ui.focus(), ui.find_named("row-39").map(|(id, _)| id));
    let visible = ui.visible_bounds("row-39").expect("row");
    assert!(visible.height > 0.0, "scrolled into view: {visible:?}");
    ui.clear_focus(&mut text);
    assert_eq!(ui.focus(), None);
    assert!(ui.reveal_named("row-0", &mut text));
    let (_, first) = ui.find_named("row-0").expect("row");
    assert!(first.y >= 0.0, "{first:?}");
    assert!(!ui.focus_named("missing", &mut text));
    let _ = Instant::now();
}

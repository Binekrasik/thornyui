//! The toggles, ranges, grids and pictures: what they send, where they place children and what
//! they draw.
use crate::{
    Element, Input, Key, KeyEvent, PointerButton, Size, Ui, WidgetExt, vstack,
    widgets::{
        button, canvas, checkbox, grid, icon, icon_button, image, progress_bar, radio, slider,
        spinner, switch, text, zstack,
    },
};
use std::sync::Arc;
use thornyui::{Bounds, Glyph, Image, Scene, TextSystem, Theme, ThemeOptions, rgba};

fn ui<M: 'static>(root: Element<M>) -> (Ui<M>, TextSystem) {
    let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
    let mut text = TextSystem::bundled_only();
    ui.resize(Size::new(400.0, 300.0), 1.0);
    ui.set_root(root);
    ui.input(Input::WindowFocused(true), &mut text);
    ui.layout(&mut text);
    (ui, text)
}

fn bounds(ui: &Ui<impl Sized + 'static>, name: &str) -> Bounds {
    ui.find_named(name)
        .unwrap_or_else(|| panic!("no element named {name}"))
        .1
}

fn press_at<M: 'static>(ui: &mut Ui<M>, text: &mut TextSystem, x: f32, y: f32, pressed: bool) {
    ui.input(Input::PointerMoved { x, y }, text);
    ui.input(
        Input::PointerButton {
            button: PointerButton::Left,
            pressed,
        },
        text,
    );
}

fn click<M: 'static>(ui: &mut Ui<M>, text: &mut TextSystem, name: &str) {
    let area = bounds(ui, name);
    let (x, y) = (area.x + 4.0, area.y + area.height / 2.0);
    press_at(ui, text, x, y, true);
    press_at(ui, text, x, y, false);
}

#[derive(Clone, Debug, PartialEq)]
enum Message {
    Checked(bool),
    Picked(u8),
    Switched(bool),
    Value(f32),
    Pressed,
}

#[test]
fn toggles_send_their_next_state_and_disabled_ones_send_nothing() {
    let root: Element<Message> = vstack![
        checkbox("Wrap lines", false)
            .on_toggle(Message::Checked)
            .name("check"),
        radio("Small", true)
            .on_select(Message::Picked(0))
            .name("small"),
        radio("Large", false)
            .on_select(Message::Picked(1))
            .name("large"),
        switch("Wi-Fi", true)
            .on_toggle(Message::Switched)
            .name("switch"),
        checkbox::<Message>("Disabled", false).name("disabled"),
    ]
    .into();
    let (mut ui, mut text) = ui(root);
    for name in ["check", "small", "large", "switch", "disabled"] {
        click(&mut ui, &mut text, name);
    }
    assert_eq!(
        ui.take_messages(),
        [
            Message::Checked(true),
            Message::Picked(1),
            Message::Switched(false),
        ],
        "a selected radio sends nothing again"
    );
    // Keyboard: Tab to the checkbox and press Space.
    ui.input(Input::Key(KeyEvent::press(Key::Tab, None)), &mut text);
    ui.input(Input::Key(KeyEvent::press(Key::Space, None)), &mut text);
    assert_eq!(ui.take_messages(), [Message::Checked(true)]);
}

#[test]
fn switches_follow_drags_and_flip_when_let_go_past_the_middle() {
    let root: Element<Message> = vstack![
        switch("Off", false)
            .on_toggle(Message::Switched)
            .name("off"),
        switch("On", true).on_toggle(Message::Switched).name("on"),
    ]
    .into();
    let (mut ui, mut text) = ui(root);
    let drag = |ui: &mut Ui<Message>, text: &mut TextSystem, name: &str, by: &[f32]| {
        let area = bounds(ui, name);
        let (x, y) = (area.x + 10.0, area.y + area.height / 2.0);
        press_at(ui, text, x, y, true);
        let mut last = x;
        for step in by {
            last = x + step;
            ui.input(Input::PointerMoved { x: last, y }, text);
        }
        press_at(ui, text, last, y, false);
        ui.take_messages()
    };
    assert_eq!(
        drag(&mut ui, &mut text, "off", &[5.0, 12.0]),
        [Message::Switched(true)]
    );
    assert_eq!(
        drag(&mut ui, &mut text, "off", &[12.0, 4.0]),
        [],
        "let go before the middle, it stays off"
    );
    assert_eq!(
        drag(&mut ui, &mut text, "off", &[200.0]),
        [Message::Switched(true)],
        "a drag past the label still counts"
    );
    assert_eq!(
        drag(&mut ui, &mut text, "on", &[-12.0]),
        [Message::Switched(false)]
    );
    assert_eq!(
        drag(&mut ui, &mut text, "on", &[1.0]),
        [Message::Switched(false)],
        "a press that barely moves is a click"
    );
}

#[test]
fn sliders_follow_drags_and_keys_within_their_range() {
    let root: Element<Message> = slider(0.0..=10.0, 5.0)
        .step(1.0)
        .on_change(Message::Value)
        .name("slider");
    let (mut ui, mut text) = ui(root);
    let area = bounds(&ui, "slider");
    let y = area.y + area.height / 2.0;
    press_at(&mut ui, &mut text, area.x + 1.0, y, true);
    ui.input(
        Input::PointerMoved {
            x: area.right() - 1.0,
            y,
        },
        &mut text,
    );
    press_at(&mut ui, &mut text, area.right() - 1.0, y, false);
    // Moving without a press changes nothing.
    ui.input(
        Input::PointerMoved {
            x: area.x + 50.0,
            y,
        },
        &mut text,
    );
    ui.input(Input::Key(KeyEvent::press(Key::ArrowLeft, None)), &mut text);
    ui.input(Input::Key(KeyEvent::press(Key::Home, None)), &mut text);
    assert_eq!(
        ui.take_messages(),
        [
            Message::Value(0.0),
            Message::Value(10.0),
            Message::Value(9.0),
            Message::Value(0.0),
        ]
    );
}

#[test]
fn compact_controls_are_smaller_and_still_reach_both_ends() {
    let root: Element<Message> = vstack![
        button("Wide").on_press(Message::Pressed).name("button"),
        icon_button(Glyph::Close)
            .plain()
            .compact()
            .on_press(Message::Pressed)
            .name("compact button"),
        slider(0.0..=10.0, 5.0)
            .compact()
            .on_change(Message::Value)
            .name("compact slider"),
    ]
    .into();
    let (mut ui, mut text) = ui(root);
    let full = bounds(&ui, "button");
    let small = bounds(&ui, "compact button");
    let track = bounds(&ui, "compact slider");
    assert!(small.height < full.height && track.height < full.height);
    assert!((small.width - small.height).abs() < 0.01, "square");
    for (x, y) in [
        (small.x + small.width / 2.0, small.y + small.height / 2.0),
        (track.x + 1.0, track.y + track.height / 2.0),
        (track.right() - 1.0, track.y + track.height / 2.0),
    ] {
        press_at(&mut ui, &mut text, x, y, true);
        press_at(&mut ui, &mut text, x, y, false);
    }
    assert_eq!(
        ui.take_messages(),
        [Message::Pressed, Message::Value(0.0), Message::Value(10.0)]
    );
}

#[test]
fn grids_fill_rows_of_equal_columns_and_zstacks_overlap() {
    let cell = |name: &str| -> Element<()> { text(name).name(name) };
    let root: Element<()> = vstack![
        grid(3, ["a", "b", "c", "d"].map(cell)).spacing(10.0),
        zstack([cell("under"), cell("over")]),
    ]
    .into();
    let (ui, _) = ui(root);
    let (a, b, c, d) = (
        bounds(&ui, "a"),
        bounds(&ui, "b"),
        bounds(&ui, "c"),
        bounds(&ui, "d"),
    );
    assert!((a.width - b.width).abs() < 0.01 && (b.width - c.width).abs() < 0.01);
    assert!((b.x - (a.right() + 10.0)).abs() < 0.01, "spaced columns");
    assert!(
        (d.x - a.x).abs() < 0.01,
        "the fourth wraps to the first column"
    );
    assert!((d.y - (a.bottom() + 10.0)).abs() < 0.01, "spaced rows");
    assert_eq!(bounds(&ui, "under"), bounds(&ui, "over"));
}

#[test]
fn grids_and_zstacks_paint_their_children() {
    let swatch = || -> Element<()> {
        canvas(10.0, 10.0, |scene: &mut Scene, bounds, _| {
            scene.fill(bounds, rgba(0xff00_00ff));
        })
        .into()
    };
    for root in [
        Element::from(grid(2, [swatch(), swatch(), swatch()])),
        Element::from(zstack([swatch(), swatch()])),
    ] {
        let (mut ui, mut text) = ui(root);
        let mut scene = Scene::new(1.0);
        ui.paint(&mut scene, &mut text);
        assert!(scene.len() >= 2, "{} primitives", scene.len());
    }
}

#[test]
fn pictures_and_busy_indicators_draw() {
    let picture = Arc::new(Image::from_rgba(2, 2, vec![255; 16]).expect("a valid image"));
    let root: Element<()> = vstack![
        icon(Glyph::Check, 16.0).name("icon"),
        image(picture).size(40.0, 20.0).name("image"),
        canvas(30.0, 30.0, |scene: &mut Scene, bounds, _| {
            scene.fill(bounds, rgba(0xff00_00ff));
        })
        .name("canvas"),
        progress_bar(Some(0.5)).name("progress"),
        spinner(24.0).name("spinner"),
    ]
    .into();
    let (mut ui, mut text) = ui(root);
    assert_eq!(bounds(&ui, "image").height, 20.0);
    assert_eq!(bounds(&ui, "canvas").width, 30.0);
    let mut scene = Scene::new(1.0);
    ui.paint(&mut scene, &mut text);
    assert!(
        scene.len() >= 1 + 1 + 1 + 2 + 8,
        "{} primitives",
        scene.len()
    );
    assert!(ui.is_animating(), "busy indicators keep redrawing");
}

/// Whether `image` looks the same from the left and the right, and from above and below, around
/// the middle of what it shows.
fn is_symmetric(image: &Image) -> bool {
    let shows = |x: u32, y: u32| image.pixel(x, y).is_some_and(|pixel| pixel[3] > 0);
    let columns = (0..image.width()).filter(|&x| (0..image.height()).any(|y| shows(x, y)));
    let rows = (0..image.height()).filter(|&y| (0..image.width()).any(|x| shows(x, y)));
    let (columns, rows): (Vec<_>, Vec<_>) = (columns.collect(), rows.collect());
    rows.iter().zip(rows.iter().rev()).all(|(&y, &below)| {
        columns
            .iter()
            .zip(columns.iter().rev())
            .all(|(&x, &beside)| {
                let pixel = image.pixel(x, y);
                pixel == image.pixel(beside, y) && pixel == image.pixel(x, below)
            })
    })
}

#[test]
fn round_marks_are_round_and_centered_at_every_scale_and_place() {
    for scale in [1.0, 1.1, 1.2, 1.25, 1.4, 1.5, 1.75, 2.0, 2.4] {
        for shift in 0..5_u8 {
            let mark = radio("", true).on_select(());
            let root = crate::widgets::container(mark)
                .padding(crate::widgets::Insets::all(3.0 + f32::from(shift)));
            let (mut ui, mut text) = ui::<()>(root.into());
            ui.resize(Size::new(40.0, 40.0), scale);
            let mut scene = Scene::new(scale);
            ui.paint(&mut scene, &mut text);
            let image = thornyui::software::render(&scene, 100, 100, rgba(0)).expect("rendered");
            assert!(is_symmetric(&image), "{scale}x, moved by {shift}");
        }
    }
}

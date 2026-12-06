//! Layout: stacks that shrink and wrap, mirroring, containers and measurement caching.
use crate::{
    Element, Size, Ui, WidgetExt, hstack,
    ui::{LayoutCx, PaintCx, Widget},
    vstack,
    widgets::{Align, button, container, multiline_text, text},
};
use std::{cell::Cell, rc::Rc};
use thornyui::{Bounds, Direction, TextSystem, Theme, ThemeOptions};

fn laid_out(root: Element<()>, width: f32, direction: Direction) -> Ui<()> {
    let mut ui = Ui::new(Theme::new(ThemeOptions {
        direction,
        ..ThemeOptions::default()
    }));
    let mut text = TextSystem::bundled_only();
    ui.resize(Size::new(width, 400.0), 1.0);
    ui.set_root(root);
    ui.layout(&mut text);
    ui
}

fn bounds(ui: &Ui<()>, name: &str) -> Bounds {
    ui.find_named(name)
        .unwrap_or_else(|| panic!("no element named {name}"))
        .1
}

const LONG: &str = "A paragraph long enough that it has to wrap onto several lines \
                    when it sits next to a button in a narrow window.";

#[test]
fn wrapping_text_in_a_row_wraps_instead_of_overflowing() {
    let row = hstack![
        button("Fixed").on_press(()).name("button"),
        multiline_text(LONG).name("text"),
    ]
    .name("row");
    let ui = laid_out(row, 240.0, Direction::LeftToRight);
    let (button, text) = (bounds(&ui, "button"), bounds(&ui, "text"));
    assert!(text.right() <= 240.0 + 0.01, "{text:?}");
    assert!(text.x >= button.right(), "{button:?} {text:?}");
    assert!(text.height > 40.0, "wrapped onto several lines: {text:?}");
    assert!(bounds(&ui, "row").height >= text.height);
}

#[test]
fn single_lines_shrink_and_buttons_keep_their_size() {
    let row = hstack![
        text(LONG).name("label"),
        button("Keep").on_press(()).name("button"),
    ];
    let ui = laid_out(row.into(), 200.0, Direction::LeftToRight);
    let (label, button) = (bounds(&ui, "label"), bounds(&ui, "button"));
    assert!(button.right() <= 200.0 + 0.01, "{button:?}");
    assert!(label.width < 200.0 - button.width, "{label:?}");
}

#[test]
fn horizontal_stacks_mirror_in_right_to_left_themes() {
    let row = || hstack![text("First").name("first"), text("Second").name("second")];
    let ltr = laid_out(row().into(), 300.0, Direction::LeftToRight);
    assert!(bounds(&ltr, "first").x < bounds(&ltr, "second").x);
    let rtl = laid_out(row().into(), 300.0, Direction::RightToLeft);
    let (first, second) = (bounds(&rtl, "first"), bounds(&rtl, "second"));
    assert!((first.right() - 300.0).abs() < 0.01, "{first:?}");
    assert!(second.right() <= first.x, "{first:?} {second:?}");
    let fixed = laid_out(row().mirror(false).into(), 300.0, Direction::RightToLeft);
    assert!(bounds(&fixed, "first").x < 1.0);
}

#[test]
fn containers_pad_limit_and_align_their_child() {
    let boxed = vstack![
        container(text("Hi").name("centered"))
            .width(100.0)
            .height(60.0)
            .center()
            .name("fixed"),
        container(text(LONG).name("limited"))
            .max_width(120.0)
            .padding(10.0)
            .name("max"),
        container(text("x"))
            .min_width(80.0)
            .min_height(30.0)
            .name("min"),
    ]
    .align(Align::Start);
    let ui = laid_out(boxed.into(), 400.0, Direction::LeftToRight);
    let fixed = bounds(&ui, "fixed");
    assert_eq!((fixed.width, fixed.height), (100.0, 60.0));
    let centered = bounds(&ui, "centered");
    let (cx, cy) = (
        centered.x + centered.width / 2.0,
        centered.y + centered.height / 2.0,
    );
    assert!((cx - (fixed.x + 50.0)).abs() < 0.6 && (cy - (fixed.y + 30.0)).abs() < 0.6);
    let max = bounds(&ui, "max");
    assert!(max.width <= 120.0 + 0.01, "{max:?}");
    let limited = bounds(&ui, "limited");
    assert!((limited.x - (max.x + 10.0)).abs() < 0.01 && limited.width <= 100.0 + 0.01);
    let min = bounds(&ui, "min");
    assert!(min.width >= 80.0 && min.height >= 30.0, "{min:?}");
}

/// A leaf that counts how often it is measured.
struct Counted(Rc<Cell<u32>>);

impl Widget<()> for Counted {
    fn measure(&mut self, _: &mut LayoutCx<'_>, available: Size) -> Size {
        self.0.set(self.0.get() + 1);
        Size::new(available.width.min(50.0), 20.0)
    }
    fn paint(&self, _: &mut PaintCx<'_>) {}
}

#[test]
fn deep_trees_measure_each_leaf_a_bounded_number_of_times() {
    let count = Rc::new(Cell::new(0));
    let mut tree: Element<()> = Counted(count.clone()).name("leaf");
    for depth in 0..24 {
        tree = if depth % 2 == 0 {
            hstack![tree, text("side")].into()
        } else {
            vstack![tree, text("below")].into()
        };
    }
    let _ui = laid_out(tree, 300.0, Direction::LeftToRight);
    assert!(
        count.get() <= 8,
        "the leaf was measured {} times",
        count.get()
    );
}

#[test]
fn virtual_lists_build_only_the_rows_in_view() {
    use crate::{Input, ScrollSource, ScrollUnit, widgets::virtual_list};
    let built = Rc::new(Cell::new(0_u32));
    let view = {
        let built = built.clone();
        move || -> Element<usize> {
            let built = built.clone();
            virtual_list(1_000_000, 20.0, move |index| {
                built.set(built.get() + 1);
                button(format!("Row {index}"))
                    .on_press(index)
                    .name(format!("row-{index}"))
            })
            .name("list")
        }
    };
    let mut ui = Ui::new(Theme::new(ThemeOptions::default()));
    let mut text = TextSystem::bundled_only();
    ui.resize(Size::new(300.0, 200.0), 1.0);
    ui.set_root(view());
    ui.layout(&mut text);
    assert!(built.get() < 60, "built {} rows", built.get());
    assert!(ui.find_named("row-0").is_some());
    assert!(ui.find_named("row-500").is_none());

    // Focus a row, rebuild the view, and the row keeps focus.
    assert!(ui.focus_named("row-3", &mut text));
    let focused = ui.focus();
    ui.set_root(view());
    ui.layout(&mut text);
    assert_eq!(ui.focus(), focused);

    // Scroll far down with the wheel: new rows appear and old ones go.
    ui.input(Input::PointerMoved { x: 100.0, y: 100.0 }, &mut text);
    let now = std::time::Instant::now();
    for step in 0..40_u32 {
        ui.input_at(
            Input::Scroll {
                delta_x: 0.0,
                delta_y: 10.0,
                unit: ScrollUnit::Lines,
                source: ScrollSource::Wheel,
                stop_x: false,
                stop_y: false,
                time_ms: step * 16,
            },
            now + std::time::Duration::from_millis(u64::from(step) * 16),
            &mut text,
        );
    }
    let later = now + std::time::Duration::from_secs(5);
    while ui.animate_at(later, &mut text) {}
    ui.layout(&mut text);
    assert!(ui.find_named("row-0").is_none(), "scrolled away");
    let shown = ui.named().len();
    assert!(shown < 60, "{shown} rows built after scrolling");
}

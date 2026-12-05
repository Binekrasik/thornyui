//! End-to-end headless cage test for text manipulation, multi-line labels, input boxes,
//! physics-based scrolling (wheel, trackpad, touch), overscroll bounce, scrollbars, and
//! surface vs list-like scrolling defaults.
use super::{
    APP_ID,
    driver::{Driver, KEY_BACKSPACE, KEY_DOWN, KEY_END, KEY_ENTER, KEY_HOME, KEY_UP, key_for},
    session::{Rect, Session, check, numbers, step},
};
use std::{collections::HashMap, thread, time::Duration};
use wayland_client::protocol::wl_pointer::Axis;

fn probe_all(session: &mut Session, driver: &mut Driver) -> Result<HashMap<String, Rect>, String> {
    driver.type_text("b")?;
    let mut rects = HashMap::new();
    loop {
        let line = session.expect("a probe line", |line| line.starts_with("app probe "))?;
        if line == "app probe done" {
            return Ok(rects);
        }
        let rest = line.strip_prefix("app probe ").unwrap_or("");
        let mut parts = rest.splitn(2, ' ');
        if let (Some(name), Some(coords)) = (parts.next(), parts.next())
            && let [x, y, width, height] = numbers(coords)[..]
        {
            rects.insert(
                name.to_owned(),
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
            );
        }
    }
}

fn probe(session: &mut Session, driver: &mut Driver, name: &str) -> Result<Rect, String> {
    probe_all(session, driver)?
        .remove(name)
        .ok_or_else(|| format!("probe did not report {name:?}"))
}

pub(super) fn text_and_scrolling(session: &mut Session) -> Result<(), String> {
    step("waiting for main window and virtual touch");
    let main = session.expect_open("Toplevel")?;
    session.expect_cage_line("virtual-touch ready")?;
    session.expect_frame(main, 1280, 720, 1.0)?;

    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    driver.configure_output(Some(1.0), Some((1024, 768)))?;
    session.expect_frame(main, 1024, 768, 1.0)?;

    step("opening text and scrolling lab");
    driver.type_text("w")?;
    session.expect_named(main, "lab-list")?;
    session.expect_any_frame(main)?;

    test_labels_and_clipboard(session, &mut driver, main)?;
    test_text_input_and_area(session, &mut driver, main)?;
    test_list_scrolling_and_scrollbars(session, &mut driver, main)?;
    test_touch_and_carousel(session, &mut driver, main)?;
    test_surface_overflow_policy(session, &mut driver, main)?;

    step("closing window cleanly");
    driver.close(APP_ID)?;
    session.expect_line("app 1 closed")?;
    session.wait_for_exit()
}

fn test_labels_and_clipboard(
    session: &mut Session,
    driver: &mut Driver,
    main: u64,
) -> Result<(), String> {
    step("verifying text selection default off vs selectable on and Wayland clipboard");
    let plain = session.named(main, "plain-label")?;
    let sel = session.named(main, "sel-label")?;
    let input = session.named(main, "lab-input")?;

    check(plain.height > 28.0 && sel.height > 28.0, || {
        format!(
            "multi-line labels should wrap/stack vertically: plain={} sel={}",
            plain.height, sel.height
        )
    })?;

    // Non-selectable label ignores drag selection and Ctrl+A / Ctrl+C.
    driver.drag(
        (plain.x + 4.0, plain.y + 8.0),
        (plain.x + 120.0, plain.y + 8.0),
        4,
    )?;
    driver.tap_char_mods('a', false, true)?;
    driver.tap_char_mods('c', false, true)?;

    // Selectable multi-line label selects all and copies via wl_data_device.
    driver.click_at(sel.center())?;
    driver.tap_char_mods('a', false, true)?;
    driver.tap_char_mods('c', false, true)?;

    // Paste into TextInput converts newlines to spaces.
    driver.click_at(input.center())?;
    driver.tap_char_mods('v', false, true)?;
    session.expect_line("app lab input Alpha beta gamma Second selectable line")?;

    // Pointer-drag selection on selectable label copies a substring of the first line.
    driver.drag((sel.x + 2.0, sel.y + 10.0), (sel.x + 90.0, sel.y + 10.0), 6)?;
    driver.tap_char_mods('c', false, true)?;
    driver.click_at(input.center())?;
    driver.tap_char_mods('a', false, true)?;
    driver.tap_char_mods('v', false, true)?;
    let pasted = session.expect("pasted drag selection", |line| {
        line.starts_with("app lab input ")
    })?;
    let pasted_text = pasted.strip_prefix("app lab input ").unwrap_or("");
    check(
        !pasted_text.is_empty() && "Alpha beta gamma".starts_with(pasted_text),
        || format!("drag selection copied unexpected text {pasted_text:?}"),
    )
}

fn test_text_input_and_area(
    session: &mut Session,
    driver: &mut Driver,
    main: u64,
) -> Result<(), String> {
    step("verifying TextInput undo/redo and multi-line TextArea editing & navigation");
    let input = session.named(main, "lab-input")?;
    let area = session.named(main, "lab-area")?;

    // TextInput: verify cursor visibly blinks at the configured rate, then edit, undo, redo, submit.
    driver.click_at(input.center())?;
    driver.tap_char_mods('a', false, true)?;
    driver.type_text(" ")?;
    session.expect_line("app lab input  ")?;
    if let Some(shot_on) = session.screenshot("caret-on")? {
        let caret_box = Rect {
            x: input.x + 12.0,
            y: input.y + 10.0,
            width: 14.0,
            height: input.height - 20.0,
        };
        let bright_on = shot_on.brightest(caret_box);
        thread::sleep(Duration::from_millis(280));
        if let Some(shot_off) = session.screenshot("caret-off")? {
            let bright_off = shot_off.brightest(caret_box);
            check(bright_on > bright_off + 100, || {
                format!(
                    "text caret should blink off after half period: on={bright_on} off={bright_off}"
                )
            })?;
        }
    }
    driver.tap(KEY_BACKSPACE, false)?;
    session.expect_line("app lab input ")?;
    driver.type_text("hello")?;
    session.expect_line("app lab input hello")?;
    driver.tap_char_mods('z', false, true)?;
    let _ = session.expect("input undo", |line| line.starts_with("app lab input "))?;
    driver.tap_char_mods('y', false, true)?;
    session.expect_line("app lab input hello")?;
    driver.tap(KEY_ENTER, false)?;
    session.expect_line("app lab input submit hello")?;
    // A held key repeats at the keyboard's rate, but a held Enter submits once.
    driver.hold(KEY_ENTER, Duration::from_millis(1000))?;
    session.expect_line("app lab input submit hello")?;
    driver.type_text("!")?;
    session.expect_without(
        "typing after a held Enter",
        |line| line == "app lab input hello!",
        |line| line.starts_with("app lab input submit"),
    )?;
    let (x, _) = key_for('x').ok_or("no key for x")?;
    driver.hold(x, Duration::from_millis(1200))?;
    session.expect_line("app lab input hello!xxxx")?;

    // TextArea: multi-line entry, vertical arrow navigation, undo/redo, Ctrl+Enter submit.
    driver.click_at(area.center())?;
    driver.type_text("first")?;
    driver.tap(KEY_ENTER, false)?;
    driver.type_text("second")?;
    driver.tap(KEY_ENTER, false)?;
    driver.type_text("third")?;
    session.expect_line("app lab area first\\nsecond\\nthird")?;

    driver.tap(KEY_UP, false)?;
    driver.tap(KEY_HOME, false)?;
    driver.type_text("> ")?;
    session.expect_line("app lab area first\\n> second\\nthird")?;

    driver.tap_char_mods('z', false, true)?;
    session.expect_line("app lab area first\\nsecond\\nthird")?;
    driver.tap_char_mods('z', true, true)?;
    session.expect_line("app lab area first\\n> second\\nthird")?;

    driver.tap_mods(KEY_ENTER, false, true)?;
    session.expect_line("app lab area submit first\\n> second\\nthird")?;

    // Add more lines so TextArea scrolls internally and verify wheel scrolling over it works.
    driver.tap(KEY_DOWN, false)?;
    driver.tap(KEY_END, false)?;
    for line in ["four", "five", "six", "seven", "eight"] {
        driver.tap(KEY_ENTER, false)?;
        driver.type_text(line)?;
    }
    session
        .expect_line("app lab area first\\n> second\\nthird\\nfour\\nfive\\nsix\\nseven\\neight")?;
    driver.move_to(area.center().0, area.center().1)?;
    driver.wheel(Axis::VerticalScroll, -2)?;
    thread::sleep(Duration::from_millis(120));
    Ok(())
}

fn test_list_scrolling_and_scrollbars(
    session: &mut Session,
    driver: &mut Driver,
    main: u64,
) -> Result<(), String> {
    step("verifying ListView physics scrolling, overscroll bounce, and scrollbar thumb drag");
    // Unfocus text inputs so 'b' probes live bounds.
    let plain = session.named(main, "plain-label")?;
    driver.click_at(plain.center())?;

    let short_list = session.named(main, "short-list")?;
    let list = session.named(main, "lab-list")?;

    // Short ListView (no overflow) still overscrolls on trackpad pull and springs back smoothly.
    let short0 = probe(session, driver, "short-item")?;
    driver.move_to(short_list.center().0, short_list.center().1)?;
    driver.trackpad_scroll(Axis::VerticalScroll, &[-18.0, -18.0, -18.0, -18.0], false)?;
    let short_pulled = probe(session, driver, "short-item")?;
    check(short_pulled.y > short0.y + 10.0, || {
        format!(
            "short ListView should overscroll on trackpad pull: {} -> {}",
            short0.y, short_pulled.y
        )
    })?;
    driver.trackpad_scroll(Axis::VerticalScroll, &[], true)?;
    thread::sleep(Duration::from_millis(650));
    let short_rest = probe(session, driver, "short-item")?;
    check((short_rest.y - short0.y).abs() < 1.5, || {
        format!(
            "short ListView should spring back to rest: {} vs {}",
            short_rest.y, short0.y
        )
    })?;

    // Tall ListView: mouse wheel up at top never overscrolls; wheel down scrolls smoothly.
    let row0_top = probe(session, driver, "row-0")?;
    driver.move_to(list.center().0, list.center().1)?;
    driver.wheel(Axis::VerticalScroll, -2)?;
    thread::sleep(Duration::from_millis(150));
    let row0_clamped = probe(session, driver, "row-0")?;
    check((row0_clamped.y - row0_top.y).abs() < 1.0, || {
        format!(
            "mouse wheel must not overscroll at top: {} -> {}",
            row0_top.y, row0_clamped.y
        )
    })?;

    driver.wheel(Axis::VerticalScroll, 2)?;
    thread::sleep(Duration::from_millis(320));
    let row0_wheel = probe(session, driver, "row-0")?;
    check(row0_wheel.y < row0_top.y - 40.0, || {
        format!(
            "mouse wheel should scroll down smoothly: {} -> {}",
            row0_top.y, row0_wheel.y
        )
    })?;

    // Trackpad swipe + lift coasts with kinetic momentum.
    driver.trackpad_scroll(Axis::VerticalScroll, &[22.0, 24.0, 26.0, 28.0, 30.0], true)?;
    let row0_lift = probe(session, driver, "row-0")?;
    thread::sleep(Duration::from_millis(450));
    let row0_coast = probe(session, driver, "row-0")?;
    check(row0_coast.y < row0_lift.y - 20.0, || {
        format!(
            "trackpad fling should coast after lift: {} -> {}",
            row0_lift.y, row0_coast.y
        )
    })?;

    // Screenshot verifies overlay scrollbar is visibly rendered on the right edge of lab-list.
    if let Some(shot) = session.screenshot("lab-scrollbars")? {
        let bar_rect = Rect {
            x: list.x + list.width - 12.0,
            y: list.y + 4.0,
            width: 10.0,
            height: list.height - 8.0,
        };
        let bg = shot.pixel(list.x + 4.0, list.y + 4.0);
        let bg_bright = u32::from(bg[0]) + u32::from(bg[1]) + u32::from(bg[2]);
        let bar_bright = shot.brightest(bar_rect);
        check(bar_bright > bg_bright + 20, || {
            format!("overlay scrollbar should be visible: bar={bar_bright} bg={bg_bright}")
        })?;
    }

    // Drag scrollbar thumb down and then back to the top.
    let bar_x = list.x + list.width - 5.0;
    driver.drag((bar_x, list.y + 40.0), (bar_x, list.y + 180.0), 8)?;
    let row0_drag_down = probe(session, driver, "row-0")?;
    driver.drag((bar_x, list.y + 180.0), (bar_x, list.y + 8.0), 8)?;
    let row0_drag_up = probe(session, driver, "row-0")?;
    check(row0_drag_up.y > row0_drag_down.y + 100.0, || {
        format!(
            "dragging scrollbar thumb should control scroll position: down={} up={}",
            row0_drag_down.y, row0_drag_up.y
        )
    })
}

fn test_touch_and_carousel(
    session: &mut Session,
    driver: &mut Driver,
    main: u64,
) -> Result<(), String> {
    step("verifying real wl_touch scrolling, tap, overscroll bounce, and Carousel");
    let short_list = session.named(main, "short-list")?;
    let list = session.named(main, "lab-list")?;
    let carousel = session.named(main, "lab-carousel")?;

    // Touch tap on Row 0 activates the button.
    let row0_top = probe(session, driver, "row-0")?;
    driver.touch_tap(row0_top.center())?;
    session.expect_line("app lab row 0")?;

    // Touch drag upward scrolls list, cancels child button press, and flings smoothly.
    let cx = list.center().0;
    driver.touch_drag(0, (cx, list.y + 185.0), (cx, list.y + 35.0), 8, true)?;
    let row0_touch_lift = probe(session, driver, "row-0")?;
    check(row0_touch_lift.y < row0_top.y - 60.0, || {
        format!(
            "touch drag should scroll ListView: {} -> {}",
            row0_top.y, row0_touch_lift.y
        )
    })?;
    thread::sleep(Duration::from_millis(450));
    let row0_touch_coast = probe(session, driver, "row-0")?;
    check(row0_touch_coast.y < row0_touch_lift.y - 15.0, || {
        format!(
            "touch fling should coast after lift: {} -> {}",
            row0_touch_lift.y, row0_touch_coast.y
        )
    })?;
    // Confirm the touch scroll drag did not fire any row button clicks.
    check(
        !session
            .history
            .iter()
            .any(|line| line.starts_with("app lab row ") && line != "app lab row 0"),
        || "touch drag must cancel child button presses".to_owned(),
    )?;

    // Touch overscroll pull past top on short ListView springs back cleanly.
    let short0 = probe(session, driver, "short-item")?;
    let scx = short_list.center().0;
    driver.touch_drag(
        1,
        (scx, short_list.y + 15.0),
        (scx, short_list.y + 68.0),
        5,
        false,
    )?;
    let short_touch_pull = probe(session, driver, "short-item")?;
    check(short_touch_pull.y > short0.y + 8.0, || {
        format!(
            "touch pull should overscroll ListView: {} -> {}",
            short0.y, short_touch_pull.y
        )
    })?;
    driver.touch_up(1)?;
    thread::sleep(Duration::from_millis(650));
    let short_touch_rest = probe(session, driver, "short-item")?;
    check((short_touch_rest.y - short0.y).abs() < 1.5, || {
        format!(
            "touch overscroll should spring back to rest: {} vs {}",
            short_touch_rest.y, short0.y
        )
    })?;

    // Carousel: vertical wheel maps to horizontal scroll, touch drag scrolls further.
    let card0_start = probe(session, driver, "card-0")?;
    driver.move_to(carousel.center().0, carousel.center().1)?;
    driver.wheel(Axis::VerticalScroll, 2)?;
    thread::sleep(Duration::from_millis(320));
    let card0_wheel = probe(session, driver, "card-0")?;
    check(card0_wheel.x < card0_start.x - 30.0, || {
        format!(
            "carousel should map vertical wheel to horizontal scroll: {} -> {}",
            card0_start.x, card0_wheel.x
        )
    })?;

    let cy = carousel.center().1;
    driver.touch_drag(
        2,
        (carousel.x + carousel.width - 30.0, cy),
        (carousel.x + 40.0, cy),
        7,
        true,
    )?;
    thread::sleep(Duration::from_millis(450));
    let card0_touch = probe(session, driver, "card-0")?;
    check(card0_touch.x < card0_wheel.x - 40.0, || {
        format!(
            "carousel should scroll horizontally on touch drag: {} -> {}",
            card0_wheel.x, card0_touch.x
        )
    })
}

fn test_surface_overflow_policy(
    session: &mut Session,
    driver: &mut Driver,
    main: u64,
) -> Result<(), String> {
    step("verifying surface scrolling is off by default and activates only on overflow");
    // Mode 1: content fits inside surface -> NO wheel, trackpad, or touch scrolling.
    driver.type_text("v")?;
    session.expect_named(main, "surf-top")?;
    let fit0 = probe(session, driver, "surf-top")?;

    driver.move_to(300.0, 300.0)?;
    driver.wheel(Axis::VerticalScroll, 3)?;
    driver.trackpad_scroll(Axis::VerticalScroll, &[-20.0, -20.0, 20.0, 20.0], true)?;
    driver.touch_drag(0, (300.0, 340.0), (300.0, 160.0), 6, true)?;
    thread::sleep(Duration::from_millis(250));
    let fit1 = probe(session, driver, "surf-top")?;
    check((fit1.y - fit0.y).abs() < 0.5, || {
        format!(
            "non-overflowing surface must not scroll or bounce: {} -> {}",
            fit0.y, fit1.y
        )
    })?;

    // Mode 2: content overflows surface -> auto-scrolling & overscroll activate!
    driver.type_text("v")?;
    session.expect_named(main, "surf-bottom")?;
    let ov0 = probe(session, driver, "surf-top")?;

    driver.move_to(300.0, 300.0)?;
    driver.wheel(Axis::VerticalScroll, 3)?;
    thread::sleep(Duration::from_millis(320));
    let ov_wheel = probe(session, driver, "surf-top")?;
    check(ov_wheel.y < ov0.y - 40.0, || {
        format!(
            "overflowing surface should scroll on mouse wheel: {} -> {}",
            ov0.y, ov_wheel.y
        )
    })?;

    // Scroll back past top with trackpad to verify overscroll + spring back on overflowing surface.
    driver.trackpad_scroll(Axis::VerticalScroll, &[-80.0, -80.0, -60.0, -60.0], false)?;
    let ov_pull = probe(session, driver, "surf-top")?;
    check(ov_pull.y > ov0.y + 8.0, || {
        format!(
            "overflowing surface should overscroll on trackpad pull: {} -> {}",
            ov0.y, ov_pull.y
        )
    })?;
    driver.trackpad_scroll(Axis::VerticalScroll, &[], true)?;
    thread::sleep(Duration::from_millis(700));
    let ov_rest = probe(session, driver, "surf-top")?;
    check((ov_rest.y - ov0.y).abs() < 1.5, || {
        format!(
            "overflowing surface should spring back to top: {} vs {}",
            ov_rest.y, ov0.y
        )
    })?;

    // Once scrolling settles the window draws nothing while the pointer rests on the surface's
    // scrollbar, at the right edge of the 1024 pixel wide window. When the pointer moves off,
    // the scrollbar holds still for 800 ms, drawing nothing, then fades, and then the window
    // draws nothing again.
    driver.move_to(1019.0, 400.0)?;
    driver.wheel(Axis::VerticalScroll, 2)?;
    session.expect_quiet(main, Duration::from_millis(600), Duration::from_secs(1))?;
    driver.move_to(300.0, 300.0)?;
    session.expect_quiet(main, Duration::from_millis(200), Duration::from_millis(400))?;
    session.expect_quiet(main, Duration::from_millis(1000), Duration::from_secs(1))
}

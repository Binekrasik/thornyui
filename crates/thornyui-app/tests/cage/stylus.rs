//! A pen on the patched cage's virtual tablet: hovering and its cursors, taps, dragging lists and
//! scrollbars, palm rejection, barrel buttons and title bar drags, next to a mouse drag that must
//! not scroll.
use super::{
    APP_ID,
    driver::Driver,
    session::{Rect, Session, check, numbers, step},
};
use std::{thread, time::Duration};

/// The probe report of `name`, which the child sends when `b` is typed.
fn probe(session: &mut Session, driver: &mut Driver, name: &str) -> Result<Rect, String> {
    driver.type_text("b")?;
    let mut found = None;
    loop {
        let line = session.expect("a probe line", |line| line.starts_with("app probe "))?;
        if line == "app probe done" {
            return found.ok_or_else(|| format!("probe did not report {name:?}"));
        }
        let rest = line.strip_prefix("app probe ").unwrap_or("");
        if let Some(coords) = rest.strip_prefix(name).and_then(|r| r.strip_prefix(' '))
            && let [x, y, width, height] = numbers(coords)[..]
        {
            found = Some(Rect {
                x,
                y,
                width,
                height,
            });
        }
    }
}

/// Whether the child reported a click on any lab row other than those in `expected`.
fn clicked_rows_except(session: &Session, expected: &[u32]) -> Vec<String> {
    session
        .history
        .iter()
        .filter(|line| {
            line.strip_prefix("app lab row ")
                .and_then(|row| row.parse::<u32>().ok())
                .is_some_and(|row| !expected.contains(&row))
        })
        .cloned()
        .collect()
}

pub(super) fn stylus(session: &mut Session) -> Result<(), String> {
    step("waiting for main window and virtual tablet");
    let main = session.expect_open("Toplevel")?;
    session.expect_cage_line("virtual-tablet ready")?;
    session.expect_frame(main, 1280, 720, 1.0)?;
    check(session.reported("tablet true, cursor shape true"), || {
        "the runtime should bind the tablet and cursor shape protocols".to_owned()
    })?;

    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    driver.configure_output(Some(1.0), Some((1024, 768)))?;
    session.expect_frame(main, 1024, 768, 1.0)?;

    step("opening text and scrolling lab");
    driver.type_text("w")?;
    session.expect_named(main, "lab-list")?;
    session.expect_any_frame(main)?;

    hover_and_tap(session, &mut driver, main)?;
    drag_scrolling(session, &mut driver, main)?;
    palm_rejection(session, &mut driver, main)?;
    title_bar(session, &mut driver, main)?;

    step("closing window cleanly");
    driver.close(APP_ID)?;
    session.expect_line("app 1 closed")?;
    session.wait_for_exit()
}

fn hover_and_tap(session: &mut Session, driver: &mut Driver, main: u64) -> Result<(), String> {
    step("a hovering pen gets the cursor of the widget under it");
    let input = session.named(main, "lab-input")?;
    let row0 = session.named(main, "row-0")?;
    driver.pen_move(input.center())?;
    session.expect_cage_line("tablet-cursor text")?;
    driver.pen_move(row0.center())?;
    session.expect_cage_line("tablet-cursor default")?;
    check(clicked_rows_except(session, &[]).is_empty(), || {
        "hovering must not click".to_owned()
    })?;

    step("a pen tap clicks a button and focuses a text field");
    driver.pen_tap(row0.center())?;
    session.expect_line("app lab row 0")?;
    driver.pen_tap(input.center())?;
    driver.type_text("p")?;
    session.expect_line("app lab input p")?;
    // Unfocus the field so that typing `b` asks for probes again.
    driver.pen_tap(session.named(main, "plain-label")?.center())?;
    Ok(())
}

fn drag_scrolling(session: &mut Session, driver: &mut Driver, main: u64) -> Result<(), String> {
    step("dragging the pen over a list scrolls it and lets it coast");
    let list = session.named(main, "lab-list")?;
    let row0_top = probe(session, driver, "row-0")?;
    let cx = list.center().0;
    driver.pen_drag((cx, list.y + 185.0), (cx, list.y + 35.0), 8, true)?;
    let row0_lift = probe(session, driver, "row-0")?;
    check(row0_lift.y < row0_top.y - 60.0, || {
        format!(
            "a pen drag should scroll the list: {} -> {}",
            row0_top.y, row0_lift.y
        )
    })?;
    thread::sleep(Duration::from_millis(450));
    let row0_coast = probe(session, driver, "row-0")?;
    check(row0_coast.y < row0_lift.y - 15.0, || {
        format!(
            "a pen fling should coast after the lift: {} -> {}",
            row0_lift.y, row0_coast.y
        )
    })?;
    let stray = clicked_rows_except(session, &[0]);
    check(stray.is_empty(), || {
        format!("a pen drag must not click the rows it crosses: {stray:?}")
    })?;

    step("dragging the mouse over the same list does not scroll it");
    // A fling at the maximum velocity coasts for about 1.85 s before it drops below the stop
    // velocity, so wait out the rest of it.
    thread::sleep(Duration::from_millis(1600));
    let row0_rest = probe(session, driver, "row-0")?;
    driver.drag((cx, list.y + 185.0), (cx, list.y + 35.0), 8)?;
    thread::sleep(Duration::from_millis(300));
    let row0_mouse = probe(session, driver, "row-0")?;
    check((row0_mouse.y - row0_rest.y).abs() < 1.0, || {
        format!(
            "a mouse drag must leave the content in place: {} -> {}",
            row0_rest.y, row0_mouse.y
        )
    })?;
    let stray = clicked_rows_except(session, &[0]);
    check(stray.is_empty(), || {
        format!("a mouse drag released over another row must not click: {stray:?}")
    })?;

    step("dragging the scrollbar thumb with the pen moves the thumb, not the content");
    let bar_x = list.x + list.width - 5.0;
    driver.pen_drag((bar_x, list.y + 40.0), (bar_x, list.y + 180.0), 8, true)?;
    let row0_down = probe(session, driver, "row-0")?;
    driver.pen_drag((bar_x, list.y + 180.0), (bar_x, list.y + 8.0), 8, true)?;
    thread::sleep(Duration::from_millis(300));
    let row0_up = probe(session, driver, "row-0")?;
    check(row0_up.y > row0_down.y + 100.0, || {
        format!(
            "the pen should control the scrollbar thumb: down={} up={}",
            row0_down.y, row0_up.y
        )
    })?;
    check((row0_up.y - row0_top.y).abs() < 1.5, || {
        format!(
            "dragging the thumb to the top should show the first row again: {} vs {}",
            row0_up.y, row0_top.y
        )
    })
}

fn palm_rejection(session: &mut Session, driver: &mut Driver, main: u64) -> Result<(), String> {
    step("touches are ignored while the pen is in range");
    let row0 = probe(session, driver, "row-0")?;
    let row_step = session.named(main, "row-1")?.y - session.named(main, "row-0")?.y;
    let row = |index: f64| (row0.center().0, row0.center().1 + row_step * index);
    driver.pen_move(session.named(main, "plain-label")?.center())?;
    thread::sleep(Duration::from_millis(50));
    driver.touch_tap(row(1.0))?;
    thread::sleep(Duration::from_millis(100));

    step("touches work again once the pen leaves");
    driver.pen_out()?;
    thread::sleep(Duration::from_millis(50));
    driver.touch_tap(row(2.0))?;
    session.expect_line("app lab row 2")?;
    let stray = clicked_rows_except(session, &[0, 2]);
    check(stray.is_empty(), || {
        format!("a palm on the screen while the pen hovers must not click: {stray:?}")
    })
}

fn title_bar(session: &mut Session, driver: &mut Driver, main: u64) -> Result<(), String> {
    step("the barrel button opens the window menu from the title bar");
    let bar = session.named(main, "title-bar")?;
    let title = session.named(main, "title-bar.title")?;
    let grab = (title.x + title.width + 60.0, bar.y + bar.height / 2.0);
    driver.pen_move(grab)?;
    driver.pen_barrel(true)?;
    driver.pen_barrel(false)?;
    session.expect_action(main, "ShowMenu")?;

    step("putting the tip down on the title bar moves the window");
    thread::sleep(Duration::from_millis(600));
    driver.pen_drag(grab, (grab.0 + 40.0, grab.1 + 10.0), 3, true)?;
    session.expect_action(main, "Drag")?;
    driver.pen_out()
}

//! Layer surfaces and window icons, which need the patched cage `build.sh` makes: a panel that
//! moves between edges and changes its exclusive zone, a popup menu on the panel, an overlay
//! that takes the keyboard, and icons that change at runtime.
use super::{
    APP_ID, SECOND_APP_ID,
    child::{BLUE, PANEL_FILL, RED},
    driver::{self, Driver},
    session::{Rect, Session, check, near, rgb, same, step},
};

/// The `%08x` ARGB form cage prints for an opaque straight RGBA color.
fn argb([r, g, b, a]: [u8; 4]) -> String {
    format!("{a:02x}{r:02x}{g:02x}{b:02x}")
}

/// Waits for cage to place the layer surface `namespace` at `(x, y, width, height)`. Cage may
/// report steps on the way, such as a new position before the buffer of the new size arrives.
fn expect_layer_at(
    session: &mut Session,
    namespace: &str,
    (x, y, width, height): (u32, u32, u32, u32),
) -> Result<Rect, String> {
    session.expect_cage_line(&format!("layer {namespace} at {x} {y} {width} {height}"))?;
    Ok(Rect {
        x: f64::from(x),
        y: f64::from(y),
        width: f64::from(width),
        height: f64::from(height),
    })
}

/// Opens the panel's menu with the panel at `panel`, chooses Run and checks the menu closes.
/// `above` says whether the menu should open above the button.
fn run_from_panel(
    session: &mut Session,
    driver: &mut Driver,
    panel_window: u64,
    panel: Rect,
    above: bool,
) -> Result<(), String> {
    let launch = session.named(panel_window, "panel-launch")?;
    driver.click_at(launch.offset((panel.x, panel.y)).center())?;
    let menu = session.expect_open("Popup")?;
    let numbers = session.expect_numbers(&format!(
        "log thornyui_app::runtime::windows window {menu} popup at "
    ))?;
    let [x, y, width, height] = numbers[..] else {
        return Err(format!("unreadable popup report {numbers:?}"));
    };
    let want_y = if above {
        launch.y - 60.0
    } else {
        launch.y + launch.height
    };
    check(
        same(x, launch.x) && same(y, want_y) && same(width, 160.0) && same(height, 60.0),
        || format!("the panel menu is at {numbers:?}, next to {launch:?}"),
    )?;
    let run = session.expect_named(menu, "panel-run")?;
    session.expect_any_frame(menu)?;
    driver.click_at(run.offset((panel.x + x, panel.y + y)).center())?;
    session.expect_line("app panel run")?;
    session.expect_line(&format!("app {menu} closed"))
}

#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
pub(super) fn layers(session: &mut Session) -> Result<(), String> {
    step("the main window maps with its icon");
    session.expect_line("app 1 resized 1280 720")?;
    session.expect_frame(1, 1280, 720, 1.0)?;
    let red = argb(RED);
    let icon = session.expect_cage("the main window's icon", |line| {
        line.starts_with(&format!("icon {APP_ID} "))
    })?;
    check(
        icon.contains("name=-")
            && icon.contains(&format!("32x32@1:{red}"))
            && icon.contains(&format!("64x64@1:{red}")),
        || format!("cage got the icon {icon:?}"),
    )?;
    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    session.expect_line("app 1 focused true")?;

    step("the app changes the window's icon");
    driver.type_text("i")?;
    let blue = argb(BLUE);
    let icon = session.expect_cage("the new icon", |line| {
        line.starts_with(&format!("icon {APP_ID} "))
    })?;
    check(
        icon.contains("name=thornyui-test") && icon.contains(&format!("32x32@1:{blue}")),
        || format!("cage got the icon {icon:?}"),
    )?;

    step("each window has its own icon");
    driver.type_text("n")?;
    let second = session.expect_open("Toplevel")?;
    let icon = session.expect_cage("the second window's icon", |line| {
        line.starts_with(&format!("icon {SECOND_APP_ID} "))
    })?;
    check(icon.contains("name=utilities-terminal"), || {
        format!("cage got the icon {icon:?}")
    })?;
    session.expect_line(&format!("app {second} focused true"))?;
    driver.close(SECOND_APP_ID)?;
    session.expect_line(&format!("app {second} closed"))?;
    session.expect_line("app 1 focused true")?;

    step("a panel on the top edge pushes the main window down");
    driver.type_text("p")?;
    let panel_window = session.expect_open("Layer")?;
    session.expect_line(&format!("app {panel_window} resized 1280 40"))?;
    session.expect_named(panel_window, "panel-launch")?;
    session.expect_frame(panel_window, 1280, 40, 1.0)?;
    let panel = expect_layer_at(session, "panel", (0, 0, 1280, 40))?;
    session.expect_line("app 1 resized 1280 680")?;
    session.expect_frame(1, 1280, 680, 1.0)?;
    if let Some(shot) = session.screenshot("panel")? {
        shot.expect("the panel", (1270.0, 20.0), rgb(PANEL_FILL), 3)?;
        shot.expect(
            "the main window below the panel",
            (1270.0, 50.0),
            super::decorations::BACKGROUND,
            2,
        )?;
    }
    let increment = session.named(1, "increment")?;
    driver.click_at(increment.offset((0.0, 40.0)).center())?;
    session.expect_line("app count 1")?;

    step("a popup menu opens from the panel");
    run_from_panel(session, &mut driver, panel_window, panel, false)?;

    step("the panel moves to the bottom edge");
    driver.type_text("m")?;
    session.expect_action(panel_window, "SetAnchor")?;
    let panel = expect_layer_at(session, "panel", (0, 680, 1280, 40))?;
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 2")?;
    run_from_panel(session, &mut driver, panel_window, panel, true)?;

    step("a taller panel reserves more space");
    driver.type_text("h")?;
    session.expect_action(panel_window, "SetSize")?;
    session.expect_action(panel_window, "SetExclusiveZone(60)")?;
    expect_layer_at(session, "panel", (0, 660, 1280, 60))?;
    session.expect_line(&format!("app {panel_window} resized 1280 60"))?;
    session.expect_line("app 1 resized 1280 660")?;

    step("an overlay takes the keyboard until it closes");
    driver.type_text("o")?;
    let overlay = session.expect_open("Layer")?;
    let input = session.expect_named(overlay, "overlay-input")?;
    session.expect_frame(overlay, 360, 120, 1.0)?;
    // Unanchored surfaces center in the area the panel leaves.
    let area = expect_layer_at(session, "overlay", (460, 270, 360, 120))?;
    session.expect_cage_line("layer overlay focused")?;
    session.expect_line("app 1 focused false")?;
    session.expect_line(&format!("app {overlay} focused true"))?;
    if let Some(shot) = session.screenshot("overlay")? {
        // The overlay is transparent where it draws nothing, so the main window shows through
        // instead of the overlay theme's fill.
        shot.expect(
            "the overlay's empty corner",
            (area.x + area.width - 3.0, area.y + 3.0),
            super::decorations::BACKGROUND,
            2,
        )?;
        let field = input.offset((area.x, area.y));
        let pixel = shot.pixel(field.x + 4.0, field.y + field.height / 2.0);
        check(!near(pixel, super::decorations::BACKGROUND, 2), || {
            format!("the overlay's text field is missing: {pixel:?}")
        })?;
    }
    driver.click_at(input.offset((area.x, area.y)).center())?;
    driver.type_text("hi")?;
    session.expect_line("app overlay text hi")?;
    driver.tap(driver::KEY_ENTER, false)?;
    session.expect_line("app overlay submit hi")?;
    session.expect_line(&format!("app {overlay} closed"))?;
    session.expect_cage_line("layer overlay unmapped")?;
    session.expect_line("app 1 focused true")?;
    driver.type_text("q")?;
    session.expect_line("app key 1 Character(\"q\")")?;

    step("closing the panel gives the space back");
    driver.type_text("k")?;
    session.expect_line(&format!("app {panel_window} closed"))?;
    session.expect_cage_line("layer panel unmapped")?;
    session.expect_line("app 1 resized 1280 720")?;
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 3")?;

    step("the compositor closes the main window");
    driver.close(APP_ID)?;
    session.expect_line("app 1 closed")?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

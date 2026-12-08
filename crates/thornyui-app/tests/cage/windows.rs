//! Several windows of one app: popup menus with submenus, a second toplevel with its own
//! title, icon and theme, and a dialog. Runs on stock cage.
use super::{
    APP_ID, DIALOG_APP_ID, SECOND_APP_ID, TITLE,
    child::{MENU_FILL, SECOND_ACCENT, SECOND_FILL},
    decorations::BACKGROUND,
    driver::{self, Driver},
    session::{Rect, Session, brightness, check, rgb, same, step},
};

/// The menu's logical size, as the app asks for it.
const MENU: (f64, f64) = (200.0, 120.0);

/// Waits for the popup `window` to be placed, checks its size and returns its position
/// relative to its parent.
fn expect_popup(
    session: &mut Session,
    window: u64,
    size: (f64, f64),
) -> Result<(f64, f64), String> {
    let numbers = session.expect_numbers(&format!(
        "log thornyui_app::runtime::windows window {window} popup at "
    ))?;
    let [x, y, width, height] = numbers[..] else {
        return Err(format!("unreadable popup report {numbers:?}"));
    };
    check(same(width, size.0) && same(height, size.1), || {
        format!(
            "popup {window} is {width}x{height}, not {}x{}",
            size.0, size.1
        )
    })?;
    session.expect_line(&format!("app {window} moved {x} {y}"))?;
    Ok((x, y))
}

/// Clicks the main window's menu button and waits for the menu. Returns the menu's id and
/// position.
fn open_menu(session: &mut Session, driver: &mut Driver) -> Result<(u64, (f64, f64)), String> {
    let button = session.named(1, "menu")?;
    driver.click_at(button.center())?;
    let menu = session.expect_open("Popup")?;
    let position = expect_popup(session, menu, MENU)?;
    session.expect_named(menu, "item-more")?;
    session.expect_frame(menu, 200, 120, 1.0)?;
    Ok((menu, position))
}

#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
pub(super) fn windows(session: &mut Session) -> Result<(), String> {
    step("the main window maps");
    session.expect_line("app 1 resized 1280 720")?;
    session.expect_frame(1, 1280, 720, 1.0)?;
    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    session.expect_line("app 1 focused true")?;

    step("a menu opens below the button that opened it");
    let button = session.named(1, "menu")?;
    let (menu, position) = open_menu(session, &mut driver)?;
    check(
        same(position.0, button.x) && same(position.1, button.y + button.height),
        || format!("the menu is at {position:?}, not below the button at {button:?}"),
    )?;
    if let Some(shot) = session.screenshot("menu")? {
        shot.expect(
            "the menu's background",
            (position.0 + 3.0, position.1 + MENU.1 - 3.0),
            rgb(MENU_FILL),
            3,
        )?;
        shot.expect(
            "the main window around the menu",
            (position.0 + MENU.0 + 20.0, position.1 + MENU.1 - 3.0),
            BACKGROUND,
            2,
        )?;
    }

    step("a submenu opens beside the item that opened it");
    let more = session.named(menu, "item-more")?;
    driver.click_at(more.offset(position).center())?;
    let submenu = session.expect_open("Popup")?;
    let relative = expect_popup(session, submenu, (160.0, 60.0))?;
    check(
        same(relative.0, more.x + more.width) && same(relative.1, more.y),
        || format!("the submenu is at {relative:?}, not beside {more:?}"),
    )?;
    let deep = session.expect_named(submenu, "item-deep")?;
    session.expect_frame(submenu, 160, 60, 1.0)?;
    let submenu_origin = (position.0 + relative.0, position.1 + relative.1);

    step("choosing a submenu item closes the whole menu, deepest first");
    driver.click_at(deep.offset(submenu_origin).center())?;
    session.expect_line("app menu Deep")?;
    session.expect_line(&format!("app {submenu} closed"))?;
    session.expect_line(&format!("app {menu} closed"))?;

    step("Escape closes a menu");
    let (menu, _) = open_menu(session, &mut driver)?;
    driver.tap(driver::KEY_ESC, false)?;
    session.expect_line(&format!("app key {menu} Escape"))?;
    session.expect_line(&format!("app {menu} closed"))?;

    step("a click outside a menu only closes it");
    let (menu, _) = open_menu(session, &mut driver)?;
    let increment = session.named(1, "increment")?;
    driver.click_at(increment.center())?;
    session.expect_without(
        "the menu closing",
        |line| line == format!("app {menu} closed"),
        |line| line.starts_with("app count"),
    )?;
    driver.click()?;
    session.expect_line("app count 1")?;

    step("an open menu moves when the app repositions it");
    let (menu, position) = open_menu(session, &mut driver)?;
    driver.type_text("r")?;
    session.expect_action(menu, "Reposition")?;
    let moved = expect_popup(session, menu, MENU)?;
    check(
        same(moved.0, position.0 + 100.0) && same(moved.1, position.1),
        || format!("the menu moved from {position:?} to {moved:?}"),
    )?;
    session.expect_frame(menu, 200, 120, 1.0)?;
    let copy = session.named(menu, "item-copy")?;
    driver.click_at(copy.offset(moved).center())?;
    session.expect_line("app menu Copy")?;
    session.expect_line(&format!("app {menu} closed"))?;

    step("a second toplevel opens with its own title, theme and focus");
    driver.type_text("n")?;
    let second = session.expect_open("Toplevel")?;
    session.expect_line(&format!("app {second} resized 1280 720"))?;
    session.expect_named(second, "second-add")?;
    session.expect_frame(second, 1280, 720, 1.0)?;
    // The first layout may come before the first configure; use the one the frame shows.
    let add = session.named(second, "second-add")?;
    session.expect_line("app 1 focused false")?;
    session.expect_line(&format!("app {second} focused true"))?;
    driver.wait_title(SECOND_APP_ID, "Second window")?;
    let title = driver.toplevel(APP_ID)?;
    check(title == TITLE, || {
        format!("the main window's title changed to {title:?}")
    })?;
    if let Some(shot) = session.screenshot("second")? {
        shot.expect(
            "the second window's background",
            (1270.0, 700.0),
            rgb(SECOND_FILL),
            3,
        )?;
        shot.expect(
            "the second window's primary button",
            (add.x + 3.0, add.y + add.height - 4.0),
            rgb(SECOND_ACCENT << 8),
            3,
        )?;
    }

    step("the second window has its own widgets and title");
    driver.click_at(add.center())?;
    session.expect_line("app second count 1")?;
    driver.type_text("t")?;
    session.expect_line(&format!("app key {second} Character(\"t\")"))?;
    session.expect_line(&format!(
        "log thornyui_app::host window {second} title \"Second renamed\""
    ))?;
    if driver.offers("xdg_toplevel_icon_manager_v1") {
        driver.wait_title(SECOND_APP_ID, "Second renamed")?;
    }

    step("the compositor closes the second window and the app keeps running");
    driver.close(SECOND_APP_ID)?;
    session.expect_line(&format!("app {second} close requested"))?;
    session.expect_line(&format!("app {second} closed"))?;
    session.expect_line("app 1 focused true")?;
    check(!driver.has_toplevel(SECOND_APP_ID)?, || {
        "the second window is still open".to_owned()
    })?;
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 2")?;

    step("a dialog opens centered over the main window and closes itself");
    driver.type_text("d")?;
    let dialog = session.expect_open("Toplevel")?;
    session.expect_line(&format!("app {dialog} resized 360 200"))?;
    session.expect_named(dialog, "dialog-ok")?;
    session.expect_any_frame(dialog)?;
    let ok = session.named(dialog, "dialog-ok")?;
    session.expect_line(&format!("app {dialog} focused true"))?;
    check(driver.has_toplevel(DIALOG_APP_ID)?, || {
        "the compositor does not list the dialog".to_owned()
    })?;
    // Cage centers dialogs on the output.
    let origin = ((1280.0 - 360.0) / 2.0, (720.0 - 200.0) / 2.0);
    session.expect_any_frame(dialog)?;
    if let Some(shot) = session.screenshot("dialog")? {
        // A dialog cannot be resized, so its title bar hides the maximize button and leaves
        // nothing between minimize and close.
        let minimize = session.named(dialog, "title-bar.minimize")?.offset(origin);
        let close = session.named(dialog, "title-bar.close")?.offset(origin);
        check(same(minimize.x + minimize.width, close.x), || {
            format!("the dialog's buttons are {minimize:?} and {close:?}")
        })?;
        let seam = Rect {
            x: close.x - 8.0,
            y: close.y + 4.0,
            width: 16.0,
            height: close.height - 8.0,
        };
        let fill = brightness(shot.pixel(close.x, close.y + 6.0));
        let brightest = shot.brightest(seam);
        check(brightest <= fill + 10, || {
            format!("something is drawn between minimize and close: {brightest} over {fill}")
        })?;
        check(shot.brightest(close) > 500, || {
            "the dialog's close glyph is missing".to_owned()
        })?;
    }
    if driver.offers("xdg_toplevel_icon_manager_v1") {
        // The patched cage reports the size limits the compositor got.
        session.expect_cage_line(&format!("limits {DIALOG_APP_ID} min 360x200 max 360x200"))?;

        step("a dialog can be made resizable and fixed again");
        driver.type_text("r")?;
        session.expect_action(dialog, "SetResizable(true)")?;
        session.expect_cage_line(&format!("limits {DIALOG_APP_ID} min 0x0 max 0x0"))?;
        let maximize = session.expect_named(dialog, "title-bar.maximize")?;
        check(maximize.width > 0.0, || {
            format!("a resizable dialog has no maximize button: {maximize:?}")
        })?;
        driver.type_text("r")?;
        session.expect_action(dialog, "SetResizable(false)")?;
        session.expect_cage_line(&format!("limits {DIALOG_APP_ID} min 360x200 max 360x200"))?;
        let maximize = session.expect_named(dialog, "title-bar.maximize")?;
        check(maximize.width <= 0.0, || {
            format!("a fixed dialog shows a maximize button: {maximize:?}")
        })?;
        session.expect_any_frame(dialog)?;
    }
    driver.click_at(ok.offset(origin).center())?;
    session.expect_line("app dialog ok")?;
    session.expect_line(&format!("app {dialog} closed"))?;
    session.expect_line("app 1 focused true")?;

    step("closing the main window leaves the second one running");
    driver.type_text("n")?;
    let second = session.expect_open("Toplevel")?;
    session.expect_named(second, "second-add")?;
    session.expect_any_frame(second)?;
    let add = session.named(second, "second-add")?;
    session.expect_line(&format!("app {second} focused true"))?;
    driver.close(APP_ID)?;
    session.expect_line("app 1 close requested")?;
    session.expect_line("app 1 closed")?;
    driver.click_at(add.center())?;
    session.expect_line("app second count 2")?;

    step("the app exits with its last window");
    driver.close(SECOND_APP_ID)?;
    session.expect_line(&format!("app {second} closed"))?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

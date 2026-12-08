//! The main window under compositor and client decorations: input, scaling, mode changes and
//! every part of the application's title bar.
use super::{
    APP_ID, RENAMED, TITLE,
    driver::{self, Driver},
    session::{Session, brightness, check, same, step},
};

/// Opaque panel fill, the window background.
pub(super) const BACKGROUND: [u8; 3] = [0x20, 0x20, 0x20];
/// The default accent, the primary button's fill.
pub(super) const ACCENT: [u8; 3] = [0x41, 0x5a, 0xd9];
/// The primary button's fill while it is highlighted by hover or keyboard focus: the accent a
/// tenth of the way to white.
const ACCENT_LIT: [u8; 3] = [0x54, 0x6a, 0xdd];
/// The app's title bar color: the theme's title bar fill over the window background.
const TITLE_BAR: [u8; 3] = [0x27, 0x27, 0x27];
/// The theme's destructive color, the close button's hover.
const DESTRUCTIVE: [u8; 3] = [0xff, 0x00, 0x00];
/// How long a hover overlay takes to fade in, with room to spare.
const HOVER_FADE: std::time::Duration = std::time::Duration::from_millis(250);

/// With compositor decorations the app draws no title bar. The test drives the main window's
/// widgets and checks what reaches the screen at other scales and modes.
#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
pub(super) fn server_decorations(session: &mut Session) -> Result<(), String> {
    step("the window maps and draws a full-output frame");
    session.expect_line("app 1 resized 1280 720")?;
    session.expect_frame(1, 1280, 720, 1.0)?;
    if let Some(adapter) = session
        .history
        .iter()
        .find(|line| line.contains("drawing with"))
    {
        step(adapter.trim_start_matches("log thornyui_app::runtime::gpu "));
    }
    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    let toplevel = driver.toplevel(APP_ID)?;
    check(toplevel == TITLE, || {
        format!("the compositor sees the title {toplevel:?}, not {TITLE:?}")
    })?;

    step("the compositor insists on decorating, so the app draws no title bar");
    check(session.reported("compositor decorations true"), || {
        "the app never noticed the compositor's decorations".to_owned()
    })?;
    check(!session.has_named(1, "title-bar"), || {
        "the app drew a title bar under the compositor's".to_owned()
    })?;

    step("a keyboard gives the window focus");
    driver.attach_keyboard()?;
    session.expect_line("app 1 focused true")?;

    if !driver.offers("zwlr_layer_shell_v1") {
        step("without a layer shell a layer surface closes as soon as it opens");
        driver.type_text("p")?;
        session.expect_line("app 2 closed")?;
    }

    let reset = session.named(1, "reset")?;
    let increment = session.named(1, "increment")?;
    let idle = session.screenshot("idle")?;
    if let Some(shot) = &idle {
        check((shot.width, shot.height) == (1280, 720), || {
            format!("the output is {}x{}", shot.width, shot.height)
        })?;
        for corner in [(2.0, 2.0), (1277.0, 717.0)] {
            shot.expect("the window background", corner, BACKGROUND, 2)?;
        }
        shot.expect(
            "the primary button",
            (increment.x + 3.0, increment.y + increment.height - 4.0),
            ACCENT,
            3,
        )?;
    }

    step("the pointer hovers a button");
    let (x, y) = reset.center();
    driver.move_to(x, y)?;
    session.expect_frame(1, 1280, 720, 1.0)?;
    // Buttons fade their hover overlay in; sample it once the fade is over.
    std::thread::sleep(std::time::Duration::from_millis(250));
    if let (Some(idle), Some(hovered)) = (&idle, session.screenshot("hovered")?) {
        let sample = (reset.x + 3.0, reset.y + 3.0);
        let (before, after) = (
            idle.pixel(sample.0, sample.1),
            hovered.pixel(sample.0, sample.1),
        );
        check(brightness(after) > brightness(before) + 30, || {
            format!("hovering did not lighten the button: {before:?} then {after:?}")
        })?;
    }

    step("clicks activate a button once each");
    driver.click_at(increment.center())?;
    session.expect_line("app count 1")?;
    driver.click()?;
    session.expect_line("app count 2")?;

    step("releasing away from the pressed button cancels the click");
    driver.button(true)?;
    driver.move_to(4.0, 4.0)?;
    driver.button(false)?;
    driver.tap(driver::KEY_ESC, false)?;
    session.expect_without(
        "the Escape report",
        |line| line == "app key 1 Escape",
        |line| line.starts_with("app count"),
    )?;

    step("typing edits the text field");
    driver.click_at(session.named(1, "input")?.center())?;
    driver.type_text("Hello Wayland")?;
    session.expect_line("app text Hello Wayland")?;
    for _ in 0.."Wayland".len() {
        driver.tap(driver::KEY_BACKSPACE, false)?;
    }
    session.expect_line("app text Hello ")?;
    driver.type_text("cage")?;
    session.expect_line("app text Hello cage")?;
    driver.tap(driver::KEY_HOME, false)?;
    driver.type_text(">")?;
    session.expect_line("app text >Hello cage")?;
    driver.tap(driver::KEY_END, false)?;
    for _ in 0..4 {
        driver.tap(driver::KEY_LEFT, false)?;
    }
    driver.tap(driver::KEY_DELETE, false)?;
    session.expect_line("app text >Hello age")?;
    driver.tap(driver::KEY_ENTER, false)?;
    session.expect_line("app submit >Hello age")?;

    step("Tab moves focus and Enter and Space activate buttons");
    driver.tap(driver::KEY_TAB, false)?;
    driver.tap(driver::KEY_ENTER, false)?;
    session.expect_line("app count 3")?;
    driver.tap(driver::KEY_TAB, false)?;
    driver.tap(driver::KEY_SPACE, false)?;
    session.expect_line("app count 0")?;
    driver.tap(driver::KEY_TAB, true)?;
    driver.tap(driver::KEY_ENTER, false)?;
    session.expect_line("app count 1")?;
    driver.type_text("q")?;
    session.expect_line("app key 1 Character(\"q\")")?;

    step("the compositor doubles the output scale");
    driver.configure_output(Some(2.0), None)?;
    session.expect_line("app 1 scale 2")?;
    session.expect_line("app 1 resized 640 360")?;
    session.expect_frame(1, 1280, 720, 2.0)?;
    // The pointer stays put on the output while the layout halves, so a button can be hovered
    // for a moment; let its hover overlay fade out. The primary button keeps the highlight of
    // the keyboard focus that Shift+Tab gave it.
    std::thread::sleep(std::time::Duration::from_millis(250));
    if let Some(shot) = session.screenshot("scaled")? {
        shot.expect(
            "at scale 2 the primary button",
            (
                increment.x * 2.0 + 6.0,
                (increment.y + increment.height) * 2.0 - 7.0,
            ),
            ACCENT_LIT,
            3,
        )?;
        shot.expect(
            "at scale 2 the window background",
            (1277.0, 717.0),
            BACKGROUND,
            2,
        )?;
    }
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 2")?;

    step("the compositor changes the output mode");
    driver.configure_output(Some(1.0), Some((1024, 768)))?;
    session.expect_line("app 1 resized 1024 768")?;
    session.expect_frame(1, 1024, 768, 1.0)?;
    if let Some(shot) = session.screenshot("resized")? {
        check((shot.width, shot.height) == (1024, 768), || {
            format!("the output is {}x{}", shot.width, shot.height)
        })?;
        shot.expect(
            "after the mode change the window background",
            (1021.0, 765.0),
            BACKGROUND,
            2,
        )?;
    }
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 3")?;

    step("an app may still draw its own title bar under the compositor's");
    driver.type_text("c")?;
    session.expect_line("app key 1 Character(\"c\")")?;
    session.expect_layout()?;
    let bar = session.named(1, "title-bar")?;
    check(same(bar.height, 48.0) && same(bar.y, 0.0), || {
        format!("the custom bar is at {bar:?}")
    })?;
    session.expect_any_frame(1)?;
    if let Some(shot) = session.screenshot("forced-custom-bar")? {
        shot.expect("the custom bar", (bar.width / 2.0, 4.0), TITLE_BAR, 3)?;
    }
    driver.click_at(session.named(1, "bar-add")?.center())?;
    session.expect_line("app count 4")?;
    driver.type_text("s")?;
    session.expect_line("app key 1 Character(\"s\")")?;
    session.expect_layout_without("title-bar")?;

    step("the compositor closes the window");
    driver.close(APP_ID)?;
    session.expect_line("app 1 close requested")?;
    session.expect_line("app 1 closed")?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

/// With client-side decorations the app draws its own title bar. The test drives each part of
/// it and checks what the app reports, what the runtime asks of the compositor and, with
/// `grim`, what reaches the screen.
#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
pub(super) fn client_decorations(session: &mut Session) -> Result<(), String> {
    step("the window maps with the application's title bar");
    let size = session.expect_numbers("app 1 resized ")?;
    let [width, height] = size[..] else {
        return Err(format!("unreadable resize report {size:?}"));
    };
    check(
        width > 0.0 && width <= 1280.0 && height > 0.0 && height <= 720.0,
        || format!("the window is {width}x{height}, outside the 1280x720 output"),
    )?;
    session.expect_any_frame(1)?;
    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    session.expect_line("app 1 focused true")?;
    // The title and buttons brighten with focus; wait for that frame before the screenshot.
    session.expect_any_frame(1)?;

    // Cage maximizes the window, so the frame draws no outline and the bar meets the edges.
    let bar = session.named(1, "title-bar")?;
    check(
        same(bar.x, 0.0) && same(bar.y, 0.0) && same(bar.width, width) && same(bar.height, 44.0),
        || format!("the title bar is at {bar:?} in a {width}x{height} window"),
    )?;
    let close = session.named(1, "title-bar.close")?;
    let maximize = session.named(1, "title-bar.maximize")?;
    let minimize = session.named(1, "title-bar.minimize")?;
    let title = session.named(1, "title-bar.title")?;
    check(same(close.x + close.width, width), || {
        format!("the close button is at {close:?}")
    })?;
    check(
        same(maximize.x + maximize.width, close.x) && same(minimize.x + minimize.width, maximize.x),
        || format!("the buttons are out of order: {minimize:?} {maximize:?} {close:?}"),
    )?;
    let increment = session.named(1, "increment")?;
    check(increment.y >= bar.y + bar.height, || {
        format!("the content overlaps the title bar: {increment:?}")
    })?;
    let idle = session.screenshot("title-bar")?;
    if let Some(shot) = &idle {
        shot.expect(
            "the title bar",
            (minimize.x - 24.0, bar.y + bar.height / 2.0),
            TITLE_BAR,
            3,
        )?;
        shot.expect(
            "the content background",
            (width / 2.0, bar.height + 40.0),
            BACKGROUND,
            2,
        )?;
        check(shot.brightest(title) > 500, || {
            "the title text is missing".to_owned()
        })?;
        for (name, rect) in [
            ("minimize", minimize),
            ("maximize", maximize),
            ("close", close),
        ] {
            check(shot.brightest(rect) > 500, || {
                format!("the {name} glyph is missing")
            })?;
        }
    }

    step("hovering the close button warns in red");
    let (x, y) = close.center();
    driver.move_to(x, y)?;
    session.expect_any_frame(1)?;
    std::thread::sleep(HOVER_FADE);
    // Window buttons light up their whole cell.
    if let Some(shot) = session.screenshot("close-hovered")? {
        shot.expect(
            "the hovered close button",
            (close.x + 6.0, close.y + close.height / 2.0 - 10.0),
            DESTRUCTIVE,
            4,
        )?;
    }

    step("hovering the maximize button lightens it");
    let (x, y) = maximize.center();
    driver.move_to(x, y)?;
    session.expect_any_frame(1)?;
    std::thread::sleep(HOVER_FADE);
    if let (Some(idle), Some(hovered)) = (&idle, session.screenshot("maximize-hovered")?) {
        let sample = (maximize.x + 6.0, maximize.y + maximize.height / 2.0 - 10.0);
        let (before, after) = (
            idle.pixel(sample.0, sample.1),
            hovered.pixel(sample.0, sample.1),
        );
        check(brightness(after) > brightness(before) + 30, || {
            format!("hovering did not lighten the button: {before:?} then {after:?}")
        })?;
    }

    step("the window buttons ask the compositor to act");
    driver.click()?;
    session.expect_action(1, "ToggleMaximize")?;
    driver.click_at(minimize.center())?;
    session.expect_action(1, "Minimize")?;

    step("dragging the title bar asks the compositor to move the window");
    let grab = (title.x + title.width + 60.0, bar.y + bar.height / 2.0);
    driver.move_to(grab.0, grab.1)?;
    driver.button(true)?;
    driver.move_to(grab.0 + 40.0, grab.1 + 10.0)?;
    driver.button(false)?;
    session.expect_action(1, "Drag")?;
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 1")?;

    step("a double click on the title bar toggles maximize");
    driver.move_to(grab.0, grab.1)?;
    driver.click()?;
    driver.click()?;
    session.expect_action(1, "ToggleMaximize")?;

    step("a right click on the title bar opens the window menu");
    driver.right_click()?;
    session.expect_action(1, "ShowMenu")?;

    step("the title bar follows the window title");
    driver.type_text("t")?;
    session.expect_line("app key 1 Character(\"t\")")?;
    session.expect_line(&format!(
        "log thornyui_app::host window 1 title {RENAMED:?}"
    ))?;
    if driver.offers("xdg_toplevel_icon_manager_v1") {
        // Only the patched cage tells other clients about titles that change after mapping.
        driver.wait_title(APP_ID, RENAMED)?;
    }
    session.expect_layout()?;
    let renamed = session.named(1, "title-bar.title")?;
    check(renamed.width + 30.0 < title.width, || {
        format!("the title stayed {title:?}, now {renamed:?}")
    })?;

    step("a custom title bar is taller and holds a button");
    driver.type_text("c")?;
    session.expect_line("app key 1 Character(\"c\")")?;
    session.expect_layout()?;
    let add = session.named(1, "bar-add")?;
    let custom = session.named(1, "title-bar")?;
    check(same(custom.height, 48.0), || {
        format!("the custom bar is {custom:?}")
    })?;
    let increment = session.named(1, "increment")?;
    check(increment.y >= 48.0, || {
        format!("the content overlaps the custom bar: {increment:?}")
    })?;
    driver.click_at(add.center())?;
    session.expect_line("app count 2")?;

    step("frameless windows draw no title bar");
    driver.type_text("f")?;
    session.expect_line("app key 1 Character(\"f\")")?;
    session.expect_layout_without("title-bar")?;
    let count = session.named(1, "count")?;
    check(same(count.y, 24.0), || {
        format!("the content did not move to the top: {count:?}")
    })?;
    driver.click_at(session.named(1, "increment")?.center())?;
    session.expect_line("app count 3")?;

    step("fullscreen hides the title bar");
    driver.type_text("s")?;
    session.expect_layout()?;
    driver.type_text("u")?;
    session.expect_action(1, "Fullscreen(true)")?;
    session.expect_line("app fullscreen true")?;
    session.expect_layout_without("title-bar")?;
    driver.type_text("u")?;
    session.expect_action(1, "Fullscreen(false)")?;
    session.expect_line("app fullscreen false")?;
    session.expect_layout()?;
    session.named(1, "title-bar")?;

    step("the title bar keeps its logical size at scale 2");
    driver.configure_output(Some(2.0), None)?;
    session.expect_line("app 1 scale 2")?;
    session.expect_layout()?;
    let bar = session.named(1, "title-bar")?;
    check(same(bar.height, 44.0), || {
        format!("at scale 2 the bar is {bar:?}")
    })?;
    session.expect("a frame at scale 2", |line| {
        line.starts_with("log thornyui_app::runtime window 1 presented")
            && line.ends_with("scale 2")
    })?;
    if let Some(shot) = session.screenshot("scaled-title-bar")? {
        let close = session.named(1, "title-bar.close")?;
        let x = (close.x - 30.0) * 2.0;
        // The bar's last logical row is its hairline; the row above it is the bar's fill.
        shot.expect("at scale 2 the bar's bottom rows", (x, 84.0), TITLE_BAR, 3)?;
        shot.expect("at scale 2 the content's top row", (x, 90.0), BACKGROUND, 2)?;
    }

    step("the close button closes the window");
    driver.click_at(session.named(1, "title-bar.close")?.center())?;
    session.expect_action(1, "Close")?;
    session.expect_line("app 1 close requested")?;
    session.expect_line("app 1 closed")?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

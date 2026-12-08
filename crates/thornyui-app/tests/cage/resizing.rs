//! Interactive resizing: how quickly a window answers each new size while the pointer drags its
//! corner.
//!
//! The patched cage resizes like desktop compositors do. It sends the next size only once the
//! window has committed the last one, and reports each commit with the size it asked for and the
//! time since the configure on stderr. A window that keeps up with the output's refresh rate
//! commits a new size every refresh interval or sooner.
use super::{
    RESIZE_APP_ID,
    child::RESIZE_FILL,
    decorations::BACKGROUND,
    driver::Driver,
    session::{Session, check, rgb, same, step},
};
use std::time::{Duration, Instant};

/// The refresh rate the output runs at, in Hz.
const REFRESH: i32 = 144;
/// How long the pointer drags the corner.
const DRAG: Duration = Duration::from_millis(1500);
/// How often the pointer moves while dragging.
const MOTION: Duration = Duration::from_millis(1);
/// The window's logical size before the drag.
const SIZE: (u32, u32) = (480, 320);
/// How far the drag moves the corner, in logical pixels.
const DISTANCE: (u32, u32) = (360, 180);
/// The window's logical size after the drag.
const END: (u32, u32) = (SIZE.0 + DISTANCE.0, SIZE.1 + DISTANCE.1);
/// Where cage puts the window: centered on the 1280 × 720 output, because it has a parent.
const ORIGIN: (f64, f64) = (
    (1280.0 - SIZE.0 as f64) / 2.0,
    (720.0 - SIZE.1 as f64) / 2.0,
);
/// How many latencies over one refresh interval the test tolerates, as a share of all commits.
/// Debug builds, software rendering and a loaded machine all add some.
const SLOW_SHARE: f64 = 0.25;

pub(super) fn resizing(session: &mut Session) -> Result<(), String> {
    let mut driver = Driver::connect(&session.socket(), &session.runtime_dir)?;
    step("waiting for the main window");
    session.expect_line("app 1 resized 1280 720")?;
    session.expect_any_frame(1)?;
    driver.attach_keyboard()?;
    session.expect_line("app 1 focused true")?;
    driver.configure_output_at(None, Some((1280, 720, REFRESH * 1000)))?;

    step("a resizable window opens over the main one");
    driver.type_text("g")?;
    let window = session.expect_open("Toplevel")?;
    session.expect_line(&format!("app {window} resized {} {}", SIZE.0, SIZE.1))?;
    session.expect_any_frame(window)?;
    session.expect_line(&format!("app {window} focused true"))?;
    driver.toplevel(RESIZE_APP_ID)?;

    step("dragging its corner resizes it at the output's refresh rate");
    let dragged = drag_corner(session, &mut driver)?;
    check_mid_resize(session, window)?;
    driver.button(false)?;
    let ended = session.expect_cage("the end of the resize", |line| {
        line.starts_with(&format!("resize {RESIZE_APP_ID} ended at "))
    })?;
    let end = format!("{}x{}", END.0, END.1);
    check(ended.ends_with(&format!(" {end}")), || {
        format!("the resize ended with {ended:?}, not at {end}")
    })?;
    report(&Stats::new(commits(session)?), dragged)?;

    step("closing the windows");
    driver.close(RESIZE_APP_ID)?;
    session.expect_line(&format!("app {window} closed"))?;
    driver.close(super::APP_ID)?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

/// Presses the window's bottom-right corner and moves it by [`DISTANCE`] over [`DRAG`], keeping
/// the button down. Returns how long the drag took.
fn drag_corner(session: &mut Session, driver: &mut Driver) -> Result<Duration, String> {
    let corner = (
        ORIGIN.0 + f64::from(SIZE.0) - 1.0,
        ORIGIN.1 + f64::from(SIZE.1) - 1.0,
    );
    driver.move_to(corner.0, corner.1)?;
    driver.button(true)?;
    session.expect_cage("an interactive resize", |line| {
        line.starts_with(&format!("resize {RESIZE_APP_ID} started"))
    })?;
    let distance = (f64::from(DISTANCE.0), f64::from(DISTANCE.1));
    let start = Instant::now();
    let mut elapsed = Duration::ZERO;
    while elapsed < DRAG {
        let t = elapsed.as_secs_f64() / DRAG.as_secs_f64();
        driver.move_to(corner.0 + distance.0 * t, corner.1 + distance.1 * t)?;
        std::thread::sleep(MOTION.saturating_sub(start.elapsed().saturating_sub(elapsed)));
        elapsed = start.elapsed();
    }
    driver.move_to(corner.0 + distance.0, corner.1 + distance.1)?;
    Ok(start.elapsed())
}

/// Waits for the window to commit its size at the end of the drag, while the compositor still
/// resizes it, and checks a screenshot of it.
fn check_mid_resize(session: &mut Session, window: u64) -> Result<(), String> {
    let end = format!("{}x{}", END.0, END.1);
    session.expect_cage(&format!("a commit at {end}"), |line| {
        line.starts_with(&format!("resized {RESIZE_APP_ID} {end} for {end} "))
    })?;
    session.expect_line(&format!("app {window} resized {} {}", END.0, END.1))?;
    let close = session.expect_named(window, "title-bar.close")?;
    session.expect_any_frame(window)?;
    if let Some(shot) = session.screenshot("resizing")? {
        // Mid-resize, the window draws into part of larger buffers. The close button sits in the
        // top-right corner of the part the compositor shows, inside the window's outline.
        let close = close.offset(ORIGIN);
        check(
            same(close.x + close.width, ORIGIN.0 + f64::from(END.0) - 1.0),
            || format!("the close button is at {close:?} in a {end} window"),
        )?;
        check(shot.brightest(close) > 500, || {
            format!("the close glyph is missing from {close:?} while resizing")
        })?;
        // The floating window's rounded corner leaves the main window behind it showing.
        shot.expect(
            "the main window behind the rounded corner",
            (ORIGIN.0 + 0.5, ORIGIN.1 + 0.5),
            BACKGROUND,
            2,
        )?;
        shot.expect(
            "the resizable window's background",
            (ORIGIN.0 + 12.0, ORIGIN.1 + f64::from(END.1) - 3.0),
            rgb(RESIZE_FILL),
            2,
        )?;
    }
    Ok(())
}

/// The latency of each commit cage reported during the resize, in milliseconds, after checking
/// that the window took each size cage asked for.
fn commits(session: &Session) -> Result<Vec<f64>, String> {
    // Each report reads "<width>x<height> for <width>x<height> in <microseconds> us": the size
    // the window took and the size cage asked for.
    let prefix = format!("thornyui-cage: resized {RESIZE_APP_ID} ");
    let log =
        std::fs::read_to_string(session.runtime_dir.join("cage.log")).map_err(|e| e.to_string())?;
    let mut latencies = Vec::new();
    for line in log.lines().filter_map(|line| line.strip_prefix(&prefix)) {
        let words: Vec<&str> = line.split_whitespace().collect();
        let [took, "for", asked, "in", micros, "us"] = words[..] else {
            return Err(format!("unreadable resize report {line:?}"));
        };
        check(took == asked, || {
            format!("the window committed {took} when cage asked for {asked}")
        })?;
        let micros: f64 = micros
            .parse()
            .map_err(|_| format!("unreadable resize report {line:?}"))?;
        latencies.push(micros / 1000.0);
    }
    Ok(latencies)
}

/// Prints how the window kept up during a drag that took `dragged`, and fails if it fell behind
/// the refresh rate.
fn report(stats: &Stats, dragged: Duration) -> Result<(), String> {
    let interval = 1000.0 / f64::from(REFRESH);
    #[expect(clippy::cast_precision_loss, reason = "small counts")]
    let (count, slow) = (stats.sorted.len() as f64, stats.over(interval) as f64);
    let rate = count / dragged.as_secs_f64();
    println!(
        "cage test: {count} sizes in {:.0} ms, {rate:.0} per second at {REFRESH} Hz; latency \
         median {:.2} ms, 95th percentile {:.2} ms, max {:.2} ms; {slow} over {interval:.2} ms",
        dragged.as_secs_f64() * 1000.0,
        stats.at(0.5),
        stats.at(0.95),
        stats.at(1.0),
    );
    check(rate >= f64::from(REFRESH) * 0.75, || {
        format!("the window committed {rate:.0} sizes per second at {REFRESH} Hz")
    })?;
    check(slow <= SLOW_SHARE * count, || {
        format!("{slow} of {count} sizes took longer than a refresh interval")
    })
}

/// The latencies of the commits during a drag, in milliseconds.
struct Stats {
    sorted: Vec<f64>,
}

impl Stats {
    fn new(mut latencies: Vec<f64>) -> Self {
        latencies.sort_by(f64::total_cmp);
        Self { sorted: latencies }
    }

    /// The latency at `share` of the way from the shortest to the longest.
    fn at(&self, share: f64) -> f64 {
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            clippy::cast_precision_loss,
            reason = "an index into a short list"
        )]
        let index = (self.sorted.len().saturating_sub(1) as f64 * share).round() as usize;
        self.sorted.get(index).copied().unwrap_or(0.0)
    }

    /// How many latencies are longer than `limit`.
    fn over(&self, limit: f64) -> usize {
        self.sorted
            .iter()
            .filter(|&&latency| latency > limit)
            .count()
    }
}

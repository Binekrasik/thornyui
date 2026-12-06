//! Runs a ThornyUI app inside a headless cage compositor and drives it like a user.
//!
//! The test binary plays both parts. Started normally, it boots cage on wlroots' headless
//! backend with a private `XDG_RUNTIME_DIR`, and cage starts this binary again as its client,
//! running a small app ([`child`]) that reports what happens to each of its windows on stdout.
//! The orchestrator connects to the same compositor as a second Wayland client ([`driver`]) and
//! uses:
//!
//! - `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1` for mouse and keyboard input, and
//!   the patched cage's sockets for a virtual touchscreen and a virtual pen,
//! - `zwlr_output_manager_v1` to change the output's scale and mode, which makes the compositor
//!   reconfigure the windows,
//! - `zwlr_foreign_toplevel_manager_v1` to read the windows' titles and app IDs and close them,
//! - `grim`, when installed, to capture the output and check pixels.
//!
//! The scenarios cover compositor and client decorations, several toplevels, popup menus and
//! dialogs, and, with the patched cage `build.sh` next to this file builds, layer surfaces, window
//! icons, text and scrolling, interactive resizing, and stylus input. The patched cage reports what other
//! clients cannot see on stderr, which the test reads from its log.
//!
//! The cage is `THORNYUI_CAGE`, else `target/thornyui-cage/cage` when `build.sh` built it, else
//! `cage` on `PATH`. Without any, or with `THORNYUI_SKIP_CAGE` set, the test is skipped; with a
//! cage that is not the current patched one, only the scenarios that need it are.
//! `THORNYUI_CAGE_RENDERER` picks the compositor's renderer (default `pixman`, which only takes shared-memory buffers, so the
//! client is pointed at lavapipe unless `WGPU_ADAPTER_NAME` says otherwise), and
//! `THORNYUI_CAGE_SHOTS` names a directory to keep the screenshots in. `THORNYUI_CAGE_SOFTWARE`
//! makes the app draw with the CPU into shared memory buffers; unoptimized, that is too slow for
//! the interactive resizing scenario's timing, so run it with `--release`.
use std::{path::Path, process::ExitCode, time::Duration};

mod child;
mod decorations;
mod driver;
mod layers;
mod resizing;
mod session;
mod stylus;
mod text_scroll;
mod windows;

use session::Session;

const CHILD_ARG: &str = "--thornyui-cage-child";
const APP_ID: &str = "dev.thornyos.ThornyUITest";
const SECOND_APP_ID: &str = "dev.thornyos.ThornyUISecond";
const DIALOG_APP_ID: &str = "dev.thornyos.ThornyUIDialog";
const RESIZE_APP_ID: &str = "dev.thornyos.ThornyUIResize";
const TITLE: &str = "ThornyUI cage test";
const RENAMED: &str = "Renamed";
const TIMEOUT: Duration = Duration::from_secs(20);

type Scenario = fn(&mut Session) -> Result<(), String>;

/// Each scenario: its name, whether cage decorates windows, whether it needs the patched cage,
/// and the steps.
const SCENARIOS: [(&str, bool, bool, Scenario); 7] = [
    (
        "server-side decorations",
        true,
        false,
        decorations::server_decorations,
    ),
    (
        "client-side decorations",
        false,
        false,
        decorations::client_decorations,
    ),
    ("several windows and popups", false, false, windows::windows),
    ("layer surfaces and icons", true, true, layers::layers),
    (
        "text and physics scrolling",
        true,
        true,
        text_scroll::text_and_scrolling,
    ),
    ("interactive resizing", false, true, resizing::resizing),
    ("stylus input", false, true, stylus::stylus),
];

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some(CHILD_ARG) {
        return child::run();
    }
    if std::env::var_os("THORNYUI_SKIP_CAGE").is_some() {
        println!("cage test skipped: THORNYUI_SKIP_CAGE is set");
        return ExitCode::SUCCESS;
    }
    let Some(cage) = session::find_cage() else {
        println!("cage test skipped: cage is not installed");
        return ExitCode::SUCCESS;
    };
    let filter = std::env::args().skip(1).find(|arg| !arg.starts_with('-'));
    let mut patched = None;
    for (name, server_decorations, needs_patch, run) in SCENARIOS {
        if filter
            .as_ref()
            .is_some_and(|filter| !name.contains(filter.as_str()))
        {
            continue;
        }
        if needs_patch && !*patched.get_or_insert_with(|| is_patched(&cage)) {
            println!(
                "cage test: skipping {name}: {} is not the patched cage; \
                 run crates/thornyui-app/tests/cage/build.sh",
                cage.display()
            );
            continue;
        }
        println!("cage test: starting {} with {name}", cage.display());
        let mut session = match Session::start(&cage, server_decorations) {
            Ok(session) => session,
            Err(error) => {
                eprintln!("cage test could not start: {error}");
                return ExitCode::FAILURE;
            }
        };
        if let Err(error) = run(&mut session) {
            eprintln!("cage test failed with {name}: {error}");
            session.dump();
            return ExitCode::FAILURE;
        }
    }
    println!("cage test passed");
    ExitCode::SUCCESS
}

/// Whether `cage` is the patched cage, which offers the layer shell, toplevel icons and tablets.
fn is_patched(cage: &Path) -> bool {
    let check = || -> Result<bool, String> {
        let session = Session::start(cage, true)?;
        let driver = driver::Driver::connect(&session.socket(), &session.runtime_dir)?;
        Ok(driver.offers("zwlr_layer_shell_v1")
            && driver.offers("xdg_toplevel_icon_manager_v1")
            && driver.offers("zwp_tablet_manager_v2"))
    };
    check().unwrap_or(false)
}

//! Runs a ThornyUI window inside a headless cage compositor and drives it like a user.
//!
//! The test binary plays both parts. Started normally, it boots `cage` on wlroots' headless
//! backend with a private `XDG_RUNTIME_DIR`, and cage starts this binary again as its client,
//! running a small app that reports what happens to it on stdout. The orchestrator connects to
//! the same compositor as a second Wayland client and uses:
//!
//! - `zwlr_virtual_pointer_v1` and `zwp_virtual_keyboard_v1` for mouse and keyboard input,
//! - `zwlr_output_manager_v1` to change the output's scale and mode, which makes the compositor
//!   reconfigure the window,
//! - `zwlr_foreign_toplevel_manager_v1` to read the window's title and app ID and to close it,
//! - `grim`, when installed, to capture the output and check pixels.
//!
//! The app draws its own title bar when cage lets it, and the client-side scenario drives every
//! part of it: hover, the window buttons, dragging, double and secondary clicks, custom bars,
//! fullscreen and frameless windows.
//!
//! The test passes when every report arrives in order. Without `cage` on `PATH`, or with
//! `THORNYUI_SKIP_CAGE` set, it is skipped. `THORNYUI_CAGE_RENDERER` picks the compositor's
//! renderer (default `pixman`, which only takes shared-memory buffers, so the client is pointed
//! at lavapipe unless `WGPU_ADAPTER_NAME` says otherwise).
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader},
    os::{fd::AsFd, unix::fs::DirBuilderExt},
    path::{Path, PathBuf},
    process::{Child, Command, ExitCode, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

const CHILD_ARG: &str = "--thornyui-cage-child";
const APP_ID: &str = "dev.thornyos.ThornyUITest";
const TITLE: &str = "ThornyUI cage test";
const RENAMED: &str = "Renamed";
const TIMEOUT: Duration = Duration::from_secs(20);

fn main() -> ExitCode {
    if std::env::args().nth(1).as_deref() == Some(CHILD_ARG) {
        return child::run();
    }
    if std::env::var_os("THORNYUI_SKIP_CAGE").is_some() {
        println!("cage test skipped: THORNYUI_SKIP_CAGE is set");
        return ExitCode::SUCCESS;
    }
    if !on_path("cage") {
        println!("cage test skipped: cage is not installed");
        return ExitCode::SUCCESS;
    }
    let scenarios: [(&str, bool, Scenario); 2] = [
        ("server-side decorations", true, scenario),
        ("client-side decorations", false, client_decorations),
    ];
    for (name, server_decorations, run) in scenarios {
        println!("cage test: starting cage with {name}");
        let mut session = match Session::start(server_decorations) {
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

type Scenario = fn(&mut Session) -> Result<(), String>;

fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
    })
}

/// The app cage runs. Each line it prints starting with `app ` is a report for the test.
mod child {
    use std::process::ExitCode;
    use thornyui_app::{
        App, AppContext, AppEvent, Decorations, Element, Key, Settings, Size, WidgetExt,
        WindowAction, WindowState, hstack, vstack,
        widgets::{button, text, text_input, title_bar},
    };

    /// The decorations the app asks for. Keys switch between them.
    #[derive(Clone, Copy, Debug, Default)]
    enum Style {
        /// The default: the built-in title bar unless the compositor insists on decorating.
        #[default]
        Standard,
        /// A taller title bar with its own title and a button, even when the compositor
        /// insists on decorating.
        Custom,
        /// No title bar.
        Frameless,
    }

    #[derive(Default)]
    struct Demo {
        count: i32,
        value: String,
        style: Style,
        fullscreen: bool,
        renamed: bool,
    }

    #[derive(Clone, Debug)]
    enum Message {
        Increment,
        Reset,
        Edited(String),
        Submit,
        Key(Key),
        Fullscreen(bool),
        Report(String),
    }

    fn report(line: impl AsRef<str>) {
        println!("app {}", line.as_ref());
    }

    impl App for Demo {
        type Message = Message;

        fn update(&mut self, message: Message, cx: &mut AppContext) {
            match message {
                Message::Increment => {
                    self.count += 1;
                    report(format!("count {}", self.count));
                }
                Message::Reset => {
                    self.count = 0;
                    report("count 0");
                }
                Message::Edited(value) => {
                    report(format!("text {value}"));
                    self.value = value;
                }
                Message::Submit => report(format!("submit {}", self.value)),
                Message::Key(key) => {
                    report(format!("key {key:?}"));
                    if let Key::Character(character) = key {
                        match character.as_str() {
                            "c" => self.style = Style::Custom,
                            "f" => self.style = Style::Frameless,
                            "s" => self.style = Style::Standard,
                            "t" => self.renamed = true,
                            "u" => cx.window_action(WindowAction::Fullscreen(!self.fullscreen)),
                            _ => {}
                        }
                    }
                }
                Message::Fullscreen(fullscreen) => {
                    self.fullscreen = fullscreen;
                    report(format!("fullscreen {fullscreen}"));
                }
                Message::Report(line) => report(line),
            }
        }

        fn view(&self) -> Element<Message> {
            vstack![
                text(format!("Count: {}", self.count))
                    .size(20.0)
                    .name("count"),
                hstack![
                    button("Increment")
                        .primary()
                        .on_press(Message::Increment)
                        .name("increment"),
                    button("Reset").on_press(Message::Reset).name("reset"),
                ],
                text_input("Type here", self.value.clone())
                    .on_input(Message::Edited)
                    .on_submit(Message::Submit)
                    .name("input"),
                text(format!("You typed: {}", self.value)),
            ]
            .padding(24.0)
            .into()
        }

        fn event(&self, event: &AppEvent) -> Option<Message> {
            let line = match event {
                AppEvent::Resized(size) => format!("resized {} {}", size.width, size.height),
                AppEvent::ScaleChanged(scale) => format!("scale {scale}"),
                AppEvent::Focused(focused) => format!("focused {focused}"),
                AppEvent::Maximized(maximized) => format!("maximized {maximized}"),
                AppEvent::Fullscreen(fullscreen) => return Some(Message::Fullscreen(*fullscreen)),
                AppEvent::Key(key) => return Some(Message::Key(key.key.clone())),
                AppEvent::Text(text) => format!("unhandled text {text}"),
            };
            Some(Message::Report(line))
        }

        fn title(&self) -> String {
            if self.renamed {
                super::RENAMED.to_owned()
            } else {
                super::TITLE.to_owned()
            }
        }

        fn decorations(&self, window: &WindowState) -> Decorations<Message> {
            match self.style {
                Style::Standard => Decorations::adaptive(window, title_bar()),
                Style::Custom => Decorations::client(
                    title_bar()
                        .height(48.0)
                        .title("Custom bar")
                        .trailing(button("+").on_press(Message::Increment).name("bar-add")),
                ),
                Style::Frameless => Decorations::frameless(),
            }
        }

        fn close_requested(&mut self) -> bool {
            report("close requested");
            true
        }
    }

    struct Logger;

    impl log::Log for Logger {
        fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
            metadata.target().starts_with("thornyui") && metadata.level() <= log::Level::Debug
        }

        fn log(&self, record: &log::Record<'_>) {
            if self.enabled(record.metadata()) {
                println!("log {} {}", record.target(), record.args());
            }
        }

        fn flush(&self) {}
    }

    pub(super) fn run() -> ExitCode {
        if log::set_logger(&Logger).is_ok() {
            log::set_max_level(log::LevelFilter::Debug);
        }
        let settings = Settings {
            size: Size::new(640.0, 400.0),
            app_id: Some(super::APP_ID.to_owned()),
            ..Settings::default()
        };
        match thornyui_app::run(Demo::default(), settings) {
            Ok(()) => {
                report("exited");
                ExitCode::SUCCESS
            }
            Err(error) => {
                report(format!("error {error}"));
                ExitCode::FAILURE
            }
        }
    }
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug)]
struct Rect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

impl Rect {
    fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }
}

/// A running cage with the app inside, and the app's reports so far.
struct Session {
    cage: Child,
    runtime_dir: PathBuf,
    lines: Receiver<String>,
    history: Vec<String>,
    named: HashMap<String, Rect>,
}

impl Session {
    /// Starts cage with the app. `server_decorations` makes cage offer to draw window
    /// decorations itself, as most desktop compositors do; without it cage asks the app to draw
    /// its own.
    fn start(server_decorations: bool) -> Result<Self, String> {
        let runtime_dir = runtime_dir()?;
        let log = File::create(runtime_dir.join("cage.log")).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let renderer =
            std::env::var("THORNYUI_CAGE_RENDERER").unwrap_or_else(|_| "pixman".to_owned());
        let mut command = Command::new("cage");
        if server_decorations {
            command.arg("-d");
        }
        command
            .arg("--")
            .arg(&exe)
            .arg(CHILD_ARG)
            .env_remove("WAYLAND_DISPLAY")
            .env_remove("WAYLAND_SOCKET")
            .env_remove("DISPLAY")
            .env("XDG_RUNTIME_DIR", &runtime_dir)
            .env("WLR_BACKENDS", "headless")
            .env("WLR_HEADLESS_OUTPUTS", "1")
            .env("WLR_RENDERER", &renderer)
            .env("RUST_BACKTRACE", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(log);
        if renderer == "pixman" && std::env::var_os("WGPU_ADAPTER_NAME").is_none() {
            command.env("WGPU_ADAPTER_NAME", "llvmpipe");
        }
        let mut cage = command
            .spawn()
            .map_err(|e| format!("could not run cage: {e}"))?;
        let stdout = cage.stdout.take().ok_or("cage has no stdout")?;
        let (sender, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if sender.send(line).is_err() {
                    break;
                }
            }
        });
        let mut session = Self {
            cage,
            runtime_dir,
            lines,
            history: Vec::new(),
            named: HashMap::new(),
        };
        let socket = session.socket();
        let deadline = Instant::now() + TIMEOUT;
        while !socket.exists() {
            if let Ok(Some(status)) = session.cage.try_wait() {
                return Err(format!("cage exited early with {status}"));
            }
            if Instant::now() > deadline {
                return Err("cage never opened its Wayland socket".to_owned());
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        Ok(session)
    }

    fn socket(&self) -> PathBuf {
        self.runtime_dir.join("wayland-0")
    }

    fn record(&mut self, line: &str) {
        self.history.push(line.to_owned());
        if line == "log thornyui_app::automation layout" {
            // A new layout lists every named element again.
            self.named.clear();
            return;
        }
        let mut words = line.split_whitespace();
        if words.next() == Some("log") && words.next() == Some("thornyui_app::automation") {
            let name = words.next().unwrap_or_default().to_owned();
            let numbers: Vec<f64> = words.filter_map(|word| word.parse().ok()).collect();
            if let [x, y, width, height] = numbers[..] {
                self.named.insert(
                    name,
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

    /// Waits for a report matching `wanted`, failing on one matching `forbidden` first.
    fn expect_without(
        &mut self,
        what: &str,
        wanted: impl Fn(&str) -> bool,
        forbidden: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match self.lines.recv_timeout(remaining) {
                Ok(line) => {
                    self.record(&line);
                    if forbidden(&line) {
                        return Err(format!("while waiting for {what}, got {line:?}"));
                    }
                    if wanted(&line) {
                        return Ok(line);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    return Err(format!("timed out waiting for {what}"));
                }
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(format!("the app stopped before {what}"));
                }
            }
        }
    }

    fn expect(&mut self, what: &str, wanted: impl Fn(&str) -> bool) -> Result<String, String> {
        self.expect_without(what, wanted, |line| {
            line.starts_with("app error") || line.contains("panicked")
        })
    }

    fn expect_line(&mut self, line: &str) -> Result<(), String> {
        self.expect(&format!("{line:?}"), |got| got == line)
            .map(drop)
    }

    fn expect_frame(&mut self, width: u32, height: u32, scale: f32) -> Result<(), String> {
        let wanted =
            format!("log thornyui_app::runtime presented {width}x{height} at scale {scale}");
        self.expect(
            &format!("a {width}x{height} frame at scale {scale}"),
            |line| line == wanted,
        )
        .map(drop)
    }

    /// Waits for a layout that places `name`, and returns where.
    fn expect_named(&mut self, name: &str) -> Result<Rect, String> {
        let prefix = format!("log thornyui_app::automation {name} ");
        self.expect(&format!("a layout with {name:?}"), |line| {
            line.starts_with(&prefix)
        })?;
        self.named(name)
    }

    /// Waits for the whole of the next layout. The text field is the last named element.
    fn expect_layout(&mut self) -> Result<(), String> {
        self.expect_named("input").map(drop)
    }

    /// Waits for the runtime to log that it carried out a window action, such as `Drag`.
    fn expect_action(&mut self, action: &str) -> Result<String, String> {
        let prefix = format!("log thornyui_app::window {action}");
        self.expect(&format!("the window action {action}"), |line| {
            line.starts_with(&prefix)
        })
    }

    fn named(&self, name: &str) -> Result<Rect, String> {
        self.named
            .get(name)
            .copied()
            .ok_or_else(|| format!("the app never reported where {name:?} is"))
    }

    fn screenshot(&self, name: &str) -> Result<Option<Shot>, String> {
        if !on_path("grim") {
            return Ok(None);
        }
        let path = self.runtime_dir.join(format!("{name}.png"));
        let status = Command::new("grim")
            .arg(&path)
            .env("XDG_RUNTIME_DIR", &self.runtime_dir)
            .env("WAYLAND_DISPLAY", "wayland-0")
            .status()
            .map_err(|e| format!("could not run grim: {e}"))?;
        if !status.success() {
            return Err(format!("grim failed with {status}"));
        }
        if let Some(directory) = std::env::var_os("THORNYUI_CAGE_SHOTS") {
            let _ = std::fs::copy(&path, Path::new(&directory).join(format!("{name}.png")));
        }
        Shot::read(&path).map(Some)
    }

    fn wait_for_exit(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.cage.try_wait() {
                Ok(Some(status)) if status.success() => return Ok(()),
                Ok(Some(status)) => return Err(format!("cage exited with {status}")),
                Ok(None) if Instant::now() > deadline => {
                    return Err("cage kept running after its app closed".to_owned());
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(20)),
                Err(error) => return Err(error.to_string()),
            }
        }
    }

    fn dump(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            self.history.push(line);
        }
        eprintln!("--- app output (last 80 lines) ---");
        for line in self.history.iter().rev().take(80).rev() {
            eprintln!("{line}");
        }
        eprintln!("--- cage log (last 40 lines) ---");
        if let Ok(log) = std::fs::read_to_string(self.runtime_dir.join("cage.log")) {
            let lines: Vec<&str> = log.lines().collect();
            for line in &lines[lines.len().saturating_sub(40)..] {
                eprintln!("{line}");
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        if matches!(self.cage.try_wait(), Ok(None)) {
            let _ = self.cage.kill();
        }
        let _ = self.cage.wait();
        let _ = std::fs::remove_dir_all(&self.runtime_dir);
    }
}

/// A private runtime directory with a short path, since a Unix socket path must fit in 108 bytes.
fn runtime_dir() -> Result<PathBuf, String> {
    let name = format!("thornyui-cage-{}", std::process::id());
    let base = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|base| base.is_dir() && base.as_os_str().len() < 60)
        .unwrap_or_else(|| PathBuf::from("/tmp"));
    let directory = base.join(name);
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .map_err(|e| format!("could not create {}: {e}", directory.display()))?;
    Ok(directory)
}

/// A captured output.
struct Shot {
    width: u32,
    height: u32,
    channels: usize,
    data: Vec<u8>,
}

impl Shot {
    fn read(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut reader = png::Decoder::new(BufReader::new(file))
            .read_info()
            .map_err(|e| e.to_string())?;
        let mut data = vec![0; reader.output_buffer_size().ok_or("screenshot too large")?];
        let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
        let channels = match info.color_type {
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            other => return Err(format!("unexpected screenshot format {other:?}")),
        };
        Ok(Self {
            width: info.width,
            height: info.height,
            channels,
            data,
        })
    }

    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "positions are small, positive physical pixel coordinates"
    )]
    fn pixel(&self, x: f64, y: f64) -> [u8; 3] {
        let (x, y) = (x as usize, y as usize);
        let at = (y * self.width as usize + x) * self.channels;
        [self.data[at], self.data[at + 1], self.data[at + 2]]
    }
}

fn near(pixel: [u8; 3], expected: [u8; 3], tolerance: u8) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(got, want)| got.abs_diff(want) <= tolerance)
}

fn brightness(pixel: [u8; 3]) -> u32 {
    pixel.iter().map(|&channel| u32::from(channel)).sum()
}

/// Opaque panel fill, the window background.
const BACKGROUND: [u8; 3] = [0x1c, 0x1c, 0x1c];
/// The default accent, the primary button's fill.
const ACCENT: [u8; 3] = [0xe1, 0xa0, 0x42];

/// Whether two logical positions are equal, allowing for float rounding.
fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

fn check(condition: bool, message: impl FnOnce() -> String) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message()) }
}

fn step(name: &str) {
    println!("cage test: {name}");
}

#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
fn scenario(session: &mut Session) -> Result<(), String> {
    step("the window maps and draws a full-output frame");
    session.expect_line("app resized 1280 720")?;
    session.expect_frame(1280, 720, 1.0)?;
    if let Some(adapter) = session
        .history
        .iter()
        .find(|line| line.contains("drawing with"))
    {
        step(adapter.trim_start_matches("log thornyui_app::runtime "));
    }
    let mut driver = driver::Driver::connect(&session.socket(), &session.runtime_dir)?;
    let toplevel = driver.toplevel(APP_ID)?;
    check(toplevel == TITLE, || {
        format!("the compositor sees the title {toplevel:?}, not {TITLE:?}")
    })?;

    step("the compositor insists on decorating, so the app draws no title bar");
    check(
        session
            .history
            .iter()
            .any(|line| line.ends_with("compositor decorations true")),
        || "the app never noticed the compositor's decorations".to_owned(),
    )?;
    check(!session.named.contains_key("title-bar"), || {
        "the app drew a title bar under the compositor's".to_owned()
    })?;

    step("a keyboard gives the window focus");
    driver.attach_keyboard()?;
    session.expect_line("app focused true")?;

    let reset = session.named("reset")?;
    let increment = session.named("increment")?;
    let idle = session.screenshot("idle")?;
    if let Some(shot) = &idle {
        check((shot.width, shot.height) == (1280, 720), || {
            format!("the output is {}x{}", shot.width, shot.height)
        })?;
        for (x, y) in [(2.0, 2.0), (1277.0, 717.0)] {
            let pixel = shot.pixel(x, y);
            check(near(pixel, BACKGROUND, 2), || {
                format!("the window does not fill the output: {pixel:?} at {x},{y}")
            })?;
        }
        let pixel = shot.pixel(increment.x + 3.0, increment.y + 3.0);
        check(near(pixel, ACCENT, 3), || {
            format!("the primary button is {pixel:?}, not the accent")
        })?;
    }

    step("the pointer hovers a button");
    let (x, y) = reset.center();
    driver.move_to(x, y)?;
    session.expect_frame(1280, 720, 1.0)?;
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
    let (x, y) = increment.center();
    driver.move_to(x, y)?;
    driver.click()?;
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
        |line| line == "app key Escape",
        |line| line.starts_with("app count"),
    )?;

    step("typing edits the text field");
    let (x, y) = session.named("input")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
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
    session.expect_line("app key Character(\"q\")")?;

    step("the compositor doubles the output scale");
    driver.configure_output(Some(2.0), None)?;
    session.expect_line("app scale 2")?;
    session.expect_line("app resized 640 360")?;
    session.expect_frame(1280, 720, 2.0)?;
    if let Some(shot) = session.screenshot("scaled")? {
        let pixel = shot.pixel(increment.x * 2.0 + 6.0, increment.y * 2.0 + 6.0);
        check(near(pixel, ACCENT, 3), || {
            format!("at scale 2 the primary button is {pixel:?}, not the accent")
        })?;
        let pixel = shot.pixel(1277.0, 717.0);
        check(near(pixel, BACKGROUND, 2), || {
            format!("at scale 2 the window does not fill the output: {pixel:?}")
        })?;
    }
    let (x, y) = session.named("increment")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 2")?;

    step("the compositor changes the output mode");
    driver.configure_output(Some(1.0), Some((1024, 768)))?;
    session.expect_line("app resized 1024 768")?;
    session.expect_frame(1024, 768, 1.0)?;
    if let Some(shot) = session.screenshot("resized")? {
        check((shot.width, shot.height) == (1024, 768), || {
            format!("the output is {}x{}", shot.width, shot.height)
        })?;
        let pixel = shot.pixel(1021.0, 765.0);
        check(near(pixel, BACKGROUND, 2), || {
            format!("after the mode change the window does not fill the output: {pixel:?}")
        })?;
    }
    let (x, y) = session.named("increment")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 3")?;

    step("an app may still draw its own title bar under the compositor's");
    driver.tap(driver::KEY_C, false)?;
    session.expect_line("app key Character(\"c\")")?;
    session.expect_layout()?;
    let bar = session.named("title-bar")?;
    check(same(bar.height, 48.0) && same(bar.y, 0.0), || {
        format!("the custom bar is at {bar:?}")
    })?;
    session.expect("a frame with the bar", |line| {
        line.starts_with("log thornyui_app::runtime presented")
    })?;
    if let Some(shot) = session.screenshot("forced-custom-bar")? {
        let pixel = shot.pixel(bar.width / 2.0, 4.0);
        check(near(pixel, TITLE_BAR, 3), || {
            format!("the custom bar is {pixel:?}")
        })?;
    }
    let (x, y) = session.named("bar-add")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 4")?;
    driver.tap(driver::KEY_S, false)?;
    session.expect_line("app key Character(\"s\")")?;
    expect_layout_without(session, "title-bar")?;

    step("the compositor closes the window");
    driver.close(APP_ID)?;
    session.expect_line("app close requested")?;
    session.expect_line("app exited")?;
    session.wait_for_exit()?;
    Ok(())
}

/// The app's title bar color: the theme's tile fill over the window background.
const TITLE_BAR: [u8; 3] = [0x33, 0x33, 0x33];
/// The theme's destructive color, the close button's hover.
const DESTRUCTIVE: [u8; 3] = [0xc4, 0x2b, 0x1c];

fn expect_layout_without(session: &mut Session, name: &str) -> Result<(), String> {
    session.expect_layout()?;
    check(!session.named.contains_key(name), || {
        format!("{name:?} is still in the layout")
    })
}

/// With client-side decorations the app draws its own title bar. The test drives each part of
/// it and checks what the app reports, what the runtime asks of the compositor and, with
/// `grim`, what reaches the screen.
#[expect(clippy::too_many_lines, reason = "one user session, step by step")]
fn client_decorations(session: &mut Session) -> Result<(), String> {
    step("the window maps with the application's title bar");
    let line = session.expect("the first resize", |line| line.starts_with("app resized "))?;
    let size: Vec<f64> = line
        .split_whitespace()
        .skip(2)
        .filter_map(|word| word.parse().ok())
        .collect();
    let [width, height] = size[..] else {
        return Err(format!("unreadable resize report {line:?}"));
    };
    check(
        width > 0.0 && width <= 1280.0 && height > 0.0 && height <= 720.0,
        || format!("the window is {width}x{height}, outside the 1280x720 output"),
    )?;
    session.expect("a frame", |line| {
        line.starts_with("log thornyui_app::runtime presented")
    })?;
    let mut driver = driver::Driver::connect(&session.socket(), &session.runtime_dir)?;
    driver.attach_keyboard()?;
    session.expect_line("app focused true")?;
    // The title and buttons brighten with focus; wait for that frame before the screenshot.
    session.expect("a focused frame", |line| {
        line.starts_with("log thornyui_app::runtime presented")
    })?;

    let bar = session.named("title-bar")?;
    check(
        same(bar.x, 0.0) && same(bar.y, 0.0) && same(bar.width, width) && same(bar.height, 32.0),
        || format!("the title bar is at {bar:?} in a {width}x{height} window"),
    )?;
    let close = session.named("title-bar.close")?;
    let maximize = session.named("title-bar.maximize")?;
    let minimize = session.named("title-bar.minimize")?;
    let title = session.named("title-bar.title")?;
    check(same(close.x + close.width, width), || {
        format!("the close button is at {close:?}")
    })?;
    check(
        same(maximize.x + maximize.width, close.x) && same(minimize.x + minimize.width, maximize.x),
        || format!("the buttons are out of order: {minimize:?} {maximize:?} {close:?}"),
    )?;
    let increment = session.named("increment")?;
    check(increment.y >= bar.y + bar.height, || {
        format!("the content overlaps the title bar: {increment:?}")
    })?;
    let idle = session.screenshot("title-bar")?;
    if let Some(shot) = &idle {
        let empty = (minimize.x - 24.0, bar.y + bar.height / 2.0);
        let pixel = shot.pixel(empty.0, empty.1);
        check(near(pixel, TITLE_BAR, 3), || {
            format!("the title bar is {pixel:?} at {empty:?}")
        })?;
        let pixel = shot.pixel(width / 2.0, bar.height + 40.0);
        check(near(pixel, BACKGROUND, 2), || {
            format!("the content background is {pixel:?}")
        })?;
        let brightest = |rect: Rect| {
            let mut best = 0;
            let mut y = rect.y;
            while y < rect.y + rect.height {
                let mut x = rect.x;
                while x < rect.x + rect.width {
                    best = best.max(brightness(shot.pixel(x, y)));
                    x += 1.0;
                }
                y += 1.0;
            }
            best
        };
        check(brightest(title) > 500, || {
            "the title text is missing".to_owned()
        })?;
        for (name, rect) in [
            ("minimize", minimize),
            ("maximize", maximize),
            ("close", close),
        ] {
            check(brightest(rect) > 500, || {
                format!("the {name} glyph is missing")
            })?;
        }
    }

    step("hovering the close button warns in red");
    let (x, y) = close.center();
    driver.move_to(x, y)?;
    session.expect("a frame", |line| {
        line.starts_with("log thornyui_app::runtime presented")
    })?;
    if let Some(shot) = session.screenshot("close-hovered")? {
        let pixel = shot.pixel(close.x + 3.0, close.y + 3.0);
        check(near(pixel, DESTRUCTIVE, 4), || {
            format!("the hovered close button is {pixel:?}")
        })?;
    }

    step("hovering the maximize button lightens it");
    let (x, y) = maximize.center();
    driver.move_to(x, y)?;
    session.expect("a frame", |line| {
        line.starts_with("log thornyui_app::runtime presented")
    })?;
    if let (Some(idle), Some(hovered)) = (&idle, session.screenshot("maximize-hovered")?) {
        let (before, after) = (
            idle.pixel(maximize.x + 3.0, maximize.y + 3.0),
            hovered.pixel(maximize.x + 3.0, maximize.y + 3.0),
        );
        check(brightness(after) > brightness(before) + 30, || {
            format!("hovering did not lighten the button: {before:?} then {after:?}")
        })?;
    }

    step("the window buttons ask the compositor to act");
    driver.click()?;
    session.expect_action("ToggleMaximize")?;
    let (x, y) = minimize.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_action("Minimize")?;

    step("dragging the title bar asks the compositor to move the window");
    let grab = (title.x + title.width + 60.0, bar.y + bar.height / 2.0);
    driver.move_to(grab.0, grab.1)?;
    driver.button(true)?;
    driver.move_to(grab.0 + 40.0, grab.1 + 10.0)?;
    driver.button(false)?;
    session.expect_action("Drag")?;
    let (x, y) = session.named("increment")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 1")?;

    step("a double click on the title bar toggles maximize");
    driver.move_to(grab.0, grab.1)?;
    driver.click()?;
    driver.click()?;
    session.expect_action("ToggleMaximize")?;

    step("a right click on the title bar opens the window menu");
    driver.right_click()?;
    session.expect_action("ShowMenu")?;

    step("the title bar follows the window title");
    driver.tap(driver::KEY_T, false)?;
    session.expect_line("app key Character(\"t\")")?;
    // Cage 0.3 reports a toplevel's title to other clients only when it maps, so check that
    // the runtime handed the new title to the window instead.
    session.expect_line(&format!("log thornyui_app::runtime title {RENAMED:?}"))?;
    session.expect_layout()?;
    let renamed = session.named("title-bar.title")?;
    check(renamed.width + 30.0 < title.width, || {
        format!("the title stayed {title:?}, now {renamed:?}")
    })?;

    step("a custom title bar is taller and holds a button");
    driver.tap(driver::KEY_C, false)?;
    session.expect_line("app key Character(\"c\")")?;
    session.expect_layout()?;
    let add = session.named("bar-add")?;
    let custom = session.named("title-bar")?;
    check(same(custom.height, 48.0), || {
        format!("the custom bar is {custom:?}")
    })?;
    let increment = session.named("increment")?;
    check(increment.y >= 48.0, || {
        format!("the content overlaps the custom bar: {increment:?}")
    })?;
    let (x, y) = add.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 2")?;

    step("frameless windows draw no title bar");
    driver.tap(driver::KEY_F, false)?;
    session.expect_line("app key Character(\"f\")")?;
    expect_layout_without(session, "title-bar")?;
    let count = session.named("count")?;
    check(same(count.y, 24.0), || {
        format!("the content did not move to the top: {count:?}")
    })?;
    let (x, y) = session.named("increment")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_line("app count 3")?;

    step("fullscreen hides the title bar");
    driver.tap(driver::KEY_S, false)?;
    session.expect_layout()?;
    driver.tap(driver::KEY_U, false)?;
    session.expect_action("Fullscreen(true)")?;
    session.expect_line("app fullscreen true")?;
    expect_layout_without(session, "title-bar")?;
    driver.tap(driver::KEY_U, false)?;
    session.expect_action("Fullscreen(false)")?;
    session.expect_line("app fullscreen false")?;
    session.expect_layout()?;
    session.named("title-bar")?;

    step("the title bar keeps its logical size at scale 2");
    driver.configure_output(Some(2.0), None)?;
    session.expect_line("app scale 2")?;
    session.expect_layout()?;
    let bar = session.named("title-bar")?;
    check(same(bar.height, 32.0), || {
        format!("at scale 2 the bar is {bar:?}")
    })?;
    session.expect("a frame at scale 2", |line| {
        line.starts_with("log thornyui_app::runtime presented") && line.ends_with("scale 2")
    })?;
    if let Some(shot) = session.screenshot("scaled-title-bar")? {
        let close = session.named("title-bar.close")?;
        let x = (close.x - 30.0) * 2.0;
        let pixel = shot.pixel(x, 62.0);
        check(near(pixel, TITLE_BAR, 3), || {
            format!("at scale 2 the bar's bottom row is {pixel:?}")
        })?;
        let pixel = shot.pixel(x, 66.0);
        check(near(pixel, BACKGROUND, 2), || {
            format!("at scale 2 the content starts with {pixel:?}")
        })?;
    }

    step("the close button closes the window");
    let (x, y) = session.named("title-bar.close")?.center();
    driver.move_to(x, y)?;
    driver.click()?;
    session.expect_action("Close")?;
    session.expect_line("app close requested")?;
    session.expect_line("app exited")?;
    session.wait_for_exit()
}

/// A Wayland client that plays the user: virtual devices, output configuration and toplevel
/// control.
mod driver {
    use super::{AsFd, File, Path};
    use std::collections::HashMap;
    use wayland_client::{
        Connection, Dispatch, EventQueue, Proxy, QueueHandle,
        backend::ObjectId,
        delegate_noop, event_created_child,
        globals::{GlobalListContents, registry_queue_init},
        protocol::{wl_pointer, wl_registry, wl_seat::WlSeat},
    };
    use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
        zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
    };
    use wayland_protocols_wlr::{
        foreign_toplevel::v1::client::{
            zwlr_foreign_toplevel_handle_v1::{self, ZwlrForeignToplevelHandleV1},
            zwlr_foreign_toplevel_manager_v1::{self, ZwlrForeignToplevelManagerV1},
        },
        output_management::v1::client::{
            zwlr_output_configuration_head_v1::ZwlrOutputConfigurationHeadV1,
            zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
            zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
            zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
            zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
        },
        virtual_pointer::v1::client::{
            zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
            zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
        },
    };

    pub(super) const KEY_ESC: u32 = 1;
    pub(super) const KEY_T: u32 = 20;
    pub(super) const KEY_U: u32 = 22;
    pub(super) const KEY_S: u32 = 31;
    pub(super) const KEY_F: u32 = 33;
    pub(super) const KEY_C: u32 = 46;
    pub(super) const KEY_BACKSPACE: u32 = 14;
    pub(super) const KEY_TAB: u32 = 15;
    pub(super) const KEY_ENTER: u32 = 28;
    pub(super) const KEY_SPACE: u32 = 57;
    pub(super) const KEY_HOME: u32 = 102;
    pub(super) const KEY_LEFT: u32 = 105;
    pub(super) const KEY_END: u32 = 107;
    pub(super) const KEY_DELETE: u32 = 111;
    const BTN_LEFT: u32 = 0x110;
    const BTN_RIGHT: u32 = 0x111;
    const SHIFT_MASK: u32 = 1;
    const XKB_V1: u32 = 1;
    /// Sub-pixel steps per logical pixel in absolute pointer motion.
    const PRECISION: f64 = 10.0;

    const KEYMAP: &str = "xkb_keymap {
        xkb_keycodes { include \"evdev+aliases(qwerty)\" };
        xkb_types { include \"complete\" };
        xkb_compat { include \"complete\" };
        xkb_symbols { include \"pc+us+inet(evdev)\" };
    };\n\0";

    /// The evdev key code for `character` on a US layout, and whether it needs Shift.
    fn key_for(character: char) -> Option<(u32, bool)> {
        const ROWS: [(&str, u32); 4] = [
            ("1234567890", 2),
            ("qwertyuiop", 16),
            ("asdfghjkl", 30),
            ("zxcvbnm", 44),
        ];
        let lower = character.to_ascii_lowercase();
        let shift = character.is_ascii_uppercase();
        for (row, first) in ROWS {
            if let Some(index) = row.find(lower) {
                return Some((first + u32::try_from(index).ok()?, shift));
            }
        }
        match character {
            ' ' => Some((KEY_SPACE, false)),
            '.' => Some((52, false)),
            '>' => Some((52, true)),
            ',' => Some((51, false)),
            '!' => Some((2, true)),
            '-' => Some((12, false)),
            _ => None,
        }
    }

    struct Head {
        proxy: ZwlrOutputHeadV1,
        current_mode: Option<ObjectId>,
        scale: f64,
    }

    struct Toplevel {
        handle: ZwlrForeignToplevelHandleV1,
        title: String,
        app_id: String,
    }

    #[derive(Default)]
    pub(super) struct State {
        heads: Vec<Head>,
        modes: HashMap<ObjectId, (i32, i32)>,
        serial: Option<u32>,
        configured: Option<Result<(), &'static str>>,
        toplevels: Vec<Toplevel>,
    }

    pub(super) struct Driver {
        queue: EventQueue<State>,
        state: State,
        seat: WlSeat,
        pointer: ZwlrVirtualPointerV1,
        keyboards: ZwpVirtualKeyboardManagerV1,
        keyboard: Option<ZwpVirtualKeyboardV1>,
        outputs: ZwlrOutputManagerV1,
        keymap: std::path::PathBuf,
        time: u32,
    }

    impl Driver {
        pub(super) fn connect(socket: &Path, runtime_dir: &Path) -> Result<Self, String> {
            let stream = std::os::unix::net::UnixStream::connect(socket)
                .map_err(|e| format!("could not connect to cage: {e}"))?;
            let connection = Connection::from_socket(stream).map_err(|e| e.to_string())?;
            let (globals, queue) =
                registry_queue_init::<State>(&connection).map_err(|e| e.to_string())?;
            let qh = queue.handle();
            let bind_error = |e: wayland_client::globals::BindError| {
                format!("cage lacks a protocol the test needs: {e}")
            };
            let seat: WlSeat = globals.bind(&qh, 1..=7, ()).map_err(bind_error)?;
            let pointers: ZwlrVirtualPointerManagerV1 =
                globals.bind(&qh, 1..=2, ()).map_err(bind_error)?;
            let keyboards: ZwpVirtualKeyboardManagerV1 =
                globals.bind(&qh, 1..=1, ()).map_err(bind_error)?;
            let outputs: ZwlrOutputManagerV1 = globals.bind(&qh, 1..=4, ()).map_err(bind_error)?;
            let _toplevels: ZwlrForeignToplevelManagerV1 =
                globals.bind(&qh, 1..=3, ()).map_err(bind_error)?;
            let pointer = pointers.create_virtual_pointer(Some(&seat), &qh, ());
            let mut driver = Self {
                queue,
                state: State::default(),
                seat,
                pointer,
                keyboards,
                keyboard: None,
                outputs,
                keymap: runtime_dir.join("keymap.xkb"),
                time: 1,
            };
            driver.sync()?;
            driver.sync()?;
            Ok(driver)
        }

        fn sync(&mut self) -> Result<(), String> {
            self.time += 10;
            self.queue
                .roundtrip(&mut self.state)
                .map(drop)
                .map_err(|e| format!("lost the connection to cage: {e}"))
        }

        /// The title of the toplevel with `app_id`.
        pub(super) fn toplevel(&mut self, app_id: &str) -> Result<String, String> {
            self.sync()?;
            self.state
                .toplevels
                .iter()
                .find(|toplevel| toplevel.app_id == app_id)
                .map(|toplevel| toplevel.title.clone())
                .ok_or_else(|| format!("no window with app ID {app_id:?}"))
        }

        pub(super) fn close(&mut self, app_id: &str) -> Result<(), String> {
            let toplevel = self
                .state
                .toplevels
                .iter()
                .find(|toplevel| toplevel.app_id == app_id)
                .ok_or_else(|| format!("no window with app ID {app_id:?}"))?;
            toplevel.handle.close();
            self.sync()
        }

        pub(super) fn attach_keyboard(&mut self) -> Result<(), String> {
            std::fs::write(&self.keymap, KEYMAP).map_err(|e| e.to_string())?;
            let file = File::open(&self.keymap).map_err(|e| e.to_string())?;
            let keyboard =
                self.keyboards
                    .create_virtual_keyboard(&self.seat, &self.queue.handle(), ());
            keyboard.keymap(
                XKB_V1,
                file.as_fd(),
                u32::try_from(KEYMAP.len()).map_err(|e| e.to_string())?,
            );
            self.keyboard = Some(keyboard);
            self.sync()
        }

        /// Presses and releases `code`, holding Shift if asked.
        pub(super) fn tap(&mut self, code: u32, shift: bool) -> Result<(), String> {
            let keyboard = self.keyboard.as_ref().ok_or("no keyboard attached")?;
            if shift {
                keyboard.modifiers(SHIFT_MASK, 0, 0, 0);
            }
            keyboard.key(self.time, code, 1);
            keyboard.key(self.time + 1, code, 0);
            if shift {
                keyboard.modifiers(0, 0, 0, 0);
            }
            self.sync()
        }

        pub(super) fn type_text(&mut self, text: &str) -> Result<(), String> {
            for character in text.chars() {
                let (code, shift) =
                    key_for(character).ok_or_else(|| format!("cannot type {character:?}"))?;
                self.tap(code, shift)?;
            }
            Ok(())
        }

        /// The output layout's size in logical pixels.
        fn layout_size(&self) -> Result<(f64, f64), String> {
            let head = self.state.heads.first().ok_or("cage reports no output")?;
            let mode = head
                .current_mode
                .as_ref()
                .and_then(|mode| self.state.modes.get(mode))
                .ok_or("the output has no current mode")?;
            Ok((
                f64::from(mode.0) / head.scale,
                f64::from(mode.1) / head.scale,
            ))
        }

        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "positions are small, positive logical coordinates"
        )]
        pub(super) fn move_to(&mut self, x: f64, y: f64) -> Result<(), String> {
            let (width, height) = self.layout_size()?;
            let step = |value: f64| (value * PRECISION).round() as u32;
            self.pointer
                .motion_absolute(self.time, step(x), step(y), step(width), step(height));
            self.pointer.frame();
            self.sync()
        }

        fn button_code(&mut self, code: u32, pressed: bool) -> Result<(), String> {
            let state = if pressed {
                wl_pointer::ButtonState::Pressed
            } else {
                wl_pointer::ButtonState::Released
            };
            self.pointer.button(self.time, code, state);
            self.pointer.frame();
            self.sync()
        }

        pub(super) fn button(&mut self, pressed: bool) -> Result<(), String> {
            self.button_code(BTN_LEFT, pressed)
        }

        pub(super) fn click(&mut self) -> Result<(), String> {
            self.button(true)?;
            self.button(false)
        }

        pub(super) fn right_click(&mut self) -> Result<(), String> {
            self.button_code(BTN_RIGHT, true)?;
            self.button_code(BTN_RIGHT, false)
        }

        /// Applies a new scale and/or custom mode to the only output.
        pub(super) fn configure_output(
            &mut self,
            scale: Option<f64>,
            mode: Option<(i32, i32)>,
        ) -> Result<(), String> {
            self.sync()?;
            let serial = self
                .state
                .serial
                .ok_or("cage sent no output configuration")?;
            let head = &self
                .state
                .heads
                .first()
                .ok_or("cage reports no output")?
                .proxy;
            let qh = self.queue.handle();
            let configuration = self.outputs.create_configuration(serial, &qh, ());
            let head = configuration.enable_head(head, &qh, ());
            if let Some(scale) = scale {
                head.set_scale(scale);
            }
            if let Some((width, height)) = mode {
                head.set_custom_mode(width, height, 0);
            }
            self.state.configured = None;
            configuration.apply();
            for _ in 0..100 {
                self.sync()?;
                if let Some(result) = self.state.configured.take() {
                    configuration.destroy();
                    self.sync()?;
                    return result.map_err(|reason| format!("the output configuration {reason}"));
                }
            }
            Err("cage never answered the output configuration".to_owned())
        }
    }

    impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
        fn event(
            _: &mut Self,
            _: &wl_registry::WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }

    delegate_noop!(State: ignore WlSeat);
    delegate_noop!(State: ZwlrVirtualPointerManagerV1);
    delegate_noop!(State: ZwlrVirtualPointerV1);
    delegate_noop!(State: ZwpVirtualKeyboardManagerV1);
    delegate_noop!(State: ZwpVirtualKeyboardV1);
    delegate_noop!(State: ZwlrOutputConfigurationHeadV1);

    impl Dispatch<ZwlrOutputManagerV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &ZwlrOutputManagerV1,
            event: zwlr_output_manager_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_output_manager_v1::Event::Head { head } => state.heads.push(Head {
                    proxy: head,
                    current_mode: None,
                    scale: 1.0,
                }),
                zwlr_output_manager_v1::Event::Done { serial } => state.serial = Some(serial),
                _ => {}
            }
        }

        event_created_child!(State, ZwlrOutputManagerV1, [
            zwlr_output_manager_v1::EVT_HEAD_OPCODE => (ZwlrOutputHeadV1, ()),
        ]);
    }

    impl Dispatch<ZwlrOutputHeadV1, ()> for State {
        fn event(
            state: &mut Self,
            proxy: &ZwlrOutputHeadV1,
            event: zwlr_output_head_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(index) = state.heads.iter().position(|head| &head.proxy == proxy) else {
                return;
            };
            match event {
                zwlr_output_head_v1::Event::CurrentMode { mode } => {
                    state.heads[index].current_mode = Some(mode.id());
                }
                zwlr_output_head_v1::Event::Scale { scale } => state.heads[index].scale = scale,
                zwlr_output_head_v1::Event::Finished => {
                    state.heads.remove(index);
                }
                _ => {}
            }
        }

        event_created_child!(State, ZwlrOutputHeadV1, [
            zwlr_output_head_v1::EVT_MODE_OPCODE => (ZwlrOutputModeV1, ()),
        ]);
    }

    impl Dispatch<ZwlrOutputModeV1, ()> for State {
        fn event(
            state: &mut Self,
            proxy: &ZwlrOutputModeV1,
            event: zwlr_output_mode_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                zwlr_output_mode_v1::Event::Size { width, height } => {
                    state.modes.insert(proxy.id(), (width, height));
                }
                zwlr_output_mode_v1::Event::Finished => {
                    state.modes.remove(&proxy.id());
                }
                _ => {}
            }
        }
    }

    impl Dispatch<ZwlrOutputConfigurationV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &ZwlrOutputConfigurationV1,
            event: zwlr_output_configuration_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            state.configured = Some(match event {
                zwlr_output_configuration_v1::Event::Succeeded => Ok(()),
                zwlr_output_configuration_v1::Event::Failed => Err("failed"),
                zwlr_output_configuration_v1::Event::Cancelled => Err("was cancelled"),
                _ => return,
            });
        }
    }

    impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for State {
        fn event(
            state: &mut Self,
            _: &ZwlrForeignToplevelManagerV1,
            event: zwlr_foreign_toplevel_manager_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            if let zwlr_foreign_toplevel_manager_v1::Event::Toplevel { toplevel } = event {
                state.toplevels.push(Toplevel {
                    handle: toplevel,
                    title: String::new(),
                    app_id: String::new(),
                });
            }
        }

        event_created_child!(State, ZwlrForeignToplevelManagerV1, [
            zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
        ]);
    }

    impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for State {
        fn event(
            state: &mut Self,
            proxy: &ZwlrForeignToplevelHandleV1,
            event: zwlr_foreign_toplevel_handle_v1::Event,
            (): &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(index) = state
                .toplevels
                .iter()
                .position(|toplevel| &toplevel.handle == proxy)
            else {
                return;
            };
            match event {
                zwlr_foreign_toplevel_handle_v1::Event::Title { title } => {
                    state.toplevels[index].title = title;
                }
                zwlr_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                    state.toplevels[index].app_id = app_id;
                }
                zwlr_foreign_toplevel_handle_v1::Event::Closed => {
                    state.toplevels.remove(index);
                }
                _ => {}
            }
        }
    }
}

//! A running cage with the app inside: its reports, its log and screenshots.
use super::{CHILD_ARG, TIMEOUT};
use std::{
    collections::{HashMap, VecDeque},
    fs::File,
    io::{BufRead, BufReader},
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

/// A rectangle in logical pixels.
#[derive(Clone, Copy, Debug)]
pub(super) struct Rect {
    pub(super) x: f64,
    pub(super) y: f64,
    pub(super) width: f64,
    pub(super) height: f64,
}

impl Rect {
    pub(super) fn center(self) -> (f64, f64) {
        (self.x + self.width / 2.0, self.y + self.height / 2.0)
    }

    /// This rectangle moved by `origin`, to turn window coordinates into output coordinates.
    pub(super) fn offset(self, origin: (f64, f64)) -> Self {
        Self {
            x: self.x + origin.0,
            y: self.y + origin.1,
            ..self
        }
    }
}

/// Whether `program` names an executable file on `PATH`.
pub(super) fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|directory| directory.join(program).is_file())
    })
}

/// The cage to run: `THORNYUI_CAGE`, else the patched cage `build.sh` puts in the target
/// directory, else `cage` on `PATH`.
pub(super) fn find_cage() -> Option<PathBuf> {
    if let Some(cage) = std::env::var_os("THORNYUI_CAGE") {
        return Some(PathBuf::from(cage));
    }
    // The test runs from target/<profile>/deps.
    let built = std::env::current_exe()
        .ok()?
        .parent()?
        .parent()?
        .parent()?
        .join("thornyui-cage/cage");
    if built.is_file() {
        return Some(built);
    }
    on_path("cage").then(|| PathBuf::from("cage"))
}

/// A running cage with the app inside, and the app's reports so far.
pub(super) struct Session {
    cage: Child,
    pub(super) runtime_dir: PathBuf,
    lines: Receiver<String>,
    pub(super) history: Vec<String>,
    /// Where each window's named elements were at its last layout, in window coordinates.
    pub(super) named: HashMap<(u64, String), Rect>,
    /// How many lines of the cage log earlier expectations consumed.
    cage_seen: usize,
    /// Reports recorded while waiting for cage, which expectations have yet to see.
    pending: VecDeque<String>,
}

impl Session {
    /// Starts `cage` with the app. `server_decorations` makes cage offer to draw window
    /// decorations itself, as most desktop compositors do; without it cage asks the app to draw
    /// its own.
    pub(super) fn start(cage: &Path, server_decorations: bool) -> Result<Self, String> {
        let runtime_dir = runtime_dir()?;
        let log = File::create(runtime_dir.join("cage.log")).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let renderer =
            std::env::var("THORNYUI_CAGE_RENDERER").unwrap_or_else(|_| "pixman".to_owned());
        let mut command = Command::new(cage);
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
            .env("THORNYUI_CAGE_TOUCH_SOCK", runtime_dir.join("touch.sock"))
            .env("THORNYUI_CAGE_TABLET_SOCK", runtime_dir.join("tablet.sock"))
            .env("THORNYUI_CURSOR_BLINK_MS", "500")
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
            .map_err(|e| format!("could not run {}: {e}", cage.display()))?;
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
            cage_seen: 0,
            pending: VecDeque::new(),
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

    pub(super) fn socket(&self) -> PathBuf {
        self.runtime_dir.join("wayland-0")
    }

    fn record(&mut self, line: &str) {
        self.history.push(line.to_owned());
        let Some(rest) = line.strip_prefix("log thornyui_app::automation window ") else {
            return;
        };
        let mut words = rest.split_whitespace();
        let Some(window) = words.next().and_then(|id| id.parse::<u64>().ok()) else {
            return;
        };
        let Some(name) = words.next() else {
            return;
        };
        if name == "layout" && words.next().is_none() {
            // A new layout lists every named element of the window again.
            self.named.retain(|(id, _), _| *id != window);
            return;
        }
        let numbers: Vec<f64> = words.filter_map(|word| word.parse().ok()).collect();
        if let [x, y, width, height] = numbers[..] {
            self.named.insert(
                (window, name.to_owned()),
                Rect {
                    x,
                    y,
                    width,
                    height,
                },
            );
        }
    }

    /// Records the reports that arrived so far without waiting, keeping them for later
    /// expectations.
    fn drain(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            self.record(&line);
            self.pending.push_back(line);
        }
    }

    /// The next report, recorded, or an error after `deadline`.
    fn next_line(&mut self, deadline: Instant) -> Result<String, RecvTimeoutError> {
        if let Some(line) = self.pending.pop_front() {
            return Ok(line);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let line = self.lines.recv_timeout(remaining)?;
        self.record(&line);
        Ok(line)
    }

    /// Waits for a report matching `wanted`, failing on one matching `forbidden` first.
    pub(super) fn expect_without(
        &mut self,
        what: &str,
        wanted: impl Fn(&str) -> bool,
        forbidden: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            match self.next_line(deadline) {
                Ok(line) => {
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

    pub(super) fn expect(
        &mut self,
        what: &str,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        self.expect_without(what, wanted, failure)
    }

    pub(super) fn expect_line(&mut self, line: &str) -> Result<(), String> {
        self.expect(&format!("{line:?}"), |got| got == line)
            .map(drop)
    }

    /// Waits for the numbers at the end of the report that starts with `prefix`.
    pub(super) fn expect_numbers(&mut self, prefix: &str) -> Result<Vec<f64>, String> {
        let line = self.expect(&format!("{prefix:?}"), |line| line.starts_with(prefix))?;
        Ok(numbers(&line[prefix.len()..]))
    }

    /// Waits for the runtime to log that `window` opened, and returns the window's id.
    pub(super) fn expect_open(&mut self, kind: &str) -> Result<u64, String> {
        let suffix = format!(" opening as {kind}");
        let line = self.expect(&format!("a {kind} opening"), |line| {
            line.starts_with("log thornyui_app::runtime window ") && line.ends_with(&suffix)
        })?;
        line.split_whitespace()
            .nth(3)
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| format!("unreadable open report {line:?}"))
    }

    /// Waits for `window` to present a frame of this physical size and scale.
    pub(super) fn expect_frame(
        &mut self,
        window: u64,
        width: u32,
        height: u32,
        scale: f32,
    ) -> Result<(), String> {
        let wanted = format!(
            "log thornyui_app::runtime window {window} presented {width}x{height} at scale {scale}"
        );
        self.expect(
            &format!("a {width}x{height} frame of window {window} at scale {scale}"),
            |line| line == wanted,
        )
        .map(drop)
    }

    /// Waits for `window` to present any frame.
    pub(super) fn expect_any_frame(&mut self, window: u64) -> Result<(), String> {
        let prefix = format!("log thornyui_app::runtime window {window} presented ");
        self.expect(&format!("a frame of window {window}"), |line| {
            line.starts_with(&prefix)
        })
        .map(drop)
    }

    /// Waits `settle` for animations to end, then checks that `window` presents no frame for
    /// the next `quiet`: a window with nothing new to show draws nothing.
    pub(super) fn expect_quiet(
        &mut self,
        window: u64,
        settle: Duration,
        quiet: Duration,
    ) -> Result<(), String> {
        let prefix = format!("log thornyui_app::runtime window {window} presented ");
        let frames = |session: &mut Self| {
            session.drain();
            session
                .history
                .iter()
                .filter(|line| line.starts_with(&prefix))
                .count()
        };
        std::thread::sleep(settle);
        let before = frames(self);
        std::thread::sleep(quiet);
        let presented = frames(self) - before;
        check(presented == 0, || {
            format!(
                "window {window} presented {presented} frames in {quiet:?} with nothing new to show"
            )
        })
    }

    /// Waits for a layout of `window` that places `name`, and returns where.
    pub(super) fn expect_named(&mut self, window: u64, name: &str) -> Result<Rect, String> {
        let prefix = format!("log thornyui_app::automation window {window} {name} ");
        self.expect(
            &format!("a layout of window {window} with {name:?}"),
            |line| line.starts_with(&prefix),
        )?;
        self.named(window, name)
    }

    /// Waits for the whole of the next layout of the main window. The text field is its last
    /// named element.
    pub(super) fn expect_layout(&mut self) -> Result<(), String> {
        self.expect_named(1, "input").map(drop)
    }

    /// Waits for the next layout of the main window and checks it has no element `name`.
    pub(super) fn expect_layout_without(&mut self, name: &str) -> Result<(), String> {
        self.expect_layout()?;
        check(!self.named.contains_key(&(1, name.to_owned())), || {
            format!("{name:?} is still in the layout")
        })
    }

    /// Waits for the runtime to log that it carried out a window action on `window`, such as
    /// `Drag`.
    pub(super) fn expect_action(&mut self, window: u64, action: &str) -> Result<String, String> {
        let prefix = format!("log thornyui_app::window window {window} {action}");
        self.expect(&format!("the action {action} on window {window}"), |line| {
            line.starts_with(&prefix)
        })
    }

    pub(super) fn named(&self, window: u64, name: &str) -> Result<Rect, String> {
        self.named
            .get(&(window, name.to_owned()))
            .copied()
            .ok_or_else(|| format!("window {window} never reported where {name:?} is"))
    }

    pub(super) fn has_named(&self, window: u64, name: &str) -> bool {
        self.named.contains_key(&(window, name.to_owned()))
    }

    /// Whether any report so far contains `text`.
    pub(super) fn reported(&self, text: &str) -> bool {
        self.history.iter().any(|line| line.contains(text))
    }

    fn cage_log(&self) -> Vec<String> {
        std::fs::read_to_string(self.runtime_dir.join("cage.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// Waits for a report from the patched cage, `thornyui-cage: ` followed by a line matching
    /// `wanted`, after the ones earlier calls returned. Fails on a line matching `forbidden`.
    pub(super) fn expect_cage_without(
        &mut self,
        what: &str,
        wanted: impl Fn(&str) -> bool,
        forbidden: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            self.drain();
            if let Some(line) = self.pending.iter().find(|line| failure(line)) {
                return Err(format!(
                    "while waiting for cage to report {what}, got {line:?}"
                ));
            }
            let log = self.cage_log();
            for (index, line) in log.iter().enumerate().skip(self.cage_seen) {
                let Some(report) = line.strip_prefix("thornyui-cage: ") else {
                    continue;
                };
                if forbidden(report) {
                    return Err(format!(
                        "while waiting for cage to report {what}, got {line:?}"
                    ));
                }
                if wanted(report) {
                    self.cage_seen = index + 1;
                    return Ok(report.to_owned());
                }
            }
            if Instant::now() > deadline {
                return Err(format!("timed out waiting for cage to report {what}"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    pub(super) fn expect_cage(
        &mut self,
        what: &str,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<String, String> {
        self.expect_cage_without(what, wanted, |_| false)
    }

    pub(super) fn expect_cage_line(&mut self, report: &str) -> Result<(), String> {
        self.expect_cage(&format!("{report:?}"), |line| line == report)
            .map(drop)
    }

    pub(super) fn screenshot(&self, name: &str) -> Result<Option<Shot>, String> {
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

    pub(super) fn wait_for_exit(&mut self) -> Result<(), String> {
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

    pub(super) fn dump(&mut self) {
        while let Ok(line) = self.lines.try_recv() {
            self.history.push(line);
        }
        eprintln!("--- app output (last 100 lines) ---");
        for line in self.history.iter().rev().take(100).rev() {
            eprintln!("{line}");
        }
        eprintln!("--- cage log (last 40 lines) ---");
        let log = self.cage_log();
        for line in &log[log.len().saturating_sub(40)..] {
            eprintln!("{line}");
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

/// Whether an app report means the test failed, whatever it waits for.
fn failure(line: &str) -> bool {
    line.starts_with("app error") || line.contains("panicked")
}

/// The numbers among the words of `text`.
pub(super) fn numbers(text: &str) -> Vec<f64> {
    text.split_whitespace()
        .filter_map(|word| word.parse().ok())
        .collect()
}

/// A private runtime directory with a short path, since a Unix socket path must fit in 108 bytes.
fn runtime_dir() -> Result<PathBuf, String> {
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let name = format!("thornyui-cage-{}-{count}", std::process::id());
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
pub(super) struct Shot {
    pub(super) width: u32,
    pub(super) height: u32,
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
    pub(super) fn pixel(&self, x: f64, y: f64) -> [u8; 3] {
        let (x, y) = (x as usize, y as usize);
        let at = (y * self.width as usize + x) * self.channels;
        [self.data[at], self.data[at + 1], self.data[at + 2]]
    }

    /// The brightest pixel in `rect`.
    pub(super) fn brightest(&self, rect: Rect) -> u32 {
        let mut best = 0;
        let mut y = rect.y;
        while y < rect.y + rect.height {
            let mut x = rect.x;
            while x < rect.x + rect.width {
                best = best.max(brightness(self.pixel(x, y)));
                x += 1.0;
            }
            y += 1.0;
        }
        best
    }

    /// Checks that the pixel at `x`, `y` is near `expected`.
    pub(super) fn expect(
        &self,
        what: &str,
        (x, y): (f64, f64),
        expected: [u8; 3],
        tolerance: u8,
    ) -> Result<(), String> {
        let pixel = self.pixel(x, y);
        check(near(pixel, expected, tolerance), || {
            format!("{what} is {pixel:?} at {x},{y}, not {expected:?}")
        })
    }
}

pub(super) fn near(pixel: [u8; 3], expected: [u8; 3], tolerance: u8) -> bool {
    pixel
        .iter()
        .zip(expected)
        .all(|(got, want)| got.abs_diff(want) <= tolerance)
}

pub(super) fn brightness(pixel: [u8; 3]) -> u32 {
    pixel.iter().map(|&channel| u32::from(channel)).sum()
}

/// The RGB part of an `0xRRGGBBAA` color.
pub(super) const fn rgb(color: u32) -> [u8; 3] {
    let [r, g, b, _] = color.to_be_bytes();
    [r, g, b]
}

/// Whether two logical positions are equal, allowing for float rounding.
pub(super) fn same(a: f64, b: f64) -> bool {
    (a - b).abs() < 0.01
}

pub(super) fn check(condition: bool, message: impl FnOnce() -> String) -> Result<(), String> {
    if condition { Ok(()) } else { Err(message()) }
}

pub(super) fn step(name: &str) {
    println!("cage test: {name}");
}
